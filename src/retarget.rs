//! Puts a rig's animation on another rig. Like the rig logic, this has no interface code.
//!
//! Joints are matched by the name of what they move, as Roblox finds a Pose's joint. Where
//! one has the same axes on both rigs it keeps its keys, curves and all, and only how far
//! it moves is scaled, by how high each rig's hips are.
//!
//! R6 and R15 only share a head. Between those two, the body goes by its hips, and each limb
//! by where its wrist or ankle ends up. An R6 limb is one solid part, so it shows a bend by
//! sliding into the body, as Kaye's IK has it: a bent R15 leg becomes an R6 one slid up, and
//! one slid up becomes a bent knee.
//!
//! That can only be worked out a frame at a time, and so can a joint whose axes differ or
//! that a modifier moves. Those get new keys where the old ones were, and more only where
//! it takes them to stay true, see `follow_motion`.

use std::collections::{BTreeMap, BTreeSet};

use glam::{Quat, Vec3};

use crate::animation::{Animation, Easing, Fit, FrameNumber, Track, follow_motion};
use crate::dynamics;
use crate::export::pose_name;
use crate::math::Xf;
use crate::modifiers;
use crate::scene::{BoneId, BoneLink, Drive, PartId, RigId, Scene};

/// How close the new keys stay to the motion. A foot at the end of a leg that's half a
/// degree off is a fiftieth of a stud away, which is too little to see slide.
const STUDS: f32 = 0.01;
const DEGREES: f32 = 0.5;
/// Closer than this to no pose at all is no pose, and a pair of axes this close is the same.
const STILL: f32 = 1e-3;
/// How far a knee or elbow folds at most.
const MOST_FOLD: f32 = 2.7;

