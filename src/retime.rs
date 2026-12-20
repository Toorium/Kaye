//! Changing when keys happen: scaling them around a frame, and putting frames in or taking
//! them out.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::animation::{Animation, EaseDirection, Easing, FrameNumber, Handles, Key, KeyId, LAST_FRAME};
use crate::modifiers;
use crate::scene::{BoneId, RigId, Scene};

/// The frame each key that moved ended up on, by where it was.
pub type Moves = HashMap<KeyId, FrameNumber>;

/// The least and the most these keys can scale around a frame by, with none landing before
/// `lowest` or after the last frame there can be.
pub fn scale_limits(keys: &HashSet<KeyId>, around: FrameNumber, lowest: FrameNumber) -> (f32, f32) {
    let (before, after) = (lowest as f64 - around as f64, LAST_FRAME as f64 - around as f64);
    let (mut least, mut most) = (f64::NEG_INFINITY, f64::INFINITY);
    for (_, frame) in keys {
        let away = *frame as f64 - around as f64;
        if away != 0.0 {
            let (a, b) = (before / away, after / away);
            least = least.max(a.min(b));
            most = most.min(a.max(b));
        }
    }
    // Keys already past either end can stay where they are.
    (least.min(1.0) as f32, most.max(1.0) as f32)
}

/// A copy with these keys closer to a frame or further from it. Their handles stretch with
/// them, so it's the same motion, only faster or slower. A negative amount turns it round,
/// so it plays backwards. A key replaces any other already on the frame it lands on.
pub fn scaled(scene: &Scene, animation: &Animation, keys: &HashSet<KeyId>, around: FrameNumber, amount: f32) -> (Animation, Moves) {
    let mut out = animation.clone();
    let mut moves = Moves::new();
    let mut picked: BTreeMap<BoneId, BTreeSet<FrameNumber>> = BTreeMap::new();
    for (bone, frame) in keys {
        picked.entry(*bone).or_default().insert(*frame);
    }
    for (bone, frames) in picked {
        let Some(track) = out.tracks.get_mut(&bone) else { continue };
        let places: Vec<usize> = frames.iter().filter_map(|f| track.index(*f)).collect();
        let Some(last) = places.last().map(|i| track.keys[*i].easing) else { continue };
        let mut landed: BTreeMap<FrameNumber, (f64, Key)> = BTreeMap::new();
        for (nth, &place) in places.iter().enumerate() {
            let key = track.keys[place];
            let exact = around as f64 + (key.frame as f64 - around as f64) * amount as f64;
            let frame = exact.round() as FrameNumber;
            let mut key = Key { frame, ..key };
            for handles in key.handles.iter_mut().flatten() {
                *handles = stretched(*handles, amount);
            }
            if amount < 0.0 {
                // The motion into a key is the motion out of it when played backwards, and
                // how it eases is kept on the key it starts from.
                let into = if nth == 0 { last } else { backwards(track.keys[place - 1].easing) };
                key.easing = Easing { handle_type: key.easing.handle_type, ..into };
                // A lock holds from each key to the next, so what it was before this one is
                // what it is from here on.
                if let Some(before) = place.checked_sub(1).filter(|_| modifiers::is_lock_target(scene, bone)) {
                    (key.pose, key.value) = (track.keys[before].pose, track.keys[before].value);
                }
            }
            moves.insert((bone, track.keys[place].frame), frame);
            // Where several land on one frame, the one that was closest to it stays.
            let miss = (exact - frame as f64).abs();
            if landed.get(&frame).is_none_or(|(least, _)| miss < *least) {
                landed.insert(frame, (miss, key));
            }
        }
        // A lock's last key held from there on, so turned round, that's what comes first.
        let start = animation.range_of(scene.bones.get(bone).map_or(0, |b| b.rig)).0;
        let ahead = places.last().map(|i| track.keys[*i]).filter(|_| amount < 0.0 && modifiers::is_lock_target(scene, bone));
        for frame in frames {
            track.remove(frame);
        }
        for (_, key) in landed.into_values() {
            track.insert(key);
        }
        if let Some(key) = ahead.filter(|_| track.keys.first().is_some_and(|k| k.frame > start)) {
            track.insert(Key { frame: start, ..key });
        }
    }
    (out, moves)
}

