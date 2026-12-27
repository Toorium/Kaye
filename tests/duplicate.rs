//! Copying a whole rig, with everything on it, in its own project and into another one.

use std::path::Path;

use glam::{Quat, Vec3};
use kaye::animation::Animation;
use kaye::duplicate;
use kaye::import::import_file;
use kaye::math::Xf;
use kaye::modifiers::{self, ModifierKind};
use kaye::project::{self, View};
use kaye::scene::{BoneId, BoneLink, PartShape, Scene};
use kaye::{skeleton, weights};

const FAR: Vec3 = Vec3::new(12.0, 0.0, 0.0);

fn sample(name: &str) -> Scene {
    // Models from other programs are kept back for a later update, and still have to work.
    let open = if name.starts_with("models/") { kaye::models::import_file } else { import_file };
    let mut scene = open(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(name)).unwrap().scene;
    scene.evaluate();
    scene
}

#[test]
fn a_copy_has_meshes_of_its_own() {
    let mut scene = sample("models/man.fbx");
    let mut animation = Animation::default();
    animation.ensure_clips(&scene);
    let copied = duplicate::copy(&scene, &animation, &[0]);
    let two = copied.paste(&mut scene, &mut animation, FAR, true)[0];
    let first = weights::kept_mesh(&scene, weights::kept_parts(&scene, 0)[0]).unwrap().clone();
    let bone = skeleton::bones(&scene, two)[1];
    skeleton::rename(&mut scene, bone, "Another");
    let doomed = skeleton::bones(&scene, two)[2];
    skeleton::delete(&mut scene, &[doomed]);
    assert_eq!(*weights::kept_mesh(&scene, weights::kept_parts(&scene, 0)[0]).unwrap(), first);
    let named = |rig| weights::kept_parts(&scene, rig).iter().any(|p| weights::kept_mesh(&scene, *p).unwrap().bones.iter().any(|b| b == "Another"));
    assert!(named(two) && !named(0));
    // The file it exports has the copy's own meshes in it.
    let names: Vec<String> = weights::kept_parts(&scene, two).iter().map(|p| scene.parts[*p].mesh_asset.clone().unwrap()).collect();
    let file = kaye::export::model_file(&scene, &animation, two).unwrap();
    let dom = rbx_binary::from_reader(file.as_slice()).unwrap();
    let text: Vec<String> = dom.descendants().filter(|i| i.class == "MeshPart").map(|i| format!("{:?}", i.properties)).collect();
    assert!(names.iter().all(|n| text.iter().any(|t| t.contains(n.as_str()))), "{names:?} in {text:?}");
    assert_saves(&scene, &animation, "own-meshes");
}

#[test]
fn a_mesh_and_its_picture_go_along_to_another_project() {
    let scene = sample("models/man.fbx");
    let copied = duplicate::copy(&scene, &Animation::default(), &[0]);
    let (mut other, mut animation) = (Scene::default(), Animation::default());
    let rig = copied.paste(&mut other, &mut animation, Vec3::ZERO, false)[0];
    let parts = weights::kept_parts(&other, rig);
    assert_eq!(parts.len(), weights::kept_parts(&scene, 0).len());
    assert!(parts.iter().all(|p| weights::kept_mesh(&other, *p).is_some()));
    assert!(!scene.pictures.is_empty() && other.pictures == scene.pictures);
}

#[test]
fn a_model_file_can_take_over_a_rig_with_its_meshes() {
    let mut scene = sample("models/man.fbx");
    let mut animation = Animation::default();
    animation.ensure_clips(&scene);
    kaye::replace::replace(&mut scene, &mut animation, 0, sample("models/man.glb")).unwrap();
    let parts = weights::kept_parts(&scene, 0);
    assert!(!parts.is_empty() && parts.iter().all(|p| weights::kept_mesh(&scene, *p).is_some()));
}

#[test]
fn a_target_wont_follow_itself() {
    let mut scene = sample("R15Rig.rbxm");
    let camera = scene.add_camera(Xf::IDENTITY, 70.0);
    let target = modifiers::add_look_at(&mut scene, camera);
    let was = scene.bones[target].link;
    modifiers::set_follow(&mut scene, target, Some(target));
    assert_eq!(scene.bones[target].link, was);
}