/// A limb as each kind of rig has it, and which way it folds, about the axis running from
/// the rig's left to its right. Characters face -Z, so knees fold back and elbows forward.
struct LimbNames {
    six: &'static str,
    fifteen: [&'static str; 3],
    fold: f32,
}

const LIMBS: [LimbNames; 4] = [
    LimbNames { six: "Left Arm", fifteen: ["LeftUpperArm", "LeftLowerArm", "LeftHand"], fold: 1.0 },
    LimbNames { six: "Right Arm", fifteen: ["RightUpperArm", "RightLowerArm", "RightHand"], fold: 1.0 },
    LimbNames { six: "Left Leg", fifteen: ["LeftUpperLeg", "LeftLowerLeg", "LeftFoot"], fold: -1.0 },
    LimbNames { six: "Right Leg", fifteen: ["RightUpperLeg", "RightLowerLeg", "RightFoot"], fold: -1.0 },
];
const SIX_BODY: &str = "Torso";
const SIX_LEGS: [&str; 2] = ["Left Leg", "Right Leg"];
const FIFTEEN_HIPS: &str = "LowerTorso";
const FIFTEEN_CHEST: &str = "UpperTorso";
const FIFTEEN_LEGS: [&str; 2] = ["LeftUpperLeg", "RightUpperLeg"];

struct Joint {
    bone: BoneId,
    /// The name of what it moves.
    name: String,
    /// The joint it hangs from, which is always earlier in the list.
    parent: Option<usize>,
    /// Where it sits with no pose, as seen from the part the rig stands on.
    rest: Xf,
    /// Where its far end is, the same way.
    tail: Vec3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    Six,
    Fifteen,
    Other,
}

/// A rig's joints with no pose on them.
struct Skeleton {
    joints: Vec<Joint>,
    family: Family,
    /// Takes a place in the world to one seen from the part the rig stands on.
    space: Xf,
    /// Between the tops of the legs, or the top joint for a rig with no legs to go by.
    hips: Vec3,
    /// The lowest point of what the joints move.
    floor: f32,
}

/// The part a rig's joints all hang from in the end, which is what it stands on.
fn standing_on(scene: &Scene, rig: RigId, top: Option<BoneId>) -> Option<PartId> {
    let hangs_from = top.and_then(|bone| match scene.bones[bone].link {
        BoneLink::Joint { part0, .. } => Some(part0),
        BoneLink::Skinned { parent_part, .. } => parent_part,
        BoneLink::Free { .. } => None,
    });
    let root_of = |mut part: PartId| {
        for _ in 0..scene.parts.len() {
            match scene.parts[part].drive {
                Drive::Root => return Some(part),
                Drive::Rigid { parent, .. } => part = parent,
                Drive::Bone(_) => return None,
            }
        }
        None
    };
    hangs_from.and_then(root_of).or_else(|| scene.rigs[rig].parts.iter().copied().find(|p| scene.parts[*p].drive == Drive::Root))
}

impl Skeleton {
    fn of(scene: &Scene, rig: RigId) -> Self {
        let mut bones = scene.joints(rig);
        let above = |bone: BoneId| std::iter::successors(scene.bones[bone].parent, |b| scene.bones[*b].parent);
        bones.sort_by_key(|b| above(*b).count());
        let rest = scene.rest_pose();
        let space = standing_on(scene, rig, bones.first().copied()).map_or(scene.rigs[rig].placement, |part| rest.parts[part]).inverse();
        let joints: Vec<Joint> = bones
            .iter()
            .map(|&bone| {
                let at = space * rest.bones[bone];
                let parent = above(bone).find_map(|b| bones.iter().position(|other| *other == b));
                Joint { bone, name: pose_name(scene, bone), parent, rest: at, tail: at.point(scene.bones[bone].tail_local) }
            })
            .collect();
        let moved = bones.iter().filter_map(|bone| match scene.bones[*bone].link {
            BoneLink::Joint { part1, .. } => Some(part1),
            _ => None,
        });
        let bottoms = moved.map(|part| {
            let (at, half) = (space * rest.parts[part], scene.parts[part].size * 0.5);
            at.pos.y - (0..3).map(|axis| (at.rot * Vec3::AXES[axis]).y.abs() * half[axis]).sum::<f32>()
        });
        // A skinned mesh is one part no joint moves, so only its bones say where it ends.
        let ends = joints.iter().flat_map(|j| [j.rest.pos.y, j.tail.y]);
        let floor = bottoms.chain(ends).fold(f32::INFINITY, f32::min);
        let at = |name: &str| joints.iter().find(|j| j.name == name).map(|j| j.rest.pos);
        let family = if at(FIFTEEN_HIPS).is_some() && at(FIFTEEN_CHEST).is_some() {
            Family::Fifteen
        } else if at(SIX_BODY).is_some() && LIMBS.iter().any(|limb| at(limb.six).is_some()) {
            Family::Six
        } else {
            Family::Other
        };
        let (legs, body) = if family == Family::Six { (SIX_LEGS, SIX_BODY) } else { (FIFTEEN_LEGS, FIFTEEN_HIPS) };
        let hips = match (at(legs[0]), at(legs[1])) {
            (Some(left), Some(right)) => (left + right) * 0.5,
            _ => at(body).or(joints.first().map(|j| j.rest.pos)).unwrap_or(Vec3::ZERO),
        };
        Self { joints, family, space, hips, floor }
    }

    fn named(&self, name: &str) -> Option<usize> {
        self.joints.iter().position(|j| j.name == name)
    }

    /// The joints this one hangs from, nearest first.
    fn above(&self, joint: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(self.joints[joint].parent, |j| self.joints[*j].parent)
    }

