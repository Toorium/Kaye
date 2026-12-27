//! MCP: the tools AI apps call, run on a real rig, and the window's listener over TCP.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kaye::animation::{Animation, EaseDirection, EaseStyle};
use kaye::camera::ViewPreset;
use kaye::export::Pack;
use kaye::import::import_file;
use kaye::mcp::listener::{Listener, Reply};
use kaye::mcp::tools::{self, Kind, Outcome, View};
use kaye::mcp::{self, Answer, Request};
use kaye::plugins::Workspace;
use serde_json::{Value, json};

fn workspace() -> Workspace {
    let scene = import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/R15Rig.rbxm")).unwrap().scene;
    Workspace { scene, animation: Animation::default(), rig: Some(0), ..Workspace::default() }
}

fn args(value: Value) -> tools::Args {
    match value {
        Value::Object(args) => args,
        _ => panic!("arguments are an object"),
    }
}

fn run(ws: &mut Workspace, tool: &str, value: Value) -> Result<Outcome, String> {
    tools::run(tool, &args(value), ws, None)
}

/// What a tool said, when it's done with nothing left for the window.
fn said(ws: &mut Workspace, tool: &str, value: Value) -> String {
    match run(ws, tool, value) {
        Ok(Outcome::Done(text)) => text,
        other => panic!("{tool} should be done, not {other:?}"),
    }
}

fn refused(ws: &mut Workspace, tool: &str, value: Value) -> String {
    match run(ws, tool, value) {
        Err(message) => message,
        Ok(outcome) => panic!("{tool} should have refused, not {outcome:?}"),
    }
}

fn json_of(ws: &mut Workspace, tool: &str, value: Value) -> Value {
    serde_json::from_str(&said(ws, tool, value)).unwrap()
}

/// One bone's pose as get_pose gives it.
fn pose(ws: &mut Workspace, bone: &str, frame: i32) -> Value {
    json_of(ws, "get_pose", json!({ "bones": [bone], "frame": frame }))["poses"][0].clone()
}

fn bone(ws: &Workspace, name: &str) -> usize {
    ws.scene.bones.iter().position(|b| b.name == name && !b.removed).unwrap()
}

fn close(value: &Value, wanted: f64) -> bool {
    value.as_f64().is_some_and(|v| (v - wanted).abs() < 0.01)
}

/// A folder of its own for a test's files.
fn folder(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("kaye-mcp-test-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

#[test]
fn every_tool_has_a_schema_and_a_kind() {
    let specs = tools::specs();
    assert_eq!(specs.len(), if kaye::LATER { 50 } else { 49 });
    let mut names: Vec<&str> = specs.iter().map(|s| s.name).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), specs.len(), "names are all different");
    for spec in &specs {
        assert_eq!(spec.schema["type"], "object", "{}", spec.name);
        assert!(spec.schema["properties"].is_object(), "{}", spec.name);
        assert!(!spec.description.is_empty() && !spec.title.is_empty());
    }
    let kind = |name: &str| tools::spec(name).unwrap().kind;
    assert_eq!(kind("get_scene"), Kind::Look);
    assert_eq!(kind("view_picture"), Kind::Look);
    assert_eq!(kind("set_pose"), Kind::Change);
    assert_eq!(kind("bake_modifiers"), Kind::Change);
    assert_eq!(kind("add_object"), Kind::Change);
    assert_eq!(kind("get_settings"), Kind::Look);
    assert_eq!(kind("change_settings"), Kind::Window);
    assert_eq!(kind("undo"), Kind::Window);
    assert_eq!(kind("save_project"), Kind::Write);
    assert_eq!(kind("export_rbxm"), Kind::Write);
}

