//! Reads CurveAnimations, the other way Roblox saves an animation, into Kaye's own keys.
//! Studio's Curve Editor makes them: each axis of a joint has a curve of its own, and a
//! rotation is three more of those, or one curve of whole turns. `sequences.rs` puts the
//! result on a rig, and like it this has no interface code.
//!
//! Roblox doesn't document `ValuesAndTimes`, which holds a curve's keys. The layout here comes
//! from files Studio wrote, and how the keys play from what its `GetValueAtTime` gave back.

use std::collections::{BTreeMap, BTreeSet};

use glam::{DQuat, EulerRot, Quat, Vec3};
use rbx_dom_weak::{Instance, WeakDom};
use rbx_types::Variant;
use ustr::ustr;

use crate::animation::{ALL_CHANNELS, CHANNELS, EaseStyle, Easing, FrameNumber, Handles, Key, KeyKind, Keys, Priority, Smoothing, Track};
use crate::import::{bool_prop, enum_prop};
use crate::math::Xf;
use crate::sequences::{Keyframe, LONGEST, Sequence, children};

const TICKS_A_SECOND: f32 = 2400.0;
/// What `ValuesAndTimes` starts with, for each kind of curve.
const FLOAT_VERSION: u32 = 2;
const TURN_VERSION: u32 = 1;
const MARKER_VERSION: u32 = 2;
const TIMES_VERSION: u32 = 1;

/// `Enum.RotationOrder`, each with the axes in the order they turn.
const ORDERS: [(EulerRot, [usize; 3]); 6] = [
    (EulerRot::XYZ, [0, 1, 2]),
    (EulerRot::XZY, [0, 2, 1]),
    (EulerRot::YZX, [1, 2, 0]),
    (EulerRot::YXZ, [1, 0, 2]),
    (EulerRot::ZXY, [2, 0, 1]),
    (EulerRot::ZYX, [2, 1, 0]),
];

/// The smallest change that counts as one, in studs or degrees.
const STILL: f32 = 1e-4;
/// Kaye reads a key's angles as the ones nearest the key before, so keys next to each other
/// can't be further apart than this.
const WIDEST: f32 = 60.0;
/// How far angle curves can be from the rotation they follow, in degrees.
const CLOSE: f64 = 0.05;
/// The heights of an even span's two handles.
const STRAIGHT: [f32; 2] = [1.0 / 3.0, 2.0 / 3.0];

/// `Enum.KeyInterpolationMode`, which is how a key gets to the next one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Constant,
    Linear,
    Cubic,
}

/// One key of a curve as it's saved. The tangents are slopes: how much the value changes in
/// a second, or for a whole turn, how much of the way to the next key.
#[derive(Clone, Copy, Debug)]
struct SavedKey<V> {
    time: f32,
    value: V,
    left: f32,
    right: f32,
    mode: Mode,
}

type SavedAxes = [Vec<SavedKey<f32>>; 3];

#[derive(Clone, Debug)]
enum Rotation {
    /// Angles in radians, and which of `ORDERS` they turn in.
    Angles(SavedAxes, usize),
    Turns(Vec<SavedKey<Quat>>),
}

/// What one Folder of a CurveAnimation moves. They nest, and are named, as Poses are.
#[derive(Clone, Debug)]
pub struct CurveRow {
    pub name: String,
    pub parent: Option<String>,
    position: SavedAxes,
    rotation: Option<Rotation>,
}

impl CurveRow {
    fn moves(&self) -> bool {
        self.position.iter().any(|keys| !keys.is_empty()) || self.rotation.is_some()
    }

    /// When each of its keys is, in seconds.
    pub(crate) fn times(&self) -> Vec<f32> {
        let mut times: Vec<f32> = self.position.iter().flatten().map(|k| k.time).collect();
        match &self.rotation {
            Some(Rotation::Angles(angles, _)) => times.extend(angles.iter().flatten().map(|k| k.time)),
            Some(Rotation::Turns(turns)) => times.extend(turns.iter().map(|k| k.time)),
            None => {}
        }
        times
    }
}