fn stretched(handles: Handles, amount: f32) -> Handles {
    // With no length left, a handle has no direction either.
    let amount = if amount.abs() < 0.01 { 0.01f32.copysign(amount) } else { amount };
    let along = |handle: [f32; 2]| [handle[0] * amount, handle[1]];
    let (left, right) = (along(handles.left), along(handles.right));
    if amount < 0.0 { Handles { left: right, right: left, ..handles } } else { Handles { left, right, ..handles } }
}

fn backwards(easing: Easing) -> Easing {
    let [x1, y1, x2, y2] = easing.handles;
    let direction = match easing.direction {
        EaseDirection::In => EaseDirection::Out,
        EaseDirection::Out => EaseDirection::In,
        EaseDirection::InOut => EaseDirection::InOut,
    };
    Easing { direction, handles: [1.0 - x2, 1.0 - y2, 1.0 - x1, 1.0 - y1], ..easing }
}

/// Frames put in right after one, or with a negative count, the ones after it taken out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shift {
    pub after: FrameNumber,
    pub count: FrameNumber,
}

impl Shift {
    /// Where a frame goes, or `None` for one that's taken out.
    pub fn moved(self, frame: FrameNumber) -> Option<FrameNumber> {
        if frame <= self.after {
            Some(frame)
        } else if frame <= self.after - self.count.min(0) {
            None
        } else {
            Some(frame + self.count)
        }
    }

    /// Where a range goes. One ending right where frames are put in gets them too.
    fn moved_range(self, (start, end): (FrameNumber, FrameNumber)) -> (FrameNumber, FrameNumber) {
        let end = if end == self.after { end + self.count.max(0) } else { self.moved(end).unwrap_or(self.after) };
        let start = self.moved(start).unwrap_or(self.after);
        (start, end)
    }
}

/// How many frames can go in before something would land past the last frame there can be.
pub fn room_for_frames(scene: &Scene, animation: &Animation, rig: RigId) -> FrameNumber {
    let keys = animation.tracks.iter().filter(|(bone, _)| scene.bones[**bone].rig == rig).filter_map(|(_, t)| t.keys.last().map(|k| k.frame));
    let latest = keys.chain(animation.markers().iter().map(|m| m.frame)).fold(animation.end, FrameNumber::max);
    (LAST_FRAME - latest).max(1)
}

/// Puts frames into the animation a rig is playing, or takes them out: every key after that
/// comes later or earlier. If it's the animation showing, so do its markers and its end.
pub fn shift_frames(scene: &Scene, animation: &mut Animation, rig: RigId, shift: Shift) {
    for (bone, track) in &mut animation.tracks {
        if scene.bones[*bone].rig == rig && track.keys.last().is_some_and(|k| k.frame > shift.after) {
            let keys: Vec<Key> = track.keys.iter().filter_map(|k| shift.moved(k.frame).map(|frame| Key { frame, ..*k })).collect();
            track.keys = keys.into();
        }
    }
    animation.tracks.retain(|_, track| !track.keys.is_empty());
    if animation.shown.is_none_or(|clip| animation.clips[clip].rig != rig) {
        return;
    }
    let (start, end) = shift.moved_range((animation.start, animation.end));
    (animation.start, animation.end) = (start, end.max(start + 1));
    let preview = animation.preview().map(|range| shift.moved_range(range));
    animation.set_preview(preview);
    if let Some(markers) = animation.markers_mut() {
        markers.retain_mut(|marker| match shift.moved(marker.frame) {
            Some(frame) => {
                marker.frame = frame;
                true
            }
            None => false,
        });
    }
}
