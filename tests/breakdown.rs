//! Breakdowns between two keys, key types, and holding every pose for Stepped Preview.

use std::path::Path;

use glam::{Quat, Vec3};
use kaye::animation::{ALL_CHANNELS, Animation, EaseStyle, Easing, KeyKind, Smoothing, Track, Wrap};
use kaye::breakdown::{add, between, has_both_sides};
use kaye::import::import_file;
use kaye::math::Xf;
use kaye::scene::Scene;

const X: u8 = 1;
const Y: u8 = 1 << 1;
const TURN_X: u8 = 1 << 3;

fn rig() -> (Scene, Animation) {
    let mut scene = import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join("R6Rig.rbxm")).unwrap().scene;
    scene.evaluate();
    let mut animation = Animation { start: 0, end: 40, ..Animation::default() };
    animation.ensure_clips(&scene);
    animation.show_clip(0);
    (scene, animation)
}

fn pose(x: f32, degrees: f32) -> Xf {
    Xf::new(Quat::from_rotation_y(degrees.to_radians()), Vec3::new(x, 0.0, 0.0))
}

fn eased(style: EaseStyle) -> Easing {
    Easing { style, ..Easing::default() }
}

fn track(keys: &[(i32, f32, f32)]) -> Track {
    let mut track = Track::default();
    for (frame, x, degrees) in keys {
        track.set_key(*frame, pose(*x, *degrees));
    }
    track
}

fn turned(pose: Xf) -> f32 {
    let (axis, angle) = pose.rot.to_axis_angle();
    angle.to_degrees() * axis.y.signum()
}

#[track_caller]
fn close(a: f32, b: f32) {
    assert!((a - b).abs() < 0.02, "{a} isn't {b}");
}

#[test]
fn mixes_the_poses_on_either_side_by_any_amount() {
    let track = track(&[(0, 90.0, 90.0), (10, 1.0, 20.0), (30, 5.0, 60.0), (40, 90.0, 90.0)]);
    for (amount, x, degrees) in [(0.0, 1.0, 20.0), (0.25, 2.0, 30.0), (1.0, 5.0, 60.0), (1.5, 7.0, 80.0), (-0.5, -1.0, 0.0)] {
        let key = between(&track, 13, amount, None, Easing::default()).unwrap();
        close(key.pose.pos.x, x);
        close(turned(key.pose), degrees);
        assert_eq!((key.frame, key.kind, key.channels), (13, KeyKind::Breakdown, ALL_CHANNELS));
    }
}

#[test]
fn needs_a_key_on_both_sides() {
    let track = track(&[(10, 1.0, 0.0), (30, 5.0, 0.0)]);
    for frame in [0, 10, 30, 35] {
        assert!(between(&track, frame, 0.5, None, Easing::default()).is_none(), "{frame}");
    }
    assert!(between(&Track::default(), 0, 0.5, None, Easing::default()).is_none());
}

#[test]
fn replaces_the_key_on_the_frame_and_keeps_its_easing() {
    let mut track = track(&[(10, 1.0, 0.0), (20, 50.0, 0.0), (30, 5.0, 0.0)]);
    track.keys[1].easing = eased(EaseStyle::Bounce);
    let key = between(&track, 20, 0.5, None, Easing::default()).unwrap();
    close(key.pose.pos.x, 3.0);
    assert_eq!(key.easing.style, EaseStyle::Bounce);
}

#[test]
fn a_new_one_eases_as_the_key_before_it_where_that_still_makes_sense() {
    let mut track = track(&[(10, 1.0, 0.0), (30, 5.0, 0.0)]);
    let fresh = eased(EaseStyle::Linear);
    for (style, wanted) in [(EaseStyle::Constant, EaseStyle::Constant), (EaseStyle::Bezier, EaseStyle::Bezier), (EaseStyle::Elastic, EaseStyle::Linear), (EaseStyle::Custom, EaseStyle::Linear)] {
        track.keys[0].easing = eased(style);
        assert_eq!(between(&track, 20, 0.5, None, fresh).unwrap().easing.style, wanted);
    }
}