/// Reads a curve's bytes from the front, a number at a time.
struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk::<N>()?;
        self.0 = rest;
        Some(*head)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take::<1>().map(|[b]| b)
    }

    fn whole(&mut self) -> Option<u32> {
        self.take().map(u32::from_le_bytes)
    }

    fn number(&mut self) -> Option<f32> {
        self.take().map(f32::from_le_bytes)
    }

    /// Text that ends with a zero.
    fn text(&mut self) -> Option<String> {
        let end = self.0.iter().position(|b| *b == 0)?;
        let text = String::from_utf8_lossy(&self.0[..end]).into_owned();
        self.0 = &self.0[end + 1..];
        Some(text)
    }

    fn mode(&mut self) -> Option<Mode> {
        // A whole turn's has two more bits set, for how its rotation is written.
        match self.byte()? & 0b11 {
            0 => Some(Mode::Constant),
            1 => Some(Mode::Linear),
            2 => Some(Mode::Cubic),
            _ => None,
        }
    }

    /// How many keys there are, if they're in the layout this can read.
    fn start(&mut self, version: u32) -> Option<u32> {
        if self.whole()? == version { self.whole() } else { None }
    }

    /// The keys' times, in seconds, which come after all of them.
    fn times(&mut self, count: u32) -> Option<Vec<f32>> {
        if self.start(TIMES_VERSION)? != count {
            return None;
        }
        (0..count).map(|_| self.whole().map(|ticks| (ticks as i32 as f32 / TICKS_A_SECOND).max(0.0))).collect()
    }
}

/// `None` for a curve that isn't a string of bytes at all.
fn bytes_of(curve: &Instance) -> Option<Bytes<'_>> {
    match curve.properties.get(&ustr("ValuesAndTimes")) {
        Some(Variant::BinaryString(bytes)) => Some(Bytes(bytes.as_ref())),
        None => Some(Bytes(&[])),
        _ => None,
    }
}

/// Puts a curve's times to its keys and keeps the ones Kaye can use, in order.
fn timed<V>(mut keys: Vec<SavedKey<V>>, times: Vec<f32>, fits: impl Fn(&V) -> bool) -> Vec<SavedKey<V>> {
    for (key, time) in keys.iter_mut().zip(times) {
        key.time = time;
        key.left = if key.left.is_finite() { key.left } else { 0.0 };
        key.right = if key.right.is_finite() { key.right } else { 0.0 };
    }
    keys.retain(|k| k.time <= LONGEST && fits(&k.value));
    keys.sort_by(|a, b| a.time.total_cmp(&b.time));
    keys
}

/// A FloatCurve's keys, or `None` if they're saved in a way Kaye doesn't know.
fn float_curve(curve: &Instance) -> Option<Vec<SavedKey<f32>>> {
    let mut bytes = bytes_of(curve)?;
    if bytes.0.is_empty() {
        return Some(Vec::new());
    }
    let count = bytes.start(FLOAT_VERSION)?;
    let mut keys = Vec::new();
    for _ in 0..count {
        let mode = bytes.mode()?;
        // Which tangents were set by hand. The ones that weren't are still stored as what
        // Studio plays them with, so it makes no difference.
        bytes.byte()?;
        keys.push(SavedKey { time: 0.0, value: bytes.number()?, left: bytes.number()?, right: bytes.number()?, mode });
    }
    let times = bytes.times(count)?;
    Some(timed(keys, times, |v| v.is_finite()))
}

fn rotation_curve(curve: &Instance) -> Option<Vec<SavedKey<Quat>>> {
    let mut bytes = bytes_of(curve)?;
    if bytes.0.is_empty() {
        return Some(Vec::new());
    }
    let count = bytes.start(TURN_VERSION)?;
    let mut keys = Vec::new();
    for _ in 0..count {
        let mode = bytes.mode()?;
        let value = Quat::from_xyzw(bytes.number()?, bytes.number()?, bytes.number()?, bytes.number()?);
        keys.push(SavedKey { time: 0.0, value, left: bytes.number()?, right: bytes.number()?, mode });
    }
    let times = bytes.times(count)?;
    let mut keys = timed(keys, times, |v| v.is_finite() && v.length_squared() > 1e-6);
    keys.iter_mut().for_each(|k| k.value = k.value.normalize());
    Some(keys)
}

fn marker_curve(curve: &Instance) -> Option<Vec<(f32, String)>> {
    let mut bytes = bytes_of(curve)?;
    if bytes.0.is_empty() {
        return Some(Vec::new());
    }
    let count = bytes.start(MARKER_VERSION)?;
    let values: Vec<String> = (0..count).map(|_| bytes.text()).collect::<Option<_>>()?;
    Some(bytes.times(count)?.into_iter().zip(values).filter(|(time, _)| *time <= LONGEST).collect())
}

#[derive(Default)]
struct Reading {
    rows: Vec<CurveRow>,
    markers: Vec<Keyframe>,
    unreadable: usize,
}

impl Reading {
    /// The X, Y and Z curves under a Vector3Curve or EulerRotationCurve.
    fn axes(&mut self, dom: &WeakDom, curves: &Instance) -> SavedAxes {
        let mut axes = SavedAxes::default();
        for curve in children(dom, curves).filter(|c| c.class == "FloatCurve") {
            let Some(axis) = ["X", "Y", "Z"].iter().position(|name| curve.name == *name) else { continue };
            match float_curve(curve) {
                Some(keys) => axes[axis] = keys,
                None => self.unreadable += 1,
            }
        }
        axes
    }

