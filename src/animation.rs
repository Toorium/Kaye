//! Keyframes, tracks and easing. Like the rig logic, this has no interface code,
//! so tests and future plugins can use it directly.
//!
//! A key stores a bone's `Transform` at a frame. Its easing shapes the motion from
//! that key to the next one, which matches how Roblox stores easing on a `Pose`.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::f32::consts::{FRAC_PI_2, PI};
use std::ops::{Deref, DerefMut, Range};
use std::sync::{Arc, Mutex, OnceLock};

use glam::{EulerRot, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::math::Xf;
use crate::modifiers::{self, ModifierKind, Setup};
use crate::shake::{Clock, Turn};
use crate::scene::{BoneId, BoneKind, RigId, Scene};

pub type FrameNumber = i32;

/// How far from zero a range can run. Frame numbers past it would overflow on the way out.
pub const LAST_FRAME: FrameNumber = 1_000_000;

pub type KeyId = (BoneId, FrameNumber);

/// What the Graph tab draws and edits: position in studs, rotation in degrees, and
/// the bone's extra number.
pub const CHANNELS: usize = 7;
pub const VALUE_CHANNEL: usize = 6;
pub const CHANNEL_NAMES: [&str; 6] = ["Position X", "Position Y", "Position Z", "Rotation X", "Rotation Y", "Rotation Z"];

/// Rotation keys further apart than this would land on the shorter way around.
const MAX_TURN: f32 = 179.0;
/// What a rig's first animation is called, and any new one.
const DEFAULT_CLIP_NAME: &str = "Animation";
/// How close together keys are, in frames, for a bone to count as keyed all the way along.
const DENSE_KEYS: FrameNumber = 2;
/// How long a limb with keys that close together takes to get back to them, in seconds.
const SETTLE: f32 = 0.2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EaseStyle {
    /// Blender's default: curves that smooth through neighboring keys.
    Bezier,
    /// A hand-drawn curve for one span, edited on the Graph tab.
    Custom,
    Linear,
    Constant,
    Sine,
    Quad,
    Cubic,
    Quart,
    Quint,
    Expo,
    Circ,
    Back,
    Elastic,
    Bounce,
}

impl EaseStyle {
    pub const ALL: [EaseStyle; 14] = [
        EaseStyle::Bezier,
        EaseStyle::Custom,
        EaseStyle::Linear,
        EaseStyle::Constant,
        EaseStyle::Sine,
        EaseStyle::Quad,
        EaseStyle::Cubic,
        EaseStyle::Quart,
        EaseStyle::Quint,
        EaseStyle::Expo,
        EaseStyle::Circ,
        EaseStyle::Back,
        EaseStyle::Elastic,
        EaseStyle::Bounce,
    ];

    pub fn label(self) -> &'static str {
        match self {
            EaseStyle::Bezier => "Bezier",
            EaseStyle::Custom => "Custom Curve",
            EaseStyle::Linear => "Linear",
            EaseStyle::Constant => "Constant",
            EaseStyle::Sine => "Sine",
            EaseStyle::Quad => "Quad",
            EaseStyle::Cubic => "Cubic",
            EaseStyle::Quart => "Quart",
            EaseStyle::Quint => "Quint",
            EaseStyle::Expo => "Expo",
            EaseStyle::Circ => "Circ",
            EaseStyle::Back => "Back",
            EaseStyle::Elastic => "Elastic",
            EaseStyle::Bounce => "Bounce",
        }
    }

    pub fn has_direction(self) -> bool {
        !matches!(self, EaseStyle::Bezier | EaseStyle::Custom | EaseStyle::Linear | EaseStyle::Constant)
    }
}

/// How a Bezier key's handles are worked out, named as in Blender.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HandleType {
    /// Smooth through neighbors, but never overshoot. Blender's default.
    AutoClamped,
    /// Smooth through neighbors, even if that means overshooting.
    Auto,
    /// Aim straight at the neighboring keys, making a sharp corner.
    Vector,
}

impl HandleType {
    pub const ALL: [HandleType; 3] = [HandleType::AutoClamped, HandleType::Auto, HandleType::Vector];

    pub fn label(self) -> &'static str {
        match self {
            HandleType::AutoClamped => "Auto Clamped",
            HandleType::Auto => "Auto",
            HandleType::Vector => "Vector",
        }
    }
}

/// Blender's Auto Smoothing setting for automatic handles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Smoothing {
    /// Each key only looks at its two neighbors.
    #[default]
    None,
    /// Keys solve together so acceleration stays continuous through them.
    Continuous,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EaseDirection {
    In,
    Out,
    InOut,
}

impl EaseDirection {
    pub const ALL: [EaseDirection; 3] = [EaseDirection::In, EaseDirection::Out, EaseDirection::InOut];

    pub fn label(self) -> &'static str {
        match self {
            EaseDirection::In => "In",
            EaseDirection::Out => "Out",
            EaseDirection::InOut => "In Out",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Easing {
    pub style: EaseStyle,
    pub direction: EaseDirection,
    /// Custom Curve control points as x1, y1, x2, y2, from (0,0) to (1,1).
    pub handles: [f32; 4],
    pub handle_type: HandleType,
}

impl Default for Easing {
    /// Bezier with auto-clamped handles is Kaye's default, as in Blender.
    fn default() -> Self {
        Self {
            style: EaseStyle::Bezier,
            direction: EaseDirection::InOut,
            handles: [0.42, 0.0, 0.58, 1.0],
            handle_type: HandleType::AutoClamped,
        }
    }
}

impl Easing {
    /// Maps progress between two keys, from 0 to 1, to how far the pose has moved.
    /// Back and Elastic deliberately leave the 0 to 1 range to overshoot.
    pub fn apply(&self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self.style {
            // A lone span, drawn as the flat-ended curve auto handles give it.
            EaseStyle::Bezier => bezier([AUTO_HANDLE, 0.0, 1.0 - AUTO_HANDLE, 1.0], t),
            EaseStyle::Custom => bezier(self.handles, t),
            EaseStyle::Linear => t,
            EaseStyle::Constant => {
                if t >= 1.0 {
                    1.0
                } else {
                    0.0
                }
            }
            style => match self.direction {
                EaseDirection::In => ease_in(style, t),
                EaseDirection::Out => 1.0 - ease_in(style, 1.0 - t),
                EaseDirection::InOut if t < 0.5 => ease_in(style, t * 2.0) * 0.5,
                EaseDirection::InOut => 1.0 - ease_in(style, (1.0 - t) * 2.0) * 0.5,
            },
        }
    }
}

fn ease_in(style: EaseStyle, t: f32) -> f32 {
    match style {
        EaseStyle::Sine => 1.0 - (t * FRAC_PI_2).cos(),
        EaseStyle::Quad => t * t,
        EaseStyle::Cubic => t.powi(3),
        EaseStyle::Quart => t.powi(4),
        EaseStyle::Quint => t.powi(5),
        EaseStyle::Expo => {
            if t <= 0.0 {
                0.0
            } else {
                2f32.powf(10.0 * t - 10.0)
            }
        }
        EaseStyle::Circ => 1.0 - (1.0 - t * t).max(0.0).sqrt(),
        EaseStyle::Back => 2.70158 * t.powi(3) - 1.70158 * t * t,
        EaseStyle::Elastic => {
            if t <= 0.0 {
                0.0
            } else if t >= 1.0 {
                1.0
            } else {
                -(2f32.powf(10.0 * t - 10.0)) * ((10.0 * t - 10.75) * (2.0 * PI / 3.0)).sin()
            }
        }
        EaseStyle::Bounce => 1.0 - bounce_out(1.0 - t),
        EaseStyle::Bezier | EaseStyle::Custom | EaseStyle::Linear | EaseStyle::Constant => t,
    }
}

fn bounce_out(t: f32) -> f32 {
    const N: f32 = 7.5625;
    const D: f32 = 2.75;
    if t < 1.0 / D {
        N * t * t
    } else if t < 2.0 / D {
        let t = t - 1.5 / D;
        N * t * t + 0.75
    } else if t < 2.5 / D {
        let t = t - 2.25 / D;
        N * t * t + 0.9375
    } else {
        let t = t - 2.625 / D;
        N * t * t + 0.984375
    }
}

/// Evaluates a cubic bezier at time `t`. Time is the curve's x, so this first
/// searches for the curve position with that x. X is monotonic while the handles
/// stay inside 0 to 1, which the editor enforces.
fn bezier(handles: [f32; 4], t: f32) -> f32 {
    let [x1, y1, x2, y2] = handles;
    let u = solve_bezier_time(x1, x2, t);
    let v = 1.0 - u;
    3.0 * v * v * u * y1 + 3.0 * v * u * u * y2 + u * u * u
}

fn solve_bezier_time(x1: f32, x2: f32, t: f32) -> f32 {
    let curve = |u: f32| {
        let v = 1.0 - u;
        3.0 * v * v * u * x1 + 3.0 * v * u * u * x2 + u * u * u
    };
    let (mut low, mut high) = (0.0f32, 1.0f32);
    for _ in 0..24 {
        let mid = (low + high) * 0.5;
        if curve(mid) < t {
            low = mid;
        } else {
            high = mid;
        }
    }
    (low + high) * 0.5
}

/// How far along a span an automatic handle reaches. Blender's value for plain
/// auto handles, which comes from its 2.5614 factor.
const AUTO_HANDLE: f32 = 1.0 / 2.5614;
/// Continuous acceleration needs a true cubic, which has thirds for its handles.
const SMOOTH_HANDLE: f32 = 1.0 / 3.0;

/// The XYZ angles of a rotation in degrees, nearest to `near`. One rotation has two
/// sets of angles, each repeating every 360 degrees. Taking the closest keeps
/// curves continuous and rotations going the short way.
pub fn angles_near(rot: Quat, near: [f32; 3]) -> [f32; 3] {
    let (x, y, z) = rot.to_euler(EulerRot::XYZ);
    let (x, y, z) = (x.to_degrees(), y.to_degrees(), z.to_degrees());
    let settle = |angles: [f32; 3]| std::array::from_fn::<f32, 3, _>(|i| angles[i] + ((near[i] - angles[i]) / 360.0).round() * 360.0);
    let distance = |angles: &[f32; 3]| (0..3).map(|i| (angles[i] - near[i]).powi(2)).sum::<f32>();
    let (a, b) = (settle([x, y, z]), settle([x + 180.0, 180.0 - y, z + 180.0]));
    if distance(&a) <= distance(&b) { a } else { b }
}

/// These channels with their rotation as `rot`, wound the way it already is.
fn channels_near(rot: Quat, channels: &[f32; CHANNELS]) -> [f32; CHANNELS] {
    let turned = angles_near(rot, [channels[3], channels[4], channels[5]]);
    std::array::from_fn(|c| if (3..VALUE_CHANNEL).contains(&c) { turned[c - 3] } else { channels[c] })
}

/// A drag of one handle of a path, see `Animation::bend_path`.
#[derive(Clone, Copy, Debug)]
pub struct Bend {
    /// The first of the three channels the path is of: position or rotation.
    pub channel: usize,
    /// Whether it's the handle after the key.
    pub right: bool,
    /// How many frames the handle is from the key, which a drag in space can't change.
    pub run: f32,
    /// How far each channel goes from the key to the handle.
    pub offset: [f32; 3],
    /// Breaks it free of the handle on the other side.
    pub alone: bool,
}

pub(crate) fn pose_from_channels(c: &[f32; CHANNELS]) -> Xf {
    Xf::new(
        Quat::from_euler(EulerRot::XYZ, c[3].to_radians(), c[4].to_radians(), c[5].to_radians()).normalize(),
        Vec3::new(c[0], c[1], c[2]),
    )
}

/// A handle's slope. Nearly vertical handles still need a finite one.
fn handle_slope(handle: [f32; 2]) -> f32 {
    let run = if handle[0].abs() < 1e-3 { 1e-3f32.copysign(handle[0]) } else { handle[0] };
    handle[1] / run
}

/// How a handle set by hand looks to the automatic keys beside it, as the slope of an automatic
/// one that goes as far up or down. A short steep handle only bends the curve close to its key,
/// so going by its own slope would have its neighbors make up for far more than it does.
fn pull(handle: [f32; 2], gap: f32) -> f32 {
    handle_slope([handle[0].abs().max(gap * SMOOTH_HANDLE).copysign(handle[0]), handle[1]])
}

/// Handles set by hand for one channel of one key, as offsets from the key in
/// frames and value.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Handles {
    pub left: [f32; 2],
    pub right: [f32; 2],
    /// Moving one handle swings the other, keeping the curve smooth through the key.
    pub aligned: bool,
}

/// One key on one channel, with both handles worked out.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CurvePoint {
    pub value: f32,
    pub left: [f32; 2],
    pub right: [f32; 2],
}

/// A handle can't reach past the next key, or time would run backward.
fn limit_handle(handle: [f32; 2], gap: f32) -> [f32; 2] {
    let run = handle[0].abs();
    if run <= gap {
        handle
    } else {
        [handle[0] * gap / run, handle[1] * gap / run]
    }
}