    /// The joint that does what another rig's does. A name can repeat, so what each hangs
    /// from counts too, and how a name is written doesn't matter when nothing fits exactly.
    fn matching(&self, other: &Skeleton, joint: usize) -> Option<usize> {
        let parent_name = |skeleton: &Skeleton, j: usize| skeleton.joints[j].parent.map(|p| skeleton.joints[p].name.clone());
        let (name, parent) = (&other.joints[joint].name, parent_name(other, joint));
        let mut same = (0..self.joints.len()).filter(|j| self.joints[*j].name == *name);
        let nested = same.clone().find(|j| parent_name(self, *j) == parent);
        nested.or_else(|| same.next()).or_else(|| (0..self.joints.len()).find(|j| plain(&self.joints[*j].name) == plain(name)))
    }
}

/// A name with no spaces, marks, capitals or prefix, so "rig:Left_Hand" finds "Left Hand".
fn plain(name: &str) -> String {
    name.rsplit(':').next().unwrap_or(name).chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// An R15 limb as it hangs, which both directions measure from.
#[derive(Clone, Copy)]
struct Hang {
    upper: Vec3,
    lower: Vec3,
    /// From the shoulder or hip to the end of the hand or foot.
    whole: Vec3,
}

impl Hang {
    /// `None` for one that doesn't hang down, which none of this would be true of.
    fn of(rig: &Skeleton, upper: usize, lower: usize, end: Option<usize>) -> Option<Self> {
        let (pivot, middle) = (rig.joints[upper].rest.pos, rig.joints[lower].rest.pos);
        let wrist = end.map_or(rig.joints[lower].tail, |end| rig.joints[end].rest.pos);
        let tip = end.map_or(wrist, |end| rig.joints[end].tail);
        let hang = Self { upper: middle - pivot, lower: wrist - middle, whole: tip - pivot };
        let reach = hang.upper + hang.lower;
        (reach.y < -0.5 * reach.length() && hang.whole.y < 0.0).then_some(hang)
    }

    fn reach(&self) -> Vec3 {
        self.upper + self.lower
    }

    /// How far the elbow or knee folds for the wrist or ankle to be this far away.
    fn fold_for(&self, distance: f32, way: f32) -> f32 {
        let (a, b) = (self.upper, self.lower);
        // The distance goes up and down with the cosine of the fold.
        let (cos, sin) = (a.y * b.y + a.z * b.z, a.z * b.y - a.y * b.z);
        let (size, straight) = (cos.hypot(sin), sin.atan2(cos));
        let wanted = (distance * distance - a.length_squared() - b.length_squared()) * 0.5 - a.x * b.x;
        straight + way * (wanted / size.max(1e-6)).clamp(-1.0, 1.0).acos().min(MOST_FOLD)
    }
}

#[derive(Clone, Copy)]
struct Limb {
    /// The one joint R6 has.
    six: usize,
    upper: usize,
    lower: usize,
    end: Option<usize>,
    hang: Hang,
    fold: f32,
}

impl Limb {
    /// Every limb both rigs have, hanging down as it should.
    fn all(six: &Skeleton, fifteen: &Skeleton) -> Vec<Self> {
        let limb = |names: &LimbNames| {
            let [upper, lower, end] = names.fifteen.map(|name| fifteen.named(name));
            let (whole, upper, lower) = (six.named(names.six)?, upper?, lower?);
            let hang = Hang::of(fifteen, upper, lower, end)?;
            let hangs = six.joints[whole].tail.y < six.joints[whole].rest.pos.y - STILL;
            hangs.then_some(Self { six: whole, upper, lower, end, hang, fold: names.fold })
        };
        LIMBS.iter().filter_map(limb).collect()
    }
}

/// What one joint of the other rig gets its motion from.
#[derive(Clone, Copy)]
enum Step {
    /// The same joint.
    Same(usize),
    /// A body that turns as one joint does, with its hips where another has them.
    Body { turns: usize, hips: usize },
    /// One of the joints of an R15 limb, from an R6 one.
    Upper(Limb),
    Lower(Limb),
    End(Limb),
    /// An R6 limb, from an R15 one.
    Whole(Limb),
}

struct Plan<'a> {
    from: &'a Skeleton,
    to: &'a Skeleton,
    steps: Vec<Option<Step>>,
    /// How much higher the other rig's hips are.
    scale: f32,
}

impl<'a> Plan<'a> {
    fn new(from: &'a Skeleton, to: &'a Skeleton) -> Self {
        let mut steps: Vec<Option<Step>> = (0..to.joints.len()).map(|joint| from.matching(to, joint).map(Step::Same)).collect();
        match (from.family, to.family) {
            (Family::Six, Family::Fifteen) => {
                if let (Some(body), Some(hips)) = (from.named(SIX_BODY), to.named(FIFTEEN_HIPS)) {
                    steps[hips] = Some(Step::Body { turns: body, hips: body });
                }
                for limb in Limb::all(from, to) {
                    steps[limb.upper] = Some(Step::Upper(limb));
                    steps[limb.lower] = Some(Step::Lower(limb));
                    if let Some(end) = limb.end {
                        steps[end] = Some(Step::End(limb));
                    }
                }
            }
            (Family::Fifteen, Family::Six) => {
                if let (Some(body), Some(turns), Some(hips)) = (to.named(SIX_BODY), from.named(FIFTEEN_CHEST), from.named(FIFTEEN_HIPS)) {
                    steps[body] = Some(Step::Body { turns, hips });
                }
                for limb in Limb::all(to, from) {
                    steps[limb.six] = Some(Step::Whole(limb));
                }
            }
            _ => {}
        }
        let height = |rig: &Skeleton| rig.hips.y - rig.floor;
        let scale = height(to) / height(from);
        Self { from, to, steps, scale: if scale.is_finite() && scale > 0.0 { scale.clamp(0.05, 20.0) } else { 1.0 } }
    }