#[test]
fn only_sets_channels_with_a_key_on_both_sides() {
    let mut track = Track::default();
    let at = |x, y| Xf::new(Quat::IDENTITY, Vec3::new(x, y, 0.0));
    track.set_key_channels(0, at(1.0, 2.0), 1.0, Easing::default(), X | Y);
    track.set_key_channels(20, at(5.0, 9.0), 1.0, Easing::default(), X);
    track.set_key_channels(40, at(7.0, 9.0), 1.0, Easing::default(), X);
    let key = between(&track, 10, 0.5, None, Easing::default()).unwrap();
    assert_eq!(key.channels, X);
    close(key.pose.pos.x, 3.0);
    let own = (Xf::IDENTITY, 1.0);
    let before: Vec<f32> = (0..=40).map(|f| track.sample_onto(f as f32, Smoothing::None, own).unwrap().0.pos.y).collect();
    track.insert(key);
    let after: Vec<f32> = (0..=40).map(|f| track.sample_onto(f as f32, Smoothing::None, own).unwrap().0.pos.y).collect();
    assert_eq!(before, after, "Y plays as it did");

    // A channel only the key on the frame sets stays as that key has it.
    track.set_key_channels(10, at(0.0, 4.0), 1.0, Easing::default(), Y);
    let key = between(&track, 10, 0.5, None, Easing::default()).unwrap();
    assert_eq!(key.channels, X | Y);
    close(key.pose.pos.x, 3.0);
    close(key.pose.pos.y, 4.0);
}

#[test]
fn one_turned_axis_mixes_by_itself() {
    let mut track = Track::default();
    let at = |degrees: f32| Xf::new(Quat::from_rotation_x(degrees.to_radians()), Vec3::ZERO);
    track.set_key_channels(0, at(10.0), 1.0, Easing::default(), TURN_X);
    track.set_key_channels(20, at(50.0), 1.0, Easing::default(), TURN_X);
    let key = between(&track, 5, 0.75, None, Easing::default()).unwrap();
    assert_eq!(key.channels, TURN_X);
    let (axis, angle) = key.pose.rot.to_axis_angle();
    close(axis.x * angle.to_degrees(), 40.0);
}

#[test]
fn goes_round_a_smooth_loop() {
    let track = track(&[(10, 1.0, 170.0), (40, 5.0, -170.0)]);
    let wrap = Some(Wrap { start: 0, end: 60 });
    for frame in [5, 50] {
        let key = between(&track, frame, 0.25, wrap, Easing::default()).unwrap();
        close(key.pose.pos.x, 4.0);
        // From -170 to 170 the short way is through 180.
        close(turned(key.pose).abs(), 175.0);
    }
    assert!(between(&track, 70, 0.5, wrap, Easing::default()).is_none(), "outside the loop");
    let alone = self::track(&[(10, 1.0, 0.0)]);
    assert!(between(&alone, 20, 0.5, wrap, Easing::default()).is_none(), "one key has nothing to mix with");
}

#[test]
fn the_ends_of_a_smooth_loop_mix_the_keys_beside_them() {
    for end in [0, 30] {
        let (scene, mut animation) = rig();
        (animation.start, animation.end) = (0, 30);
        (animation.looping, animation.smooth_loop) = (true, true);
        let bone = scene.live_bones(0)[0];
        for (frame, x) in [(0, 9.0), (10, 2.0), (20, 6.0), (30, 9.0)] {
            animation.set_key(bone, frame, pose(x, 0.0));
        }
        assert!(has_both_sides(&animation, &scene, bone, end));
        add(&mut animation, &scene, &[bone], end, 0.25);
        // A quarter of the way from frame 20 to frame 10, coming round.
        for frame in [0, 30] {
            close(animation.key_at(bone, frame).unwrap().pose.pos.x, 5.0);
        }
        // With only the two ends there's one key, and nothing to mix it with.
        for frame in [10, 20] {
            animation.remove_key(bone, frame);
        }
        assert!(!has_both_sides(&animation, &scene, bone, end));
    }
}

#[test]
fn a_strength_never_goes_past_its_ends() {
    let mut track = Track::default();
    track.set_key_full(0, pose(0.0, 0.0), 0.0, Easing::default());
    track.set_key_full(10, pose(4.0, 0.0), 1.0, Easing::default());
    let key = between(&track, 5, 1.5, None, Easing::default()).unwrap();
    assert_eq!(key.value, 1.0);
    close(key.pose.pos.x, 6.0);
}

