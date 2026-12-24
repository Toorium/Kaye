//! Animations written as a Roblox KeyframeSequence. Files are read back and played through
//! plain Roblox joint math, with nothing of Kaye's solving them.

use std::collections::HashMap;
use std::path::Path;

use glam::{Quat, Vec3};
use kaye::animation::Animation;
use kaye::export;
use kaye::import::import_file;
use kaye::math::Xf;
use kaye::modifiers;
use kaye::scene::{BoneId, BoneKind, BoneLink, Scene};
use rbx_dom_weak::{Instance, WeakDom};
use rbx_types::Variant;
use ustr::ustr;

fn sample(name: &str) -> Scene {
    import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(name)).unwrap().scene
}

fn bone_named(scene: &Scene, name: &str) -> BoneId {
    scene.bones.iter().position(|b| b.name == name).unwrap_or_else(|| panic!("no bone {name}"))
}

fn write_and_read(scene: &Scene, animation: &Animation) -> WeakDom {
    let path = std::env::temp_dir().join(format!("kaye-export-{}-{:?}.rbxm", std::process::id(), std::thread::current().id()));
    export::write_animation(&path, scene, animation, 0).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).ok();
    rbx_binary::from_reader(&bytes[..]).unwrap()
}

fn children<'a>(dom: &'a WeakDom, inst: &'a Instance) -> impl Iterator<Item = &'a Instance> {
    inst.children().iter().filter_map(|c| dom.get_by_ref(*c))
}

fn sequence(dom: &WeakDom) -> &Instance {
    let mut top = children(dom, dom.root());
    let found = top.next().unwrap();
    assert!(top.next().is_none(), "one thing at the top of the file");
    assert_eq!(found.class, "KeyframeSequence");
    found
}

fn keyframes<'a>(dom: &'a WeakDom, sequence: &'a Instance) -> Vec<&'a Instance> {
    let mut frames: Vec<&Instance> = children(dom, sequence).collect();
    frames.iter().for_each(|f| assert_eq!(f.class, "Keyframe"));
    frames.sort_by(|a, b| time_of(a).total_cmp(&time_of(b)));
    frames
}

fn time_of(keyframe: &Instance) -> f32 {
    match keyframe.properties.get(&ustr("Time")) {
        Some(Variant::Float32(t)) => *t,
        other => panic!("no time: {other:?}"),
    }
}

fn weight_of(pose: &Instance) -> f32 {
    match pose.properties.get(&ustr("Weight")) {
        Some(Variant::Float32(w)) => *w,
        other => panic!("no weight: {other:?}"),
    }
}

fn cframe_of(pose: &Instance) -> Xf {
    match pose.properties.get(&ustr("CFrame")) {
        Some(Variant::CFrame(c)) => Xf::from_cframe(c),
        other => panic!("no cframe: {other:?}"),
    }
}

/// Every pose in a keyframe: its transform, and the name of the pose it's nested under.
fn poses_of(dom: &WeakDom, keyframe: &Instance) -> HashMap<String, (Xf, f32, String)> {
    fn walk(dom: &WeakDom, pose: &Instance, parent: &str, out: &mut HashMap<String, (Xf, f32, String)>) {
        assert_eq!(pose.class, "Pose");
        out.insert(pose.name.clone(), (cframe_of(pose), weight_of(pose), parent.to_string()));
        children(dom, pose).for_each(|c| walk(dom, c, &pose.name, out));
    }
    let mut out = HashMap::new();
    children(dom, keyframe).for_each(|p| walk(dom, p, "", &mut out));
    out
}

/// Plays one keyframe's poses on a bare copy of the rig using only Roblox's own formula,
/// `Part1 = Part0 * C0 * Transform * C1:Inverse()`, and returns where each part lands.
fn play(scene: &Scene, poses: &HashMap<String, (Xf, f32, String)>) -> Vec<Xf> {
    let mut world: Vec<Xf> = scene.parts.iter().map(|p| p.file_cframe).collect();
    for &part in &scene.part_order {
        if let kaye::scene::Drive::Bone(bone) = scene.parts[part].drive {
            let BoneLink::Joint { part0, part1, c0, c1 } = scene.bones[bone].link else {
                continue;
            };
            let transform = poses.get(&scene.parts[part1].name).map_or(Xf::IDENTITY, |p| p.0);
            world[part1] = world[part0] * c0 * transform * c1.inverse();
        }
    }
    world
}

fn waving(scene: &Scene, bone: BoneId) -> Animation {
    let mut animation = Animation { end: 20, ..Animation::default() };
    animation.set_key(bone, 0, Xf::IDENTITY);
    animation.set_key(bone, 10, Xf::new(Quat::from_rotation_x(1.2), Vec3::new(0.0, 0.2, 0.0)));
    animation.set_key(bone, 20, Xf::IDENTITY);
    assert!(scene.bones[bone].kind.is_joint());
    animation
}

