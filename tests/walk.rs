//! The walk speed the feet match, and Mirror Cycle.

use std::path::Path;

use glam::{Quat, Vec3};
use kaye::animation::Animation;
use kaye::import::import_file;
use kaye::math::Xf;
use kaye::modifiers;
use kaye::posing;
use kaye::scene::{BoneId, Drive, Scene};
use kaye::walk;

fn sample(name: &str) -> Scene {
    let mut scene = import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(name)).unwrap().scene;
    scene.evaluate();
    scene
}

fn bone(scene: &Scene, name: &str) -> BoneId {
    scene.bones.iter().position(|b| b.name == name).unwrap_or_else(|| panic!("no bone {name}"))
}

/// The turn that puts what's in the rig's own space, right, up and back, into the world.
fn stands(scene: &Scene) -> Quat {
    scene.parts.iter().find(|p| p.drive == Drive::Root).unwrap().world.rot
}

fn at_rest(scene: &Scene) -> Scene {
    let mut rest = scene.clone();
    rest.bones.iter_mut().for_each(|b| b.pose = Xf::IDENTITY);
    rest.evaluate();
    rest
}

/// How much a bone is turned from how it rests, as the rig sees it.
fn turn(scene: &Scene, rest: &Scene, bone: BoneId) -> Quat {
    let stands = stands(rest);
    stands.conjugate() * scene.bones[bone].frame.rot * rest.bones[bone].frame.rot.conjugate() * stands
}

fn flip(turn: Quat) -> Quat {
    Quat::from_xyzw(turn.x, -turn.y, -turn.z, turn.w)
}

/// A walk whose planted foot goes back at `speed`, by keying the ankles' IK targets.
fn planted_walk(s: &mut Scene, speed: f32) -> Animation {
    let mut a = Animation { end: 24, fps: 30.0, looping: true, ..Animation::default() };
    a.default_easing.style = kaye::animation::EaseStyle::Linear;
    let back = stands(s) * Vec3::Z;
    for (side, late) in [("Left", 0), ("Right", 12)] {
        let ankle = bone(s, &format!("{side}Ankle"));
        modifiers::add_ik(s, ankle);
        let target = modifiers::control_of(s, ankle);
        let rest = s.bones[target].pose;
        let reach = speed * 12.0 / 30.0 * 0.5;
        for f in 0..=24 {
            let t = (f + late) % 24;
            // On the ground going back for half of it, then lifted forward again.
            let (along, up) = if t <= 12 { (-reach + t as f32 / 12.0 * reach * 2.0, 0.0) } else { (reach - (t - 12) as f32 / 12.0 * reach * 2.0, (std::f32::consts::PI * (t - 12) as f32 / 12.0).sin() * 0.6) };
            let moved = s.bones[target].base.rot.conjugate() * (back * along + Vec3::Y * up);
            a.set_key(target, f, Xf::new(rest.rot, rest.pos + moved));
        }
    }
    a.ensure_clips(s);
    a
}

#[test]
fn the_planted_foot_says_how_fast_a_walk_is() {
    for speed in [3.0, 6.0] {
        let mut s = sample("R15Rig.rbxm");
        let a = planted_walk(&mut s, speed);
        let found = walk::matching_speed(&s, &a, 0).unwrap();
        assert!((found - speed).abs() < speed * 0.08, "{found} for {speed}");
    }
}

#[test]
fn a_plain_r6_walk_has_a_speed_and_standing_has_none() {
    let s = sample("R6Rig.rbxm");
    let mut a = Animation { end: 20, fps: 30.0, looping: true, ..Animation::default() };
    assert_eq!(walk::matching_speed(&s, &a, 0), None);
    let right = stands(&s) * Vec3::X;
    for (name, side) in [("Left Hip", 1.0), ("Right Hip", -1.0)] {
        let leg = bone(&s, name);
        let axis = s.bones[leg].base.rot.conjugate() * right;
        for (frame, way) in [(0, 0.7), (10, -0.7), (20, 0.7)] {
            a.set_key(leg, frame, Xf::new(Quat::from_axis_angle(axis, way * side), Vec3::ZERO));
        }
    }
    // Two studs of leg through 1.4 radians in a third of a second, fastest in the middle.
    let found = walk::matching_speed(&s, &a, 0).unwrap();
    assert!((6.0..16.0).contains(&found), "{found}");
    // Backward it's no walk forward.
    let mut back = a.clone();
    for frame in 0..=20 {
        for name in ["Left Hip", "Right Hip"] {
            back.set_key(bone(&s, name), frame, a.sample(bone(&s, name), 20.0 - frame as f32).unwrap());
        }
    }
    let turned = walk::matching_speed(&s, &back, 0).unwrap_or(0.0);
    assert!((turned - found).abs() < 1.5, "a swing is the same both ways: {turned} and {found}");
}

