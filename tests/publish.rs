//! Publish to Roblox, against a stand-in for Roblox. Nothing here goes on the internet.

#[path = "support/roblox.rs"]
mod roblox;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use kaye::animation::Animation;
use glam::{Quat, Vec3};
use kaye::history::History;
use kaye::login::Login;
use kaye::math::Xf;
use kaye::publish::{self, Creator, Kind, Servers, Trouble, Upload};
use kaye::scene::Scene;
use kaye::{export, import, project};
use roblox::{GROUP, NEW_ID, Request, USER, finished, good_day, good_key, serve};
use serde_json::{Value, json};

fn at(url: &str) -> Servers {
    Servers { cloud: url.to_string(), groups: url.to_string(), pause: Duration::from_millis(5) }
}

fn upload(creator: Creator) -> Upload {
    Upload { name: "Walk \"fast\"".to_string(), description: "Two steps".to_string(), creator, kind: Kind::Animation, file: b"<roblox!\r\n\r\nbytes \x00\xff\r\n--".to_vec() }
}

/// Publishes to a stand-in whose operation goes through `answers`, one for each time it's asked.
fn publish_through(answers: Vec<(u16, Value)>) -> Result<publish::Published, Trouble> {
    let left = Mutex::new(answers.into_iter());
    let url = serve(0, move |request| match request.method.as_str() {
        "POST" => (200, json!({ "path": "operations/abc-1" })),
        _ => left.lock().unwrap().next().expect("asked again after it was over"),
    });
    publish::publish(&at(&url), &Login::with_key("key"), USER, &upload(Creator::Me))
}

fn introspected(status: u16, answer: Value) -> Result<publish::Account, Trouble> {
    let url = serve(0, move |request| if request.path.contains("introspect") { (status, answer.clone()) } else { (500, Value::Null) });
    publish::account(&at(&url), &Login::with_key("key"))
}

#[test]
fn a_key_says_whose_it_is_and_which_groups_they_are_in() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let account = publish::account(&at(&serve(0, good_day(0, seen.clone()))), &Login::with_key("my-key")).unwrap();
    assert_eq!(account.user, USER);
    let groups: Vec<_> = account.groups.iter().map(|g| (g.id, g.name.as_str())).collect();
    assert_eq!(groups, [(GROUP, "Swing Studio"), (6, "Builders Club"), (5, "Fans of Boxes")], "highest role first");
    let seen = seen.lock().unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&seen[0].body).unwrap(), json!({ "apiKey": "my-key" }));
    assert!(seen[1].path.contains("/v1/users/1234/"));
    assert!(!String::from_utf8_lossy(&seen[1].body).contains("my-key") && seen[1].header("x-api-key").is_empty(), "the group list is public, so the key stays out of it");
}

#[test]
fn a_key_that_cant_upload_is_caught_first() {
    let changed = |name: &str, value: Value| {
        let mut key = good_key();
        key[name] = value;
        introspected(200, key)
    };
    assert_eq!(introspected(400, json!({ "message": "bad key" })), Err(Trouble::Key));
    assert_eq!(introspected(401, Value::Null), Err(Trouble::Key));
    assert_eq!(changed("enabled", json!(false)), Err(Trouble::Key));
    assert_eq!(changed("expired", json!(true)), Err(Trouble::Key));
    // The key from before Kaye could publish.
    assert_eq!(changed("scopes", json!([{ "name": "legacy-asset", "operations": ["manage"] }])), Err(Trouble::Permission));
    assert_eq!(changed("scopes", json!([{ "name": "asset", "operations": ["read"] }])), Err(Trouble::Permission));
    assert_eq!(changed("scopes", json!([{ "name": "asset", "operations": ["write"] }])), Err(Trouble::Permission));
    // No groups is no reason to stop.
    assert_eq!(introspected(200, good_key()).unwrap().groups, []);
}

