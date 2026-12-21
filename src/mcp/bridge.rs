//! `kaye --mcp`, what an AI app starts. It speaks MCP over standard input and output, and
//! hands each tool call to the open Kaye window, see `mcp`. It keeps one connection to the
//! window, made as soon as the AI app says hello and made again whenever the window comes
//! back, so the window's status bar can show who's connected.

use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation, InitializeRequestParams, InitializeResult, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt};
use serde_json::{Map, Value};

use super::tools::{self, Kind};
use super::{Answer, HELLO, Hello, Request, VERSION, Welcome};

/// How often a bridge with no window tries again.
const RETRY: Duration = Duration::from_secs(2);
/// How long the window gets to answer a hello.
const WELCOME_TIME: Duration = Duration::from_secs(5);

/// Said when there's no window to hand a call to.
fn not_open(port: u16) -> String {
    format!("Kaye isn't open, or its AI Apps switch is off. Ask the owner to open Kaye and turn on Preferences > System > AI Apps (it listens on port {port}).")
}

/// Runs the bridge until the AI app closes it, then ends the program.
pub fn run(args: &[String]) -> ! {
    let port = super::port_from(args).unwrap_or(super::DEFAULT_PORT);
    let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("kaye --mcp couldn't start: {error}");
            std::process::exit(1);
        }
    };
    let bridge = Bridge { link: Arc::new(Link::new(port)) };
    let served = runtime.block_on(async move {
        let service = bridge.serve(rmcp::transport::stdio()).await.map_err(|e| e.to_string())?;
        service.waiting().await.map_err(|e| e.to_string())?;
        Ok::<(), String>(())
    });
    // A read of standard input can't be called off, so waiting for the runtime to wind down
    // could wait forever.
    match served {
        Ok(()) => std::process::exit(0),
        Err(error) => {
            eprintln!("kaye --mcp stopped: {error}");
            std::process::exit(1)
        }
    }
}

struct Connected {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
}

impl Connected {
    fn send(&mut self, request: &Request) -> std::io::Result<()> {
        let mut line = serde_json::to_vec(request).map_err(std::io::Error::other)?;
        line.push(b'\n');
        self.writer.write_all(&line)?;
        self.writer.flush()
    }

    fn receive(&mut self) -> std::io::Result<Answer> {
        let mut line = String::new();
        if self.reader.read_line(&mut line)? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        serde_json::from_str(&line).map_err(std::io::Error::other)
    }

    /// Whether the window has closed its end, found without waiting.
    fn is_closed(&self) -> bool {
        let stream = self.reader.get_ref();
        if stream.set_nonblocking(true).is_err() {
            return true;
        }
        let mut byte = [0; 1];
        let closed = match stream.peek(&mut byte) {
            Ok(0) => true,
            Ok(_) => false,
            Err(e) => e.kind() != std::io::ErrorKind::WouldBlock,
        };
        closed || stream.set_nonblocking(false).is_err()
    }
}

/// The connection to the window, shared by every call.
struct Link {
    port: u16,
    /// The AI app, once it has said who it is.
    client: Mutex<String>,
    connection: Mutex<Option<Connected>>,
    next_id: AtomicU64,
    keeping: Once,
}

impl Link {
    fn new(port: u16) -> Self {
        Self {
            port,
            client: Mutex::new("An AI app".to_string()),
            connection: Mutex::new(None),
            next_id: AtomicU64::new(1),
            keeping: Once::new(),
        }
    }