fn span_value(a: &CurvePoint, b: &CurvePoint, gap: f32, t: f32) -> f32 {
    let (out, into) = (limit_handle(a.right, gap), limit_handle(b.left, gap));
    let u = solve_bezier_time(out[0] / gap, 1.0 + into[0] / gap, t);
    let v = 1.0 - u;
    let (p1, p2) = (a.value + out[1], b.value + into[1]);
    v * v * v * a.value + 3.0 * v * v * u * p1 + 3.0 * v * u * u * p2 + u * u * u * b.value
}

/// The curve's slope leaving each side of every key, for one channel. Follows
/// how Blender calculates automatic handles. Handles set by hand are fixed points
/// that the automatic ones work around.
fn channel_slopes(times: &[f32], values: &[f32], handles: &[HandleType], custom: &[Option<Handles>], smoothing: Smoothing) -> Vec<(f32, f32)> {
    let n = values.len();
    if n < 2 {
        return vec![(0.0, 0.0); n];
    }
    let gaps: Vec<f32> = times.windows(2).map(|w| w[1] - w[0]).collect();
    let secants: Vec<f32> = (0..n - 1).map(|i| (values[i + 1] - values[i]) / gaps[i]).collect();

    // Keys whose slope is already fixed, which smoothing has to work around.
    let mut locked = vec![false; n];
    let mut slopes = vec![(0.0, 0.0); n];
    for i in 0..n {
        if let Some(set) = custom[i] {
            slopes[i] = (pull(set.left, i.checked_sub(1).map_or(0.0, |p| gaps[p])), pull(set.right, gaps.get(i).copied().unwrap_or(0.0)));
            locked[i] = true;
            continue;
        }
        let left = i.checked_sub(1).map(|p| secants[p]);
        let right = secants.get(i).copied();
        match (handles[i], left, right) {
            (HandleType::Vector, _, _) => {
                slopes[i] = (left.or(right).unwrap_or(0.0), right.or(left).unwrap_or(0.0));
                locked[i] = true;
            }
            // Clamped curves come to rest on the first and last keys.
            (HandleType::AutoClamped, None, _) | (HandleType::AutoClamped, _, None) => locked[i] = true,
            (HandleType::Auto, None, Some(s)) | (HandleType::Auto, Some(s), None) => {
                slopes[i] = (s, s);
                locked[i] = true;
            }
            (HandleType::AutoClamped, Some(a), Some(b)) => {
                if a * b <= 0.0 {
                    // A peak or valley stays flat, which stops overshoot.
                    locked[i] = true;
                } else {
                    let s = (a + b) * 0.5;
                    slopes[i] = (s, s);
                }
            }
            (HandleType::Auto, Some(a), Some(b)) => {
                let s = (a + b) * 0.5;
                slopes[i] = (s, s);
            }
            (_, None, None) => {}
        }
    }

    // How steep a cubic's end can get next to the average slope of its span. Up to 3 it never
    // goes past its keys, and that's how a fast move settles. With both ends that steep it
    // would stall halfway though, so there's less room the more the other end keeps moving.
    let room = |span: usize, other: usize| {
        let onward = match (locked[other], other > span) {
            (true, true) => slopes[other].0,
            (true, false) => slopes[other].1,
            (false, true) => secants[other],
            (false, false) => secants[other - 1],
        };
        3.0 - (onward / secants[span]).clamp(0.0, 1.0)
    };
    // Clamped keys only go the way their neighbors do, and not steeply enough to pass them.
    let limits: Vec<(f32, f32)> = (0..n)
        .map(|i| {
            if handles[i] != HandleType::AutoClamped || locked[i] {
                return (f32::NEG_INFINITY, f32::INFINITY);
            }
            let (before, after) = (secants[i - 1].abs(), secants[i].abs());
            let most = match smoothing {
                Smoothing::None => before.min(after) / AUTO_HANDLE,
                Smoothing::Continuous => (before * room(i - 1, i - 1)).min(after * room(i, i + 1)),
            };
            if secants[i] > 0.0 { (0.0, most) } else { (-most, 0.0) }
        })
        .collect();
    if smoothing == Smoothing::Continuous {
        solve_smooth_runs(&gaps, &secants, &locked, &mut slopes);
        settle_limits(&gaps, &secants, &locked, &limits, &mut slopes);
        return slopes;
    }
    for i in (1..n - 1).filter(|i| !locked[*i]) {
        let s = slopes[i].0.max(limits[i].0).min(limits[i].1);
        slopes[i] = (s, s);
    }
    slopes
}

/// Brings slopes that are past their limits back inside. The keys around one were solved for
/// the steeper slope and swing the wrong way to make up for it, which shows as a bounce nobody
/// added, so they're worked out again along with it.
fn settle_limits(gaps: &[f32], secants: &[f32], locked: &[bool], limits: &[(f32, f32)], slopes: &mut [(f32, f32)]) {
    let free: Vec<usize> = (1..locked.len() - 1).filter(|i| !locked[*i]).collect();
    if free.iter().all(|&i| (limits[i].0..=limits[i].1).contains(&slopes[i].0)) {
        return;
    }
    // Each round at least halves what's left to correct, and it's usually done in ten.
    for _ in 0..32 {
        let mut moved = false;
        for &i in &free {
            let (h0, h1) = (gaps[i - 1], gaps[i]);
            let around = h1 * slopes[i - 1].1 + h0 * slopes[i + 1].0;
            let smooth = (3.0 * (h1 * secants[i - 1] + h0 * secants[i]) - around) / (2.0 * (h0 + h1));
            let s = smooth.max(limits[i].0).min(limits[i].1);
            moved |= (s - slopes[i].0).abs() > s.abs() * 1e-5;
            slopes[i] = (s, s);
        }
        if !moved {
            break;
        }
    }
}

/// Solves each run of free keys between locked ones so acceleration is continuous
/// across them. This is a standard cubic spline, solved with the Thomas algorithm.
fn solve_smooth_runs(gaps: &[f32], secants: &[f32], locked: &[bool], slopes: &mut [(f32, f32)]) {
    let n = locked.len();
    let mut i = 1;
    while i < n - 1 {
        if locked[i] {
            i += 1;
            continue;
        }
        let first = i;
        while i < n - 1 && !locked[i] {
            i += 1;
        }
        let count = i - first;
        let (mut upper, mut rhs) = (vec![0.0f32; count], vec![0.0f32; count]);
        for j in 0..count {
            let k = first + j;
            let (h0, h1) = (gaps[k - 1], gaps[k]);
            let mut b = 2.0 * (h0 + h1);
            let mut d = 3.0 * (h1 * secants[k - 1] + h0 * secants[k]);
            if j == 0 {
                d -= h1 * slopes[k - 1].1;
            } else {
                b -= h1 * upper[j - 1];
                d -= h1 * rhs[j - 1];
            }
            if j == count - 1 {
                d -= h0 * slopes[k + 1].0;
            }
            upper[j] = h0 / b;
            rhs[j] = d / b;
        }
        let mut next = 0.0;
        for j in (0..count).rev() {
            let m = if j == count - 1 { rhs[j] } else { rhs[j] - upper[j] * next };
            slopes[first + j] = (m, m);
            next = m;
        }
    }
}

/// What a key is there for, as Blender's keyframe types have it. It only changes how the key
/// is drawn, so the poses a motion hangs on stand out from the ones in between.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeyKind {
    #[default]
    Key,
    Extreme,
    Breakdown,
}

impl KeyKind {
    pub const ALL: [KeyKind; 3] = [KeyKind::Key, KeyKind::Extreme, KeyKind::Breakdown];

    pub fn label(self) -> &'static str {
        match self {
            KeyKind::Key => "Key",
            KeyKind::Extreme => "Extreme",
            KeyKind::Breakdown => "Breakdown",
        }
    }

    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Key {
    pub frame: FrameNumber,
    pub pose: Xf,
    /// The bone's extra number at this key, see `Bone::value`.
    pub value: f32,
    pub easing: Easing,
    /// Handles set by hand, per channel. The rest follow `easing.handle_type`.
    #[serde(default, skip_serializing_if = "no_handles")]
    pub handles: [Option<Handles>; CHANNELS],
    /// Which channels this key sets, one bit each, as Blender keys one axis at a time.
    /// A channel's curve only runs through the keys that set it. Older projects have
    /// none, and every key there sets everything.
    #[serde(default = "every_channel", skip_serializing_if = "sets_every_channel")]
    pub channels: u8,
    #[serde(default, skip_serializing_if = "KeyKind::is_default")]
    pub kind: KeyKind,
}

/// Every channel at once: position, rotation and the value.
pub const ALL_CHANNELS: u8 = (1 << CHANNELS) - 1;
const ROTATION_CHANNELS: u8 = 0b111 << 3;

fn every_channel() -> u8 {
    ALL_CHANNELS
}

fn sets_every_channel(channels: &u8) -> bool {
    *channels == ALL_CHANNELS
}

impl Key {
    pub fn sets(&self, channel: usize) -> bool {
        self.channels & (1 << channel) != 0
    }

    pub fn sets_all(&self) -> bool {
        self.channels == ALL_CHANNELS
    }

    /// Sets all three rotation channels, so it can turn the short way as one rotation.
    fn sets_rotation(&self) -> bool {
        self.channels & ROTATION_CHANNELS == ROTATION_CHANNELS
    }
}

/// The channels that differ between two poses and values, for Auto Key to key only those.
pub fn changed_channels(before: (Xf, f32), after: (Xf, f32)) -> u8 {
    let was = angles_near(before.0.rot, [0.0; 3]);
    let now = angles_near(after.0.rot, was);
    let mut channels = 0;
    for axis in 0..3 {
        if (after.0.pos[axis] - before.0.pos[axis]).abs() > 1e-5 {
            channels |= 1 << axis;
        }
        if (now[axis] - was[axis]).abs() > 1e-3 {
            channels |= 1 << (axis + 3);
        }
    }
    if (after.1 - before.1).abs() > 1e-5 {
        channels |= 1 << VALUE_CHANNEL;
    }
    channels
}

fn no_handles(handles: &[Option<Handles>; CHANNELS]) -> bool {
    handles.iter().all(Option::is_none)
}

/// Where a looping animation's curves wrap round, as Blender's Cycles modifier has them:
/// the last key eases into the first one again a loop later, and the first key's
/// handles come from the last. Smooth Loop turns it on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wrap {
    pub start: FrameNumber,
    pub end: FrameNumber,
}

/// A track's keys in the loop with a copy of them a loop length on each side, which is
/// all a wrapped curve needs.
struct Wrapped {
    wrap: Wrap,
    track: Track,
    /// Where each of the track's own keys is in `track`. Keys outside the loop aren't.
    index: Vec<Option<usize>>,
    /// How far each channel of `track` is ahead of the track's own keys.
    wound: [f32; CHANNELS],
    /// The track's own keys' handles, as the wrapped curve has them.
    points: [OnceLock<Points>; 2],
}


/// Every handle on every channel, indexed by channel, then key.
type Points = [Vec<CurvePoint>; CHANNELS];

#[derive(Default)]
struct KeyData {
    keys: Vec<Key>,
    /// Worked out when first asked for, one per `Smoothing`.
    points: [OnceLock<Points>; 2],
    /// The last wrapped copy asked for. A loop's range rarely changes, so one is enough.
    wrapped: Mutex<Option<Arc<Wrapped>>>,
    /// The same keys, each held until the next.
    held: OnceLock<Box<Track>>,
    /// Different every time the keys change, and shared by copies that haven't. The timeline
    /// and Graph tab keep their drawing until it moves. 0 is an empty list nobody changed.
    generation: u64,
}

/// Hands out `KeyData::generation`s. Only ever goes up, so an old number can't come back.
static NEXT_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn next_generation() -> u64 {
    NEXT_GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl Clone for KeyData {
    /// Only runs when the keys are about to change, so the points wouldn't apply.
    fn clone(&self) -> Self {
        Self { keys: self.keys.clone(), generation: next_generation(), ..Default::default() }
    }
}

/// A track's keys, read and changed like a `Vec`. Copies share one list until one of
/// them changes, which is what keeps undo small, since an edit normally touches one
/// bone. Changing the keys is also the only way to drop the points worked out from
/// them, so those can't go stale.
#[derive(Clone, Default)]
pub struct Keys(Arc<KeyData>);

impl Deref for Keys {
    type Target = Vec<Key>;

    fn deref(&self) -> &Vec<Key> {
        &self.0.keys
    }
}

impl DerefMut for Keys {
    fn deref_mut(&mut self) -> &mut Vec<Key> {
        let data = Arc::make_mut(&mut self.0);
        data.points = Default::default();
        data.wrapped = Default::default();
        data.held = Default::default();
        data.generation = next_generation();
        &mut data.keys
    }
}

impl Keys {
    /// Changes whenever the keys do, so a drawing of them can be kept until then.
    pub fn generation(&self) -> u64 {
        self.0.generation
    }
}

impl<'a> IntoIterator for &'a Keys {
    type Item = &'a Key;
    type IntoIter = std::slice::Iter<'a, Key>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.keys.iter()
    }
}

impl PartialEq for Keys {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0.keys == other.0.keys
    }
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.keys.fmt(f)
    }
}