#[test]
fn the_file_holds_one_keyframe_per_frame_at_the_right_times() {
    let scene = sample("R15Rig.rbxm");
    let animation = Animation { fps: 30.0, ..waving(&scene, bone_named(&scene, "RightShoulder")) };
    let dom = write_and_read(&scene, &animation);
    let sequence = sequence(&dom);
    assert_eq!(sequence.properties.get(&ustr("Loop")), Some(&Variant::Bool(true)));
    let frames = keyframes(&dom, sequence);
    assert_eq!(frames.len(), 21);
    assert!((time_of(frames[0])).abs() < 1e-6);
    assert!((time_of(frames[15]) - 0.5).abs() < 1e-5);
    assert!((time_of(frames[20]) - 20.0 / 30.0).abs() < 1e-5);
}

#[test]
fn time_starts_at_zero_even_when_the_animation_does_not() {
    let scene = sample("R15Rig.rbxm");
    let bone = bone_named(&scene, "RightShoulder");
    let mut animation = Animation { start: 10, end: 20, ..Animation::default() };
    animation.set_key(bone, 10, Xf::new(Quat::from_rotation_x(0.5), Vec3::ZERO));
    let dom = write_and_read(&scene, &animation);
    let frames = keyframes(&dom, sequence(&dom));
    assert_eq!(frames.len(), 11);
    assert_eq!(time_of(frames[0]), 0.0);
}

#[test]
fn poses_nest_the_way_the_rig_hangs_together() {
    let scene = sample("R15Rig.rbxm");
    let dom = write_and_read(&scene, &waving(&scene, bone_named(&scene, "RightWrist")));
    let frames = keyframes(&dom, sequence(&dom));
    let poses = poses_of(&dom, frames[0]);
    let parent = |name: &str| poses[name].2.as_str();
    assert_eq!(parent("HumanoidRootPart"), "");
    assert_eq!(parent("LowerTorso"), "HumanoidRootPart");
    assert_eq!(parent("UpperTorso"), "LowerTorso");
    assert_eq!(parent("RightUpperArm"), "UpperTorso");
    assert_eq!(parent("RightLowerArm"), "RightUpperArm");
    assert_eq!(parent("RightHand"), "RightLowerArm");
    assert_eq!(poses["RightHand"].1, 1.0, "what moves counts");
    assert_eq!(poses["UpperTorso"].1, 0.0, "what's only on the way there doesn't");
    assert_eq!(poses["HumanoidRootPart"].1, 0.0);
    assert!(!poses.contains_key("LeftUpperArm"), "still joints stay out, so other animations can use them");
}

#[test]
fn r6_nests_under_the_root_too() {
    let scene = sample("R6Rig.rbxm");
    let dom = write_and_read(&scene, &waving(&scene, bone_named(&scene, "Right Shoulder")));
    let frames = keyframes(&dom, sequence(&dom));
    let poses = poses_of(&dom, frames[0]);
    assert_eq!(poses["Torso"].2, "HumanoidRootPart");
    assert_eq!(poses["Right Arm"].2, "Torso");
    assert_eq!(poses["Right Arm"].1, 1.0);
}

fn assert_plays_as_drawn(scene: &Scene, animation: &Animation) {
    let dom = write_and_read(scene, animation);
    let frames = keyframes(&dom, sequence(&dom));
    let mut drawn = scene.clone();
    for (i, keyframe) in frames.iter().enumerate() {
        animation.apply(&mut drawn, (animation.start + i as i32) as f32);
        let played = play(&drawn, &poses_of(&dom, keyframe));
        for (part, world) in played.iter().enumerate() {
            let expected = drawn.parts[part].world;
            assert!(world.pos.distance(expected.pos) < 2e-3, "{} on frame {i}: {} against {}", drawn.parts[part].name, world.pos, expected.pos);
            assert!(world.rot.angle_between(expected.rot) < 2e-3, "{} on frame {i}", drawn.parts[part].name);
        }
    }
}

#[test]
fn keys_play_back_in_roblox_exactly_where_they_were_drawn() {
    let scene = sample("R15Rig.rbxm");
    let mut animation = waving(&scene, bone_named(&scene, "RightShoulder"));
    animation.set_key(bone_named(&scene, "Waist"), 5, Xf::new(Quat::from_rotation_y(0.4), Vec3::ZERO));
    assert_plays_as_drawn(&scene, &animation);
}

#[test]
fn r6_keys_play_back_too() {
    let scene = sample("R6Rig.rbxm");
    assert_plays_as_drawn(&scene, &waving(&scene, bone_named(&scene, "Left Hip")));
}

#[test]
fn ik_plays_back_with_nothing_solving_it() {
    let mut scene = sample("R15Rig.rbxm");
    let foot = bone_named(&scene, "RightAnkle");
    let target = modifiers::add_ik(&mut scene, foot);
    let mut animation = Animation { end: 10, ..Animation::default() };
    animation.set_key(target, 0, Xf::IDENTITY);
    animation.set_key(target, 10, Xf::new(Quat::IDENTITY, Vec3::new(0.3, 0.6, -0.4)));
    assert_plays_as_drawn(&scene, &animation);
    let dom = write_and_read(&scene, &animation);
    let names: Vec<String> = poses_of(&dom, keyframes(&dom, sequence(&dom))[10]).into_keys().collect();
    assert!(names.iter().any(|n| n == "RightUpperLeg"), "the chain is in the file: {names:?}");
    assert!(!names.iter().any(|n| n.contains("Target")), "the target isn't: {names:?}");
}

