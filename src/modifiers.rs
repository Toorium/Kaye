//! Modifiers change where a bone ends up without touching its keys, so turning one
//! off always gets the original animation back. Like the rig logic, this has no
//! interface code.
//!
//! Roblox only understands one `Transform` per joint, so everything here has to come
//! down to that. `Bone::pose` stays what was keyed, and `Bone::output` is what an
//! export needs to write to reproduce the result.
//!
//! - Unparent and Inherit Rotation run while the rig is placed, by swapping the base a
//!   bone hangs from.
//! - IK, Look At and Copy Bone run afterward and write `Bone::solved`, then the rig is
//!   placed again. Ragdoll goes next, then Spring, from what `dynamics.rs` worked out, and
//!   Limit Rotation goes last, since it has the final word on a bone.
//! - Shake goes first of these, as if it were keyed, so feet stay planted under a shaking
//!   body. On a bone that one of them moves it goes right after that, or it would be lost.
//!
//! How strongly most of these act is `Bone::value`, on the target or on the bone itself.
//! That makes it animated like anything else, which is how IK and FK get blended over
//! time. Unparent, Inherit Rotation, Ragdoll and Spring on one bone share that one number. A
//! Shake has a control of its own for it, since a camera's is its field of view.
//!
//! IK has a control on each end of its limb: the target, which the foot or hand stays on,
//! and the top control, which the hip or shoulder goes with. The top one follows the body,
//! and moving it takes the limb away from it.
//!
//! The switches are the one exception to leaving keys alone. `switch_ik` and
//! `switch_unparent` hand a limb from one way of being driven to the other with nothing
//! moving, and that means rewriting its pose.
//!
//! Foot Lock was once a modifier of its own. A project that has one plays it as the IK it
//! always was inside, with `Ik::lock` on, see `project.rs`.

use std::f32::consts::{PI, TAU};

use glam::{EulerRot, Mat3, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::animation::angles_near;
use crate::dynamics;
use crate::math::Xf;
use crate::movers::{self, Does, Mover};
use crate::posing::mirrored_name;
use crate::scene::{Bone, BoneId, BoneKind, BoneLink, Drive, FolderId, PartId, Placement, RigId, Scene};

const FABRIK_PASSES: usize = 24;
const FABRIK_TOLERANCE: f32 = 1e-3;
/// How far a straight chain leans toward its bend, as a share of its length. FABRIK
/// can't bend a perfectly straight chain, because every step stays on the line.
const CHAIN_LEAN: f32 = 0.12;
/// How far off the straight line a chain's middle has to sit, as a share of the
/// chain's reach, to count as bent.
const CLEAR_BEND: f32 = 0.08;
/// How far a one-bone limb leans to start with, as a share of how far a real knee
/// would stick out. Much more and the top of the limb comes out of the side of the
/// body it leans toward.
const DEFAULT_LEAN: f32 = 0.5;
/// How far a one-bone limb would turn out if it leaned right over, in degrees. Knees and
/// elbows go apart as they bend, and two legs that didn't would run into each other.
const OPENS: f32 = 25.0;
pub const MAX_LEAN: f32 = 2.0;
/// How far a new chain's knees and elbows can fold, in degrees.
const DEFAULT_FOLD: f32 = 150.0;
/// The last stretch of a limb's reach, as a share of it, over which its knee eases straight.
/// Without it a knee snaps the last few degrees, since they take hardly any distance.
const EASE_STRAIGHT: f32 = 0.1;
/// How far a limb's end goes from where its own pose has it, as a share of the limb's
/// reach, until nothing's left of what that pose had and IK by itself doesn't.
const SETTLE: f32 = 0.25;
/// How much a foot's own direction has to say about the knee, next to the hip's 1.
const FOOT_SAY: f32 = 0.9;
/// How near its joint a bone counts as on it, in studs, so rounding leaves nothing in a pose.
const ON_ITS_JOINT: f32 = 1e-5;
/// How far ahead a new Look At target starts, in studs.
const LOOK_DISTANCE: f32 = 4.0;
/// How many objects one Ragdoll can land on. A fixed number keeps a modifier plain data.
pub const MAX_OBJECTS: usize = 8;
/// Roblox's default, in studs per second squared.
pub const DEFAULT_GRAVITY: f32 = 196.2;
pub const RAGDOLL_KIND: u8 = 6;
pub const SPRING_KIND: u8 = 7;
pub const SHAKE_KIND: u8 = 8;

fn default_lean() -> f32 {
    DEFAULT_LEAN
}

/// Which point on the modifier's bone the chain carries to the target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum IkEnd {
    /// The bone's own pivot. The chain is its parents, so a foot stays a foot.
    Joint,
    /// The far end of the bone, which bends with the chain. R6 limbs need this,
    /// since each is one bone.
    Tip,
}

impl IkEnd {
    pub const ALL: [IkEnd; 2] = [IkEnd::Joint, IkEnd::Tip];

    pub fn label(self) -> &'static str {
        match self {
            IkEnd::Joint => "Joint",
            IkEnd::Tip => "Tip",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ik {
    pub target: BoneId,
    pub pole: Option<BoneId>,
    /// How many bones bend.
    pub chain: usize,
    pub end: IkEnd,
    /// The bone takes the target's rotation, so a planted foot stays flat.
    pub match_rotation: bool,
    /// Turns the bend around the line from the chain's root to the target, in degrees.
    pub twist: f32,
    /// Which way the chain bends with no pole, see `bend_space`.
    pub bend: Vec3,
    /// How hard a one-bone limb leans that way as its target comes closer.
    #[serde(default = "default_lean")]
    pub lean: f32,
    /// The most a joint in the chain can fold, in degrees. Having a limit also turns
    /// the bend along with the limb, so a knee can never swing around to the back.
    #[serde(default)]
    pub limit: Option<f32>,
    /// Was a Foot Lock in an older project. It holds the end on its target whatever the limb
    /// can reach, and wins over any other IK on the bone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lock: bool,
    /// The control the top of the limb goes with. It follows what the limb hangs from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top: Option<BoneId>,
    /// The end stays on its target even out of reach, with the gap shared between the joints.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub planted: bool,
    /// The knee goes with the foot as well as the hip, and eases straight. IK from before the
    /// top control goes on just as it was, with this off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub smooth: bool,
}

impl Ik {
    /// One solid bone with its far end on the target, which is what `lean` acts on.
    pub fn is_one_bone(&self) -> bool {
        self.chain == 1 && self.end == IkEnd::Tip
    }

    /// Whether the bone takes the target's rotation. A one-bone limb has to tip to reach, so
    /// it tips from the way it was planted, which keeps its toes pointing where they were as
    /// the body turns.
    pub fn takes_rotation(&self) -> bool {
        self.match_rotation && (self.end == IkEnd::Joint || (self.is_one_bone() && (self.lock || self.smooth)))
    }

    /// Whether the end stays on its target when the limb can't reach it. One solid block has
    /// no other way to be on it, so its top is what slides.
    pub fn stays_planted(&self) -> bool {
        self.planted || self.lock || (self.is_one_bone() && self.smooth)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Unparent {
    pub position: bool,
    pub rotation: bool,
    /// A bone to follow in place of the real parent. `None` stays still in the world.
    pub anchor: Option<BoneId>,
    /// Where the bone is held, relative to the anchor.
    pub hold: Xf,
}

/// Keeps a bone pointed at a target.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LookAt {
    pub target: BoneId,
    /// The side of the bone that does the looking, in the bone's own space.
    pub axis: Vec3,
}

/// Makes a bone copy where another bone is.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CopyBone {
    pub source: Option<BoneId>,
    pub position: bool,
    pub rotation: bool,
    /// How strongly it copies.
    pub amount: f32,
    /// Where this bone sits relative to the source, so picking one moves nothing.
    pub offset: Xf,
}

/// Stops a bone turning past a range, in degrees around its own axes.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Limit {
    pub axes: [bool; 3],
    pub min: [f32; 3],
    pub max: [f32; 3],
}

/// Keeps a bone looking the same way however its parents turn, while it still moves
/// with them. Blender's Inherit Rotation, turned off. A head is what this is for.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct HeldRotation {
    /// The way the bone hangs, relative to where the rig has been placed.
    pub held: Quat,
}

/// Hands a limb, or the whole body, over to gravity.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ragdoll {
    /// In studs per second squared.
    pub gravity: f32,
    /// The whole rig falls, and not only this limb.
    pub affects_body: bool,
    /// The rigs and shapes it lands on, besides the floor, when it only lands on chosen ones.
    #[serde(default)]
    pub objects: [Option<RigId>; MAX_OBJECTS],
    /// What it lands on. A project from before there was a choice had only the list.
    #[serde(default = "only_chosen")]
    pub collides: Collides,
    /// How hard its joints hold on to what the keys say, from limp at 0 to stiff at 1.
    #[serde(default)]
    pub stiffness: f32,
    /// How fast something sends it flying as it's let loose, in studs per second.
    #[serde(default)]
    pub push: f32,
    /// Which way, in degrees from the way the rig faces: 90 is to its right and 180 back.
    #[serde(default)]
    pub push_direction: f32,
    /// How far up from level that goes, in degrees.
    #[serde(default)]
    pub push_lift: f32,
}

/// What a Ragdoll lands on. The floor and its own body always count.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Collides {
    Everything,
    Floor,
    /// Only the rigs and shapes on its list.
    Chosen,
}

impl Collides {
    pub const ALL: [Collides; 3] = [Collides::Everything, Collides::Floor, Collides::Chosen];

    pub fn label(self) -> &'static str {
        match self {
            Collides::Everything => "Everything",
            Collides::Floor => "Floor",
            Collides::Chosen => "Chosen",
        }
    }
}

fn only_chosen() -> Collides {
    Collides::Chosen
}

impl Default for Ragdoll {
    fn default() -> Self {
        let objects = [None; MAX_OBJECTS];
        Self { gravity: DEFAULT_GRAVITY, affects_body: false, objects, collides: Collides::Everything, stiffness: 0.0, push: 0.0, push_direction: 180.0, push_lift: 20.0 }
    }
}

/// Has a bone and the chain below it swing behind whatever carries them, see `spring.rs`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Spring {
    /// How hard it's pulled back to its keys, from hanging loose at 0 to hardly moving at 1.
    pub stiffness: f32,
    /// How soon it settles, from swinging on and on at 0 to never going past its keys at 1.
    pub damping: f32,
    /// In studs per second squared, as Ragdoll's is. A new one has none, since the keys
    /// already say how something hangs.
    pub gravity: f32,
}

impl Default for Spring {
    fn default() -> Self {
        Self { stiffness: 0.5, damping: 0.3, gravity: 0.0 }
    }
}

/// Shakes a bone, a camera or anything else, see `shake.rs`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shake {
    /// The control whose `value` says how strongly it acts.
    pub control: BoneId,
    /// About how far it moves each way, in studs.
    pub movement: f32,
    /// About how far it turns each way, in degrees.
    pub turn: f32,
    /// How many times a second it changes its mind.
    pub speed: f32,
    /// How much finer shaking there is on top, from smooth at 0 to a rattle at 1.
    pub roughness: f32,
    /// Two with the same one shake the same.
    pub seed: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum ModifierKind {
    Ik(Ik),
    Unparent(Unparent),
    LookAt(LookAt),
    Copy(CopyBone),
    Limit(Limit),
    Inherit(HeldRotation),
    Ragdoll(Ragdoll),
    Spring(Spring),
    Shake(Shake),
    /// Everything in `movers.rs`.
    Mover(Mover),
}