#[test]
fn feet_that_go_forward_with_the_body_match_no_speed() {
    let mut s = sample("R15Rig.rbxm");
    let mut a = planted_walk(&mut s, 5.0);
    // The whole rig carried forward as fast as the feet go back leaves them planted.
    let root = bone(&s, "Root");
    let ahead = s.bones[root].base.rot.conjugate() * (stands(&s) * Vec3::NEG_Z);
    for side in ["Left", "Right"] {
        let target = modifiers::control_of(&s, bone(&s, &format!("{side}Ankle")));
        let ahead = s.bones[target].base.rot.conjugate() * (stands(&s) * Vec3::NEG_Z);
        let keys: Vec<(i32, Xf)> = a.tracks[&target].keys.iter().map(|k| (k.frame, k.pose)).collect();
        for (frame, pose) in keys {
            a.set_key(target, frame, Xf::new(pose.rot, pose.pos + ahead * 5.0 * frame as f32 / 30.0));
        }
    }
    for frame in 0..=24 {
        a.set_key(root, frame, Xf::new(Quat::IDENTITY, ahead * 5.0 * frame as f32 / 30.0));
    }
    assert_eq!(walk::matching_speed(&s, &a, 0), None);
}

#[test]
fn mirror_cycle_makes_the_second_step_and_closes_the_loop() {
    for (file, left, right, body) in [("R6Rig.rbxm", "Left Hip", "Right Hip", "Neck"), ("R15Rig.rbxm", "LeftHip", "RightHip", "Waist")] {
        let s = sample(file);
        let rest = at_rest(&s);
        let (left, right, body) = (bone(&s, left), bone(&s, right), bone(&s, body));
        let mut a = Animation { end: 24, fps: 30.0, looping: false, ..Animation::default() };
        a.ensure_clips(&s);
        let key = |a: &mut Animation, bone: BoneId, frame: i32, turn: Quat| {
            let base = stands(&rest).conjugate() * rest.bones[bone].base.rot;
            a.set_key(bone, frame, Xf::new(base.conjugate() * turn * base, Vec3::ZERO));
        };
        // Only the first step, with something on each side and in the middle, and one key
        // from an older try at the second.
        key(&mut a, left, 0, Quat::from_rotation_x(0.6));
        key(&mut a, left, 7, Quat::from_rotation_x(-0.2) * Quat::from_rotation_z(0.1));
        key(&mut a, right, 0, Quat::from_rotation_x(-0.5));
        key(&mut a, body, 0, Quat::from_rotation_y(0.3));
        key(&mut a, body, 4, Quat::from_rotation_z(0.2));
        key(&mut a, right, 17, Quat::from_rotation_x(2.0));
        assert!(posing::mirror_cycle(&s, &mut a, 0));
        assert!(a.looping);
        let mut early = s.clone();
        let mut late = s.clone();
        for frame in [0.0, 3.0, 4.0, 7.0, 9.5] {
            a.apply(&mut early, frame);
            a.apply(&mut late, frame + 12.0);
            for (from, onto) in [(left, right), (right, left), (body, body)] {
                let (wanted, got) = (flip(turn(&early, &rest, from)), turn(&late, &rest, onto));
                // Curves between keys take their slopes from what's around, so only keys match exactly.
                let near = if frame == 0.0 || frame == 7.0 && from == left { 1e-3 } else { 0.12 };
                assert!(wanted.angle_between(got) < near, "{file}: {} on frame {frame}, {}", s.bones[from].name, wanted.angle_between(got));
            }
        }
        a.apply(&mut early, 0.0);
        a.apply(&mut late, 24.0);
        assert!(early.bones.iter().zip(&late.bones).all(|(a, b)| a.frame.approx_eq(b.frame)), "{file}: it ends as it began");
        // Doing it again changes nothing.
        let once = a.clone();
        assert!(posing::mirror_cycle(&s, &mut a, 0));
        let same = |x: &Animation, y: &Animation| x.tracks.iter().all(|(b, t)| t.keys.iter().zip(&y.tracks[b].keys).all(|(k, l)| k.frame == l.frame && k.pose.rot.angle_between(l.pose.rot) < 1e-3));
        assert!(same(&a, &once), "{file}");
    }
    let s = sample("R6Rig.rbxm");
    assert!(!posing::mirror_cycle(&s, &mut Animation::default(), 0), "nothing's keyed");
}

#[test]
fn mirror_cycle_brings_ik_targets_across() {
    let mut s = sample("R15Rig.rbxm");
    let mut a = planted_walk(&mut s, 5.0);
    let targets: Vec<BoneId> = ["LeftAnkle", "RightAnkle"].map(|n| modifiers::control_of(&s, bone(&s, n))).to_vec();
    let whole = a.clone();
    for target in &targets {
        a.tracks.get_mut(target).unwrap().keys.retain(|k| k.frame < 12);
    }
    assert!(posing::mirror_cycle(&s, &mut a, 0));
    let (mut one, mut two) = (s.clone(), s.clone());
    for frame in 0..=24 {
        whole.apply(&mut one, frame as f32);
        a.apply(&mut two, frame as f32);
        for target in &targets {
            let off = one.bones[*target].head().distance(two.bones[*target].head());
            assert!(off < 0.02, "{} is {off} off on frame {frame}", s.bones[*target].name);
        }
    }
}