    fn read(&mut self, dom: &WeakDom, inst: &Instance, parent: Option<&str>) {
        match inst.class.as_str() {
            "Folder" => {
                let mut row = CurveRow { name: inst.name.clone(), parent: parent.map(str::to_owned), position: SavedAxes::default(), rotation: None };
                for child in children(dom, inst) {
                    match (child.class.as_str(), child.name.as_str()) {
                        ("Vector3Curve", "Position") => row.position = self.axes(dom, child),
                        ("EulerRotationCurve", "Rotation") => {
                            let order = enum_prop(child, "RotationOrder").map_or(0, |o| o as usize).min(ORDERS.len() - 1);
                            let angles = self.axes(dom, child);
                            row.rotation = angles.iter().any(|keys| !keys.is_empty()).then_some(Rotation::Angles(angles, order));
                        }
                        ("RotationCurve", "Rotation") => match rotation_curve(child) {
                            Some(turns) => row.rotation = (!turns.is_empty()).then_some(Rotation::Turns(turns)),
                            None => self.unreadable += 1,
                        },
                        _ => self.read(dom, child, Some(&inst.name)),
                    }
                }
                if row.moves() {
                    self.rows.push(row);
                }
            }
            // Its name is what `GetMarkerReachedSignal` waits for, and each key's text is the
            // value it passes along.
            "MarkerCurve" => match marker_curve(inst) {
                Some(markers) => self.markers.extend(markers.into_iter().map(|(time, value)| Keyframe { time, poses: Vec::new(), markers: vec![(inst.name.clone(), value)] })),
                None => self.unreadable += 1,
            },
            _ => {}
        }
    }
}

pub fn read(dom: &WeakDom, animation: &Instance) -> Sequence {
    let mut reading = Reading::default();
    for child in children(dom, animation) {
        reading.read(dom, child, None);
    }
    Sequence {
        name: animation.name.clone(),
        looping: bool_prop(animation, "Loop").unwrap_or(true),
        priority: enum_prop(animation, "Priority").and_then(Priority::from_value),
        keyframes: reading.markers,
        curves: reading.rows,
        unreadable: reading.unreadable,
    }
}

/// A key on a whole frame, with its slopes by the frame.
#[derive(Clone, Copy, Debug)]
struct Point<V> {
    frame: FrameNumber,
    value: V,
    left: f32,
    right: f32,
    mode: Mode,
}

type Axes<const N: usize> = [Vec<Point<f32>>; N];
type Turns = Vec<Point<Quat>>;

fn on_frames<V: Copy>(keys: &[SavedKey<V>], fps: f32) -> Vec<Point<V>> {
    let mut points: Vec<Point<V>> = Vec::with_capacity(keys.len());
    for key in keys {
        let frame = (key.time * fps).round() as FrameNumber;
        // Keys that round to one frame are as close as Kaye can get, and the later wins.
        if points.last().is_some_and(|last| last.frame == frame) {
            points.pop();
        }
        points.push(Point { frame, value: key.value, left: key.left / fps, right: key.right / fps, mode: key.mode });
    }
    points
}

fn index_at<V>(points: &[Point<V>], frame: FrameNumber) -> Option<usize> {
    points.binary_search_by_key(&frame, |p| p.frame).ok()
}

/// Adds a key, which a frame can only have one of.
fn put<V>(points: &mut Vec<Point<V>>, point: Point<V>) {
    if let Err(at) = points.binary_search_by_key(&point.frame, |p| p.frame) {
        points.insert(at, point);
    }
}

/// The key at or before a frame and the one after it. There isn't one before the first key,
/// or from the last one on.
fn span_at<V>(points: &[Point<V>], frame: FrameNumber) -> Option<(&Point<V>, &Point<V>)> {
    let next = points.partition_point(|p| p.frame <= frame);
    Some((points.get(next.checked_sub(1)?)?, points.get(next)?))
}

/// The span that starts on a frame.
fn span_from<V>(points: &[Point<V>], frame: FrameNumber) -> Option<(&Point<V>, &Point<V>)> {
    span_at(points, frame).filter(|(a, _)| a.frame == frame)
}

/// How far apart two rotations are, in degrees. Measured by the turn between them, since
/// `angle_between` can't tell small ones from nothing.
fn apart(a: DQuat, b: DQuat) -> f64 {
    let turn = a.conjugate() * b;
    (2.0 * turn.xyz().length().atan2(turn.w.abs())).to_degrees()
}

fn gap<V>(a: &Point<V>, b: &Point<V>) -> f32 {
    (b.frame - a.frame) as f32
}

