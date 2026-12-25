//! Live Sync, against a stand-in for the program that Studio keeps for it. The Luau itself only
//! runs in Studio.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use glam::{Quat, Vec3};
use kaye::livesync::{self, Line, LiveSync, Problem, State};
use kaye::math::Xf;
use kaye::scene::Scene;
use serde_json::{Value, json};

type Log = Arc<Mutex<Vec<String>>>;

struct Studio {
    /// What looking for rigs finds.
    found: Value,
    places: Value,
    /// How long it takes over a pose.
    slow: Duration,
    /// The rig has been deleted.
    gone: Arc<AtomicBool>,
}

impl Default for Studio {
    fn default() -> Self {
        Self { found: json!([one("Rig", "1_1", 15)]), places: json!([{ "id": "s1", "name": "Place1" }]), slow: Duration::ZERO, gone: Arc::default() }
    }
}

fn one(path: &str, id: &str, has: usize) -> Value {
    json!({ "rig": 0, "id": id, "path": format!("Workspace.{path}"), "name": path.rsplit('.').next(), "has": has })
}

/// Answers like Studio, and notes the code it's given.
fn studio(studio: Studio) -> (Line, Log) {
    let log: Log = Arc::default();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let ours = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (theirs, _) = listener.accept().unwrap();
    let kept = log.clone();
    std::thread::spawn(move || {
        let mut out = theirs.try_clone().unwrap();
        for line in BufReader::new(theirs).lines().map_while(Result::ok) {
            let message: Value = serde_json::from_str(&line).unwrap();
            let Some(id) = message["id"].as_u64() else { continue };
            let code = message["params"]["arguments"]["code"].as_str().unwrap_or_default().to_string();
            let answer = if message["method"] == "initialize" {
                json!({ "protocolVersion": "2025-06-18" })
            } else {
                let text = if message["params"]["name"] == "list_roblox_studios" {
                    json!({ "studios": studio.places }).to_string()
                } else if code.contains("WANTED") {
                    studio.found.to_string()
                } else if code.contains("TARGETS") {
                    "ready".to_string()
                } else if code.contains("k.show") {
                    std::thread::sleep(studio.slow);
                    if studio.gone.load(Ordering::Relaxed) { "lost" } else { "shown" }.to_string()
                } else {
                    "stopped".to_string()
                };
                json!({ "content": [{ "type": "text", "text": text }] })
            };
            kept.lock().unwrap().push(code);
            // Studio also says things nobody asked about.
            let _ = writeln!(out, "{}", json!({ "jsonrpc": "2.0", "method": "notifications/message", "params": {} }));
            let _ = writeln!(out, "{}", json!({ "jsonrpc": "2.0", "id": id, "result": answer }));
        }
    });
    let from = BufReader::new(ours.try_clone().unwrap());
    (Line { from: Box::new(from), to: Box::new(Ending(ours)), program: None }, log)
}

/// Closes the line when it's dropped, as a pipe does.
struct Ending(TcpStream);