impl Serialize for Keys {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.keys.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Keys {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self::from(Vec::deserialize(deserializer)?))
    }
}

impl From<Vec<Key>> for Keys {
    fn from(keys: Vec<Key>) -> Self {
        Self(Arc::new(KeyData { keys, generation: next_generation(), ..Default::default() }))
    }
}

/// One bone's keys, always sorted by frame with no duplicates.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub keys: Keys,
}

/// A track with every handle worked out, ready to read from many times.
pub struct Curves<'a> {
    track: &'a Track,
    points: &'a Points,
    /// With Smooth Loop on, the copy the curve is read from inside the loop.
    wrapped: Option<Arc<Wrapped>>,
    smoothing: Smoothing,
}

impl Curves<'_> {
    /// Every key's handles, indexed by channel, then key. A key that doesn't set a channel
    /// sits on that channel's curve, with no handles of its own.
    pub fn points(&self) -> &Points {
        match &self.wrapped {
            Some(wrapped) => wrapped.points[self.smoothing as usize].get().unwrap_or(self.points),
            None => self.points,
        }
    }

    fn span(&self, i: usize, t: f32) -> [f32; CHANNELS] {
        let keys = &self.track.keys;
        let gap = (keys[i + 1].frame - keys[i].frame) as f32;
        std::array::from_fn(|c| span_value(&self.points[c][i], &self.points[c][i + 1], gap, t))
    }

    /// Every channel at any point in time, continuous with the keys on either side.
    /// This is what the Graph tab draws, so it has to match `Track::sample_with`.
    pub fn at(&self, frame: f32) -> Option<[f32; CHANNELS]> {
        if let Some(wrapped) = self.wrapped.as_ref().filter(|w| w.covers(frame)) {
            let ahead = curve_at(&wrapped.track, wrapped.track.curves(self.smoothing).points, frame)?;
            return Some(std::array::from_fn(|c| ahead[c] - wrapped.wound[c]));
        }
        curve_at(self.track, self.points, frame)
    }
}

impl Wrapped {
    fn covers(&self, frame: f32) -> bool {
        (self.wrap.start as f32..=self.wrap.end as f32).contains(&frame)
    }
}

/// Every channel at a point in time, each from the keys on either side that set it.
fn curve_at(track: &Track, points: &Points, frame: f32) -> Option<[f32; CHANNELS]> {
    let keys = &track.keys;
    if keys.is_empty() {
        return None;
    }
    let next = keys.partition_point(|k| k.frame as f32 <= frame);
    let mut out: [f32; CHANNELS] = std::array::from_fn(|c| channel_at(keys, &points[c], c, next, frame));
    if let Some((a, b, t)) = rotation_span(keys, next, frame) {
        let rot = keys[a].pose.rot.slerp(keys[b].pose.rot, keys[a].easing.apply(t)).normalize();
        let start = [points[3][a].value, points[4][a].value, points[5][a].value];
        out[3..VALUE_CHANNEL].copy_from_slice(&angles_near(rot, start));
    }
    Some(out)
}

/// One channel's value, from the keys either side of `frame` that set it. `next` is the
/// first key after `frame`.
fn channel_at(keys: &[Key], points: &[CurvePoint], channel: usize, next: usize, frame: f32) -> f32 {
    let before = (0..next).rev().find(|i| keys[*i].sets(channel));
    let after = (next..keys.len()).find(|i| keys[*i].sets(channel));
    match (before, after) {
        (Some(a), Some(b)) => {
            let gap = (keys[b].frame - keys[a].frame) as f32;
            let t = (frame - keys[a].frame as f32) / gap;
            if keys[a].easing.style == EaseStyle::Bezier {
                span_value(&points[a], &points[b], gap, t)
            } else {
                points[a].value + (points[b].value - points[a].value) * keys[a].easing.apply(t)
            }
        }
        (Some(i), None) | (None, Some(i)) => points[i].value,
        // No key sets it, so it's what they all hold.
        (None, None) => points[0].value,
    }
}

/// The span a rotation turns through as one rotation, the short way: between two keys
/// that each set the whole rotation, easing anything but a curve. That's how Kaye has
/// always turned between whole keys. Returns the keys and how far along `frame` is.
fn rotation_span(keys: &[Key], next: usize, frame: f32) -> Option<(usize, usize, f32)> {
    let turns = |k: &Key| k.channels & ROTATION_CHANNELS != 0;
    let a = (0..next).rev().find(|i| turns(&keys[*i]))?;
    let b = (next..keys.len()).find(|i| turns(&keys[*i]))?;
    let (ka, kb) = (&keys[a], &keys[b]);
    if !ka.sets_rotation() || !kb.sets_rotation() || ka.easing.style == EaseStyle::Bezier || ka.frame as f32 == frame {
        return None;
    }
    Some((a, b, (frame - ka.frame as f32) / (kb.frame - ka.frame) as f32))
}

fn eased(a: &Key, b: &Key, t: f32) -> (Xf, f32) {
    let e = a.easing.apply(t);
    let pose = Xf::new(a.pose.rot.slerp(b.pose.rot, e).normalize(), a.pose.pos.lerp(b.pose.pos, e));
    (pose, a.value + (b.value - a.value) * e)
}

impl Track {
    fn index_of(&self, frame: FrameNumber) -> Result<usize, usize> {
        self.keys.binary_search_by_key(&frame, |k| k.frame)
    }

    pub fn index(&self, frame: FrameNumber) -> Option<usize> {
        self.index_of(frame).ok()
    }

    pub fn key_at(&self, frame: FrameNumber) -> Option<&Key> {
        self.index_of(frame).ok().map(|i| &self.keys[i])
    }

    /// Adds a key, or updates the pose of one already on this frame.
    pub fn set_key(&mut self, frame: FrameNumber, pose: Xf) {
        self.set_key_with(frame, pose, Easing::default());
    }

    /// Like `set_key`, with the easing a brand new key should start with.
    pub fn set_key_with(&mut self, frame: FrameNumber, pose: Xf, easing: Easing) {
        self.set_key_full(frame, pose, 1.0, easing);
    }

    /// Like `set_key_with`, also storing the bone's extra number. It sets every channel.
    pub fn set_key_full(&mut self, frame: FrameNumber, pose: Xf, value: f32, easing: Easing) {
        self.set_key_channels(frame, pose, value, easing, ALL_CHANNELS);
    }

    /// Keys only some channels. A key already on this frame keeps the channels it set, and
    /// takes these on too. The whole pose is stored either way, and channels a key doesn't
    /// set are left out of their curves.
    pub fn set_key_channels(&mut self, frame: FrameNumber, pose: Xf, value: f32, easing: Easing, channels: u8) {
        match self.index_of(frame) {
            Ok(i) => {
                let key = &mut self.keys[i];
                key.pose = pose;
                key.value = value;
                key.channels |= channels;
            }
            Err(i) => self.keys.insert(i, Key { frame, pose, value, easing, handles: [None; CHANNELS], channels, kind: KeyKind::default() }),
        }
    }

    pub fn insert(&mut self, key: Key) {
        match self.index_of(key.frame) {
            Ok(i) => self.keys[i] = key,
            Err(i) => self.keys.insert(i, key),
        }
    }

    pub fn remove(&mut self, frame: FrameNumber) -> Option<Key> {
        self.index_of(frame).ok().map(|i| self.keys.remove(i))
    }

    /// Stops the key on this frame from easing into the next one.
    fn hold(&mut self, frame: FrameNumber) {
        if let Ok(i) = self.index_of(frame) {
            self.keys[i].easing.style = EaseStyle::Constant;
        }
    }

    /// The last key at or before `frame`, whose easing shapes the current motion.
    pub fn key_before(&self, frame: f32) -> Option<&Key> {
        let next = self.keys.partition_point(|k| k.frame as f32 <= frame);
        next.checked_sub(1).map(|i| &self.keys[i])
    }

    /// The pose at any point in time, without continuous smoothing.
    pub fn sample(&self, frame: f32) -> Option<Xf> {
        self.sample_with(frame, Smoothing::None)
    }

    /// The pose at any point in time. Holds the first and last keys beyond the ends.
    pub fn sample_with(&self, frame: f32, smoothing: Smoothing) -> Option<Xf> {
        self.sample_full(frame, smoothing).map(|(pose, _)| pose)
    }

    /// The pose and the extra number at any point in time. A channel no key sets takes
    /// what the first key holds.
    pub fn sample_full(&self, frame: f32, smoothing: Smoothing) -> Option<(Xf, f32)> {
        let own = self.keys.first().map(|k| (k.pose, k.value))?;
        self.sample_onto(frame, smoothing, own)
    }

    /// The pose and the extra number at any point in time, with `own` for any channel
    /// no key sets, which is the bone's own as Blender leaves an unkeyed channel.
    pub fn sample_onto(&self, frame: f32, smoothing: Smoothing, own: (Xf, f32)) -> Option<(Xf, f32)> {
        if !self.keys.iter().all(Key::sets_all) {
            return self.sample_channels(frame, smoothing, own);
        }
        let next = self.keys.partition_point(|k| k.frame as f32 <= frame);
        let (a, b) = match (next.checked_sub(1).map(|i| &self.keys[i]), self.keys.get(next)) {
            (Some(a), Some(b)) => (a, b),
            (Some(only), None) | (None, Some(only)) => return Some((only.pose, only.value)),
            (None, None) => return None,
        };
        if a.frame as f32 == frame {
            return Some((a.pose, a.value));
        }
        let t = (frame - a.frame as f32) / (b.frame - a.frame) as f32;
        if a.easing.style == EaseStyle::Bezier {
            let c = self.curves(smoothing).span(next - 1, t);
            return Some((pose_from_channels(&c), c[VALUE_CHANNEL]));
        }
        Some(eased(a, b, t))
    }

    /// Sampling when some keys only set some channels: each channel on its own curve.
    fn sample_channels(&self, frame: f32, smoothing: Smoothing, own: (Xf, f32)) -> Option<(Xf, f32)> {
        if let Some(key) = self.key_at(frame.round() as FrameNumber).filter(|k| k.sets_all() && k.frame as f32 == frame) {
            return Some((key.pose, key.value));
        }
        let curves = self.curves(smoothing);
        let mut values = curves.at(frame)?;
        let unset = !self.keys.iter().fold(0, |set, k| set | k.channels) & ALL_CHANNELS;
        let angles = angles_near(own.0.rot, [values[3], values[4], values[5]]);
        let own_values = [own.0.pos.x, own.0.pos.y, own.0.pos.z, angles[0], angles[1], angles[2], own.1];
        for (c, value) in values.iter_mut().enumerate() {
            if unset & (1 << c) != 0 {
                *value = own_values[c];
            }
        }
        let next = self.keys.partition_point(|k| k.frame as f32 <= frame);
        let rot = if unset & ROTATION_CHANNELS == ROTATION_CHANNELS {
            own.0.rot
        } else if let Some((a, b, t)) = rotation_span(&self.keys, next, frame) {
            self.keys[a].pose.rot.slerp(self.keys[b].pose.rot, self.keys[a].easing.apply(t)).normalize()
        } else {
            pose_from_channels(&values).rot
        };
        Some((Xf::new(rot, Vec3::new(values[0], values[1], values[2])), values[VALUE_CHANNEL]))
    }

    /// The same keys with each pose held until the next, which is how Stepped Preview shows them.
    pub fn held(&self) -> &Track {
        self.keys.0.held.get_or_init(|| {
            let hold = |key: &Key| Key { easing: Easing { style: EaseStyle::Constant, ..key.easing }, ..*key };
            Box::new(Track { keys: Keys::from(self.keys.iter().map(hold).collect::<Vec<Key>>()) })
        })
    }

    /// `sample_onto`, with the curves wrapping round the loop when there is one.
    pub fn sample_looped(&self, frame: f32, smoothing: Smoothing, own: (Xf, f32), wrap: Option<Wrap>) -> Option<(Xf, f32)> {
        match wrap.and_then(|w| self.wrapped(w)).filter(|w| w.covers(frame)) {
            Some(wrapped) => wrapped.track.sample_onto(frame, smoothing, own),
            None => self.sample_onto(frame, smoothing, own),
        }
    }

    /// What a key on each end of a loop plays as, since they're the same moment: the first, with
    /// the last filling in any channel that only it sets.
    fn ends_joined(&self, first: usize, last: usize) -> Key {
        let (mut key, end) = (self.keys[first], self.keys[last]);
        let added = end.channels & !key.channels;
        if added == 0 {
            return key;
        }
        let values = self.key_channels();
        let joined: [f32; CHANNELS] = std::array::from_fn(|c| values[if added & 1 << c != 0 { last } else { first }][c]);
        let rot = match added & ROTATION_CHANNELS {
            0 => key.pose.rot,
            ROTATION_CHANNELS => end.pose.rot,
            _ => pose_from_channels(&joined).rot,
        };
        (key.pose, key.value) = (Xf::new(rot, Vec3::new(joined[0], joined[1], joined[2])), joined[VALUE_CHANNEL]);
        for c in (0..CHANNELS).filter(|c| added & 1 << c != 0) {
            key.handles[c] = end.handles[c];
        }
        key.channels |= added;
        key
    }

