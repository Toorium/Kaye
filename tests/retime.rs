//! Scaling keys around a frame, putting frames in and taking them out, and the preview range.

use std::collections::HashSet;
use std::path::Path;

use glam::{Quat, Vec3};
use kaye::animation::{Animation, EaseDirection, EaseStyle, Easing, Handles, KeyId, LAST_FRAME, Marker, Smoothing, Track};
use kaye::export;
use kaye::import::import_file;
use kaye::math::Xf;
use kaye::retime::{Shift, room_for_frames, scale_limits, scaled, shift_frames};
use kaye::scene::Scene;

fn rig() -> (Scene, Animation) {
    let mut scene = import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join("R6Rig.rbxm")).unwrap().scene;
    scene.evaluate();
    let mut animation = Animation { start: 0, end: 40, ..Animation::default() };
    animation.ensure_clips(&scene);
    animation.show_clip(0);
    (scene, animation)
}

fn at(x: f32) -> Xf {
    Xf::new(Quat::IDENTITY, Vec3::new(x, 0.0, 0.0))
}

fn frames(track: &Track) -> Vec<i32> {
    track.keys.iter().map(|k| k.frame).collect()
}

fn keys(list: &[KeyId]) -> HashSet<KeyId> {
    list.iter().copied().collect()
}

#[test]
fn scaling_keeps_the_motion_and_changes_how_long_it_takes() {
    let (scene, mut animation) = rig();
    for (frame, x) in [(10, 0.0), (20, 3.0), (40, 1.0)] {
        animation.set_key(1, frame, at(x));
    }
    let track = animation.tracks.get_mut(&1).unwrap();
    track.keys[0].handles[0] = Some(Handles { left: [-4.0, 0.0], right: [4.0, 2.0], aligned: false });
    track.keys[1].handles[0] = Some(Handles { left: [-5.0, -0.5], right: [7.0, 0.7], aligned: true });
    track.keys[2].handles[0] = Some(Handles { left: [-6.0, 1.0], right: [6.0, -1.0], aligned: true });
    let picked = keys(&[(1, 10), (1, 20), (1, 40)]);
    for amount in [2.0, 0.5] {
        let (fast, moves) = scaled(&scene, &animation, &picked, 10, amount);
        assert_eq!(moves[&(1, 20)], 10 + (10.0 * amount) as i32);
        for frame in 10..=40 {
            let was = animation.tracks[&1].sample(frame as f32).unwrap().pos.x;
            let now = fast.tracks[&1].sample(10.0 + (frame - 10) as f32 * amount).unwrap().pos.x;
            assert!((was - now).abs() < 1e-3, "{amount} on {frame}: {was} {now}");
        }
    }
    assert_eq!(scaled(&scene, &animation, &picked, 10, 1.0).0, animation);
}

#[test]
fn only_the_picked_keys_scale() {
    let (scene, mut animation) = rig();
    for frame in [0, 10, 20, 30] {
        animation.set_key(1, frame, at(frame as f32));
        animation.set_key(2, frame, at(frame as f32));
    }
    let (out, moves) = scaled(&scene, &animation, &keys(&[(1, 10), (1, 20)]), 0, 1.5);
    assert_eq!(frames(&out.tracks[&1]), vec![0, 15, 30]);
    // The one it landed on is replaced.
    assert_eq!(out.tracks[&1].keys[2].pose.pos.x, 20.0);
    assert_eq!(out.tracks[&2], animation.tracks[&2]);
    assert_eq!(moves.len(), 2);
}

#[test]
fn the_key_closest_to_a_frame_keeps_it() {
    let (scene, mut animation) = rig();
    for frame in [0, 1, 2, 3, 4] {
        animation.set_key(1, frame, at(frame as f32));
    }
    let all = keys(&[(1, 0), (1, 1), (1, 2), (1, 3), (1, 4)]);
    let (out, _) = scaled(&scene, &animation, &all, 0, 0.5);
    let kept: Vec<(i32, f32)> = out.tracks[&1].keys.iter().map(|k| (k.frame, k.pose.pos.x)).collect();
    assert_eq!(kept, vec![(0, 0.0), (1, 2.0), (2, 4.0)]);
    let (out, _) = scaled(&scene, &animation, &all, 0, 0.0);
    assert_eq!(frames(&out.tracks[&1]), vec![0]);
    assert_eq!(out.tracks[&1].keys[0].pose.pos.x, 0.0, "the key already there stays");
    assert!(out.tracks[&1].sample(0.0).unwrap().pos.x.is_finite());
}