#[test]
fn a_ragdoll_plays_back_in_roblox_where_it_was_drawn() {
    let mut scene = sample("R6Rig.rbxm");
    scene.dynamics.floor = scene.bounds(None).unwrap().0.y;
    let neck = bone_named(&scene, "Neck");
    modifiers::add_ragdoll(&mut scene, neck);
    if let modifiers::ModifierKind::Ragdoll(ragdoll) = &mut scene.modifiers[0].kind {
        ragdoll.affects_body = true;
    }
    let animation = Animation { end: 40, ..Animation::default() };
    let physics = kaye::dynamics::bake(&scene, &animation);
    scene.dynamics.set_baked(physics);
    assert_plays_as_drawn(&scene, &animation);
}

#[test]
fn only_real_joints_go_in_the_file() {
    let mut scene = sample("R15Rig.rbxm");
    let camera = scene.add_control("Camera".to_string(), BoneKind::Camera, 0, Xf::IDENTITY, 70.0);
    let bone = bone_named(&scene, "RightShoulder");
    let mut animation = waving(&scene, bone);
    animation.set_key(camera, 3, Xf::new(Quat::IDENTITY, Vec3::X));
    let dom = write_and_read(&scene, &animation);
    let poses = poses_of(&dom, keyframes(&dom, sequence(&dom))[3]);
    assert!(!poses.contains_key("Camera"));
}

#[test]
fn an_animation_with_nothing_moving_says_so() {
    let scene = sample("R15Rig.rbxm");
    let path = std::env::temp_dir().join(format!("kaye-export-empty-{}.rbxm", std::process::id()));
    let result = export::write_animation(&path, &scene, &Animation::default(), 0);
    assert!(result.is_err());
    assert!(!path.exists(), "no file left behind");
}

#[test]
fn a_rig_with_no_joints_says_so() {
    let mut scene = sample("R15Rig.rbxm");
    scene.rigs.push(kaye::scene::Rig { name: "Empty".to_string(), kind: kaye::scene::RigKind::Static, source_file: String::new(), parts: Vec::new(), bones: Vec::new(), visible: true, shirt: None, pants: None, placement: Xf::IDENTITY, removed: false, model: None, folder: None, onion: None, sets: Vec::new(), prepared: false, rigged: false, sharp: false, scale: 1.0 });
    let rig = scene.rigs.len() - 1;
    assert!(export::keyframe_sequence(&scene, &Animation::default(), rig).is_err());
}

fn write_and_read_model(scene: &Scene, animation: &Animation, name: &str) -> WeakDom {
    let path = std::env::temp_dir().join(format!("kaye-model-{}-{:?}.rbxm", std::process::id(), std::thread::current().id()));
    let mut animation = animation.clone();
    animation.ensure_clips(scene);
    let clip = animation.active_clip(0).unwrap();
    animation.clips[clip].name = name.to_string();
    export::write_model(&path, scene, &animation, 0).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).ok();
    rbx_binary::from_reader(&bytes[..]).unwrap()
}

fn only_model(dom: &WeakDom) -> &Instance {
    let mut top = children(dom, dom.root());
    let model = top.next().unwrap();
    assert!(top.next().is_none(), "one thing at the top of the file");
    assert_eq!(model.class, "Model");
    model
}

#[test]
fn a_model_export_holds_the_rig_with_the_animation_in_anim_saves() {
    let scene = sample("R15Rig.rbxm");
    let animation = waving(&scene, bone_named(&scene, "RightShoulder"));
    let dom = write_and_read_model(&scene, &animation, "Wave");
    let model = only_model(&dom);
    assert_eq!(model.name, scene.rigs[0].name);

    let saves = children(&dom, model).find(|c| c.name == "AnimSaves").expect("AnimSaves");
    assert_eq!(saves.class, "ObjectValue");
    match saves.properties.get(&ustr("Value")) {
        None => {}
        Some(Variant::Ref(value)) => assert!(value.is_none(), "AnimSaves has no value"),
        other => panic!("unexpected Value: {other:?}"),
    }
    let sequence = children(&dom, saves).next().expect("the animation");
    assert_eq!((sequence.class.as_str(), sequence.name.as_str()), ("KeyframeSequence", "Wave"));
    assert_eq!(keyframes(&dom, sequence).len(), 21);

    let classes: Vec<&str> = children(&dom, model).map(|c| c.class.as_str()).collect();
    assert!(classes.contains(&"Humanoid"), "the rest of the model is still there: {classes:?}");
}