#[test]
fn arguments_a_tool_doesnt_take_or_needs_are_named() {
    let mut ws = workspace();
    let message = refused(&mut ws, "set_pose", json!({ "poses": [], "rotation": 3 }));
    assert!(message.starts_with("set_pose doesn't take rotation. It takes "), "{message}");
    assert!(message.contains("poses"), "{message}");
    assert_eq!(refused(&mut ws, "set_pose", json!({})), "set_pose needs poses.");
    assert_eq!(refused(&mut ws, "get_scene", json!({ "rig": "R15" })), "get_scene takes nothing, so not rig.");
    assert_eq!(refused(&mut ws, "fly", json!({})), "Kaye has no tool called fly.");
    let message = refused(&mut ws, "set_pose", json!({ "poses": [{ "bone": "Neck", "turn": 3 }] }));
    assert!(message.contains("doesn't take turn") && message.contains("rx"), "{message}");
    let message = refused(&mut ws, "set_pose", json!({ "poses": [{ "bone": "Neck", "rx": "lots" }] }));
    assert!(message.contains("rx should be a number"), "{message}");
}

#[test]
fn a_wrong_bone_or_rig_says_what_there_is() {
    let mut ws = workspace();
    let message = refused(&mut ws, "set_pose", json!({ "poses": [{ "bone": "Tail", "rx": 10 }] }));
    assert!(message.contains("has no bone called \"Tail\". Its bones are: "), "{message}");
    assert!(message.contains("LeftShoulder") && message.contains("Neck"), "{message}");
    let message = refused(&mut ws, "list_bones", json!({ "rig": "Robot" }));
    assert!(message.starts_with("There's no rig called \"Robot\". The rigs are: "), "{message}");
    let message = refused(&mut ws, "switch_animation", json!({ "animation": "Run" }));
    assert!(message.contains("has no animation called \"Run\""), "{message}");
}

#[test]
fn a_wrong_frame_says_why() {
    let mut ws = workspace();
    let message = refused(&mut ws, "go_to_frame", json!({ "frame": 2.5 }));
    assert_eq!(message, "frame 2.5 isn't a whole number, and frames are.");
    let message = refused(&mut ws, "insert_key", json!({ "frame": 5_000_000 }));
    assert!(message.starts_with("Frame 5000000 is out of reach. Frames go from "), "{message}");
    assert_eq!(ws.frame, 0, "nothing moved");
}

#[test]
fn nothing_moves_when_any_of_a_call_is_wrong() {
    let mut ws = workspace();
    let shoulder = bone(&ws, "LeftShoulder");
    let before = ws.scene.bones[shoulder].pose;
    refused(&mut ws, "set_pose", json!({ "frame": 6, "poses": [{ "bone": "LeftShoulder", "rx": 40 }, { "bone": "Tail", "rx": 10 }] }));
    assert!(ws.scene.bones[shoulder].pose.approx_eq(before));
    assert_eq!(ws.frame, 0);
    assert!(ws.animation.tracks.get(&shoulder).is_none_or(|t| t.keys.is_empty()));
}

#[test]
fn set_pose_poses_keys_and_reads_back() {
    let mut ws = workspace();
    let text = said(&mut ws, "set_pose", json!({ "frame": 10, "poses": [{ "bone": "LeftShoulder", "rx": 60, "y": 0.5 }, { "bone": "LeftElbow", "rx": 45 }] }));
    assert_eq!(text, "Posed LeftShoulder, LeftElbow on frame 10 and keyed them.");
    assert_eq!(ws.frame, 10, "it went to the frame");
    let shoulder = pose(&mut ws, "LeftShoulder", 10);
    assert!(close(&shoulder["rx"], 60.0) && close(&shoulder["y"], 0.5) && close(&shoulder["ry"], 0.0), "{shoulder}");
    assert_eq!(shoulder["keyed"], true);
    // Another frame reads from the keys, without moving Kaye's frame.
    let at_start = pose(&mut ws, "LeftShoulder", 0);
    assert!(close(&at_start["rx"], 60.0), "one key holds everywhere: {at_start}");
    assert_eq!(at_start["keyed"], false);
    assert_eq!(ws.frame, 10);
    // Numbers left out stay as they are.
    said(&mut ws, "set_pose", json!({ "poses": [{ "bone": "LeftShoulder", "rz": 15 }], "key": false }));
    let shoulder = pose(&mut ws, "LeftShoulder", 10);
    assert!(close(&shoulder["rx"], 60.0) && close(&shoulder["rz"], 15.0), "{shoulder}");
}