#[test]
fn bones_from_an_older_project_are_still_the_files_own() {
    let mut scene = sample("models/man.fbx");
    let bones = skeleton::bones(&scene, 0);
    let sources: Vec<_> = bones.iter().map(|b| scene.bones[*b].source).collect();
    assert!(sources.iter().all(Option::is_some));
    bones.iter().for_each(|b| scene.bones[*b].source = None);
    let mut animation = Animation::default();
    animation.ensure_clips(&scene);
    let path = std::env::temp_dir().join(format!("kaye-older-{}.kaye", std::process::id()));
    project::save(&path, &scene, &animation, &view()).unwrap();
    let back = project::load(&path);
    let _ = std::fs::remove_file(&path);
    let back = back.unwrap().scene;
    assert_eq!(bones.iter().map(|b| back.bones[*b].source).collect::<Vec<_>>(), sources);
}

fn bone_in(scene: &Scene, rig: usize, name: &str) -> BoneId {
    scene.live_bones(rig).into_iter().find(|b| scene.bones[*b].name == name).unwrap_or_else(|| panic!("no bone {name}"))
}

fn turned(angle: f32) -> Xf {
    Xf::new(Quat::from_rotation_x(angle), Vec3::ZERO)
}

/// A rig with an IK leg, a second animation, and an arm that looks at a block beside it.
fn worked_on() -> (Scene, Animation, BoneId) {
    let mut scene = sample("R15Rig.rbxm");
    let block = scene.add_shape(PartShape::Block, Xf::new(Quat::IDENTITY, Vec3::new(5.0, 1.0, 0.0)), Vec3::ONE);
    let (ankle, arm, neck) = (bone_in(&scene, 0, "LeftAnkle"), bone_in(&scene, 0, "RightShoulder"), bone_in(&scene, 0, "Neck"));
    let target = modifiers::add_ik(&mut scene, ankle);
    modifiers::add_unparent(&mut scene, neck);
    let held = scene.modifiers.iter().position(|m| m.bone == neck).unwrap();
    modifiers::set_anchor(&mut scene, held, Some(block));
    let mut animation = Animation::default();
    animation.ensure_clips(&scene);
    animation.set_key(arm, 0, turned(0.2));
    animation.set_key(arm, 30, turned(1.2));
    animation.set_key(target, 30, Xf::new(Quat::IDENTITY, Vec3::new(0.0, 0.5, 0.3)));
    let second = animation.add_clip(0);
    animation.switch_clip(&mut scene, second);
    animation.set_key(arm, 10, turned(-0.7));
    animation.apply(&mut scene, 10.0);
    (scene, animation, block)
}

fn view() -> View {
    View { frame: 0.0, target: Vec3::ZERO, yaw: 0.0, pitch: 0.0, roll: 0.0, dist: 10.0, ortho: false, floor_y: 0.0, camera: None, preview: false, through: false, motion_paths: Vec::new(), references: Vec::new() }
}

/// Saving checks that everything still points at something that's there.
fn assert_saves(scene: &Scene, animation: &Animation, name: &str) {
    let path = std::env::temp_dir().join(format!("kaye-duplicate-{}-{name}.kaye", std::process::id()));
    let saved = project::save(&path, scene, animation, &view());
    let _ = std::fs::remove_file(&path);
    saved.unwrap();
}

/// Every bone of the copy is where the original's is, only moved over.
fn assert_moves_like(scene: &Scene, from: &Scene, rig: usize, copy: usize, shift: Vec3, but: &[&str]) {
    for id in from.live_bones(rig) {
        let bone = &from.bones[id];
        if bone.kind.is_control() || but.contains(&bone.name.as_str()) {
            continue;
        }
        let there = scene.bones[bone_in(scene, copy, &bone.name)].frame;
        assert!(there.pos.distance(bone.frame.pos + shift) < 1e-3, "{} went to {}", bone.name, there.pos);
        assert!(there.rot.angle_between(bone.frame.rot) < 1e-2, "{}", bone.name);
    }
}

