//! MCP tools beyond posing: objects and cameras, modifiers, animations and timing, and what
//! the window does, such as Preferences and selecting.

use std::path::Path;

use kaye::animation::Animation;
use kaye::import::import_file;
use kaye::mcp::tools::{self, Framing, Outcome, Pick, View, Window};
use kaye::modifiers::ModifierKind;
use kaye::plugins::Workspace;
use kaye::settings::{Settings, Shading};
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

/// Runs a tool, putting everything back if it fails, as the window does.
fn run(ws: &mut Workspace, tool: &str, value: Value) -> Result<Outcome, String> {
    let (scene, animation) = (ws.scene.clone(), ws.animation.clone());
    let outcome = tools::run(tool, &args(value), ws, None);
    if outcome.is_err() {
        (ws.scene, ws.animation) = (scene, animation);
    }
    outcome
}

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

fn window(ws: &mut Workspace, tool: &str, value: Value) -> Window {
    match run(ws, tool, value) {
        Ok(Outcome::Window(window)) => window,
        other => panic!("{tool} should be left for the window, not {other:?}"),
    }
}

fn close(value: &Value, wanted: &[f64]) -> bool {
    value.as_array().is_some_and(|v| v.len() == wanted.len() && v.iter().zip(wanted).all(|(v, w)| (v.as_f64().unwrap() - w).abs() < 0.01))
}

fn bone(ws: &Workspace, name: &str) -> usize {
    ws.scene.bones.iter().position(|b| b.name == name && !b.removed).unwrap()
}

#[test]
fn shapes_are_spawned_changed_and_read_back() {
    let mut ws = workspace();
    let text = said(&mut ws, "add_object", json!({ "kind": "block", "name": "Table", "position": [10, 1.5, 0], "size": [6, 1, 4], "color": [120, 80, 40], "material": "wood" }));
    assert!(text.starts_with("Added the shape \"Table\" at [10.0,1.5,0.0]"), "{text}");
    let table = bone(&ws, "Table");
    assert_eq!(ws.selected, vec![table], "a new shape is selected");
    let read = json_of(&mut ws, "get_object", json!({ "object": "table" }));
    assert_eq!(read["kind"], "Shape");
    assert_eq!(read["shape"], "Block");
    assert!(close(&read["position"], &[10.0, 1.5, 0.0]) && close(&read["size"], &[6.0, 1.0, 4.0]), "{read}");
    assert_eq!(read["color"], json!([120, 80, 40]));
    assert_eq!(read["material"], "Wood");
    assert_eq!(read["keys"], json!([]));

    let text = said(&mut ws, "set_object", json!({ "object": "Table", "position": [0, 2, -5], "rotation": [0, 45, 0], "transparency": 0.5, "name": "Desk" }));
    assert!(text.starts_with("Desk, called Table before:"), "{text}");
    let read = json_of(&mut ws, "get_object", json!({ "object": "Desk" }));
    assert!(close(&read["position"], &[0.0, 2.0, -5.0]) && close(&read["rotation"], &[0.0, 45.0, 0.0]), "{read}");
    assert_eq!(read["transparency"], 0.5);
    assert!(ws.animation.tracks.get(&table).is_none(), "a shape with no keys isn't keyed by moving it");

    // A name something else has gets a number, so each can be told apart.
    let text = said(&mut ws, "add_object", json!({ "kind": "sphere", "name": "Desk" }));
    assert!(text.contains("\"Desk 2\""), "{text}");
    // One not placed lands on the floor, beside everything there.
    let read = json_of(&mut ws, "get_object", json!({ "object": "Desk 2" }));
    assert!((read["position"][1].as_f64().unwrap() - 1.0).abs() < 0.01, "{read}");

    assert!(refused(&mut ws, "add_object", json!({ "kind": "block", "size": [0, 1, 1] })).contains("out of range"));
    assert!(refused(&mut ws, "add_object", json!({ "kind": "block", "material": "Cheese" })).starts_with("There's no material called \"Cheese\"."));
    assert!(refused(&mut ws, "add_object", json!({ "kind": "spaceship" })).starts_with("kind is one of"));
    assert!(refused(&mut ws, "set_object", json!({ "object": "Desk", "fov": 50 })).contains("doesn't take fov"));
    assert!(refused(&mut ws, "set_object", json!({ "object": "Nowhere" })).starts_with("There's nothing called \"Nowhere\" in the Workspace. It has:"));
}

