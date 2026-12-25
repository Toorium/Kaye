//! Modifiers that place a camera, a shape or a bone by something else in the scene: Follow,
//! Orbit, Dolly Zoom, Focus On, Follow Path, Limit Position, Limit Distance, Floor and Wave.
//! Smart Bone is set up here too, and `spring.rs` works it out.
//! Like the rig logic, this has no interface code.
//!
//! They share one `Mover`, which has a hidden control for how strongly it acts, since a
//! camera's own number is its field of view. Follow Path keeps how far along it is on that same
//! control, so it can be keyed and has a curve.
//!
//! Dolly Zoom and Focus On move nothing. They change what `fov` and `camera_effects::look` say
//! of a camera, and those are what the view and the export go by.

use std::f32::consts::TAU;

use glam::{Mat3, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::camera_effects::CameraEffect;
use crate::math::Xf;
use crate::modifiers::{self, Modifier, ModifierKind};
use crate::scene::{BoneId, BoneKind, BoneLink, Scene};

/// How many points a path can have. A fixed number keeps a modifier plain data.
pub const MAX_POINTS: usize = 16;
/// How far apart a new path's points are, in studs.
const POINTS_APART: f32 = 3.0;
/// How finely a path is measured between two of its points.
const PATH_STEPS: usize = 16;
pub const LEAST_FOV: f32 = 1.0;
pub const MOST_FOV: f32 = 120.0;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mover {
    /// The control whose `value` says how strongly it acts.
    pub control: BoneId,
    /// What it goes by, for the ones that need something.
    pub target: Option<BoneId>,
    pub does: Does,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Does {
    /// Goes along with something in any rig as if it hung from it, so its own keys still move it.
    Follow {
        position: bool,
        rotation: bool,
        /// What its keys start from, next to the target and turning with it.
        offset: Xf,
        /// How far that is from the target in the world, for one that doesn't turn with it.
        apart: Vec3,
        /// How far behind it runs, in seconds.
        lag: f32,
    },
    /// Circles the target.
    Orbit {
        distance: f32,
        /// How far up it looks down from, in degrees.
        height: f32,
        /// Where around it starts, in degrees.
        start: f32,
        /// Degrees a second. A loop goes round a whole number of times.
        speed: f32,
        /// Keeps looking at the target as it goes.
        face: bool,
    },
    /// Opens or closes a camera's view as it moves, so the target stays the same size.
    DollyZoom {
        /// How much of the world is in view at the target, from top to bottom in studs.
        width: f32,
    },
    /// Keeps a camera's Depth of Field sharp at the target.
    FocusOn,
    /// Goes along a curve through points that can be moved like anything else.
    Path {
        points: [Option<BoneId>; MAX_POINTS],
        /// Turns to face the way it's going.
        face: bool,
        /// Goes back round to its first point.
        closed: bool,
    },
    /// Stops it moving past a range, in studs from where it hangs.
    LimitPosition { axes: [bool; 3], min: [f32; 3], max: [f32; 3] },
    /// Keeps it no nearer and no further than this from the target, in studs.
    LimitDistance { min: f32, max: f32 },
    /// Keeps it out of the ground.
    Floor {
        /// How far above the ground it stops, in studs.
        gap: f32,
    },
    /// Trails behind its own movement, which smooths it out. A Spring for what has no limbs.
    Lag { seconds: f32 },
    /// Hair, tails and cloth: everything below the bone swings, through forks and all.
    Smart(SmartBone),
    /// Moves and turns it back and forth, for breathing and floating.
    Wave {
        /// How far each way, in studs.
        movement: Vec3,
        /// How far each way, in degrees.
        turn: Vec3,
        /// How many times a second.
        speed: f32,
        /// How far into a wave it starts, from 0 to 1, so several needn't move as one.
        start: f32,
    },
}

/// What a Smart Bone goes by. A target, when it has one, is what its strands point at.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SmartBone {
    /// How hard it's pulled back to its keys, as a Spring's is.
    pub stiffness: f32,
    pub damping: f32,
    /// In studs per second squared.
    pub gravity: f32,
    /// How much of the body's movement it lags behind, from going along with it at 0 to all of
    /// it at 1.
    pub inertia: f32,
    /// How hard wind blows on it, in studs per second squared.
    pub wind: f32,
    /// The way the wind blows, in degrees around from where the rig faces, as Ragdoll's Push has.
    pub wind_direction: f32,
    /// How much the wind comes and goes, from steady at 0 to dying right down at 1.
    pub gusts: f32,
    /// Keeps it out of the rest of the rig and the floor.
    pub collides: bool,
    /// How far from them its middle stays, in studs.
    pub thickness: f32,
    /// The bone itself stays as it's posed, and only what's below it swings.
    pub hold: bool,
}

impl Default for SmartBone {
    fn default() -> Self {
        Self { stiffness: 0.4, damping: 0.3, gravity: 0.0, inertia: 1.0, wind: 0.0, wind_direction: 180.0, gusts: 0.5, collides: true, thickness: 0.1, hold: false }
    }
}

pub const FOLLOW: u8 = 9;
pub const ORBIT: u8 = 10;
pub const DOLLY_ZOOM: u8 = 11;
pub const FOCUS_ON: u8 = 12;
pub const PATH: u8 = 13;
pub const LIMIT_POSITION: u8 = 14;
pub const LIMIT_DISTANCE: u8 = 15;
pub const FLOOR: u8 = 16;
pub const WAVE: u8 = 17;
pub const LAG: u8 = 18;
pub const SMART: u8 = 19;
/// Every kind, in the order menus have them.
pub const KINDS: [u8; 11] = [SMART, FOLLOW, ORBIT, PATH, LAG, DOLLY_ZOOM, FOCUS_ON, LIMIT_POSITION, LIMIT_DISTANCE, FLOOR, WAVE];

pub fn label(kind: u8) -> &'static str {
    match kind {
        FOLLOW => "Follow",
        ORBIT => "Orbit",
        DOLLY_ZOOM => "Dolly Zoom",
        FOCUS_ON => "Focus On",
        PATH => "Follow Path",
        LIMIT_POSITION => "Limit Position",
        LIMIT_DISTANCE => "Limit Distance",
        FLOOR => "Floor",
        LAG => "Lag",
        SMART => "Smart Bone",
        _ => "Wave",
    }
}