#[test]
fn a_negative_amount_plays_it_backwards() {
    let (scene, mut animation) = rig();
    for (frame, x) in [(0, 0.0), (10, 3.0), (25, -2.0), (40, 1.0)] {
        animation.set_key(1, frame, at(x));
    }
    let track = animation.tracks.get_mut(&1).unwrap();
    track.keys[0].easing = Easing { style: EaseStyle::Cubic, direction: EaseDirection::In, ..Easing::default() };
    track.keys[1].easing = Easing { style: EaseStyle::Custom, handles: [0.1, 0.4, 0.6, 1.2], ..Easing::default() };
    track.keys[2].handles[0] = Some(Handles { left: [-3.0, 0.4], right: [5.0, -1.2], aligned: false });
    track.keys[3].handles[0] = Some(Handles { left: [-4.0, 0.8], right: [4.0, -0.8], aligned: true });
    let picked = keys(&[(1, 0), (1, 10), (1, 25), (1, 40)]);
    let (back, _) = scaled(&scene, &animation, &picked, 20, -1.0);
    assert_eq!(frames(&back.tracks[&1]), vec![0, 15, 30, 40]);
    for step in 0..=160 {
        let frame = step as f32 * 0.25;
        let (was, now) = (animation.tracks[&1].sample(40.0 - frame).unwrap().pos.x, back.tracks[&1].sample(frame).unwrap().pos.x);
        assert!((was - now).abs() < 2e-3, "on {frame}: {was} {now}");
    }
    let (again, _) = scaled(&scene, &back, &keys(&[(1, 0), (1, 15), (1, 30), (1, 40)]), 20, -1.0);
    for step in 0..=160 {
        let frame = step as f32 * 0.25;
        let (was, now) = (animation.tracks[&1].sample_with(frame, Smoothing::None).unwrap().pos.x, again.tracks[&1].sample(frame).unwrap().pos.x);
        assert!((was - now).abs() < 2e-3, "twice, on {frame}: {was} {now}");
    }
}

#[test]
fn scaling_stops_at_the_first_frame_and_the_last() {
    let picked = keys(&[(1, 10), (1, 30)]);
    let (least, most) = scale_limits(&picked, 20, 0);
    assert!((most - 2.0).abs() < 1e-5 && (least + 2.0).abs() < 1e-5, "{least} {most}");
    let (scene, mut animation) = rig();
    animation.set_key(1, 10, at(0.0));
    animation.set_key(1, 30, at(1.0));
    let (out, _) = scaled(&scene, &animation, &picked, 20, most);
    assert_eq!(frames(&out.tracks[&1]), vec![0, 40]);

    // With the playhead at the start there's no limit but the last frame.
    let (least, most) = scale_limits(&picked, 0, 0);
    assert!(least.abs() < 1e-6 && (most - LAST_FRAME as f32 / 30.0).abs() < 1.0);
    // A key left before zero can stay, and so can one right at the playhead.
    let (least, most) = scale_limits(&keys(&[(1, -8), (1, 0)]), 0, -8);
    assert!(most >= 1.0 && least <= 1.0);
    assert_eq!(scale_limits(&keys(&[(1, 5)]), 5, 0), (f32::NEG_INFINITY, f32::INFINITY));
}

#[test]
fn frames_go_in_after_the_playhead() {
    let (scene, mut animation) = rig();
    for frame in [0, 10, 20, 40] {
        animation.set_key(1, frame, at(frame as f32));
    }
    animation.set_key(3, 10, at(1.0));
    for (frame, name) in [(5, "Before"), (10, "On"), (30, "After")] {
        animation.add_marker(frame, name);
    }
    animation.set_preview(Some((10, 30)));
    let before = animation.clone();
    let put_in = Shift { after: 10, count: 7 };
    shift_frames(&scene, &mut animation, 0, put_in);
    assert_eq!(frames(&animation.tracks[&1]), vec![0, 10, 27, 47]);
    assert_eq!(frames(&animation.tracks[&3]), vec![10]);
    assert_eq!((animation.start, animation.end), (0, 47));
    assert_eq!(animation.markers().iter().map(|m| m.frame).collect::<Vec<_>>(), vec![5, 10, 37]);
    assert_eq!(animation.preview(), Some((10, 37)));
    assert_eq!(put_in.moved(20), Some(27));

    // Taking the same frames out puts everything back.
    shift_frames(&scene, &mut animation, 0, Shift { after: 10, count: -7 });
    assert_eq!(animation, before);
}

