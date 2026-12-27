//! Drives a real Kaye window through `kaye --mcp`, the way Claude Code or Claude Desktop
//! would, to test the MCP tools end to end. See src/mcp/mod.rs.
//!
//! ```text
//! cargo build --features devtools
//! cargo run --features devtools --example mcp_client -- <kaye.exe> <empty folder>
//! ```
//!
//! It starts the window itself, with throwaway settings in that folder that turn AI Apps
//! on, opens samples/R15Rig.rbxm, and closes the window at the end. The window's own dev
//! script presses Ctrl+Z, Escape, Tab and Enter when this tells it to, by writing files there. The
//! pictures it takes are left in the folder to look at.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use base64::Engine;
use rmcp::model::{CallToolRequestParams, ClientConfig, Implementation};
use rmcp::service::RunningService;
use rmcp::transport::TokioChildProcess;
use rmcp::{RoleClient, ServiceExt};
use serde_json::{Value, json};

type Client = RunningService<RoleClient, ClientConfig>;

#[derive(Default)]
struct Report {
    failures: usize,
}

impl Report {
    fn check(&mut self, what: &str, ok: bool, detail: &str) {
        if ok {
            println!("PASS {what}");
        } else {
            self.failures += 1;
            println!("FAIL {what}\n     {}", detail.replace('\n', "\n     "));
        }
    }
}

struct Answer {
    ok: bool,
    text: String,
    image: Option<String>,
}

/// What's in the file the AI must not replace without asking.
const OWNERS_FILE: &[u8] = b"The owner's own file.";

/// A call that should be answered within `seconds`, so a question nobody answers fails the
/// run instead of hanging it.
async fn within(seconds: u64, answer: impl std::future::Future<Output = Answer>) -> Answer {
    tokio::time::timeout(Duration::from_secs(seconds), answer).await.unwrap_or(Answer { ok: false, text: format!("No answer within {seconds} seconds."), image: None })
}

async fn call(client: &Client, tool: &str, args: Value) -> Answer {
    let Value::Object(args) = args else {
        panic!("arguments have to be an object");
    };
    match client.call_tool(CallToolRequestParams::new(tool.to_string()).with_arguments(args)).await {
        Ok(result) => Answer {
            ok: result.is_error != Some(true),
            text: result.content.iter().filter_map(|c| c.as_text()).map(|t| t.text.clone()).collect::<Vec<_>>().join("\n"),
            image: result.content.iter().find_map(|c| c.as_image()).map(|i| i.data.clone()),
        },
        Err(error) => Answer { ok: false, text: format!("MCP error: {error}"), image: None },
    }
}

/// A bone's pose numbers on a frame, and whether it's keyed there.
async fn pose_of(client: &Client, bone: &str, frame: Option<i32>) -> Option<Value> {
    let mut args = json!({ "bones": [bone] });
    if let Some(frame) = frame {
        args["frame"] = json!(frame);
    }
    let answer = call(client, "get_pose", args).await;
    let value: Value = serde_json::from_str(&answer.text).ok()?;
    value["poses"].get(0).cloned()
}

fn number(pose: &Option<Value>, name: &str) -> f64 {
    pose.as_ref().and_then(|p| p[name].as_f64()).unwrap_or(f64::NAN)
}

async fn scene(client: &Client) -> Value {
    serde_json::from_str(&call(client, "get_scene", json!({})).await.text).unwrap_or(Value::Null)
}

fn free_port() -> u16 {
    std::net::TcpListener::bind(("127.0.0.1", 0)).and_then(|l| l.local_addr()).map(|a| a.port()).expect("no free port")
}

fn save_picture(folder: &Path, name: &str, answer: &Answer) -> Option<(u32, u32)> {
    let png = base64::engine::general_purpose::STANDARD.decode(answer.image.as_ref()?).ok()?;
    std::fs::write(folder.join(name), &png).ok()?;
    let picture = image::load_from_memory(&png).ok()?;
    Some((picture.width(), picture.height()))
}