#[test]
fn a_model_export_still_imports_as_the_same_rig_with_joints_intact() {
    let scene = sample("R15Rig.rbxm");
    let animation = waving(&scene, bone_named(&scene, "RightShoulder"));
    let dom = write_and_read_model(&scene, &animation, "Wave");
    let again = kaye::import::import_dom(&dom, "again.rbxm").unwrap().scene;
    assert_eq!(again.bones.len(), scene.bones.len());
    assert_eq!(again.parts.len(), scene.parts.len());
    for (a, b) in again.parts.iter().zip(&scene.parts) {
        assert_eq!(a.name, b.name);
        assert!(a.file_cframe.approx_eq(b.file_cframe));
    }
    assert_eq!(again.rigs[0].shirt, scene.rigs[0].shirt);
}

#[test]
fn a_model_export_plays_back_as_drawn() {
    let scene = sample("R6Rig.rbxm");
    let animation = waving(&scene, bone_named(&scene, "Left Hip"));
    let dom = write_and_read_model(&scene, &animation, "Kick");
    let model = only_model(&dom);
    let saves = children(&dom, model).find(|c| c.name == "AnimSaves").unwrap();
    let frames = keyframes(&dom, children(&dom, saves).next().unwrap());
    let mut drawn = scene.clone();
    for (i, keyframe) in frames.iter().enumerate() {
        animation.apply(&mut drawn, i as f32);
        for (part, world) in play(&drawn, &poses_of(&dom, keyframe)).iter().enumerate() {
            assert!(world.pos.distance(drawn.parts[part].world.pos) < 2e-3);
        }
    }
}

#[test]
fn a_model_export_of_a_moved_rig_stands_where_it_was_moved_to() {
    let mut scene = sample("R15Rig.rbxm");
    let animation = waving(&scene, bone_named(&scene, "RightShoulder"));
    let was: HashMap<String, Xf> = scene.parts.iter().map(|p| (p.name.clone(), p.file_cframe)).collect();
    let placement = Xf::new(Quat::from_rotation_y(0.7), Vec3::new(5.0, 0.0, -2.0));
    scene.set_rig_placement(0, placement);
    let dom = write_and_read_model(&scene, &animation, "Wave");
    let again = kaye::import::import_dom(&dom, "again.rbxm").unwrap().scene;
    for part in &again.parts {
        let expected = placement * was[&part.name];
        assert!(part.file_cframe.pos.distance(expected.pos) < 1e-3, "{}", part.name);
        assert!(part.file_cframe.rot.angle_between(expected.rot) < 1e-3, "{}", part.name);
    }
}

#[test]
fn saving_into_a_model_that_has_anim_saves_uses_it_and_replaces_the_same_name() {
    let scene = sample("R15Rig.rbxm");
    let animation = waving(&scene, bone_named(&scene, "RightShoulder"));
    let dom = write_and_read_model(&scene, &animation, "Wave");
    let mut bytes = Vec::new();
    rbx_binary::to_writer(&mut bytes, &dom, dom.root().children()).unwrap();
    let mut scene = kaye::import::import_bytes(&bytes, "again.rbxm").unwrap().scene;
    scene.evaluate();

    let shorter = Animation { end: 5, ..waving(&scene, bone_named(&scene, "RightShoulder")) };
    let dom = write_and_read_model(&scene, &shorter, "Wave");
    let model = only_model(&dom);
    let saves: Vec<&Instance> = children(&dom, model).filter(|c| c.name == "AnimSaves").collect();
    assert_eq!(saves.len(), 1, "one AnimSaves");
    let sequences: Vec<&Instance> = children(&dom, saves[0]).collect();
    assert_eq!(sequences.len(), 1, "the same name replaces it");
    assert_eq!(keyframes(&dom, sequences[0]).len(), 6);

    // Importing the rig took Wave in, so a list without it now, after renaming it to Other
    // say, leaves no old copy behind.
    let dom = write_and_read_model(&scene, &shorter, "Other");
    let saves = children(&dom, only_model(&dom)).find(|c| c.name == "AnimSaves").unwrap();
    let names: Vec<&str> = children(&dom, saves).map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Other"]);
}

#[test]
fn an_animation_kaye_could_not_read_stays_in_the_rig_export() {
    let scene = sample("R15Rig.rbxm");
    let animation = waving(&scene, bone_named(&scene, "RightShoulder"));
    let mut dom = write_and_read_model(&scene, &animation, "Wave");
    // One saved for some other rig, naming none of these joints, which importing skips.
    let model = only_model(&dom).referent();
    let saves = children(&dom, only_model(&dom)).find(|c| c.name == "AnimSaves").unwrap().referent();
    let other = dom.insert(saves, rbx_dom_weak::InstanceBuilder::new("KeyframeSequence").with_name("Tail Wag"));
    let keyframe = dom.insert(other, rbx_dom_weak::InstanceBuilder::new("Keyframe").with_property("Time", Variant::Float32(0.0)));
    dom.insert(keyframe, rbx_dom_weak::InstanceBuilder::new("Pose").with_name("Tail"));
    let mut bytes = Vec::new();
    rbx_binary::to_writer(&mut bytes, &dom, &[model]).unwrap();
    let mut scene = kaye::import::import_bytes(&bytes, "again.rbxm").unwrap().scene;
    scene.evaluate();
    let dom = write_and_read_model(&scene, &waving(&scene, bone_named(&scene, "RightShoulder")), "Wave 2");
    let saves = children(&dom, only_model(&dom)).find(|c| c.name == "AnimSaves").unwrap();
    let mut names: Vec<&str> = children(&dom, saves).map(|c| c.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["Tail Wag", "Wave 2"]);
}