#[test]
fn folders_hold_objects_and_go_with_them() {
    let mut ws = workspace();
    said(&mut ws, "add_object", json!({ "kind": "folder", "name": "Props" }));
    said(&mut ws, "add_object", json!({ "kind": "cylinder", "name": "Pillar", "folder": "Props" }));
    said(&mut ws, "add_object", json!({ "kind": "folder", "name": "Inner", "folder": "Props" }));
    let scene = json_of(&mut ws, "get_scene", json!({}));
    let pillar = scene["objects"].as_array().unwrap().iter().find(|o| o["name"] == "Pillar").unwrap().clone();
    assert_eq!(pillar["folder"], "Props");
    assert_eq!(scene["folders"], json!([{ "name": "Props" }, { "name": "Inner", "folder": "Props" }]));
    let props = json_of(&mut ws, "get_object", json!({ "object": "Props" }));
    assert_eq!(props["contents"], json!(["Pillar", "Inner"]));
    assert_eq!(refused(&mut ws, "set_object", json!({ "object": "Props", "folder": "Inner" })), "A folder can't go inside itself.");
    assert!(refused(&mut ws, "set_object", json!({ "object": "Props", "size": [1, 1, 1] })).contains("doesn't take size"));
    said(&mut ws, "set_object", json!({ "object": "Pillar", "folder": "" }));
    said(&mut ws, "set_object", json!({ "object": "Pillar", "folder": "Inner" }));
    let text = said(&mut ws, "delete_objects", json!({ "objects": ["Props"] }));
    assert_eq!(text, "Deleted Props.");
    let scene = json_of(&mut ws, "get_scene", json!({}));
    assert!(!scene.to_string().contains("Pillar") && scene.get("folders").is_none(), "{scene}");
}

#[test]
fn a_rig_moves_as_a_whole_and_is_never_keyed() {
    let mut ws = workspace();
    let rig = ws.scene.rigs[0].name.clone();
    let text = said(&mut ws, "set_object", json!({ "object": rig, "position": [5, 0, 0] }));
    assert!(text.contains("standing at [5.0,0.0,0.0]"), "{text}");
    let read = json_of(&mut ws, "get_object", json!({ "object": rig }));
    assert!(close(&read["position"], &[5.0, 0.0, 0.0]), "where it stands: {read}");
    assert!(read["joints"].as_u64().unwrap() >= 15);
    assert!(refused(&mut ws, "set_object", json!({ "object": rig, "key": true })).contains("never keyed"));
    // Facing a point turns it about Y only, so it stays upright.
    said(&mut ws, "set_object", json!({ "object": rig, "look_at": [100, 50, 0] }));
    let read = json_of(&mut ws, "get_object", json!({ "object": rig }));
    assert!(close(&read["position"], &[5.0, 0.0, 0.0]), "turning leaves it standing where it was: {read}");
    let turn = &read["rotation"];
    assert!(turn[0].as_f64().unwrap().abs() < 0.01 && turn[2].as_f64().unwrap().abs() < 0.01, "{turn}");
    assert!((turn[1].as_f64().unwrap() + 90.0).abs() < 0.01, "facing +X is a turn of -90 about Y: {turn}");
}

#[test]
fn a_camera_is_placed_aimed_and_animated() {
    let mut ws = workspace();
    said(&mut ws, "set_range", json!({ "end": 30 }));
    let text = said(&mut ws, "add_object", json!({ "kind": "camera", "name": "Shot", "position": [0, 5, 20], "look_at": [0, 5, 0], "fov": 50, "key": true }));
    assert!(text.contains("keyed on frame 0"), "{text}");
    let read = json_of(&mut ws, "get_object", json!({ "object": "Shot" }));
    assert_eq!(read["kind"], "Camera");
    assert!(close(&read["position"], &[0.0, 5.0, 20.0]) && close(&read["rotation"], &[0.0, 0.0, 0.0]), "looking along -Z: {read}");
    assert_eq!(read["fov"], 50.0);
    assert!(refused(&mut ws, "set_object", json!({ "object": "Shot", "color": "#ff0000" })).contains("doesn't take color"));

    // Keyed on another frame, it moves between the two.
    said(&mut ws, "set_object", json!({ "object": "Shot", "frame": 30, "position": [20, 5, 0], "look_at": [0, 5, 0], "fov": 30, "key": true }));
    let camera = bone(&ws, "Shot");
    assert_eq!(ws.animation.tracks[&camera].keys.iter().map(|k| k.frame).collect::<Vec<_>>(), vec![0, 30]);
    let end = json_of(&mut ws, "get_object", json!({ "object": "Shot", "frame": 30 }));
    assert!(close(&end["position"], &[20.0, 5.0, 0.0]) && close(&end["rotation"], &[0.0, 90.0, 0.0]), "looking along -X: {end}");
    let middle = json_of(&mut ws, "get_object", json!({ "object": "Shot", "frame": 15 }));
    let x = middle["position"][0].as_f64().unwrap();
    assert!(x > 1.0 && x < 19.0, "halfway it's on its way: {middle}");
    let fov = middle["fov"].as_f64().unwrap();
    assert!(fov > 30.0 && fov < 50.0, "and so is its field of view: {middle}");
    assert_eq!(middle["keys"], json!([0, 30]));
    assert_eq!(ws.frame, 30, "reading frame 15 left Kaye where it was");

    // Once it has keys, moving it keys it too, or its keys would put it back.
    let text = said(&mut ws, "set_object", json!({ "object": "Shot", "frame": 10, "position": [5, 8, 15] }));
    assert!(text.contains("keyed on frame 10"), "{text}");
    let text = said(&mut ws, "set_object", json!({ "object": "Shot", "position": [5, 9, 15], "key": false }));
    assert!(text.ends_with("Key it to keep it."), "{text}");

    // Its easing changes like a bone's.
    said(&mut ws, "set_easing", json!({ "rig": "Shot", "style": "Linear" }));
    assert!(ws.animation.tracks[&camera].keys.iter().all(|k| k.easing.style == kaye::animation::EaseStyle::Linear));

    match run(&mut ws, "view_picture", json!({ "camera": "Shot", "frame": 15 })) {
        Ok(Outcome::Picture(picture)) => assert_eq!((picture.view, picture.frame), (View::Camera(camera), 15)),
        other => panic!("a picture through the camera, not {other:?}"),
    }
    let rig = ws.scene.rigs[0].name.clone();
    assert!(refused(&mut ws, "view_picture", json!({ "camera": rig })).ends_with("isn't a camera."));
}

