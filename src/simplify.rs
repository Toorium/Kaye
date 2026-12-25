//! Clean Up Keys: the same motion from fewer keys. The keys that matter most stay, and the
//! curves between them are drawn again to follow the ones that go, so nothing strays further
//! than it's allowed to.

use std::collections::{BTreeMap, BTreeSet};

use glam::{Quat, Vec3};

use crate::animation::{Animation, CHANNELS, Curves, EaseStyle, Easing, FrameNumber, Handles, Key, KeyId, Smoothing, Track, VALUE_CHANNEL, Wrap, angles_near, pose_from_channels};
use crate::math::Xf;
use crate::scene::{BoneId, BoneKind, Scene};

type Channels = [f32; CHANNELS];

/// How far the motion may stray when nothing else is asked for, in studs.
pub const ALLOWED: f32 = 0.02;
/// How many times a frame the motion is looked at.
const LOOKS: i32 = 2;
/// How far to either side of a key its slope is read from, in frames.
const BESIDE: f32 = 0.05;
/// What a fitted slope is worth staying near the one the motion had there.
const LIGHTLY: f64 = 1e-3;
/// The same next to a stretch that keeps its own curve, so the two run on smoothly.
const FIRMLY: f64 = 1e6;
/// How many keys to either side to look at when seeing whether one can go.
const AROUND: usize = 4;
/// Cameras look at things about this far off, in studs, so a small turn moves them this much.
const CAMERA_REACH: f32 = 20.0;

/// The keys to clean up, looked at once so the slider can try amounts quickly.
pub struct CleanUp {
    bones: Vec<Messy>,
    /// How many keys there are to clean up.
    pub keys: usize,
}

struct Messy {
    bone: BoneId,
    track: Track,
    /// The keys that have to stay.
    fixed: Vec<bool>,
    /// How many of its keys were picked.
    picked: usize,
    /// How far a turn of one radian moves the end of the limb, in studs.
    reach: f32,
    /// What a change of 1 in the bone's extra number counts as, in studs.
    value_reach: f32,
    /// Every channel at every look, from the first key to the last.
    motion: Vec<Channels>,
    /// The same just before and just after each key.
    beside: Vec<[Channels; 2]>,
    /// The handles each key has, for the stretches that stay as they are.
    handles: Vec<[([f32; 2], [f32; 2]); CHANNELS]>,
    /// The channels any key sets.
    sets: u8,
    joined: bool,
}

/// The slopes either side of a kept key. A side that keeps its own curve has none.
#[derive(Clone, Copy, Default)]
struct Slopes {
    left: Option<Channels>,
    right: Option<Channels>,
}

/// How far the end of a limb is from its joint, with everything hanging from it.
pub(crate) fn reach(scene: &Scene, rest: &[Xf], bone: BoneId) -> f32 {
    if scene.bones[bone].kind == BoneKind::Camera {
        return CAMERA_REACH;
    }
    let from = rest[bone].pos;
    let mut furthest = 1.0f32;
    let mut next = vec![bone];
    while let Some(at) = next.pop() {
        let b = &scene.bones[at];
        furthest = furthest.max(from.distance(rest[at].pos)).max(from.distance(rest[at].point(b.tail_local)));
        next.extend(b.children.iter().filter(|c| !scene.bones[**c].removed));
    }
    furthest
}

/// Rotation channels wound the way `near` is, so a curve through both goes the short way.
fn wound(channels: &Channels, near: &Channels) -> Channels {
    let rot = pose_from_channels(channels).rot;
    let turned = angles_near(rot, [near[3], near[4], near[5]]);
    std::array::from_fn(|c| if (3..VALUE_CHANNEL).contains(&c) { turned[c - 3] } else { channels[c] })
}

/// Whether two ways of writing a rotation are the two different sets of angles it has, which
/// turn about Y in opposite directions.
fn flipped(a: &Channels, b: &Channels) -> bool {
    let apart = (a[3] - b[3]).rem_euclid(360.0);
    (90.0..270.0).contains(&apart)
}