#[test]
fn a_part_name_stands_for_its_joint() {
    let mut ws = workspace();
    let text = said(&mut ws, "set_pose", json!({ "poses": [{ "bone": "leftupperarm", "rx": 30 }] }));
    assert_eq!(text, "Posed LeftShoulder on frame 0 and keyed it.");
}

#[test]
fn keys_go_on_and_come_off() {
    let mut ws = workspace();
    let text = said(&mut ws, "insert_key", json!({ "frame": 4 }));
    assert!(text.starts_with("Keyed ") && text.ends_with(" on frame 4."), "{text}");
    let neck = bone(&ws, "Neck");
    assert!(ws.animation.key_at(neck, 4).is_some());
    let joints = ws.scene.joints(0).len();
    assert!(ws.scene.joints(0).iter().all(|b| ws.animation.key_at(*b, 4).is_some()), "every joint is keyed");
    assert_eq!(said(&mut ws, "delete_key", json!({ "bones": ["Neck"] })), "Took 1 key off frame 4.");
    assert!(ws.animation.key_at(neck, 4).is_none());
    assert_eq!(said(&mut ws, "delete_key", json!({ "bones": "Neck" })), "There were no keys on frame 4 to take off.");
    assert!(joints > 10);
}

#[test]
fn easing_changes_keys() {
    let mut ws = workspace();
    said(&mut ws, "set_pose", json!({ "frame": 0, "poses": [{ "bone": "Neck", "ry": 10 }] }));
    said(&mut ws, "set_pose", json!({ "frame": 12, "poses": [{ "bone": "Neck", "ry": 40 }] }));
    let text = said(&mut ws, "set_easing", json!({ "bones": ["Neck"], "frame": 12, "style": "quad", "direction": "out" }));
    assert_eq!(text, "Set 1 key to Quad Out.");
    let neck = bone(&ws, "Neck");
    let easing = &ws.animation.key_at(neck, 12).unwrap().easing;
    assert_eq!((easing.style, easing.direction), (EaseStyle::Quad, EaseDirection::Out));
    assert_eq!(said(&mut ws, "set_easing", json!({ "bones": ["Neck"], "style": "Linear" })), "Set 2 keys to Linear.");
    let message = refused(&mut ws, "set_easing", json!({ "style": "Wobbly" }));
    assert!(message.starts_with("There's no easing style called \"Wobbly\""), "{message}");
    let message = refused(&mut ws, "set_easing", json!({ "style": "Sine", "frame": 99 }));
    assert_eq!(message, "There are no keys on frame 99 to change.");
}

#[test]
fn the_range_and_frame_rate_change() {
    let mut ws = workspace();
    let text = said(&mut ws, "set_range", json!({ "start": 0, "end": 40, "fps": 24, "looping": true }));
    assert!(text.ends_with("runs from frame 0 to 40 at 24 fps, looping, at Action priority."), "{text}");
    assert_eq!((ws.animation.start, ws.animation.end, ws.animation.fps, ws.animation.looping), (0, 40, 24.0, true));
    let scene = json_of(&mut ws, "get_scene", json!({}));
    assert_eq!(scene["objects"][0]["end"], 40);
    assert_eq!(scene["fps"], 24.0);
    assert!(refused(&mut ws, "set_range", json!({ "start": 50 })).contains("end"), "a start past the end");
    assert!(refused(&mut ws, "set_range", json!({ "fps": 0 })).contains("240"));
    assert_eq!(refused(&mut ws, "set_range", json!({})), "set_range needs at least one of start, end, fps, looping and priority.");
    assert_eq!((ws.animation.start, ws.animation.end), (0, 40), "nothing changed");
    assert_eq!(said(&mut ws, "go_to_frame", json!({ "frame": 60 })), "On frame 60, outside the animation, which runs from 0 to 40.");
    assert_eq!(ws.frame, 60);
}