#[test]
fn a_shape_can_follow_a_bone() {
    let mut ws = workspace();
    said(&mut ws, "add_object", json!({ "kind": "sphere", "name": "Ball", "position": [3, 3, 0] }));
    let text = said(&mut ws, "set_object", json!({ "object": "Ball", "follows": "RightWrist" }));
    assert!(text.ends_with("following RightWrist."), "{text}");
    let read = json_of(&mut ws, "get_object", json!({ "object": "Ball" }));
    assert!(close(&read["position"], &[3.0, 3.0, 0.0]), "following leaves it where it was: {read}");
    assert!(read["follows"].as_str().unwrap().ends_with("/RightWrist"), "{read}");
    said(&mut ws, "set_pose", json!({ "poses": [{ "bone": "RightShoulder", "rx": 90 }] }));
    let moved = json_of(&mut ws, "get_object", json!({ "object": "Ball" }));
    assert!(!close(&moved["position"], &[3.0, 3.0, 0.0]), "it moves with the arm: {moved}");
    assert!(refused(&mut ws, "set_object", json!({ "object": "Ball", "follows": "Tail" })).starts_with("No rig has a joint called \"Tail\"."));
}

#[test]
fn renaming_is_undone_with_everything_else() {
    let mut ws = workspace();
    said(&mut ws, "add_object", json!({ "kind": "block", "name": "Crate" }));
    let before = ws.scene.rig_state();
    said(&mut ws, "set_object", json!({ "object": "Crate", "name": "Box" }));
    ws.scene.restore_rig_state(&before);
    let crate_bone = bone(&ws, "Crate");
    let rig = ws.scene.bones[crate_bone].rig;
    let part = ws.scene.bones[crate_bone].part.unwrap();
    assert_eq!((ws.scene.rigs[rig].name.as_str(), ws.scene.parts[part].name.as_str()), ("Crate", "Crate"));
}