impl CleanUp {
    /// Takes in these keys and what they play like. `None` when there's nothing to thin out.
    pub fn new(scene: &Scene, animation: &Animation, keys: &[KeyId]) -> Option<Self> {
        let mut picked: BTreeMap<BoneId, BTreeSet<FrameNumber>> = BTreeMap::new();
        for (bone, frame) in keys {
            picked.entry(*bone).or_default().insert(*frame);
        }
        let mut resting = scene.clone();
        resting.modifiers.clear();
        resting.bones.iter_mut().for_each(|b| b.pose = Xf::IDENTITY);
        resting.evaluate();
        let rest: Vec<Xf> = resting.bones.iter().map(|b| b.frame).collect();
        let bones: Vec<Messy> = picked
            .into_iter()
            .filter_map(|(bone, frames)| {
                let track = animation.tracks.get(&bone)?;
                let wrap = animation.wrap_of(scene.bones[bone].rig);
                Messy::new(bone, track, &frames, reach(scene, &rest, bone), animation.smoothing, wrap)
            })
            .collect();
        let keys = bones.iter().map(|b| b.picked).sum();
        bones.iter().any(|b| b.fixed.iter().any(|f| !f)).then_some(Self { bones, keys })
    }

    /// Puts as few keys in `animation` as follow the motion to within `allowed` studs, and
    /// returns how many of the ones picked are left.
    pub fn apply(&self, animation: &mut Animation, allowed: f32) -> usize {
        let mut left = 0;
        for messy in &self.bones {
            let track = messy.thinned(allowed);
            left += messy.picked - (messy.track.keys.len() - track.keys.len());
            animation.tracks.insert(messy.bone, track);
        }
        left
    }
}

impl Messy {
    fn new(bone: BoneId, track: &Track, picked: &BTreeSet<FrameNumber>, reach: f32, smoothing: Smoothing, wrap: Option<Wrap>) -> Option<Self> {
        let keys = &track.keys;
        let (first, last) = (keys.first()?.frame, keys.last()?.frame);
        let curves: Curves = track.curves_looped(smoothing, wrap);
        let look = |frame: f32| curves.at(frame).unwrap_or_default();
        let mut motion: Vec<Channels> = Vec::with_capacity(((last - first) * LOOKS + 1) as usize);
        for step in 0..=(last - first) * LOOKS {
            let now = look(first as f32 + step as f32 / LOOKS as f32);
            motion.push(motion.last().map_or(now, |near| wound(&now, near)));
        }
        let points = curves.points();
        let handles = (0..keys.len()).map(|i| std::array::from_fn(|c| (points[c][i].left, points[c][i].right))).collect();
        let mut fixed: Vec<bool> = keys.iter().map(|k| !picked.contains(&k.frame)).collect();
        let end = keys.len() - 1;
        (fixed[0], fixed[end]) = (true, true);
        for i in 0..end {
            // A hold, a bounce and the like are their own thing, from one key to the next.
            if !matches!(keys[i].easing.style, EaseStyle::Bezier | EaseStyle::Linear) {
                (fixed[i], fixed[i + 1]) = (true, true);
            }
        }
        let largest = keys.iter().map(|k| k.value.abs()).fold(1.0, f32::max);
        Some(Self {
            bone,
            track: track.clone(),
            fixed,
            picked: keys.iter().filter(|k| picked.contains(&k.frame)).count(),
            reach,
            value_reach: 1.0 / largest,
            motion,
            beside: keys.iter().map(|k| [look(k.frame as f32 - BESIDE), look(k.frame as f32 + BESIDE)]).collect(),
            handles,
            sets: keys.iter().fold(0, |all, k| all | k.channels),
            joined: wrap.is_some_and(|w| w.start == first && w.end == last),
        })
    }

    fn look_of(&self, key: usize) -> usize {
        ((self.track.keys[key].frame - self.track.keys[0].frame) * LOOKS) as usize
    }