#[test]
fn an_upload_is_what_roblox_asks_for() {
    for (creator, expected) in [(Creator::Me, json!({ "userId": "1234" })), (Creator::Group(GROUP), json!({ "groupId": "77" }))] {
        let seen: Arc<Mutex<Vec<Request>>> = Arc::default();
        let url = serve(0, good_day(2, seen.clone()));
        let sent = upload(creator);
        let published = publish::publish(&at(&url), &Login::with_key("my-key"), USER, &sent).unwrap();
        assert_eq!((published.id, published.in_review), (NEW_ID, false));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 4, "one upload, two waits and the answer");
        assert!(seen.iter().all(|r| r.header("x-api-key") == "my-key"));
        let form = seen[0].form();
        assert_eq!(form.len(), 2);
        assert!(form[0].0.contains("name=\"request\""));
        let request: Value = serde_json::from_slice(&form[0].1).unwrap();
        assert_eq!(request, json!({ "assetType": "Animation", "displayName": sent.name, "description": sent.description, "creationContext": { "creator": expected } }));
        assert!(form[1].0.contains("name=\"fileContent\"; filename=\"animation.rbxm\"") && form[1].0.contains("Content-Type: model/x-rbxm"));
        assert_eq!(form[1].1, sent.file, "every byte of the file");
    }
}

#[test]
fn a_file_with_the_boundary_in_it_still_arrives_whole() {
    let seen: Arc<Mutex<Vec<Request>>> = Arc::default();
    let url = serve(0, good_day(0, seen.clone()));
    let sent = Upload { file: b"a\r\n--KayeUpload00000000\r\nb".to_vec(), ..upload(Creator::Me) };
    publish::publish(&at(&url), &Login::with_key("key"), USER, &sent).unwrap();
    assert_eq!(seen.lock().unwrap()[0].form()[1].1, sent.file);
}

#[test]
fn a_lost_answer_after_the_upload_only_means_asking_again() {
    let waiting = json!({ "path": "operations/abc-1", "done": false });
    let published = publish_through(vec![(200, waiting.clone()), (500, Value::Null), (429, Value::Null), (200, waiting), (200, finished())]).unwrap();
    assert_eq!(published.id, NEW_ID);
}

#[test]
fn an_id_comes_out_of_any_answer_that_has_one() {
    let mut number = finished();
    number["response"]["assetId"] = json!(NEW_ID);
    assert_eq!(publish_through(vec![(200, number)]).unwrap().id, NEW_ID);
    let mut path = finished();
    path["response"].as_object_mut().unwrap().remove("assetId");
    assert_eq!(publish_through(vec![(200, path)]).unwrap().id, NEW_ID);
    // An empty error next to a good answer, as the docs' own example has.
    let mut empty = finished();
    empty["error"] = json!({ "code": 0, "message": "" });
    assert_eq!(publish_through(vec![(200, empty)]).unwrap().id, NEW_ID);
    let mut reviewing = finished();
    reviewing["response"]["moderationResult"]["moderationState"] = json!("Reviewing");
    assert!(publish_through(vec![(200, reviewing)]).unwrap().in_review);
}