/// A cubic from one value to another, with the slope it leaves and arrives at, by the span.
fn hermite(t: f64, from: f64, leaving: f64, to: f64, arriving: f64) -> f64 {
    let (t2, t3) = (t * t, t * t * t);
    (2.0 * t3 - 3.0 * t2 + 1.0) * from + (t3 - 2.0 * t2 + t) * leaving + (3.0 * t2 - 2.0 * t3) * to + (t3 - t2) * arriving
}

/// The value along a span, at a time in frames.
fn along(a: &Point<f32>, b: &Point<f32>, frame: f64) -> f64 {
    let gap = (b.frame - a.frame) as f64;
    let t = (frame - a.frame as f64) / gap;
    let (from, to) = (a.value as f64, b.value as f64);
    match a.mode {
        Mode::Constant => from,
        Mode::Linear => from + (to - from) * t,
        Mode::Cubic => hermite(t, from, a.right as f64 * gap, to, b.left as f64 * gap),
    }
}

/// Where a whole turn is along a span.
fn turned(a: &Point<Quat>, b: &Point<Quat>, frame: f64) -> DQuat {
    let gap = (b.frame - a.frame) as f64;
    let t = (frame - a.frame as f64) / gap;
    let along = match a.mode {
        Mode::Constant => 0.0,
        Mode::Linear => t,
        Mode::Cubic => hermite(t, 0.0, a.right as f64 * gap, 1.0, b.left as f64 * gap),
    };
    a.value.as_dquat().normalize().slerp(b.value.as_dquat().normalize(), along).normalize()
}

/// The value on a whole frame. A curve holds its ends, and one with no keys is zero.
fn value_at(points: &[Point<f32>], frame: FrameNumber) -> f32 {
    match span_at(points, frame) {
        Some((a, b)) => along(a, b, frame as f64) as f32,
        None => points.first().filter(|p| frame < p.frame).or(points.last()).map_or(0.0, |p| p.value),
    }
}

fn turn_at(turns: &Turns, frame: FrameNumber) -> Quat {
    match span_at(turns, frame) {
        Some((a, b)) => turned(a, b, frame as f64).as_quat(),
        None => turns.first().filter(|p| frame < p.frame).or(turns.last()).map_or(Quat::IDENTITY, |p| p.value),
    }
}

/// Every frame with a key on any of these.
fn frames_of<'a>(axes: impl IntoIterator<Item = &'a Vec<Point<f32>>>, turns: &Turns) -> BTreeSet<FrameNumber> {
    axes.into_iter().flatten().map(|p| p.frame).chain(turns.iter().map(|p| p.frame)).collect()
}

/// A span that nothing moves in.
fn still(a: &Point<f32>, b: &Point<f32>) -> bool {
    let bend = if a.mode == Mode::Cubic { a.right.abs().max(b.left.abs()) * gap(a, b) } else { 0.0 };
    (b.value - a.value).abs().max(bend) <= STILL
}

fn turn_still(a: &Point<Quat>, b: &Point<Quat>) -> bool {
    apart(a.value.as_dquat(), b.value.as_dquat()) <= STILL as f64
}

/// The span starting on a frame, if how it eases makes a difference. One a single frame long
/// looks the same whatever it does.
fn long_span(points: &[Point<f32>], frame: FrameNumber) -> Option<(&Point<f32>, &Point<f32>)> {
    span_from(points, frame).filter(|(a, b)| b.frame - a.frame > 1 && !still(a, b))
}

fn long_turn(turns: &Turns, frame: FrameNumber) -> Option<(&Point<Quat>, &Point<Quat>)> {
    span_from(turns, frame).filter(|(a, b)| b.frame - a.frame > 1 && !turn_still(a, b))
}

/// How a span eases, as the heights of its two handles, from 0 where it starts to 1 where it
/// ends. `None` if it isn't one easing the whole way, as it bends while going nowhere.
fn shape(a: &Point<f32>, b: &Point<f32>) -> Option<[f32; 2]> {
    let change = b.value - a.value;
    match a.mode {
        Mode::Constant => None,
        Mode::Linear => Some(STRAIGHT),
        Mode::Cubic => (change.abs() > STILL).then(|| [a.right * gap(a, b) / (3.0 * change), 1.0 - b.left * gap(a, b) / (3.0 * change)]),
    }
}

fn turn_shape(a: &Point<Quat>, b: &Point<Quat>) -> [f32; 2] {
    match a.mode {
        Mode::Cubic => [a.right * gap(a, b) / 3.0, 1.0 - b.left * gap(a, b) / 3.0],
        _ => STRAIGHT,
    }
}

fn same_shape(a: [f32; 2], b: [f32; 2]) -> bool {
    (a[0] - b[0]).abs().max((a[1] - b[1]).abs()) < 1e-3
}