#[test]
fn every_kind_of_modifier_can_be_added_set_and_read() {
    let mut ws = workspace();
    said(&mut ws, "set_range", json!({ "end": 10 }));
    let text = said(&mut ws, "add_modifier", json!({ "bone": "LeftAnkle", "kind": "ik", "pole": true, "twist": 20, "bend_limit": 120 }));
    assert!(text.contains("with the pole") && text.contains("twisted 20") && text.contains("folding at most 120"), "{text}");
    let read = json_of(&mut ws, "get_modifiers", json!({ "bones": ["LeftAnkle"] }));
    let ik = &read["modifiers"][0];
    assert_eq!((ik["kind"].as_str(), ik["mode"].as_str(), ik["bend_limit"].as_f64()), (Some("ik"), Some("ik"), Some(120.0)));
    assert!(ik["pole"].is_string() && ik["chain"].as_u64() == Some(2), "{ik}");
    assert!(refused(&mut ws, "set_modifier", json!({ "bone": "LeftAnkle", "kind": "ik", "chain": 9 })).starts_with("chain goes from 1 to"));
    assert!(refused(&mut ws, "set_modifier", json!({ "bone": "LeftAnkle", "kind": "ik", "stiffness": 1 })).starts_with("Inverse Kinematics doesn't take stiffness."));
    let text = said(&mut ws, "set_modifier", json!({ "bone": "LeftAnkle IK", "kind": "ik", "mode": "fk" }));
    assert!(text.contains("switched to FK"), "a target stands for its bone: {text}");
    let read = json_of(&mut ws, "get_modifiers", json!({ "bones": ["LeftAnkle"] }));
    assert_eq!(read["modifiers"][0]["mode"], "fk");
    said(&mut ws, "set_modifier", json!({ "bone": "LeftAnkle", "kind": "ik", "influence": 0.5, "key": false }));

    let text = said(&mut ws, "add_modifier", json!({ "bone": "Neck", "kind": "look_at" }));
    assert!(text.contains("\"Neck Look At\""), "{text}");
    said(&mut ws, "add_modifier", json!({ "bone": "RightShoulder", "kind": "copy_bone", "source": "LeftShoulder", "rotation": true, "amount": 0.5 }));
    said(&mut ws, "add_modifier", json!({ "bone": "Waist", "kind": "limit_rotation", "y": [-30, 30], "x": false }));
    said(&mut ws, "add_modifier", json!({ "bone": "LeftWrist", "kind": "spring", "stiffness": 0.2, "damping": 0.6, "gravity": 50 }));
    said(&mut ws, "add_modifier", json!({ "bone": "RightElbow", "kind": "unparent", "rotation": false, "follow": "UpperTorso" }));
    said(&mut ws, "add_modifier", json!({ "bone": "Root", "kind": "ragdoll", "gravity": 100, "affects_body": true }));
    // Any part of a limb will do for IK, and either of its controls stands for it.
    let text = said(&mut ws, "add_modifier", json!({ "bone": "RightKnee", "kind": "ik", "planted": true }));
    assert!(text.starts_with("Added Inverse Kinematics to RightAnkle, kept planted.") && text.contains("\"RightHip Top\" moves the top of it."), "{text}");
    assert!(refused(&mut ws, "add_modifier", json!({ "bone": "RightAnkle", "kind": "foot_lock" })).starts_with("There's no modifier called \"foot_lock\"."));
    let read = json_of(&mut ws, "get_modifiers", json!({ "bones": ["RightHip Top"] }));
    let ik = &read["modifiers"][0];
    assert_eq!((ik["bone"].as_str(), ik["top"].as_str(), ik["planted"].as_bool()), (Some("RightAnkle"), Some("RightHip Top"), Some(true)));
    let text = said(&mut ws, "set_modifier", json!({ "bone": "RightHip", "kind": "ik", "top_follows": "world", "planted": false }));
    assert!(text.contains("its top control following the world") && text.contains("let off its target"), "{text}");
    said(&mut ws, "set_modifier", json!({ "bone": "RightAnkle", "kind": "ik", "top": false }));
    assert!(json_of(&mut ws, "get_modifiers", json!({ "bones": ["RightAnkle"] }))["modifiers"][0]["top"].is_null());
    assert!(refused(&mut ws, "set_modifier", json!({ "bone": "RightAnkle", "kind": "ik", "top_follows": "world" })).starts_with("It has no top control"));

    let all = json_of(&mut ws, "get_modifiers", json!({}));
    let kind_on = |kind: &str| all["modifiers"].as_array().unwrap().iter().find(|m| m["kind"] == kind).unwrap().clone();
    assert_eq!(kind_on("copy_bone")["source"], "LeftShoulder");
    assert_eq!(kind_on("copy_bone")["amount"], 0.5);
    assert_eq!(kind_on("limit_rotation")["y"], json!([-30.0, 30.0]));
    assert_eq!(kind_on("limit_rotation")["x"], json!(false));
    assert_eq!((kind_on("spring")["stiffness"].as_f64(), kind_on("spring")["gravity"].as_f64()), (Some(0.2), Some(50.0)));
    assert_eq!((kind_on("unparent")["rotation"].as_bool(), kind_on("unparent")["follow"].as_str()), (Some(false), Some("Waist")), "a part stands for the joint it hangs from");
    assert_eq!(kind_on("ragdoll")["affects_body"], true);
    assert!(refused(&mut ws, "add_modifier", json!({ "bone": "RightElbow", "kind": "unparent", "follow": "RightWrist" })).contains("has Unparent already"));
    assert!(refused(&mut ws, "add_modifier", json!({ "bone": "Head", "kind": "unparent", "follow": "Head" })).contains("chase its own tail"));
    assert!(refused(&mut ws, "add_modifier", json!({ "bone": "Head", "kind": "teleport" })).starts_with("There's no modifier called \"teleport\"."));

    let text = said(&mut ws, "remove_modifier", json!({ "bone": "Neck", "kind": "look_at" }));
    assert_eq!(text, "Took Look At off Neck.");
    assert!(!ws.scene.bones.iter().any(|b| b.name == "Neck Look At" && !b.removed), "its target went with it");
    let message = refused(&mut ws, "remove_modifier", json!({ "bone": "Neck", "kind": "look_at" }));
    assert_eq!(message, "Neck has no modifiers.");
    let text = said(&mut ws, "bake_modifiers", json!({ "kinds": ["spring"] }));
    assert!(text.starts_with("Baked 1 modifier on LeftWrist"), "{text}");
    assert!(!ws.scene.modifiers.iter().any(|m| matches!(m.kind, ModifierKind::Spring(_))));
}

#[test]
fn a_shake_goes_on_a_limb_a_target_or_a_camera() {
    let mut ws = workspace();
    said(&mut ws, "set_range", json!({ "end": 20 }));
    let text = said(&mut ws, "add_modifier", json!({ "bone": "LeftWrist", "kind": "shake", "turn": 12, "speed": 8, "seed": 5 }));
    assert_eq!(text, "Added Shake to LeftWrist, turn 12, speed 8, seed 5.");
    // On a foot under IK it goes on the target, as in the window.
    said(&mut ws, "add_modifier", json!({ "bone": "LeftAnkle", "kind": "ik" }));
    let text = said(&mut ws, "add_modifier", json!({ "bone": "LeftAnkle", "kind": "shake", "move": 0.3 }));
    assert!(text.starts_with("Added Shake to LeftAnkle IK, move 0.3"), "{text}");
    let text = said(&mut ws, "set_modifier", json!({ "bone": "LeftAnkle", "kind": "shake", "influence": 0.25, "frame": 10 }));
    assert!(text.contains("influence 0.25, keyed on frame 10"), "{text}");
    let read = json_of(&mut ws, "get_modifiers", json!({ "bones": ["LeftAnkle IK"] }));
    let shake = read["modifiers"].as_array().unwrap().iter().find(|m| m["kind"] == "shake").unwrap();
    assert_eq!((shake["influence"].as_f64(), shake["keyed_on"].as_str()), (Some(0.25), Some("LeftAnkle IK Shake")));
    // Taking the top control off with a shake on it leaves the rest to be set as well.
    said(&mut ws, "add_modifier", json!({ "bone": "LeftHip Top", "kind": "shake" }));
    let text = said(&mut ws, "set_modifier", json!({ "bone": "LeftAnkle", "kind": "ik", "top": false, "twist": 15 }));
    assert!(text.contains("with no top control") && text.contains("twisted 15"), "{text}");
    said(&mut ws, "add_object", json!({ "kind": "camera", "name": "Shot" }));
    let text = said(&mut ws, "add_modifier", json!({ "rig": "Shot", "kind": "shake", "roughness": 0.9 }));
    assert_eq!(text, "Added Shake to Shot, roughness 0.9.");
    assert!(refused(&mut ws, "add_modifier", json!({ "rig": "Shot", "kind": "spring" })).contains("modifiers like that go on joints"));
    assert!(refused(&mut ws, "set_modifier", json!({ "rig": "Shot", "kind": "shake", "speed": 90 })).contains("speed"));
    let text = said(&mut ws, "bake_modifiers", json!({ "rig": "Shot" }));
    assert!(text.starts_with("Baked 1 modifier on Shot"), "{text}");
}

