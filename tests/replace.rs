//! Putting another rig in the place of an animated one: it moves the same, stands on the same
//! spot, and undo brings back the old one.

use std::path::Path;

use glam::{Quat, Vec3};
use kaye::animation::Animation;
use kaye::history::History;
use kaye::import::import_file;
use kaye::math::Xf;
use kaye::modifiers;
use kaye::replace::replace;
use kaye::scene::{BoneId, RigId, Scene};
use kaye::templates::Template;

fn sample(name: &str) -> Scene {
    let mut scene = import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(name)).unwrap().scene;
    scene.evaluate();
    scene
}

fn bone(s: &Scene, rig: RigId, name: &str) -> BoneId {
    s.live_bones(rig).into_iter().find(|b| s.bones[*b].name == name).unwrap_or_else(|| panic!("no bone {name}"))
}

/// A rig that isn't the only one there, moved and turned, walking with one leg on IK, one arm
/// on a Spring, and another rig's arm copying it.
fn animated(template: Template, [body, foot, arm]: [&str; 3]) -> (Scene, Animation, RigId, BoneId) {
    let mut s = Scene::default();
    let other = template.open().add_to(&mut s, Vec3::new(8.0, 0.0, 0.0));
    let rig = template.open().add_to(&mut s, Vec3::new(-3.0, 0.0, 2.0));
    let turned = s.rigs[rig].placement * Xf::new(Quat::from_rotation_y(0.6), Vec3::ZERO);
    s.set_rig_placement(rig, turned);
    let ids = [body, foot, arm].map(|name| bone(&s, rig, name));
    let target = modifiers::add_ik(&mut s, ids[1]);
    modifiers::add_spring(&mut s, ids[2]);
    let copying = bone(&s, other, arm);
    modifiers::add_copy(&mut s, copying);
    let copy = s.modifiers.len() - 1;
    modifiers::set_copy_source(&mut s, copy, Some(ids[2]));
    let mut a = Animation { start: 0, end: 40, ..Animation::default() };
    for (frame, turn) in [(0, 0.0), (20, 0.5), (40, -0.2)] {
        a.set_key(ids[0], frame, Xf::new(Quat::from_rotation_y(turn * 0.3), Vec3::new(0.0, -turn * 0.4, 0.0)));
        a.set_key(ids[2], frame, Xf::new(Quat::from_rotation_x(turn), Vec3::ZERO));
        let home = s.bones[target].pose;
        a.set_key(target, frame, Xf::new(home.rot, home.pos + Vec3::new(0.0, turn, 0.0)));
    }
    a.ensure_clips(&s);
    (s, a, rig, target)
}

/// Where these bones are on every fifth frame.
fn moves(s: &mut Scene, a: &Animation, bones: &[BoneId]) -> Vec<Xf> {
    (0..=40).step_by(5).flat_map(|f| {
        a.apply(s, f as f32);
        bones.iter().map(|b| s.bones[*b].frame).collect::<Vec<Xf>>()
    }).collect()
}

fn assert_same(before: &[Xf], after: &[Xf], within: f32) {
    assert_eq!(before.len(), after.len());
    for (i, (a, b)) in before.iter().zip(after).enumerate() {
        assert!(a.pos.distance(b.pos) < within && a.rot.angle_between(b.rot) < within.max(2e-3), "{i}: {a:?} became {b:?}");
    }
}