/// Whether one easing can carry both the position and the whole turns wherever they share a
/// key, since a key only has one.
fn share_easing(position: &Axes<3>, turns: &Turns) -> bool {
    turns.iter().all(|key| {
        let Some((a, b)) = long_turn(turns, key.frame) else { return true };
        position.iter().filter_map(|axis| long_span(axis, key.frame)).all(|(p, q)| match (a.mode, p.mode) {
            (Mode::Constant, _) | (_, Mode::Constant) => a.mode == p.mode,
            _ => shape(p, q).is_some_and(|s| same_shape(s, turn_shape(a, b))),
        })
    })
}

/// A rotation between two frames, with no jump inside it.
struct Stretch<'a> {
    from: FrameNumber,
    to: FrameNumber,
    /// It holds still, so a Constant key does it.
    still: bool,
    /// The rotation at any frame in it. At `to` that's where it gets to, before any jump.
    at: Box<dyn Fn(f64) -> DQuat + 'a>,
}

/// What curves of angles do from one key to the next, in degrees and degrees a frame.
struct Piece {
    from: FrameNumber,
    start: [f64; 3],
    leaving: [f64; 3],
    arriving: [f64; 3],
    mode: Mode,
}

/// The XYZ angles of a rotation in degrees, the set of them nearest to `near`.
fn degrees_near(rot: DQuat, near: [f64; 3]) -> [f64; 3] {
    let (x, y, z) = rot.to_euler(EulerRot::XYZ);
    let (x, y, z) = (x.to_degrees(), y.to_degrees(), z.to_degrees());
    let settle = |angles: [f64; 3]| std::array::from_fn::<f64, 3, _>(|i| angles[i] + ((near[i] - angles[i]) / 360.0).round() * 360.0);
    let distance = |angles: &[f64; 3]| (0..3).map(|i| (angles[i] - near[i]).powi(2)).sum::<f64>();
    let (a, b) = (settle([x, y, z]), settle([x + 180.0, 180.0 - y, z + 180.0]));
    if distance(&a) <= distance(&b) { a } else { b }
}

fn from_degrees(angles: [f64; 3]) -> DQuat {
    DQuat::from_euler(EulerRot::XYZ, angles[0].to_radians(), angles[1].to_radians(), angles[2].to_radians())
}

/// Follows a stretch from `from` to `to` with one curve for each angle, cutting it in half
/// until they stay close. `path` is the angles on every frame of it.
fn follow(at: &dyn Fn(f64) -> DQuat, from: FrameNumber, to: FrameNumber, path: &[[f64; 3]], pieces: &mut Vec<Piece>) {
    const STEP: f64 = 0.01;
    let (start, end) = (path[0], path[path.len() - 1]);
    let (first, last) = (from as f64, to as f64);
    // Three points each, so a curve that bends at the key still gets the right slope there.
    let after = [degrees_near(at(first + STEP), start), degrees_near(at(first + 2.0 * STEP), start)];
    let before = [degrees_near(at(last - STEP), end), degrees_near(at(last - 2.0 * STEP), end)];
    let leaving = std::array::from_fn(|i| (4.0 * after[0][i] - 3.0 * start[i] - after[1][i]) / (2.0 * STEP));
    let arriving = std::array::from_fn(|i| (3.0 * end[i] - 4.0 * before[0][i] + before[1][i]) / (2.0 * STEP));
    let gap = last - first;
    let fits = |half: i64| {
        let frame = half as f64 * 0.5;
        let t = frame / gap;
        let angles: [f64; 3] = std::array::from_fn(|i: usize| hermite(t, start[i], leaving[i] * gap, end[i], arriving[i] * gap));
        apart(from_degrees(angles), at(first + frame)) < CLOSE
    };
    if to - from <= 1 {
        let slope = std::array::from_fn(|i| end[i] - start[i]);
        pieces.push(Piece { from, start, leaving: slope, arriving: slope, mode: Mode::Linear });
        return;
    }
    if (1..(to - from) as i64 * 2).all(fits) {
        pieces.push(Piece { from, start, leaving, arriving, mode: Mode::Cubic });
        return;
    }
    let middle = (to - from) / 2;
    follow(at, from, from + middle, &path[..=middle as usize], pieces);
    follow(at, from + middle, to, &path[middle as usize..], pieces);
}