#[test]
fn a_ragdoll_is_pushed_held_and_told_what_to_land_on() {
    let mut ws = workspace();
    said(&mut ws, "add_object", json!({ "kind": "block", "name": "Step" }));
    let text = said(&mut ws, "add_modifier", json!({ "bone": "Root", "kind": "ragdoll", "affects_body": true, "stiffness": 0.4, "push": 60, "push_direction": 90, "push_lift": 30, "collides_with": "floor" }));
    assert!(["stiffness 0.4", "push 60", "push direction 90", "push lift 30", "colliding with floor"].iter().all(|part| text.contains(part)), "{text}");
    let read = |ws: &mut Workspace| json_of(ws, "get_modifiers", json!({ "bones": ["Root"] }))["modifiers"][0].clone();
    let ragdoll = read(&mut ws);
    assert_eq!((ragdoll["push_direction"].as_f64(), ragdoll["collides_with"].as_str()), (Some(90.0), Some("floor")));
    // Naming something to land on means only that.
    let text = said(&mut ws, "set_modifier", json!({ "bone": "Root", "kind": "ragdoll", "objects": ["Step"] }));
    assert!(text.contains("landing on Step"), "{text}");
    assert_eq!(read(&mut ws)["collides_with"], "chosen");
    assert!(refused(&mut ws, "set_modifier", json!({ "bone": "Root", "kind": "ragdoll", "collides_with": "walls" })).contains("everything, floor or chosen"));
    assert!(refused(&mut ws, "set_modifier", json!({ "bone": "Root", "kind": "ragdoll", "push": 900 })).contains("push"));
    let text = said(&mut ws, "bake_modifiers", json!({}));
    assert!(text.starts_with("Baked 1 modifier"), "{text}");
}

#[test]
fn preferences_change_when_everything_fits() {
    let mut settings = Settings::default();
    let text = tools::change_settings(&mut settings, &json!({ "viewport": { "show_grid": false, "shading": "Shaded" }, "lighting": { "sun_elevation": 30 } })).unwrap();
    assert_eq!(text, "Changed lighting.sun_elevation, viewport.shading, viewport.show_grid.");
    assert!(!settings.viewport.show_grid && settings.viewport.shading == Shading::Shaded && settings.lighting.sun_elevation == 30.0);
    let before = settings.clone();
    let wrong = |changes: Value| {
        let mut copy = before.clone();
        let message = tools::change_settings(&mut copy, &changes).unwrap_err();
        assert_eq!(copy, before, "nothing changed for {changes}");
        message
    };
    assert!(wrong(json!({ "viewport": { "sparkles": true } })).starts_with("viewport has no sparkles. It has:"));
    assert!(wrong(json!({ "weather": {} })).starts_with("Preferences have no section called weather."));
    assert_eq!(wrong(json!({ "system": { "roblox_api_key": "x" } })), "system.roblox_api_key is the owner's to change, in Preferences.");
    assert_eq!(wrong(json!({ "system": { "ai_apps": false } })), "system.ai_apps is the owner's to change, in Preferences.");
    assert_eq!(wrong(json!({ "interface": { "ui_scale": 9 } })), "interface.ui_scale 9 is out of range. It goes from 0.75 to 2.");
    assert!(wrong(json!({ "viewport": { "show_grid": "maybe" } })).starts_with("That doesn't fit Preferences:"));
    assert!(wrong(json!({ "viewport": { "shading": "Cartoon" } })).contains("unknown variant"));
    assert!(wrong(json!({ "viewport": 3 })).starts_with("viewport is a section."));
    assert!(wrong(json!({ "keys": { "FootLock": "K" } })).starts_with("keys can't take FootLock."));
    assert!(wrong(json!({ "keys": { "InsertKey": "Nothing" } })).starts_with("keys can't take InsertKey."));
    assert_eq!(wrong(json!({ "system": { "shadow_resolution": 3000 } })), "system.shadow_resolution is 1024, 2048 or 4096.");
    // Interface colors are a map, which takes any color's key.
    tools::change_settings(&mut settings, &json!({ "theme": { "colors": { "timeline": [10, 20, 30] } } })).unwrap();
    assert_eq!(settings.theme.colors["timeline"], [10, 20, 30]);

    settings.system.roblox_api_key = "secret".to_string();
    let read = tools::read_settings(&settings, None).unwrap();
    assert!(!read.contains("secret") && !read.contains("roblox_api_key") && !read.contains("ai_port"), "{read}");
    let lighting: Value = serde_json::from_str(&tools::read_settings(&settings, Some("lighting")).unwrap()).unwrap();
    assert_eq!(lighting["lighting"]["sun_elevation"], 30.0);
}