    /// The keys in the loop with a copy a loop length before and after, so the ends'
    /// handles see the keys across the join. A last key exactly a loop after the first is
    /// the same moment, so the two are one key.
    fn wrapped(&self, wrap: Wrap) -> Option<Arc<Wrapped>> {
        let period = wrap.end - wrap.start;
        if period <= 0 {
            return None;
        }
        let mut cached = self.keys.0.wrapped.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(made) = cached.as_ref().filter(|w| w.wrap == wrap) {
            return Some(made.clone());
        }
        let keys = &self.keys;
        let inside: Vec<usize> = (0..keys.len()).filter(|i| (wrap.start..=wrap.end).contains(&keys[*i].frame)).collect();
        let (&first, &last) = (inside.first()?, inside.last()?);
        if first == last {
            return None;
        }
        let same = keys[last].frame == keys[first].frame + period;
        let base = if same { &inside[..inside.len() - 1] } else { &inside[..] };
        let mut once: Vec<Key> = base.iter().map(|i| keys[*i]).collect();
        if same {
            once[0] = self.ends_joined(first, last);
        }
        let mut copied = Vec::with_capacity(once.len() * 3);
        for shift in [-period, 0, period] {
            copied.extend(once.iter().map(|key| Key { frame: key.frame + shift, ..*key }));
        }
        let track = Track { keys: Keys::from(copied) };
        // A bone that spins has wound up by whole turns over the copy before.
        let (ours, theirs) = (self.key_channels()[first], track.key_channels()[base.len()]);
        let wound = std::array::from_fn(|c| if (3..VALUE_CHANNEL).contains(&c) { ((theirs[c] - ours[c]) / 360.0).round() * 360.0 } else { 0.0 });
        let mut index = vec![None; keys.len()];
        for (p, &i) in base.iter().enumerate() {
            index[i] = Some(base.len() + p);
        }
        if same {
            index[last] = Some(base.len() * 2);
        }
        let made = Arc::new(Wrapped { wrap, track, index, wound, points: Default::default() });
        *cached = Some(made.clone());
        Some(made)
    }

    /// Every key's channels. Each rotation is written close to the key before it,
    /// which is what makes curves take the short way around.
    pub fn key_channels(&self) -> Vec<[f32; CHANNELS]> {
        let mut near = [0.0; 3];
        self.keys
            .iter()
            .map(|key| {
                near = angles_near(key.pose.rot, near);
                let p = key.pose.pos;
                [p.x, p.y, p.z, near[0], near[1], near[2], key.value]
            })
            .collect()
    }

    /// Every handle on every channel, worked out once until the keys change.
    pub fn curves(&self, smoothing: Smoothing) -> Curves<'_> {
        let points = self.keys.0.points[smoothing as usize].get_or_init(|| self.work_out_points(smoothing));
        Curves { track: self, points, wrapped: None, smoothing }
    }

    /// `curves`, with them wrapping round the loop when there is one.
    pub fn curves_looped(&self, smoothing: Smoothing, wrap: Option<Wrap>) -> Curves<'_> {
        let plain = self.curves(smoothing);
        let Some(wrapped) = wrap.and_then(|w| self.wrapped(w)) else {
            return plain;
        };
        wrapped.points[smoothing as usize].get_or_init(|| {
            let theirs = wrapped.track.curves(smoothing).points;
            let unwound = |c: usize, point: CurvePoint| CurvePoint { value: point.value - wrapped.wound[c], ..point };
            std::array::from_fn(|c| (0..self.keys.len()).map(|i| wrapped.index[i].map_or(plain.points[c][i], |j| unwound(c, theirs[c][j]))).collect())
        });
        Curves { wrapped: Some(wrapped), ..plain }
    }

    fn work_out_points(&self, smoothing: Smoothing) -> Points {
        let keys = &self.keys;
        let channels = self.key_channels();
        let reach = match smoothing {
            Smoothing::None => AUTO_HANDLE,
            Smoothing::Continuous => SMOOTH_HANDLE,
        };
        std::array::from_fn(|c| {
            // Each channel's curve only runs through the keys that set it.
            let set: Vec<usize> = (0..keys.len()).filter(|i| keys[*i].sets(c)).collect();
            let times: Vec<f32> = set.iter().map(|i| keys[*i].frame as f32).collect();
            let types: Vec<HandleType> = set.iter().map(|i| keys[*i].easing.handle_type).collect();
            let column: Vec<f32> = set.iter().map(|i| channels[*i][c]).collect();
            let custom: Vec<Option<Handles>> = set.iter().map(|i| keys[*i].handles[c]).collect();
            let slopes = channel_slopes(&times, &column, &types, &custom, smoothing);
            let mut points: Vec<CurvePoint> = channels.iter().map(|k| CurvePoint { value: k[c], ..CurvePoint::default() }).collect();
            for (j, &i) in set.iter().enumerate() {
                let after = times.get(j + 1).map(|t| t - times[j]);
                let before = j.checked_sub(1).map(|p| times[j] - times[p]);
                let (left, right) = (before.or(after).unwrap_or(1.0), after.or(before).unwrap_or(1.0));
                let (left, right) = match custom[j] {
                    Some(handles) => (handles.left, handles.right),
                    None => ([-left * reach, -slopes[j].0 * left * reach], [right * reach, slopes[j].1 * right * reach]),
                };
                points[i] = CurvePoint { value: column[j], left, right };
            }
            // A key that doesn't set this channel sits on the curve the others make.
            if !set.is_empty() && set.len() < keys.len() {
                for i in (0..keys.len()).filter(|i| !keys[*i].sets(c)) {
                    let frame = keys[i].frame as f32;
                    points[i].value = channel_at(keys, &points, c, keys.partition_point(|k| k.frame as f32 <= frame), frame);
                }
            }
            points
        })
    }

    /// Changes one channel of one key and leaves the rest of its pose alone.
    pub fn set_channel(&mut self, index: usize, channel: usize, value: f32) {
        let mut channels = self.key_channels();
        let mut value = value;
        if (3..VALUE_CHANNEL).contains(&channel) {
            // A pose can't store more than the short way to the next key.
            let neighbors = [index.checked_sub(1), Some(index + 1).filter(|i| *i < channels.len())];
            for near in neighbors.into_iter().flatten().map(|i| channels[i][channel]) {
                value = value.clamp(near - MAX_TURN, near + MAX_TURN);
            }
        }
        channels[index][channel] = value;
        let key = &mut self.keys[index];
        key.channels |= 1 << channel;
        match channel {
            VALUE_CHANNEL => key.value = value,
            3..VALUE_CHANNEL => key.pose.rot = pose_from_channels(&channels[index]).rot,
            axis => key.pose.pos[axis] = value,
        }
    }

    /// Sets one handle, keeping it on its own side of the key. An aligned key swings the other
    /// handle round to the same slope, and it stays as long as it's drawn. For that, `aligned`
    /// is how much value is drawn as long as one frame.
    pub fn set_handle(&mut self, index: usize, channel: usize, right: bool, offset: [f32; 2], aligned: Option<f32>, smoothing: Smoothing, wrap: Option<Wrap>) {
        let point = self.curves_looped(smoothing, wrap).points()[channel][index];
        let run = if right { offset[0].max(0.01) } else { offset[0].min(-0.01) };
        let moved = [run, offset[1]];
        let mut other = if right { point.left } else { point.right };
        if let Some(frame) = aligned.map(|frame| frame.max(1e-6)) {
            // Kept as long in time instead, it would shoot off as the slope nears vertical.
            let slope = handle_slope(moved);
            let run = (other[0].hypot(other[1] / frame) / (slope / frame).hypot(1.0)).copysign(-run);
            other = [run, run * slope];
        }
        let (left, right) = if right { (other, moved) } else { (moved, other) };
        self.keys[index].handles[channel] = Some(Handles { left, right, aligned: aligned.is_some() });
    }

    /// The handle a path leaves a key by, or arrives by, over three channels from `first`: how
    /// many frames it is from the key, and how far each channel goes in them.
    pub fn path_handle(&self, index: usize, first: usize, right: bool, smoothing: Smoothing, wrap: Option<Wrap>) -> (f32, [f32; 3]) {
        let curves = self.curves_looped(smoothing, wrap);
        let handle = |c: usize| {
            let point = curves.points()[c][index];
            if right { point.right } else { point.left }
        };
        let set: [bool; 3] = std::array::from_fn(|i| self.keys[index].sets(first + i));
        let longest = |run: f32, i: usize| run.max(handle(first + i)[0].abs());
        let run = (0..3).filter(|i| set[*i]).fold(0.0, longest);
        let run = if run > 1e-3 { run } else { self.gap_beside(index, right) * AUTO_HANDLE };
        // A channel this key doesn't set still goes through it, on the way between two others.
        let near = |by: f32| curves.at(self.keys[index].frame as f32 + by).unwrap_or_default();
        let step = if right { 0.01 } else { -0.01 };
        let (here, there) = (near(0.0), near(step));
        let signed = if right { run } else { -run };
        let offset = std::array::from_fn(|i| {
            let slope = if set[i] { handle_slope(handle(first + i)) } else { (there[first + i] - here[first + i]) / step };
            slope * signed
        });
        (run, offset)
    }

    /// How many frames there are to the next key, or to the one before.
    fn gap_beside(&self, index: usize, right: bool) -> f32 {
        let other = if right { Some(index + 1) } else { index.checked_sub(1) };
        other.and_then(|i| self.keys.get(i)).map_or(1.0, |k| (k.frame - self.keys[index].frame).abs() as f32)
    }

    /// Has a key set these channels too, where the curves already have them. One that nothing
    /// keys yet stays put the whole way through, so every key takes it on as `shown`.
    fn take_on(&mut self, index: usize, channels: Range<usize>, shown: &[f32; CHANNELS], smoothing: Smoothing, wrap: Option<Wrap>) {
        let through = self.curves_looped(smoothing, wrap).at(self.keys[index].frame as f32);
        for c in channels.filter(|c| !self.keys[index].sets(*c)).collect::<Vec<_>>() {
            if self.keys.iter().any(|k| k.sets(c)) {
                self.set_channel(index, c, through.map_or(shown[c], |all| all[c]));
            } else {
                (0..self.keys.len()).for_each(|i| self.set_channel(i, c, shown[c]));
            }
        }
    }

    /// Turns a key's automatic handles into ones that stay put, so they can be edited.
    pub fn pin_handles(&mut self, index: usize, channel: usize, aligned: bool, smoothing: Smoothing, wrap: Option<Wrap>) {
        let point = self.curves_looped(smoothing, wrap).points()[channel][index];
        self.keys[index].handles[channel] = Some(Handles { left: point.left, right: point.right, aligned });
    }

    /// Whether this channel of this key has handles set by hand.
    pub fn handle_mode(&self, index: usize, channel: usize) -> Option<bool> {
        self.keys[index].handles[channel].map(|h| h.aligned)
    }
}

/// `Enum.AnimationPriority`: which of two animations playing in a game moves a joint both
/// of them move. Listed lowest first, as Studio lists them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Priority {
    Core,
    Idle,
    Movement,
    #[default]
    Action,
    Action2,
    Action3,
    Action4,
}

impl Priority {
    pub const ALL: [Priority; 7] = [Priority::Core, Priority::Idle, Priority::Movement, Priority::Action, Priority::Action2, Priority::Action3, Priority::Action4];

    pub fn label(self) -> &'static str {
        match self {
            Priority::Core => "Core",
            Priority::Idle => "Idle",
            Priority::Movement => "Movement",
            Priority::Action => "Action",
            Priority::Action2 => "Action 2",
            Priority::Action3 => "Action 3",
            Priority::Action4 => "Action 4",
        }
    }

    /// Its number in Roblox's enum, where Core comes last.
    pub fn value(self) -> u32 {
        match self {
            Priority::Idle => 0,
            Priority::Movement => 1,
            Priority::Action => 2,
            Priority::Action2 => 3,
            Priority::Action3 => 4,
            Priority::Action4 => 5,
            Priority::Core => 1000,
        }
    }

    pub fn from_value(value: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.value() == value)
    }

    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// A moment a game waits for, with `AnimationTrack:GetMarkerReachedSignal(name)`, to play a
/// footstep or land a hit. Exported as a `KeyframeMarker`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    pub frame: FrameNumber,
    pub name: String,
    /// What the signal passes along, which can be left empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
}

/// What a new marker is called until it's renamed.
pub const MARKER_NAME: &str = "Marker";

/// One animation of a rig. Each rig plays its active one, and the rest wait here. A project
/// can hold any number, and all of them can be exported.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub name: String,
    pub rig: RigId,
    pub start: FrameNumber,
    pub end: FrameNumber,
    pub looping: bool,
    /// The curves wrap round the loop, see `Wrap`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub smooth_loop: bool,
    /// This is the one its rig is playing, so its keys are in `Animation::tracks`.
    pub active: bool,
    /// Empty while active.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tracks: BTreeMap<BoneId, Track>,
    /// Its own frame rate, with `Animation::separate` on. Like the range, it's in
    /// `Animation::fps` while this is the one showing. `None` takes whatever is showing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps: Option<f32>,
    /// Its own modifiers, with `Animation::separate` on. `None` while active, since they're
    /// on the scene then, and for one that takes on whatever its rig has when it starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<Setup>,
    #[serde(default, skip_serializing_if = "Priority::is_default")]
    pub priority: Priority,
    /// In the order they were added. Unlike the range, they stay here while it's showing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub markers: Vec<Marker>,
    /// The part of it that plays while working on it. The whole range still exports. It
    /// stays here too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<(FrameNumber, FrameNumber)>,
    /// Where Publish to Roblox last put it. A copy starts without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published: Option<OnRoblox>,
}

