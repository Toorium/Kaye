//! Clean Up Keys: fewer keys, the same motion.

use std::path::Path;

use glam::{EulerRot, Quat, Vec3};
use kaye::animation::{Animation, EaseStyle, Easing, KeyId};
use kaye::dynamics;
use kaye::import::import_file;
use kaye::math::Xf;
use kaye::modifiers::{self, ModifierKind};
use kaye::posing;
use kaye::scene::{BoneId, Scene};
use kaye::simplify::CleanUp;

fn sample(name: &str) -> Scene {
    let mut scene = import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(name)).unwrap().scene;
    scene.evaluate();
    scene
}

fn bone(scene: &Scene, name: &str) -> BoneId {
    scene.bones.iter().position(|b| b.name == name).unwrap()
}

fn every_key(animation: &Animation) -> Vec<KeyId> {
    animation.tracks.iter().flat_map(|(b, t)| t.keys.iter().map(|k| (*b, k.frame))).collect()
}

fn linear() -> Easing {
    Easing { style: EaseStyle::Linear, ..Easing::default() }
}

fn baked(end: i32, looping: bool) -> Animation {
    Animation { end, fps: 30.0, looping, default_easing: linear(), ..Animation::default() }
}

/// The furthest any joint or limb end gets from where it was, at any time.
fn strays(scene: &Scene, before: &Animation, after: &Animation) -> f32 {
    let (mut a, mut b) = (scene.clone(), scene.clone());
    let mut most = 0.0f32;
    for step in before.start * 4..=before.end * 4 {
        before.apply(&mut a, step as f32 / 4.0);
        after.apply(&mut b, step as f32 / 4.0);
        for (one, two) in a.bones.iter().zip(&b.bones) {
            most = most.max(one.head().distance(two.head())).max(one.tail().distance(two.tail()));
        }
    }
    most
}

#[test]
fn a_smooth_baked_swing_comes_down_to_a_few_keys() {
    let s = sample("R15Rig.rbxm");
    let arm = bone(&s, "RightShoulder");
    let mut a = baked(60, false);
    for f in 0..=60 {
        let t = f as f32 / 60.0 * std::f32::consts::TAU;
        a.set_key(arm, f, Xf::new(Quat::from_euler(EulerRot::XYZ, t.sin(), 0.3 * (2.0 * t).cos(), 0.0), Vec3::new(0.0, 0.2 * t.sin(), 0.0)));
    }
    let clean = CleanUp::new(&s, &a, &every_key(&a)).unwrap();
    assert_eq!(clean.keys, 61);
    let mut last = usize::MAX;
    for allowed in [0.001, 0.01, 0.05, 0.2] {
        let mut b = a.clone();
        let left = clean.apply(&mut b, allowed);
        assert_eq!(left, b.tracks[&arm].keys.len());
        let off = strays(&s, &a, &b);
        println!("SAY {allowed}: {left} keys, {off} off");
        assert!(left <= last && off < allowed * 2.0 + 0.004, "{left} keys for {allowed}, {off} off");
        last = left;
    }
    let mut b = a.clone();
    assert!(clean.apply(&mut b, 0.02) <= 12, "{}", b.tracks[&arm].keys.len());
}

#[test]
fn a_whole_baked_fall_cleans_up() {
    for file in ["R6Rig.rbxm", "R15Rig.rbxm"] {
        let mut s = sample(file);
        s.dynamics.floor = s.bounds(None).unwrap().0.y;
        let top = s.joints(0)[0];
        modifiers::add_ragdoll(&mut s, top);
        let ModifierKind::Ragdoll(ragdoll) = &mut s.modifiers[0].kind else { panic!() };
        ragdoll.affects_body = true;
        let mut a = Animation { end: 90, fps: 30.0, ..Animation::default() };
        s.dynamics.set_baked(dynamics::bake(&s, &a));
        posing::bake(&mut s, &mut a, &[0]);
        let clean = CleanUp::new(&s, &a, &every_key(&a)).unwrap();
        let time = std::time::Instant::now();
        let mut b = a.clone();
        let left = clean.apply(&mut b, 0.03);
        println!("SAY {file}: {} to {left} keys, {} off, in {:?}", clean.keys, strays(&s, &a, &b), time.elapsed());
        assert!(left * 3 < clean.keys, "{file}: {} to {left}", clean.keys);
        // What hangs from what adds up, so the hands can be off by a few limbs' worth.
        assert!(strays(&s, &a, &b) < 0.2, "{file}: {}", strays(&s, &a, &b));
    }
}

#[test]
fn whats_already_clean_stays_exactly_as_it_is() {
    let s = sample("R15Rig.rbxm");
    let arm = bone(&s, "RightShoulder");
    let mut a = Animation { end: 40, ..Animation::default() };
    for (frame, turn) in [(0, 0.0), (10, 1.2), (20, -0.6), (33, 0.8), (40, 0.0)] {
        a.set_key(arm, frame, Xf::new(Quat::from_rotation_x(turn), Vec3::ZERO));
    }
    let mut b = a.clone();
    assert_eq!(CleanUp::new(&s, &a, &every_key(&a)).unwrap().apply(&mut b, 0.001), 5);
    assert_eq!(a.tracks, b.tracks);
}