#[test]
fn the_same_character_with_accessories_moves_just_the_same() {
    let (mut s, mut a, rig, target) = animated(Template::R6, ["RootJoint", "Right Hip", "Left Shoulder"]);
    let file = sample("R6WithAccessories.rbxm");
    let joints: Vec<BoneId> = s.joints(rig);
    let mut watched = joints.clone();
    watched.push(target);
    let (before, keys) = (moves(&mut s, &a, &watched), a.tracks.clone());
    let (old_parts, order) = (s.rigs[rig].parts.clone(), (s.rig_state(), a.clone()));

    let missing = replace(&mut s, &mut a, rig, file.clone()).unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    assert_eq!(a.tracks, keys, "its keys aren't touched");
    assert_eq!(s.rigs[rig].parts.len(), file.rigs[0].parts.len());
    assert!(s.rigs[rig].parts.len() > old_parts.len(), "it came with its accessories");
    assert!(old_parts.iter().all(|p| s.part_is_removed(*p)));
    assert_eq!((s.rigs[rig].name.as_str(), &s.rigs[rig].source_file), (file.rigs[0].name.as_str(), &file.rigs[0].source_file));
    assert_eq!(s.modifiers.len(), 3);
    assert_same(&before, &moves(&mut s, &a, &watched), 2e-3);
    // Every part, hats too, sits where it does in the file, seen from the root.
    let rest = s.at_rest();
    let there = file.at_rest();
    let (root, file_root) = (rest.rig_frame(rig), there.rig_frame(0));
    for (new, old) in s.rigs[rig].parts.iter().zip(&file.rigs[0].parts) {
        let (a, b) = (root.inverse() * rest.parts[*new].world, file_root.inverse() * there.parts[*old].world);
        assert!(a.pos.distance(b.pos) < 2e-3, "{} is out of place", s.parts[*new].name);
    }

    // One undo and one redo.
    let after = (s.rig_state(), a.clone());
    let mut history = History::default();
    history.push_rig("Replace rig", order, after);
    history.undo(&mut s, &mut a);
    assert_eq!(s.rigs[rig].parts, old_parts);
    assert!(old_parts.iter().all(|p| !s.part_is_removed(*p)));
    assert_same(&before, &moves(&mut s, &a, &watched), 1e-4);
    assert!(kaye::export::keyframe_sequence(&s, &a, rig).is_ok());
    history.redo(&mut s, &mut a);
    assert_same(&before, &moves(&mut s, &a, &watched), 2e-3);
    assert!(kaye::export::keyframe_sequence(&s, &a, rig).is_ok() && s.rigs[rig].model == file.rigs[0].model);

    // It opens again as it was left.
    let path = std::env::temp_dir().join(format!("kaye-replace-{}.kaye", std::process::id()));
    let view = kaye::project::View { frame: 0.0, target: Vec3::ZERO, yaw: 0.0, pitch: 0.0, roll: 0.0, dist: 10.0, ortho: false, floor_y: 0.0, camera: None, preview: false, through: false, motion_paths: Vec::new(), references: Vec::new() };
    kaye::project::save(&path, &s, &a, &view).unwrap();
    let mut opened = kaye::project::load(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_same(&before, &moves(&mut opened.scene, &opened.animation, &watched), 2e-3);
}

#[test]
fn one_of_another_size_stands_on_the_same_floor() {
    let (mut s, mut a, rig, _) = animated(Template::R15, ["Root", "RightAnkle", "LeftShoulder"]);
    let mut file = sample("R15Rig.rbxm");
    // Half as tall again.
    for part in &mut file.parts {
        part.size *= 1.5;
        part.file_cframe.pos *= 1.5;
        if let kaye::scene::Drive::Rigid { offset, .. } = &mut part.drive {
            offset.pos *= 1.5;
        }
    }
    for bone in &mut file.bones {
        if let kaye::scene::BoneLink::Joint { c0, c1, .. } = &mut bone.link {
            (c0.pos, c1.pos) = (c0.pos * 1.5, c1.pos * 1.5);
        }
    }
    file.evaluate();
    let root = s.rig_frame(rig);
    let feet = |s: &Scene| {
        let rest = s.at_rest();
        ["LeftFoot", "RightFoot"].map(|name| rest.parts.iter().enumerate().find(|(id, p)| p.rig == rig && p.name == name && !rest.part_is_removed(*id)).map(|(_, p)| p.world.pos.y - p.size.y * 0.5).unwrap())
    };
    let floor = feet(&s);
    assert_eq!(replace(&mut s, &mut a, rig, file).unwrap(), Vec::<String>::new());
    let now = feet(&s);
    assert!(floor.iter().zip(now).all(|(a, b)| (a - b).abs() < 0.02), "the feet went from {floor:?} to {now:?}");
    let stands = s.rig_frame(rig);
    assert!((stands.pos - root.pos).with_y(0.0).length() < 1e-3 && stands.rot.angle_between(root.rot) < 1e-3 && stands.pos.y > root.pos.y + 0.5);
}

#[test]
fn a_rig_with_other_bones_cant_take_over() {
    let (mut s, mut a, rig, _) = animated(Template::R6, ["RootJoint", "Right Hip", "Left Shoulder"]);
    let before = (s.rig_state(), a.clone());
    let error = replace(&mut s, &mut a, rig, Template::R15.scene()).unwrap_err();
    assert!(error.contains("different bones"), "{error}");
    assert!(before == (s.rig_state(), a.clone()), "nothing changed");
    assert!(replace(&mut s, &mut a, rig, Scene::default()).is_err());
}

#[test]
fn a_bone_the_new_one_lacks_goes_with_its_keys() {
    let (mut s, mut a, rig, target) = animated(Template::R6, ["RootJoint", "Right Hip", "Left Shoulder"]);
    let hip = bone(&s, rig, "Right Hip");
    let others: Vec<BoneId> = s.joints(rig).into_iter().filter(|b| *b != hip).collect();
    let before = moves(&mut s, &a, &others);
    let mut file = sample("R6Rig.rbxm");
    let gone = bone(&file, 0, "Right Hip");
    modifiers::delete_bones(&mut file, &[gone]);
    let state = (s.rig_state(), a.clone());
    assert_eq!(replace(&mut s, &mut a, rig, file).unwrap(), ["Right Hip"]);
    assert!(s.bones[hip].removed && s.bones[target].removed && !a.tracks.contains_key(&target));
    assert_eq!(s.modifiers.len(), 2, "its IK went, and the Spring and Copy Bone stayed");
    assert_same(&before, &moves(&mut s, &a, &others), 2e-3);
    let after = (s.rig_state(), a.clone());
    let mut history = History::default();
    history.push_rig("Replace rig", state, after);
    history.undo(&mut s, &mut a);
    assert!(!s.bones[hip].removed && !s.bones[target].removed && a.tracks.contains_key(&target));
    assert_eq!(s.bones[hip].parent, Some(bone(&s, rig, "RootJoint")));
    s.evaluate();
    assert_same(&before, &moves(&mut s, &a, &others), 1e-4);
}