/// A rotation as curves of angles, with as few keys as keep it close. `last` is where it ends
/// up on its last key.
fn as_angles(stretches: &[Stretch], last: (FrameNumber, DQuat)) -> Axes<3> {
    let mut pieces: Vec<Piece> = Vec::new();
    let mut near = [0.0; 3];
    for (index, stretch) in stretches.iter().enumerate() {
        let start = degrees_near((stretch.at)(stretch.from as f64), near);
        near = start;
        if stretch.still {
            pieces.push(Piece { from: stretch.from, start, leaving: [0.0; 3], arriving: [0.0; 3], mode: Mode::Constant });
            continue;
        }
        let next = stretches.get(index + 1).map_or(last.1, |n| (n.at)(n.from as f64));
        let jumps = apart((stretch.at)(stretch.to as f64), next) > CLOSE;
        // A jump at the end takes the last frame, as it does on a Constant key.
        let to = if jumps { stretch.to - 1 } else { stretch.to };
        if to > stretch.from {
            let mut path = vec![start];
            for frame in stretch.from + 1..=to {
                path.push(degrees_near((stretch.at)(frame as f64), path[path.len() - 1]));
            }
            near = path[path.len() - 1];
            follow(&*stretch.at, stretch.from, to, &path, &mut pieces);
        }
        if jumps {
            let end = degrees_near(next, near);
            let slope = std::array::from_fn(|i| end[i] - near[i]);
            pieces.push(Piece { from: to, start: near, leaving: slope, arriving: slope, mode: Mode::Linear });
            near = end;
        }
    }
    let end = degrees_near(last.1, near);
    std::array::from_fn(|axis| {
        let mut keys: Vec<Point<f32>> = Vec::with_capacity(pieces.len() + 1);
        let mut arriving = 0.0;
        for piece in &pieces {
            keys.push(Point { frame: piece.from, value: piece.start[axis] as f32, left: arriving, right: piece.leaving[axis] as f32, mode: piece.mode });
            arriving = piece.arriving[axis] as f32;
        }
        keys.push(Point { frame: last.0, value: end[axis] as f32, left: arriving, right: 0.0, mode: Mode::Cubic });
        keys
    })
}

fn turns_as_angles(turns: &Turns) -> Axes<3> {
    let stretches: Vec<Stretch> = turns
        .windows(2)
        .map(|pair| {
            let (a, b) = (pair[0], pair[1]);
            Stretch { from: a.frame, to: b.frame, still: a.mode == Mode::Constant || turn_still(&a, &b), at: Box::new(move |frame| turned(&a, &b, frame)) }
        })
        .collect();
    turns.last().map_or_else(Axes::default, |last| as_angles(&stretches, (last.frame, last.value.as_dquat())))
}

/// Angles in radians, turned in one of `ORDERS`.
struct Angles {
    axes: Axes<3>,
    order: usize,
}

impl Angles {
    fn rotation(&self, angles: [f64; 3]) -> DQuat {
        let (order, axes) = ORDERS[self.order];
        DQuat::from_euler(order, angles[axes[0]], angles[axes[1]], angles[axes[2]])
    }

    fn at(&self, frame: FrameNumber) -> DQuat {
        self.rotation(self.axes.each_ref().map(|points| value_at(points, frame) as f64))
    }

    /// The same rotation, as angles in Kaye's order.
    fn in_kayes_order(&self) -> Axes<3> {
        let frames: Vec<FrameNumber> = frames_of(&self.axes, &Vec::new()).into_iter().collect();
        let stretches: Vec<Stretch> = frames
            .windows(2)
            .map(|pair| {
                let from = pair[0];
                let moves = self.axes.iter().filter_map(|points| span_at(points, from)).any(|(a, b)| a.mode != Mode::Constant && !still(a, b));
                let at = move |frame: f64| {
                    self.rotation(self.axes.each_ref().map(|points| span_at(points, from).map_or_else(|| value_at(points, from) as f64, |(a, b)| along(a, b, frame))))
                };
                Stretch { from, to: pair[1], still: !moves, at: Box::new(at) }
            })
            .collect();
        frames.last().map_or_else(Axes::default, |last| as_angles(&stretches, (*last, self.at(*last))))
    }

    /// Each angle as it is, in degrees. One with no keys is zero throughout.
    fn in_degrees(&self) -> Axes<3> {
        let first = self.axes.iter().flatten().map(|p| p.frame).min().unwrap_or(0);
        self.axes.each_ref().map(|points| {
            if points.is_empty() {
                return vec![Point { frame: first, value: 0.0, left: 0.0, right: 0.0, mode: Mode::Linear }];
            }
            points.iter().map(|p| Point { value: p.value.to_degrees(), left: p.left.to_degrees(), right: p.right.to_degrees(), ..*p }).collect()
        })
    }
}