#[test]
fn animations_are_added_renamed_and_switched() {
    let mut ws = workspace();
    said(&mut ws, "set_pose", json!({ "frame": 5, "poses": [{ "bone": "Neck", "ry": 30 }] }));
    let first = json_of(&mut ws, "get_scene", json!({}))["objects"][0]["playing"].as_str().unwrap().to_string();
    let text = said(&mut ws, "add_animation", json!({ "name": "Wave" }));
    assert!(text.starts_with("Added \"Wave\" to "), "{text}");
    assert_eq!(said(&mut ws, "rename_animation", json!({ "name": "Wave Hello" })), "Renamed \"Wave\" to \"Wave Hello\".");
    let text = said(&mut ws, "rename_animation", json!({ "name": first }));
    assert!(text.contains("since another of"), "a name that's taken changes: {text}");
    let scene = json_of(&mut ws, "get_scene", json!({}));
    assert_eq!(scene["objects"][0]["animations"].as_array().unwrap().len(), 2);
    let playing = scene["objects"][0]["playing"].as_str().unwrap().to_string();
    assert!(close(&pose(&mut ws, "Neck", 5)["ry"], 0.0), "the new animation has no keys");
    said(&mut ws, "switch_animation", json!({ "animation": first }));
    assert!(close(&pose(&mut ws, "Neck", 5)["ry"], 30.0), "the first animation's keys are back");
    said(&mut ws, "switch_animation", json!({ "animation": playing }));
    assert!(close(&pose(&mut ws, "Neck", 5)["ry"], 0.0));
}

#[test]
fn mirroring_copies_an_arm_across() {
    let mut ws = workspace();
    said(&mut ws, "set_pose", json!({ "poses": [{ "bone": "LeftShoulder", "rx": 50, "rz": 20 }], "key": false }));
    let text = said(&mut ws, "mirror_pose", json!({ "bones": ["LeftShoulder"] }));
    assert_eq!(text, "Mirrored onto RightShoulder, keyed on frame 0.");
    let right = bone(&ws, "RightShoulder");
    assert!(ws.animation.key_at(right, 0).is_some());
    let (left, right) = (pose(&mut ws, "LeftShoulder", 0), pose(&mut ws, "RightShoulder", 0));
    let turn = |p: &Value| ["rx", "ry", "rz"].map(|n| p[n].as_f64().unwrap().abs());
    let (l, r) = (turn(&left), turn(&right));
    assert!(l.iter().zip(r).all(|(l, r)| (l - r).abs() < 0.05), "the same turn, mirrored: {left} {right}");
}

#[test]
fn ik_is_added_posed_and_baked() {
    let mut ws = workspace();
    said(&mut ws, "set_range", json!({ "end": 10 }));
    let text = said(&mut ws, "add_modifier", json!({ "bone": "LeftWrist", "kind": "ik" }));
    assert_eq!(text, "Added Inverse Kinematics to LeftWrist. Pose and key \"LeftWrist IK\" to move the limb. \"LeftShoulder Top\" moves the top of it.");
    assert_eq!(refused(&mut ws, "add_modifier", json!({ "bone": "LeftWrist", "kind": "ik" })), "LeftWrist has Inverse Kinematics already. Change it with set_modifier.");
    let bones = said(&mut ws, "list_bones", json!({}));
    assert!(bones.contains("LeftWrist IK") && bones.contains("Inverse Kinematics"), "{bones}");
    said(&mut ws, "set_pose", json!({ "frame": 10, "poses": [{ "bone": "LeftWrist IK", "y": 1.0 }] }));
    let text = said(&mut ws, "bake_modifiers", json!({}));
    assert_eq!(text, "Baked 1 modifier on LeftWrist into keys on every frame from 0 to 10, and took them off.");
    assert!(ws.scene.modifiers.is_empty());
    let elbow = bone(&ws, "LeftElbow");
    assert!((0..=10).all(|f| ws.animation.key_at(elbow, f).is_some()), "the limb is keyed on every frame");
    assert!(!said(&mut ws, "list_bones", json!({})).contains("LeftWrist IK"), "the target is gone");
    assert!(refused(&mut ws, "bake_modifiers", json!({})).ends_with("has no modifiers like that to bake."));
}