#[test]
fn loose_parts_get_a_model_to_hold_them_and_the_animation() {
    let sample_dom = write_and_read_model(&sample("R6Rig.rbxm"), &waving(&sample("R6Rig.rbxm"), bone_named(&sample("R6Rig.rbxm"), "Left Hip")), "x");
    let parts: Vec<_> = only_model(&sample_dom).children().iter().copied().filter(|c| sample_dom.get_by_ref(*c).is_some_and(|i| i.properties.contains_key(&ustr("Size")))).collect();
    let mut bytes = Vec::new();
    rbx_binary::to_writer(&mut bytes, &sample_dom, &parts).unwrap();
    let scene = kaye::import::import_bytes(&bytes, "Loose.rbxm").unwrap().scene;
    assert_eq!(scene.rigs[0].name, "Loose");

    let animation = waving(&scene, bone_named(&scene, "Left Hip"));
    let dom = write_and_read_model(&scene, &animation, "Kick");
    let model = only_model(&dom);
    assert_eq!(model.name, "Loose");
    assert_eq!(children(&dom, model).filter(|c| c.name == "AnimSaves").count(), 1);
    assert_eq!(kaye::import::import_dom(&dom, "again.rbxm").unwrap().scene.parts.len(), scene.parts.len());
}

#[test]
fn a_rig_with_no_original_model_says_so() {
    let mut scene = sample("R15Rig.rbxm");
    let animation = waving(&scene, bone_named(&scene, "RightShoulder"));
    scene.rigs[0].model = None;
    assert!(export::model_with_animations(&scene, &animation, 0).is_err());
    assert!(export::keyframe_sequence(&scene, &animation, 0).is_ok(), "keyframes alone don't need it");
}

#[test]
fn a_typed_name_gets_the_extension() {
    assert_eq!(export::with_extension("walk".into()), std::path::PathBuf::from("walk.rbxm"));
    assert_eq!(export::with_extension("walk.RBXM".into()), std::path::PathBuf::from("walk.RBXM"));
}

// Cameras and shapes go out as a small rig of their own: a root, and their part on a Motor6D.

fn ref_prop(inst: &Instance, name: &str) -> rbx_types::Ref {
    match inst.properties.get(&ustr(name)) {
        Some(Variant::Ref(r)) => *r,
        other => panic!("no {name}: {other:?}"),
    }
}

fn prop_cframe(inst: &Instance, name: &str) -> Xf {
    match inst.properties.get(&ustr(name)) {
        Some(Variant::CFrame(c)) => Xf::from_cframe(c),
        other => panic!("no {name}: {other:?}"),
    }
}

/// A camera keyed across 20 frames, with its root moved and turned away from the middle.
fn moving_camera() -> (Scene, Animation, BoneId) {
    let mut scene = Scene::default();
    let camera = scene.add_camera(Xf::new(Quat::from_rotation_y(0.4), Vec3::new(3.0, 5.0, 12.0)), 70.0);
    let rig = scene.bones[camera].rig;
    scene.rigs[rig].placement = Xf::new(Quat::from_rotation_y(-0.7), Vec3::new(10.0, 0.0, -4.0));
    scene.evaluate();
    let mut animation = Animation { end: 20, ..Animation::default() };
    animation.set_key_full(camera, 0, Xf::new(Quat::from_rotation_y(0.4), Vec3::new(3.0, 5.0, 12.0)), 70.0);
    animation.set_key_full(camera, 10, Xf::new(Quat::from_rotation_x(-0.3), Vec3::new(-2.0, 7.0, 8.0)), 50.0);
    animation.set_key_full(camera, 20, Xf::new(Quat::from_rotation_z(0.2), Vec3::new(0.0, 4.0, 15.0)), 70.0);
    animation.ensure_clips(&scene);
    (scene, animation, camera)
}

/// A camera or shape's model, written and read back as a real file.
fn single_model_of(scene: &Scene, animation: &Animation, rig: usize) -> WeakDom {
    let dom = export::model_with_animations(scene, animation, rig).unwrap();
    let mut bytes = Vec::new();
    rbx_binary::to_writer(&mut bytes, &dom, dom.root().children()).unwrap();
    rbx_binary::from_reader(&bytes[..]).unwrap()
}