    /// The nearest joint above this one on the other rig that gets any motion.
    fn carrier(&self, joint: usize) -> Option<usize> {
        self.to.above(joint).find(|j| self.steps[*j].is_some())
    }

    /// What stands in for a carrier on the first rig: the joint above this one's match that
    /// ends up where the carrier does.
    fn stand_in(&self, carrier: Option<usize>, source: usize) -> Option<usize> {
        let joint = match self.steps[carrier?]? {
            Step::Same(joint) | Step::Body { turns: joint, .. } => joint,
            Step::Upper(limb) | Step::Lower(limb) | Step::End(limb) => limb.six,
            Step::Whole(limb) => limb.end.unwrap_or(limb.lower),
        };
        self.from.above(source).find(|j| *j == joint)
    }

    /// The joints above one of the first rig's whose motion its match has to take in, since
    /// nothing on the other rig has it.
    fn taken_in(&self, source: usize, stand_in: Option<usize>) -> Vec<usize> {
        self.from.above(source).take_while(|j| Some(*j) != stand_in).collect()
    }

    /// Every joint of the first rig that moves this one, the one it takes after most first.
    fn feeds(&self, joint: usize) -> Vec<usize> {
        let mut feeds = match self.steps[joint] {
            None => return Vec::new(),
            Some(Step::Same(source)) => {
                let carrier = self.carrier(joint);
                let mut feeds = vec![source];
                feeds.extend(self.taken_in(source, self.stand_in(carrier, source)));
                // An R6 limb doesn't turn quite as any one joint of an R15 limb does.
                if let Some(Step::Whole(limb)) = carrier.and_then(|c| self.steps[c]) {
                    feeds.extend([limb.lower, limb.upper]);
                }
                feeds
            }
            Some(Step::Body { turns, hips }) => {
                let mut feeds = vec![turns, hips];
                feeds.extend(self.from.above(turns).chain(self.from.above(hips)));
                feeds
            }
            Some(Step::Upper(limb) | Step::Lower(limb) | Step::End(limb)) => vec![limb.six],
            Some(Step::Whole(limb)) => {
                let body = self.carrier(joint).and_then(|c| self.steps[c]);
                let chest = match body {
                    // Legs hang from the hips, which an R6 body turns with the chest.
                    Some(Step::Body { turns, .. }) if !self.from.above(limb.upper).any(|j| j == turns) => Some(turns),
                    _ => None,
                };
                [Some(limb.upper), Some(limb.lower), limb.end, chest].into_iter().flatten().collect()
            }
        };
        let mut seen = BTreeSet::new();
        feeds.retain(|j| seen.insert(*j));
        feeds
    }