#[test]
fn bones_say_which_way_their_axes_point() {
    let mut ws = workspace();
    let listed = json_of(&mut ws, "list_bones", json!({}));
    let axes = |name: &str| listed["bones"].as_array().unwrap().iter().find(|b| b["name"] == name).unwrap()["axes"].clone();
    // R15's joints are set up square with the character, which faces -Z.
    for name in ["Neck", "Waist", "LeftShoulder", "RightElbow", "LeftHip", "RightKnee"] {
        assert_eq!(axes(name), json!({ "x": "right", "y": "up", "z": "back" }), "{name}");
    }
    let neck = &listed["bones"].as_array().unwrap().iter().find(|b| b["name"] == "Neck").unwrap().clone();
    assert!(neck["parent"].is_string() && neck["position"].as_array().is_some_and(|p| p.len() == 3), "{neck}");
}

#[test]
fn get_scene_describes_the_rig() {
    let mut ws = workspace();
    let scene = json_of(&mut ws, "get_scene", json!({}));
    let rig = &scene["objects"][0];
    assert_eq!(scene["frame"], 0);
    assert_eq!(scene["focus"], rig["name"]);
    assert!(rig["joints"].as_u64().unwrap() >= 15, "{rig}");
    assert_eq!(rig["animations"].as_array().unwrap().len(), 1);
    let empty = Workspace::default();
    let mut empty = empty;
    let scene = json_of(&mut empty, "get_scene", json!({}));
    assert!(scene["note"].as_str().unwrap().starts_with("Nothing is open in Kaye yet."));
    assert!(refused(&mut empty, "list_bones", json!({})).starts_with("Nothing is open in Kaye yet."));
}