#[test]
fn frames_taken_out_take_their_keys_and_markers() {
    let (scene, mut animation) = rig();
    for frame in [0, 10, 14, 20, 40] {
        animation.set_key(1, frame, at(frame as f32));
    }
    animation.set_key(3, 12, at(1.0));
    animation.add_marker(15, "Gone");
    animation.add_marker(21, "Stays");
    shift_frames(&scene, &mut animation, 0, Shift { after: 10, count: -10 });
    assert_eq!(animation.tracks[&1].keys.iter().map(|k| (k.frame, k.pose.pos.x)).collect::<Vec<_>>(), vec![(0, 0.0), (10, 10.0), (30, 40.0)]);
    assert!(!animation.tracks.contains_key(&3), "a track with no keys left goes");
    assert_eq!(animation.markers(), [Marker { frame: 11, name: "Stays".into(), value: String::new() }]);
    assert_eq!(animation.end, 30);

    // More than there are: it ends at the playhead, one frame long at least.
    shift_frames(&scene, &mut animation, 0, Shift { after: 0, count: -500 });
    assert_eq!((animation.start, animation.end), (0, 1));
    assert_eq!(frames(&animation.tracks[&1]), vec![0]);
    assert!(export::keyframe_sequence(&scene, &animation, 0).is_ok());
}

#[test]
fn frames_at_the_very_end_make_it_longer() {
    let (scene, mut animation) = rig();
    animation.set_key(1, 40, at(1.0));
    shift_frames(&scene, &mut animation, 0, Shift { after: 40, count: 10 });
    assert_eq!((animation.start, animation.end), (0, 50));
    assert_eq!(frames(&animation.tracks[&1]), vec![40]);
    // Taking some out from there has nothing to take.
    shift_frames(&scene, &mut animation, 0, Shift { after: 50, count: -10 });
    assert_eq!(animation.end, 50);
    assert_eq!(room_for_frames(&scene, &animation, 0), LAST_FRAME - 50);
}

#[test]
fn another_rigs_keys_stay_where_they_are() {
    let (mut scene, _) = rig();
    let (second, _) = rig();
    scene.append(second);
    scene.evaluate();
    let mut animation = Animation { start: 0, end: 40, ..Animation::default() };
    animation.ensure_clips(&scene);
    animation.show_clip(0);
    let other = scene.rigs[1].bones[1];
    animation.set_key(1, 20, at(1.0));
    animation.set_key(other, 20, at(1.0));
    // The second rig's animation isn't the one showing, so the range isn't its own.
    shift_frames(&scene, &mut animation, 1, Shift { after: 10, count: 5 });
    assert_eq!((frames(&animation.tracks[&1]), frames(&animation.tracks[&other])), (vec![20], vec![25]));
    assert_eq!(animation.end, 40);
}

#[test]
fn a_preview_range_plays_round_and_round() {
    let (scene, mut animation) = rig();
    animation.fps = 30.0;
    animation.looping = false;
    assert_eq!(animation.played_range(), (0, 40));
    assert_eq!(animation.advance(39.5, 1.0 / 30.0), (40.0, false));
    animation.set_preview(Some((10, 20)));
    assert_eq!(animation.played_range(), (10, 20));
    assert_eq!(animation.advance(3.0, 1.0 / 30.0), (11.0, true));
    let (frame, playing) = animation.advance(19.5, 1.0 / 30.0);
    assert!(playing && (frame - 10.5).abs() < 1e-4);
    assert_eq!((animation.start, animation.end), (0, 40), "it still exports whole");
    let saved = serde_json::to_string(&animation).unwrap();
    assert_eq!(serde_json::from_str::<Animation>(&saved).unwrap().preview(), Some((10, 20)));
    let sequence = export::keyframe_sequence(&scene, &{ let mut a = animation.clone(); a.set_key(1, 0, at(0.0)); a }, 0);
    assert!(sequence.is_ok());

    animation.set_preview(Some((12, 12)));
    assert_eq!(animation.preview(), None);
    assert!(!serde_json::to_string(&animation).unwrap().contains("preview"));
}