    fn connect(&self) -> std::io::Result<Connected> {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
        let stream = TcpStream::connect_timeout(&address, Duration::from_secs(1))?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(WELCOME_TIME))?;
        let client = self.client.lock().map(|c| c.clone()).unwrap_or_default();
        let mut hello = serde_json::to_vec(&Hello { hello: HELLO.to_string(), version: VERSION, client }).map_err(std::io::Error::other)?;
        hello.push(b'\n');
        let mut writer = stream.try_clone()?;
        writer.write_all(&hello)?;
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let welcome: Welcome = serde_json::from_str(&line).map_err(std::io::Error::other)?;
        if welcome.version != VERSION {
            let message = format!("The open Kaye window is version {}, which can't work with this one. Use Copy Setup in that window to connect it again.", welcome.kaye);
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, message));
        }
        reader.get_ref().set_read_timeout(None)?;
        Ok(Connected { reader, writer })
    }

    /// Keeps a connection open from now on, so the window shows the AI app is there.
    fn keep_connected(self: &Arc<Self>) {
        let link = self.clone();
        self.keeping.call_once(move || {
            let _ = std::thread::Builder::new().name("kaye mcp link".to_string()).spawn(move || {
                loop {
                    if let Ok(mut connection) = link.connection.lock() {
                        if connection.as_ref().is_some_and(Connected::is_closed) {
                            *connection = None;
                        }
                        if connection.is_none() {
                            *connection = link.connect().ok();
                        }
                    }
                    std::thread::sleep(RETRY);
                }
            });
        });
    }

    /// Hands a call to the window and waits for its answer, which may take a while if it
    /// has to ask its owner something.
    fn call(&self, tool: &str, args: Map<String, Value>) -> Result<Answer, String> {
        let mut connection = self.connection.lock().map_err(|_| "Kaye's MCP bridge broke.".to_string())?;
        let request = Request { id: self.next_id.fetch_add(1, Ordering::SeqCst), tool: tool.to_string(), args };
        // A connection kept from before may be to a window that has closed since. One that
        // closed shows it without waiting, and a call that can't even be sent gets one more go
        // on a new connection.
        let mut sent = false;
        for _ in 0..2 {
            if connection.as_ref().is_some_and(Connected::is_closed) {
                *connection = None;
            }
            if connection.is_none() {
                *connection = Some(self.connect().map_err(|e| if e.kind() == std::io::ErrorKind::InvalidData { e.to_string() } else { not_open(self.port) })?);
            }
            if connection.as_mut().is_some_and(|c| c.send(&request).is_ok()) {
                sent = true;
                break;
            }
            *connection = None;
        }
        if !sent {
            return Err(not_open(self.port));
        }
        let answer = connection.as_mut().map(Connected::receive);
        match answer {
            Some(Ok(answer)) if answer.id == request.id => Ok(answer),
            Some(Ok(answer)) => {
                *connection = None;
                Err(format!("Kaye answered something else: {}", answer.text))
            }
            _ => {
                *connection = None;
                Err("Kaye closed before it answered, so that may or may not have happened. Check with get_scene once it's open again.".to_string())
            }
        }
    }
}

#[derive(Clone)]
struct Bridge {
    link: Arc<Link>,
}

fn tool(spec: &tools::Spec) -> Tool {
    let schema = match &spec.schema {
        Value::Object(schema) => schema.clone(),
        _ => Map::new(),
    };
    let annotations = match spec.kind {
        Kind::Look => ToolAnnotations::new().read_only(true).open_world(false),
        Kind::Change => ToolAnnotations::new().read_only(false).destructive(false).open_world(false),
        Kind::Write => ToolAnnotations::new().read_only(false).destructive(true).open_world(false),
        Kind::Window => ToolAnnotations::new().read_only(false).destructive(false).open_world(false),
    };
    Tool::new(spec.name, spec.description, Arc::new(schema)).with_title(spec.title).with_annotations(annotations)
}

impl ServerHandler for Bridge {
    fn get_info(&self) -> ServerConfig {
        InitializeResult::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("kaye", env!("CARGO_PKG_VERSION")))
            .with_instructions(tools::INSTRUCTIONS)
    }

    async fn initialize(&self, request: InitializeRequestParams, context: RequestContext<RoleServer>) -> Result<InitializeResult, ErrorData> {
        if let Ok(mut client) = self.link.client.lock() {
            *client = super::client_label(&request.client_info.name, request.client_info.title.as_deref());
        }
        context.peer.set_peer_info(request.clone());
        self.link.keep_connected();
        self.negotiate_initialize(&request)
    }

    async fn list_tools(&self, _request: Option<PaginatedRequestParams>, _context: RequestContext<RoleServer>) -> Result<ListToolsResult, ErrorData> {
        self.link.keep_connected();
        Ok(ListToolsResult::with_all_items(tools::specs().iter().map(tool).collect()))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        tools::spec(name).map(|spec| tool(&spec))
    }

    async fn call_tool(&self, request: CallToolRequestParams, _context: RequestContext<RoleServer>) -> Result<CallToolResponse, ErrorData> {
        let name = request.name.to_string();
        if tools::spec(&name).is_none() {
            return Err(ErrorData::invalid_params(format!("Kaye has no tool called {name}."), None));
        }
        self.link.keep_connected();
        let (link, args) = (self.link.clone(), request.arguments.unwrap_or_default());
        let answer = tokio::task::spawn_blocking(move || link.call(&name, args)).await.map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        let result = match answer {
            Ok(answer) => {
                let mut content = vec![ContentBlock::text(answer.text)];
                if let Some(image) = answer.image {
                    content.push(ContentBlock::image(image, "image/png"));
                }
                if answer.ok { CallToolResult::success(content) } else { CallToolResult::error(content) }
            }
            Err(message) => CallToolResult::error(vec![ContentBlock::text(message)]),
        };
        Ok(result.into())
    }
}