#[cfg(windows)]
#[test]
fn a_video_is_asked_for_with_only_what_kaye_can_make() {
    let mut ws = workspace();
    let path = std::env::temp_dir().join("kaye-never-written");
    match window(&mut ws, "render_animation", json!({ "path": path, "size": 720, "shape": "9:16", "start": 2, "end": 9 })) {
        Window::Render(render) => {
            assert_eq!(render.path, path.with_extension("mp4"));
            assert_eq!((render.side, render.shape, render.fps, render.start, render.end), (Some(720), Some("9:16"), None, Some(2), Some(9)));
        }
        other => panic!("{other:?}"),
    }
    refused(&mut ws, "render_animation", json!({ "path": "walk.mp4" }));
    refused(&mut ws, "render_animation", json!({ "path": path, "size": 900 }));
    refused(&mut ws, "render_animation", json!({ "path": path, "start": 9, "end": 2 }));
    refused(&mut ws, "render_animation", json!({ "path": path, "camera": "Nobody" }));
}

#[test]
fn window_tools_are_checked_then_left_for_the_window() {
    let mut ws = workspace();
    let neck = bone(&ws, "Neck");
    match window(&mut ws, "select", json!({ "bones": ["Neck", "Head"] })) {
        Window::Select(picks) => assert_eq!(picks[0], Pick::Bone(neck)),
        other => panic!("{other:?}"),
    }
    said(&mut ws, "add_object", json!({ "kind": "camera", "name": "Cam" }));
    let camera = bone(&ws, "Cam");
    match window(&mut ws, "select", json!({ "objects": ["Cam"] })) {
        Window::Select(picks) => assert_eq!(picks, vec![Pick::Bone(camera)], "a camera is picked as itself"),
        other => panic!("{other:?}"),
    }
    assert!(matches!(window(&mut ws, "select", json!({})), Window::Select(picks) if picks.is_empty()));
    match window(&mut ws, "set_view", json!({ "view": "top", "frame": "all", "camera": "Cam", "camera_view": true })) {
        Window::View(view) => assert_eq!((view.framing, view.camera, view.camera_view), (Some(Framing::All), Some(camera), Some(true))),
        other => panic!("{other:?}"),
    }
    assert!(refused(&mut ws, "set_view", json!({})).starts_with("set_view needs something to change"));
    assert!(matches!(window(&mut ws, "undo", json!({ "steps": 3 })), Window::Undo { steps: 3, redo: false }));
    assert!(matches!(window(&mut ws, "redo", json!({})), Window::Undo { steps: 1, redo: true }));
    assert!(refused(&mut ws, "undo", json!({ "steps": 0 })).contains("from 1 to 100"));
    assert!(matches!(window(&mut ws, "get_settings", json!({ "section": "Lighting" })), Window::Settings(Some(s)) if s == "lighting"));
    match window(&mut ws, "publish_animation", json!({ "name": "Hero Walk" })) {
        Window::Publish { clip, name, description } => assert_eq!((clip, name.as_deref(), description), (0, Some("Hero Walk"), None)),
        other => panic!("{other:?}"),
    }
    refused(&mut ws, "publish_animation", json!({ "animation": "Backflip" }));
    ws.animation.clips[0].published = Some(kaye::animation::OnRoblox { id: 90071992547, group: None });
    let scene: Value = serde_json::from_str(&said(&mut ws, "get_scene", json!({}))).unwrap();
    let name = ws.animation.clips[0].name.clone();
    assert!(scene.to_string().contains(&format!("\"published\":{{\"{name}\":90071992547}}")), "{scene}");
    assert!(refused(&mut ws, "import_file", json!({ "path": "rig.rbxm" })).contains("isn't a full path"));
    let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/R15Rig.rbxm");
    assert!(matches!(window(&mut ws, "import_file", json!({ "path": sample })), Window::Import(path) if path == sample));
}

#[test]
fn animations_are_duplicated_copied_and_deleted() {
    let mut ws = workspace();
    said(&mut ws, "set_pose", json!({ "poses": [{ "bone": "Neck", "ry": 20 }] }));
    let text = said(&mut ws, "duplicate_animation", json!({}));
    assert!(text.starts_with("Copied \"") && text.ends_with("and switched to the copy."), "{text}");
    let scene = json_of(&mut ws, "get_scene", json!({}));
    let animations = scene["objects"][0]["animations"].as_array().unwrap().clone();
    assert_eq!(animations.len(), 2);
    let copy = animations[1].as_str().unwrap();
    assert_eq!(scene["objects"][0]["playing"], copy);
    let text = said(&mut ws, "delete_animation", json!({ "animation": copy }));
    assert!(text.starts_with(&format!("Deleted \"{copy}\".")), "{text}");
    let only = animations[0].as_str().unwrap().to_string();
    assert!(refused(&mut ws, "delete_animation", json!({ "animation": only })).contains("only animation"));
}