/// Whether this kind can go on a bone like this one.
pub fn fits(kind: u8, on: BoneKind) -> bool {
    match kind {
        _ if on.is_hidden() => false,
        DOLLY_ZOOM | FOCUS_ON => on == BoneKind::Camera,
        // A Spring does this for a limb.
        LAG => !on.is_joint(),
        SMART => on.is_joint(),
        _ => true,
    }
}

/// Whether it does nothing until it's told what to go by.
pub fn needs_target(kind: u8) -> bool {
    matches!(kind, FOLLOW | ORBIT | DOLLY_ZOOM | FOCUS_ON | LIMIT_DISTANCE)
}

impl Does {
    pub fn index(&self) -> u8 {
        match self {
            Does::Follow { .. } => FOLLOW,
            Does::Orbit { .. } => ORBIT,
            Does::DollyZoom { .. } => DOLLY_ZOOM,
            Does::FocusOn => FOCUS_ON,
            Does::Path { .. } => PATH,
            Does::LimitPosition { .. } => LIMIT_POSITION,
            Does::LimitDistance { .. } => LIMIT_DISTANCE,
            Does::Floor { .. } => FLOOR,
            Does::Lag { .. } => LAG,
            Does::Smart(_) => SMART,
            Does::Wave { .. } => WAVE,
        }
    }

    /// Whether it says where its bone goes, whatever the keys say.
    pub fn takes_over(&self) -> bool {
        matches!(self, Does::Orbit { .. } | Does::Path { .. })
    }

    /// Whether it's worked out somewhere other than along with the rest: as things are placed,
    /// or as a camera is looked through.
    pub fn stands_aside(&self) -> bool {
        matches!(self, Does::Follow { .. } | Does::DollyZoom { .. } | Does::FocusOn | Does::Smart(_))
    }

