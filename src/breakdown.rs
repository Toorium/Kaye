//! Poses in between. A breakdown is a mix of the key before a frame and the one after it, by
//! any amount and whatever the easing there does. Going on past either of them makes an
//! anticipation or an overshoot.

use crate::animation::{Animation, CHANNELS, EaseStyle, Easing, FrameNumber, Key, KeyKind, Track, VALUE_CHANNEL, Wrap, pose_from_channels};
use crate::modifiers;
use crate::scene::{BoneId, Scene};

/// A key for `frame` that's `amount` of the way from the key before it to the one after. It
/// sets the channels that have a key on both sides, and with none of those there's nothing to
/// mix. Where the curves wrap round a loop, the first key comes after the last.
///
/// A key already on the frame is what this would replace, so it only lends its easing and
/// any channel that isn't mixed. A new one takes `fresh`, or a plain easing from the key
/// before it, so poses that hold or go straight still do.
pub fn between(track: &Track, frame: FrameNumber, amount: f32, wrap: Option<Wrap>, fresh: Easing) -> Option<Key> {
    let keys = &track.keys;
    let sides = sides(track, frame, wrap);
    let mixed = sides.map(both);
    if mixed.iter().all(Option::is_none) {
        return None;
    }
    let here = keys.partition_point(|k| k.frame < frame);
    let there = track.key_at(frame);
    let values = track.key_channels();
    let mut channels = there.map_or(0, |k| k.channels);
    let out: [f32; CHANNELS] = std::array::from_fn(|c| {
        let Some((a, b)) = mixed[c] else {
            let nearest = there.map(|_| here).or(sides[c].0).or(sides[c].1).unwrap_or(0);
            return values[nearest][c];
        };
        channels |= 1 << c;
        let (from, mut to) = (values[a][c], values[b][c]);
        // Round the loop, angles still go the short way.
        if b < a && (3..VALUE_CHANNEL).contains(&c) {
            to += ((from - to) / 360.0).round() * 360.0;
        }
        // The value is a switch or a strength, which has nothing past its ends.
        from + (to - from) * if c == VALUE_CHANNEL { amount.clamp(0.0, 1.0) } else { amount }
    });
    let mut pose = pose_from_channels(&out);
    // Two whole rotations turn from one to the other, not each axis by itself.
    if let [Some((a, b)), y, z] = mixed[3..VALUE_CHANNEL] {
        if y == Some((a, b)) && z == y {
            pose.rot = keys[a].pose.rot.slerp(keys[b].pose.rot, amount).normalize();
        }
    }
    let plain = |style| matches!(style, EaseStyle::Bezier | EaseStyle::Linear | EaseStyle::Constant);
    let easing = match there.or(here.checked_sub(1).map(|i| &keys[i]).filter(|k| plain(k.easing.style))) {
        Some(key) => key.easing,
        None => fresh,
    };
    Some(Key { frame, pose, value: out[VALUE_CHANNEL], easing, handles: there.map_or([None; CHANNELS], |k| k.handles), channels, kind: KeyKind::Breakdown })
}

/// The nearest keys before and after a frame that set a channel, by their places in the track.
type Sides = (Option<usize>, Option<usize>);

fn sides(track: &Track, frame: FrameNumber, wrap: Option<Wrap>) -> [Sides; CHANNELS] {
    let keys = &track.keys;
    let here = keys.partition_point(|k| k.frame < frame);
    let next = keys.partition_point(|k| k.frame <= frame);
    let wrap = wrap.filter(|w| (w.start..=w.end).contains(&frame));
    // The loop's two ends are the same moment, so for a frame on one, a key on the other isn't
    // on either side of it.
    let inside = |i: &usize| wrap.is_some_and(|w| (w.start..=w.end).contains(&keys[*i].frame) && (keys[*i].frame - frame).abs() != w.end - w.start);
    std::array::from_fn(|c| {
        let sets = |i: &usize| keys[*i].sets(c);
        let before = (0..here).rev().find(sets).or_else(|| (next..keys.len()).rev().filter(inside).find(sets));
        let after = (next..keys.len()).find(sets).or_else(|| (0..here).filter(inside).find(sets));
        (before, after)
    })
}

/// Two different keys to mix, which one key on its own round a loop isn't.
fn both((before, after): Sides) -> Option<(usize, usize)> {
    before.zip(after).filter(|(a, b)| a != b)
}

/// Whether this bone has anything to mix on a frame. A Foot Lock is closed or it's open, with
/// nothing in between.
pub fn has_both_sides(animation: &Animation, scene: &Scene, bone: BoneId, frame: FrameNumber) -> bool {
    let wrap = animation.wrap_of(scene.bones[bone].rig);
    !modifiers::is_lock_target(scene, bone)
        && animation.tracks.get(&bone).is_some_and(|track| sides(track, frame, wrap).into_iter().any(|s| both(s).is_some()))
}

/// Keys a breakdown on `frame` for each of these bones that has something to mix there.
pub fn add(animation: &mut Animation, scene: &Scene, bones: &[BoneId], frame: FrameNumber, amount: f32) {
    for bone in bones {
        let rig = scene.bones[*bone].rig;
        let (wrap, fresh) = (animation.wrap_of(rig), animation.default_easing);
        let Some(track) = animation.tracks.get_mut(bone) else {
            continue;
        };
        if let Some(key) = between(track, frame, amount, wrap, fresh) {
            track.insert(key);
            animation.close_loop(rig, *bone, frame, key.channels);
        }
    }
}