#[test]
fn keys_clean_up_and_a_step_makes_a_cycle() {
    let mut ws = workspace();
    said(&mut ws, "set_range", json!({ "end": 40 }));
    assert!(refused(&mut ws, "clean_up_keys", json!({})).contains("no keys"));
    assert!(refused(&mut ws, "mirror_cycle", json!({})).contains("no keys to mirror"));
    assert!(said(&mut ws, "get_walk_speed", json!({})).starts_with("The feet don't match"));
    for frame in 0..=20 {
        let turn = 30.0 * (frame as f32 / 40.0 * std::f32::consts::TAU).cos();
        said(&mut ws, "set_pose", json!({ "frame": frame, "poses": [{ "bone": "LeftHip", "rx": turn }, { "bone": "RightHip", "rx": -turn }] }));
    }
    let (left, right) = (bone(&ws, "LeftHip"), bone(&ws, "RightHip"));
    assert_eq!(ws.animation.tracks[&left].keys.len(), 21);
    let text = said(&mut ws, "clean_up_keys", json!({ "bones": ["LeftHip"], "end": 20 }));
    assert!(text.starts_with("Cleaned up 21 keys to "), "{text}");
    assert!(ws.animation.tracks[&left].keys.len() < 7 && ws.animation.tracks[&right].keys.len() == 21);
    said(&mut ws, "clean_up_keys", json!({ "tolerance": 0.05 }));
    assert!(ws.animation.tracks[&right].keys.len() < 7);
    let text = said(&mut ws, "mirror_cycle", json!({}));
    assert!(text.contains("from frame 20") && text.contains("frame 40 is the same pose as frame 0"), "{text}");
    let end = ws.animation.key_at(left, 40).unwrap().pose;
    assert!(ws.animation.looping && end.approx_eq(ws.animation.key_at(left, 0).unwrap().pose));
    let text = said(&mut ws, "get_walk_speed", json!({}));
    assert!(text.starts_with("The feet match a WalkSpeed of "), "{text}");
}

#[test]
fn keys_move_frames_shift_and_breakdowns_mix() {
    let mut ws = workspace();
    said(&mut ws, "set_range", json!({ "end": 40 }));
    said(&mut ws, "set_pose", json!({ "frame": 0, "poses": [{ "bone": "Neck", "ry": 0 }] }));
    said(&mut ws, "set_pose", json!({ "frame": 10, "poses": [{ "bone": "Neck", "ry": 40 }] }));
    let neck = bone(&ws, "Neck");
    let frames = |ws: &Workspace| ws.animation.tracks[&neck].keys.iter().map(|k| k.frame).collect::<Vec<_>>();

    let text = said(&mut ws, "move_keys", json!({ "bones": ["Neck"], "frames": [10], "by": 10 }));
    assert_eq!(text, "Moved 1 key of Neck 10 frames later.");
    assert_eq!(frames(&ws), vec![0, 20]);
    said(&mut ws, "move_keys", json!({ "bones": ["Neck"], "start": 20, "end": 20, "to": 30, "copy": true }));
    assert_eq!(frames(&ws), vec![0, 20, 30]);
    assert!(refused(&mut ws, "move_keys", json!({ "frames": [5], "by": 1 })).starts_with("Those bones have no keys"));
    assert!(refused(&mut ws, "move_keys", json!({ "frames": [0], "by": 1, "to": 3 })).starts_with("Give by or to"));

    let text = said(&mut ws, "shift_frames", json!({ "after": 0, "count": 5 }));
    assert!(text.starts_with("Put 5 frames in after frame 0.") && text.contains("from 0 to 45"), "{text}");
    assert_eq!(frames(&ws), vec![0, 25, 35]);
    said(&mut ws, "shift_frames", json!({ "after": 30, "count": -5 }));
    assert_eq!(frames(&ws), vec![0, 25], "the key in the frames taken out went with them");

    let text = said(&mut ws, "breakdown", json!({ "bones": ["Neck"], "frame": 5, "amount": 0.5 }));
    assert!(text.starts_with("Keyed a breakdown 50% of the way along on frame 5"), "{text}");
    assert_eq!(frames(&ws), vec![0, 5, 25]);
    assert!(refused(&mut ws, "breakdown", json!({ "bones": ["LeftKnee"], "frame": 5, "amount": 0.5 })).contains("no keys either side"));

    let text = said(&mut ws, "clear_pose", json!({ "bones": ["Neck"], "frame": 25 }));
    assert_eq!(text, "Cleared the pose of Neck, keyed on frame 25.");
    let pose = json_of(&mut ws, "get_pose", json!({ "bones": ["Neck"] }))["poses"][0].clone();
    assert_eq!(pose["ry"], 0.0);
}