    /// Takes on whatever differs between `was` and `now`, for changing several at once.
    pub fn take_changes(&mut self, was: &Does, now: &Does) {
        fn take<T: PartialEq + Copy>(mine: &mut T, was: &T, now: &T) {
            if was != now {
                *mine = *now;
            }
        }
        match (self, was, now) {
            (Does::Follow { lag, .. }, Does::Follow { lag: a, .. }, Does::Follow { lag: b, .. }) => take(lag, a, b),
            (
                Does::Orbit { distance, height, start, speed, face },
                Does::Orbit { distance: d, height: h, start: s, speed: v, face: f },
                Does::Orbit { distance: d2, height: h2, start: s2, speed: v2, face: f2 },
            ) => {
                take(distance, d, d2);
                take(height, h, h2);
                take(start, s, s2);
                take(speed, v, v2);
                take(face, f, f2);
            }
            (Does::DollyZoom { width }, Does::DollyZoom { width: a }, Does::DollyZoom { width: b }) => take(width, a, b),
            (Does::Path { face, closed, .. }, Does::Path { face: f, closed: c, .. }, Does::Path { face: f2, closed: c2, .. }) => {
                take(face, f, f2);
                take(closed, c, c2);
            }
            (Does::LimitPosition { axes, min, max }, Does::LimitPosition { axes: a, min: l, max: h }, Does::LimitPosition { axes: a2, min: l2, max: h2 }) => {
                for i in 0..3 {
                    take(&mut axes[i], &a[i], &a2[i]);
                    take(&mut min[i], &l[i], &l2[i]);
                    take(&mut max[i], &h[i], &h2[i]);
                }
            }
            (Does::LimitDistance { min, max }, Does::LimitDistance { min: l, max: h }, Does::LimitDistance { min: l2, max: h2 }) => {
                take(min, l, l2);
                take(max, h, h2);
            }
            (Does::Floor { gap }, Does::Floor { gap: a }, Does::Floor { gap: b }) => take(gap, a, b),
            (Does::Lag { seconds }, Does::Lag { seconds: a }, Does::Lag { seconds: b }) => take(seconds, a, b),
            (Does::Smart(mine), Does::Smart(a), Does::Smart(b)) => {
                take(&mut mine.stiffness, &a.stiffness, &b.stiffness);
                take(&mut mine.damping, &a.damping, &b.damping);
                take(&mut mine.gravity, &a.gravity, &b.gravity);
                take(&mut mine.inertia, &a.inertia, &b.inertia);
                take(&mut mine.wind, &a.wind, &b.wind);
                take(&mut mine.wind_direction, &a.wind_direction, &b.wind_direction);
                take(&mut mine.gusts, &a.gusts, &b.gusts);
                take(&mut mine.collides, &a.collides, &b.collides);
                take(&mut mine.thickness, &a.thickness, &b.thickness);
                take(&mut mine.hold, &a.hold, &b.hold);
            }
            (Does::Wave { movement, turn, speed, start }, Does::Wave { movement: m, turn: t, speed: v, start: s }, Does::Wave { movement: m2, turn: t2, speed: v2, start: s2 }) => {
                for i in 0..3 {
                    take(&mut movement[i], &m[i], &m2[i]);
                    take(&mut turn[i], &t[i], &t2[i]);
                }
                take(speed, v, v2);
                take(start, s, s2);
            }
            _ => {}
        }
    }

    /// Whether it holds back what the others came to, so it has to go after them.
    pub fn holds_back(&self) -> bool {
        matches!(self, Does::LimitPosition { .. } | Does::LimitDistance { .. } | Does::Floor { .. })
    }
}

impl Mover {
    pub fn points(&self) -> impl Iterator<Item = BoneId> {
        let points = if let Does::Path { points, .. } = self.does { points } else { [None; MAX_POINTS] };
        points.into_iter().flatten()
    }

    /// The same one with every bone it names put through `bone`. One whose control went nowhere
    /// is `None`.
    pub(crate) fn moved(&self, bone: impl Fn(BoneId) -> Option<BoneId>) -> Option<Mover> {
        let mut out = Mover { control: bone(self.control)?, target: self.target.and_then(&bone), ..*self };
        if let Does::Path { points, .. } = &mut out.does {
            let kept: Vec<BoneId> = points.iter().flatten().filter_map(|p| bone(*p)).collect();
            *points = std::array::from_fn(|i| kept.get(i).copied());
        }
        Some(out)
    }

    /// Everything in it made `by` times the size, for scaling a rig.
    pub(crate) fn scaled(&mut self, by: f32) {
        match &mut self.does {
            Does::Follow { offset, apart, .. } => {
                offset.pos *= by;
                *apart *= by;
            }
            Does::Orbit { distance, .. } => *distance *= by,
            Does::DollyZoom { width } => *width *= by,
            Does::LimitPosition { min, max, .. } => min.iter_mut().chain(max).for_each(|v| *v *= by),
            Does::LimitDistance { min, max } => (*min, *max) = (*min * by, *max * by),
            Does::Floor { gap } => *gap *= by,
            Does::Wave { movement, .. } => *movement *= by,
            Does::Smart(smart) => smart.thickness *= by,
            Does::FocusOn | Does::Path { .. } | Does::Lag { .. } => {}
        }
    }
}