    /// How far apart two moments are, as the furthest anything on the limb is off.
    fn apart(&self, a: &Channels, b: &Channels) -> f32 {
        let (one, two): (Xf, Xf) = (pose_from_channels(a), pose_from_channels(b));
        let turned = turn_between(one.rot, two.rot) * self.reach;
        one.pos.distance(two.pos).max(turned).max((a[VALUE_CHANNEL] - b[VALUE_CHANNEL]).abs() * self.value_reach)
    }

    fn thinned(&self, allowed: f32) -> Track {
        let count = self.track.keys.len();
        let mut kept: Vec<usize> = (0..count).filter(|i| self.fixed[*i]).collect();
        // Something that never moves only needs the one.
        if kept == [0, count - 1] && self.motion.iter().all(|m| self.apart(m, &self.motion[0]) <= allowed) {
            return Track { keys: vec![self.track.keys[0]].into() };
        }
        self.fill_in(&mut kept, allowed);
        self.thin_out(&mut kept, allowed);
        let (channels, slopes) = self.fill_in(&mut kept, allowed);
        if kept.len() == count { self.track.clone() } else { self.drawn(&kept, &channels, &slopes) }
    }

    /// Adds keys where the curves stray, until none do.
    fn fill_in(&self, kept: &mut Vec<usize>, allowed: f32) -> (Vec<Channels>, Vec<Slopes>) {
        loop {
            let (channels, slopes, splits) = self.fit(kept, allowed);
            if splits.is_empty() {
                return (channels, slopes);
            }
            kept.extend(splits);
            kept.sort_unstable();
        }
    }

    /// Takes out every key the ones around it can do without. A key only matters to the few
    /// spans next to it, so that's all it looks at.
    fn thin_out(&self, kept: &mut Vec<usize>, allowed: f32) {
        let mut at = 1;
        while at + 1 < kept.len() {
            let (from, to) = (at.saturating_sub(AROUND), (at + AROUND).min(kept.len() - 1));
            let without: Vec<usize> = (from..=to).filter(|i| *i != at).map(|i| kept[i]).collect();
            if !self.fixed[kept[at]] && self.fit(&without, allowed).2.is_empty() {
                kept.remove(at);
            } else {
                at += 1;
            }
        }
    }

    /// The smoothest curves through these keys that follow the motion best, and the keys to add
    /// where that isn't close enough.
    fn fit(&self, kept: &[usize], allowed: f32) -> (Vec<Channels>, Vec<Slopes>, Vec<usize>) {
        // Each rotation is written close to the one before, as the track itself will have it.
        let mut channels: Vec<Channels> = Vec::with_capacity(kept.len());
        for key in kept {
            let near = channels.last().copied().unwrap_or_default();
            channels.push(wound(&self.motion[self.look_of(*key)], &near));
        }
        let mut slopes = vec![Slopes::default(); kept.len()];
        let mut splits = Vec::new();
        let whole = |span: usize| kept[span + 1] == kept[span] + 1;
        let mut span = 0;
        while span + 1 < kept.len() {
            if whole(span) {
                span += 1;
                continue;
            }
            let first = span;
            while span + 1 < kept.len() && !whole(span) {
                span += 1;
            }
            self.fit_run(kept, first..span, &channels, &mut slopes);
            for at in first..span {
                splits.extend(self.worst(kept, at, &channels, &slopes, allowed));
            }
        }
        (channels, slopes, splits)
    }

    /// The motion between two kept keys, wound on from the first of them.
    fn between(&self, kept: &[usize], span: usize, from: &Channels) -> Vec<Channels> {
        let mut near = *from;
        let looks = self.look_of(kept[span])..=self.look_of(kept[span + 1]);
        looks
            .map(|look| {
                near = wound(&self.motion[look], &near);
                near
            })
            .collect()
    }