/// Cuts up any span of angles that turns so far that Kaye could read its ends the wrong way
/// round. Cutting a cubic in two doesn't change it.
fn cut_wide_angles(axes: &mut Axes<6>) {
    loop {
        let frames: Vec<FrameNumber> = frames_of(&*axes, &Vec::new()).into_iter().collect();
        let mut cut = None;
        for pair in frames.windows(2).filter(|p| p[1] - p[0] > 1) {
            let wide = (3..6).find(|c| {
                let eases = span_at(&axes[*c], pair[0]).is_some_and(|(a, _)| a.mode != Mode::Constant);
                eases && (value_at(&axes[*c], pair[1]) - value_at(&axes[*c], pair[0])).abs() > WIDEST
            });
            if let Some(channel) = wide {
                cut = Some((channel, pair[0] + (pair[1] - pair[0]) / 2));
                break;
            }
        }
        let Some((channel, frame)) = cut else { return };
        let Some((a, b)) = span_at(&axes[channel], frame) else { return };
        let (gap, t) = (gap(a, b) as f64, (frame - a.frame) as f64 / gap(a, b) as f64);
        let (from, to) = (a.value as f64, b.value as f64);
        let slope = match a.mode {
            Mode::Cubic => {
                let (leaving, arriving) = (a.right as f64 * gap, b.left as f64 * gap);
                ((6.0 * t * t - 6.0 * t) * (from - to) + (3.0 * t * t - 4.0 * t + 1.0) * leaving + (3.0 * t * t - 2.0 * t) * arriving) / gap
            }
            _ => (to - from) / gap,
        } as f32;
        let point = Point { frame, value: along(a, b, frame as f64) as f32, left: slope, right: slope, mode: a.mode };
        put(&mut axes[channel], point);
    }
}

/// A key has one easing, so where one axis holds still and jumps while another moves, the
/// jump gets a key of its own on the frame before it.
fn part_jumps(axes: &mut Axes<6>) {
    for frame in frames_of(&*axes, &Vec::new()) {
        let modes: Vec<Mode> = axes.iter().filter_map(|axis| long_span(axis, frame)).map(|(a, _)| a.mode).collect();
        if !modes.contains(&Mode::Constant) || modes.iter().all(|m| *m == Mode::Constant) {
            continue;
        }
        for axis in axes.iter_mut() {
            let Some((a, b)) = long_span(axis, frame).filter(|(a, _)| a.mode == Mode::Constant) else { continue };
            let held = Point { frame: b.frame - 1, value: a.value, left: 0.0, right: b.value - a.value, mode: Mode::Linear };
            put(axis, held);
        }
    }
}

/// Whether a Linear key on this frame turns the way its angles do. Kaye turns straight from
/// one whole rotation to the next, which only follows the angles if just one of them changes.
fn turns_straight(axes: &Axes<6>, frame: FrameNumber) -> bool {
    let whole = |frame| (3..6).all(|c| index_at(&axes[c], frame).is_some());
    let next = axes[3..].iter().filter_map(|axis| axis.iter().find(|p| p.frame > frame)).map(|p| p.frame).min();
    let Some(next) = next.filter(|next| whole(frame) && whole(*next)) else { return true };
    (3..6).filter(|c| (value_at(&axes[*c], next) - value_at(&axes[*c], frame)).abs() > STILL).count() <= 1
}

/// The easing of a key every axis on it can share.
fn easing_at(axes: &Axes<6>, turns: &Turns, frame: FrameNumber) -> Easing {
    let with = |style| Easing { style, ..Easing::default() };
    let eased = |shape: [f32; 2]| {
        if same_shape(shape, STRAIGHT) { with(EaseStyle::Linear) } else { Easing { handles: [STRAIGHT[0], shape[0], STRAIGHT[1], shape[1]], ..with(EaseStyle::Custom) } }
    };
    let whole = |mode: Mode, shape: [f32; 2]| if mode == Mode::Constant { with(EaseStyle::Constant) } else { eased(shape) };
    if let Some((a, b)) = long_turn(turns, frame) {
        return whole(a.mode, turn_shape(a, b));
    }
    let mut modes: Vec<Mode> = axes.iter().filter_map(|axis| long_span(axis, frame)).map(|(a, _)| a.mode).collect();
    // Nothing moves far from here, so it keeps the easing it was saved with.
    if modes.is_empty() {
        modes.extend(axes.iter().filter_map(|axis| index_at(axis, frame).map(|i| axis[i].mode)));
        if let Some(i) = index_at(turns, frame).filter(|_| !modes.contains(&Mode::Cubic)) {
            // A cubic with nothing after it to bend toward eases in and out.
            let alone = if turns[i].mode == Mode::Cubic { [0.0, 1.0] } else { STRAIGHT };
            return whole(turns[i].mode, turns.get(i + 1).map_or(alone, |next| turn_shape(&turns[i], next)));
        }
    }
    if modes.iter().all(|m| *m == Mode::Constant) {
        with(EaseStyle::Constant)
    } else if modes.iter().all(|m| *m == Mode::Linear) && turns_straight(axes, frame) {
        with(EaseStyle::Linear)
    } else {
        with(EaseStyle::Bezier)
    }
}