#[test]
fn holds_and_corners_stay() {
    let s = sample("R15Rig.rbxm");
    let arm = bone(&s, "RightShoulder");
    let turn = |x: f32| Xf::new(Quat::from_rotation_x(x), Vec3::ZERO);
    // Straight up, sharply back down, then a hold that snaps.
    let mut a = baked(60, false);
    for f in 0..=40 {
        a.set_key(arm, f, turn(1.0 - (f - 20).abs() as f32 / 20.0));
    }
    a.default_easing.style = EaseStyle::Constant;
    a.set_key(arm, 45, turn(0.7));
    a.default_easing = linear();
    a.set_key(arm, 55, turn(-0.4));
    a.set_key(arm, 60, turn(-0.4));
    let mut b = a.clone();
    let left = CleanUp::new(&s, &a, &every_key(&a)).unwrap().apply(&mut b, 0.02);
    let kept: Vec<i32> = b.tracks[&arm].keys.iter().map(|k| k.frame).collect();
    assert!(left < 14 && [0, 20, 45, 55].iter().all(|f| kept.contains(f)), "{kept:?}");
    assert!(strays(&s, &a, &b) < 0.05, "{}", strays(&s, &a, &b));
}

#[test]
fn only_the_picked_keys_go() {
    let s = sample("R15Rig.rbxm");
    let (arm, leg) = (bone(&s, "RightShoulder"), bone(&s, "LeftHip"));
    let mut a = baked(60, false);
    for f in 0..=60 {
        let pose = Xf::new(Quat::from_rotation_x((f as f32 * 0.1).sin()), Vec3::ZERO);
        a.set_key(arm, f, pose);
        a.set_key(leg, f, pose);
    }
    let picked: Vec<KeyId> = (20..=40).map(|f| (arm, f)).collect();
    let clean = CleanUp::new(&s, &a, &picked).unwrap();
    let mut b = a.clone();
    let left = clean.apply(&mut b, 0.02);
    assert_eq!(clean.keys, 21);
    assert_eq!(b.tracks[&leg], a.tracks[&leg]);
    let kept: Vec<i32> = b.tracks[&arm].keys.iter().map(|k| k.frame).collect();
    assert!((0..20).chain(41..=60).all(|f| kept.contains(&f)), "{kept:?}");
    assert!(left < 6 && kept.len() == 40 + left, "{left}, {kept:?}");
    assert!(strays(&s, &a, &b) < 0.05);
}

#[test]
fn a_spin_keeps_going_the_same_way_round() {
    let s = sample("R15Rig.rbxm");
    let root = bone(&s, "Root");
    let mut a = baked(60, false);
    for f in 0..=60 {
        a.set_key(root, f, Xf::new(Quat::from_rotation_y(f as f32 / 60.0 * std::f32::consts::TAU * 2.0), Vec3::ZERO));
    }
    let mut b = a.clone();
    let left = CleanUp::new(&s, &a, &every_key(&a)).unwrap().apply(&mut b, 0.05);
    assert!(left < 16, "{left}");
    assert!(strays(&s, &a, &b) < 0.12, "{left} keys, {}", strays(&s, &a, &b));
}

#[test]
fn a_loop_stays_smooth_where_it_joins() {
    let s = sample("R15Rig.rbxm");
    let arm = bone(&s, "RightShoulder");
    let mut a = baked(40, true);
    a.smooth_loop = true;
    for f in 0..=40 {
        a.set_key(arm, f, Xf::new(Quat::from_rotation_x((f as f32 / 40.0 * std::f32::consts::TAU + 0.8).sin()), Vec3::ZERO));
    }
    a.ensure_clips(&s);
    let mut b = a.clone();
    let left = CleanUp::new(&s, &a, &every_key(&a)).unwrap().apply(&mut b, 0.02);
    assert!(left <= 10, "{left}");
    assert!(strays(&s, &a, &b) < 0.05, "{left} keys, {}", strays(&s, &a, &b));
    let turn = |a: &Animation, f: f32| {
        let mut world = s.clone();
        a.apply(&mut world, f);
        world.bones[arm].pose.rot
    };
    let (into, out) = (turn(&b, 39.9).angle_between(turn(&b, 40.0)), turn(&b, 0.0).angle_between(turn(&b, 0.1)));
    assert!((into - out).abs() < 0.004, "{into} into the join and {out} out of it");
}

#[test]
fn something_that_never_moves_only_needs_one_key() {
    let s = sample("R15Rig.rbxm");
    let arm = bone(&s, "RightShoulder");
    let mut a = baked(30, false);
    (0..=30).for_each(|f| a.set_key(arm, f, Xf::new(Quat::from_rotation_x(0.5), Vec3::ZERO)));
    let mut b = a.clone();
    assert_eq!(CleanUp::new(&s, &a, &every_key(&a)).unwrap().apply(&mut b, 0.01), 1);
    assert!(strays(&s, &a, &b) < 1e-4);
    // And with only two keys there's nothing to do.
    let mut c = baked(30, false);
    c.set_key(arm, 0, Xf::IDENTITY);
    c.set_key(arm, 30, Xf::IDENTITY);
    assert!(CleanUp::new(&s, &c, &every_key(&c)).is_none());
}

#[test]
fn keys_that_set_only_some_channels_follow_along() {
    let s = sample("R15Rig.rbxm");
    let arm = bone(&s, "RightShoulder");
    let mut a = baked(40, false);
    a.set_key(arm, 0, Xf::IDENTITY);
    a.set_key(arm, 40, Xf::new(Quat::from_rotation_z(0.5), Vec3::ZERO));
    for f in 1..40 {
        let up = 0.4 * (f as f32 / 40.0 * std::f32::consts::PI).sin();
        a.key_channel(arm, f, 1, Xf::new(Quat::IDENTITY, Vec3::new(0.0, up, 0.0)), 0.0);
    }
    let mut b = a.clone();
    let left = CleanUp::new(&s, &a, &every_key(&a)).unwrap().apply(&mut b, 0.02);
    assert!(left < 8, "{left}");
    assert!(strays(&s, &a, &b) < 0.05, "{left} keys, {}", strays(&s, &a, &b));
}