    /// One smooth curve through a run of kept keys, by least squares on every channel.
    fn fit_run(&self, kept: &[usize], spans: std::ops::Range<usize>, channels: &[Channels], slopes: &mut [Slopes]) {
        let count = spans.len() + 1;
        let motions: Vec<Vec<Channels>> = spans.clone().map(|s| self.between(kept, s, &channels[s])).collect();
        let slope_beside = |at: usize, side: usize| -> Channels {
            let (key, sign) = (kept[at], if side == 0 { -1.0 } else { 1.0 });
            let near = wound(&self.beside[key][side], &channels[at]);
            std::array::from_fn(|c| (near[c] - channels[at][c]) * sign / BESIDE)
        };
        let (first, last) = (spans.start, spans.end);
        // Whether a run goes on into a stretch with a curve of its own.
        let curves_on = |at: usize, before: usize| at > 0 && at + 1 < kept.len() && self.track.keys[kept[at] - before].easing.style == EaseStyle::Bezier;
        let mut solved: Vec<Channels> = vec![[0.0; CHANNELS]; count];
        let wanted: Vec<(Channels, f64)> = (first..=last)
            .map(|at| {
                let (before, after) = (slope_beside(at, 0), slope_beside(at, 1));
                if at == first && curves_on(at, 1) {
                    (before, FIRMLY)
                } else if at == last && curves_on(at, 0) {
                    (after, FIRMLY)
                } else {
                    let own = if at == first { after } else if at == last { before } else { std::array::from_fn(|c| (before[c] + after[c]) * 0.5) };
                    (own, LIGHTLY)
                }
            })
            .collect();
        for c in (0..CHANNELS).filter(|c| self.sets & 1 << c != 0) {
            let (mut middle, mut beside, mut right) = (vec![0.0f64; count], vec![0.0f64; count], vec![0.0f64; count]);
            for (j, motion) in motions.iter().enumerate() {
                let steps = motion.len() - 1;
                let gap = steps as f64 / LOOKS as f64;
                let (from, to) = (channels[first + j][c] as f64, channels[first + j + 1][c] as f64);
                for (step, now) in motion.iter().enumerate().take(steps).skip(1) {
                    let [h00, h10, h01, h11] = hermite(step as f64 / steps as f64);
                    let (a, b) = (h10 * gap, h11 * gap);
                    let off = now[c] as f64 - h00 * from - h01 * to;
                    middle[j] += a * a;
                    middle[j + 1] += b * b;
                    beside[j] += a * b;
                    right[j] += a * off;
                    right[j + 1] += b * off;
                }
                for at in [j, j + 1] {
                    let weight = wanted[at].1 * gap * gap;
                    middle[at] += weight;
                    right[at] += weight * wanted[at].0[c] as f64;
                }
            }
            // The Thomas algorithm, since each slope only meets the ones next to it.
            for j in 1..count {
                let share = beside[j - 1] / middle[j - 1];
                middle[j] -= share * beside[j - 1];
                right[j] -= share * right[j - 1];
            }
            for j in (0..count).rev() {
                let next = if j + 1 < count { beside[j] * solved[j + 1][c] as f64 } else { 0.0 };
                solved[j][c] = ((right[j] - next) / middle[j]) as f32;
            }
        }
        for (j, slope) in solved.into_iter().enumerate() {
            if j > 0 {
                slopes[first + j].left = Some(slope);
            }
            if j + 1 < count {
                slopes[first + j].right = Some(slope);
            }
        }
    }

    /// The key to put back between two kept ones, when the curve there strays too far.
    fn worst(&self, kept: &[usize], span: usize, channels: &[Channels], slopes: &[Slopes], allowed: f32) -> Option<usize> {
        let motion = self.between(kept, span, &channels[span]);
        let steps = motion.len() - 1;
        let gap = steps as f32 / LOOKS as f32;
        let (from, to) = (&channels[span], &channels[span + 1]);
        let (out, into) = (slopes[span].right?, slopes[span + 1].left?);
        // Wound differently, the curve would go the long way round.
        let astray = (0..CHANNELS).any(|c| (motion[steps][c] - to[c]).abs() > 1.0 && (3..VALUE_CHANNEL).contains(&c));
        let mut furthest = (if astray { f32::INFINITY } else { allowed }, astray.then_some(steps / 2));
        if !astray {
            for (step, now) in motion.iter().enumerate().take(steps).skip(1) {
                let h = hermite(step as f64 / steps as f64).map(|h| h as f32);
                let drawn: Channels = std::array::from_fn(|c| if self.sets & 1 << c == 0 { now[c] } else { h[0] * from[c] + h[1] * gap * out[c] + h[2] * to[c] + h[3] * gap * into[c] });
                let off = self.apart(now, &drawn);
                if off > furthest.0 {
                    furthest = (off, Some(step));
                }
            }
        }
        let look = self.look_of(kept[span]) + furthest.1?;
        (kept[span] + 1..kept[span + 1]).min_by_key(|key| self.look_of(*key).abs_diff(look))
    }