/// An animation's place on Roblox.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnRoblox {
    pub id: u64,
    /// The group that has it, or `None` for the account that published it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<u64>,
}

/// Only read from older project files, which `Animation::flatten_layers` brings into one
/// set of keys. A layer's keys add on top of the layers under it. The base layer has no
/// weight of its own, and every other layer starts from no change at all.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub name: String,
    pub weight: f32,
    pub muted: bool,
    /// Empty while this is the active layer, whose keys are in `Animation::tracks`.
    pub tracks: BTreeMap<BoneId, Track>,
}

/// A layer's change, scaled by how strongly it's mixed in.
fn weighted(change: Xf, weight: f32) -> Xf {
    Xf::new(Quat::IDENTITY.slerp(change.rot, weight).normalize(), change.pos * weight)
}

/// How closely keys made to follow a motion have to follow it.
#[derive(Clone, Copy, Debug)]
pub struct Fit {
    pub studs: f32,
    pub degrees: f32,
    pub smoothing: Smoothing,
    pub wrap: Option<Wrap>,
}

/// Keys that follow a motion, which is a pose and a value for every frame from `first` on.
/// Each frame in `on` gets one with that easing. Where what plays between two of them strays,
/// their curve is shaped to the motion, and only where that isn't enough are there more keys,
/// so it stays something a person can edit.
pub fn follow_motion(first: FrameNumber, motion: &[(Xf, f32)], on: &BTreeMap<FrameNumber, Easing>, fit: Fit) -> Track {
    let last = first + motion.len() as FrameNumber - 1;
    let mut follower = Follower { first, last, motion, fit, track: Track::default(), shaped: BTreeSet::new() };
    for (frame, easing) in on.range(first..=last) {
        follower.key(*frame, *easing);
    }
    if follower.track.keys.is_empty() && !motion.is_empty() {
        follower.key(first, Easing::default());
    }
    // Shaping a span or adding a key can move the curves next to it, so this goes over all of
    // it until nothing strays. It can't run past one key per frame.
    while follower.improve() {}
    follower.settle();
    follower.track
}

/// How far along a span a handle shaped to a motion can reach, as shares of it. The middle two
/// are the plain cubic's and the one automatic handles have.
const REACHES: [f32; 5] = [0.2, SMOOTH_HANDLE, AUTO_HANDLE, 0.5, 0.7];

/// A span's curve with its handles reaching this far in time, which leaves only how far up or
/// down each goes. The curve is a sum of both, so the best fit has an exact answer.
struct HandleFit {
    reach: (f32, f32),
    /// On each frame between the keys, how much of it is the first handle's, the second's,
    /// and the second key's. The rest is the first key's.
    shares: Vec<[f32; 3]>,
    squares: [f32; 3],
}

impl HandleFit {
    fn new(first: f32, second: f32, frames: FrameNumber) -> Self {
        let share = |frame: FrameNumber| {
            let u = solve_bezier_time(first, 1.0 - second, frame as f32 / frames as f32);
            let v = 1.0 - u;
            let (near, far) = (3.0 * v * v * u, 3.0 * v * u * u);
            [near, far, far + u * u * u]
        };
        let shares: Vec<[f32; 3]> = (1..frames).map(share).collect();
        let sum = |i: usize, j: usize| shares.iter().map(|s| s[i] * s[j]).sum::<f32>();
        Self { reach: (first, second), squares: [sum(0, 0), sum(0, 1), sum(1, 1)], shares }
    }

    /// How far each handle goes up or down to bring the curve closest to these values, and
    /// how far off that still is.
    fn best(&self, start: f32, end: f32, wanted: &[f32]) -> (f32, f32, f32) {
        // A little pull toward a straight line settles a span too short to say.
        const PULL: f32 = 1e-4;
        let (up, down) = ((end - start) * self.reach.0, (start - end) * self.reach.1);
        let misses = || self.shares.iter().zip(wanted).map(|(s, wanted)| (s, wanted - start - (end - start) * s[2]));
        let toward = |i: usize| misses().map(|(s, miss)| s[i] * miss).sum::<f32>();
        let (near, far) = (toward(0) + up * PULL, toward(1) + down * PULL);
        let [aa, ab, bb] = [self.squares[0] + PULL, self.squares[1], self.squares[2] + PULL];
        let size = aa * bb - ab * ab;
        let (up, down) = ((near * bb - far * ab) / size, (far * aa - near * ab) / size);
        (up, down, misses().map(|(s, miss)| (miss - s[0] * up - s[1] * down).powi(2)).sum())
    }
}

struct Follower<'a> {
    first: FrameNumber,
    last: FrameNumber,
    motion: &'a [(Xf, f32)],
    fit: Fit,
    track: Track,
    /// Where the spans start whose curves have been shaped to the motion already.
    shaped: BTreeSet<FrameNumber>,
}

