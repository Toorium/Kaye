//! MCP, so an AI app such as Claude Code or Claude Desktop can work in Kaye.
//!
//! The AI app starts `kaye --mcp`, the bridge in `bridge.rs`, which speaks MCP over its
//! standard input and output. The bridge hands each tool call to the open Kaye window,
//! which listens on 127.0.0.1 only, and only once Preferences > System > AI Apps is on, see
//! `listener.rs`. The window runs each call on a plugin `Workspace` as one undo step, see
//! `tools.rs`, so the owner sees everything happen and can take any of it back. With no
//! window open, a call only gets a message saying so.
//!
//! Between the bridge and the window, each message is one line of JSON. The bridge opens
//! with a hello, which also keeps out web pages, since a browser can only send HTTP:
//!
//! ```text
//! {"hello":"kaye-mcp","version":1,"client":"Claude Code"}
//! ```
//!
//! The window answers with its own hello, then each call gets one answer, in order:
//!
//! ```text
//! {"id":1,"tool":"set_pose","args":{"poses":[{"bone":"Neck","ry":30}]}}
//! {"id":1,"ok":true,"text":"Posed Neck on frame 0 and keyed it."}
//! ```
//!
//! A picture comes as a PNG in base64, in `image`.

#[cfg(not(target_os = "android"))]
pub mod bridge;
pub mod listener;
pub mod tools;

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The port the window listens on unless Preferences says otherwise.
pub const DEFAULT_PORT: u16 = 45_293;
/// What a bridge's hello starts with.
pub const HELLO: &str = "kaye-mcp";
/// Goes up whenever the bridge and the window stop understanding each other.
pub const VERSION: u32 = 1;

/// The first line on a connection, from the bridge.
#[derive(Debug, Serialize, Deserialize)]
pub struct Hello {
    pub hello: String,
    pub version: u32,
    /// The AI app, such as "Claude Code", for the status bar.
    #[serde(default)]
    pub client: String,
}

/// The window's answer to a hello.
#[derive(Debug, Serialize, Deserialize)]
pub struct Welcome {
    pub kaye: String,
    pub version: u32,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    pub tool: String,
    #[serde(default)]
    pub args: Map<String, Value>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Answer {
    pub id: u64,
    pub ok: bool,
    pub text: String,
    /// A PNG, in base64.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

/// What the status bar calls an AI app, from the name and title it gives itself.
pub fn client_label(name: &str, title: Option<&str>) -> String {
    let known = match name {
        "claude-code" => Some("Claude Code"),
        "claude-ai" => Some("Claude"),
        "codex-mcp-client" => Some("Codex"),
        _ => None,
    };
    let label = known.map(str::to_string).or_else(|| title.map(str::to_string)).unwrap_or_else(|| name.to_string());
    let label: String = label.trim().chars().filter(|c| !c.is_control()).take(40).collect();
    if label.is_empty() { "An AI app".to_string() } else { label }
}

/// The command line that starts the bridge, past the program itself.
fn bridge_args(port: u16) -> Vec<String> {
    let mut args = vec!["--mcp".to_string()];
    if port != DEFAULT_PORT {
        args.extend(["--port".to_string(), port.to_string()]);
    }
    args
}

/// The command that adds Kaye to Claude Code, for every project.
pub fn claude_code_setup(exe: &Path, port: u16) -> String {
    format!("claude mcp add --scope user kaye -- \"{}\" {}", exe.display(), bridge_args(port).join(" "))
}

/// What goes in Claude Desktop's `claude_desktop_config.json`.
pub fn claude_desktop_setup(exe: &Path, port: u16) -> String {
    let setup = serde_json::json!({
        "mcpServers": {
            "kaye": {
                "command": exe.display().to_string(),
                "args": bridge_args(port),
            }
        }
    });
    serde_json::to_string_pretty(&setup).unwrap_or_default()
}

/// What goes in Codex's `config.toml`, which the ChatGPT app, the Codex CLI and Codex in editors all read.
pub fn codex_setup(exe: &Path, port: u16) -> String {
    let args: Vec<String> = bridge_args(port).iter().map(|a| toml_string(a)).collect();
    format!("[mcp_servers.kaye]\ncommand = {}\nargs = [{}]\n", toml_string(&exe.display().to_string()), args.join(", "))
}

/// A TOML string: single quotes where nothing needs escaping, as a Windows path never does, and double quotes otherwise.
fn toml_string(text: &str) -> String {
    if !text.contains('\'') && !text.chars().any(char::is_control) {
        return format!("'{text}'");
    }
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The port given after `--port`, if any.
pub fn port_from(args: &[String]) -> Option<u16> {
    let at = args.iter().position(|a| a == "--port")?;
    args.get(at + 1)?.parse().ok()
}