/// One axis's handles on a key, which make Kaye's curve the same as Roblox's.
fn handles_of(before: Option<&Point<f32>>, key: &Point<f32>, after: Option<&Point<f32>>) -> Handles {
    let even = |a: &Point<f32>, b: &Point<f32>| (b.value - a.value) / gap(a, b);
    let slope = |a: &Point<f32>, b: &Point<f32>, cubic: f32| match a.mode {
        Mode::Constant => 0.0,
        Mode::Linear => even(a, b),
        Mode::Cubic => cubic,
    };
    let into = before.map(|a| (slope(a, key, key.left), gap(a, key)));
    let out = after.map(|b| (slope(key, b, key.right), gap(key, b)));
    // A key at either end has no span on one side, where the handle lines up with the other.
    let (into, out) = (into.or(out).unwrap_or((0.0, 1.0)), out.or(into).unwrap_or((0.0, 1.0)));
    let (left, right) = (into.1 / 3.0, out.1 / 3.0);
    Handles { left: [-left, -into.0 * left], right: [right, out.0 * right], aligned: (into.0 - out.0).abs() <= 1e-3 * into.0.abs().max(1.0) }
}

/// One set of keys from every axis and whole turn, which play as they do in Roblox.
fn assemble(position: Axes<3>, angles: Axes<3>, turns: &Turns) -> Option<Track> {
    let [px, py, pz] = position;
    let [rx, ry, rz] = angles;
    let mut axes: Axes<6> = [px, py, pz, rx, ry, rz];
    cut_wide_angles(&mut axes);
    part_jumps(&mut axes);
    let frames = frames_of(&axes, turns);
    let easings: BTreeMap<FrameNumber, Easing> = frames.iter().map(|frame| (*frame, easing_at(&axes, turns, *frame))).collect();
    let curved = |frame: FrameNumber| easings.get(&frame).is_some_and(|e| e.style == EaseStyle::Bezier);
    let mut keys = Vec::with_capacity(frames.len());
    for &frame in &frames {
        let (mut channels, mut handles) = (0u8, [None; CHANNELS]);
        for (channel, axis) in axes.iter().enumerate() {
            let Some(i) = index_at(axis, frame) else { continue };
            channels |= 1 << channel;
            let before = i.checked_sub(1).map(|p| &axis[p]);
            if curved(frame) || before.is_some_and(|p| curved(p.frame)) {
                handles[channel] = Some(handles_of(before, &axis[i], axis.get(i + 1)));
            }
        }
        if index_at(turns, frame).is_some() {
            channels |= 0b111 << 3;
        }
        if channels == 0b111_111 {
            channels = ALL_CHANNELS;
        }
        let values: [f32; 6] = std::array::from_fn(|c| value_at(&axes[c], frame));
        let rot = if turns.is_empty() { Quat::from_euler(EulerRot::XYZ, values[3].to_radians(), values[4].to_radians(), values[5].to_radians()) } else { turn_at(turns, frame) };
        let pose = Xf::new(rot.normalize(), Vec3::new(values[0], values[1], values[2]));
        keys.push(Key { frame, pose, value: 1.0, easing: easings[&frame], handles, channels, kind: KeyKind::default() });
    }
    (!keys.is_empty()).then(|| Track { keys: Keys::from(keys) })
}

/// Whether a track turns the way `rotation` does on every frame.
fn turns_like(track: &Track, rotation: impl Fn(FrameNumber) -> DQuat) -> bool {
    let (Some(first), Some(last)) = (track.keys.first(), track.keys.last()) else { return false };
    (first.frame..=last.frame).all(|frame| {
        let shown = track.sample_onto(frame as f32, Smoothing::None, (Xf::IDENTITY, 1.0));
        shown.is_some_and(|(pose, _)| apart(pose.rot.as_dquat(), rotation(frame)) < 0.2)
    })
}

/// A row's keys, at a frame rate. Each axis keeps the keys it has in Roblox wherever one key
/// can hold what's on it.
pub(crate) fn track_of(row: &CurveRow, fps: f32) -> Option<Track> {
    let position = row.position.each_ref().map(|keys| on_frames(keys, fps));
    match &row.rotation {
        None => assemble(position, Axes::default(), &Vec::new()),
        Some(Rotation::Turns(keys)) => {
            let turns = on_frames(keys, fps);
            if share_easing(&position, &turns) { assemble(position, Axes::default(), &turns) } else { assemble(position, turns_as_angles(&turns), &Vec::new()) }
        }
        Some(Rotation::Angles(keys, order)) => {
            let angles = Angles { axes: keys.each_ref().map(|axis| on_frames(axis, fps)), order: *order };
            // Kaye's angles turn in this order too. They can still come out different, as near
            // straight up or down one rotation has many sets of them.
            if *order == 0 {
                let track = assemble(position.clone(), angles.in_degrees(), &Vec::new())?;
                if turns_like(&track, |frame| angles.at(frame)) {
                    return Some(track);
                }
            }
            assemble(position, angles.in_kayes_order(), &Vec::new())
        }
    }
}
