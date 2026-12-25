//! Stands in for Roblox, for trying Publish to Roblox without publishing anything. A `devtools`
//! build talks to it when `KAYE_ROBLOX_URL` is the address it prints.
//!
//!   cargo run --example roblox_server -- [port] [times it's asked before it's done] [answer]
//!
//! The answer is `good`, `old-key` for a key that can't publish, or `refused`.

#[allow(dead_code)]
#[path = "../tests/support/roblox.rs"]
mod roblox;

use std::sync::{Arc, Mutex};

use serde_json::json;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let port = args.first().and_then(|p| p.parse().ok()).unwrap_or(8766);
    let waits = args.get(1).and_then(|w| w.parse().ok()).unwrap_or(3);
    let answer = args.get(2).cloned().unwrap_or_else(|| "good".to_string());
    let day = roblox::good_day(waits, Arc::new(Mutex::new(Vec::new())));
    let address = roblox::serve(port, move |request| {
        let mut reply = day(request);
        // Signing in, which works every time here.
        match request.path.as_str() {
            "/oauth/v1/token" => return (200, json!({ "access_token": "access", "refresh_token": "refresh", "expires_in": 899, "scope": "openid profile asset:read asset:write legacy-asset:manage" })),
            "/oauth/v1/userinfo" => return (200, json!({ "sub": roblox::USER.to_string(), "preferred_username": "BuilderSomeone" })),
            "/oauth/v1/token/revoke" => return (200, json!(null)),
            _ => {}
        }
        match answer.as_str() {
            "old-key" if request.path.contains("introspect") => {
                reply.1["scopes"] = json!([{ "name": "legacy-asset", "operations": ["manage"] }]);
            }
            "refused" if request.path.ends_with("/assets") => reply = (400, json!({ "code": "INVALID_ARGUMENT", "message": "AssetType is not supported." })),
            _ => {}
        }
        println!("{} {} {}", reply.0, request.method, request.path);
        for (headers, content) in request.form() {
            if headers.contains("filename") {
                println!("   {} bytes", content.len());
            } else {
                println!("   {}", String::from_utf8_lossy(&content));
            }
        }
        reply
    });
    println!("Standing in for Roblox at {address}");
    loop {
        std::thread::park();
    }
}