/// What a modifier has its bone follow, when it does.
pub(crate) fn follows(modifier: &Modifier) -> Option<BoneId> {
    match modifier.kind {
        ModifierKind::Mover(Mover { does: Does::Follow { .. }, target, .. }) => target,
        _ => None,
    }
}

/// Whether what a bone hangs from only turns with what it follows, which it does about the bone.
pub(crate) fn only_turns(scene: &Scene, bone: BoneId) -> bool {
    scene.modifiers.iter().any(|m| {
        m.bone == bone && m.enabled && matches!(m.kind, ModifierKind::Mover(Mover { does: Does::Follow { position: false, rotation: true, .. }, target: Some(_), .. }))
    })
}

/// What a bone hangs from, once a Follow on it has had its say. `base` is without it.
pub(crate) fn held(scene: &Scene, bone: BoneId, mover: &Mover, base: Xf, amount: f32) -> Xf {
    let (Does::Follow { position, rotation, offset, apart, lag }, Some(target)) = (mover.does, mover.target) else {
        return base;
    };
    let late = if lag > 0.0 { scene.dynamics.late(bone, FOLLOW) } else { None };
    let at = late.unwrap_or(scene.bones[target].frame);
    let rot = if rotation { base.rot.slerp(at.rot * offset.rot, amount).normalize() } else { base.rot };
    let pos = match (position, rotation) {
        (true, true) => base.pos.lerp((at * offset).pos, amount),
        (true, false) => base.pos.lerp(at.pos + apart, amount),
        (false, _) => base.point(scene.bones[bone].solved.pos) - rot * scene.bones[bone].solved.pos,
    };
    Xf::new(rot, pos)
}

/// Every bone that has to be where it ends up before this modifier is worked out: its own, what
/// it goes by, and what those hang from.
pub(crate) fn goes_by(scene: &Scene, index: usize) -> Vec<BoneId> {
    let modifier = &scene.modifiers[index];
    let mut next = vec![modifier.bone];
    next.extend(named_by(modifier));
    let mut seen: Vec<BoneId> = Vec::new();
    while let Some(at) = next.pop() {
        if !seen.contains(&at) {
            seen.push(at);
            next.extend(hangs_from(scene, at));
        }
    }
    seen
}

/// What a modifier points at.
fn named_by(modifier: &Modifier) -> Vec<BoneId> {
    match modifier.kind {
        ModifierKind::Mover(mover) => mover.target.into_iter().chain(mover.points()).collect(),
        ModifierKind::Copy(copy) => copy.source.into_iter().collect(),
        ModifierKind::LookAt(look) => vec![look.target],
        ModifierKind::Unparent(unparent) => unparent.anchor.into_iter().collect(),
        ModifierKind::Ik(ik) => [Some(ik.target), ik.pole, ik.top].into_iter().flatten().collect(),
        _ => Vec::new(),
    }
}

/// What a bone moves along with.
fn hangs_from(scene: &Scene, bone: BoneId) -> Vec<BoneId> {
    let b = &scene.bones[bone];
    let mut out: Vec<BoneId> = b.parent.into_iter().collect();
    if let BoneLink::Free { follow: Some(follow), .. } = b.link {
        out.push(follow);
    }
    if b.rebased {
        out.extend(scene.modifiers.iter().filter(|m| m.bone == bone).filter_map(follows));
    }
    out
}

/// The way something at `from` faces to look at `to`, kept upright.
fn looking(from: Vec3, to: Vec3, was: Quat) -> Quat {
    let Some(ahead) = (to - from).try_normalize() else {
        return was;
    };
    // Straight up or down, the way it was turned says which side is up.
    let up = if ahead.y.abs() > 0.999 { was * Vec3::Y } else { Vec3::Y };
    let Some(right) = ahead.cross(up).try_normalize() else {
        return was;
    };
    Quat::from_mat3(&Mat3::from_cols(right, right.cross(ahead), -ahead)).normalize()
}

/// `looking`, for a camera's Look At, which would otherwise roll as it went round.
pub(crate) fn look_upright(scene: &Scene, bone: BoneId, to: Vec3) -> Quat {
    looking(scene.bones[bone].head(), to, scene.bones[bone].frame.rot)
}

/// How far into the animation a frame is, in seconds, with how long a loop takes.
fn seconds(scene: &Scene, bone: BoneId) -> (f32, Option<f32>) {
    let clock = &scene.dynamics.clock;
    let turn = clock.rigs.iter().find(|t| t.rig == scene.bones[bone].rig);
    let fps = clock.fps.max(1.0);
    ((scene.dynamics.frame - turn.map_or(0.0, |t| t.start as f32)) / fps, turn.and_then(|t| t.round).map(|r| r as f32 / fps))
}