#[test]
fn keys_only_the_bones_that_have_both_sides() {
    let (scene, mut animation) = rig();
    let bones = scene.live_bones(0);
    for (frame, x) in [(0, 0.0), (20, 2.0)] {
        animation.set_key(bones[0], frame, pose(x, 0.0));
    }
    animation.set_key(bones[1], 0, pose(1.0, 0.0));
    assert!(has_both_sides(&animation, &scene, bones[0], 5));
    assert!(!has_both_sides(&animation, &scene, bones[1], 5));
    let before = animation.clone();
    add(&mut animation, &scene, &bones, 5, 0.5);
    close(animation.key_at(bones[0], 5).unwrap().pose.pos.x, 1.0);
    assert_eq!(animation.tracks[&bones[1]], before.tracks[&bones[1]]);
    assert_eq!(animation.tracks.len(), 2);
}

#[test]
fn a_keys_type_is_saved_and_older_projects_have_plain_keys() {
    let mut track = track(&[(0, 0.0, 0.0), (10, 1.0, 0.0)]);
    track.keys[1].kind = KeyKind::Extreme;
    let saved = serde_json::to_value(&track).unwrap();
    assert!(saved["keys"][0].get("kind").is_none(), "a plain key doesn't write it");
    let loaded: Track = serde_json::from_value(saved).unwrap();
    assert_eq!([loaded.keys[0].kind, loaded.keys[1].kind], [KeyKind::Key, KeyKind::Extreme]);
    // Setting the pose again leaves what the key is for alone.
    track.set_key(10, pose(3.0, 0.0));
    assert_eq!(track.keys[1].kind, KeyKind::Extreme);
}

#[test]
fn holding_shows_each_pose_until_the_next_key() {
    let (mut scene, mut animation) = rig();
    for (frame, x) in [(10, 1.0), (20, 5.0), (30, 2.0)] {
        animation.set_key(1, frame, pose(x, 0.0));
    }
    let before = animation.clone();
    for (frame, x) in [(0.0, 1.0), (10.0, 1.0), (19.9, 1.0), (20.0, 5.0), (25.0, 5.0), (30.0, 2.0), (40.0, 2.0)] {
        animation.apply_held(&mut scene, frame);
        assert_eq!(scene.bones[1].pose.pos.x, x, "{frame}");
    }
    assert_eq!(animation, before, "the keys stay as they were");
    animation.apply(&mut scene, 15.0);
    let moving = scene.bones[1].pose.pos.x;
    assert!(moving > 1.5 && moving < 4.5);

    // Changing a key changes what's held.
    animation.set_key(1, 20, pose(9.0, 0.0));
    animation.apply_held(&mut scene, 22.0);
    assert_eq!(scene.bones[1].pose.pos.x, 9.0);

    // With Smooth Loop on, the last pose holds round to the first key.
    (animation.looping, animation.smooth_loop) = (true, true);
    animation.apply_held(&mut scene, 5.0);
    assert_eq!(scene.bones[1].pose.pos.x, 2.0);
}

#[test]
fn holding_works_one_channel_at_a_time() {
    let mut track = Track::default();
    let at = |x, y| Xf::new(Quat::IDENTITY, Vec3::new(x, y, 0.0));
    track.set_key_channels(0, at(1.0, 10.0), 1.0, Easing::default(), X | Y);
    track.set_key_channels(10, at(2.0, 0.0), 1.0, Easing::default(), X);
    track.set_key_channels(20, at(3.0, 30.0), 1.0, Easing::default(), X | Y);
    let shown = |frame: f32| track.held().sample_onto(frame, Smoothing::None, (Xf::IDENTITY, 1.0)).unwrap().0.pos;
    assert_eq!((shown(5.0).x, shown(5.0).y), (1.0, 10.0));
    assert_eq!((shown(15.0).x, shown(15.0).y), (2.0, 10.0));
    assert_eq!((shown(20.0).x, shown(20.0).y), (3.0, 30.0));
}
