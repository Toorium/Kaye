//! The window's end of MCP: listens on 127.0.0.1 for bridges, see `mcp`. Each connection
//! gets a thread that reads its calls, hands them to the interface thread, and writes the
//! answers back, so a slow answer never holds up drawing.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use serde_json::{Map, Value};

use super::{Answer, HELLO, Hello, Request, VERSION, Welcome};

/// The longest line read, so a stray connection can't fill memory.
const LONGEST_LINE: u64 = 1 << 20;
/// How long a new connection gets to say hello.
const HELLO_TIME: Duration = Duration::from_secs(5);

/// One tool call, waiting for the interface thread to run it.
pub struct Call {
    pub tool: String,
    pub args: Map<String, Value>,
    /// Who's asking, such as "Claude Code".
    pub client: String,
    reply: Sender<Reply>,
}

impl Call {
    /// A call made here rather than over a connection, with where its answer goes.
    pub fn new(tool: &str, args: Map<String, Value>, client: &str) -> (Self, Receiver<Reply>) {
        let (reply, answers) = mpsc::channel();
        (Self { tool: tool.to_string(), args, client: client.to_string(), reply }, answers)
    }

    /// Sends the answer. A bridge that's gone doesn't need one.
    pub fn reply(self, reply: Reply) {
        let _ = self.reply.send(reply);
    }
}

pub struct Reply {
    pub ok: bool,
    pub text: String,
    /// A PNG.
    pub image: Option<Vec<u8>>,
}

impl Reply {
    pub fn text(text: impl Into<String>) -> Self {
        Self { ok: true, text: text.into(), image: None }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self { ok: false, text: text.into(), image: None }
    }

    pub fn picture(text: impl Into<String>, png: Vec<u8>) -> Self {
        Self { ok: true, text: text.into(), image: Some(png) }
    }
}

struct Connection {
    id: u64,
    client: String,
    stream: TcpStream,
}

struct Shared {
    stop: AtomicBool,
    /// The bridges connected now, for the status bar and for closing them.
    connections: Mutex<Vec<Connection>>,
    next_id: AtomicU64,
}

/// Listening, until dropped.
pub struct Listener {
    port: u16,
    calls: Receiver<Call>,
    shared: Arc<Shared>,
}

type Wake = Arc<dyn Fn() + Send + Sync>;

impl Listener {
    /// Listens on 127.0.0.1 only. `wake` is called when a call arrives or a bridge comes
    /// or goes, so the window can repaint. Port 0 takes any free port.
    pub fn start(port: u16, wake: impl Fn() + Send + Sync + 'static) -> std::io::Result<Self> {
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        let port = socket.local_addr()?.port();
        let (tx, calls) = mpsc::channel();
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            connections: Mutex::new(Vec::new()),
            next_id: AtomicU64::new(1),
        });
        let wake: Wake = Arc::new(wake);
        let accepting = shared.clone();
        std::thread::Builder::new().name("kaye mcp listener".to_string()).spawn(move || accept(socket, accepting, tx, wake))?;
        Ok(Self { port, calls, shared })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn next_call(&self) -> Option<Call> {
        self.calls.try_recv().ok()
    }

    /// The AI apps connected now, each once.
    pub fn clients(&self) -> Vec<String> {
        let mut clients: Vec<String> = Vec::new();
        for connection in self.shared.connections.lock().map(|c| c.iter().map(|c| c.client.clone()).collect::<Vec<_>>()).unwrap_or_default() {
            if !clients.contains(&connection) {
                clients.push(connection);
            }
        }
        clients
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        // Wakes the thread waiting for connections, so it sees the stop.
        let _ = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)), Duration::from_millis(500));
        if let Ok(mut connections) = self.shared.connections.lock() {
            for connection in connections.drain(..) {
                let _ = connection.stream.shutdown(Shutdown::Both);
            }
        }
    }
}

fn accept(socket: TcpListener, shared: Arc<Shared>, tx: Sender<Call>, wake: Wake) {
    for stream in socket.incoming() {
        if shared.stop.load(Ordering::SeqCst) {
            return;
        }
        let Ok(stream) = stream else {
            continue;
        };
        let (shared, tx, wake) = (shared.clone(), tx.clone(), wake.clone());
        let _ = std::thread::Builder::new().name("kaye mcp connection".to_string()).spawn(move || serve(stream, &shared, &tx, &wake));
    }
}

/// One line, or nothing once the other end has gone or sent too much at once.
fn read_line(reader: &mut impl BufRead) -> Option<String> {
    let mut line = String::new();
    let read = reader.take(LONGEST_LINE).read_line(&mut line).ok()?;
    (read > 0 && line.ends_with('\n')).then_some(line)
}

fn write_line(writer: &mut impl Write, message: &impl serde::Serialize) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(message).map_err(std::io::Error::other)?;
    line.push(b'\n');
    writer.write_all(&line)?;
    writer.flush()
}

fn serve(stream: TcpStream, shared: &Shared, tx: &Sender<Call>, wake: &Wake) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(HELLO_TIME));
    let (Ok(mut writer), Ok(reading), Ok(kept)) = (stream.try_clone(), stream.try_clone(), stream.try_clone()) else {
        return;
    };
    let mut reader = BufReader::new(reading);
    // Anything that isn't a bridge, such as a browser, gets nothing at all.
    let Some(hello) = read_line(&mut reader).and_then(|line| serde_json::from_str::<Hello>(&line).ok()) else {
        return;
    };
    if hello.hello != HELLO {
        return;
    }
    if write_line(&mut writer, &Welcome { kaye: env!("CARGO_PKG_VERSION").to_string(), version: VERSION }).is_err() || hello.version != VERSION {
        return;
    }
    let _ = stream.set_read_timeout(None);
    let id = shared.next_id.fetch_add(1, Ordering::SeqCst);
    let client = super::client_label(&hello.client, None);
    if let Ok(mut connections) = shared.connections.lock() {
        // A stop that came while this was saying hello has already closed the others.
        if shared.stop.load(Ordering::SeqCst) {
            return;
        }
        connections.push(Connection { id, client: client.clone(), stream: kept });
    }
    wake();
    while let Some(line) = read_line(&mut reader) {
        let answer = match serde_json::from_str::<Request>(&line) {
            Ok(request) => {
                let (call, answers) = Call::new(&request.tool, request.args, &client);
                if tx.send(call).is_err() {
                    break;
                }
                wake();
                match answers.recv() {
                    Ok(reply) => Answer {
                        id: request.id,
                        ok: reply.ok,
                        text: reply.text,
                        image: reply.image.map(|png| base64::engine::general_purpose::STANDARD.encode(png)),
                    },
                    Err(_) => Answer { id: request.id, ok: false, text: "Kaye stopped before it finished that.".to_string(), image: None },
                }
            }
            Err(error) => Answer { id: 0, ok: false, text: format!("Kaye couldn't read that call: {error}"), image: None },
        };
        if write_line(&mut writer, &answer).is_err() {
            break;
        }
    }
    if let Ok(mut connections) = shared.connections.lock() {
        connections.retain(|c| c.id != id);
    }
    wake();
}