/// How many times round something has gone, `rate` a second. In a loop it goes a whole number
/// of times, at least once, so the last frame runs right into the first.
fn rounds(scene: &Scene, bone: BoneId, rate: f32) -> f32 {
    let (at, round) = seconds(scene, bone);
    match round {
        Some(round) if rate != 0.0 => at / round * (rate * round).abs().round().max(1.0) * rate.signum(),
        _ => at * rate,
    }
}

/// How far a Wave has moved and turned its bone right now, at full strength.
pub(crate) fn wave_at(scene: &Scene, bone: BoneId, movement: Vec3, turn: Vec3, speed: f32, start: f32) -> Xf {
    let at = ((rounds(scene, bone, speed.max(0.0)) + start) * TAU).sin();
    Xf::new(Quat::from_scaled_axis(turn * at * (TAU / 360.0)), movement * at)
}

/// Where a Mover wants its bone to be, or `None` when it has nothing to say.
pub(crate) fn wanted(scene: &Scene, bone: BoneId, mover: &Mover) -> Option<Xf> {
    let b = &scene.bones[bone];
    let now = b.frame;
    match mover.does {
        Does::Orbit { distance, height, start, speed, face } => {
            let around = scene.bones[mover.target?].head();
            let turn = (start + rounds(scene, bone, speed / 360.0) * 360.0).to_radians();
            let up = height.clamp(-89.0, 89.0).to_radians();
            let pos = around + Vec3::new(turn.sin() * up.cos(), up.sin(), turn.cos() * up.cos()) * distance;
            Some(Xf::new(if face { looking(pos, around, now.rot) } else { now.rot }, pos))
        }
        Does::Path { face, closed, .. } => {
            let points: Vec<Vec3> = mover.points().map(|p| scene.bones[p].head()).collect();
            let (pos, ahead) = along(&points, closed, scene.bones[mover.control].pose.pos.x)?;
            Some(Xf::new(if face { looking(pos, pos + ahead, now.rot) } else { now.rot }, pos))
        }
        Does::LimitPosition { axes, min, max } => {
            let at = b.solved.pos.to_array();
            let held = std::array::from_fn(|i| if axes[i] { at[i].clamp(min[i].min(max[i]), max[i].max(min[i])) } else { at[i] });
            Some(b.base * Xf::new(b.solved.rot, Vec3::from_array(held)))
        }
        Does::LimitDistance { min, max } => {
            let from = scene.bones[mover.target?].head();
            let away = now.pos - from;
            let far = away.length();
            let way = away.try_normalize().unwrap_or(Vec3::Y);
            Some(Xf::new(now.rot, from + way * far.clamp(min.max(0.0), max.max(min).max(0.0))))
        }
        Does::Floor { gap } => {
            let under = scene.dynamics.floor + gap - now.pos.y + lowest(scene, bone);
            Some(Xf::new(now.rot, now.pos + Vec3::Y * under.max(0.0)))
        }
        Does::Lag { .. } => scene.dynamics.late(bone, LAG),
        Does::Follow { .. } | Does::DollyZoom { .. } | Does::FocusOn | Does::Wave { .. } | Does::Smart(_) => None,
    }
}

/// How far below its own spot the lowest corner of what a bone moves is. An IK target stands
/// for the foot or hand on it.
fn lowest(scene: &Scene, bone: BoneId) -> f32 {
    let limb = if scene.bones[bone].kind.is_control() { modifiers::owner_of(scene, bone) } else { bone };
    let into = scene.bones[limb].frame.inverse();
    let turned = scene.bones[bone].frame.rot;
    // One solid block has its target at its far end and tips, so its own turn goes for nothing.
    if limb != bone && modifiers::ik_of(scene, limb).is_some_and(|i| matches!(scene.modifiers[i].kind, ModifierKind::Ik(ik) if ik.is_one_bone())) {
        return 0.0;
    }
    let mut down = 0.0f32;
    for part in scene.rigs[scene.bones[limb].rig].parts.iter().filter(|p| !scene.part_is_removed(**p) && scene.part_owner(**p) == Some(limb)) {
        let part = &scene.parts[*part];
        let (middle, size) = part.drawn_box();
        for corner in 0..8 {
            let side = Vec3::from_array(std::array::from_fn(|i| if corner >> i & 1 == 1 { 0.5 } else { -0.5 }));
            down = down.max(-(turned * into.point(part.world.point(middle + side * size))).y);
        }
    }
    down
}