#[test]
fn a_refusal_says_why() {
    let refused = |text: &str| Err(Trouble::Refused(text.to_string()));
    for name in ["error", "status"] {
        let answer = json!({ "path": "operations/abc-1", "done": true, name: { "code": 3, "message": "AssetName is moderated." } });
        assert_eq!(publish_through(vec![(200, answer)]), refused("AssetName is moderated."));
    }
    let mut rejected = finished();
    rejected["response"]["moderationResult"]["moderationState"] = json!("Rejected");
    assert_eq!(publish_through(vec![(200, rejected)]), Err(Trouble::Rejected));
    let answered = |status: u16, body: Value| publish::publish(&at(&serve(0, move |_| (status, body.clone()))), &Login::with_key("key"), USER, &upload(Creator::Me));
    assert_eq!(answered(400, json!({ "code": "INVALID_ARGUMENT", "message": "The file is not valid." })), refused("The file is not valid."));
    assert_eq!(answered(400, json!({ "errors": [{ "code": 0, "message": "Unsupported" }] })), refused("Unsupported"));
    assert_eq!(answered(500, Value::Null), refused("error 500"));
    assert_eq!(answered(401, Value::Null), Err(Trouble::Key));
    assert_eq!(answered(403, Value::Null), Err(Trouble::Denied(String::new())));
    let why = "The user has not authorized this creator.";
    for body in [json!({ "code": "PERMISSION_DENIED", "message": why }), json!({ "errors": [{ "code": 0, "message": why }] }), json!(why)] {
        assert_eq!(answered(403, body), Err(Trouble::Denied(why.into())));
    }
    assert!(Trouble::Denied(why.into()).text().contains(if kaye::login::available() { "authorized this creator. If you signed in" } else { "authorized this creator. Check that your API key" }));
    assert_eq!(publish::publish(&at("http://127.0.0.1:1"), &Login::with_key("key"), USER, &upload(Creator::Me)), Err(Trouble::Offline));
}

fn r6() -> (Scene, Animation) {
    let scene = import::import_bytes(include_bytes!("../assets/rigs/R6.rbxm"), "R6").unwrap().scene;
    let mut animation = Animation::default();
    animation.ensure_clips(&scene);
    (scene, animation)
}

#[test]
fn the_file_is_one_keyframe_sequence() {
    let (scene, mut animation) = r6();
    let bone = scene.live_bones(0)[1];
    animation.set_key(bone, 0, Xf::IDENTITY);
    animation.set_key(bone, 12, Xf::new(Quat::from_rotation_x(0.5), Vec3::ZERO));
    let bytes = export::clip_bytes(&scene, &animation, 0).unwrap();
    let dom = rbx_binary::from_reader(&bytes[..]).unwrap();
    let roots = dom.root().children();
    assert_eq!(roots.len(), 1);
    let sequence = dom.get_by_ref(roots[0]).unwrap();
    assert_eq!(sequence.class.as_str(), "KeyframeSequence");
    // Every frame of the range, since Roblox has no Bezier curves.
    assert_eq!(sequence.children().len() as i32, animation.end - animation.start + 1);
}

#[test]
fn an_animation_remembers_where_it_went() {
    let (mut scene, mut animation) = r6();
    let mut history = History::default();
    let before = animation.clone();
    animation.clips[0].name = "Walk".to_string();
    history.push_edit("Rename", Vec::new(), before, animation.clone());
    let published = kaye::animation::OnRoblox { id: NEW_ID, group: Some(GROUP) };
    animation.clips[0].published = Some(published);
    // It's on Roblox whatever is undone here.
    history.undo(&mut scene, &mut animation).unwrap();
    assert_ne!(animation.clips[0].name, "Walk");
    assert_eq!(animation.clips[0].published, Some(published));
    history.redo(&mut scene, &mut animation).unwrap();
    assert_eq!((animation.clips[0].name.as_str(), animation.clips[0].published), ("Walk", Some(published)));
    // A copy hasn't been published.
    let copy = animation.duplicate_clip(&scene, 0);
    assert_eq!(animation.clips[copy].published, None);
    assert_eq!(animation.clips[0].published, Some(published));
    // And it's in the project.
    let folder = std::env::temp_dir().join(format!("kaye-publish-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("walk.kaye");
    let view: project::View = serde_json::from_value(json!({ "frame": 0, "target": [0, 0, 0], "yaw": 0, "pitch": 0, "dist": 10, "ortho": false, "floor_y": 0, "camera": null, "preview": false, "through": false })).unwrap();
    project::save(&path, &scene, &animation, &view).unwrap();
    let opened = project::load(&path).unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
    let ids: Vec<_> = opened.animation.clips.iter().map(|c| c.published).collect();
    assert_eq!(ids, [Some(published), None]);
}
