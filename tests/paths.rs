//! 3D Graph: a path's handles are the Graph tab's own, on three channels at once, and a key
//! of a limb that only turns turns it.

use std::path::Path;

use glam::{Quat, Vec3};
use kaye::animation::{Animation, Bend, Smoothing};
use kaye::dynamics::{self, PathOf, PathPoint};
use kaye::import::import_file;
use kaye::math::Xf;
use kaye::modifiers::{self, ModifierKind};
use kaye::scene::{BoneId, Scene};

fn rig(file: &str) -> Scene {
    import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(file)).unwrap().scene
}

fn bone(s: &Scene, name: &str) -> BoneId {
    s.bones.iter().position(|b| b.name == name).unwrap()
}

fn place(x: f32, y: f32, z: f32) -> Xf {
    Xf::new(Quat::IDENTITY, Vec3::new(x, y, z))
}

const MOVES: usize = 0;
const TURNS: usize = 3;

/// A foot under IK going over a bump, and its target.
fn stepping() -> (Scene, Animation, BoneId) {
    let mut s = rig("R15Rig.rbxm");
    let foot = bone(&s, "RightAnkle");
    let target = modifiers::add_ik(&mut s, foot);
    let mut a = Animation { start: 0, end: 40, ..Animation::default() };
    for (frame, pose) in [(0, place(0.0, 0.0, 0.0)), (20, place(0.2, 0.8, -0.6)), (40, place(0.0, 0.1, -1.4))] {
        a.set_key(target, frame, pose);
    }
    a.ensure_clips(&s);
    (s, a, target)
}

fn at(a: &Animation, bone: BoneId, frame: f32) -> Vec3 {
    a.sample(bone, frame).unwrap().pos
}

#[test]
fn a_handle_bends_the_path_to_where_its_pulled() {
    let (s, a, target) = stepping();
    let rig = s.bones[target].rig;
    let track = &a.tracks[&target];
    let (run, _) = track.path_handle(1, MOVES, true, Smoothing::None, None);
    assert!(run > 1.0 && run < 20.0, "{run}");
    let offset = [0.5, -0.3, 0.7];
    let mut bent = a.clone();
    bent.bend_path(rig, target, 20, Bend { channel: MOVES, right: true, run, offset, alone: false }, Xf::IDENTITY);
    let track = &bent.tracks[&target];
    let (same, now) = track.path_handle(1, MOVES, true, Smoothing::None, None);
    assert!((same - run).abs() < 1e-3 && Vec3::from(now).distance(Vec3::from(offset)) < 1e-3, "{now:?}");
    // The other handle goes straight on from it, so the path has no corner in it.
    let (other_run, other) = track.path_handle(1, MOVES, false, Smoothing::None, None);
    assert!((Vec3::from(other) / other_run + Vec3::from(offset) / run).length() < 1e-3, "{other:?}");
    let (into, out) = (at(&bent, target, 20.0) - at(&bent, target, 19.98), at(&bent, target, 20.02) - at(&bent, target, 20.0));
    assert!(into.distance(out) < 1e-3 && into.normalize().dot(Vec3::from(offset).normalize()) > 0.999);
    // No key went anywhere, and neither did the far ends of the path.
    for frame in [0, 20, 40] {
        assert_eq!(bent.key_at(target, frame).unwrap().pose, a.key_at(target, frame).unwrap().pose);
    }
    assert!(at(&bent, target, 25.0).distance(at(&a, target, 25.0)) > 0.05);
    // It's the same handles the Graph tab has.
    let curves = track.curves(Smoothing::None);
    let points = curves.points();
    for axis in 0..3 {
        assert_eq!(points[axis][1].right, [run, offset[axis]]);
        assert_eq!(track.handle_mode(1, axis), Some(true));
    }
    assert_eq!(track.handle_mode(1, TURNS), None);
}

#[test]
fn a_handle_broken_free_leaves_the_other_alone_from_then_on() {
    let (s, a, target) = stepping();
    let rig = s.bones[target].rig;
    let left = a.tracks[&target].path_handle(1, MOVES, false, Smoothing::None, None);
    let mut bent = a.clone();
    let bend = Bend { channel: MOVES, right: true, run: 6.0, offset: [0.0, 1.0, 0.0], alone: true };
    bent.bend_path(rig, target, 20, bend, Xf::IDENTITY);
    assert_eq!(bent.tracks[&target].path_handle(1, MOVES, false, Smoothing::None, None), left);
    bent.bend_path(rig, target, 20, Bend { offset: [1.0, 0.0, 0.0], alone: false, ..bend }, Xf::IDENTITY);
    assert_eq!(bent.tracks[&target].path_handle(1, MOVES, false, Smoothing::None, None), left);
    for frame in 0..=20 {
        assert!(at(&bent, target, frame as f32).distance(at(&a, target, frame as f32)) < 1e-5, "frame {frame}");
    }
}