#[test]
fn a_camera_goes_out_as_a_root_and_a_one_stud_part_on_a_motor6d() {
    let (scene, animation, camera) = moving_camera();
    let rig = scene.bones[camera].rig;
    let dom = single_model_of(&scene, &animation, rig);
    let model = only_model(&dom);
    assert_eq!(model.name, "Camera Rig", "not just Camera, which would hide Workspace's own");
    let root = children(&dom, model).find(|c| c.name == export::ROOT_PART).expect("a root part");
    let part = children(&dom, model).find(|c| c.name == export::CAMERA_PART).expect("a camera part");
    assert_eq!(part.properties.get(&ustr("Size")), Some(&Variant::Vector3(rbx_types::Vector3::new(1.0, 1.0, 1.0))));
    assert_eq!(root.properties.get(&ustr("Anchored")), Some(&Variant::Bool(true)));
    assert_eq!(part.properties.get(&ustr("Anchored")), Some(&Variant::Bool(false)), "a Motor6D can't move an anchored part");
    assert_eq!(ref_prop(model, "PrimaryPart"), root.referent());
    let joint = children(&dom, root).find(|c| c.class == "Motor6D").expect("a Motor6D in the root");
    assert_eq!(ref_prop(joint, "Part0"), root.referent());
    assert_eq!(ref_prop(joint, "Part1"), part.referent());
    let controller = children(&dom, model).find(|c| c.class == "AnimationController").expect("an AnimationController");
    assert!(children(&dom, controller).any(|c| c.class == "Animator"));
    match part.properties.get(&ustr("Attributes")) {
        Some(Variant::Attributes(a)) => assert_eq!(a.get(export::FOV_ATTRIBUTE), Some(&Variant::Float64(70.0))),
        other => panic!("no attributes: {other:?}"),
    }
    let root_at = prop_cframe(root, "CFrame");
    assert!(root_at.approx_eq(scene.rigs[rig].placement), "the root stands where it was put");
    let c0 = prop_cframe(joint, "C0");
    assert!((root_at * c0).pos.distance(prop_cframe(part, "CFrame").pos) < 1e-3, "the part rests where the joint puts it");
}

#[test]
fn a_camera_plays_back_in_roblox_where_it_was_drawn() {
    let (mut scene, animation, camera) = moving_camera();
    let rig = scene.bones[camera].rig;
    let dom = single_model_of(&scene, &animation, rig);
    let model = only_model(&dom);
    let root = children(&dom, model).find(|c| c.name == export::ROOT_PART).unwrap();
    let joint = children(&dom, root).find(|c| c.class == "Motor6D").unwrap();
    let (root_at, c0, c1) = (prop_cframe(root, "CFrame"), prop_cframe(joint, "C0"), prop_cframe(joint, "C1"));
    let saves = children(&dom, model).find(|c| c.name == "AnimSaves").expect("its animation is saved in it");
    let sequence = children(&dom, saves).next().unwrap();
    let frames = keyframes(&dom, sequence);
    assert_eq!(frames.len(), 21);
    for (i, keyframe) in frames.iter().enumerate() {
        let poses = poses_of(&dom, keyframe);
        let (transform, weight, parent) = poses[export::CAMERA_PART].clone();
        assert_eq!(weight, 1.0);
        assert_eq!(parent, export::ROOT_PART);
        animation.apply(&mut scene, i as f32);
        let drawn = scene.bones[camera].frame;
        let played = root_at * c0 * transform * c1.inverse();
        assert!(played.pos.distance(drawn.pos) < 1e-3, "frame {i}: {:?} vs {:?}", played.pos, drawn.pos);
        assert!(played.rot.angle_between(drawn.rot) < 2e-3, "frame {i}");
    }
}

#[test]
fn a_camera_export_imports_back_as_a_rig() {
    let (scene, animation, camera) = moving_camera();
    let dom = single_model_of(&scene, &animation, scene.bones[camera].rig);
    let imported = kaye::import::import_dom(&dom, "Camera Rig.rbxm").unwrap();
    assert!(imported.scene.bones.iter().any(|b| b.kind == BoneKind::Motor6D), "the camera's joint came in");
    assert_eq!(imported.sequences.len(), 1, "with its animation");
}

#[test]
fn a_still_camera_drags_out_as_just_its_model() {
    let mut scene = Scene::default();
    let camera = scene.add_camera(Xf::new(Quat::IDENTITY, Vec3::new(0.0, 5.0, 10.0)), 70.0);
    scene.evaluate();
    let rig = scene.bones[camera].rig;
    let animation = Animation::default();
    assert!(export::model_with_animations(&scene, &animation, rig).is_err(), "nothing moves");
    let dom: WeakDom = rbx_binary::from_reader(&export::model_file(&scene, &animation, rig).unwrap()[..]).unwrap();
    let model = only_model(&dom);
    assert!(children(&dom, model).all(|c| c.name != "AnimSaves"));
    let part = children(&dom, model).find(|c| c.name == export::CAMERA_PART).unwrap();
    assert!(prop_cframe(part, "CFrame").pos.distance(Vec3::new(0.0, 5.0, 10.0)) < 1e-4, "where the camera is");
}