impl ModifierKind {
    /// Which kind this is, for telling apart the one of each a bone can have.
    pub fn index(&self) -> u8 {
        match self {
            ModifierKind::Ik(_) => 0,
            ModifierKind::Unparent(_) => 1,
            ModifierKind::LookAt(_) => 2,
            ModifierKind::Copy(_) => 3,
            ModifierKind::Limit(_) => 4,
            ModifierKind::Inherit(_) => 5,
            ModifierKind::Ragdoll(_) => RAGDOLL_KIND,
            ModifierKind::Spring(_) => SPRING_KIND,
            ModifierKind::Shake(_) => SHAKE_KIND,
            ModifierKind::Mover(mover) => mover.does.index(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Modifier {
    pub bone: BoneId,
    pub enabled: bool,
    pub kind: ModifierKind,
}

impl Modifier {
    pub fn label(&self) -> &'static str {
        match self.kind {
            ModifierKind::Ik(_) => "Inverse Kinematics",
            ModifierKind::Unparent(_) => "Unparent",
            ModifierKind::LookAt(_) => "Look At",
            ModifierKind::Copy(_) => "Copy Bone",
            ModifierKind::Limit(_) => "Limit Rotation",
            ModifierKind::Inherit(_) => "Inherit Rotation",
            ModifierKind::Ragdoll(_) => "Ragdoll",
            ModifierKind::Spring(_) => "Spring",
            ModifierKind::Shake(_) => "Shake",
            ModifierKind::Mover(mover) => movers::label(mover.does.index()),
        }
    }

    /// Short name for tight spots such as outliner rows.
    pub fn short_label(&self) -> &'static str {
        match self.kind {
            ModifierKind::Ik(_) => "IK",
            ModifierKind::Unparent(_) => "Unparent",
            ModifierKind::LookAt(_) => "Look At",
            ModifierKind::Copy(_) => "Copy",
            ModifierKind::Limit(_) => "Limit",
            ModifierKind::Inherit(_) => "Inherit",
            ModifierKind::Ragdoll(_) => "Ragdoll",
            ModifierKind::Spring(_) => "Spring",
            ModifierKind::Shake(_) => "Shake",
            ModifierKind::Mover(mover) => movers::label(mover.does.index()),
        }
    }

    /// The bone whose `value` says how strongly this acts, for the kinds animated that way.
    pub fn influence_bone(&self) -> Option<BoneId> {
        match self.kind {
            ModifierKind::Ik(ik) => Some(ik.target),
            ModifierKind::LookAt(look) => Some(look.target),
            ModifierKind::Shake(shake) => Some(shake.control),
            ModifierKind::Mover(mover) => Some(mover.control),
            ModifierKind::Unparent(_) | ModifierKind::Inherit(_) | ModifierKind::Ragdoll(_) | ModifierKind::Spring(_) => Some(self.bone),
            ModifierKind::Copy(_) | ModifierKind::Limit(_) => None,
        }
    }
}

pub(crate) fn influence(scene: &Scene, modifier: &Modifier) -> f32 {
    if !modifier.enabled {
        return 0.0;
    }
    match (modifier.influence_bone(), modifier.kind) {
        (Some(bone), _) => scene.bones[bone].value.clamp(0.0, 1.0),
        (None, ModifierKind::Copy(copy)) => copy.amount.clamp(0.0, 1.0),
        (None, _) => 1.0,
    }
}

/// True when this modifier is the one in charge, for showing which way a switch is set.
pub fn is_on(scene: &Scene, index: usize) -> bool {
    influence(scene, &scene.modifiers[index]) >= 0.5
}

/// The IK, Look At or Shake a control belongs to.
fn owner_modifier(scene: &Scene, control: BoneId) -> Option<usize> {
    scene.modifiers.iter().position(|m| controls_of(m).contains(&control))
}

/// True for a control there's no use showing. A Shake's never is, since where it is doesn't
/// matter, and others aren't while their IK or Look At isn't doing anything, as an IK target
/// isn't while an old Foot Lock has its limb. The pole still steers the knee.
pub fn control_is_idle(scene: &Scene, bone: BoneId) -> bool {
    if scene.bones[bone].kind.is_hidden() {
        return true;
    }
    let owner = owner_modifier(scene, bone).map(|i| &scene.modifiers[i]);
    let held_still = |m: &Modifier| matches!(m.kind, ModifierKind::Ik(ik) if !ik.lock && ik.target == bone) && is_locked(scene, m.bone);
    owner.is_some_and(|m| influence(scene, m) <= 0.0 || held_still(m))
}

/// Whether an old Foot Lock has this bone on this frame.
fn is_locked(scene: &Scene, bone: BoneId) -> bool {
    scene.modifiers.iter().any(|m| m.bone == bone && matches!(m.kind, ModifierKind::Ik(ik) if ik.lock) && influence(scene, m) >= 0.999)
}

/// The IK a closed lock holds still, when it's what has the limb. One that reaches from a
/// different bone works on its own first, and the lock picks the limb up from there.
fn ik_held_by(scene: &Scene, bone: BoneId, lock: &Ik) -> Option<Ik> {
    scene.modifiers.iter().find_map(|m| match m.kind {
        ModifierKind::Ik(ik) if m.bone == bone && !ik.lock && (ik.chain, ik.end) == (lock.chain, lock.end) && influence(scene, m) >= 0.999 => Some(ik),
        _ => None,
    })
}

/// Bones above `bone` that belong only to its limb, nearest first. Stops at a hub,
/// such as the torso, that other limbs hang from too.
fn limb_above(scene: &Scene, bone: BoneId) -> Vec<BoneId> {
    let mut limb = Vec::new();
    let mut at = scene.bones[bone].parent;
    while let Some(b) = at {
        if limb_children(scene, b).len() != 1 {
            break;
        }
        limb.push(b);
        at = scene.bones[b].parent;
    }
    limb
}

fn is_called(scene: &Scene, bone: BoneId, words: &[&str]) -> bool {
    let name = scene.bones[bone].name.to_lowercase();
    words.iter().any(|word| name.contains(word))
}

/// What a limb goes on to from this bone. A bone that only shares out a twist, which game
/// rigs have along their arms and legs, isn't somewhere it goes.
fn limb_children(scene: &Scene, bone: BoneId) -> Vec<BoneId> {
    let live = |bone: BoneId| scene.bones[bone].children.iter().copied().filter(|c| !scene.bones[*c].removed);
    live(bone).filter(|c| !(is_called(scene, *c, &["twist", "roll"]) && live(*c).next().is_none())).collect()
}

/// The bones a limb's IK bends to begin with. A collarbone only takes the arm along, and one
/// that bent with it would lift the whole shoulder in place of the elbow.
fn limb_to_bend(scene: &Scene, tip: BoneId) -> Vec<BoneId> {
    let mut limb = limb_above(scene, tip);
    if limb.len() > 2 && limb.last().is_some_and(|b| is_called(scene, *b, &["shoulder", "clavicle", "collar"])) {
        limb.pop();
    }
    limb
}

/// The end of the limb a bone is part of, which is where its IK goes: the foot for a thigh.
/// A bone that other limbs hang from, such as the torso, is its own end.
pub fn limb_tip(scene: &Scene, bone: BoneId) -> BoneId {
    // Toes and fingertips hang past where a leg or arm ends.
    let ends = |b: BoneId| is_called(scene, b, &["ankle", "foot", "wrist", "hand"]);
    let mut at = bone;
    while let ([next], false) = (limb_children(scene, at).as_slice(), ends(at)) {
        at = *next;
    }
    at
}

/// The ends of a rig's arms and legs, for IK on all of them at once. They're what comes in a
/// left and a right, hanging from the body rather than from another limb, as fingers do.
pub fn limb_tips(scene: &Scene, rig: RigId) -> Vec<BoneId> {
    let bones = scene.joints(rig);
    let paired = |b: BoneId| mirrored_name(&scene.bones[b].name).is_some_and(|other| bones.iter().any(|b| scene.bones[*b].name == other));
    let hangs_from_body = |b: BoneId| std::iter::successors(scene.bones[b].parent, |b| scene.bones[*b].parent).all(|above| !paired(above));
    let mut tips: Vec<(BoneId, usize)> = Vec::new();
    for root in bones.iter().copied().filter(|b| paired(*b) && hangs_from_body(*b)) {
        let tip = limb_tip(scene, root);
        tips.push((tip, limb_above(scene, tip).len()));
    }
    // With elbows and knees about, a single paired bone is something else, such as an ear.
    let jointed = tips.iter().any(|(_, above)| *above > 1);
    tips.into_iter().filter(|(_, above)| !jointed || *above > 1).map(|(tip, _)| tip).collect()
}

/// The bones that bend, from the root of the chain to its end.
pub fn chain_of(scene: &Scene, tip: BoneId, ik: &Ik) -> Vec<BoneId> {
    let mut at = match ik.end {
        IkEnd::Joint => scene.bones[tip].parent,
        IkEnd::Tip => Some(tip),
    };
    let mut chain = Vec::with_capacity(ik.chain);
    while let Some(b) = at {
        if chain.len() == ik.chain {
            break;
        }
        chain.push(b);
        at = scene.bones[b].parent;
    }
    chain.reverse();
    chain
}

/// The longest chain this bone can have.
pub fn longest_chain(scene: &Scene, tip: BoneId, end: IkEnd) -> usize {
    let mut count = usize::from(end == IkEnd::Tip);
    let mut at = scene.bones[tip].parent;
    while let Some(b) = at {
        count += 1;
        at = scene.bones[b].parent;
    }
    count.max(1)
}

/// Where the chain is trying to reach from, right now.
fn effector(scene: &Scene, tip: BoneId, end: IkEnd) -> Vec3 {
    match end {
        IkEnd::Joint => scene.bones[tip].head(),
        IkEnd::Tip => scene.bones[tip].tail(),
    }
}

/// How far a bone has let go of the place its parent holds it, from 0 to 1.
fn let_go(scene: &Scene, bone: BoneId) -> f32 {
    if !scene.bones[bone].rebased {
        return 0.0;
    }
    let unparent = scene.modifiers.iter().find(|m| m.bone == bone && matches!(m.kind, ModifierKind::Unparent(u) if u.position));
    unparent.map_or(0.0, |m| influence(scene, m))
}

/// Where the limb itself ends, which an unparented foot has come away from.
fn limb_end(scene: &Scene, tip: BoneId, end: IkEnd) -> Vec3 {
    if end == IkEnd::Joint && let_go(scene, tip) > 0.0 {
        return scene.bones[tip].joint_base.pos;
    }
    effector(scene, tip, end)
}

/// What a chain's bend turns with: the bone it starts from, so a limb posed by hand keeps
/// its knee where it was. A one-bone limb's goes with the body, or with its own toes once
/// they're planted.
fn bend_space(scene: &Scene, root: BoneId, ik: &Ik) -> Quat {
    if !ik.is_one_bone() {
        scene.bones[root].frame.rot
    } else if ik.takes_rotation() {
        scene.bones[ik.target].frame.rot
    } else {
        scene.bones[root].base.rot
    }
}

/// For limbs built straight, legs bend forward and arms bend back.
fn default_bend(scene: &Scene, tip: BoneId, end: IkEnd, chain: &[BoneId]) -> Vec3 {
    let bone = &scene.bones[chain[0]];
    let forward = facing(scene, bone.rig);
    let world = if is_leg(scene, tip, end, chain) { forward } else { -forward };
    bone.base.rot.inverse() * world
}

/// Whether a limb is a leg. Its names say, and on a rig with unfamiliar ones, it's a leg when
/// it reaches the floor. The top alone can't tell: a person's hips are right at the middle.
fn is_leg(scene: &Scene, tip: BoneId, end: IkEnd, chain: &[BoneId]) -> bool {
    let called = |words: &[&str]| chain.iter().chain([&tip]).any(|b| is_called(scene, *b, words));
    match (called(&["leg", "thigh", "knee", "calf", "shin", "ankle", "foot"]), called(&["arm", "elbow", "wrist", "hand", "front", "fore"])) {
        (true, false) => return true,
        (false, true) => return false,
        _ => {}
    }
    let top = scene.bones[chain[0]].head().y;
    let Some((min, max)) = scene.bounds(Some(scene.bones[tip].rig)) else {
        return false;
    };
    let share = |y: f32| (y - min.y) / (max.y - min.y).max(1e-6);
    share(top) < 0.5 || (share(top) < 0.6 && share(limb_end(scene, tip, end).y) < 0.25)
}

/// The way a rig faces. Roblox's face -Z from the part they stand on, but ones from other
/// programs can be built facing anywhere, and their right side says where.
fn facing(scene: &Scene, rig: RigId) -> Vec3 {
    let rot = crate::posing::rig_space(scene, rig).rot;
    let forward = rot * Vec3::NEG_Z;
    if !scene.rigs[rig].bones.iter().any(|b| matches!(scene.bones[*b].link, BoneLink::Skinned { .. })) {
        return forward;
    }
    let bones = scene.joints(rig);
    let is_right = |name: &str| name.to_lowercase().contains("right") || name.ends_with(['R', 'r']) && !name.to_lowercase().contains("left");
    let mut right = Vec3::ZERO;
    for bone in bones.iter().filter(|b| is_right(&scene.bones[**b].name)) {
        let Some(name) = mirrored_name(&scene.bones[*bone].name) else { continue };
        if let Some(other) = bones.iter().find(|b| scene.bones[**b].name == name) {
            right += scene.bones[*bone].head() - scene.bones[*other].head();
        }
    }
    let up = rot * Vec3::Y;
    up.cross(right).try_normalize().unwrap_or(forward)
}

/// The way a chain is already bent, by posing or by how the rig is built. R15 arms
/// come bent outward at the shoulder. Keeping that bend is what lets IK go on with
/// nothing moving. Tiny offsets don't count, since a leg built almost straight can
/// lean slightly the wrong way.
fn current_bend(scene: &Scene, tip: BoneId, ik: &Ik, chain: &[BoneId]) -> Option<Vec3> {
    let root = scene.bones[*chain.first()?].head();
    let middle = scene.bones[chain[chain.len() / 2]].head();
    let span = limb_end(scene, tip, ik.end) - root;
    let toward = span.try_normalize()?;
    let along = middle - root;
    let bend = along - toward * along.dot(toward);
    (chain.len() > 1 && bend.length() > span.length() * CLEAR_BEND).then(|| bend.normalize())
}

/// Whether it moves its bone about on top of its pose, as a Shake and a Wave do.
pub(crate) fn trembles(kind: &ModifierKind) -> bool {
    matches!(kind, ModifierKind::Shake(_) | ModifierKind::Mover(Mover { does: Does::Wave { .. }, .. }))
}

/// Whether it changes what its bone hangs from.
pub(crate) fn rebases(modifier: &Modifier) -> bool {
    matches!(modifier.kind, ModifierKind::Unparent(_) | ModifierKind::Inherit(_)) || movers::follows(modifier).is_some()
}

fn shakes(scene: &Scene) -> bool {
    !scene.steady && scene.modifiers.iter().any(|m| trembles(&m.kind))
}

/// Makes a change that goes by where things are with nothing shaking, or where the shake had
/// got to would be in the result for good.
pub(crate) fn steadily<T>(scene: &mut Scene, change: impl FnOnce(&mut Scene) -> T) -> T {
    scene.steady = true;
    scene.evaluate();
    let result = change(scene);
    scene.steady = false;
    scene.evaluate();
    result
}

/// Adds IK to a bone, with a target where its chain ends now and a control at its top, so
/// nothing moves. Returns the target. The bone is the limb's end, see `limb_tip`.
pub fn add_ik(scene: &mut Scene, tip: BoneId) -> BoneId {
    if shakes(scene) {
        return steadily(scene, |scene| add_ik(scene, tip));
    }
    let limb = limb_to_bend(scene, tip);
    let (end, chain) = if limb.is_empty() { (IkEnd::Tip, 1) } else { (IkEnd::Joint, limb.len()) };
    let rest = Xf::new(scene.bones[tip].frame.rot, effector(scene, tip, end));
    let (name, rig) = (format!("{} IK", scene.bones[tip].name), scene.bones[tip].rig);
    let target = scene.add_control(name, BoneKind::IkTarget, rig, rest, 1.0);
    let mut ik = Ik {
        target,
        pole: None,
        chain,
        end,
        match_rotation: true,
        twist: 0.0,
        bend: Vec3::Z,
        lean: DEFAULT_LEAN,
        // Knees and elbows. A tail or a rope needs to curl any way it likes.
        limit: (chain == 2).then_some(DEFAULT_FOLD),
        lock: false,
        top: None,
        planted: false,
        smooth: true,
    };
    let bones = chain_of(scene, tip, &ik);
    if let Some(root) = bones.first().copied() {
        let frame = scene.bones[root].frame.rot;
        // The bend is kept in the space of the bone it starts from, which may be posed already.
        ik.bend = match current_bend(scene, tip, &ik, &bones) {
            Some(world) => frame.inverse() * world,
            // How it's built rather than how it's posed, since the body may have turned.
            None => default_bend(&scene.at_rest(), tip, end, &bones),
        };
        let mut joints: Vec<Vec3> = bones.iter().map(|b| scene.bones[*b].head()).collect();
        joints.push(limb_end(scene, tip, end));
        ik.limit = ik.limit.map(|limit| limit.max(deepest_fold(&joints)));
    }
    scene.modifiers.push(Modifier { bone: tip, enabled: true, kind: ModifierKind::Ik(ik) });
    scene.evaluate();
    add_top(scene, scene.modifiers.len() - 1);
    target
}

/// Adds the control the top of a limb goes with, where its hip or shoulder is now, following
/// what the limb hangs from.
pub fn add_top(scene: &mut Scene, index: usize) {
    if shakes(scene) {
        return steadily(scene, |scene| add_top(scene, index));
    }
    let Modifier { bone: tip, kind: ModifierKind::Ik(ik), .. } = scene.modifiers[index] else {
        return;
    };
    let Some(root) = chain_of(scene, tip, &ik).first().copied().filter(|_| ik.top.is_none()) else {
        return;
    };
    let at = top_place(scene, root, scene.bones[root].head());
    let (name, rig, parent) = (top_name(scene, root), scene.bones[root].rig, scene.bones[root].parent);
    let top = scene.add_control(name, BoneKind::IkTop, rig, at, 1.0);
    if let ModifierKind::Ik(ik) = &mut scene.modifiers[index].kind {
        ik.top = Some(top);
    }
    scene.evaluate();
    set_follow(scene, top, parent);
}

fn top_name(scene: &Scene, root: BoneId) -> String {
    format!("{} Top", scene.bones[root].name)
}

/// Where a top control rests for a limb starting `at` this point. It's turned straight along
/// the body, which joints' own axes often aren't.
fn top_place(scene: &Scene, root: BoneId, at: Vec3) -> Xf {
    let bone = &scene.bones[root];
    let turn = match (bone.link, bone.parent) {
        (BoneLink::Joint { part0, .. }, _) => scene.parts[part0].world.rot,
        (_, Some(parent)) => scene.bones[parent].frame.rot,
        _ => placement_of(scene, root).rot,
    };
    Xf::new(turn, at)
}

/// Changes how many bones bend and which end of the last goes to the target. The top control
/// goes to the limb's new top with its keys.
pub fn set_limb(scene: &mut Scene, index: usize, chain: usize, end: IkEnd) {
    if shakes(scene) {
        return steadily(scene, |scene| set_limb(scene, index, chain, end));
    }
    let Modifier { bone: tip, kind: ModifierKind::Ik(ik), .. } = scene.modifiers[index] else {
        return;
    };
    let before = chain_of(scene, tip, &ik).first().copied();
    let now = Ik { chain: chain.clamp(1, longest_chain(scene, tip, end).max(1)), end, ..ik };
    scene.modifiers[index].kind = ModifierKind::Ik(now);
    let root = chain_of(scene, tip, &now).first().copied();
    if let (Some(top), Some(root)) = (ik.top, root.filter(|_| root != before)) {
        let (parent, at) = (scene.bones[root].parent, top_place(scene, root, scene.bones[root].joint_base.pos));
        let space = parent.map_or(placement_of(scene, root), |b| scene.bones[b].frame);
        scene.bones[top].name = top_name(scene, root);
        scene.bones[top].link = BoneLink::Free { rest: space.inverse() * at, follow: parent };
    }
    scene.evaluate();
}

/// Takes the top control off, and returns every control that's gone.
pub fn remove_top(scene: &mut Scene, index: usize) -> Vec<BoneId> {
    let ModifierKind::Ik(ik) = &mut scene.modifiers[index].kind else {
        return Vec::new();
    };
    let top = ik.top.take().into_iter().collect();
    drop_controls(scene, top)
}

/// Takes these controls out of the scene, and any Shake on one of them. Returns all that
/// went.
pub(crate) fn drop_controls(scene: &mut Scene, mut gone: Vec<BoneId>) -> Vec<BoneId> {
    while let Some(index) = scene.modifiers.iter().position(|m| gone.contains(&m.bone)) {
        gone.extend(controls_of(&scene.modifiers.remove(index)));
    }
    for bone in &gone {
        scene.bones[*bone].removed = true;
    }
    scene.evaluate();
    gone
}

/// Has the end stay on its target even out of reach, or lets it come off. This is IK from
/// the top control on, so older IK becomes that.
pub fn set_planted(scene: &mut Scene, index: usize, on: bool) {
    if let ModifierKind::Ik(ik) = &mut scene.modifiers[index].kind {
        (ik.planted, ik.lock, ik.smooth) = (on, false, true);
    }
    scene.evaluate();
}

/// The line from a limb's top to its end, and the way it bends off that as it lies.
fn lies(joints: &[Vec3], otherwise: Vec3) -> (Vec3, Vec3) {
    let line = (joints[joints.len() - 1] - joints[0]).try_normalize().unwrap_or(Vec3::NEG_Y);
    (line, way_it_bends(joints, line, square_to(otherwise, line)))
}

/// Changes what a control moves with, without moving it now. Following something that goes
/// where the control goes would have it run away, so that changes nothing.
pub fn set_follow(scene: &mut Scene, control: BoneId, follow: Option<BoneId>) {
    if follow.is_some_and(|f| crate::movers::leads_back(scene, f, control)) {
        return;
    }
    if shakes(scene) {
        return steadily(scene, |scene| set_follow(scene, control, follow));
    }
    let held = scene.bones[control].base;
    let space = follow.map_or(placement_of(scene, control), |b| scene.bones[b].frame);
    scene.bones[control].link = BoneLink::Free { rest: space.inverse() * held, follow };
    scene.evaluate();
}

/// Adds a pole out along the way the chain already bends, so nothing moves yet. It
/// follows the bone the chain hangs from, since a pole left behind when the body
/// turns would swing the knee around to chase it.
pub fn add_pole(scene: &mut Scene, index: usize) {
    if shakes(scene) {
        return steadily(scene, |scene| add_pole(scene, index));
    }
    let modifier = scene.modifiers[index];
    let ModifierKind::Ik(ik) = modifier.kind else {
        return;
    };
    let Some(root) = chain_of(scene, modifier.bone, &ik).first().copied() else {
        return;
    };
    let bone = &scene.bones[root];
    let goal = scene.bones[ik.target].head();
    let top = ik.top.map(|top| scene.bones[top].head());
    // A one-bone limb turns on its own length, as it lies before IK moves it, so its
    // pole has to sit square to that for nothing to move.
    let (start, toward) = if ik.is_one_bone() {
        let keyed = bone.base * bone.pose;
        let rot = if ik.takes_rotation() { scene.bones[ik.target].frame.rot } else { keyed.rot };
        (top.unwrap_or(keyed.pos), rot * long_axis(bone.tail_local))
    } else {
        (bone.head(), (goal - bone.head()).try_normalize().unwrap_or(Vec3::NEG_Y))
    };
    let tail = bone.tail_local;
    let chain = chain_of(scene, modifier.bone, &ik);
    let along = scene.bones[chain[chain.len() / 2]].head() - start;
    let off_line = along - toward * along.dot(toward);
    // The way it's bending now, which a limit may have carried away from where it began.
    let wanted = if ik.smooth && !ik.is_one_bone() {
        knee_way(scene, index)
    } else if !ik.is_one_bone() && chain.len() > 1 && off_line.length() > 1e-3 {
        off_line
    } else {
        let bend = bend_space(scene, root, &ik) * ik.bend;
        let leaning = lean_of(&ik, tail.length(), goal - start);
        Quat::from_axis_angle(toward, opening(&scene.bones[root], &ik, toward, bend, leaning)) * bend
    };
    let bend = square_to(wanted, toward);
    let reach = start.distance(goal).max(1.0);
    let at = start + toward * reach * 0.5 + bend * reach;
    let name = format!("{} Pole", scene.bones[modifier.bone].name);
    let rig = scene.bones[modifier.bone].rig;
    let pole = scene.add_control(name, BoneKind::IkPole, rig, Xf::new(Quat::IDENTITY, at), 1.0);
    if let ModifierKind::Ik(ik) = &mut scene.modifiers[index].kind {
        ik.pole = Some(pole);
    }
    scene.evaluate();
    let parent = scene.bones[root].parent;
    set_follow(scene, pole, parent);
}

/// Where a bone's rig has been moved to. What's held still in the world is held relative
/// to this, so moving the rig brings it along.
fn placement_of(scene: &Scene, bone: BoneId) -> Xf {
    scene.rigs[scene.bones[bone].rig].placement
}

/// A new modifier starts at full influence, unless the bone's number already means
/// something to another modifier on it.
fn start_influence(scene: &mut Scene, bone: BoneId) {
    if !scene.modifiers.iter().any(|m| m.bone == bone && m.influence_bone() == Some(bone)) {
        scene.bones[bone].value = 1.0;
    }
}

/// Stops a bone taking on its parents' turns, from the way it hangs now, so adding this
/// doesn't move anything.
pub fn add_inherit(scene: &mut Scene, bone: BoneId) {
    if shakes(scene) {
        return steadily(scene, |scene| add_inherit(scene, bone));
    }
    start_influence(scene, bone);
    let held = placement_of(scene, bone).rot.inverse() * scene.bones[bone].base.rot;
    scene.modifiers.push(Modifier { bone, enabled: true, kind: ModifierKind::Inherit(HeldRotation { held }) });
    scene.evaluate();
}

/// Lets go of a bone where it stands, so turning this on doesn't move anything.
pub fn add_unparent(scene: &mut Scene, bone: BoneId) {
    if shakes(scene) {
        return steadily(scene, |scene| add_unparent(scene, bone));
    }
    let hold = placement_of(scene, bone).inverse() * scene.bones[bone].base;
    scene.bones[bone].value = 1.0;
    scene.modifiers.push(Modifier {
        bone,
        enabled: true,
        kind: ModifierKind::Unparent(Unparent { position: true, rotation: true, anchor: None, hold }),
    });
    scene.evaluate();
}

/// The way the character on this bone's rig faces, as Roblox has it.
fn rig_forward(scene: &Scene, bone: BoneId) -> Vec3 {
    let rig = &scene.rigs[scene.bones[bone].rig];
    if !scene.bones[bone].kind.is_joint() {
        return scene.bones[bone].frame.rot * Vec3::NEG_Z;
    }
    let standing_on = rig.parts.iter().find(|p| scene.parts[**p].drive == Drive::Root);
    standing_on.map_or(Quat::IDENTITY, |p| scene.parts[*p].world.rot) * Vec3::NEG_Z
}

/// Adds Look At with a target straight ahead of the bone, so nothing moves yet.
/// Returns the new target.
pub fn add_look_at(scene: &mut Scene, bone: BoneId) -> BoneId {
    if shakes(scene) {
        return steadily(scene, |scene| add_look_at(scene, bone));
    }
    let forward = rig_forward(scene, bone);
    let at = scene.bones[bone].head() + forward * LOOK_DISTANCE;
    let axis = scene.bones[bone].frame.rot.inverse() * forward;
    let (name, rig) = (format!("{} Look At", scene.bones[bone].name), scene.bones[bone].rig);
    let target = scene.add_control(name, BoneKind::LookTarget, rig, Xf::new(Quat::IDENTITY, at), 1.0);
    scene.modifiers.push(Modifier { bone, enabled: true, kind: ModifierKind::LookAt(LookAt { target, axis }) });
    scene.evaluate();
    target
}

/// Adds Copy Bone, with nothing picked to copy yet.
pub fn add_copy(scene: &mut Scene, bone: BoneId) {
    let copy = CopyBone { source: None, position: false, rotation: true, amount: 1.0, offset: Xf::IDENTITY };
    scene.modifiers.push(Modifier { bone, enabled: true, kind: ModifierKind::Copy(copy) });
    scene.evaluate();
}

/// Picks what Copy Bone copies, keeping the distance between the two bones as it is.
pub fn set_copy_source(scene: &mut Scene, index: usize, source: Option<BoneId>) {
    if shakes(scene) {
        return steadily(scene, |scene| set_copy_source(scene, index, source));
    }
    let bone = scene.bones[scene.modifiers[index].bone].frame;
    let offset = source.map_or(Xf::IDENTITY, |s| scene.bones[s].frame.inverse() * bone);
    if let ModifierKind::Copy(copy) = &mut scene.modifiers[index].kind {
        copy.source = source;
        copy.offset = offset;
    }
    scene.evaluate();
}

/// Adds Limit Rotation with the bone's current angles as the middle of each range.
pub fn add_limit(scene: &mut Scene, bone: BoneId) {
    if shakes(scene) {
        return steadily(scene, |scene| add_limit(scene, bone));
    }
    let angles = angles_near(scene.bones[bone].solved.rot, [0.0; 3]);
    let limit = Limit { axes: [false; 3], min: angles.map(|a| a - 45.0), max: angles.map(|a| a + 45.0) };
    scene.modifiers.push(Modifier { bone, enabled: true, kind: ModifierKind::Limit(limit) });
    scene.evaluate();
}

/// Adds Ragdoll for just this bone and what hangs from it.
pub fn add_ragdoll(scene: &mut Scene, bone: BoneId) {
    start_influence(scene, bone);
    scene.modifiers.push(Modifier { bone, enabled: true, kind: ModifierKind::Ragdoll(Ragdoll::default()) });
    scene.evaluate();
}

/// Adds a Spring to this bone and the chain below it. Nothing moves until something does.
pub fn add_spring(scene: &mut Scene, bone: BoneId) {
    start_influence(scene, bone);
    scene.modifiers.push(Modifier { bone, enabled: true, kind: ModifierKind::Spring(Spring::default()) });
    scene.evaluate();
}

/// Adds a Shake to anything that moves, and returns the control for how strongly it acts. A
/// limb only turns, and anything else moves too.
pub fn add_shake(scene: &mut Scene, bone: BoneId) -> BoneId {
    let b = &scene.bones[bone];
    let (name, rig) = (format!("{} Shake", b.name), b.rig);
    let (movement, turn) = if b.kind.is_joint() { (0.0, 5.0) } else { (0.15, 2.0) };
    let taken: Vec<u32> = scene.modifiers.iter().filter_map(|m| if let ModifierKind::Shake(s) = m.kind { Some(s.seed) } else { None }).collect();
    let seed = (1..).find(|seed| !taken.contains(seed)).unwrap_or(1);
    let control = scene.add_control(name, BoneKind::Shake, rig, Xf::IDENTITY, 1.0);
    // Going along with it, there's somewhere to look when it's picked.
    scene.bones[control].link = BoneLink::Free { rest: Xf::IDENTITY, follow: Some(bone) };
    let shake = Shake { control, movement, turn, speed: 4.0, roughness: 0.3, seed };
    scene.modifiers.push(Modifier { bone, enabled: true, kind: ModifierKind::Shake(shake) });
    scene.evaluate();
    control
}

/// What a Ragdoll lands on.
fn objects_of(modifier: &mut Modifier) -> Option<&mut [Option<RigId>; MAX_OBJECTS]> {
    match &mut modifier.kind {
        ModifierKind::Ragdoll(ragdoll) => Some(&mut ragdoll.objects),
        _ => None,
    }
}

/// Gives a Ragdoll another object to land on. Does nothing if it has it or has no room.
pub fn add_object(scene: &mut Scene, index: usize, object: RigId) {
    if let Some(objects) = objects_of(&mut scene.modifiers[index]) {
        if !objects.contains(&Some(object)) {
            if let Some(free) = objects.iter_mut().find(|o| o.is_none()) {
                *free = Some(object);
            }
        }
    }
}

pub fn remove_object(scene: &mut Scene, index: usize, object: RigId) {
    if let Some(objects) = objects_of(&mut scene.modifiers[index]) {
        let kept: Vec<RigId> = objects.iter().flatten().copied().filter(|o| *o != object).collect();
        *objects = std::array::from_fn(|i| kept.get(i).copied());
    }
}

/// Takes a modifier off, along with the controls that belong to it and any Shake on those, so
/// others can move up in the list.
pub fn remove(scene: &mut Scene, index: usize) -> Vec<BoneId> {
    let modifier = scene.modifiers.remove(index);
    drop_controls(scene, controls_of(&modifier))
}

pub fn remove_pole(scene: &mut Scene, index: usize) -> Vec<BoneId> {
    let ModifierKind::Ik(ik) = &mut scene.modifiers[index].kind else {
        return Vec::new();
    };
    let pole = ik.pole.take().into_iter().collect();
    drop_controls(scene, pole)
}

/// One animation's own modifiers, kept while another of its rig's animations plays. Only
/// used with Individual Animation Properties on, see `Animation::separate`. The targets and
/// poles stay in the scene the whole time, hidden while an animation without them plays,
/// so their ids and keys still match.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Setup {
    pub modifiers: Vec<Modifier>,
    /// The targets and poles these use, with what each one follows.
    pub controls: Vec<(BoneId, BoneLink)>,
}

impl Setup {
    /// Lets go of a deleted bone. Modifiers that can't work without it go, and so do
    /// their targets, which are returned so their keys can go too.
    pub fn forget(&mut self, bone: BoneId) -> Vec<BoneId> {
        self.modifiers.retain(|m| m.bone != bone && !needed_controls(m).contains(&bone));
        for m in &mut self.modifiers {
            let_go_of(m, |b| b != bone);
        }
        let mut gone = Vec::new();
        loop {
            let used: Vec<BoneId> = self.modifiers.iter().flat_map(controls_of).collect();
            let unused: Vec<BoneId> = self.controls.iter().map(|(b, _)| *b).filter(|b| !used.contains(b)).collect();
            if unused.is_empty() {
                return gone;
            }
            self.controls.retain(|(b, _)| used.contains(b));
            // One with a Shake on it takes that along.
            self.modifiers.retain(|m| !unused.contains(&m.bone));
            gone.extend(unused);
        }
    }
}

/// The controls a modifier can't work without.
fn needed_controls(modifier: &Modifier) -> Vec<BoneId> {
    match modifier.kind {
        ModifierKind::Ik(ik) => vec![ik.target],
        ModifierKind::LookAt(look) => vec![look.target],
        ModifierKind::Shake(shake) => vec![shake.control],
        ModifierKind::Mover(mover) => vec![mover.control],
        _ => Vec::new(),
    }
}

/// Every control a modifier uses, its pole and top included.
pub(crate) fn controls_of(modifier: &Modifier) -> Vec<BoneId> {
    let mut controls = needed_controls(modifier);
    if let ModifierKind::Ik(ik) = modifier.kind {
        controls.extend(ik.pole);
        controls.extend(ik.top);
    }
    controls
}

/// Drops whatever a modifier only points at, such as a pole or a bone to copy, when
/// `kept` says it's gone.
fn let_go_of(modifier: &mut Modifier, kept: impl Fn(BoneId) -> bool) {
    match &mut modifier.kind {
        ModifierKind::Ik(ik) => (ik.pole, ik.top) = (ik.pole.filter(|p| kept(*p)), ik.top.filter(|t| kept(*t))),
        ModifierKind::Copy(copy) => copy.source = copy.source.filter(|s| kept(*s)),
        ModifierKind::Unparent(unparent) => unparent.anchor = unparent.anchor.filter(|a| kept(*a)),
        ModifierKind::Mover(mover) => *mover = mover.moved(|b| kept(b).then_some(b)).unwrap_or(*mover),
        _ => {}
    }
}

/// The same modifier on other bones, for a copy of its rig. `bone` and `rig` say where each
/// one it points at went, and a modifier that can't work without one that went nowhere is
/// `None`.
pub(crate) fn moved(modifier: &Modifier, bone: impl Fn(BoneId) -> Option<BoneId>, rig: impl Fn(RigId) -> Option<RigId>) -> Option<Modifier> {
    let kind = match modifier.kind {
        ModifierKind::Ik(ik) => ModifierKind::Ik(Ik { target: bone(ik.target)?, pole: ik.pole.and_then(&bone), top: ik.top.and_then(&bone), ..ik }),
        ModifierKind::LookAt(look) => ModifierKind::LookAt(LookAt { target: bone(look.target)?, ..look }),
        ModifierKind::Shake(shake) => ModifierKind::Shake(Shake { control: bone(shake.control)?, ..shake }),
        ModifierKind::Mover(mover) => ModifierKind::Mover(mover.moved(&bone)?),
        ModifierKind::Unparent(unparent) => ModifierKind::Unparent(Unparent { anchor: unparent.anchor.and_then(&bone), ..unparent }),
        ModifierKind::Copy(copy) => ModifierKind::Copy(CopyBone { source: copy.source.and_then(&bone), ..copy }),
        ModifierKind::Ragdoll(ragdoll) => {
            let landing: Vec<RigId> = ragdoll.objects.iter().flatten().filter_map(|r| rig(*r)).collect();
            ModifierKind::Ragdoll(Ragdoll { objects: std::array::from_fn(|i| landing.get(i).copied()), ..ragdoll })
        }
        kind @ (ModifierKind::Limit(_) | ModifierKind::Inherit(_) | ModifierKind::Spring(_)) => kind,
    };
    Some(Modifier { bone: bone(modifier.bone)?, kind, ..*modifier })
}

/// The modifiers on this rig's bones right now, and the targets and poles they use.
pub fn setup_of(scene: &Scene, rig: RigId) -> Setup {
    let modifiers = scene.modifiers.iter().filter(|m| scene.bones[m.bone].rig == rig).copied().collect();
    let controls = scene.rigs[rig]
        .bones
        .iter()
        .map(|b| (*b, &scene.bones[*b]))
        .filter(|(_, b)| b.kind.comes_with_a_modifier() && !b.removed)
        .map(|(id, b)| (id, b.link))
        .collect();
    Setup { modifiers, controls }
}

/// Puts an animation's own modifiers on its rig in place of the ones there now. Anything
/// they point at that's been deleted since is let go, so an old setup can't bring back a
/// bone that's gone.
pub fn use_setup(scene: &mut Scene, rig: RigId, setup: &Setup) {
    for id in scene.rigs[rig].bones.clone() {
        if scene.bones[id].kind.comes_with_a_modifier() {
            scene.bones[id].removed = true;
        }
    }
    for (id, link) in &setup.controls {
        if let Some(bone) = scene.bones.get_mut(*id).filter(|b| b.rig == rig && b.kind.comes_with_a_modifier()) {
            bone.removed = false;
            bone.link = *link;
        }
    }
    let bones = &scene.bones;
    scene.modifiers.retain(|m| bones[m.bone].rig != rig);
    let live = |b: BoneId| scene.bones.get(b).is_some_and(|b| !b.removed);
    let mut kept = Vec::with_capacity(setup.modifiers.len());
    for modifier in &setup.modifiers {
        if !live(modifier.bone) || scene.bones[modifier.bone].rig != rig || !needed_controls(modifier).into_iter().all(live) {
            continue;
        }
        let mut modifier = *modifier;
        let_go_of(&mut modifier, live);
        if let ModifierKind::Ragdoll(ragdoll) = &mut modifier.kind {
            let landing: Vec<RigId> = ragdoll.objects.iter().flatten().copied().filter(|r| scene.rigs.get(*r).is_some_and(|r| !r.removed)).collect();
            ragdoll.objects = std::array::from_fn(|i| landing.get(i).copied());
        }
        kept.push(modifier);
    }
    let used: Vec<BoneId> = kept.iter().flat_map(controls_of).collect();
    for (id, _) in &setup.controls {
        if !used.contains(id) {
            if let Some(bone) = scene.bones.get_mut(*id).filter(|b| b.rig == rig) {
                bone.removed = true;
            }
        }
    }
    scene.modifiers.extend(kept);
}

fn bones_below(scene: &Scene, bone: BoneId, into: &mut Vec<BoneId>) {
    into.push(bone);
    for child in &scene.bones[bone].children {
        bones_below(scene, *child, into);
    }
}

/// Deletes bones from the scene, and returns everything that went, so its keys can go too.
/// A joint goes alone and leaves its limb standing where it is, see `rigging::detach`. A
/// skinned bone takes the bones below it. Deleting a target
/// takes its modifier, which can't work without it, and anything left that followed one
/// of these stays where it is.
pub fn delete_bones(scene: &mut Scene, bones: &[BoneId]) -> Vec<BoneId> {
    let mut gone = Vec::new();
    for &bone in bones {
        // An effect's rows in the timeline stand for the effect.
        let bone = crate::instances::owner(scene, bone).filter(|o| crate::instances::kind_of(scene, *o).is_some_and(|k| k.is_effect())).unwrap_or(bone);
        // Lighting stays, as it does in Studio.
        if scene.bones[bone].removed || scene.bones[bone].kind.is_lighting() {
            continue;
        }
        let owner = scene.modifiers.iter().position(|m| match m.kind {
            ModifierKind::Ik(ik) => ik.target == bone,
            ModifierKind::LookAt(look) => look.target == bone,
            ModifierKind::Shake(shake) => shake.control == bone,
            ModifierKind::Mover(mover) => mover.control == bone,
            _ => false,
        });
        let pole = scene.modifiers.iter().position(|m| matches!(m.kind, ModifierKind::Ik(ik) if ik.pole == Some(bone)));
        let top = scene.modifiers.iter().position(|m| matches!(m.kind, ModifierKind::Ik(ik) if ik.top == Some(bone)));
        if let Some(index) = top {
            gone.extend(remove_top(scene, index));
        } else if let Some(index) = owner {
            gone.extend(remove(scene, index));
        } else if let Some(index) = pole {
            gone.extend(remove_pole(scene, index));
        } else if let BoneKind::Effect(_) = scene.bones[bone].kind {
            gone.extend(crate::camera_effects::remove(scene, bone));
        } else if scene.bones[bone].kind == BoneKind::Camera {
            let effects: Vec<BoneId> = crate::camera_effects::effects_of(scene, bone).map(|(b, _)| b).collect();
            for b in effects.into_iter().chain([bone]) {
                scene.bones[b].removed = true;
                gone.push(b);
            }
        } else if matches!(scene.bones[bone].link, BoneLink::Joint { .. }) {
            // Only the joint goes. The limb it held stays where it is, on its own.
            crate::rigging::detach(scene, bone);
            gone.push(bone);
        } else if scene.bones[bone].kind.is_joint() {
            let mut below = Vec::new();
            bones_below(scene, bone, &mut below);
            // What they moved goes along with the bone they hung from.
            let rig = scene.bones[bone].rig;
            let heir = scene.bones[bone].parent.map(|p| scene.bones[p].name.clone());
            let names: Vec<String> = below.iter().map(|b| scene.bones[*b].name.clone()).collect();
            crate::weights::each_mesh(scene, rig, |mesh| names.iter().for_each(|name| crate::weights::hand_over(mesh, name, heir.as_deref())));
            for b in below {
                scene.bones[b].removed = true;
                gone.push(b);
            }
        } else {
            scene.bones[bone].removed = true;
            gone.push(bone);
        }
    }
    while let Some(index) = scene.modifiers.iter().position(|m| gone.contains(&m.bone)) {
        gone.extend(remove(scene, index));
    }
    for index in 0..scene.modifiers.len() {
        match scene.modifiers[index].kind {
            ModifierKind::Unparent(Unparent { anchor: Some(anchor), .. }) if gone.contains(&anchor) => set_anchor(scene, index, None),
            ModifierKind::Copy(CopyBone { source: Some(source), .. }) if gone.contains(&source) => set_copy_source(scene, index, None),
            ModifierKind::Mover(Mover { target: Some(target), .. }) if gone.contains(&target) => movers::set_target(scene, index, None),
            _ => {}
        }
    }
    // Its settings go with it, and what's in it.
    crate::instances::sweep(scene, &mut gone);
    // A camera or shape is its one bone, so with that gone, so is its rig.
    let rigs: Vec<RigId> = gone.iter().map(|b| scene.bones[*b].rig).collect();
    for rig in rigs {
        if scene.rigs[rig].kind.is_single() && scene.live_bones(rig).is_empty() {
            scene.rigs[rig].removed = true;
            for index in 0..scene.modifiers.len() {
                remove_object(scene, index, rig);
            }
        }
    }
    for control in 0..scene.bones.len() {
        if matches!(scene.bones[control].link, BoneLink::Free { follow: Some(f), .. } if gone.contains(&f)) && !scene.bones[control].removed {
            set_follow(scene, control, None);
        }
    }
    scene.evaluate();
    gone
}

/// Deletes a whole rig, or whatever else was spawned as one.
pub fn delete_rig(scene: &mut Scene, rig: RigId) -> Vec<BoneId> {
    let bones = scene.live_bones(rig);
    let gone = delete_bones(scene, &bones);
    for index in 0..scene.modifiers.len() {
        remove_object(scene, index, rig);
    }
    scene.rigs[rig].removed = true;
    scene.evaluate();
    gone
}

/// Deletes a folder with everything in it, as Roblox Studio does. The folders inside go
/// with it, since a folder only counts as there while the ones holding it are.
pub fn delete_folder(scene: &mut Scene, folder: FolderId) -> Vec<BoneId> {
    let mut gone = Vec::new();
    for rig in scene.rigs_in_folder(folder) {
        gone.extend(delete_rig(scene, rig));
    }
    scene.folders[folder].removed = true;
    gone
}

/// Deletes a part. One a joint moves goes with its joint, one welded on goes by itself,
/// and with the part a rig stands on gone, there's no rig left. A rig of several loose
/// parts, or with a limb taken off in the Rigging tab, only loses the one.
pub fn delete_part(scene: &mut Scene, part: PartId) -> Vec<BoneId> {
    let rig = scene.parts[part].rig;
    match scene.parts[part].drive {
        // The joint goes the usual way, which leaves the part standing alone, then the part.
        Drive::Bone(bone) => {
            let mut gone = delete_bones(scene, &[bone]);
            gone.extend(crate::rigging::delete_part(scene, part));
            gone
        }
        Drive::Rigid { .. } => {
            // Noted as a change to the model, so the Rig export leaves the part out too.
            crate::rigging::prepare(scene, rig);
            scene.parts[part].removed = true;
            scene.rigs[rig].rigged = true;
            let mut gone = Vec::new();
            crate::instances::sweep(scene, &mut gone);
            scene.evaluate();
            gone
        }
        Drive::Root => {
            let others = scene.rigs[rig].parts.iter().any(|p| *p != part && matches!(scene.parts[*p].drive, Drive::Root) && !scene.part_is_removed(*p));
            if others { crate::rigging::delete_part(scene, part) } else { delete_rig(scene, rig) }
        }
    }
}

/// Changes what an unparented bone follows, without moving it.
pub fn set_anchor(scene: &mut Scene, index: usize, anchor: Option<BoneId>) {
    if shakes(scene) {
        return steadily(scene, |scene| set_anchor(scene, index, anchor));
    }
    let bone = scene.modifiers[index].bone;
    let held = scene.bones[bone].base;
    let space = anchor.map_or(placement_of(scene, bone), |a| scene.bones[a].frame);
    if let ModifierKind::Unparent(u) = &mut scene.modifiers[index].kind {
        u.anchor = anchor;
        u.hold = space.inverse() * held;
    }
    scene.evaluate();
}

/// Holds an unparented bone wherever it would be right now, following its parent.
pub fn hold_here(scene: &mut Scene, index: usize) {
    if shakes(scene) {
        return steadily(scene, |scene| hold_here(scene, index));
    }
    let bone = scene.modifiers[index].bone;
    let joint_base = scene.bones[bone].joint_base;
    let placement = placement_of(scene, bone);
    if let ModifierKind::Unparent(u) = &mut scene.modifiers[index].kind {
        let space = u.anchor.map_or(placement, |a| scene.bones[a].frame);
        u.hold = space.inverse() * joint_base;
    }
    scene.evaluate();
}

/// Moves an IK target onto the end of its chain, for switching to IK without a jump.
pub fn snap_target(scene: &mut Scene, index: usize) {
    if shakes(scene) {
        return steadily(scene, |scene| snap_target(scene, index));
    }
    let modifier = scene.modifiers[index];
    let ModifierKind::Ik(ik) = modifier.kind else {
        return;
    };
    let frame = Xf::new(scene.bones[modifier.bone].frame.rot, effector(scene, modifier.bone, ik.end));
    scene.set_bone_frame(ik.target, frame);
}

/// Whether it has its bones swing on top of their keys, as Spring and Smart Bone do.
pub fn swings(kind: &ModifierKind) -> bool {
    matches!(kind, ModifierKind::Spring(_) | ModifierKind::Mover(Mover { does: Does::Smart(_), .. }))
}

/// Every bone a modifier's result lands on, chain and all.
pub fn driven_bones(scene: &Scene, index: usize) -> Vec<BoneId> {
    let modifier = scene.modifiers[index];
    if let ModifierKind::Ragdoll(ragdoll) = modifier.kind {
        return dynamics::ragdoll_bones(scene, modifier.bone, ragdoll.affects_body);
    }
    if swings(&modifier.kind) {
        return crate::spring::swung_by(scene, &modifier);
    }
    let ModifierKind::Ik(ik) = modifier.kind else {
        return vec![modifier.bone];
    };
    let mut bones = chain_of(scene, modifier.bone, &ik);
    if !bones.contains(&modifier.bone) {
        bones.push(modifier.bone);
    }
    bones
}

/// The poses that would show these bones as they are with nothing solving them.
fn held_poses(scene: &Scene, bones: &[BoneId]) -> Vec<(BoneId, Xf)> {
    // A Spring goes on swinging it, so its turn stays out of the pose.
    let pose = |id: &BoneId| (*id, scene.bones[*id].posed(scene.bones[*id].solved));
    bones.iter().map(pose).collect()
}

fn pose_bones(scene: &mut Scene, poses: Vec<(BoneId, Xf)>) {
    poses.into_iter().for_each(|(bone, pose)| scene.bones[bone].pose = pose);
}

/// What's showing becomes the pose, so nothing is lost when the solver stops.
fn freeze(scene: &mut Scene, bones: &[BoneId]) {
    let held = held_poses(scene, bones);
    pose_bones(scene, held);
}

/// The way a limb bends as it lies, or `otherwise` when it's too straight to tell. It goes
/// from one to the other over a stretch, so nothing jumps as the limb straightens.
fn way_it_bends(joints: &[Vec3], line: Vec3, otherwise: Vec3) -> Vec3 {
    let last = joints.len() - 1;
    let along = joints[last / 2] - joints[0];
    let off_line = along - line * along.dot(line);
    let unclear = joints[0].distance(joints[last]) * CLEAR_BEND;
    let clear = (off_line.length() / unclear - 1.0).clamp(0.0, 1.0);
    square_to(otherwise.lerp(off_line.normalize_or_zero(), if clear.is_finite() { clear } else { 0.0 }), line)
}

/// How far each joint in a chain is folded right now, in degrees, at most.
fn deepest_fold(joints: &[Vec3]) -> f32 {
    let fold = |w: &[Vec3]| (w[1] - w[0]).angle_between(w[2] - w[1]).to_degrees();
    joints.windows(3).map(fold).filter(|a| a.is_finite()).fold(0.0, f32::max)
}

/// Switches a limb between IK and FK with nothing moving. Going to FK, what the solver
/// worked out becomes the pose. Going to IK, its controls come to the limb, and the way it's
/// bent right now is what IK carries on with.
pub fn switch_ik(scene: &mut Scene, index: usize, on: bool) {
    if shakes(scene) {
        return steadily(scene, |scene| switch_ik(scene, index, on));
    }
    let modifier = scene.modifiers[index];
    let ModifierKind::Ik(ik) = modifier.kind else {
        return;
    };
    if ik.lock {
        switch_lock(scene, index, on);
        return;
    }
    let bones = driven_bones(scene, index);
    freeze(scene, &bones);
    scene.modifiers[index].enabled = true;
    scene.bones[ik.target].value = 0.0;
    scene.evaluate();
    if on {
        let tip = &scene.bones[modifier.bone];
        let target = Xf::new(tip.frame.rot, effector(scene, modifier.bone, ik.end));
        scene.set_bone_frame(ik.target, target);
        carry_on_from_here(scene, index);
        scene.bones[ik.target].value = 1.0;
    }
    scene.evaluate();
}

/// `switch_ik` for what was a Foot Lock, which can have other IK under it. What moved the
/// limb before takes over from where the lock left it: that IK if it's on, whose target comes
/// to the limb, or its own pose.
fn switch_lock(scene: &mut Scene, index: usize, on: bool) {
    let tip = scene.modifiers[index].bone;
    let ModifierKind::Ik(ik) = scene.modifiers[index].kind else {
        return;
    };
    let rot = scene.bones[tip].frame.rot;
    if on {
        let place = Xf::new(rot, effector(scene, tip, ik.end));
        scene.modifiers[index].enabled = true;
        scene.set_bone_frame(ik.target, place);
        rest_top(scene, index, 0.0);
        scene.bones[ik.target].value = 1.0;
        scene.evaluate();
        return;
    }
    let mut bones = driven_bones(scene, index);
    let under = scene.modifiers.iter().position(|m| m.bone == tip && matches!(m.kind, ModifierKind::Ik(ik) if !ik.lock) && influence(scene, m) > 0.0);
    if let Some(under) = under {
        bones.extend(driven_bones(scene, under).into_iter().filter(|b| !bones.contains(b)).collect::<Vec<_>>());
    }
    let shown: Vec<Xf> = bones.iter().map(|b| scene.bones[*b].frame).collect();
    let held = held_poses(scene, &bones);
    scene.bones[ik.target].value = 0.0;
    let Some(ModifierKind::Ik(below)) = under.map(|i| scene.modifiers[i].kind) else {
        pose_bones(scene, held);
        scene.evaluate();
        return;
    };
    let under = under.expect("it has a kind");
    let place = Xf::new(rot, effector(scene, tip, below.end));
    scene.set_bone_frame(below.target, place);
    scene.evaluate();
    let stayed = |(b, was): (&BoneId, &Xf)| scene.bones[*b].frame.pos.distance(was.pos) < 1e-3 && scene.bones[*b].frame.rot.angle_between(was.rot) < 2e-3;
    if bones.iter().zip(&shown).all(stayed) {
        return;
    }
    // A foot off its leg, or still planted as the body turned, is more than IK does, so
    // what's left over goes in the limb's own pose.
    let value = scene.bones[below.target].value;
    pose_bones(scene, held);
    scene.bones[below.target].value = 0.0;
    scene.evaluate();
    carry_on_from_here(scene, under);
    scene.bones[below.target].value = value;
    scene.evaluate();
}

/// Brings the top control to where its limb starts now. It turns only as far as undoing
/// `twist` takes, in degrees about the limb, or not at all.
fn rest_top(scene: &mut Scene, index: usize, twist: f32) {
    let modifier = scene.modifiers[index];
    let ModifierKind::Ik(ik @ Ik { top: Some(top), .. }) = modifier.kind else {
        return;
    };
    if let Some(root) = chain_of(scene, modifier.bone, &ik).first() {
        let at = scene.bones[*root].head();
        let line = (scene.bones[ik.target].head() - at).try_normalize().unwrap_or(Vec3::NEG_Y);
        let back = Quat::from_axis_angle(line, -twist.to_radians());
        scene.set_bone_frame(top, Xf::new((back * scene.bones[top].base.rot).normalize(), at));
    }
}

/// Sets up a chain's controls and bend to agree with how it lies now.
fn carry_on_from_here(scene: &mut Scene, index: usize) {
    let modifier = scene.modifiers[index];
    let ModifierKind::Ik(ik) = modifier.kind else {
        return;
    };
    let chain = chain_of(scene, modifier.bone, &ik);
    let Some(root) = chain.first().copied() else {
        return;
    };
    let mut joints: Vec<Vec3> = chain.iter().map(|b| scene.bones[*b].head()).collect();
    joints.push(limb_end(scene, modifier.bone, ik.end));
    let frame = scene.bones[root].frame;
    let line = (joints[chain.len()] - joints[0]).try_normalize().unwrap_or(Vec3::NEG_Y);
    let mut plane = square_to(frame.rot * ik.bend, line);
    let along = joints[chain.len() / 2] - joints[0];
    let off_line = along - line * along.dot(line);
    let bent = chain.len() > 1 && off_line.length() > 1e-3;
    if bent {
        plane = off_line.normalize();
    }
    // The newer IK reads the bend off the limb's pose each time, and keeps this for one too
    // straight to tell.
    if ik.smooth && !ik.is_one_bone() {
        plane = lies(&joints, frame.rot * ik.bend).1;
    }
    let keeps_bend = ik.smooth || !bent || plane.dot(square_to(frame.rot * ik.bend, line)) > 0.99999;
    let fold = deepest_fold(&joints);
    rest_top(scene, index, if ik.pole.is_none() { ik.twist } else { 0.0 });
    let mut twist = ik.twist;
    if let ModifierKind::Ik(ik) = &mut scene.modifiers[index].kind {
        if !keeps_bend {
            ik.bend = frame.rot.inverse() * plane;
        }
        if let Some(limit) = &mut ik.limit {
            *limit = limit.max(fold);
        }
        // With no pole, a twist turns the limb, and only the top control could keep it still.
        if ik.pole.is_none() && ik.top.is_none() {
            ik.twist = 0.0;
            twist = 0.0;
        }
    }
    if let Some(pole) = ik.pole {
        let (start, toward, plane) = if ik.is_one_bone() {
            let bone = &scene.bones[root];
            let along = bone.frame.rot * long_axis(bone.tail_local);
            (bone.head(), along, square_to(bend_space(scene, root, &ik) * ik.bend, along))
        } else {
            (joints[0], line, plane)
        };
        let reach = start.distance(scene.bones[ik.target].head()).max(1.0);
        let turned = Quat::from_axis_angle(toward, -twist.to_radians()) * plane;
        let at = start + toward * reach * 0.5 + turned * reach;
        scene.set_bone_frame(pole, Xf::new(scene.bones[pole].frame.rot, at));
    }
}

/// Switches a bone between Parent and Unparent with nothing moving, by working out the
/// pose that lands in the same spot from the new base. Returns how the bone's other keys
/// need to change to carry on from the new base, see `Animation::carry_switch`.
pub fn switch_unparent(scene: &mut Scene, index: usize, on: bool) -> Xf {
    if shakes(scene) {
        return steadily(scene, |scene| switch_unparent(scene, index, on));
    }
    let bone = scene.modifiers[index].bone;
    let (frame, old_base) = (scene.bones[bone].frame, scene.bones[bone].base);
    scene.modifiers[index].enabled = true;
    scene.bones[bone].value = if on { 1.0 } else { 0.0 };
    scene.evaluate();
    let new_base = scene.bones[bone].base;
    scene.bones[bone].pose = scene.pose_at(bone, frame);
    scene.evaluate();
    new_base.inverse() * old_base
}

/// The IK on a bone, which can be two in an older project: the one that has the most say.
pub fn ik_of(scene: &Scene, bone: BoneId) -> Option<usize> {
    let on = |lock: bool| (0..scene.modifiers.len()).find(|i| matches!(scene.modifiers[*i], Modifier { bone: b, kind: ModifierKind::Ik(ik), .. } if b == bone && ik.lock == lock));
    on(true).filter(|i| is_on(scene, *i)).or_else(|| on(false)).or_else(|| on(true))
}

/// The IK on a bone, or whatever IK's limb it's part of.
pub fn ik_moving(scene: &Scene, bone: BoneId) -> Option<usize> {
    let part_of = |m: &Modifier| matches!(m.kind, ModifierKind::Ik(ik) if chain_of(scene, m.bone, &ik).contains(&bone));
    ik_of(scene, bone).or_else(|| scene.modifiers.iter().position(part_of))
}

/// The top control of the IK whose limb starts with this bone, while that has it.
fn top_of(scene: &Scene, bone: BoneId) -> Option<BoneId> {
    scene.modifiers.iter().find_map(|m| match m.kind {
        ModifierKind::Ik(ik) if m.bone != bone && ik.top.is_some() && influence(scene, m) > 0.0 && chain_of(scene, m.bone, &ik).first() == Some(&bone) => ik.top,
        _ => None,
    })
}

/// The bone an edit of `bone` should really land on. Grabbing a foot under IK means
/// moving its target, since that's what the foot is following, and grabbing a thigh means
/// moving the top control.
pub fn control_of(scene: &Scene, bone: BoneId) -> BoneId {
    let acting = |locks: bool| {
        scene.modifiers.iter().find_map(|m| match m.kind {
            ModifierKind::Ik(ik) if m.bone == bone && ik.lock == locks && influence(scene, m) > 0.0 => Some(ik.target),
            ModifierKind::LookAt(look) if m.bone == bone && !locks && influence(scene, m) > 0.0 => Some(look.target),
            _ => None,
        })
    };
    let lock_first = is_locked(scene, bone);
    acting(lock_first).or_else(|| acting(!lock_first)).or_else(|| top_of(scene, bone)).unwrap_or(bone)
}

/// The bone whose modifiers apply to this selection. A control stands for its owner, and a
/// Shake's control for that of what shakes, which can be a control too.
pub fn owner_of(scene: &Scene, mut bone: BoneId) -> BoneId {
    match scene.bones[bone].kind {
        BoneKind::Effect(_) => return crate::camera_effects::camera_of(scene, bone).unwrap_or(bone),
        BoneKind::LightSetting(_) => return crate::lighting::object(scene).unwrap_or(bone),
        BoneKind::Setting(_) => return crate::instances::owner(scene, bone).or_else(|| scene.part_owner(scene.bones[bone].on?)).unwrap_or(bone),
        _ => {}
    }
    for _ in 0..3 {
        let Some(index) = owner_modifier(scene, bone) else {
            break;
        };
        bone = scene.modifiers[index].bone;
    }
    bone
}

/// True when IK fully decides this bone, so moving it by hand can't do anything. The
/// bone holding the modifier never counts, even when it bends with the chain as an
/// R6 limb does, because grabbing that one moves the target. Neither does one that a top
/// control moves.
pub fn locked_by_ik(scene: &Scene, bone: BoneId) -> bool {
    scene.modifiers.iter().any(|m| match m.kind {
        ModifierKind::Ik(ik) if m.bone != bone && influence(scene, m) >= 0.999 => {
            let at = chain_of(scene, m.bone, &ik).iter().position(|b| *b == bone);
            at.is_some_and(|i| i > 0 || ik.top.is_none())
        }
        _ => false,
    })
}

/// True when a bone has fully let go of its parent.
pub fn is_unparented(scene: &Scene, bone: BoneId) -> bool {
    scene.modifiers.iter().any(|m| match m.kind {
        ModifierKind::Unparent(u) => m.bone == bone && u.position && u.rotation && influence(scene, m) >= 0.999,
        _ => false,
    })
}

pub(crate) fn has_anchors(scene: &Scene) -> bool {
    scene.modifiers.iter().any(|m| matches!(m.kind, ModifierKind::Unparent(Unparent { anchor: Some(_), .. })) || movers::follows(m).is_some())
}

/// Where a bone hangs from once Unparent and Inherit Rotation have had their say.
pub(crate) fn held_base(scene: &Scene, bone: BoneId, joint_base: Xf) -> Xf {
    if !scene.bones[bone].rebased {
        return joint_base;
    }
    let placement = placement_of(scene, bone);
    let mut base = joint_base;
    for modifier in &scene.modifiers {
        if modifier.bone != bone {
            continue;
        }
        let amount = influence(scene, modifier);
        match modifier.kind {
            ModifierKind::Unparent(u) => {
                let held = u.anchor.map_or(placement * u.hold, |a| scene.bones[a].frame * u.hold);
                if u.position {
                    base.pos = base.pos.lerp(held.pos, amount);
                }
                if u.rotation {
                    base.rot = base.rot.slerp(held.rot, amount).normalize();
                }
            }
            ModifierKind::Mover(mover) => base = movers::held(scene, bone, &mover, base, amount),
            ModifierKind::Inherit(inherit) => base.rot = base.rot.slerp(placement.rot * inherit.held, amount).normalize(),
            _ => {}
        }
    }
    base
}

/// Runs every modifier that works on a placed rig. Those nearer the root go first, so
/// a spine moves before the arm hanging from it. A lock goes after the rest of its bone's,
/// a Shake goes before everything but what moves its bone, and limits go after everything.
pub(crate) fn solve(scene: &mut Scene) {
    let depth = |scene: &Scene, mut bone: BoneId| {
        let mut count = 0;
        while let Some(parent) = scene.bones[bone].parent {
            bone = parent;
            count += 1;
        }
        count
    };
    let handled_elsewhere = |kind: ModifierKind| matches!(kind, ModifierKind::Unparent(_) | ModifierKind::Inherit(_) | ModifierKind::Ragdoll(_) | ModifierKind::Spring(_)) || matches!(kind, ModifierKind::Mover(m) if m.does.stands_aside());
    let mut order: Vec<usize> = (0..scene.modifiers.len()).filter(|i| !handled_elsewhere(scene.modifiers[*i].kind)).collect();
    let locks = |kind: ModifierKind| matches!(kind, ModifierKind::Ik(ik) if ik.lock);
    let moved_by: Vec<(BoneId, usize)> = if shakes(scene) { moves(scene).flat_map(|i| driven_bones(scene, i).into_iter().map(move |b| (b, i))).collect() } else { Vec::new() };
    order.sort_by_key(|i| {
        let m = &scene.modifiers[*i];
        if trembles(&m.kind) {
            let after = moved_by.iter().filter(|(b, _)| *b == m.bone).map(|(_, i)| depth(scene, scene.modifiers[*i].bone) + 1).max();
            return (false, after.unwrap_or(0), 2, true);
        }
        let does = if let ModifierKind::Mover(mover) = m.kind { Some(mover.does) } else { None };
        let holds_back = does.is_some_and(|d| d.holds_back());
        // Something goes where it's sent, and only then turns to look at anything.
        let rank = if does.is_some_and(|d| d.takes_over()) { 0 } else { 1 + u8::from(locks(m.kind)) };
        (holds_back || matches!(m.kind, ModifierKind::Limit(_)), depth(scene, m.bone) + 1, rank, false)
    });
    if order.is_empty() {
        dynamics::apply(scene);
        if scene.follows {
            scene.place_all();
        }
        return;
    }
    // A chain only moves its own rig, so that's all that needs placing again.
    let placements = if crosses_rigs(scene) { Vec::new() } else { scene.rig_placements() };
    for step in steps(scene, order) {
        let Some(index) = step else {
            dynamics::apply(scene);
            continue;
        };
        let modifier = scene.modifiers[index];
        let amount = influence(scene, &modifier);
        if amount <= 0.0 {
            continue;
        }
        let placement = placements.get(scene.bones[modifier.bone].rig);
        match modifier.kind {
            ModifierKind::Ik(ik) => {
                let held = if is_locked(scene, modifier.bone) { ik_held_by(scene, modifier.bone, &ik) } else { None };
                match held {
                    // That lock does this one's work.
                    Some(_) if !ik.lock => continue,
                    Some(below) => {
                        let ik = Ik { target: ik.target, match_rotation: ik.match_rotation, lock: true, ..below };
                        solve_ik(scene, modifier.bone, &ik, amount, placement, true);
                    }
                    None => solve_ik(scene, modifier.bone, &ik, amount, placement, false),
                }
            }
            ModifierKind::LookAt(look) => solve_look_at(scene, modifier.bone, &look, amount, placement),
            ModifierKind::Copy(copy) => solve_copy(scene, modifier.bone, &copy, amount, placement),
            ModifierKind::Limit(limit) => solve_limit(scene, modifier.bone, &limit, placement),
            ModifierKind::Shake(shake) => {
                let full = crate::shake::at(&shake, &scene.dynamics.clock, scene.bones[modifier.bone].rig, scene.dynamics.frame);
                tremble(scene, modifier.bone, full, amount, placement);
            }
            ModifierKind::Mover(Mover { does: Does::Wave { movement, turn, speed, start }, .. }) => {
                let full = movers::wave_at(scene, modifier.bone, movement, turn, speed, start);
                tremble(scene, modifier.bone, full, amount, placement);
            }
            ModifierKind::Mover(mover) => {
                if let Some(wanted) = movers::wanted(scene, modifier.bone, &mover) {
                    settle(scene, modifier.bone, wanted, amount, placement);
                }
            }
            ModifierKind::Unparent(_) | ModifierKind::Inherit(_) | ModifierKind::Ragdoll(_) | ModifierKind::Spring(_) => {}
        }
    }
    if scene.follows {
        scene.place_all();
    }
}

/// The order to solve these in, with `None` for the physics, which goes before the first limit.
///
/// A camera on a character's head has to wait for the character, and a hand on a sword for the
/// sword. So one that goes by something waits for whatever moves that. This only has a say
/// where a camera, a shape or a Mover is involved, or two rigs, and leaves the rest be.
fn steps(scene: &Scene, order: Vec<usize>) -> Vec<Option<usize>> {
    let limits = |i: &usize| match scene.modifiers[*i].kind {
        ModifierKind::Limit(_) => true,
        ModifierKind::Mover(mover) => mover.does.holds_back(),
        _ => false,
    };
    let first_limit = order.iter().position(limits).unwrap_or(order.len());
    let mut steps: Vec<Option<usize>> = order.into_iter().map(Some).collect();
    steps.insert(first_limit, None);
    let newer = |i: usize| {
        let m = &scene.modifiers[i];
        matches!(m.kind, ModifierKind::Mover(_)) || (!scene.bones[m.bone].kind.is_joint() && !trembles(&m.kind))
    };
    if !(0..scene.modifiers.len()).any(newer) {
        return steps;
    }
    let physics = |i: &usize| matches!(scene.modifiers[*i].kind, ModifierKind::Ragdoll(_)) || swings(&scene.modifiers[*i].kind);
    let drives: Vec<Vec<BoneId>> = steps
        .iter()
        .map(|step| match step {
            Some(i) => driven_bones(scene, *i),
            None => (0..scene.modifiers.len()).filter(physics).flat_map(|i| driven_bones(scene, i)).collect(),
        })
        .collect();
    let goes_by: Vec<Vec<BoneId>> = steps.iter().map(|step| step.map_or_else(Vec::new, |i| movers::goes_by(scene, i))).collect();
    let rig = |step: Option<usize>| step.map(|i| scene.bones[scene.modifiers[i].bone].rig);
    let waits = |later: usize, first: usize| -> bool {
        let (a, b) = (steps[later], steps[first]);
        if later == first {
            return false;
        }
        // On one bone they go in the order they're in.
        if let (Some(a), Some(b)) = (a, b) {
            if scene.modifiers[a].bone == scene.modifiers[b].bone {
                return first < later;
            }
        }
        let counts = [a, b].into_iter().flatten().any(newer) || (a.is_some() && b.is_some() && rig(a) != rig(b));
        counts && drives[first].iter().any(|bone| goes_by[later].contains(bone))
    };
    let mut left: Vec<usize> = (0..steps.len()).collect();
    let mut out = Vec::with_capacity(steps.len());
    while !left.is_empty() {
        // With two waiting on each other, the first goes first.
        let next = left.iter().position(|a| !left.iter().any(|b| waits(*a, *b))).unwrap_or(0);
        out.push(steps[left.remove(next)]);
    }
    out
}

/// The modifiers that say where a bone goes whatever its own keys say.
pub(crate) fn moves(scene: &Scene) -> impl Iterator<Item = usize> {
    let moving = |m: &Modifier| m.enabled && match m.kind {
        ModifierKind::Ik(_) | ModifierKind::LookAt(_) | ModifierKind::Copy(_) => true,
        ModifierKind::Mover(mover) => mover.does.takes_over(),
        _ => false,
    };
    (0..scene.modifiers.len()).filter(move |i| moving(&scene.modifiers[*i]))
}

fn tremble(scene: &mut Scene, bone: BoneId, full: Xf, amount: f32, placement: Option<&Placement>) {
    if scene.steady {
        return;
    }
    let b = &mut scene.bones[bone];
    let part = Xf::new(Quat::from_scaled_axis(full.rot.to_scaled_axis() * amount), full.pos * amount);
    b.shake = Xf::new((b.shake.rot * part.rot).normalize(), b.shake.pos + part.pos);
    b.solved = Xf::new((b.solved.rot * part.rot).normalize(), b.solved.pos + part.pos);
    place_again(scene, placement);
}

/// Moves a bone part of the way to where a modifier wants it.
fn settle(scene: &mut Scene, bone: BoneId, wanted: Xf, amount: f32, placement: Option<&Placement>) {
    let goal = scene.hanging(bone, wanted);
    let b = &mut scene.bones[bone];
    b.solved = Xf::new(b.solved.rot.slerp(goal.rot, amount).normalize(), b.solved.pos.lerp(goal.pos, amount));
    place_again(scene, placement);
}

fn solve_look_at(scene: &mut Scene, bone: BoneId, look: &LookAt, amount: f32, placement: Option<&Placement>) {
    let b = &scene.bones[bone];
    let Some(toward) = (scene.bones[look.target].head() - b.head()).try_normalize() else {
        return;
    };
    let wanted = if b.kind == BoneKind::Camera {
        // The shortest way there would leave it leaning over more and more.
        Xf::new(movers::look_upright(scene, bone, scene.bones[look.target].head()), b.head())
    } else {
        let turn = Quat::from_rotation_arc((b.frame.rot * look.axis).normalize(), toward);
        Xf::new((turn * b.frame.rot).normalize(), b.head())
    };
    settle(scene, bone, wanted, amount, placement);
}

fn solve_copy(scene: &mut Scene, bone: BoneId, copy: &CopyBone, amount: f32, placement: Option<&Placement>) {
    let Some(source) = copy.source else {
        return;
    };
    let from = scene.bones[source].frame * copy.offset;
    let frame = scene.bones[bone].frame;
    let wanted = Xf::new(if copy.rotation { from.rot } else { frame.rot }, if copy.position { from.pos } else { frame.pos });
    settle(scene, bone, wanted, amount, placement);
}

fn solve_limit(scene: &mut Scene, bone: BoneId, limit: &Limit, placement: Option<&Placement>) {
    let b = &mut scene.bones[bone];
    let angles = angles_near(b.solved.rot, [0.0; 3]);
    let held: [f32; 3] = std::array::from_fn(|i| if limit.axes[i] { angles[i].clamp(limit.min[i], limit.max[i]) } else { angles[i] });
    if held != angles {
        let [x, y, z] = held.map(f32::to_radians);
        b.solved.rot = Quat::from_euler(EulerRot::XYZ, x, y, z).normalize();
        place_again(scene, placement);
    }
}

/// True when something hangs from a bone in another rig, which means moving one rig
/// can move another.
fn crosses_rigs(scene: &Scene) -> bool {
    let rig = |bone: BoneId| scene.bones[bone].rig;
    let follows = scene.bones.iter().any(|b| matches!(b.link, BoneLink::Free { follow: Some(f), .. } if rig(f) != b.rig));
    follows
        || scene.modifiers.iter().any(|m| match m.kind {
            ModifierKind::Ik(ik) => rig(ik.target) != rig(m.bone) || ik.pole.iter().chain(&ik.top).any(|c| rig(*c) != rig(m.bone)),
            ModifierKind::Unparent(u) => u.anchor.is_some_and(|a| rig(a) != rig(m.bone)),
            ModifierKind::LookAt(look) => rig(look.target) != rig(m.bone),
            ModifierKind::Copy(copy) => copy.source.is_some_and(|s| rig(s) != rig(m.bone)),
            ModifierKind::Mover(mover) => mover.target.is_some_and(|t| rig(t) != rig(m.bone)),
            ModifierKind::Limit(_) | ModifierKind::Inherit(_) | ModifierKind::Ragdoll(_) | ModifierKind::Spring(_) | ModifierKind::Shake(_) => false,
        })
}

/// Places the rig being solved, or everything when there's no plan for just that rig.
fn place_again(scene: &mut Scene, placement: Option<&Placement>) {
    match placement {
        Some(order) => scene.place(order),
        None => scene.place_all(),
    }
}

/// The turn of `turn` about an axis alone, in degrees.
fn twist_about(turn: Quat, axis: Vec3) -> f32 {
    let along = turn.xyz().dot(axis);
    let angle = 2.0 * along.atan2(turn.w);
    // The same turn can come as a quaternion or as its negative, a whole turn apart.
    (angle - TAU * (angle / TAU).round()).to_degrees()
}

/// Starts a limb from its top control: its place, and its turn about the limb, which goes on
/// top of the IK's own twist.
fn take_top(scene: &mut Scene, root: BoneId, ik: &Ik, placement: Option<&Placement>) -> Ik {
    let Some(top) = ik.top.map(|top| &scene.bones[top]) else {
        return *ik;
    };
    let (at, turned) = (top.head(), (top.frame.rot * top.base.rot.inverse()).normalize());
    let line = (scene.bones[ik.target].head() - at).try_normalize().unwrap_or(Vec3::NEG_Y);
    let bone = &mut scene.bones[root];
    bone.solved = bone.base.inverse() * Xf::new(bone.frame.rot, at);
    place_again(scene, placement);
    Ik { twist: ik.twist + twist_about(turned, line), ..*ik }
}

/// Blends a solved limb with how it lay before.
fn blend(scene: &mut Scene, before: &[(BoneId, Xf)], amount: f32, placement: Option<&Placement>) {
    if amount < 1.0 {
        for (bone, fk) in before {
            let solved = &mut scene.bones[*bone].solved;
            *solved = Xf::new(fk.rot.slerp(solved.rot, amount).normalize(), fk.pos.lerp(solved.pos, amount));
        }
        place_again(scene, placement);
    }
}

/// `over_ik` is for a lock holding IK still, which bends the limb that IK's way.
fn solve_ik(scene: &mut Scene, tip: BoneId, ik: &Ik, amount: f32, placement: Option<&Placement>, over_ik: bool) {
    let chain = chain_of(scene, tip, ik);
    let Some(root) = chain.first().copied() else {
        return;
    };
    let mut start: Vec<(BoneId, Xf)> = chain.iter().map(|b| (*b, scene.bones[*b].solved)).collect();
    // Older IK blends the end of a chain with a loose end twice, and has to go on as it was.
    if ik.end == IkEnd::Joint || !(ik.smooth || ik.is_one_bone()) {
        start.push((tip, scene.bones[tip].solved));
    }
    let ik = &take_top(scene, root, ik, placement);
    let target = scene.bones[ik.target].frame;
    // How far the end keeps to the target when its limb can't get there. An unparented foot
    // isn't held by its limb either, so the two together work as a planted one does.
    let loose = if ik.lock || (ik.is_one_bone() && ik.stays_planted()) { 1.0 } else { let_go(scene, tip) };
    if ik.is_one_bone() {
        plant_one_bone(scene, tip, ik, target, loose, over_ik);
        place_again(scene, placement);
        blend(scene, &start, amount, placement);
        return;
    }
    if ik.smooth {
        bend_limb(scene, tip, ik, &chain, loose, placement);
        blend(scene, &start, amount, placement);
        return;
    }

    let mut joints: Vec<Vec3> = chain.iter().map(|b| scene.bones[*b].head()).collect();
    joints.push(limb_end(scene, tip, ik.end));
    let toward = (target.pos - joints[0]).try_normalize().unwrap_or(Vec3::NEG_Y);
    let line = (joints[chain.len()] - joints[0]).try_normalize().unwrap_or(toward);
    // The bend turns with the bone it starts from, so a limb posed by hand keeps its
    // knee where it was.
    let keyed_bend = bend_space(scene, root, ik) * ik.bend;
    let (mut fold, mut limit) = (square_to(keyed_bend, line), ik.limit);
    // One lock holds many poses along an animation, so each bends the way that pose does.
    let own_way = ik.lock && !over_ik;
    if own_way {
        fold = way_it_bends(&joints, line, fold);
        limit = limit.map(|limit| limit.max(deepest_fold(&joints)));
    }
    let aim = match ik.pole {
        Some(pole) => scene.bones[pole].head() - joints[0],
        // Carried along as the limb swings, the bend can't be crossed by the target.
        None if ik.limit.is_some() || own_way => Quat::from_rotation_arc(line, toward) * fold,
        None => keyed_bend,
    };
    let bend = Quat::from_axis_angle(toward, ik.twist.to_radians()) * square_to(aim, toward);
    let goal = reach(&joints, target.pos, toward, bend, limit);

    // A pole or twist turns the whole chain to face its way, which leaves each bone
    // only folding in that plane, as a knee does. Swinging the bones straight to the
    // new bend would leave the limb facing forward with its knee folding sideways.
    if ik.pole.is_some() || ik.twist != 0.0 {
        let bone = &mut scene.bones[root];
        let face = match ik.pole {
            Some(_) => carry(line, fold, toward, bend),
            // Starts from nothing, so a small twist is a small change.
            None => Quat::from_axis_angle(line, ik.twist.to_radians()),
        };
        let frame = Xf::new((face * bone.frame.rot).normalize(), bone.head());
        bone.solved = bone.base.inverse() * frame;
        place_again(scene, placement);
    }

    // Turn each bone in order, from the root out, reading where the next point has
    // actually landed. Bones often sit off each other's axes, so it has to be read.
    for (i, bone) in chain.iter().enumerate() {
        let head = scene.bones[*bone].head();
        let end = chain.get(i + 1).map_or_else(|| limb_end(scene, tip, ik.end), |next| scene.bones[*next].head());
        if let (Some(from), Some(to)) = ((end - head).try_normalize(), (goal[i + 1] - head).try_normalize()) {
            let turn = Quat::from_rotation_arc(from, to);
            let frame = Xf::new((turn * scene.bones[*bone].frame.rot).normalize(), head);
            scene.bones[*bone].solved = scene.bones[*bone].base.inverse() * frame;
            place_again(scene, placement);
        }
    }
    if ik.takes_rotation() || loose > 0.0 {
        let end = limb_end(scene, tip, ik.end).lerp(target.pos, loose);
        let bone = &mut scene.bones[tip];
        let rot = if ik.takes_rotation() { target.rot } else { bone.frame.rot };
        let head = if ik.end == IkEnd::Joint { end } else { end - rot * bone.tail_local };
        bone.solved = bone.base.inverse() * Xf::new(rot, head);
        place_again(scene, placement);
    }
    blend(scene, &start, amount, placement);
}

/// How a limb of two bones folds, worked out from its top.
struct Fold {
    upper: f32,
    lower: f32,
    /// The closest its end comes to its top.
    closest: f32,
    planted: bool,
}

impl Fold {
    /// The bones as the rig has them, whatever their joints have been moved by.
    fn of(scene: &Scene, tip: BoneId, ik: &Ik, chain: &[BoneId]) -> Self {
        let knee = &scene.bones[chain[1]];
        let end = if ik.end == IkEnd::Joint { scene.bones[tip].joint_base.pos } else { knee.tail() };
        let (upper, lower) = (scene.bones[chain[0]].head().distance(knee.joint_base.pos), knee.head().distance(end));
        Self { upper, lower, closest: closest(upper, lower, ik.limit), planted: ik.planted }
    }