#[test]
fn markers_and_onion_skins_come_and_go() {
    let mut ws = workspace();
    said(&mut ws, "add_marker", json!({ "frame": 12, "name": "Step", "value": "left" }));
    assert_eq!(ws.animation.markers().len(), 1);
    assert_eq!((ws.animation.markers()[0].frame, ws.animation.markers()[0].value.as_str()), (12, "left"));
    assert!(refused(&mut ws, "delete_marker", json!({ "name": "Jump" })).contains("\"Step\" on frame 12"));
    assert_eq!(said(&mut ws, "delete_marker", json!({ "frame": 12 })), "Deleted 1 marker.");

    let text = said(&mut ws, "set_onion_skin", json!({ "before": 2, "after": 3, "mode": "frames", "step": 4, "after_color": "#00ff00" }));
    assert_eq!(text, format!("{} has an onion skin of 2 before and 3 after, on every 4 frames.", ws.scene.rigs[0].name));
    assert_eq!(ws.scene.rigs[0].onion.unwrap().after_color, [0, 255, 0]);
    assert!(refused(&mut ws, "set_onion_skin", json!({ "before": 20 })).contains("out of range"));
    said(&mut ws, "set_onion_skin", json!({ "on": false }));
    assert!(ws.scene.rigs[0].onion.is_none());
}

#[test]
fn key_types_and_priority_change() {
    let mut ws = workspace();
    said(&mut ws, "set_pose", json!({ "poses": [{ "bone": "Neck", "ry": 10 }] }));
    let text = said(&mut ws, "set_easing", json!({ "bones": ["Neck"], "key_type": "breakdown" }));
    assert_eq!(text, "Set 1 key to the Breakdown type.");
    assert!(refused(&mut ws, "set_easing", json!({})).starts_with("set_easing needs style or key_type."));
    let text = said(&mut ws, "set_range", json!({ "priority": "Movement" }));
    assert!(text.ends_with("at Movement priority."), "{text}");
    assert!(refused(&mut ws, "set_range", json!({ "priority": "Urgent" })).starts_with("There's no priority called \"Urgent\"."));
}

#[cfg(feature = "later")]
#[test]
fn a_mesh_gets_a_skeleton() {
    let scene = import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/models/man.obj")).unwrap().scene;
    let mut ws = Workspace { scene, animation: Animation::default(), rig: Some(0), ..Workspace::default() };
    assert!(refused(&mut ws, "edit_bones", json!({ "action": "attach" })).contains("no bones"));
    said(&mut ws, "edit_bones", json!({ "action": "ready_made", "skeleton": "biped" }));
    let text = said(&mut ws, "edit_bones", json!({ "action": "add", "name": "Antenna", "parent": "Head", "position": [0, 9, 0] }));
    assert_eq!(text, "Added Antenna.");
    said(&mut ws, "edit_bones", json!({ "action": "rename", "bones": ["Antenna"], "name": "Aerial" }));
    said(&mut ws, "edit_bones", json!({ "action": "attach" }));
    assert!(refused(&mut ws, "edit_bones", json!({ "action": "move", "bones": ["Aerial"] })).contains("needs position"));
    said(&mut ws, "edit_bones", json!({ "action": "move", "bones": ["Aerial"], "position": [1, 9, 0] }));
    let bones = json_of(&mut ws, "list_bones", json!({}));
    let aerial = bones["bones"].as_array().unwrap().iter().find(|b| b["name"] == "Aerial").unwrap().clone();
    assert_eq!((aerial["parent"].as_str(), aerial["position"][0].as_f64()), (Some("Head"), Some(1.0)));
    said(&mut ws, "edit_bones", json!({ "action": "delete", "bones": ["Aerial"] }));
    assert!(!ws.scene.at_rest.0);
    let turned = said(&mut ws, "set_pose", json!({ "poses": [{ "bone": "LeftUpperArm", "rx": 40 }] }));
    assert!(!turned.is_empty());
}

#[test]
fn lights_and_effects_are_read_and_moved() {
    use kaye::instances::{self, Holder, Kind};
    use kaye::math::Xf;
    let mut ws = workspace();
    let add = |ws: &mut Workspace, kind: Kind, into, name: &str| instances::add(&mut ws.scene, kind, into, name, instances::Object::new(kind), Xf::IDENTITY);
    add(&mut ws, Kind::PointLight, Some(Holder::Part(0)), "Glow");
    add(&mut ws, Kind::Emitter, None, "Smoke");
    ws.scene.evaluate();
    let rig = ws.scene.rigs[0].name.clone();
    let glow = json_of(&mut ws, "get_object", json!({ "object": rig }))["lights_and_effects"][0].clone();
    assert_eq!((glow["name"].as_str(), glow["settings"]["enabled"].as_bool()), (Some("Glow"), Some(true)));
    said(&mut ws, "set_object", json!({ "object": "Smoke", "position": [1.0, 5.0, 2.0], "key": true }));
    let smoke = json_of(&mut ws, "get_object", json!({ "object": "Smoke" }));
    assert_eq!(smoke["lights_and_effects"].as_array().unwrap().len(), 1);
    assert!(smoke["position"].to_string().contains('5'), "{smoke}");
    refused(&mut ws, "set_object", json!({ "object": "Smoke", "size": [1.0, 1.0, 1.0] }));
}