#[test]
fn files_need_full_paths_in_folders_that_are_there() {
    let mut ws = workspace();
    let folder = folder("paths");
    assert!(refused(&mut ws, "save_project", json!({ "path": "walk.kaye" })).contains("isn't a full path"));
    let missing = folder.join("nowhere").join("walk.kaye");
    assert!(refused(&mut ws, "save_project", json!({ "path": missing })).starts_with("There's no folder "));
    assert!(refused(&mut ws, "save_project", json!({ "path": folder })).contains("is a folder"));
    assert!(refused(&mut ws, "save_project", json!({})).starts_with("This work has no project file yet"));
    match run(&mut ws, "save_project", json!({ "path": folder.join("walk") })) {
        Ok(Outcome::Save(path)) => assert_eq!(path, folder.join("walk.kaye")),
        other => panic!("{other:?}"),
    }
    let project = folder.join("open.kaye");
    match tools::run("save_project", &args(json!({})), &mut ws, Some(&project)) {
        Ok(Outcome::Save(path)) => assert_eq!(path, project, "it saves to the project's file"),
        other => panic!("{other:?}"),
    }
    match run(&mut ws, "export_rbxm", json!({ "path": folder.join("walk"), "what": "animations" })) {
        Ok(Outcome::Export(export)) => {
            assert_eq!((export.rig, export.pack), (0, Pack::Keyframe));
            assert_eq!(export.path, folder.join("walk.rbxm"));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(refused(&mut ws, "export_rbxm", json!({ "path": folder.join("a.rbxm"), "what": "everything" })), "what is rig, animations or animation.");
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn pictures_are_left_for_the_window() {
    let mut ws = workspace();
    match run(&mut ws, "view_picture", json!({})) {
        Ok(Outcome::Picture(picture)) => {
            assert_eq!((picture.rig, picture.frame, picture.view, picture.size), (0, 0, View::ThreeQuarter, tools::PICTURE_SIZE));
        }
        other => panic!("{other:?}"),
    }
    match run(&mut ws, "view_picture", json!({ "view": "Front", "frame": 7, "size": 5000 })) {
        Ok(Outcome::Picture(picture)) => assert_eq!((picture.view, picture.frame, picture.size), (View::Preset(ViewPreset::Front), 7, 1536)),
        other => panic!("{other:?}"),
    }
    assert_eq!(ws.frame, 0, "a picture of another frame doesn't move Kaye's");
    assert!(refused(&mut ws, "view_picture", json!({ "view": "sideways" })).starts_with("view is front, back"));
}

#[test]
fn setup_text_starts_the_bridge() {
    let exe = Path::new(r"C:\Program Files\Kaye\kaye.exe");
    assert_eq!(mcp::claude_code_setup(exe, mcp::DEFAULT_PORT), r#"claude mcp add --scope user kaye -- "C:\Program Files\Kaye\kaye.exe" --mcp"#);
    assert!(mcp::claude_code_setup(exe, 5000).ends_with("--mcp --port 5000"));
    let desktop: Value = serde_json::from_str(&mcp::claude_desktop_setup(exe, 5000)).unwrap();
    assert_eq!(desktop["mcpServers"]["kaye"]["command"], r"C:\Program Files\Kaye\kaye.exe");
    assert_eq!(desktop["mcpServers"]["kaye"]["args"], json!(["--mcp", "--port", "5000"]));
    assert_eq!(mcp::codex_setup(exe, mcp::DEFAULT_PORT), "[mcp_servers.kaye]\ncommand = 'C:\\Program Files\\Kaye\\kaye.exe'\nargs = ['--mcp']\n");
    assert!(mcp::codex_setup(exe, 5000).ends_with("args = ['--mcp', '--port', '5000']\n"));
    let odd = mcp::codex_setup(Path::new(r"C:\Kaye's\kaye.exe"), mcp::DEFAULT_PORT);
    assert!(odd.contains(r#"command = "C:\\Kaye's\\kaye.exe""#), "{odd}");
    let args: Vec<String> = ["--mcp", "--port", "5000"].map(String::from).to_vec();
    assert_eq!(mcp::port_from(&args), Some(5000));
    assert_eq!(mcp::port_from(&args[..1]), None);
}

#[test]
fn ai_apps_get_short_names() {
    assert_eq!(mcp::client_label("claude-code", Some("Claude Code CLI")), "Claude Code");
    assert_eq!(mcp::client_label("claude-ai", None), "Claude");
    assert_eq!(mcp::client_label("codex-mcp-client", Some("Codex")), "Codex");
    assert_eq!(mcp::client_label("some-app", Some("Some App")), "Some App");
    assert_eq!(mcp::client_label("x\u{7}y", None), "xy");
    assert_eq!(mcp::client_label("  ", None), "An AI app");
    assert_eq!(mcp::client_label(&"a".repeat(100), None).len(), 40);
}

fn send(stream: &mut TcpStream, line: &str) {
    stream.write_all(line.as_bytes()).unwrap();
    stream.write_all(b"\n").unwrap();
}

fn receive(reader: &mut BufReader<TcpStream>) -> Option<String> {
    let mut line = String::new();
    (reader.read_line(&mut line).ok()? > 0).then_some(line)
}

/// Waits until `done` is true, for things another thread does.
fn wait_for(mut done: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
fn the_listener_answers_bridges_and_nothing_else() {
    let listener = Listener::start(0, || {}).unwrap();
    let port = listener.port();
    assert_ne!(port, 0);

    // A browser can only send HTTP, which gets nothing back and is closed.
    let mut browser = TcpStream::connect(("127.0.0.1", port)).unwrap();
    browser.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    browser.write_all(b"POST / HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: text/plain\r\n\r\n{}\n").unwrap();
    let mut reader = BufReader::new(browser.try_clone().unwrap());
    assert_eq!(receive(&mut reader), None);

    // A bridge says hello and gets one back.
    let mut bridge = TcpStream::connect(("127.0.0.1", port)).unwrap();
    bridge.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut reader = BufReader::new(bridge.try_clone().unwrap());
    send(&mut bridge, r#"{"hello":"kaye-mcp","version":1,"client":"Claude Code"}"#);
    let welcome: Value = serde_json::from_str(&receive(&mut reader).unwrap()).unwrap();
    assert_eq!(welcome["version"], 1);
    assert!(wait_for(|| listener.clients() == ["Claude Code"]));

    // A call goes to whoever runs them, and its answer comes back with the same id.
    let request = Request { id: 7, tool: "get_scene".to_string(), args: Default::default() };
    send(&mut bridge, &serde_json::to_string(&request).unwrap());
    let mut call = None;
    assert!(wait_for(|| {
        call = listener.next_call();
        call.is_some()
    }));
    let call = call.unwrap();
    assert_eq!((call.tool.as_str(), call.client.as_str()), ("get_scene", "Claude Code"));
    call.reply(Reply::picture("A picture.", vec![1, 2, 3]));
    let answer: Answer = serde_json::from_str(&receive(&mut reader).unwrap()).unwrap();
    assert_eq!((answer.id, answer.ok, answer.text.as_str()), (7, true, "A picture."));
    assert_eq!(answer.image.as_deref(), Some("AQID"));

    // A call nobody answers still gets an answer.
    send(&mut bridge, r#"{"id":8,"tool":"get_scene","args":{}}"#);
    let mut call = None;
    assert!(wait_for(|| {
        call = listener.next_call();
        call.is_some()
    }));
    drop(call);
    let answer: Answer = serde_json::from_str(&receive(&mut reader).unwrap()).unwrap();
    assert_eq!((answer.id, answer.ok), (8, false));

    // Once the bridge goes, it's no longer connected.
    drop(reader);
    drop(bridge);
    assert!(wait_for(|| listener.clients().is_empty()));

    // A bridge of another version gets told the version, and nothing more.
    let mut old = TcpStream::connect(("127.0.0.1", port)).unwrap();
    old.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut reader = BufReader::new(old.try_clone().unwrap());
    send(&mut old, r#"{"hello":"kaye-mcp","version":99,"client":"Old"}"#);
    assert!(receive(&mut reader).unwrap().contains("\"version\":1"));
    assert_eq!(receive(&mut reader), None);

    // Dropping the listener closes it.
    drop(listener);
    assert!(wait_for(|| TcpStream::connect(("127.0.0.1", port)).is_err()));
}

#[test]
fn the_listener_lets_a_bridge_wait_for_a_slow_answer() {
    let listener = Listener::start(0, || {}).unwrap();
    let mut bridge = TcpStream::connect(("127.0.0.1", listener.port())).unwrap();
    bridge.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut reader = BufReader::new(bridge.try_clone().unwrap());
    send(&mut bridge, r#"{"hello":"kaye-mcp","version":1,"client":"Claude"}"#);
    receive(&mut reader).unwrap();
    send(&mut bridge, r#"{"id":1,"tool":"save_project","args":{}}"#);
    let mut call = None;
    assert!(wait_for(|| {
        call = listener.next_call();
        call.is_some()
    }));
    // Longer than the five seconds a new connection gets to say hello.
    std::thread::sleep(Duration::from_secs(6));
    call.unwrap().reply(Reply::text("Saved."));
    let answer: Answer = serde_json::from_str(&receive(&mut reader).unwrap()).unwrap();
    assert_eq!((answer.id, answer.text.as_str()), (1, "Saved."));
}
