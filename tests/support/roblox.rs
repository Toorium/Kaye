//! A stand-in for the parts of Roblox that Publish to Roblox talks to, so it can be tried with
//! no key and nothing going up. Only this computer can reach it.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

#[derive(Clone, Debug, Default)]
pub struct Request {
    pub method: String,
    pub path: String,
    /// Names are in lower case.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[allow(dead_code)]
impl Request {
    pub fn header(&self, name: &str) -> &str {
        self.headers.iter().find(|(n, _)| n == name).map_or("", |(_, value)| value)
    }

    /// The parts of a form, as their headers and what's in them.
    pub fn form(&self) -> Vec<(String, Vec<u8>)> {
        let Some(boundary) = self.header("content-type").split("boundary=").nth(1) else { return Vec::new() };
        let (first, next) = (format!("--{boundary}\r\n"), format!("\r\n--{boundary}"));
        assert!(self.body.starts_with(first.as_bytes()), "a form starts with its boundary");
        let mut rest = &self.body[first.len()..];
        let mut parts = Vec::new();
        while let Some(end) = find(rest, next.as_bytes()) {
            let split = find(rest, b"\r\n\r\n").expect("headers end with an empty line");
            parts.push((String::from_utf8_lossy(&rest[..split]).into_owned(), rest[split + 4..end].to_vec()));
            rest = &rest[end + next.len()..];
            if rest.starts_with(b"--") {
                break;
            }
            rest = &rest[2..];
        }
        parts
    }
}

#[allow(dead_code)]
fn find(all: &[u8], wanted: &[u8]) -> Option<usize> {
    all.windows(wanted.len()).position(|w| w == wanted)
}

/// Answers every request with a status and a body, and returns its address.
pub fn serve(port: u16, answer: impl Fn(&Request) -> (u16, Value) + Send + Sync + 'static) -> String {
    let listener = TcpListener::bind(("127.0.0.1", port)).expect("that port is taken");
    let address = format!("http://{}", listener.local_addr().unwrap());
    let answer = Arc::new(answer);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let answer = answer.clone();
            std::thread::spawn(move || talk(stream, &*answer));
        }
    });
    address
}

fn talk(mut stream: TcpStream, answer: &dyn Fn(&Request) -> (u16, Value)) {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).unwrap_or(0) == 0 {
            return;
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let mut lines = head.lines();
    let mut first = lines.next().unwrap_or_default().split_whitespace().map(str::to_string);
    let mut request = Request { method: first.next().unwrap_or_default(), path: first.next().unwrap_or_default(), ..Request::default() };
    request.headers = lines.filter_map(|line| line.split_once(':')).map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_string())).collect();
    request.body = vec![0; request.header("content-length").parse().unwrap_or(0)];
    if stream.read_exact(&mut request.body).is_err() {
        return;
    }
    let (status, body) = answer(&request);
    let body = body.to_string();
    let _ = write!(stream, "HTTP/1.1 {status} Answer\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
}

pub const USER: u64 = 1234;
pub const GROUP: u64 = 77;
pub const NEW_ID: u64 = 90071992547;

/// What a key that can publish looks like.
pub fn good_key() -> Value {
    json!({
        "name": "Kaye",
        "authorizedUserId": USER,
        "scopes": [
            { "name": "legacy-asset", "operations": ["manage"] },
            { "name": "asset", "operations": ["read", "write"], "groupIds": ["*"], "userIds": ["*"] },
        ],
        "enabled": true,
        "expired": false,
        "expirationTimeUtc": null,
    })
}

pub fn finished() -> Value {
    json!({
        "path": "operations/abc-1",
        "done": true,
        "response": {
            "@type": "type.googleapis.com/roblox.open_cloud.assets.v1.Asset",
            "path": format!("assets/{NEW_ID}"),
            "revisionId": "1",
            "assetId": NEW_ID.to_string(),
            "assetType": "Animation",
            "moderationResult": { "moderationState": "Approved" },
        },
    })
}

/// Roblox on a good day: the key is fine, and an upload is done after being asked about it
/// `waits` times. Every request is kept in `seen`.
pub fn good_day(waits: usize, seen: Arc<Mutex<Vec<Request>>>) -> impl Fn(&Request) -> (u16, Value) + Send + Sync + 'static {
    move |request| {
        let mut seen = seen.lock().unwrap();
        seen.push(request.clone());
        let asked = seen.iter().filter(|r| r.path.contains("/operations/")).count();
        match (request.method.as_str(), request.path.as_str()) {
            ("POST", "/api-keys/v1/introspect") => (200, good_key()),
            ("GET", path) if path.ends_with("/groups/roles") => {
                let group = |id: u64, name: &str, rank: u64| json!({ "group": { "id": id, "name": name }, "role": { "id": 1, "name": "Role", "rank": rank } });
                (200, json!({ "data": [group(5, "Fans of Boxes", 1), group(GROUP, "Swing Studio", 255), group(6, "Builders Club", 100)] }))
            }
            ("POST", "/assets/v1/assets") => (200, json!({ "path": "operations/abc-1" })),
            ("GET", "/assets/v1/operations/abc-1") if asked <= waits => (200, json!({ "path": "operations/abc-1", "done": false })),
            ("GET", "/assets/v1/operations/abc-1") => (200, finished()),
            _ => (404, json!({ "errors": [{ "code": 0, "message": "NotFound" }] })),
        }
    }
}