    /// Whether a joint can keep its keys as they are, with only how far it moves scaled.
    fn keeps_keys(&self, joint: usize, moved: &dyn Fn(usize) -> bool) -> Option<usize> {
        let Some(Step::Same(source)) = self.steps[joint] else { return None };
        let carrier = self.carrier(joint);
        let stand_in = self.stand_in(carrier, source);
        let same_above = carrier.is_none_or(|c| stand_in.is_some() && matches!(self.steps[c], Some(Step::Same(_))));
        let quiet = self.taken_in(source, stand_in).into_iter().all(|j| !moved(j));
        let same_axes = self.from.joints[source].rest.rot.angle_between(self.to.joints[joint].rest.rot) < STILL;
        (same_above && quiet && same_axes).then_some(source)
    }

    /// The other rig's poses for one frame of the first's, given as where each of its joints is.
    fn poses(&self, now: &[Xf]) -> Vec<Xf> {
        let (from, to) = (&self.from.joints, &self.to.joints);
        // How each joint has turned from where it rests, and where it has taken a point.
        let turned = |j: usize| now[j].rot * from[j].rest.rot.inverse();
        let taken = |j: usize, point: Vec3| (now[j] * from[j].rest.inverse()).point(point);
        let mut placed: Vec<Xf> = Vec::with_capacity(to.len());
        let mut poses = Vec::with_capacity(to.len());
        let mut folded: BTreeMap<usize, (Quat, Quat)> = BTreeMap::new();
        for (joint, details) in to.iter().enumerate() {
            let rest = details.rest;
            let above = details.parent.map_or(Xf::IDENTITY, |p| placed[p] * to[p].rest.inverse());
            let base = above * rest;
            let frame = match self.steps[joint] {
                None => base,
                Some(Step::Same(source)) => {
                    let pivot = from[source].rest.pos;
                    let (carried, turn) = self.stand_in(self.carrier(joint), source).map_or((pivot, Quat::IDENTITY), |j| (taken(j, pivot), turned(j)));
                    let moved = turn.inverse() * (now[source].pos - carried);
                    Xf::new(turned(source) * rest.rot, base.pos + above.rot * moved * self.scale)
                }
                Some(Step::Body { turns, hips }) => {
                    let (theirs, ours) = (self.from.hips, self.to.hips);
                    let turn = turned(turns);
                    Xf::new(turn * rest.rot, ours + (taken(hips, theirs) - theirs) * self.scale + turn * (rest.pos - ours))
                }
                Some(Step::Upper(limb)) => {
                    let turn = turned(limb.six);
                    let pivot = from[limb.six].rest.pos;
                    let carried = from[limb.six].parent.map_or(pivot, |p| taken(p, pivot));
                    let longer = limb.hang.whole.y / (from[limb.six].tail - pivot).y;
                    let slid = turn.inverse() * (now[limb.six].pos - carried) * longer;
                    let (mut upper, mut fold) = (turn, 0.0);
                    if slid.length() > STILL {
                        let goal = limb.hang.reach() + slid;
                        fold = limb.hang.fold_for(goal.length(), limb.fold);
                        let reached = limb.hang.upper + Quat::from_rotation_x(fold) * limb.hang.lower;
                        upper = turn * arc(reached, goal);
                    }
                    folded.insert(limb.upper, (upper * Quat::from_rotation_x(fold), turn));
                    Xf::new(upper * rest.rot, base.pos)
                }
                Some(Step::Lower(limb)) => Xf::new(folded.get(&limb.upper).map_or(above.rot, |f| f.0) * rest.rot, base.pos),
                Some(Step::End(limb)) => Xf::new(folded.get(&limb.upper).map_or(above.rot, |f| f.1) * rest.rot, base.pos),
                Some(Step::Whole(limb)) => {
                    let (pivot, hung_from) = (from[limb.upper].rest.pos, from[limb.upper].parent);
                    let carried = hung_from.map_or(pivot, |p| taken(p, pivot));
                    let wrist = limb.end.map_or_else(|| taken(limb.lower, from[limb.lower].tail), |end| now[end].pos);
                    // How a straight limb would have to turn and slide to reach as far.
                    let (turn, slid) = straightened(limb.hang.reach(), turned(limb.upper), wrist - carried);
                    let whole = details.tail - rest.pos;
                    let spot = Vec3::new(whole.x, whole.y * limb.hang.reach().y / limb.hang.whole.y, whole.z);
                    let mut goal = turn * (spot + Vec3::Y * slid * (whole.y / limb.hang.whole.y));
                    // An R6 body turns with the chest. Legs stay under the hips all the same.
                    if let (Some(hips), Some(body)) = (hung_from, details.parent) {
                        let middle = self.to.hips;
                        let held = (placed[body] * to[body].rest.inverse()).point(middle) + turned(hips) * (rest.pos - middle);
                        goal += held - base.pos;
                    }
                    let (turn, slid) = straightened(spot, turn, goal);
                    Xf::new(turn * rest.rot, base.pos + turn * Vec3::Y * slid)
                }
            };
            let frame = Xf::new(frame.rot.normalize(), frame.pos);
            let pose = base.inverse() * frame;
            // Rounding shouldn't leave a joint with a position nobody gave it.
            let pos = if pose.pos.length() < STILL { Vec3::ZERO } else { pose.pos };
            placed.push(base * Xf::new(pose.rot, pos));
            poses.push(Xf::new(pose.rot, pos));
        }
        poses
    }
}

/// How a solid limb turns, starting from `turn`, and how far it slides up along itself for
/// its wrist or ankle to get to `goal`. `rest` is where that is as the limb hangs, and both
/// are from its shoulder or hip. Out of reach, it only points there.
fn straightened(rest: Vec3, turn: Quat, goal: Vec3) -> (Quat, f32) {
    let across = rest.x * rest.x + rest.z * rest.z;
    let slid = (-rest.y - (goal.length_squared() - across).max(0.0).sqrt()).clamp(0.0, -rest.y);
    (arc(turn * (rest + Vec3::Y * slid), goal) * turn, slid)
}

/// The shortest turn from one direction to another.
fn arc(from: Vec3, to: Vec3) -> Quat {
    match (from.try_normalize(), to.try_normalize()) {
        (Some(from), Some(to)) => Quat::from_rotation_arc(from, to),
        _ => Quat::IDENTITY,
    }
}

/// A track whose joint has the same axes on the other rig, moving `scale` as far.
fn scaled(track: &Track, scale: f32) -> Track {
    let mut track = track.clone();
    if (scale - 1.0).abs() < 1e-4 {
        return track;
    }
    for key in track.keys.iter_mut() {
        key.pose.pos *= scale;
        for handles in key.handles[..3].iter_mut().flatten() {
            handles.left[1] *= scale;
            handles.right[1] *= scale;
        }
    }
    track
}

fn is_still(pose: &Xf) -> bool {
    pose.pos.length() < STILL && pose.rot.angle_between(Quat::IDENTITY) < STILL
}

/// An animation's keys as another rig has them.
#[derive(Clone, Debug, Default)]
pub struct Copied {
    pub tracks: BTreeMap<BoneId, Track>,
    /// How many joints that move have nothing like them on the other rig.
    pub unmatched: usize,
}

/// Works out one animation's keys for another rig. `None` when the two rigs have no joints
/// in common.
pub fn copy_keys(scene: &Scene, animation: &Animation, clip: usize, to: RigId) -> Option<Copied> {
    let rig = animation.clips[clip].rig;
    let (from, other) = (Skeleton::of(scene, rig), Skeleton::of(scene, to));
    let plan = Plan::new(&from, &other);
    if plan.steps.iter().all(Option::is_none) {
        return None;
    }

    let mut world = scene.clone();
    let playing = animation.playing_clip(&mut world, clip);
    // One that's already playing keeps any pose that isn't keyed, as an export of it does.
    if animation.active_clip(rig) != Some(clip) {
        playing.rest_unkeyed(&mut world, rig);
    }
    let driven: BTreeSet<BoneId> = (0..world.modifiers.len()).flat_map(|index| modifiers::driven_bones(&world, index)).collect();
    let controls: Vec<BoneId> = world.modifiers.iter().filter(|m| world.bones[m.bone].rig == rig).flat_map(modifiers::controls_of).collect();
    let keys = |joint: usize| playing.tracks.get(&from.joints[joint].bone);
    let posed = |joint: usize| !is_still(&world.bones[from.joints[joint].bone].pose);
    let is_driven = |joint: usize| driven.contains(&from.joints[joint].bone);
    let moved = |joint: usize| keys(joint).is_some() || is_driven(joint) || posed(joint);

    let mut copied = Copied::default();
    let mut used = BTreeSet::new();
    let mut sampled: Option<(FrameNumber, Vec<Vec<Xf>>)> = None;
    for (joint, details) in other.joints.iter().enumerate() {
        let feeds = plan.feeds(joint);
        used.extend(feeds.iter().copied());
        if !feeds.iter().any(|j| moved(*j)) {
            continue;
        }
        let kept = plan.keeps_keys(joint, &moved).filter(|source| !is_driven(*source));
        if let Some(track) = kept.and_then(keys) {
            copied.tracks.insert(details.bone, scaled(track, plan.scale));
            continue;
        }
        let (first, poses) = sampled.get_or_insert_with(|| {
            let (first, frames) = play(world.clone(), &playing, &from);
            (first, frames.iter().map(|now| plan.poses(now)).collect())
        });
        let motion: Vec<(Xf, f32)> = poses.iter().map(|poses| (poses[joint], 1.0)).collect();
        // A joint that only shares in another's bend, as a hand does in an R6 arm's, has no
        // need of keys until there's one.
        let shares = !matches!(plan.steps[joint], Some(Step::Same(_)));
        if shares && motion.iter().all(|(pose, _)| is_still(pose)) {
            continue;
        }
        let mut on: BTreeMap<FrameNumber, Easing> = BTreeMap::new();
        if feeds.iter().any(|j| is_driven(*j)) {
            let theirs = controls.iter().filter_map(|bone| playing.tracks.get(bone));
            on.extend(theirs.flat_map(|track| track.keys.iter().map(|key| (key.frame, key.easing))));
        }
        for source in feeds.iter().rev().filter_map(|j| keys(*j)) {
            on.extend(source.keys.iter().map(|key| (key.frame, key.easing)));
        }
        let fit = Fit { studs: STUDS, degrees: DEGREES, smoothing: playing.smoothing, wrap: playing.wrap_of(rig) };
        copied.tracks.insert(details.bone, follow_motion(*first, &motion, &on, fit));
    }
    copied.unmatched = (0..from.joints.len()).filter(|joint| !used.contains(joint) && moved(*joint)).count();
    Some(copied)
}

/// Where each of the rig's joints is on every frame, modifiers and physics included, as
/// seen from the part it stands on.
fn play(mut world: Scene, playing: &Animation, rig: &Skeleton) -> (FrameNumber, Vec<Vec<Xf>>) {
    world.dynamics.set_baked(dynamics::bake(&world, playing));
    let frames = (playing.start..=playing.end.max(playing.start))
        .map(|frame| {
            playing.apply(&mut world, frame as f32);
            rig.joints.iter().map(|joint| rig.space * world.bones[joint.bone].frame).collect()
        })
        .collect();
    (playing.start, frames)
}

/// Copies an animation onto another rig and has that rig play it. Returns how many of the
/// joints that move couldn't come, or `None` when the rigs have no joints in common.
pub fn copy_to(scene: &mut Scene, animation: &mut Animation, clip: usize, to: RigId) -> Option<usize> {
    animation.store_range();
    let Copied { tracks, unmatched } = copy_keys(scene, animation, clip, to)?;
    let added = animation.add_clip_like(clip, to, tracks);
    animation.play_added_clip(scene, added);
    Some(unmatched)
}