#[test]
fn bending_a_way_nothing_keys_yet_leaves_the_rest_where_it_was() {
    let (s, _, target) = stepping();
    let rig = s.bones[target].rig;
    let mut a = Animation { start: 0, end: 40, ..Animation::default() };
    for (frame, y) in [(0, 0.0), (20, 1.0), (40, 0.0)] {
        a.key_channel(target, frame, 1, place(0.0, y, 0.0), 1.0);
    }
    let shown = place(0.4, 0.0, -0.7);
    a.bend_path(rig, target, 20, Bend { channel: MOVES, right: true, run: 6.0, offset: [0.5, 0.0, 0.0], alone: false }, shown);
    let pose = |frame: f32| a.tracks[&target].sample_onto(frame, Smoothing::None, (shown, 1.0)).unwrap().0.pos;
    for frame in [0.0, 20.0, 40.0] {
        assert!((pose(frame).x - 0.4).abs() < 1e-5 && (pose(frame).z + 0.7).abs() < 1e-5, "frame {frame}: {}", pose(frame));
    }
    assert!(pose(24.0).x > 0.5, "it bends the way it was pulled");
    assert!(a.tracks[&target].keys.iter().all(|k| k.sets(0) && !k.sets(2) && !k.sets(3)));
}

#[test]
fn both_ends_of_a_smooth_loop_bend_together() {
    let (s, mut a, target) = stepping();
    let rig = s.bones[target].rig;
    a.show_clip(0);
    (a.looping, a.smooth_loop) = (true, true);
    a.set_key(target, 40, place(0.0, 0.0, 0.0));
    a.ensure_clips(&s);
    let wrap = a.wrap_of(rig);
    assert!(wrap.is_some());
    a.bend_path(rig, target, 0, Bend { channel: MOVES, right: true, run: 6.0, offset: [0.3, 0.6, 0.0], alone: false }, Xf::IDENTITY);
    let track = &a.tracks[&target];
    assert_eq!(track.keys[0].handles[0..3], track.keys[2].handles[0..3]);
    assert!(track.keys[0].handles[1].is_some());
}

#[test]
fn turning_a_key_keeps_the_limb_in_its_socket_and_the_other_keys_as_they_were() {
    let mut s = rig("R6Rig.rbxm");
    let arm = bone(&s, "Right Shoulder");
    let mut a = Animation { start: 0, end: 30, ..Animation::default() };
    let turned = |x: f32| Xf::new(Quat::from_rotation_x(x), Vec3::ZERO);
    for (frame, x) in [(0, 0.0), (15, 0.9), (30, -0.4)] {
        a.set_key(arm, frame, turned(x));
    }
    a.ensure_clips(&s);
    let to = Quat::from_rotation_z(0.8) * Quat::from_rotation_x(0.5);
    let before = a.clone();
    a.turn_key(arm, 15, turned(0.9).rot, to);
    assert!(a.key_at(arm, 15).unwrap().pose.rot.dot(to).abs() > 0.99999);
    for frame in [0, 30] {
        assert_eq!(a.key_at(arm, frame).unwrap().pose, before.key_at(arm, frame).unwrap().pose);
    }
    for frame in 0..=30 {
        a.apply(&mut s, frame as f32);
        assert!(s.bones[arm].solved.pos.length() < 1e-6, "frame {frame}");
    }
    // One with only its X keyed takes on the other two, which stay where they were elsewhere.
    let mut one = Animation { start: 0, end: 30, ..Animation::default() };
    for (frame, x) in [(0, 0.0), (15, 0.9), (30, -0.4)] {
        one.key_channel(arm, frame, 3, turned(x), 0.0);
    }
    let was: Vec<Quat> = [0.0, 30.0].map(|f| one.sample(arm, f).unwrap().rot).to_vec();
    one.turn_key(arm, 15, turned(0.9).rot, to);
    for (f, was) in [0.0, 30.0].into_iter().zip(was) {
        assert!(one.sample(arm, f).unwrap().rot.dot(was).abs() > 0.99999, "frame {f}");
    }
    assert!(one.sample(arm, 15.0).unwrap().rot.dot(to).abs() > 0.99999);
}

#[test]
fn a_limbs_path_is_where_its_hand_goes() {
    let mut s = rig("R15Rig.rbxm");
    let (shoulder, elbow, wrist) = (bone(&s, "RightShoulder"), bone(&s, "RightElbow"), bone(&s, "RightWrist"));
    let mut a = Animation { start: 0, end: 20, ..Animation::default() };
    for (bone, most) in [(shoulder, 1.2), (elbow, 0.8)] {
        a.set_key(bone, 0, Xf::IDENTITY);
        a.set_key(bone, 20, Xf::new(Quat::from_rotation_x(most), Vec3::ZERO));
    }
    let of = |bone| PathOf { bone, point: PathPoint::Tip };
    let replay = dynamics::replay(s.clone(), a.clone(), vec![of(shoulder), of(elbow)]);
    let ways = &replay.paths.ways;
    assert_eq!(ways[&of(shoulder)].points, ways[&of(elbow)].points);
    for frame in 0..=20 {
        a.apply(&mut s, frame as f32);
        assert_eq!(ways[&of(shoulder)].points[frame], s.bones[wrist].tail());
        let (base, pose) = ways[&of(elbow)].held[&elbow][frame];
        assert!((base * pose).pos.distance(s.bones[elbow].head()) < 1e-5, "where it turns from");
    }
    // Under IK it also has what the controls do, since those are what's keyed.
    let foot = bone(&s, "RightAnkle");
    let target = modifiers::add_ik(&mut s, foot);
    let ModifierKind::Ik(ik) = s.modifiers[0].kind else { panic!() };
    let path = PathOf { bone: foot, point: PathPoint::Widest };
    let replay = dynamics::replay(s, a, vec![path]);
    let held: Vec<BoneId> = replay.paths.ways[&path].held.keys().copied().collect();
    assert_eq!(held, [foot, target, ik.top.unwrap()]);
}