impl Write for Ending {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

impl Drop for Ending {
    fn drop(&mut self) {
        let _ = self.0.shutdown(std::net::Shutdown::Both);
    }
}

fn rig() -> Scene {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/models");
    let mut scene = kaye::import::import_file(&folder.join("man.fbx")).unwrap().scene;
    scene.evaluate();
    scene
}

fn until(sync: &LiveSync, wanted: impl Fn(&State) -> bool) -> State {
    let started = Instant::now();
    loop {
        let state = sync.state();
        if wanted(&state) {
            return state;
        }
        assert!(started.elapsed() < Duration::from_secs(10), "still {state:?}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn start(scene: &Scene, line: Line) -> LiveSync {
    LiveSync::start(livesync::wanted(scene), move || Ok(line), || {})
}

fn poses(log: &Log) -> Vec<String> {
    log.lock().unwrap().iter().filter(|c| c.contains("k.show")).cloned().collect()
}

fn wait_for(log: &Log, text: &str) {
    let started = Instant::now();
    while !log.lock().unwrap().iter().any(|c| c.contains(text)) {
        assert!(started.elapsed() < Duration::from_secs(10), "{text} never came, only {:?}", poses(log));
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_pose_goes_over_and_is_taken_off_again() {
    let mut scene = rig();
    let (line, log) = studio(Studio::default());
    let mut sync = start(&scene, line);
    until(&sync, |s| *s == State::Live(vec![0]));
    let bone = livesync::wanted(&scene)[0].joints[1].0;
    scene.bones[bone].pose = Xf::new(Quat::from_rotation_x(1.0), Vec3::new(0.0, 1.25, 0.0));
    scene.evaluate();
    sync.show(&scene);
    wait_for(&log, "0,1.25,0,0.47943,0,0,0.87758");
    let one = poses(&log).pop().unwrap();
    assert_eq!(one.matches(',').count() - 1, livesync::wanted(&scene)[0].joints.len() * 7 - 1, "seven numbers a joint: {one}");
    // A pose that's held isn't sent over and over, since Studio would forget its Redo.
    let count = poses(&log).len();
    for _ in 0..20 {
        sync.show(&scene);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(poses(&log).len(), count);
    drop(sync);
    assert!(log.lock().unwrap().last().unwrap().contains("k.stop("), "it's all put back before it's over");
}

#[test]
fn a_slow_studio_gets_the_newest_pose_and_never_a_queue() {
    let mut scene = rig();
    let (line, log) = studio(Studio { slow: Duration::from_millis(30), ..Studio::default() });
    let mut sync = start(&scene, line);
    until(&sync, |s| matches!(s, State::Live(_)));
    let bone = livesync::wanted(&scene)[0].joints[0].0;
    let mut longest = Duration::ZERO;
    for i in 1..=200 {
        scene.bones[bone].pose = Xf::new(Quat::IDENTITY, Vec3::new(i as f32, 0.0, 0.0));
        scene.evaluate();
        let started = Instant::now();
        sync.show(&scene);
        longest = longest.max(started.elapsed());
        std::thread::sleep(Duration::from_millis(2));
    }
    wait_for(&log, "\"200,");
    assert!(poses(&log).len() < 100, "{} were sent", poses(&log).len());
    assert!(longest < Duration::from_millis(25), "Kaye waited {longest:?}");
}

#[test]
fn it_asks_when_more_than_one_model_fits() {
    let scene = rig();
    let name = &scene.rigs[0].name;
    let two = || json!([one("A.Dummy", "1_1", 4), one("B.Dummy", "1_2", 4)]);
    let (line, log) = studio(Studio { found: two(), ..Studio::default() });
    let sync = start(&scene, line);
    let State::Choosing(matches) = until(&sync, |s| matches!(s, State::Choosing(_))) else { unreachable!() };
    assert_eq!(matches[0].found.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["Workspace.A.Dummy", "Workspace.B.Dummy"]);
    sync.choose(vec![(0, matches[0].found[1].clone())]);
    until(&sync, |s| *s == State::Live(vec![0]));
    let set_up = log.lock().unwrap().iter().find(|c| c.contains("TARGETS")).cloned().unwrap();
    assert!(set_up.contains(r#"\"1_2\""#) && !set_up.contains(r#"\"1_1\""#));

    // The one with the same name wins, and so does one with more of the joints.
    for found in [json!([one("A.Dummy", "1_1", 4), one(name, "1_2", 4)]), json!([one(name, "1_1", 3), one("Dummy", "1_2", 4)])] {
        let (line, log) = studio(Studio { found, ..Studio::default() });
        let sync = start(&scene, line);
        until(&sync, |s| *s == State::Live(vec![0]));
        assert!(log.lock().unwrap().iter().any(|c| c.contains("TARGETS") && c.contains(r#"\"1_2\""#)));
    }

    // Changing one's mind here has nothing to put back.
    let (line, _) = studio(Studio { found: two(), ..Studio::default() });
    let sync = start(&scene, line);
    until(&sync, |s| matches!(s, State::Choosing(_)));
    let started = Instant::now();
    drop(sync);
    assert!(started.elapsed() < Duration::from_millis(200));
}

#[test]
fn closing_doesnt_wait_for_a_studio_that_has_stopped() {
    let mut scene = rig();
    let (line, log) = studio(Studio { slow: Duration::from_secs(30), ..Studio::default() });
    let mut sync = start(&scene, line);
    until(&sync, |s| matches!(s, State::Live(_)));
    let bone = livesync::wanted(&scene)[0].joints[0].0;
    for i in 1..20 {
        scene.bones[bone].pose.pos.x = i as f32;
        scene.evaluate();
        sync.show(&scene);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(poses(&log).is_empty(), "it's still on the first");
    let started = Instant::now();
    drop(sync);
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
}

#[test]
fn whatever_is_missing_is_said() {
    let scene = rig();
    let failed = |s: Studio| {
        let sync = start(&scene, studio(s).0);
        until(&sync, |s| matches!(s, State::Failed(_)))
    };
    assert_eq!(failed(Studio { places: json!([]), ..Studio::default() }), State::Failed(Problem::NotOpen));
    assert_eq!(failed(Studio { found: json!([]), ..Studio::default() }), State::Failed(Problem::NoRig));
    let sync = LiveSync::start(livesync::wanted(&scene), || Err(Problem::NoStudio), || {});
    assert_eq!(until(&sync, |s| matches!(s, State::Failed(_))), State::Failed(Problem::NoStudio));
}

#[test]
fn it_ends_when_the_rig_is_deleted_in_studio() {
    let mut scene = rig();
    let gone: Arc<AtomicBool> = Arc::default();
    let (line, log) = studio(Studio { gone: gone.clone(), ..Studio::default() });
    let mut sync = start(&scene, line);
    until(&sync, |s| matches!(s, State::Live(_)));
    sync.show(&scene);
    wait_for(&log, "k.show");
    gone.store(true, Ordering::Relaxed);
    let bone = livesync::wanted(&scene)[0].joints[0].0;
    scene.bones[bone].pose.pos.x = 3.0;
    scene.evaluate();
    sync.show(&scene);
    assert_eq!(until(&sync, |s| matches!(s, State::Failed(_))), State::Failed(Problem::Lost));
}