/// The spot this share of the way along a curve through the points, and the way it goes there.
/// It's measured first, so something goes along it at an even speed.
pub fn along(points: &[Vec3], closed: bool, share: f32) -> Option<(Vec3, Vec3)> {
    let line = path_line(points, closed);
    let [first, .., last] = line.as_slice() else {
        return points.first().map(|p| (*p, Vec3::ZERO));
    };
    let share = if closed && !(0.0..=1.0).contains(&share) { share.rem_euclid(1.0) } else { share.clamp(0.0, 1.0) };
    let mut left = share * line.windows(2).map(|w| w[0].distance(w[1])).sum::<f32>();
    for pair in line.windows(2) {
        let long = pair[0].distance(pair[1]);
        if left <= long && long > 0.0 {
            return Some((pair[0].lerp(pair[1], left / long), pair[1] - pair[0]));
        }
        left -= long;
    }
    Some((*last, *last - line.get(line.len().wrapping_sub(2)).copied().unwrap_or(*first)))
}

/// The curve through the points as a line of short pieces, for measuring and drawing.
pub fn path_line(points: &[Vec3], closed: bool) -> Vec<Vec3> {
    let count = points.len() as isize;
    if count < 2 {
        return points.to_vec();
    }
    let at = |i: isize| if closed { points[i.rem_euclid(count) as usize] } else { points[i.clamp(0, count - 1) as usize] };
    let mut line = vec![points[0]];
    for span in 0..if closed { count } else { count - 1 } {
        let [a, b, c, d] = [at(span - 1), at(span), at(span + 1), at(span + 2)];
        for step in 1..=PATH_STEPS {
            let t = step as f32 / PATH_STEPS as f32;
            line.push(0.5 * (2.0 * b + (c - a) * t + (2.0 * a - 5.0 * b + 4.0 * c - d) * t * t + (3.0 * b - a - 3.0 * c + d) * t * t * t));
        }
    }
    line
}

/// A camera's field of view as it shows, in degrees, with any Dolly Zoom on it.
pub fn fov(scene: &Scene, camera: BoneId) -> f32 {
    let mut fov = scene.bones[camera].value;
    for (modifier, mover) in on(scene, camera) {
        if let (Does::DollyZoom { width }, Some(target)) = (mover.does, mover.target) {
            let held = view_for(width, scene.bones[camera].head().distance(scene.bones[target].head()));
            fov += (held - fov) * modifiers::influence(scene, modifier);
        }
    }
    fov.clamp(LEAST_FOV, MOST_FOV)
}

/// The field of view that has this much of the world in it, this far away.
fn view_for(width: f32, away: f32) -> f32 {
    (width * 0.5 / away.max(0.01)).atan().to_degrees() * 2.0
}

/// How far away a camera's Focus On has it sharp, and how strongly.
pub(crate) fn focus(scene: &Scene, camera: BoneId) -> Option<(f32, f32)> {
    on(scene, camera).find_map(|(modifier, mover)| {
        let target = mover.target.filter(|_| mover.does == Does::FocusOn)?;
        Some((scene.bones[camera].head().distance(scene.bones[target].head()), modifiers::influence(scene, modifier)))
    })
}

fn on(scene: &Scene, bone: BoneId) -> impl Iterator<Item = (&Modifier, &Mover)> {
    scene.modifiers.iter().filter(move |m| m.bone == bone).filter_map(|m| if let ModifierKind::Mover(mover) = &m.kind { Some((m, mover)) } else { None })
}

/// Whether something goes where `bone` goes, so going by it would chase its own tail.
pub fn leads_back(scene: &Scene, from: BoneId, bone: BoneId) -> bool {
    let mut seen = vec![false; scene.bones.len()];
    let mut next = vec![from];
    while let Some(at) = next.pop() {
        if at == bone {
            return true;
        }
        if std::mem::replace(&mut seen[at], true) {
            continue;
        }
        next.extend(hangs_from(scene, at));
        // A knee goes where its foot's target does.
        for (index, modifier) in scene.modifiers.iter().enumerate() {
            if !named_by(modifier).is_empty() && modifiers::driven_bones(scene, index).contains(&at) {
                next.extend(named_by(modifier));
            }
        }
    }
    false
}