impl Follower<'_> {
    fn wanted(&self, frame: FrameNumber) -> (Xf, f32) {
        self.motion[(frame - self.first) as usize]
    }

    fn key(&mut self, frame: FrameNumber, easing: Easing) {
        let (pose, value) = self.wanted(frame);
        self.track.set_key_full(frame, pose, value, easing);
    }

    /// How far off the track is on a frame. Over 1 is too far to leave.
    fn miss(&self, frame: FrameNumber) -> f32 {
        let wanted = self.wanted(frame);
        let Some(shown) = self.track.sample_looped(frame as f32, self.fit.smoothing, wanted, self.fit.wrap) else { return 0.0 };
        let moved = shown.0.pos.distance(wanted.0.pos) / self.fit.studs;
        let turned = shown.0.rot.angle_between(wanted.0.rot).to_degrees() / self.fit.degrees;
        moved.max(turned).max((shown.1 - wanted.1).abs() / 0.01)
    }

    /// The worst frame from one frame to another that's too far off.
    fn worst(&self, from: FrameNumber, to: FrameNumber) -> Option<FrameNumber> {
        let strays = (from..=to).map(|f| (f, self.miss(f))).filter(|(_, miss)| *miss > 1.0);
        strays.max_by(|a, b| a.1.total_cmp(&b.1)).map(|(frame, _)| frame)
    }

    /// Brings every span that strays closer, and returns whether any did.
    fn improve(&mut self) -> bool {
        let frames: Vec<FrameNumber> = self.track.keys.iter().map(|k| k.frame).collect();
        let (Some(&start), Some(&end)) = (frames.first(), frames.last()) else { return false };
        let strays: Vec<(FrameNumber, FrameNumber, FrameNumber)> = frames.windows(2).filter_map(|w| self.worst(w[0] + 1, w[1] - 1).map(|worst| (w[0], worst, w[1]))).collect();
        // Before the first key and after the last there's no curve to shape.
        let ends = [self.worst(self.first, start - 1).map(|_| self.first), self.worst(end + 1, self.last).map(|_| self.last)];
        for frame in ends.into_iter().flatten() {
            self.key(frame, Easing::default());
        }
        for &(from, worst, to) in &strays {
            if self.shaped.insert(from) {
                self.shape(from, to);
            } else {
                self.key(worst, Easing::default());
                self.shaped.insert(worst);
                self.shape(from, worst);
                self.shape(worst, to);
            }
        }
        !strays.is_empty() || ends.iter().any(Option::is_some)
    }

    /// Gives the span between two keys the handles that bring its curves closest to the motion.
    fn shape(&mut self, from: FrameNumber, to: FrameNumber) {
        let (Some(a), Some(b)) = (self.track.index(from), self.track.index(to)) else { return };
        self.track.keys[a].easing = Easing { handle_type: self.track.keys[a].easing.handle_type, ..Easing::default() };
        let channels = self.track.key_channels();
        let gap = (to - from) as f32;
        let mut angles = [channels[a][3], channels[a][4], channels[a][5]];
        let between: Vec<[f32; CHANNELS]> = (from + 1..to)
            .map(|frame| {
                let (pose, value) = self.wanted(frame);
                angles = angles_near(pose.rot, angles);
                [pose.pos.x, pose.pos.y, pose.pos.z, angles[0], angles[1], angles[2], value]
            })
            .collect();
        let pairs = REACHES.iter().flat_map(|left| REACHES.iter().map(move |right| (*left, *right)));
        let fits: Vec<HandleFit> = pairs.map(|(left, right)| HandleFit::new(left, right, to - from)).collect();
        for c in 0..CHANNELS {
            let wanted: Vec<f32> = between.iter().map(|values| values[c]).collect();
            let found = fits.iter().map(|fit| (fit, fit.best(channels[a][c], channels[b][c], &wanted))).min_by(|x, y| x.1.2.total_cmp(&y.1.2));
            let Some((fit, (rise, fall, _))) = found else { continue };
            self.set_handle(a, c, true, [gap * fit.reach.0, rise]);
            self.set_handle(b, c, false, [-gap * fit.reach.1, fall]);
        }
    }

    /// Sets one handle and pins the other where it is. With Smooth Loop on, a key on each end
    /// of the loop is one key, so they share their handles.
    fn set_handle(&mut self, index: usize, channel: usize, right: bool, offset: [f32; 2]) {
        let frame = self.track.keys[index].frame;
        let twin = self.fit.wrap.and_then(|w| if frame == w.start { Some(w.end) } else { (frame == w.end).then_some(w.start) });
        for i in [Some(index), twin.and_then(|f| self.track.index(f))].into_iter().flatten() {
            let mut handles = self.track.keys[i].handles[channel].unwrap_or_else(|| {
                let point = self.track.curves_looped(self.fit.smoothing, self.fit.wrap).points()[channel][i];
                Handles { left: point.left, right: point.right, aligned: false }
            });
            *if right { &mut handles.right } else { &mut handles.left } = offset;
            self.track.keys[i].handles[channel] = Some(handles);
        }
    }

    /// Where a key's two handles came out in line, moving one moves the other, as it would for
    /// someone who had drawn them that way.
    fn settle(&mut self) {
        for key in self.track.keys.iter_mut() {
            for (channel, handles) in key.handles.iter_mut().enumerate() {
                if let Some(handles) = handles {
                    let close = if (3..VALUE_CHANNEL).contains(&channel) { self.fit.degrees } else { self.fit.studs };
                    let run = handles.right[0].min(-handles.left[0]);
                    handles.aligned = (handle_slope(handles.left) - handle_slope(handles.right)).abs() * run < close;
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Animation {
    /// The keys of every rig's active animation, so everything that edits keys works on
    /// whichever one is showing. Other animations wait in `clips`.
    pub tracks: BTreeMap<BoneId, Track>,
    /// Every animation of every rig. `ensure_clips` makes sure each rig has one.
    #[serde(default)]
    pub clips: Vec<Clip>,
    /// The animation whose range and looping are in `start`, `end` and `looping`.
    #[serde(default)]
    pub shown: Option<usize>,
    /// From an older project file, until `flatten_layers` runs.
    #[serde(default, skip_serializing)]
    pub layers: Vec<Layer>,
    #[serde(default, skip_serializing)]
    pub active_layer: usize,
    pub start: FrameNumber,
    pub end: FrameNumber,
    pub fps: f32,
    pub looping: bool,
    /// The shown animation's curves wrap round its loop, see `Wrap`.
    #[serde(default)]
    pub smooth_loop: bool,
    /// Individual Animation Properties: each animation keeps its own frame rate and
    /// modifiers, in `Clip::fps` and `Clip::setup`, instead of sharing them. Saved with the
    /// project, and Preferences follows it, as with smoothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub separate: bool,
    pub smoothing: Smoothing,
    /// What a brand new key starts with.
    pub default_easing: Easing,
}

impl Default for Animation {
    fn default() -> Self {
        Self {
            tracks: BTreeMap::new(),
            clips: Vec::new(),
            shown: None,
            layers: Vec::new(),
            active_layer: 0,
            start: 0,
            end: 120,
            fps: 30.0,
            looping: true,
            smooth_loop: false,
            separate: false,
            smoothing: Smoothing::None,
            default_easing: Easing::default(),
        }
    }
}

impl Animation {
    /// Has every key of these bones hold until the next, in every animation.
    pub fn hold_keys(&mut self, bones: &[BoneId]) {
        for (bone, track) in self.tracks.iter_mut().chain(self.clips.iter_mut().flat_map(|c| &mut c.tracks)) {
            if bones.contains(bone) {
                *track = track.held().clone();
            }
        }
    }

    pub fn key_at(&self, bone: BoneId, frame: FrameNumber) -> Option<&Key> {
        self.tracks.get(&bone).and_then(|t| t.key_at(frame))
    }

    pub fn set_key(&mut self, bone: BoneId, frame: FrameNumber, pose: Xf) {
        self.set_key_full(bone, frame, pose, 1.0);
    }

    pub fn set_key_full(&mut self, bone: BoneId, frame: FrameNumber, pose: Xf, value: f32) {
        let easing = self.default_easing;
        self.tracks.entry(bone).or_default().set_key_full(frame, pose, value, easing);
    }

    pub fn sample(&self, bone: BoneId, frame: f32) -> Option<Xf> {
        self.tracks.get(&bone).and_then(|t| t.sample_with(frame, self.smoothing))
    }

    pub fn remove_key(&mut self, bone: BoneId, frame: FrameNumber) {
        if let Some(track) = self.tracks.get_mut(&bone) {
            track.remove(frame);
            if track.keys.is_empty() {
                self.tracks.remove(&bone);
            }
        }
    }

    /// Keys an edit made on `frame`. A bone's very first key can also store where it
    /// was on the start frame, so posing partway along animates toward the new pose
    /// instead of snapping the whole animation to it.
    /// Only the channels that changed are keyed, as Blender keys one axis at a time, and
    /// those are what this returns.
    pub fn record_edit(&mut self, bone: BoneId, frame: FrameNumber, before: Xf, after: Xf, value: f32, key_start_pose: bool) -> u8 {
        let changed = changed_channels((before, value), (after, value));
        let channels = if changed == 0 { ALL_CHANNELS } else { changed };
        let easing = self.default_easing;
        if key_start_pose && !self.tracks.contains_key(&bone) && frame != self.start {
            self.tracks.entry(bone).or_default().set_key_channels(self.start, before, value, easing, channels);
        }
        self.tracks.entry(bone).or_default().set_key_channels(frame, after, value, easing, channels);
        channels
    }

    /// With Smooth Loop on, a loop's last frame is its first come round again, so a key on each
    /// is one key. This is the frame of the other one, which a change to either goes to as well.
    pub fn loop_twin(&self, rig: RigId, bone: BoneId, frame: FrameNumber) -> Option<FrameNumber> {
        let wrap = self.wrap_of(rig)?;
        let other = match frame {
            f if f == wrap.start => wrap.end,
            f if f == wrap.end => wrap.start,
            _ => return None,
        };
        self.key_at(bone, other).map(|_| other)
    }

    /// Keys one channel on `frame` as `pose` and `value` have it. A key that's already there
    /// keeps the rest of what it holds.
    pub fn key_channel(&mut self, bone: BoneId, frame: FrameNumber, channel: usize, pose: Xf, value: f32) {
        let easing = self.default_easing;
        let track = self.tracks.entry(bone).or_default();
        let Some(index) = track.index(frame) else {
            track.set_key_channels(frame, pose, value, easing, 1 << channel);
            return;
        };
        let held = track.key_channels()[index];
        let angles = angles_near(pose.rot, [held[3], held[4], held[5]]);
        let shown = match channel {
            VALUE_CHANNEL => value,
            3..VALUE_CHANNEL => angles[channel - 3],
            axis => pose.pos[axis],
        };
        track.set_channel(index, channel, shown);
    }

    /// Takes one channel out of the key on `frame`, leaving the rest of it. A key with no
    /// channel left goes.
    pub fn drop_channel(&mut self, bone: BoneId, frame: FrameNumber, channel: usize) {
        let Some(track) = self.tracks.get_mut(&bone) else {
            return;
        };
        let Some(index) = track.index(frame).filter(|i| track.keys[*i].sets(channel)) else {
            return;
        };
        track.keys[index].channels &= !(1 << channel);
        if track.keys[index].channels == 0 {
            self.remove_key(bone, frame);
        }
    }

    /// Carries a change to some channels of a key on one end of a loop over to the other end's.
    pub fn close_loop(&mut self, rig: RigId, bone: BoneId, frame: FrameNumber, channels: u8) {
        let twin = self.loop_twin(rig, bone, frame);
        let (Some(twin), Some(track)) = (twin, self.tracks.get_mut(&bone)) else {
            return;
        };
        let (Some(from), Some(to)) = (track.index(frame), track.index(twin)) else {
            return;
        };
        let changed = track.keys[from];
        let key = &mut track.keys[to];
        for axis in (0..3).filter(|axis| channels & 1 << axis != 0) {
            key.pose.pos[axis] = changed.pose.pos[axis];
        }
        if channels & ROTATION_CHANNELS != 0 {
            key.pose.rot = changed.pose.rot;
        }
        if channels & 1 << VALUE_CHANNEL != 0 {
            key.value = changed.value;
        }
        key.channels |= channels;
    }

    /// Gives a key on one end of a loop the pose and handles it shows, for an edit that only
    /// changes part of it. The ends can have been keyed differently before Smooth Loop was on.
    pub fn refresh_loop_end(&mut self, rig: RigId, bone: BoneId, frame: FrameNumber) {
        let twin = self.loop_twin(rig, bone, frame);
        let (Some(twin), Some(track)) = (twin, self.tracks.get_mut(&bone)) else {
            return;
        };
        if let (Some(first), Some(last), Some(key)) = (track.index(frame.min(twin)), track.index(frame.max(twin)), track.index(frame)) {
            let shown = track.ends_joined(first, last);
            let key = &mut track.keys[key];
            (key.pose, key.value, key.handles) = (shown.pose, shown.value, shown.handles);
        }
    }

    /// Moves the key on `frame` from where `from` has the bone to where `to` does, and returns
    /// the channels that took. A direction nothing keys yet stays put the whole way through, so
    /// every other key takes that on first, or moving one would move them all.
    pub fn move_key(&mut self, bone: BoneId, frame: FrameNumber, from: Xf, to: Xf) -> u8 {
        let Some(track) = self.tracks.get_mut(&bone) else {
            return 0;
        };
        let moved = changed_channels((from, 0.0), (Xf::new(from.rot, to.pos), 0.0));
        let keyed = track.keys.iter().fold(0, |set, k| set | k.channels);
        for axis in (0..3).filter(|axis| moved & 1 << axis != 0) {
            for key in track.keys.iter_mut() {
                let place = if key.frame == frame { to.pos } else { from.pos };
                if key.frame == frame || keyed & 1 << axis == 0 {
                    key.pose.pos[axis] = place[axis];
                    key.channels |= 1 << axis;
                }
            }
        }
        moved
    }

    /// `move_key` for a bone that turns, and returns the channels that took.
    pub fn turn_key(&mut self, bone: BoneId, frame: FrameNumber, from: Quat, to: Quat) -> u8 {
        let Some(track) = self.tracks.get_mut(&bone) else {
            return 0;
        };
        let Some(index) = track.index(frame) else {
            return 0;
        };
        track.take_on(index, 3..6, &channels_near(from, &track.key_channels()[index]), self.smoothing, None);
        track.keys[index].pose.rot = to;
        ROTATION_CHANNELS
    }

    /// Bends the path through a key by one of its handles. The handle on the other side swings
    /// round to match, unless the two were broken apart or `bend` does that now. `shown` is the
    /// bone's pose, for channels nothing keys yet.
    pub fn bend_path(&mut self, rig: RigId, bone: BoneId, frame: FrameNumber, bend: Bend, shown: Xf) {
        let (smoothing, wrap, twin) = (self.smoothing, self.wrap_of(rig), self.loop_twin(rig, bone, frame));
        self.refresh_loop_end(rig, bone, frame);
        let Some(track) = self.tracks.get_mut(&bone) else {
            return;
        };
        let Some(index) = track.index(frame) else {
            return;
        };
        let held = channels_near(shown.rot, &track.key_channels()[index]);
        let shown: [f32; CHANNELS] = std::array::from_fn(|c| if c < 3 { shown.pos[c] } else { held[c] });
        let channels = bend.channel..bend.channel + 3;
        let bent = |c: &usize| bend.offset[c - bend.channel].abs() > 1e-5;
        for c in channels.clone().filter(bent) {
            track.take_on(index, c..c + 1, &shown, smoothing, wrap);
        }
        let other_run = track.path_handle(index, bend.channel, !bend.right, smoothing, wrap).0;
        let set: Vec<usize> = channels.filter(|c| track.keys[index].sets(*c)).collect();
        let aligned = !bend.alone && set.iter().all(|c| track.handle_mode(index, *c).unwrap_or(true));
        for index in [Some(index), twin.and_then(|f| track.index(f))].into_iter().flatten() {
            for c in &set {
                let point = track.curves_looped(smoothing, wrap).points()[*c][index];
                let offset = bend.offset[c - bend.channel];
                let sign = if bend.right { 1.0 } else { -1.0 };
                let moved = [sign * bend.run, offset];
                let mut other = if bend.right { point.left } else { point.right };
                if aligned {
                    other = [-sign * other_run, -offset * other_run / bend.run.max(1e-3)];
                }
                let (left, right) = if bend.right { (other, moved) } else { (moved, other) };
                track.keys[index].handles[*c] = Some(Handles { left, right, aligned });
            }
        }
    }

    /// Keys a bone as it's showing.
    pub fn key_shown(&mut self, bone: BoneId, frame: FrameNumber, pose: Xf, value: f32) {
        self.set_key_full(bone, frame, pose, value);
    }

    /// Keys a change as one step on `frame`, with `before` holding right up to it, for
    /// switches. Easing into a switch would drag the bone there over the frames before.
    pub fn key_step(&mut self, bone: BoneId, frame: FrameNumber, before: Xf, before_value: f32, after: Xf, after_value: f32) {
        let held = frame - 1;
        let earlier = self.tracks.get(&bone).and_then(|t| t.keys.first()).is_some_and(|k| k.frame < frame);
        if frame > self.start || earlier {
            if self.key_at(bone, held).is_none() {
                let (pose, value) = match self.tracks.get(&bone).and_then(|t| t.sample_full(held as f32, self.smoothing)) {
                    Some(keyed) => keyed,
                    None => (before, before_value),
                };
                self.set_key_full(bone, held, pose, value);
            }
            if let Some(track) = self.tracks.get_mut(&bone) {
                track.hold(held);
            }
        }
        self.key_shown(bone, frame, after, after_value);
    }

    /// Carries a switch forward through the bone's later keys, which were made for the
    /// old setting, as far as the next key that wasn't. Each key's pose turns by `change`,
    /// and it takes on the new value.
    pub fn carry_switch(&mut self, bone: BoneId, frame: FrameNumber, old_value: f32, new_value: f32, change: Xf) {
        if let Some(track) = self.tracks.get_mut(&bone) {
            let first = track.keys.partition_point(|k| k.frame <= frame);
            let count = track.keys[first..].iter().take_while(|k| (k.value - old_value).abs() < 1e-3).count();
            for key in track.keys[first..first + count].iter_mut() {
                key.pose = change * key.pose;
                key.value = new_value;
            }
        }
    }

    /// Takes a limb back to its own keys after `frame`, where it was changed from the first
    /// pose beside each bone to the second. A bone eases into its next key by itself. One
    /// without goes back along with the rest, and a limb keyed on nearly every frame, as an
    /// import is, gets a moment to do it in, since it would jump onto the next key otherwise.
    pub fn ease_back(&mut self, limb: &[(BoneId, Xf, Xf)], frame: FrameNumber) {
        let next = |a: &Self, bone: BoneId| a.tracks.get(&bone).and_then(|t| t.keys.get(t.keys.partition_point(|k| k.frame <= frame))).map(|k| k.frame);
        let Some(soonest) = limb.iter().filter_map(|(bone, ..)| next(self, *bone)).min() else {
            return;
        };
        let crowded = |next: FrameNumber| next <= frame + DENSE_KEYS;
        let over = ((self.fps * SETTLE).round() as FrameNumber).max(DENSE_KEYS + 1);
        let back = if crowded(soonest) { frame + over } else { soonest };
        for (bone, before, after) in limb {
            let Some(next) = next(self, *bone) else {
                let value = self.tracks.get(bone).and_then(|t| t.keys.last()).map_or(1.0, |k| k.value);
                self.set_key_full(*bone, back, *before, value);
                continue;
            };
            let Some(track) = self.tracks.get_mut(bone).filter(|_| crowded(next)) else {
                continue;
            };
            let (turn, slide) = ((after.rot * before.rot.inverse()).normalize(), after.pos - before.pos);
            for key in track.keys.iter_mut().filter(|k| k.frame > frame && k.frame < frame + over) {
                let t = (key.frame - frame) as f32 / over as f32;
                let left = 1.0 - t * t * (3.0 - 2.0 * t);
                key.pose = Xf::new((Quat::IDENTITY.slerp(turn, left) * key.pose.rot).normalize(), key.pose.pos + slide * left);
            }
        }
    }

    /// Sets the value of every key before `frame`, for a modifier added partway along,
    /// which shouldn't reach back into the keys already there.
    pub fn set_value_before(&mut self, bone: BoneId, frame: FrameNumber, value: f32) {
        if let Some(track) = self.tracks.get_mut(&bone) {
            let last = track.keys.partition_point(|k| k.frame < frame);
            track.keys[..last].iter_mut().for_each(|k| k.value = value);
        }
    }

    /// Gives every rig an animation if it has none yet. A rig's first one holds whatever
    /// keys it already has, and it starts with the range showing.
    pub fn ensure_clips(&mut self, scene: &Scene) {
        for (rig, details) in scene.rigs.iter().enumerate() {
            if !details.removed && !self.clips.iter().any(|c| c.rig == rig) {
                let clip = Clip { name: DEFAULT_CLIP_NAME.to_string(), rig, active: true, ..self.like_shown(rig) };
                self.clips.push(clip);
            }
        }
        self.follow_shown(scene);
    }

    /// A camera or shape never shows its own range, so its animations play the range,
    /// loop and Smooth Loop showing, as its frame rate already does.
    pub fn follow_shown(&mut self, scene: &Scene) {
        let shown = (self.start, self.end, self.looping, self.smooth_loop);
        for (index, clip) in self.clips.iter_mut().enumerate() {
            let single = scene.rigs.get(clip.rig).is_some_and(|r| r.kind.is_single());
            if single && Some(index) != self.shown {
                (clip.start, clip.end, clip.looping, clip.smooth_loop) = shown;
            }
        }
    }

    /// Every animation of a rig, as places in `clips`.
    pub fn clips_of(&self, rig: RigId) -> Vec<usize> {
        (0..self.clips.len()).filter(|i| self.clips[*i].rig == rig).collect()
    }

    pub fn active_clip(&self, rig: RigId) -> Option<usize> {
        self.clips.iter().position(|c| c.rig == rig && c.active)
    }

    /// A new animation with no keys, taking the range showing, and the frame rate too with
    /// `separate` on, so it starts out like the one being worked on.
    fn like_shown(&self, rig: RigId) -> Clip {
        Clip {
            name: String::new(),
            rig,
            start: self.start,
            end: self.end,
            looping: self.looping,
            smooth_loop: self.smooth_loop,
            active: false,
            tracks: BTreeMap::new(),
            fps: self.separate.then_some(self.fps),
            setup: None,
            priority: Priority::default(),
            markers: Vec::new(),
            preview: None,
            published: None,
        }
    }

    /// Takes on what `now` knows of where each animation is on Roblox, which undo can't change.
    /// One that was renamed since is still at the same place in the list.
    pub fn keep_published(&mut self, now: &Animation) {
        let same_list = self.clips.len() == now.clips.len();
        for (index, clip) in self.clips.iter_mut().enumerate() {
            let named = now.clips.iter().find(|c| c.rig == clip.rig && c.name == clip.name);
            let placed = || now.clips.get(index).filter(|c| same_list && c.rig == clip.rig);
            if let Some(known) = named.or_else(placed) {
                clip.published = known.published;
            }
        }
    }

    /// The markers of the animation showing.
    pub fn markers(&self) -> &[Marker] {
        self.shown.and_then(|i| self.clips.get(i)).map_or(&[], |c| c.markers.as_slice())
    }

    pub fn markers_mut(&mut self) -> Option<&mut Vec<Marker>> {
        self.shown.and_then(|i| self.clips.get_mut(i)).map(|c| &mut c.markers)
    }

    /// Adds a marker to the animation showing, last in the list.
    pub fn add_marker(&mut self, frame: FrameNumber, name: &str) -> Option<usize> {
        let markers = self.markers_mut()?;
        markers.push(Marker { frame, name: name.to_string(), value: String::new() });
        Some(markers.len() - 1)
    }

    /// The priority of the animation showing.
    pub fn priority(&self) -> Priority {
        self.shown.and_then(|i| self.clips.get(i)).map_or_else(Priority::default, |c| c.priority)
    }

    pub fn set_priority(&mut self, priority: Priority) {
        if let Some(clip) = self.shown.and_then(|i| self.clips.get_mut(i)) {
            clip.priority = priority;
        }
    }

    /// Smart Timeline: ends the animation showing on its last key. One without two keys apart
    /// has no length to go by, so its end stays. Returns whether the end moved.
    pub fn end_on_last_key(&mut self, scene: &Scene) -> bool {
        let Some(rig) = self.shown.and_then(|i| self.clips.get(i)).map(|c| c.rig) else {
            return false;
        };
        let tracks = self.tracks.iter().filter(|(bone, _)| scene.bones.get(**bone).is_some_and(|b| b.rig == rig));
        let last = tracks.flat_map(|(_, track)| track.keys.iter().map(|k| k.frame)).max();
        match last.filter(|last| *last > self.start && *last != self.end) {
            Some(last) => {
                self.end = last;
                true
            }
            None => false,
        }
    }

    /// The preview range of the animation showing.
    pub fn preview(&self) -> Option<(FrameNumber, FrameNumber)> {
        self.shown.and_then(|i| self.clips.get(i)).and_then(|c| c.preview)
    }

    /// Sets or clears the preview range. One with no length is none at all.
    pub fn set_preview(&mut self, range: Option<(FrameNumber, FrameNumber)>) {
        if let Some(clip) = self.shown.and_then(|i| self.clips.get_mut(i)) {
            clip.preview = range.filter(|(start, end)| end > start);
        }
    }

    /// The first and last frame that play: the preview range, or the whole animation.
    pub fn played_range(&self) -> (FrameNumber, FrameNumber) {
        self.preview().unwrap_or((self.start, self.end))
    }

    /// Playing goes round again at the end. A preview range always does, since it's there to
    /// be watched over and over.
    pub fn goes_round(&self) -> bool {
        self.looping || self.preview().is_some()
    }

    /// Puts what's being edited back on the animation it belongs to.
    pub fn store_range(&mut self) {
        let fps = self.separate.then_some(self.fps);
        if let Some(clip) = self.shown.and_then(|i| self.clips.get_mut(i)) {
            clip.start = self.start;
            clip.end = self.end;
            clip.looping = self.looping;
            clip.smooth_loop = self.smooth_loop;
            if fps.is_some() {
                clip.fps = fps;
            }
        }
    }

    /// Makes this animation's range the one being shown and edited, and its frame rate
    /// with `separate` on.
    pub fn show_clip(&mut self, index: usize) {
        if self.shown == Some(index) {
            return;
        }
        self.store_range();
        let clip = &self.clips[index];
        (self.start, self.end, self.looping, self.smooth_loop) = (clip.start, clip.end, clip.looping, clip.smooth_loop);
        if let Some(fps) = clip.fps.filter(|_| self.separate) {
            self.fps = fps;
        }
        self.shown = Some(index);
    }

    /// Makes this the animation its rig plays, with its own modifiers when `separate` is
    /// on. The ones there now are kept on the animation that was playing.
    pub fn switch_clip(&mut self, scene: &mut Scene, index: usize) {
        let rig = self.clips[index].rig;
        let old = self.active_clip(rig);
        if old == Some(index) {
            return;
        }
        self.set_active_clip(scene, index);
        if !self.separate {
            return;
        }
        if let Some(old) = old {
            self.clips[old].setup = Some(modifiers::setup_of(scene, rig));
        }
        if let Some(setup) = self.clips[index].setup.take() {
            modifiers::use_setup(scene, rig, &setup);
        }
    }

    /// Turns Individual Animation Properties on or off. Turning it on starts every
    /// animation with the frame rate and modifiers there now. Turning it off has every
    /// animation share the ones showing, and the others' own are let go.
    pub fn set_separate(&mut self, scene: &Scene, on: bool) {
        if self.separate == on {
            return;
        }
        self.store_range();
        self.separate = on;
        for clip in &mut self.clips {
            // A camera or shape never shows its own range, so it plays at what's showing.
            let single = scene.rigs.get(clip.rig).is_none_or(|r| r.kind.is_single());
            clip.fps = (on && !single).then_some(self.fps);
            // Built from the scene as it is, so there's nothing stale to bring back later.
            clip.setup = (on && !clip.active).then(|| modifiers::setup_of(scene, clip.rig));
        }
    }

    /// Makes this the animation its rig plays, moving keys only. Everything outside tests
    /// goes through `switch_clip`, which brings the animation's own modifiers too.
    /// Keys are moved, not copied, so everything that edits `tracks` is working on this
    /// animation from now on.
    pub fn set_active_clip(&mut self, scene: &Scene, index: usize) {
        let rig = self.clips[index].rig;
        if let Some(old) = self.active_clip(rig) {
            if old == index {
                return;
            }
            let bones: Vec<BoneId> = self.tracks.keys().copied().filter(|b| scene.bones[*b].rig == rig).collect();
            for bone in bones {
                if let Some(track) = self.tracks.remove(&bone) {
                    self.clips[old].tracks.insert(bone, track);
                }
            }
            self.clips[old].active = false;
        }
        let waiting = std::mem::take(&mut self.clips[index].tracks);
        self.tracks.extend(waiting);
        self.clips[index].active = true;
    }

    /// A name no other animation of this rig has, since Roblox's list goes by name.
    pub fn unused_clip_name(&self, rig: RigId, wanted: &str, except: Option<usize>) -> String {
        let wanted = wanted.trim();
        let wanted = if wanted.is_empty() { DEFAULT_CLIP_NAME } else { wanted };
        let taken = |name: &str| (0..self.clips.len()).any(|i| Some(i) != except && self.clips[i].rig == rig && self.clips[i].name == name);
        if !taken(wanted) {
            return wanted.to_string();
        }
        // "Walk 2" goes on to "Walk 3", not "Walk 2 2".
        let stem = match wanted.rsplit_once(' ') {
            Some((stem, number)) if !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()) => stem,
            _ => wanted,
        };
        (2..).map(|n| format!("{stem} {n}")).find(|name| !taken(name)).expect("there's always another number")
    }

    /// Adds an empty animation, with the range showing. With `separate` on it takes the
    /// frame rate showing too, and the modifiers its rig has when it starts playing.
    /// Returns where it went.
    pub fn add_clip(&mut self, rig: RigId) -> usize {
        let name = self.unused_clip_name(rig, DEFAULT_CLIP_NAME, None);
        let clip = Clip { name, ..self.like_shown(rig) };
        self.clips.push(clip);
        self.clips.len() - 1
    }

    /// Adds an animation that already has keys, like one read from a file. It's what the
    /// rig plays if the rig has nothing else yet. Returns where it went.
    pub fn add_keyed_clip(&mut self, rig: RigId, name: &str, end: FrameNumber, looping: bool, tracks: BTreeMap<BoneId, Track>) -> usize {
        let name = self.unused_clip_name(rig, name, None);
        let active = self.active_clip(rig).is_none();
        // Its keys were placed at the frame rate showing, so that's its own.
        let mut clip = Clip { name, start: 0, end, looping, smooth_loop: false, active, ..self.like_shown(rig) };
        if active {
            self.tracks.extend(tracks);
        } else {
            clip.tracks = tracks;
        }
        self.clips.push(clip);
        self.clips.len() - 1
    }

    /// One animation's keys, wherever they're being kept.
    fn clip_tracks(&self, scene: &Scene, index: usize) -> BTreeMap<BoneId, Track> {
        let clip = &self.clips[index];
        if clip.active {
            self.tracks.iter().filter(|(bone, _)| scene.bones[**bone].rig == clip.rig).map(|(bone, track)| (*bone, track.clone())).collect()
        } else {
            clip.tracks.clone()
        }
    }

    /// Adds a copy of an animation, which shares its keys until one of them changes.
    pub fn duplicate_clip(&mut self, scene: &Scene, index: usize) -> usize {
        self.store_range();
        let tracks = self.clip_tracks(scene, index);
        let source = &self.clips[index];
        let name = self.unused_clip_name(source.rig, &source.name, None);
        let copy = Clip { name, tracks, active: false, published: None, ..source.clone() };
        self.clips.push(copy);
        self.clips.len() - 1
    }

    /// Adds an animation to another rig with everything but the keys and modifiers of this
    /// one, which are only any use on its own rig. See `retarget.rs` for the keys.
    pub fn add_clip_like(&mut self, index: usize, rig: RigId, tracks: BTreeMap<BoneId, Track>) -> usize {
        self.store_range();
        let source = &self.clips[index];
        let name = self.unused_clip_name(rig, &source.name, None);
        let clip = Clip { name, rig, tracks, active: false, setup: None, published: None, ..source.clone() };
        self.clips.push(clip);
        self.clips.len() - 1
    }

    /// Has a rig play an animation that was just brought in for it, and drops the empty one
    /// every rig starts with.
    pub fn play_added_clip(&mut self, scene: &mut Scene, index: usize) {
        let rig = self.clips[index].rig;
        let old = self.active_clip(rig);
        self.switch_clip(scene, index);
        self.rest_unkeyed(scene, rig);
        let untouched = |clip: &Clip| clip.tracks.is_empty() && clip.markers.is_empty();
        if let Some(old) = old.filter(|old| *old != index && self.clips_of(rig).len() == 2 && untouched(&self.clips[*old])) {
            self.remove_clip(scene, old);
        }
    }

    /// Takes an animation and its keys away. A rig always keeps one, and if this was the
    /// one playing, the next one takes over, with its own modifiers. Returns false when
    /// it's the rig's last.
    pub fn remove_clip(&mut self, scene: &mut Scene, index: usize) -> bool {
        let rig = self.clips[index].rig;
        let siblings = self.clips_of(rig);
        if siblings.len() < 2 {
            return false;
        }
        if self.clips[index].active {
            let next = siblings.iter().copied().find(|i| *i > index).or(siblings.iter().copied().rfind(|i| *i < index)).expect("there are at least two");
            self.switch_clip(scene, next);
            if self.shown == Some(index) {
                self.show_clip(next);
            }
        }
        self.clips.remove(index);
        self.shown = match self.shown {
            Some(shown) if shown > index => Some(shown - 1),
            Some(shown) if shown == index => None,
            other => other,
        };
        true
    }

    /// A copy with this animation the one playing and showing, for looking at it without
    /// switching to it. `world` is a copy of the scene, which takes the animation's own
    /// modifiers with `separate` on.
    pub fn playing_clip(&self, world: &mut Scene, index: usize) -> Animation {
        let mut playing = self.clone();
        playing.store_range();
        playing.switch_clip(world, index);
        playing.show_clip(index);
        // A camera or shape goes along with what's showing, as it does in Kaye.
        if world.rigs[self.clips[index].rig].kind.is_single() {
            playing.fps = self.fps;
            (playing.start, playing.end, playing.looping, playing.smooth_loop) = (self.start, self.end, self.looping, self.smooth_loop);
        }
        playing
    }

    /// Bones this rig's animation doesn't key go back to where they sit with no pose, so
    /// one animation's pose doesn't show through in another. That takes in a bone keyed
    /// on only some channels, since the rest come from where it sits. A camera or a
    /// spawned shape keeps its pose, since that's where it was put.
    /// An effect's numbers, a modifier's and Lighting's are settings until they're keyed.
    pub fn rest_unkeyed(&self, scene: &mut Scene, rig: RigId) {
        for bone in scene.rigs[rig].bones.clone() {
            let kind = scene.bones[bone].kind;
            let keyed = self.tracks.get(&bone).is_some_and(|t| t.keys.iter().fold(0, |set, k| set | k.channels) & ALL_CHANNELS == ALL_CHANNELS);
            let settings = matches!(kind, BoneKind::Effect(_) | BoneKind::Dial | BoneKind::Setting(_) | BoneKind::Instance(_)) || kind.is_lighting();
            if (kind.is_joint() || kind.is_control()) && !settings && !keyed {
                scene.bones[bone].pose = Xf::IDENTITY;
                scene.bones[bone].value = 1.0;
            }
        }
    }

    /// One layer's keys, wherever they're being kept.
    fn layer_tracks(&self, index: usize) -> &BTreeMap<BoneId, Track> {
        if index == self.active_layer { &self.tracks } else { &self.layers[index].tracks }
    }

    /// Every bone with keys in any animation.
    pub fn keyed_bones(&self) -> BTreeSet<BoneId> {
        self.all_tracks().map(|(bone, _)| *bone).collect()
    }

    /// Every key in every animation, for looking over a whole project.
    pub fn all_tracks(&self) -> impl Iterator<Item = (&BoneId, &Track)> {
        self.tracks.iter().chain(self.clips.iter().flat_map(|c| c.tracks.iter()))
    }

    /// Brings an older project's layers down into one set of keys that plays the same.
    pub fn flatten_layers(&mut self) {
        while self.layers.len() > 1 {
            self.merge_down(self.layers.len() - 1);
        }
        self.layers.clear();
        self.active_layer = 0;
    }

    fn set_active_layer(&mut self, index: usize) {
        if index == self.active_layer || index >= self.layers.len() {
            return;
        }
        std::mem::swap(&mut self.tracks, &mut self.layers[self.active_layer].tracks);
        self.active_layer = index;
        std::mem::swap(&mut self.tracks, &mut self.layers[index].tracks);
    }

    /// Takes a layer and its keys away. The base layer stays.
    fn remove_layer(&mut self, index: usize) {
        if index == 0 || index >= self.layers.len() {
            return;
        }
        if index == self.active_layer {
            self.set_active_layer(index - 1);
        } else if index < self.active_layer {
            self.active_layer -= 1;
        }
        self.layers.remove(index);
        if self.layers.len() == 1 {
            self.layers.clear();
        }
    }

    /// Flattens a layer into the one under it, leaving what plays as it was. The result
    /// keeps both layers' keys, then gets more only where the curves between them need it
    /// to stay true, so it stays something a person can edit. The weights and hidden
    /// states go into the keys, which leaves the merged layer at full weight and showing.
    fn merge_down(&mut self, index: usize) {
        if index == 0 || index >= self.layers.len() {
            return;
        }
        let below = index - 1;
        let bones: BTreeSet<BoneId> = self.layer_tracks(below).keys().chain(self.layer_tracks(index).keys()).copied().collect();
        let merged: BTreeMap<BoneId, Track> = bones.into_iter().map(|bone| (bone, self.merged_track(bone, below, index))).collect();
        if below == self.active_layer {
            self.tracks = merged;
        } else {
            self.layers[below].tracks = merged;
        }
        self.layers[below].weight = 1.0;
        self.layers[below].muted = false;
        self.remove_layer(index);
    }

    /// What two neighboring layers come to together, as keys for the lower one.
    fn merged_track(&self, bone: BoneId, below: usize, index: usize) -> Track {
        let wanted = |frame: f32| -> (Xf, f32) {
            let lower = if below == 0 { self.base_at(bone, frame) } else { self.layer_change(below, bone, frame) };
            let (pose, value) = lower.unwrap_or((Xf::IDENTITY, 0.0));
            let (change, added) = self.layer_change(index, bone, frame).unwrap_or((Xf::IDENTITY, 0.0));
            (pose * change, value + added)
        };
        let (lower, upper) = (self.layer_tracks(below).get(&bone), self.layer_tracks(index).get(&bone));
        // Where both have a key, the lower layer's easing stays.
        let on: BTreeMap<FrameNumber, Easing> = [upper, lower].into_iter().flatten().flat_map(|t| t.keys.iter().map(|k| (k.frame, k.easing))).collect();
        let (Some(first), Some(last)) = (on.keys().next().copied(), on.keys().next_back().copied()) else {
            return Track::default();
        };
        let motion: Vec<(Xf, f32)> = (first..=last).map(|frame| wanted(frame as f32)).collect();
        // A hundredth of a stud or a tenth of a degree, each small enough not to be seen.
        follow_motion(first, &motion, &on, Fit { studs: 0.01, degrees: 0.1, smoothing: self.smoothing, wrap: None })
    }

    /// What one layer adds to a bone at this point in time.
    fn layer_change(&self, index: usize, bone: BoneId, frame: f32) -> Option<(Xf, f32)> {
        let layer = &self.layers[index];
        if layer.muted {
            return None;
        }
        let (change, value) = self.layer_tracks(index).get(&bone)?.sample_full(frame, self.smoothing)?;
        Some((weighted(change, layer.weight), value * layer.weight))
    }

    /// The base layer's keys at this point in time.
    fn base_at(&self, bone: BoneId, frame: f32) -> Option<(Xf, f32)> {
        self.layer_tracks(0).get(&bone).and_then(|t| t.sample_full(frame, self.smoothing))
    }

    /// Poses every keyed bone for this point in time. Bones with no keys keep
    /// whatever pose they have.
    pub fn apply(&self, scene: &mut Scene, frame: f32) {
        self.pose(scene, frame, false);
    }

    /// `apply`, with every pose held until the next key, for looking at the poses without
    /// the motion between them. The keys themselves don't change.
    pub fn apply_held(&self, scene: &mut Scene, frame: f32) {
        self.pose(scene, frame, true);
    }

    /// When each rig with something that goes by the moment starts and starts over.
    fn clock_for(&self, scene: &Scene) -> Clock {
        let mut rigs: Vec<RigId> = scene.modifiers.iter().filter(|m| matches!(m.kind, ModifierKind::Shake(_) | ModifierKind::Mover(_))).map(|m| scene.bones[m.bone].rig).collect();
        rigs.sort_unstable();
        rigs.dedup();
        let turn = |rig| {
            let (start, end) = self.range_of(rig);
            Turn { rig, start, round: (self.loops(rig) && end > start).then_some(end - start) }
        };
        Clock { fps: self.fps, rigs: rigs.into_iter().map(turn).collect() }
    }

    fn pose(&self, scene: &mut Scene, frame: f32, held: bool) {
        // Each rig's curves wrap round its own animation's loop.
        let mut wraps: Vec<(RigId, Option<Wrap>)> = Vec::new();
        for (bone, track) in &self.tracks {
            let rig = scene.bones[*bone].rig;
            let wrap = match wraps.iter().find(|(r, _)| *r == rig) {
                Some((_, wrap)) => *wrap,
                None => {
                    let wrap = self.wrap_of(rig);
                    wraps.push((rig, wrap));
                    wrap
                }
            };
            let own = (scene.bones[*bone].pose, scene.bones[*bone].value);
            let steps = matches!(scene.bones[*bone].kind, BoneKind::Setting(prop) if prop.steps());
            let track = if held || steps { track.held() } else { track };
            if let Some((pose, value)) = track.sample_looped(frame, self.smoothing, own, wrap) {
                scene.bones[*bone].pose = pose;
                scene.bones[*bone].value = value;
            }
        }
        scene.dynamics.frame = frame;
        scene.dynamics.clock = self.clock_for(scene);
        scene.evaluate();
    }

    /// The range, Loop and Smooth Loop a rig's active animation plays with, which are the
    /// ones showing for the rig in focus.
    fn playing_of(&self, rig: RigId) -> (FrameNumber, FrameNumber, bool, bool) {
        match self.active_clip(rig).filter(|c| Some(*c) != self.shown).map(|c| &self.clips[c]) {
            Some(c) => (c.start, c.end, c.looping, c.smooth_loop),
            None => (self.start, self.end, self.looping, self.smooth_loop),
        }
    }

    /// Where a rig's curves wrap, when its animation loops with Smooth Loop on.
    pub fn wrap_of(&self, rig: RigId) -> Option<Wrap> {
        let (start, end, looping, smooth) = self.playing_of(rig);
        (looping && smooth && end > start).then_some(Wrap { start, end })
    }

    /// The frames a rig's active animation plays.
    pub fn range_of(&self, rig: RigId) -> (FrameNumber, FrameNumber) {
        let (start, end, ..) = self.playing_of(rig);
        (start, end)
    }

    /// Whether a rig's active animation goes round again at its end.
    pub fn loops(&self, rig: RigId) -> bool {
        self.playing_of(rig).2
    }

    /// A bone's curves as they play, wrapping round its rig's loop with Smooth Loop on.
    pub fn curves_of<'a>(&self, scene: &Scene, bone: BoneId, track: &'a Track) -> Curves<'a> {
        track.curves_looped(self.smoothing, self.wrap_of(scene.bones[bone].rig))
    }

    /// Takes a bone out of every animation, along with any of their own modifiers that
    /// needed it.
    pub fn forget_bone(&mut self, bone: BoneId) {
        self.tracks.remove(&bone);
        self.clips.iter_mut().for_each(|c| {
            c.tracks.remove(&bone);
            if let Some(setup) = &mut c.setup {
                for control in setup.forget(bone) {
                    c.tracks.remove(&control);
                }
            }
        });
    }

    /// Takes a deleted bone out of the animations. With `separate` on, a target or pole
    /// only goes from the animation playing, since the others keep modifiers of their own.
    pub fn forget_gone(&mut self, scene: &Scene, bone: BoneId) {
        let b = &scene.bones[bone];
        if self.separate && b.kind.comes_with_a_modifier() && !scene.rigs[b.rig].removed {
            self.tracks.remove(&bone);
        } else {
            self.forget_bone(bone);
        }
    }

    /// A copy with these keys shifted in time. A moved key replaces any key already
    /// on the frame it lands on.
    pub fn moved(&self, keys: &HashSet<KeyId>, delta: FrameNumber) -> Animation {
        let mut out = self.clone();
        let mut lifted = Vec::with_capacity(keys.len());
        for (bone, frame) in keys {
            if let Some(track) = out.tracks.get_mut(bone) {
                if let Some(key) = track.remove(*frame) {
                    lifted.push((*bone, key));
                }
            }
        }
        for (bone, mut key) in lifted {
            key.frame += delta;
            out.tracks.entry(bone).or_default().insert(key);
        }
        out.tracks.retain(|_, t| !t.keys.is_empty());
        out
    }

    /// Every frame holding a key on any of these bones.
    pub fn key_frames(&self, bones: &[BoneId]) -> BTreeSet<FrameNumber> {
        bones
            .iter()
            .filter_map(|b| self.tracks.get(b))
            .flat_map(|t| t.keys.iter().map(|k| k.frame))
            .collect()
    }

    /// Moves time forward. Returns the new frame and whether playback continues.
    pub fn advance(&self, frame: f32, seconds: f32) -> (f32, bool) {
        let (start, end) = self.played_range();
        let (start, end) = (start as f32, end as f32);
        let next = frame.max(start) + seconds * self.fps;
        if next <= end {
            (next, true)
        } else if self.goes_round() && end > start {
            (start + (next - start) % (end - start), true)
        } else {
            (end, false)
        }
    }
}