    fn drawn(&self, kept: &[usize], channels: &[Channels], slopes: &[Slopes]) -> Track {
        let old = self.track.key_channels();
        let gap = |a: usize, b: usize| (self.track.keys[kept[b]].frame - self.track.keys[kept[a]].frame) as f32;
        let mut keys: Vec<Key> = Vec::with_capacity(kept.len());
        for (at, &index) in kept.iter().enumerate() {
            let (mut key, slope) = (self.track.keys[index], slopes[at]);
            if slope.left.is_none() && slope.right.is_none() {
                keys.push(key);
                continue;
            }
            if key.channels != self.sets {
                // It takes on what the ones beside it set, where the curves already have it.
                let pose = pose_from_channels(&channels[at]);
                (key.pose, key.value, key.channels) = (pose, channels[at][VALUE_CHANNEL], self.sets);
            }
            if slope.right.is_some() {
                key.easing = Easing { style: EaseStyle::Bezier, ..key.easing };
            }
            let over = flipped(&old[index], &channels[at]);
            for c in (0..CHANNELS).filter(|c| self.sets & 1 << c != 0) {
                let own = |handle: [f32; 2]| if over && c == 4 { [handle[0], -handle[1]] } else { handle };
                let (left, right) = self.handles[index][c];
                let third = |slope: Channels, run: f32| [run, slope[c] * run];
                let left = slope.left.map_or_else(|| own(left), |s| third(s, -gap(at - 1, at) / 3.0));
                let right = slope.right.map_or_else(|| own(right), |s| third(s, gap(at, at + 1) / 3.0));
                let smooth = (left[1] / left[0] - right[1] / right[0]).abs() < 1e-3 + (right[1] / right[0]).abs() * 1e-3;
                key.handles[c] = Some(Handles { left, right, aligned: smooth || (slope.left.is_some() && slope.right.is_some()) });
            }
            keys.push(key);
        }
        if self.joined {
            self.join_ends(&mut keys);
        }
        Track { keys: keys.into() }
    }

    /// The two ends of a loop are one key, which leaves by the first and arrives by the last.
    fn join_ends(&self, keys: &mut [Key]) {
        let end = keys.len() - 1;
        let last = self.handles.len() - 1;
        for c in 0..CHANNELS {
            let (first, final_one) = (keys[0].handles[c], keys[end].handles[c]);
            if first.is_none() && final_one.is_none() {
                continue;
            }
            let right = first.map_or(self.handles[0][c].1, |h| h.right);
            let left = final_one.map_or(self.handles[last][c].0, |h| h.left);
            let both = Some(Handles { left, right, aligned: (left[1] / left[0] - right[1] / right[0]).abs() < 1e-3 });
            (keys[0].handles[c], keys[end].handles[c]) = (both, both);
        }
    }
}

/// A cubic's four parts: how much each end's value and slope count `t` of the way along.
fn hermite(t: f64) -> [f64; 4] {
    let (square, cube) = (t * t, t * t * t);
    [2.0 * cube - 3.0 * square + 1.0, cube - 2.0 * square + t, 3.0 * square - 2.0 * cube, cube - square]
}

/// The angle between two rotations, which stays exact for tiny ones.
fn turn_between(a: Quat, b: Quat) -> f32 {
    let apart = a.conjugate() * b;
    2.0 * Vec3::new(apart.x, apart.y, apart.z).length().atan2(apart.w.abs())
}