/// Everything a modifier on `bone` can go by: joints, cameras, shapes and IK targets of every
/// rig but the ones that go where it goes.
pub fn targets_for(scene: &Scene, bone: BoneId) -> Vec<BoneId> {
    let live = |b: &BoneId| {
        let it = &scene.bones[*b];
        !it.removed && !scene.rigs[it.rig].removed && !it.kind.is_hidden() && it.kind != BoneKind::PathPoint
    };
    (0..scene.bones.len()).filter(live).filter(|b| !leads_back(scene, *b, bone)).collect()
}

/// Adds one of these to a bone, a control, a camera or a shape. Nothing moves until it's told
/// what to go by. Returns the control for how strongly it acts.
pub fn add(scene: &mut Scene, bone: BoneId, kind: u8) -> BoneId {
    modifiers::steadily(scene, |scene| {
        let (rig, name) = (scene.bones[bone].rig, scene.bones[bone].name.clone());
        let is_joint = scene.bones[bone].kind.is_joint();
        let control = scene.add_control(format!("{name} {}", label(kind)), BoneKind::Dial, rig, Xf::IDENTITY, 1.0);
        scene.bones[control].link = BoneLink::Free { rest: Xf::IDENTITY, follow: Some(bone) };
        let pos = scene.bones[bone].solved.pos;
        let does = match kind {
            FOLLOW => Does::Follow { position: true, rotation: true, offset: Xf::IDENTITY, apart: Vec3::ZERO, lag: 0.0 },
            ORBIT => Does::Orbit { distance: 8.0, height: 15.0, start: 0.0, speed: 45.0, face: true },
            DOLLY_ZOOM => Does::DollyZoom { width: 5.0 },
            FOCUS_ON => Does::FocusOn,
            PATH => Does::Path { points: new_points(scene, bone, &name), face: false, closed: false },
            LIMIT_POSITION => Does::LimitPosition { axes: [false; 3], min: (pos - 1.0).to_array(), max: (pos + 1.0).to_array() },
            LIMIT_DISTANCE => Does::LimitDistance { min: 0.0, max: 10.0 },
            FLOOR => Does::Floor { gap: 0.0 },
            LAG => Does::Lag { seconds: 0.2 },
            // Where strands fork is what carries them, like a head its hair.
            SMART => Does::Smart(SmartBone { hold: crate::spring::forks_at(scene, bone), ..Default::default() }),
            _ if is_joint => Does::Wave { movement: Vec3::ZERO, turn: Vec3::X * 3.0, speed: 0.5, start: 0.0 },
            _ => Does::Wave { movement: Vec3::Y * 0.25, turn: Vec3::ZERO, speed: 0.5, start: 0.0 },
        };
        scene.modifiers.push(Modifier { bone, enabled: true, kind: ModifierKind::Mover(Mover { control, target: None, does }) });
        if kind == FOCUS_ON && crate::camera_effects::find(scene, bone, CameraEffect::DepthOfField).is_none() {
            crate::camera_effects::add(scene, bone, CameraEffect::DepthOfField);
        }
        control
    })
}

/// Four points for a new path, from where the bone is to a little way ahead of it.
fn new_points(scene: &mut Scene, bone: BoneId, name: &str) -> [Option<BoneId>; MAX_POINTS] {
    let (from, rig) = (scene.bones[bone].frame, scene.bones[bone].rig);
    let ahead = (from.rot * Vec3::NEG_Z).with_y(0.0).try_normalize().unwrap_or(Vec3::NEG_Z);
    std::array::from_fn(|i| {
        (i < 4).then(|| scene.add_control(format!("{name} Path {}", i + 1), BoneKind::PathPoint, rig, Xf::new(Quat::IDENTITY, from.pos + ahead * (POINTS_APART * i as f32)), 1.0))
    })
}

fn mover_at(scene: &mut Scene, index: usize) -> Option<&mut Mover> {
    if let Some(Modifier { kind: ModifierKind::Mover(mover), .. }) = scene.modifiers.get_mut(index) { Some(mover) } else { None }
}

/// Adds a point to the end of a path, on past the last one. Returns it, or `None` when it has
/// as many as it can.
pub fn add_point(scene: &mut Scene, index: usize) -> Option<BoneId> {
    let bone = scene.modifiers[index].bone;
    let mover = *mover_at(scene, index)?;
    let have: Vec<BoneId> = mover.points().collect();
    if have.len() >= MAX_POINTS {
        return None;
    }
    let at = |i: usize| scene.bones[have[i]].head();
    let pos = match have.len() {
        0 => scene.bones[bone].head(),
        1 => at(0) + Vec3::NEG_Z * POINTS_APART,
        n => at(n - 1) + (at(n - 1) - at(n - 2)).clamp_length(0.5, 20.0),
    };
    let name = format!("{} Path {}", scene.bones[bone].name, have.len() + 1);
    let point = scene.add_control(name, BoneKind::PathPoint, scene.bones[bone].rig, Xf::new(Quat::IDENTITY, pos), 1.0);
    if let Some(Mover { does: Does::Path { points, .. }, .. }) = mover_at(scene, index) {
        points[have.len()] = Some(point);
    }
    scene.evaluate();
    Some(point)
}