async fn drive(exe: &Path, port: u16, folder: &Path, window: &mut Child) -> usize {
    let mut report = Report::default();
    let mut bridge = tokio::process::Command::new(exe);
    bridge.args(["--mcp", "--port", &port.to_string()]);
    let transport = TokioChildProcess::new(bridge).expect("the bridge didn't start");
    let mut info = ClientConfig::default();
    // Named as Claude Code names itself, so the top bar's label for it is tested too.
    info.client_info = Implementation::new("claude-code", "test");
    let client = info.serve(transport).await.expect("the bridge didn't answer");

    let tools = client.list_all_tools().await.map(|t| t.into_iter().map(|t| t.name.to_string()).collect::<Vec<_>>()).unwrap_or_default();
    report.check("the bridge lists every tool", tools.len() == kaye::mcp::tools::specs().len(), &format!("{tools:?}"));

    // The window takes a moment to open and bring in the rig.
    let started = Instant::now();
    let mut first = None;
    let rig = loop {
        let answer = call(&client, "get_scene", json!({})).await;
        first.get_or_insert_with(|| answer.text.clone());
        let value: Value = serde_json::from_str(&answer.text).unwrap_or(Value::Null);
        if let Some(rig) = value["objects"].get(0).and_then(|r| r["name"].as_str()) {
            break rig.to_string();
        }
        if started.elapsed() > Duration::from_secs(120) {
            report.check("the window opens with the rig", false, &answer.text);
            return report.failures;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    let first = first.unwrap_or_default();
    report.check("before the window listens, a call says Kaye isn't open", first.contains("isn't open") || first.contains("\"objects\""), &first);
    println!("     rig: {rig}");

    // One call is one undo step: Ctrl+Z in the window takes all of it back.
    let before = pose_of(&client, "Neck", None).await;
    let answer = call(&client, "set_pose", json!({ "poses": [{ "bone": "Neck", "ry": 45 }] })).await;
    report.check("set_pose poses and keys", answer.ok && answer.text.contains("keyed it"), &answer.text);
    let after = pose_of(&client, "Neck", None).await;
    report.check("the neck turned to 45 degrees, with a key", (number(&after, "ry") - 45.0).abs() < 0.01 && after.as_ref().is_some_and(|p| p["keyed"] == true), &format!("{after:?}"));
    std::fs::write(folder.join("undo.flag"), "").unwrap();
    let mut undone = None;
    let waited = Instant::now();
    while waited.elapsed() < Duration::from_secs(20) {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let now = pose_of(&client, "Neck", None).await;
        if (number(&now, "ry") - number(&before, "ry")).abs() < 0.01 {
            undone = now;
            break;
        }
    }
    report.check("one Ctrl+Z in the window takes back the whole call", undone.as_ref().is_some_and(|p| p["keyed"] == before.as_ref().map_or(json!(false), |b| b["keyed"].clone())), &format!("before {before:?}, after undo {undone:?}"));

    // Mistakes come back as plain messages.
    let answer = call(&client, "set_pose", json!({ "poses": [{ "bone": "Tail", "rx": 10 }] })).await;
    report.check("a wrong bone says which bones there are", !answer.ok && answer.text.contains("no bone called \"Tail\"") && answer.text.contains("LeftShoulder"), &answer.text);
    let answer = call(&client, "go_to_frame", json!({ "frame": 5_000_000 })).await;
    report.check("a frame out of reach says so", !answer.ok && answer.text.contains("out of reach"), &answer.text);
    let answer = call(&client, "insert_key", json!({ "frame": 2.5 })).await;
    report.check("half a frame says frames are whole", !answer.ok && answer.text.contains("whole number"), &answer.text);
    let answer = call(&client, "set_pose", json!({ "poses": [{ "bone": "Neck", "rotation": 10 }] })).await;
    report.check("an argument a tool doesn't take says what it does take", !answer.ok && answer.text.contains("rx"), &answer.text);

    // Posing on another frame, keys and easing.
    let answer = call(&client, "set_pose", json!({ "frame": 10, "poses": [{ "bone": "LeftShoulder", "rx": 60 }, { "bone": "LeftElbow", "rx": 45 }] })).await;
    report.check("set_pose on frame 10", answer.ok, &answer.text);
    let shoulder = pose_of(&client, "LeftShoulder", Some(10)).await;
    report.check("the shoulder is at 60 degrees on frame 10, keyed", (number(&shoulder, "rx") - 60.0).abs() < 0.01 && shoulder.as_ref().is_some_and(|p| p["keyed"] == true), &format!("{shoulder:?}"));
    let answer = call(&client, "insert_key", json!({ "frame": 0 })).await;
    report.check("insert_key keys the whole rig on frame 0", answer.ok && answer.text.contains("frame 0"), &answer.text);
    let answer = call(&client, "set_easing", json!({ "style": "Quad", "direction": "Out", "frame": 10 })).await;
    report.check("set_easing sets frame 10's keys to Quad Out", answer.ok && answer.text.contains("Quad Out"), &answer.text);
    let answer = call(&client, "set_range", json!({ "end": 40, "fps": 30, "looping": true })).await;
    report.check("set_range", answer.ok && answer.text.contains("to 40 at 30 fps, looping"), &answer.text);
    let value = scene(&client).await;
    // insert_key went to frame 0.
    report.check("get_scene shows the new range, and frame 0", value["objects"][0]["end"] == 40 && value["objects"][0]["looping"] == true && value["frame"] == 0, &value.to_string());

    // Mirroring.
    let answer = call(&client, "mirror_pose", json!({ "bones": ["LeftShoulder"], "frame": 10 })).await;
    report.check("mirror_pose copies the left shoulder across", answer.ok && answer.text.contains("RightShoulder"), &answer.text);
    let right = pose_of(&client, "RightShoulder", Some(10)).await;
    let turned = number(&right, "rx").abs() + number(&right, "ry").abs() + number(&right, "rz").abs();
    report.check("the right shoulder took a turn and a key", turned > 30.0 && right.as_ref().is_some_and(|p| p["keyed"] == true), &format!("{right:?}"));

    // Animations.
    let first_animation = scene(&client).await["objects"][0]["playing"].as_str().unwrap_or_default().to_string();
    let answer = call(&client, "add_animation", json!({ "name": "Wave" })).await;
    report.check("add_animation", answer.ok && answer.text.contains("\"Wave\""), &answer.text);
    let answer = call(&client, "rename_animation", json!({ "name": "Wave Hello" })).await;
    report.check("rename_animation", answer.ok && answer.text.contains("Wave Hello"), &answer.text);
    let value = scene(&client).await;
    report.check("get_scene shows the new animation playing", value["objects"][0]["playing"] == "Wave Hello", &value.to_string());
    let answer = call(&client, "switch_animation", json!({ "animation": first_animation })).await;
    report.check("switch_animation goes back", answer.ok, &answer.text);
    let shoulder = pose_of(&client, "LeftShoulder", Some(10)).await;
    report.check("the first animation's keys are back", (number(&shoulder, "rx") - 60.0).abs() < 0.01, &format!("{shoulder:?}"));
    let answer = call(&client, "switch_animation", json!({ "animation": "Run" })).await;
    report.check("a wrong animation says which there are", !answer.ok && answer.text.contains("Wave Hello"), &answer.text);

    // IK.
    let answer = call(&client, "add_modifier", json!({ "bone": "LeftWrist", "kind": "ik" })).await;
    report.check("add_modifier ik", answer.ok && answer.text.contains("LeftWrist IK"), &answer.text);
    let answer = call(&client, "add_modifier", json!({ "bone": "LeftWrist", "kind": "ik" })).await;
    report.check("add_modifier again says it has IK already", !answer.ok && answer.text.contains("already"), &answer.text);
    let answer = call(&client, "set_pose", json!({ "frame": 20, "poses": [{ "bone": "LeftWrist IK", "y": 1.5 }] })).await;
    report.check("posing the IK target", answer.ok, &answer.text);
    let answer = call(&client, "bake_modifiers", json!({})).await;
    report.check("bake_modifiers", answer.ok && answer.text.contains("LeftWrist"), &answer.text);
    let bones = call(&client, "list_bones", json!({})).await;
    report.check("the IK target is gone after baking", bones.ok && !bones.text.contains("LeftWrist IK"), &bones.text);
    let listed: Value = serde_json::from_str(&bones.text).unwrap_or(Value::Null);
    for bone in listed["bones"].as_array().into_iter().flatten().filter(|b| ["LeftShoulder", "LeftElbow", "LeftHip", "LeftKnee", "Neck", "Waist"].contains(&b["name"].as_str().unwrap_or_default())) {
        println!("     {} axes {}", bone["name"], bone["axes"]);
    }

    // Pictures, which leave Kaye on the frame it was on.
    let frame = scene(&client).await["frame"].clone();
    let answer = call(&client, "view_picture", json!({ "view": "front", "frame": 10 })).await;
    let size = save_picture(folder, "front.png", &answer);
    report.check("view_picture gives a 768 by 768 front view", answer.ok && size == Some((768, 768)), &answer.text);
    let answer = call(&client, "view_picture", json!({ "frame": 10, "size": 512 })).await;
    let size = save_picture(folder, "three_quarter.png", &answer);
    report.check("view_picture gives a 512 by 512 three-quarter view", answer.ok && size == Some((512, 512)), &answer.text);
    let answer = call(&client, "view_picture", json!({ "view": "current", "size": 600 })).await;
    let size = save_picture(folder, "current.png", &answer);
    report.check("view_picture gives the owner's wide view, 600 across", answer.ok && size.is_some_and(|(w, h)| w == 600 && h < w), &answer.text);
    let value = scene(&client).await;
    report.check("taking pictures leaves Kaye's frame alone", value["frame"] == frame && frame == 20, &value.to_string());

    // The workspace: a part, a camera that moves, and what the window does.
    let answer = call(&client, "add_object", json!({ "kind": "block", "name": "Crate", "position": [6, 1, 0], "color": "#c08040" })).await;
    report.check("add_object spawns a part", answer.ok && answer.text.contains("Crate"), &answer.text);
    let answer = call(&client, "set_object", json!({ "object": "Crate", "position": [6, 3, 0], "rotation": [0, 30, 0] })).await;
    report.check("set_object moves it", answer.ok, &answer.text);
    let answer = call(&client, "add_object", json!({ "kind": "camera", "name": "Shot", "position": [0, 4, 14], "look_at": [0, 3, 0], "fov": 50, "key": true, "frame": 0 })).await;
    report.check("add_object spawns a keyed camera", answer.ok && answer.text.contains("keyed on frame 0"), &answer.text);
    let answer = call(&client, "set_object", json!({ "object": "Shot", "position": [12, 4, 6], "look_at": [0, 3, 0], "fov": 35, "key": true, "frame": 40 })).await;
    report.check("and keys it again further on", answer.ok, &answer.text);
    let answer = call(&client, "view_picture", json!({ "camera": "Shot", "frame": 20 })).await;
    let size = save_picture(folder, "through_camera.png", &answer);
    report.check("view_picture through the camera, framed as it is", answer.ok && size.is_some_and(|(w, h)| w == 768 && h < w), &answer.text);
    let answer = call(&client, "set_view", json!({ "camera": "Shot", "camera_preview": true, "view": "front" })).await;
    report.check("set_view previews the camera", answer.ok && answer.text.contains("previewing Shot"), &answer.text);
    let answer = call(&client, "select", json!({ "objects": ["Crate"] })).await;
    report.check("select picks the part in the window", answer.ok && answer.text == "Selected Crate.", &answer.text);
    let answer = call(&client, "change_settings", json!({ "changes": { "viewport": { "show_grid": false } } })).await;
    report.check("change_settings", answer.ok && answer.text.contains("viewport.show_grid"), &answer.text);
    let answer = call(&client, "get_settings", json!({ "section": "viewport" })).await;
    report.check("get_settings reads the change back", answer.ok && answer.text.contains("\"show_grid\": false"), &answer.text);
    let answer = call(&client, "change_settings", json!({ "changes": { "system": { "ai_port": 1 } } })).await;
    report.check("change_settings leaves how it's connected alone", !answer.ok, &answer.text);
    let answer = call(&client, "undo", json!({})).await;
    report.check("undo takes back the camera's last key", answer.ok && answer.text.starts_with("Undid"), &answer.text);
    let answer = call(&client, "redo", json!({})).await;
    report.check("redo puts it back", answer.ok && answer.text.starts_with("Redid"), &answer.text);
    let answer = call(&client, "delete_objects", json!({ "objects": ["Crate", "Shot"] })).await;
    report.check("delete_objects", answer.ok, &answer.text);
    let answer = call(&client, "change_settings", json!({ "changes": { "viewport": { "show_grid": true } } })).await;
    report.check("change_settings back", answer.ok, &answer.text);

    // Files, and asking before replacing one.
    let project = folder.join("test.kaye");
    let answer = call(&client, "save_project", json!({ "path": project })).await;
    report.check("save_project", answer.ok && project.exists(), &answer.text);
    let rbxm = folder.join("rig.rbxm");
    let answer = call(&client, "export_rbxm", json!({ "path": rbxm })).await;
    report.check("export_rbxm writes the rig", answer.ok && rbxm.exists(), &answer.text);
    let animations = folder.join("animations.rbxm");
    let answer = call(&client, "export_rbxm", json!({ "path": animations, "what": "animations" })).await;
    report.check("export_rbxm writes the animations", answer.ok && animations.exists(), &answer.text);
    let answer = call(&client, "save_project", json!({ "path": "test.kaye" })).await;
    report.check("a path that isn't full says so", !answer.ok && answer.text.contains("isn't a full path"), &answer.text);
    let value = scene(&client).await;
    report.check("get_scene names the project file", value["project"].as_str().is_some_and(|p| p.ends_with("test.kaye")), &value.to_string());
    let answer = within(20, call(&client, "save_project", json!({}))).await;
    report.check("a file the AI made is saved again without asking", answer.ok, &answer.text);

    // A file that was there before: the window asks its owner, and the script answers
    // with Escape, which is Don't Replace.
    let owners = folder.join("owners.rbxm");
    std::fs::write(folder.join("ask.flag"), "").unwrap();
    let answer = within(60, call(&client, "export_rbxm", json!({ "path": owners }))).await;
    report.check("replacing the owner's file asks first, and they can say no", !answer.ok && answer.text.contains("chose not to replace"), &answer.text);
    report.check("so their file wasn't touched", std::fs::read(&owners).ok().as_deref() == Some(OWNERS_FILE), "");
    // Then Tab and Enter, which is Replace.
    std::fs::write(folder.join("replace.flag"), "").unwrap();
    let answer = within(60, call(&client, "export_rbxm", json!({ "path": owners }))).await;
    report.check("when the owner says Replace, it's written", answer.ok && std::fs::read(&owners).is_ok_and(|b| b.starts_with(b"<roblox!")), &answer.text);
    let answer = within(20, call(&client, "export_rbxm", json!({ "path": owners, "what": "animation" }))).await;
    report.check("and it isn't asked about again", answer.ok, &answer.text);

    // Closing the window.
    std::fs::write(folder.join("quit.flag"), "").unwrap();
    let waited = Instant::now();
    while window.try_wait().ok().flatten().is_none() && waited.elapsed() < Duration::from_secs(30) {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let answer = call(&client, "get_scene", json!({})).await;
    report.check("with the window closed, a call says Kaye isn't open", !answer.ok && answer.text.contains("isn't open"), &answer.text);
    let _ = client.cancel().await;
    report.failures
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [exe, folder] = args.as_slice() else {
        eprintln!("usage: mcp_client <kaye.exe built with devtools> <empty folder>");
        std::process::exit(2);
    };
    let (exe, folder) = (PathBuf::from(exe), PathBuf::from(folder));
    std::fs::create_dir_all(&folder).expect("the folder couldn't be made");
    for old in ["undo.flag", "ask.flag", "replace.flag", "quit.flag", "test.kaye", "rig.rbxm", "animations.rbxm"] {
        let _ = std::fs::remove_file(folder.join(old));
    }
    std::fs::write(folder.join("owners.rbxm"), OWNERS_FILE).unwrap();
    let port = free_port();
    let settings = folder.join("settings.json");
    std::fs::write(&settings, json!({ "system": { "ai_apps": true, "ai_port": port, "roblox_api_key": "test" } }).to_string()).unwrap();
    let flag = |name: &str| folder.join(name).display().to_string();
    let script = folder.join("script.txt");
    let lines = [
        "wait 200".to_string(),
        format!("waitfile {}", flag("undo.flag")),
        "key Z ctrl".to_string(),
        "wait 30".to_string(),
        format!("shot {}", flag("connected.png")),
        format!("waitfile {}", flag("ask.flag")),
        "wait 150".to_string(),
        format!("shot {}", flag("asking.png")),
        "key Escape".to_string(),
        format!("waitfile {}", flag("replace.flag")),
        "wait 150".to_string(),
        // Replace comes first, so Tab gets to it first.
        "key Tab".to_string(),
        "key Enter".to_string(),
        format!("waitfile {}", flag("quit.flag")),
        "quit".to_string(),
    ];
    std::fs::write(&script, lines.join("\n") + "\n").unwrap();
    let rig = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join("R15Rig.rbxm");
    let log = std::fs::File::create(folder.join("window.log")).unwrap();
    let mut window = Command::new(&exe)
        .arg(&rig)
        .env("KAYE_SETTINGS", &settings)
        .env("KAYE_DEV_SCRIPT", &script)
        .stdout(Stdio::from(log.try_clone().unwrap()))
        .stderr(Stdio::from(log))
        .spawn()
        .expect("Kaye didn't start");
    println!("     window {} on port {port}", window.id());
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let failures = runtime.block_on(drive(&exe, port, &folder, &mut window));
    if window.try_wait().ok().flatten().is_none() {
        let _ = window.kill();
    }
    println!("{}", if failures == 0 { "All passed.".to_string() } else { format!("{failures} failed.") });
    std::process::exit(i32::from(failures > 0));
}