#[test]
fn a_camera_plays_the_range_showing_after_it_changes() {
    let (scene, mut animation, camera) = moving_camera();
    // The camera's animation was made when the range ended at 20.
    animation.end = 300;
    animation.set_key_full(camera, 250, Xf::new(Quat::IDENTITY, Vec3::new(5.0, 5.0, 5.0)), 70.0);
    let dom = single_model_of(&scene, &animation, scene.bones[camera].rig);
    let model = only_model(&dom);
    let saves = children(&dom, model).find(|c| c.name == "AnimSaves").unwrap();
    assert_eq!(keyframes(&dom, children(&dom, saves).next().unwrap()).len(), 301, "every frame to the new end");
}

#[test]
fn a_camera_takes_its_field_of_view_from_an_animation_that_goes_out() {
    let mut scene = Scene::default();
    let camera = scene.add_camera(Xf::IDENTITY, 70.0);
    scene.evaluate();
    let rig = scene.bones[camera].rig;
    let mut animation = Animation { end: 10, ..Animation::default() };
    // The first animation holds still at a narrow lens, so it isn't written.
    animation.set_key_full(camera, 0, Xf::IDENTITY, 30.0);
    animation.ensure_clips(&scene);
    let moving = animation.add_clip(rig);
    animation.set_active_clip(&scene, moving);
    animation.set_key_full(camera, 0, Xf::IDENTITY, 50.0);
    animation.set_key_full(camera, 10, Xf::new(Quat::IDENTITY, Vec3::new(0.0, 0.0, 8.0)), 50.0);
    let dom = single_model_of(&scene, &animation, rig);
    let model = only_model(&dom);
    let part = children(&dom, model).find(|c| c.name == export::CAMERA_PART).unwrap();
    match part.properties.get(&ustr("Attributes")) {
        Some(Variant::Attributes(a)) => assert_eq!(a.get(export::FOV_ATTRIBUTE), Some(&Variant::Float64(50.0))),
        other => panic!("no attributes: {other:?}"),
    }
}

#[test]
fn a_shape_goes_out_as_its_own_part_on_a_root() {
    let mut scene = Scene::default();
    let ball = scene.add_shape(kaye::scene::PartShape::Ball, Xf::new(Quat::IDENTITY, Vec3::new(0.0, 1.0, 0.0)), Vec3::splat(2.0));
    scene.evaluate();
    let mut animation = Animation { end: 10, ..Animation::default() };
    animation.set_key(ball, 0, Xf::new(Quat::IDENTITY, Vec3::new(0.0, 1.0, 0.0)));
    animation.set_key(ball, 10, Xf::new(Quat::IDENTITY, Vec3::new(0.0, 6.0, 0.0)));
    let dom = single_model_of(&scene, &animation, scene.bones[ball].rig);
    let model = only_model(&dom);
    assert_eq!(model.name, "Sphere");
    let part = children(&dom, model).find(|c| c.name == "Sphere").expect("the shape's own part");
    assert_eq!(part.properties.get(&ustr("Size")), Some(&Variant::Vector3(rbx_types::Vector3::new(2.0, 2.0, 2.0))));
    assert_eq!(part.properties.get(&ustr("Shape")), Some(&Variant::Enum(rbx_types::Enum::from_u32(0))));
    let saves = children(&dom, model).find(|c| c.name == "AnimSaves").unwrap();
    let last = *keyframes(&dom, children(&dom, saves).next().unwrap()).last().unwrap();
    assert!((poses_of(&dom, last)["Sphere"].0.pos - Vec3::new(0.0, 5.0, 0.0)).length() < 1e-3, "it rose 5 studs from where it rests");
}

#[test]
fn several_things_go_out_together_in_one_file() {
    let mut scene = sample("R15Rig.rbxm");
    let shoulder = bone_named(&scene, "RightShoulder");
    let camera = scene.add_camera(Xf::new(Quat::IDENTITY, Vec3::new(0.0, 5.0, 10.0)), 70.0);
    scene.evaluate();
    let camera_rig = scene.bones[camera].rig;
    let animation = waving(&scene, shoulder);
    let items = [export::Item::Rig(0), export::Item::Rig(camera_rig)];
    let (bytes, left_out) = export::items_file(&scene, &animation, &items).unwrap();
    assert!(left_out.is_empty(), "{left_out:?}");
    let dom: WeakDom = rbx_binary::from_reader(&bytes[..]).unwrap();
    let top: Vec<&Instance> = children(&dom, dom.root()).collect();
    assert_eq!(top.len(), 2);
    assert!(top.iter().all(|i| i.class == "Model"));
    assert_eq!(top[1].name, "Camera Rig");

    let folder = scene.add_folder(None);
    let inner = scene.add_folder(Some(folder));
    scene.rigs[0].folder = Some(folder);
    scene.rigs[camera_rig].folder = Some(inner);
    let (bytes, _) = export::items_file(&scene, &animation, &[export::Item::Folder(folder)]).unwrap();
    let dom: WeakDom = rbx_binary::from_reader(&bytes[..]).unwrap();
    let top: Vec<&Instance> = children(&dom, dom.root()).collect();
    assert_eq!(top.len(), 1);
    assert_eq!(top[0].class, "Folder");
    let inside: Vec<&Instance> = children(&dom, top[0]).collect();
    assert!(inside.iter().any(|i| i.class == "Folder" && children(&dom, i).any(|c| c.name == "Camera Rig")), "folders keep what's in them");
    assert!(inside.iter().any(|i| i.class == "Model" && i.name == scene.rigs[0].name));
}