    /// Where the joints go from the top of the limb, for an end `offset` from it.
    fn joints(&self, offset: Vec3, toward: Vec3, bend: Vec3) -> [Vec3; 3] {
        let (upper, lower) = (self.upper, self.lower);
        let longest = (upper + lower).max(self.closest);
        let distance = offset.length().clamp(self.closest, longest);
        let cos = ((upper * upper + distance * distance - lower * lower) / (2.0 * upper * distance).max(1e-6)).clamp(-1.0, 1.0);
        // How far the knee sticks out changes ever faster toward full stretch, so it's eased
        // there. That has the two bones overlap by a hair, too little to see.
        let left = ((longest - distance) / (longest * EASE_STRAIGHT).max(1e-6)).min(1.0);
        let out = upper * (1.0 - cos * cos).sqrt() * left * (2.0 - left);
        let mut joints = [Vec3::ZERO, toward * (upper * cos) + bend * out, toward * distance];
        if self.planted {
            share_gap(&mut joints, offset);
        }
        joints
    }
}

/// Pulls a limb's joints apart by the same amount each, so its end is where it's planted.
fn share_gap(joints: &mut [Vec3], end: Vec3) {
    let count = joints.len() as f32;
    let gap = end - joints[joints.len() - 1];
    joints.iter_mut().enumerate().for_each(|(i, joint)| *joint += gap * ((i + 1) as f32 / count));
}

/// How a limb lies in its own pose, and the way it goes to the target.
struct Aim {
    /// From the top to the end in its own pose, and the way it bends off that.
    line: Vec3,
    fold: Vec3,
    /// From the top to the target, and the way it bends off that, before any twist.
    toward: Vec3,
    bend: Vec3,
}

/// Works out which way a limb goes to its target, with the limb as its own pose has it.
fn aim(scene: &Scene, tip: BoneId, ik: &Ik, chain: &[BoneId], joints: &[Vec3], closest: f32) -> Aim {
    let target = scene.bones[ik.target].frame;
    let (line, fold) = lies(joints, scene.bones[chain[0]].frame.rot * ik.bend);
    let offset = target.pos - joints[0];
    // A foot passing the hip would swing the leg right round. Closer than the leg folds, the
    // leg turns back to the way it hangs, a little at first.
    let near = if closest > 0.0 { (1.0 - offset.length() / closest).max(0.0) } else { 0.0 };
    let toward = (offset + line * closest * near * near).try_normalize().unwrap_or(line);
    let bend = match ik.pole {
        Some(pole) => scene.bones[pole].head() - joints[0],
        None => {
            // The knee goes with the hip and with the foot, each carried round as the limb
            // swings. One says less the further the limb swings from it, and nothing right
            // behind it, where the way round isn't settled. The hip always says a bit more,
            // so the two can't cancel out.
            let says = |line: Vec3, fold: Vec3| Quat::from_rotation_arc(line, toward) * fold * (1.0 + line.dot(toward));
            let mut bend = says(line, fold);
            if ik.takes_rotation() {
                let turned = (target.rot * scene.bones[tip].frame.rot.inverse()).normalize();
                bend += says((turned * line).normalize(), turned * fold) * FOOT_SAY;
            }
            bend
        }
    };
    Aim { line, fold, toward, bend: square_to(bend, toward) }
}

/// The way a limb under IK bends right now, before any twist.
fn knee_way(scene: &Scene, index: usize) -> Vec3 {
    let mut own = scene.clone();
    own.modifiers[index].enabled = false;
    own.evaluate();
    let Modifier { bone: tip, kind: ModifierKind::Ik(ik), .. } = scene.modifiers[index] else {
        return Vec3::Z;
    };
    let chain = chain_of(&own, tip, &ik);
    let ik = take_top(&mut own, chain[0], &ik, None);
    let joints = joints_of(&own, tip, &ik, &chain);
    let closest = if chain.len() == 2 { Fold::of(&own, tip, &ik, &chain).closest } else { 0.0 };
    aim(&own, tip, &ik, &chain, &joints, closest).bend
}

fn joints_of(scene: &Scene, tip: BoneId, ik: &Ik, chain: &[BoneId]) -> Vec<Vec3> {
    let mut joints: Vec<Vec3> = chain.iter().map(|b| scene.bones[*b].head()).collect();
    joints.push(limb_end(scene, tip, ik.end));
    joints
}

/// Carries a limb to its target from where its top is. It starts from how its own pose has
/// it, which decides the way it bends, and lands right on that pose when the target does.
fn bend_limb(scene: &mut Scene, tip: BoneId, ik: &Ik, chain: &[BoneId], loose: f32, placement: Option<&Placement>) {
    let target = scene.bones[ik.target].frame;
    let own = joints_of(scene, tip, ik, chain);
    let (hip, last) = (own[0], chain.len());
    let (offset, own_offset) = (target.pos - hip, own[last] - hip);
    let fold = (last == 2).then(|| Fold::of(scene, tip, ik, chain));
    let aim = aim(scene, tip, ik, chain, &own, fold.as_ref().map_or(0.0, |f| f.closest));
    let bend = Quat::from_axis_angle(aim.toward, ik.twist.to_radians()) * aim.bend;
    let turn = carry(aim.line, aim.fold, aim.toward, bend);

    let joints = if let Some(fold) = fold {
        let mut joints = fold.joints(offset, aim.toward, bend);
        // What the pose has that this wouldn't, such as a knee a hair off its line. It's all
        // there with the target where the pose ends, so IK can start with nothing moving, and
        // gone a short way from it.
        let strayed = offset.distance(own_offset) / ((fold.upper + fold.lower) * SETTLE).max(1e-6);
        let kept = (1.0 - strayed * strayed).max(0.0).powi(2);
        if kept > 0.0 {
            let worked_out = fold.joints(own_offset, aim.line, aim.fold);
            for i in 0..3 {
                joints[i] += turn * (own[i] - hip - worked_out[i]) * kept;
            }
        }
        joints.to_vec()
    } else {
        let carried: Vec<Vec3> = own.iter().map(|joint| turn * (*joint - hip)).collect();
        let mut joints = reach(&carried, offset, aim.toward, bend, ik.limit);
        if ik.planted {
            share_gap(&mut joints, offset);
        }
        joints
    };

    // Each bone in order, from the top, reading where the next one has landed. Turning the
    // first to face the bend leaves the rest only folding in that plane, as a knee does.
    for (i, id) in chain.iter().enumerate() {
        let bone = &scene.bones[*id];
        let next = chain.get(i + 1).map_or_else(|| limb_end(scene, tip, ik.end), |next| scene.bones[*next].head());
        let face = if i == 0 { turn } else { Quat::IDENTITY };
        let (from, to) = (face * (next - bone.head()), joints[i + 1] - joints[i]);
        let point = from.try_normalize().zip(to.try_normalize()).map_or(Quat::IDENTITY, |(from, to)| Quat::from_rotation_arc(from, to));
        let wanted = Xf::new((point * face * bone.frame.rot).normalize(), hip + joints[i]);
        put(scene, *id, wanted, placement);
    }
    let end = (hip + joints[last]).lerp(target.pos, loose);
    let bone = &scene.bones[tip];
    let rot = if ik.takes_rotation() { target.rot } else { bone.frame.rot };
    let head = if ik.end == IkEnd::Joint { end } else { end - rot * bone.tail_local };
    put(scene, tip, Xf::new(rot, head), placement);
}

/// Puts a bone at a place in the world, right on its joint when it's as good as there.
fn put(scene: &mut Scene, bone: BoneId, wanted: Xf, placement: Option<&Placement>) {
    let b = &mut scene.bones[bone];
    b.solved = b.base.inverse() * wanted;
    if b.solved.pos.length() < ON_ITS_JOINT {
        b.solved.pos = Vec3::ZERO;
    }
    place_again(scene, placement);
}

/// How far a one-bone limb leans with its end `offset` from its top, and how much of that
/// counts. It's blended in over the last stretch of reach, so nothing jumps at full stretch.
fn lean_of(ik: &Ik, length: f32, offset: Vec3) -> (f32, f32) {
    let lean = (length * length - offset.length_squared()).max(0.0).sqrt() * ik.lean;
    (lean, ((length - offset.length()) / length * 4.0).clamp(0.0, 1.0))
}

/// How far a leaning limb turns on its own length, so the side it bends to faces away from
/// the middle of the body. In radians, and none with a pole, which says where it faces.
fn opening(bone: &Bone, ik: &Ik, along: Vec3, bend: Vec3, (lean, counts): (f32, f32)) -> f32 {
    let joint = match bone.link {
        BoneLink::Joint { c0, .. } => c0,
        BoneLink::Skinned { local, .. } => local,
        BoneLink::Free { .. } => return 0.0,
    };
    if !ik.smooth || ik.pole.is_some() {
        return 0.0;
    }
    let length = bone.tail_local.length();
    let from_middle = bone.joint_base.rot * (joint.rot.inverse() * joint.pos);
    // A limb hanging from the middle has no outside to open to.
    let side = (from_middle.dot(along.cross(square_to(bend, along))) / (length * 0.2)).clamp(-1.0, 1.0);
    OPENS.to_radians() * side * counts * lean / lean.hypot(length)
}

/// The turn that swings `from` onto `to` without turning the limb on its own length. A joint
/// at a limb's corner has `from` run across the limb, and just taking the shortest way there
/// turns a leg in as it goes back and out as it goes forward.
fn swing(from: Vec3, to: Vec3, along: Vec3) -> Quat {
    let turn = Quat::from_rotation_arc(from, to);
    let (spun, rest) = (turn.xyz().dot(along), turn.w * to.dot(along) + to.cross(turn.xyz()).dot(along));
    // With the limb pointing the other way, such as an arm held up high, there's no telling
    // which way round it went. So this fades out from level to there.
    let left = (1.0 + to.dot(along) / from.dot(along).max(1e-4)).clamp(0.0, 1.0);
    let counts = left * left * (3.0 - 2.0 * left);
    if counts <= 0.0 || rest <= 1e-6 {
        return turn;
    }
    (Quat::from_axis_angle(to, -2.0 * (spun / rest).atan() * counts) * turn).normalize()
}

/// An R6 limb is one solid bone with nothing to bend. Out of reach, it points at the
/// target, and a locked one comes out of its joint sooner than let its end go. Closer than
/// its length, it slides into the body so its end stays on the
/// target, which `Transform` allows, and its middle goes the way a knee or elbow would
/// stick out. Its end is held on the target, so that means aiming it the other way.
/// Only moves across the limb swing it. A joint usually sits off to one side of the
/// limb, so aiming from the joint would tip the limb sideways as its end came up.
/// A pole or twist turns the limb on its own length, which is why it's placed by its
/// far end: the joint is what has to give way, so the limb stays in its place.
fn plant_one_bone(scene: &mut Scene, tip: BoneId, ik: &Ik, planted: Xf, loose: f32, over_ik: bool) {
    let aim_at = ik.pole.map(|pole| scene.bones[pole].head());
    let apart = let_go(scene, tip) > 0.0;
    let bone = &scene.bones[tip];
    let target = planted.pos;
    // An unparented limb still points at the joint it has let go of.
    let head = if apart && ik.top.is_none() { bone.joint_base.pos } else { bone.head() };
    // A lock tips the limb from the way it was planted, so a body leaning over leaves the
    // sole flat. Holding IK still, the limb goes on tipping as that IK has it.
    let from_planted = ik.takes_rotation() && !over_ik;
    let turned = if from_planted { planted.rot } else { bone.frame.rot };
    let rest_bend = if from_planted { planted.rot } else { bone.base.rot } * ik.bend;
    let end = head + turned * bone.tail_local;
    let Some(keyed) = (end - head).try_normalize() else {
        return;
    };
    let (length, offset) = (head.distance(end), target - head);
    let spare = length - offset.length();
    let along = turned * long_axis(bone.tail_local);
    let wanted = aim_at.map_or(rest_bend, |pole| pole - head);
    let (lean, counts) = lean_of(ik, length, offset);
    let opens = opening(bone, ik, along, rest_bend, (lean, counts));
    let bend = Quat::from_axis_angle(along, ik.twist.to_radians() + opens) * square_to(wanted, along);
    let across = (target - end) - along * (target - end).dot(along);
    let close = (end - head) + across - bend * lean;
    let aim = offset.lerp(close, counts).try_normalize().unwrap_or(keyed);
    let face = carry(along, square_to(rest_bend, along), along, bend);
    let swung = if ik.smooth { swing(keyed, aim, along) } else { Quat::from_rotation_arc(keyed, aim) };
    let mut rot = (swung * face * turned).normalize();
    if over_ik && ik.takes_rotation() {
        let points = |rot: Quat| (rot * bone.tail_local).normalize();
        rot = (Quat::from_rotation_arc(points(planted.rot), points(rot)) * planted.rot).normalize();
    }
    let far_end = if spare > 0.0 { target } else { (head + aim * length).lerp(target, loose) };
    let solved = bone.base.inverse() * Xf::new(rot, far_end - rot * bone.tail_local);
    scene.bones[tip].solved = solved;
}

/// The bone's own axis nearest the way it points.
pub(crate) fn long_axis(tail_local: Vec3) -> Vec3 {
    let size = tail_local.abs();
    if size.y >= size.x && size.y >= size.z {
        Vec3::Y * tail_local.y.signum()
    } else if size.x >= size.z {
        Vec3::X * tail_local.x.signum()
    } else {
        Vec3::Z * tail_local.z.signum()
    }
}

/// The part of `aim` at a right angle to `axis`, as a unit direction.
fn square_to(aim: Vec3, axis: Vec3) -> Vec3 {
    (aim - axis * aim.dot(axis)).try_normalize().unwrap_or_else(|| axis.any_orthonormal_vector())
}

/// The turn that carries one line, and the way it bends, onto another. Each bend has
/// to be a unit direction square to its line.
fn carry(from: Vec3, from_bend: Vec3, to: Vec3, to_bend: Vec3) -> Quat {
    let frame = |line: Vec3, bend: Vec3| Quat::from_mat3(&Mat3::from_cols(line, bend, line.cross(bend)));
    frame(to, to_bend) * frame(from, from_bend).inverse()
}

/// Where each point of a chain should end up, for chains of any length.
fn reach(joints: &[Vec3], target: Vec3, toward: Vec3, bend: Vec3, limit: Option<f32>) -> Vec<Vec3> {
    match joints {
        [root, end] => vec![*root, *root + toward * root.distance(*end)],
        [root, middle, end] => two_bones(*root, root.distance(*middle), middle.distance(*end), target, toward, bend, limit),
        _ => fabrik(joints, target, toward, bend, limit),
    }
}

/// The closest the end of two bones comes to their start, with a limit on the fold.
fn closest(upper: f32, lower: f32, limit: Option<f32>) -> f32 {
    let folded = limit.map_or(0.0, |fold| {
        let inside = (180.0 - fold).clamp(0.0, 180.0).to_radians();
        (upper * upper + lower * lower - 2.0 * upper * lower * inside.cos()).max(0.0).sqrt()
    });
    (upper - lower).abs().max(1e-4).max(folded)
}

/// The exact answer for two bones, from the law of cosines. Limbs are nearly always
/// this, and unlike the general solver it can't drift between frames. A limit on the
/// fold is a limit on how close the end can come to the root.
fn two_bones(root: Vec3, upper: f32, lower: f32, target: Vec3, toward: Vec3, bend: Vec3, limit: Option<f32>) -> Vec<Vec3> {
    let shortest = closest(upper, lower, limit);
    let distance = root.distance(target).clamp(shortest, (upper + lower).max(shortest));
    let cos = ((upper * upper + distance * distance - lower * lower) / (2.0 * upper * distance).max(1e-6)).clamp(-1.0, 1.0);
    let sin = (1.0 - cos * cos).sqrt();
    vec![root, root + toward * (upper * cos) + bend * (upper * sin), root + toward * distance]
}

/// Keeps a joint folded forward, and by no more than the limit, in radians.
fn within_limit(before: Vec3, after: Vec3, hinge: Vec3, limit: f32) -> Vec3 {
    let folded = before.cross(after).dot(hinge).atan2(before.dot(after));
    if (0.0..=limit).contains(&folded) {
        return after;
    }
    Quat::from_axis_angle(hinge, folded.clamp(0.0, limit)) * before
}

fn fabrik(joints: &[Vec3], target: Vec3, toward: Vec3, bend: Vec3, limit: Option<f32>) -> Vec<Vec3> {
    let lengths: Vec<f32> = joints.windows(2).map(|w| w[0].distance(w[1])).collect();
    let total: f32 = lengths.iter().sum();
    let last = joints.len() - 1;
    let root = joints[0];
    // Already there, which is what lets a switch to IK leave a long chain alone.
    if joints[last].distance(target) < FABRIK_TOLERANCE {
        return joints.to_vec();
    }
    // At full stretch there's only one answer, and solving for it would bend the
    // chain a little. Going straight there means a straight chain stays straight.
    if root.distance(target) >= total - FABRIK_TOLERANCE {
        let mut along = 0.0;
        let mut points = vec![root];
        for length in lengths {
            along += length;
            points.push(root + toward * along);
        }
        return points;
    }
    let hinge = bend.cross(toward);
    let limit = limit.map(f32::to_radians);
    // Leaning eases in with how far there is to go, so a target just leaving the end
    // of the chain doesn't make it jump.
    let lean = total * CHAIN_LEAN * (joints[last].distance(target) / total * 4.0).min(1.0);
    let mut points = joints.to_vec();
    for (i, point) in points.iter_mut().enumerate() {
        *point += bend * lean * (PI * i as f32 / last as f32).sin();
    }
    for _ in 0..FABRIK_PASSES {
        points[last] = target;
        for i in (0..last).rev() {
            let dir = (points[i] - points[i + 1]).try_normalize().unwrap_or(bend);
            points[i] = points[i + 1] + dir * lengths[i];
        }
        points[0] = root;
        let mut before = None;
        for i in 0..last {
            let mut dir = (points[i + 1] - points[i]).try_normalize().unwrap_or(bend);
            if let (Some(before), Some(limit)) = (before, limit) {
                dir = within_limit(before, dir, hinge, limit);
            }
            points[i + 1] = points[i] + dir * lengths[i];
            before = Some(dir);
        }
        if points[last].distance(target) < FABRIK_TOLERANCE {
            break;
        }
    }
    points
}