#[test]
fn a_duplicate_has_its_own_animations_and_modifiers() {
    let (mut scene, mut animation, block) = worked_on();
    let (before, keys) = (scene.clone(), animation.clone());
    let copy = duplicate::copy(&scene, &animation, &[0]);
    let added = copy.paste(&mut scene, &mut animation, FAR, true);
    assert_eq!(added, [2]);
    assert_ne!(scene.rigs[2].name, scene.rigs[0].name);
    assert_eq!(animation.clips_of(2).len(), 2);
    assert_eq!(scene.modifiers.len(), before.modifiers.len() * 2);

    for (clip, frame) in [(0, 30.0), (1, 10.0), (0, 14.0)] {
        for rig in [0, 2] {
            let index = animation.clips_of(rig)[clip];
            animation.switch_clip(&mut scene, index);
        }
        animation.apply(&mut scene, frame);
        let original = scene.clone();
        // The neck is held by the block, which both still go by.
        assert_moves_like(&scene, &original, 0, 2, FAR, &["Neck"]);
    }
    let held = scene.modifiers.iter().find(|m| scene.bones[m.bone].rig == 2 && scene.bones[m.bone].name == "Neck").unwrap();
    assert!(matches!(held.kind, ModifierKind::Unparent(u) if u.anchor == Some(block)));

    // Its keys are its own, and the original's are as they were.
    let arm = bone_in(&scene, 2, "RightShoulder");
    animation.set_key(arm, 5, turned(2.0));
    let original = bone_in(&scene, 0, "RightShoulder");
    assert!(animation.key_at(original, 5).is_none());
    for (index, clip) in keys.clips.iter().enumerate() {
        animation.switch_clip(&mut scene, index);
        assert_eq!(animation.clips[index].name, clip.name);
    }
    assert_saves(&scene, &animation, "same");
}

#[test]
fn a_rig_pastes_into_another_project() {
    let (scene, animation, _) = worked_on();
    let copy = duplicate::copy(&scene, &animation, &[0]);
    let mut other = sample("R6WithAccessories.rbxm");
    let mut keys = Animation::default();
    keys.ensure_clips(&other);
    let added = copy.paste(&mut other, &mut keys, FAR, false)[0];
    keys.apply(&mut other, 10.0);
    // With nothing to follow any more, the neck stays where the block had it.
    assert_moves_like(&other, &scene, 0, added, FAR, &[]);
    let held = other.modifiers.iter().find(|m| other.bones[m.bone].name == "Neck" && other.bones[m.bone].rig == added).unwrap();
    assert!(matches!(held.kind, ModifierKind::Unparent(u) if u.anchor.is_none()));
    assert_saves(&other, &keys, "other");
}

#[test]
fn copying_what_a_rig_goes_by_along_with_it_keeps_the_two_together() {
    let (mut scene, mut animation, block) = worked_on();
    let block_rig = scene.bones[block].rig;
    let copy = duplicate::copy(&scene, &animation, &[0, block_rig]);
    let added = copy.paste(&mut scene, &mut animation, FAR, true);
    animation.apply(&mut scene, 10.0);
    let original = scene.clone();
    assert_moves_like(&scene, &original, 0, added[0], FAR, &[]);
    let copied = scene.rigs[added[1]].bones[0];
    assert_ne!(scene.bones[copied].name, scene.bones[block].name);
    assert_eq!(scene.bones[copied].name, scene.rigs[added[1]].name);
    // A new part to go with it, and not the original's.
    assert_ne!(scene.bones[copied].part, scene.bones[block].part);
    assert!(matches!(scene.bones[copied].link, BoneLink::Free { .. }));
    assert_saves(&scene, &animation, "both");
}

#[test]
fn copies_are_numbered_on_from_each_other() {
    let mut scene = sample("R15Rig.rbxm");
    let mut animation = Animation::default();
    animation.ensure_clips(&scene);
    let name = scene.rigs[0].name.clone();
    for number in 2..5 {
        let last = scene.rigs.len() - 1;
        duplicate::copy(&scene, &animation, &[last]).paste(&mut scene, &mut animation, FAR, true);
        assert_eq!(scene.rigs[last + 1].name, format!("{name} {number}"));
    }
}

#[test]
fn undoing_a_duplicate_takes_it_away_and_redo_brings_it_back() {
    let (mut scene, mut animation, _) = worked_on();
    let (state, keys) = (scene.rig_state(), animation.clone());
    duplicate::copy(&scene, &animation, &[0]).paste(&mut scene, &mut animation, FAR, true);
    let (after, after_keys) = (scene.rig_state(), animation.clone());
    let shown = scene.live_parts();
    scene.restore_rig_state(&state);
    assert!(scene.rigs[2].removed && scene.live_parts() < shown);
    assert_saves(&scene, &keys, "undone");
    scene.restore_rig_state(&after);
    assert!(!scene.rigs[2].removed && scene.live_parts() == shown);
    assert_saves(&scene, &after_keys, "redone");
}