#[test]
fn a_rig_that_cannot_go_is_left_out_and_the_rest_still_goes() {
    let mut scene = sample("R15Rig.rbxm");
    scene.rigs[0].model = None;
    let camera = scene.add_camera(Xf::IDENTITY, 70.0);
    scene.evaluate();
    let items = [export::Item::Rig(0), export::Item::Rig(scene.bones[camera].rig)];
    let (bytes, left_out) = export::items_file(&scene, &Animation::default(), &items).unwrap();
    assert_eq!(left_out.len(), 1);
    let dom: WeakDom = rbx_binary::from_reader(&bytes[..]).unwrap();
    assert_eq!(children(&dom, dom.root()).count(), 1);
    assert!(export::items_file(&scene, &Animation::default(), &items[..1]).is_err(), "nothing at all could go");
}

/// What `show_clip` leaves showing, as Kaye has it while an animation is open.
fn showing(scene: &Scene, mut animation: Animation) -> Animation {
    animation.ensure_clips(scene);
    let clip = animation.active_clip(0).unwrap();
    animation.show_clip(clip);
    animation
}

fn markers_on<'a>(dom: &'a WeakDom, keyframe: &'a Instance) -> Vec<(String, Variant)> {
    children(dom, keyframe).filter(|c| c.class == "KeyframeMarker").map(|m| (m.name.clone(), m.properties.get(&ustr("Value")).cloned().unwrap())).collect()
}

#[test]
fn an_animation_exports_with_its_priority_and_markers() {
    use kaye::animation::{Marker, Priority};
    let scene = sample("R15Rig.rbxm");
    let mut animation = showing(&scene, waving(&scene, bone_named(&scene, "RightShoulder")));
    animation.set_priority(Priority::Movement);
    animation.add_marker(5, "Step");
    animation.markers_mut().unwrap().push(Marker { frame: 5, name: "Hit".into(), value: "Sword".into() });
    animation.add_marker(30, "Late");
    let dom = write_and_read(&scene, &animation);
    let sequence = sequence(&dom);
    assert_eq!(sequence.properties.get(&ustr("Priority")), Some(&Variant::Enum(rbx_types::Enum::from_u32(1))));
    let frames = keyframes(&dom, sequence);
    // Named after the first, for scripts listening with KeyframeReached.
    assert_eq!(frames[5].name, "Step");
    assert_eq!(markers_on(&dom, frames[5]), [("Step".to_string(), Variant::String(String::new())), ("Hit".to_string(), Variant::String("Sword".into()))]);
    assert!(frames.iter().enumerate().all(|(i, k)| i == 5 || k.name == "Keyframe"));
    assert_eq!(dom.descendants().filter(|i| i.class == "KeyframeMarker").count(), 2, "the marker past the end stays behind");
}

#[test]
fn a_marker_lands_on_its_frame_when_the_range_starts_later() {
    let scene = sample("R15Rig.rbxm");
    let mut animation = showing(&scene, waving(&scene, bone_named(&scene, "RightShoulder")));
    animation.start = 4;
    animation.add_marker(10, "Hit");
    let dom = write_and_read(&scene, &animation);
    let frames = keyframes(&dom, sequence(&dom));
    assert_eq!(frames[6].name, "Hit", "frame 10 is the seventh from frame 4");
    assert!((time_of(frames[6]) - 6.0 / animation.fps).abs() < 1e-6);
}

#[test]
fn an_r15_rigs_hip_height_goes_with_its_animations() {
    // The sample's Humanoid stands at 2, the same as what's written without one, so it's
    // lowered here to tell them apart.
    let mut dom: WeakDom = rbx_binary::from_reader(&std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join("R15Rig.rbxm")).unwrap()[..]).unwrap();
    let humanoid = dom.descendants().find(|i| i.class == "Humanoid").unwrap().referent();
    dom.get_by_ref_mut(humanoid).unwrap().properties.insert(ustr("HipHeight"), Variant::Float32(1.35));
    let scene = kaye::import::import_dom(&dom, "short.rbxm").unwrap().scene;
    let out = write_and_read(&scene, &waving(&scene, bone_named(&scene, "RightShoulder")));
    assert_eq!(sequence(&out).properties.get(&ustr("AuthoredHipHeight")), Some(&Variant::Float32(1.35)));
    // R6 rigs have 0 there, and Studio's own animations on them say 2.
    let r6 = sample("R6Rig.rbxm");
    let out = write_and_read(&r6, &waving(&r6, bone_named(&r6, "Left Hip")));
    assert_eq!(sequence(&out).properties.get(&ustr("AuthoredHipHeight")), Some(&Variant::Float32(2.0)));
}