/// Puts a path through these spots in the world, with as many points as it takes. Returns the
/// ones that went.
pub fn set_points(scene: &mut Scene, index: usize, spots: &[Vec3]) -> Vec<BoneId> {
    let mut gone = Vec::new();
    let count = |scene: &Scene| if let ModifierKind::Mover(mover) = scene.modifiers[index].kind { mover.points().count() } else { 0 };
    let spots = &spots[..spots.len().min(MAX_POINTS)];
    while count(scene) > spots.len().max(2) {
        gone.extend(remove_point(scene, index));
    }
    while count(scene) < spots.len() && add_point(scene, index).is_some() {}
    if let ModifierKind::Mover(mover) = scene.modifiers[index].kind {
        for (point, spot) in mover.points().zip(spots) {
            scene.bones[point].pose = scene.pose_at(point, Xf::new(Quat::IDENTITY, *spot));
        }
    }
    scene.evaluate();
    gone
}

/// Takes a path's last point away. It keeps two, since one isn't a path.
pub fn remove_point(scene: &mut Scene, index: usize) -> Vec<BoneId> {
    let mut gone = Vec::new();
    if let Some(Mover { does: Does::Path { points, .. }, .. }) = mover_at(scene, index) {
        let count = points.iter().flatten().count();
        if count > 2 {
            gone.extend(points[count - 1].take());
        }
    }
    modifiers::drop_controls(scene, gone)
}

/// Picks what a modifier goes by, starting from how things are now so that nothing jumps.
pub fn set_target(scene: &mut Scene, index: usize, target: Option<BoneId>) {
    modifiers::steadily(scene, |scene| {
        let bone = scene.modifiers[index].bone;
        // Where it is by itself, with this out of the way.
        let was = std::mem::replace(&mut scene.modifiers[index].enabled, false);
        scene.evaluate();
        let (here, base, view) = (scene.bones[bone].frame, scene.bones[bone].base, scene.bones[bone].value);
        let there = target.map(|t| scene.bones[t].frame);
        let Some(mover) = mover_at(scene, index) else {
            return;
        };
        mover.target = target;
        if let Some(there) = there {
            let away = here.pos - there.pos;
            match &mut mover.does {
                Does::Follow { offset, apart, .. } => (*offset, *apart) = (there.inverse() * base, base.pos - there.pos),
                Does::Orbit { distance, height, start, .. } if away.length() > 0.1 => {
                    *distance = away.length();
                    *height = (away.y / away.length()).clamp(-1.0, 1.0).asin().to_degrees().clamp(-89.0, 89.0);
                    *start = away.x.atan2(away.z).to_degrees();
                }
                Does::DollyZoom { width } => *width = 2.0 * away.length() * (view.clamp(LEAST_FOV, MOST_FOV).to_radians() * 0.5).tan(),
                Does::LimitDistance { min, max } => {
                    *max = max.max(away.length());
                    *min = min.min(away.length());
                }
                _ => {}
            }
        }
        scene.modifiers[index].enabled = was;
    });
}

/// What baking a camera's Dolly Zoom or Focus On writes in place of a control's own pose and
/// number: the field of view, or the distance its Depth of Field is sharp at.
pub(crate) fn baked(scene: &Scene, bone: BoneId, kinds: &[u8], pose: Xf, value: f32) -> (Xf, f32) {
    match scene.bones[bone].kind {
        BoneKind::Camera if kinds.contains(&DOLLY_ZOOM) => (pose, fov(scene, bone)),
        BoneKind::Effect(CameraEffect::DepthOfField) if kinds.contains(&FOCUS_ON) => {
            let camera = crate::camera_effects::camera_of(scene, bone);
            let sharp = camera.and_then(|c| focus(scene, c)).map_or(pose.pos.x, |(far, amount)| pose.pos.x + (far - pose.pos.x) * amount);
            (Xf::new(pose.rot, pose.pos.with_x(sharp)), value)
        }
        _ => (pose, value),
    }
}
