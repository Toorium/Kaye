//! How a Ragdoll falls, on the Rapier physics library. Like the rig logic, this has no
//! interface code. `dynamics.rs` plays it through an animation and keeps what it comes to.
//!
//! Every Ragdoll in the scene falls in one world, so they land on each other too. Each bone
//! they cover is a solid body there, which follows its keys until it's let loose. Whatever
//! else is solid goes where its keys take it and never gives way: the rest of the rig, other
//! rigs, shapes and the floor.
//!
//! How far a joint gives goes by what it is, see `Give`. A joint that's let loose from past
//! that isn't yanked back: it can stay where it was, and only ever turn back toward normal.
//! Limbs never leave their sockets, since only the turns are taken from the physics.

use std::collections::BTreeSet;
use std::f32::consts::PI;

use glam::{Quat, Vec3};
use rapier3d::math::{Pose, Rotation, Vector};
use rapier3d::prelude::{
    ActiveHooks, ColliderBuilder, ColliderHandle, ContactModificationContext, GenericJointBuilder, ImpulseJointHandle, JointAxesMask, JointAxis, MotorModel, PairFilterContext, PhysicsHooks,
    PhysicsWorld, RigidBodyBuilder, RigidBodyHandle, RigidBodyType, SharedShape, SolverFlags,
};

use crate::dynamics::{self, lerp};
use crate::math::Xf;
use crate::modifiers::{self, Collides, DEFAULT_GRAVITY, ModifierKind, RAGDOLL_KIND};
use crate::scene::{BoneId, BoneKind, BoneLink, BuiltShape, Drive, MeshFit, Part, PartId, PartShape, RestPose, RigId, Scene};

/// The fewest physics steps in a second. Smaller ones make for firmer joints and landings.
const STEPS_A_SECOND: f32 = 240.0;
/// Roughly how many studs a character's meter is, which is what Rapier's margins go by.
const STUDS_A_METER: f32 = 2.5;
/// How much joints resist turning with no Stiffness, per second. It's what brings a hanging
/// arm to rest.
const LIMP: f32 = 1.5;
/// How much more they resist for each second since they were let loose, and the most it comes
/// to. It's what stops a last limb rocking for ages.
const SETTLES: f32 = 2.0;
const SETTLED: f32 = 6.0;
/// How hard a joint is held to its keys at full Stiffness, per radian and second squared.
const STIFFEST: f32 = 100_000.0;
/// The same at hardly any. In between it goes up by a share at a time, so the middle of the
/// slider is a body that sags.
const SOFTEST: f32 = 20.0;
/// How much a body resists turning and moving through the air, per second.
const SPIN_DAMPING: f32 = 0.6;
const SPEED_DAMPING: f32 = 0.05;
const FRICTION: f32 = 0.35;
/// How much a body rubs against its own limbs, which lie flat against it in any pose.
const OWN_FRICTION: f32 = 0.1;
/// How deep a limb in the rest of its own body counts as being, which is what sets how fast
/// it's pushed out. Keys often have an arm in a torso, and it shouldn't jump out of there.
const OWN_DEEPEST: f32 = 0.1;
/// How far ahead, in studs, a fast limb is stopped by what it's about to hit.
const SEES_AHEAD: f32 = 0.6;
/// How fast a joint let loose from past where it stops is brought back, in radians a second.
/// With no gravity it stays as it is.
const COMES_BACK: f32 = 2.0;
/// How far an R6 arm goes into the head. It turns about its inner side, so its square shoulder
/// can't get past the head on the way down from overhead without that.
const PAST_THE_HEAD: f32 = 0.5;
/// How slow everything has to get for a body to lie still, in studs and radians a second,
/// and for how long.
const STILL_SPEED: f32 = 0.2;
const STILL_SPIN: f32 = 0.25;
const STILL_FOR: f32 = 0.25;
/// Limbs built further into each other than this share of the thinner one never touch.
const BUILT_INTO: f32 = 0.15;
/// How fast a body that was only standing there tips over backward, at five studs up. Left to
/// itself it would balance on its feet for a while.
const TIP: f32 = 3.0;
/// How much of a push reaches everything alike. The rest goes to what's near the bone it's on.
const PUSH_ALL: f32 = 0.35;

fn vector(v: Vec3) -> Vector {
    Vector::from_array(v.to_array())
}

fn rotation(q: Quat) -> Rotation {
    Rotation::from_array(q.to_array())
}

fn pose(at: Xf) -> Pose {
    Pose::from_parts(vector(at.pos), rotation(at.rot))
}

fn frame(at: &Pose) -> Xf {
    Xf::new(Quat::from_array(at.rotation.to_array()).normalize(), Vec3::from_array(at.translation.to_array()))
}

fn joint_of(scene: &Scene, bone: BoneId) -> Joint {
    let b = &scene.bones[bone];
    let part_name = if let BoneLink::Joint { part1, .. } = b.link { scene.parts[part1].name.as_str() } else { "" };
    joint_named(&b.name).or_else(|| joint_named(part_name)).unwrap_or(Joint::Other)
}

/// Whether a limb has nothing further out on it, as an R6 arm or leg doesn't.
fn in_one_piece(scene: &Scene, bone: BoneId) -> bool {
    !scene.bones[bone].children.iter().any(|c| !scene.bones[*c].removed)
}

/// How far a joint turns before it stops, in what it hangs from's space.
#[derive(Clone, Debug)]
enum Give {
    /// Knees and elbows, which fold one way about an axis, and not at all past straight.
    Hinge { axis: Vec3, most: f32 },
    /// Anything else. The limb stays within an angle of each direction, and turns about its
    /// own length by up to `twist` each way.
    Ball { cones: Vec<(Vec3, f32)>, twist: f32 },
}

/// What a joint is, going by its name and then its part's.
#[derive(Clone, Copy, PartialEq)]
enum Joint {
    Neck,
    Waist,
    Shoulder,
    Elbow,
    Wrist,
    Hip,
    Knee,
    Ankle,
    Other,
}

fn joint_named(name: &str) -> Option<Joint> {
    let name = name.to_lowercase().replace([' ', '_', '-', '.'], "");
    let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
    // The lower half of a limb comes before the whole of it, since "lowerarm" has "arm" in it.
    if has(&["elbow", "lowerarm", "forearm"]) {
        Some(Joint::Elbow)
    } else if has(&["knee", "lowerleg", "shin", "calf"]) {
        Some(Joint::Knee)
    } else if has(&["wrist", "hand"]) {
        Some(Joint::Wrist)
    } else if has(&["ankle", "foot"]) {
        Some(Joint::Ankle)
    } else if has(&["shoulder", "arm"]) {
        Some(Joint::Shoulder)
    } else if has(&["hip", "leg", "thigh"]) {
        Some(Joint::Hip)
    } else if has(&["neck", "head"]) {
        Some(Joint::Neck)
    } else if has(&["waist", "spine", "chest", "uppertorso"]) {
        Some(Joint::Waist)
    } else {
        None
    }
}

/// The turn that takes the X axis to a direction.
fn from_x(way: Vec3) -> Quat {
    Quat::from_rotation_arc(Vec3::X, way.normalize_or(Vec3::X))
}

/// How a bone's joint gives, with where its limb points at rest, both in the space of what
/// it hangs from. `hangs_from` is how that's turned at rest.
fn give(scene: &Scene, rest: &RestPose, bone: BoneId, hangs_from: Quat) -> (Give, Vec3) {
    let b = &scene.bones[bone];
    let rig = &scene.rigs[b.rig];
    let standing_on = rig.parts.iter().find(|p| scene.parts[**p].drive == Drive::Root);
    let faces = standing_on.map_or(Quat::IDENTITY, |p| rest.parts[*p].rot);
    let (forward, up, right) = (faces * Vec3::NEG_Z, faces * Vec3::Y, faces * Vec3::X);
    // Along the limb itself, and not toward its far corner, which is where an R6 bone is drawn to.
    let own = rest.bones[bone].rot;
    let toward = own * b.tail_local;
    let along = match b.link {
        BoneLink::Joint { part1, .. } => {
            let sides = [Vec3::X, Vec3::Y, Vec3::Z].map(|axis| rest.parts[part1].rot * axis);
            let nearest = sides.into_iter().max_by(|a, b| a.dot(toward).abs().total_cmp(&b.dot(toward).abs())).unwrap_or(Vec3::Y);
            nearest * nearest.dot(toward).signum()
        }
        _ => toward.normalize_or(Vec3::Y),
    };
    // Which side of the body it's on.
    let middle = match (b.link, b.parent) {
        (BoneLink::Joint { part0, .. }, _) => rest.parts[part0].pos,
        (_, Some(parent)) => rest.bones[parent].pos,
        _ => rest.bones[bone].pos,
    };
    let aside = (rest.bones[bone].pos - middle).dot(right);
    let named = b.name.to_lowercase();
    let out = match (aside.abs() > 0.05, named.contains("left"), named.contains("right")) {
        (true, ..) => right * aside.signum(),
        (_, true, _) => -right,
        (_, _, true) => right,
        _ => Vec3::ZERO,
    };
    let degrees = f32::to_radians;
    let folds = |way: Vec3| Give::Hinge { axis: along.cross(way).try_normalize().unwrap_or(right), most: degrees(145.0) };
    // A whole arm or leg in one piece is flush with the body, so it can't go in at all.
    let whole_limb = in_one_piece(scene, bone);
    let mut cones = Vec::new();
    let joint = joint_of(scene, bone);
    let twist = match joint {
        Joint::Elbow | Joint::Knee => {
            let give = if joint == Joint::Elbow { folds(forward) } else { folds(-forward) };
            let Give::Hinge { axis, most } = give else { unreachable!("folds makes hinges") };
            return (Give::Hinge { axis: hangs_from.conjugate() * axis, most }, hangs_from.conjugate() * along);
        }
        Joint::Shoulder => {
            cones.push((out * 0.65 - up * 0.25 + forward * 0.72, degrees(95.0)));
            if whole_limb {
                cones.push((out, degrees(90.0)));
            }
            // Turned about its length, a square arm can't lie flat against the body.
            if whole_limb { 10.0 } else { 35.0 }
        }
        Joint::Hip => {
            // With no knee to fold, a leg that goes far forward props the body up off the floor.
            let ahead = if whole_limb { 0.0 } else { 0.6 };
            cones.push((out * 0.2 - up * 0.75 + forward * ahead, degrees(70.0)));
            cones.push((out, degrees(if whole_limb { 95.0 } else { 105.0 })));
            35.0
        }
        Joint::Neck => {
            cones.push((along + forward * 0.15, degrees(45.0)));
            60.0
        }
        Joint::Waist => {
            cones.push((along + forward * 0.2, degrees(35.0)));
            35.0
        }
        Joint::Wrist => {
            cones.push((along, degrees(50.0)));
            20.0
        }
        Joint::Ankle => {
            cones.push((along, degrees(35.0)));
            15.0
        }
        Joint::Other => {
            cones.push((along, degrees(60.0)));
            45.0
        }
    };
    let cones = cones.into_iter().filter(|(way, _)| *way != Vec3::ZERO).map(|(way, angle)| (hangs_from.conjugate() * way.normalize(), angle)).collect();
    (Give::Ball { cones, twist: degrees(twist) }, hangs_from.conjugate() * along)
}

/// A part's shape in its own space, with rounded edges when it's a limb, which roll and slide
/// where sharp ones catch.
fn part_shape(part: &Part, limb: bool) -> (SharedShape, Xf, Vec3) {
    let (offset, size) = part.drawn_box();
    let half = (size * 0.5).max(Vec3::splat(0.025));
    let shape = match part.mesh_fit {
        MeshFit::Built { shape, .. } => shape,
        _ if part.mesh_asset.is_some() => BuiltShape::Block,
        _ => match part.shape {
            PartShape::Block => BuiltShape::Block,
            PartShape::Ball => BuiltShape::Sphere,
            PartShape::Cylinder => BuiltShape::Cylinder,
            PartShape::Wedge => BuiltShape::Wedge,
            PartShape::CornerWedge => BuiltShape::CornerWedge,
        },
    };
    let at = Xf::new(Quat::IDENTITY, offset);
    let hull = |corners: &[[f32; 3]]| {
        let points: Vec<Vector> = corners.iter().map(|c| vector(Vec3::from_array(*c) * half)).collect();
        SharedShape::convex_hull(&points)
    };
    let boxed = |round: f32| {
        let round = if limb { half.min_element() * round } else { 0.0 };
        let inner = half - Vec3::splat(round);
        if round > 0.0 { SharedShape::round_cuboid(inner.x, inner.y, inner.z, round) } else { SharedShape::cuboid(half.x, half.y, half.z) }
    };
    let base = [[-1.0, -1.0, -1.0], [1.0, -1.0, -1.0], [1.0, -1.0, 1.0], [-1.0, -1.0, 1.0]];
    match shape {
        BuiltShape::Sphere => (SharedShape::ball(half.min_element()), at, half),
        // Roblox lies a cylinder along X, and Rapier stands it up.
        BuiltShape::Cylinder => (SharedShape::cylinder(half.x, half.y.min(half.z)), at * Xf::new(Quat::from_rotation_z(-PI / 2.0), Vec3::ZERO), half),
        BuiltShape::Wedge => (hull(&[&base[..], &[[1.0, 1.0, 1.0], [-1.0, 1.0, 1.0]]].concat()).unwrap_or_else(|| boxed(0.0)), at, half),
        BuiltShape::CornerWedge => (hull(&[&base[..], &[[1.0, 1.0, -1.0]]].concat()).unwrap_or_else(|| boxed(0.0)), at, half),
        BuiltShape::Head => (boxed(0.5), at, half),
        BuiltShape::Block => (boxed(0.12), at, half),
    }
}

/// What a bone's limb is made of, in the bone's space, with half its size.
fn limb_shape(scene: &Scene, bone: BoneId) -> (SharedShape, Xf, Vec3) {
    let b = &scene.bones[bone];
    if let BoneLink::Joint { part1, c1, .. } = b.link {
        let (shape, at, half) = part_shape(&scene.parts[part1], true);
        return (shape, c1.inverse() * at, half);
    }
    // Skin has no part of its own, so this goes by how long the bone is.
    let reach = b.tail_local.length().max(0.2);
    let thick = (reach * 0.15).max(0.05);
    let half = Vec3::new(thick, reach * 0.5, thick);
    let round = thick * 0.5;
    let along = Quat::from_rotation_arc(Vec3::Y, b.tail_local.normalize_or(Vec3::Y));
    (SharedShape::round_cuboid(half.x - round, half.y - round, half.z - round, round), Xf::new(along, b.tail_local * 0.5), half)
}

/// Whose a collider is, for what touches what.
#[derive(Clone, Copy)]
struct Whose {
    /// None for the floor.
    rig: Option<RigId>,
    fall: Option<usize>,
}

/// Decides what touches what. Rapier asks for each pair that comes near.
struct Touching {
    whose: Vec<Whose>,
    settings: Vec<modifiers::Ragdoll>,
    /// Joined to each other, or built into each other.
    apart: BTreeSet<(usize, usize)>,
    /// The ones that only touch once they're `PAST_THE_HEAD` into each other.
    passing: BTreeSet<(usize, usize)>,
}

impl Touching {
    fn wants(&self, fall: Option<usize>, rig: RigId) -> bool {
        fall.is_some_and(|fall| match self.settings[fall].collides {
            Collides::Everything => true,
            Collides::Floor => false,
            Collides::Chosen => self.settings[fall].objects.contains(&Some(rig)),
        })
    }

    fn touch(&self, a: usize, b: usize) -> bool {
        let (one, two) = (self.whose[a], self.whose[b]);
        let (Some(rig), Some(other)) = (one.rig, two.rig) else {
            return true;
        };
        if rig == other {
            return !self.apart.contains(&(a.min(b), a.max(b)));
        }
        self.wants(one.fall, other) || self.wants(two.fall, rig)
    }

    fn own(&self, a: usize, b: usize) -> bool {
        self.whose[a].rig.is_some() && self.whose[a].rig == self.whose[b].rig
    }
}

impl PhysicsHooks for Touching {
    fn filter_contact_pair(&self, pair: &PairFilterContext) -> Option<SolverFlags> {
        let of = |handle: ColliderHandle| pair.colliders[handle].user_data as usize;
        self.touch(of(pair.collider1), of(pair.collider2)).then_some(SolverFlags::COMPUTE_RIGID_IMPULSES)
    }

    fn modify_solver_contacts(&self, context: &mut ContactModificationContext) {
        let of = |handle: ColliderHandle| context.colliders[handle].user_data as usize;
        let (a, b) = (of(context.collider1), of(context.collider2));
        let passing = self.passing.contains(&(a.min(b), a.max(b)));
        if self.own(a, b) {
            if let Some(contact) = context.rigid_mut() {
                *contact.friction = OWN_FRICTION;
                for point in contact.solver_contacts.iter_mut() {
                    point.dist = (point.dist + if passing { PAST_THE_HEAD } else { 0.0 }).max(-OWN_DEEPEST);
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Link {
    /// Nothing holds it up, as for the top of a whole body falling.
    Free,
    /// Its joint stays where the keys put it, on a body of its own that nothing touches.
    Held(RigidBodyHandle),
    Body(usize),
}

/// One end of how far a joint turns, as Rapier has it.
struct Stop {
    joint: ImpulseJointHandle,
    /// Within an angle of a direction, and not between two angles about an axis.
    cone: bool,
    /// The joint's own axes, in what it hangs from and in the limb.
    one: Quat,
    two: Quat,
    meant: [f32; 2],
    /// What it's allowed for now, which is more when it was let loose from past that.
    now: [f32; 2],
}

impl Stop {
    fn angle(&self, turned: Quat) -> f32 {
        let off = self.one.conjugate() * turned * self.two;
        if self.cone {
            return (off * Vec3::X).angle_between(Vec3::X);
        }
        let angle = 2.0 * off.x.atan2(off.w);
        if angle > PI { angle - 2.0 * PI } else if angle < -PI { angle + 2.0 * PI } else { angle }
    }

    fn is_wide(&self) -> bool {
        self.now != self.meant
    }

    fn axis(&self) -> JointAxis {
        if self.cone { JointAxis::AngY } else { JointAxis::AngX }
    }
}

struct Body {
    bone: BoneId,
    fall: usize,
    link: Link,
    handle: RigidBodyHandle,
    /// Where its base sits on what it hangs from, which doesn't change.
    hung: Xf,
    give: Give,
    /// Where the limb points at rest, in its own space.
    along: Vec3,
    /// Where its joint sits on what it hangs from, while it's loose.
    anchor: Vec3,
    stops: Vec<Stop>,
    joints: Vec<ImpulseJointHandle>,
    /// The one that holds it to its keys, or only slows it when it's limp.
    motor: Option<ImpulseJointHandle>,
    /// What the keys say, on the last frame and this one.
    was: Xf,
    keyed: Xf,
    base_was: Xf,
    base: Xf,
}

/// Something solid that only goes where the keys take it.
struct Scenery {
    source: Source,
    handle: RigidBodyHandle,
    was: Xf,
    now: Xf,
}

#[derive(Clone, Copy)]
enum Source {
    Part(PartId),
    Bone(BoneId),
}

impl Source {
    fn at(self, scene: &Scene) -> Xf {
        match self {
            Source::Part(part) => scene.parts[part].world,
            Source::Bone(bone) => scene.bones[bone].frame,
        }
    }
}

/// A limb that isn't falling itself, but hangs from something that is, such as the arms on a
/// torso that's falling by itself. It goes along as if it were stuck on.
struct Rider {
    bone: BoneId,
    on: usize,
    collider: ColliderHandle,
    /// Its shape, in the bone's space.
    shape: Xf,
}

struct Fall {
    owner: BoneId,
    settings: modifiers::Ragdoll,
    loose: bool,
    /// How long it's been loose, in seconds.
    time: f32,
}

/// Every Ragdoll in a scene, as it plays.
pub(crate) struct Ragdolls {
    world: PhysicsWorld,
    touching: Touching,
    falls: Vec<Fall>,
    /// Parents before children.
    bodies: Vec<Body>,
    scenery: Vec<Scenery>,
    riders: Vec<Rider>,
    steps: usize,
    dt: f32,
    started: bool,
}

/// Which Ragdoll covers which bones. A whole body takes in any limb, and a limb takes in any
/// bone below it.
fn covered(scene: &Scene) -> (Vec<Fall>, Vec<(BoneId, usize)>) {
    let mut wanted: Vec<(BoneId, modifiers::Ragdoll)> = scene
        .modifiers
        .iter()
        .filter_map(|m| match m.kind {
            ModifierKind::Ragdoll(settings) if !scene.bones[m.bone].removed => Some((m.bone, settings)),
            _ => None,
        })
        .collect();
    wanted.sort_by_key(|(bone, settings)| (!settings.affects_body, dynamics::depth(scene, *bone)));
    let (mut falls, mut bones) = (Vec::new(), Vec::new());
    let mut claimed: BTreeSet<BoneId> = BTreeSet::new();
    for (owner, settings) in wanted {
        let free: Vec<BoneId> = dynamics::ragdoll_bones(scene, owner, settings.affects_body).into_iter().filter(|b| claimed.insert(*b)).collect();
        if free.is_empty() {
            continue;
        }
        bones.extend(free.into_iter().map(|bone| (bone, falls.len())));
        falls.push(Fall { owner, settings, loose: false, time: 0.0 });
    }
    bones.sort_by_key(|(bone, _)| (dynamics::depth(scene, *bone), *bone));
    (falls, bones)
}

/// How hard a joint is held to its keys, and how much it resists turning, `time` seconds after
/// it was let loose.
fn firmness(stiffness: f32, time: f32) -> (f32, f32) {
    let holds = SOFTEST * ((STIFFEST / SOFTEST + 1.0).powf(stiffness.clamp(0.0, 1.0)) - 1.0);
    (holds, LIMP + (SETTLES * time).min(SETTLED) + 2.0 * holds.sqrt())
}

/// Whether a bone with no other above it hangs from a part of the body. The torso of a rig
/// built around one stays put, so what's joined to it hangs there.
fn hangs_from_solid(scene: &Scene, bone: BoneId) -> bool {
    matches!(scene.bones[bone].link, BoneLink::Joint { part0, .. } if !scene.parts[part0].is_helper() && scene.parts[part0].name != "HumanoidRootPart")
}

impl Ragdolls {
    /// None when nothing falls. `world` has every rig as the keys have it.
    pub(crate) fn new(scene: &Scene, dt: f32) -> Option<Ragdolls> {
        let (falls, bones) = covered(scene);
        if falls.is_empty() {
            return None;
        }
        let rest = scene.rest_pose();
        let steps = (dt * STEPS_A_SECOND).ceil().max(1.0) as usize;
        let mut world = PhysicsWorld::new();
        world.gravity = vector(Vec3::NEG_Y * DEFAULT_GRAVITY);
        world.integration_parameters.dt = dt / steps as f32;
        world.integration_parameters.length_unit = STUDS_A_METER;
        world.integration_parameters.num_solver_iterations = 8;
        let touching = Touching { whose: Vec::new(), settings: falls.iter().map(|f| f.settings).collect(), apart: BTreeSet::new(), passing: BTreeSet::new() };
        let mut all = Ragdolls { world, touching, falls, bodies: Vec::new(), scenery: Vec::new(), riders: Vec::new(), steps, dt, started: false };
        all.add_floor(scene.dynamics.floor);
        let mut limbs: Vec<(BoneId, ColliderHandle)> = Vec::new();
        for (bone, fall) in &bones {
            limbs.push((*bone, all.add_body(scene, &rest, *bone, *fall)));
        }
        all.add_scenery(scene, &mut limbs);
        all.keep_apart(scene, &rest, &limbs);
        Some(all)
    }

    fn whose(&mut self, rig: Option<RigId>, fall: Option<usize>) -> u128 {
        self.touching.whose.push(Whose { rig, fall });
        (self.touching.whose.len() - 1) as u128
    }

    fn collider(&mut self, shape: SharedShape, at: Xf, rig: Option<RigId>, fall: Option<usize>) -> ColliderBuilder {
        let id = self.whose(rig, fall);
        ColliderBuilder::new(shape).position(pose(at)).friction(FRICTION).user_data(id).active_hooks(ActiveHooks::FILTER_CONTACT_PAIRS | ActiveHooks::MODIFY_SOLVER_CONTACTS)
    }

    fn add_floor(&mut self, height: f32) {
        let floor = self.world.insert_body(RigidBodyBuilder::fixed().pose(pose(Xf::new(Quat::IDENTITY, Vec3::Y * height))));
        let ground = self.collider(SharedShape::halfspace(Vector::Y), Xf::IDENTITY, None, None);
        self.world.insert_collider(ground, Some(floor));
    }

    fn add_body(&mut self, scene: &Scene, rest: &RestPose, bone: BoneId, fall: usize) -> ColliderHandle {
        let b = &scene.bones[bone];
        let settings = self.falls[fall].settings;
        let above = b.parent.and_then(|parent| self.bodies.iter().position(|other| other.bone == parent));
        let link = match above {
            Some(parent) => Link::Body(parent),
            None if settings.affects_body && !hangs_from_solid(scene, bone) => Link::Free,
            None => Link::Held(self.world.insert_body(RigidBodyBuilder::kinematic_position_based().pose(pose(b.base)))),
        };
        // Held on its own, its base is already turned the way the bone is at rest.
        let own = rest.bones[bone];
        let from = match link {
            Link::Body(parent) => rest.bones[self.bodies[parent].bone],
            _ => own,
        };
        let hung = from.inverse() * own;
        let (give, along) = give(scene, rest, bone, from.rot);
        let builder = RigidBodyBuilder::kinematic_position_based()
            .pose(pose(b.frame))
            .linear_damping(SPEED_DAMPING)
            .angular_damping(SPIN_DAMPING)
            .gravity_scale(settings.gravity / DEFAULT_GRAVITY)
            .soft_ccd_prediction(SEES_AHEAD)
            .ccd_enabled(true);
        let mut solid = builder.build();
        let still = solid.activation_mut();
        (still.normalized_linear_threshold, still.angular_threshold, still.time_until_sleep) = (STILL_SPEED / STUDS_A_METER, STILL_SPIN, STILL_FOR);
        let handle = self.world.insert_body(solid);
        let (shape, at, half) = limb_shape(scene, bone);
        let volume = 8.0 * half.x * half.y * half.z;
        let limb = self.collider(shape, at, Some(b.rig), Some(fall)).mass(volume.clamp(0.2, 20.0));
        let limb = self.world.insert_collider(limb, Some(handle));
        self.bodies.push(Body {
            bone,
            fall,
            link,
            handle,
            hung,
            give,
            along: hung.rot.conjugate() * along,
            anchor: hung.pos,
            stops: Vec::new(),
            joints: Vec::new(),
            motor: None,
            was: b.frame,
            keyed: b.frame,
            base_was: b.base,
            base: b.base,
        });
        limb
    }

    fn add_scenery(&mut self, scene: &Scene, limbs: &mut Vec<(BoneId, ColliderHandle)>) {
        let falling: BTreeSet<RigId> = self.bodies.iter().map(|b| scene.bones[b.bone].rig).collect();
        for rig in (0..scene.rigs.len()).filter(|r| !scene.rigs[*r].removed) {
            // Cameras have a part to them in Roblox, and nothing to bump into.
            if scene.rigs[rig].bones.iter().any(|b| scene.bones[*b].kind == BoneKind::Camera || scene.bones[*b].kind.is_lighting()) {
                continue;
            }
            if falling.contains(&rig) {
                // Only its limbs, since hair or a hat would be in the way of its own arms.
                for bone in scene.joints(rig) {
                    if self.bodies.iter().any(|b| b.bone == bone) {
                        continue;
                    }
                    let (shape, at, _) = limb_shape(scene, bone);
                    let mut above = scene.bones[bone].parent;
                    while above.is_some_and(|a| !self.bodies.iter().any(|b| b.bone == a)) {
                        above = above.and_then(|a| scene.bones[a].parent);
                    }
                    let Some(on) = self.bodies.iter().position(|b| Some(b.bone) == above) else {
                        limbs.push((bone, self.add_solid(scene, Source::Bone(bone), shape, at, rig)));
                        continue;
                    };
                    let (handle, fall) = (self.bodies[on].handle, self.bodies[on].fall);
                    let rides = self.collider(shape, at, Some(rig), Some(fall)).density(1.0);
                    let collider = self.world.insert_collider(rides, Some(handle));
                    self.riders.push(Rider { bone, on, collider, shape: at });
                    limbs.push((bone, collider));
                }
                continue;
            }
            if !(0..self.falls.len()).any(|fall| self.touching.wants(Some(fall), rig)) {
                continue;
            }
            for part in scene.rigs[rig].parts.iter().copied().filter(|p| !scene.parts[*p].is_helper() && !scene.part_is_removed(*p)) {
                let (shape, at, _) = part_shape(&scene.parts[part], false);
                self.add_solid(scene, Source::Part(part), shape, at, rig);
            }
        }
    }

    fn add_solid(&mut self, scene: &Scene, source: Source, shape: SharedShape, at: Xf, rig: RigId) -> ColliderHandle {
        let now = source.at(scene);
        let handle = self.world.insert_body(RigidBodyBuilder::kinematic_position_based().pose(pose(now)));
        let solid = self.collider(shape, at, Some(rig), None);
        self.scenery.push(Scenery { source, handle, was: now, now });
        self.world.insert_collider(solid, Some(handle))
    }

    /// Limbs joined to each other never touch, and neither do ones that are built into each
    /// other, such as an upper arm and a jacket's worth of torso.
    fn keep_apart(&mut self, scene: &Scene, rest: &RestPose, limbs: &[(BoneId, ColliderHandle)]) {
        for (index, (a, one)) in limbs.iter().enumerate() {
            for (b, two) in &limbs[index + 1..] {
                if scene.bones[*a].rig != scene.bones[*b].rig {
                    continue;
                }
                let joined = scene.bones[*a].parent == Some(*b) || scene.bones[*b].parent == Some(*a);
                let into = || {
                    let ((shape, at, half), (other, other_at, other_half)) = (limb_shape(scene, *a), limb_shape(scene, *b));
                    let (at, other_at) = (pose(rest.bones[*a] * at), pose(rest.bones[*b] * other_at));
                    let touch = rapier3d::parry::query::contact(&at, &*shape, &other_at, &*other, 0.0);
                    let thin = 2.0 * half.min_element().min(other_half.min_element());
                    touch.ok().flatten().is_some_and(|contact| -contact.dist > thin * BUILT_INTO)
                };
                let (one, two) = (self.world.colliders[*one].user_data as usize, self.world.colliders[*two].user_data as usize);
                let pair = (one.min(two), one.max(two));
                let whole_arm = |bone: BoneId| joint_of(scene, bone) == Joint::Shoulder && in_one_piece(scene, bone);
                let head = |bone: BoneId| joint_of(scene, bone) == Joint::Neck;
                if joined || into() {
                    self.touching.apart.insert(pair);
                } else if whole_arm(*a) && head(*b) || whole_arm(*b) && head(*a) {
                    self.touching.passing.insert(pair);
                }
            }
        }
    }

    fn at(&self, index: usize) -> Xf {
        frame(self.world.bodies[self.bodies[index].handle].position())
    }

    /// What a body's joint is on right now: the limb above it, or where its base is held.
    fn joined_to(&self, index: usize) -> Option<(RigidBodyHandle, Xf)> {
        match self.bodies[index].link {
            Link::Free => None,
            Link::Held(on) => Some((on, self.bodies[index].base)),
            Link::Body(parent) => Some((self.bodies[parent].handle, self.at(parent))),
        }
    }

    /// How the keys turn a body from what it hangs from.
    fn keyed_turn(&self, index: usize) -> Quat {
        let body = &self.bodies[index];
        let from = match body.link {
            Link::Body(parent) => self.bodies[parent].keyed.rot,
            _ => body.base.rot,
        };
        (from.conjugate() * body.keyed.rot).normalize()
    }

    /// The bones a Ragdoll sets loose, with the bone whose influence says how much.
    pub(crate) fn effects(&self) -> impl Iterator<Item = (BoneId, BoneId)> + '_ {
        self.bodies.iter().map(|b| (b.bone, self.falls[b.fall].owner))
    }

    /// Plays on to the next frame, with `scene` as the keys have it there, and returns the pose
    /// of each of `effects`.
    pub(crate) fn step(&mut self, scene: &Scene) -> Vec<Xf> {
        self.follow(scene);
        if self.started {
            for step in 1..=self.steps {
                self.move_along(step as f32 / self.steps as f32);
                self.world.step_with_events(&self.touching, &());
            }
            self.ease_back();
        }
        for fall in 0..self.falls.len() {
            let owner = self.falls[fall].owner;
            let awake = dynamics::strength(scene, owner, RAGDOLL_KIND) > 0.0;
            if awake != self.falls[fall].loose {
                (self.falls[fall].loose, self.falls[fall].time) = (awake, 0.0);
                if awake { self.let_loose(scene, fall) } else { self.catch(fall) }
            }
        }
        self.started = true;
        self.poses()
    }

    /// Takes in where the keys have everything on this frame.
    fn follow(&mut self, scene: &Scene) {
        for index in 0..self.bodies.len() {
            let b = &scene.bones[self.bodies[index].bone];
            let body = &mut self.bodies[index];
            (body.was, body.keyed) = (if self.started { body.keyed } else { b.frame }, b.frame);
            (body.base_was, body.base) = (if self.started { body.base } else { b.base }, b.base);
        }
        for solid in &mut self.scenery {
            let now = solid.source.at(scene);
            (solid.was, solid.now) = (if self.started { solid.now } else { now }, now);
        }
        for rider in &self.riders {
            let at = scene.bones[self.bodies[rider.on].bone].frame.inverse() * scene.bones[rider.bone].frame * rider.shape;
            let collider = &mut self.world.colliders[rider.collider];
            if collider.position_wrt_parent().is_none_or(|was| !frame(was).approx_eq(at)) {
                collider.set_position_wrt_parent(pose(at));
            }
        }
        for fall in self.falls.iter_mut().filter(|f| f.loose) {
            fall.time += self.dt;
        }
        for index in 0..self.bodies.len() {
            let Some(motor) = self.bodies[index].motor else {
                continue;
            };
            let fall = &self.falls[self.bodies[index].fall];
            let (stiffness, (holds, slows)) = (fall.settings.stiffness, firmness(fall.settings.stiffness, fall.time));
            let turned = rotation(self.keyed_turn(index));
            let moved = stiffness > 0.0 && self.world.impulse_joints.get(motor).is_some_and(|j| j.data.local_frame1.rotation.dot(turned).abs() < 1.0 - 1e-7);
            if let Some(joint) = self.world.impulse_joints.get_mut(motor, moved) {
                if moved {
                    joint.data.local_frame1.rotation = turned;
                }
                for axis in [JointAxis::AngX, JointAxis::AngY, JointAxis::AngZ] {
                    joint.data.set_motor_position(axis, 0.0, holds, slows);
                }
            }
        }
    }

    /// Moves everything that isn't loose to where it is `t` of the way to this frame.
    fn move_along(&mut self, t: f32) {
        let mut moves: Vec<(RigidBodyHandle, Xf, Xf)> = self.scenery.iter().map(|s| (s.handle, s.was, s.now)).collect();
        for body in &self.bodies {
            if !self.falls[body.fall].loose {
                moves.push((body.handle, body.was, body.keyed));
            }
            if let Link::Held(on) = body.link {
                moves.push((on, body.base_was, body.base));
            }
        }
        for (handle, was, now) in moves {
            if was != now {
                self.world.bodies[handle].set_next_kinematic_position(pose(lerp(was, now, t)));
            }
        }
    }

    /// Lets a Ragdoll go from what the keys say right now, with the speed that had.
    fn let_loose(&mut self, scene: &Scene, fall: usize) {
        let settings = self.falls[fall].settings;
        let members: Vec<usize> = (0..self.bodies.len()).filter(|i| self.bodies[*i].fall == fall).collect();
        let pushed = self.pushes(scene, fall, &members);
        for (index, push) in members.iter().copied().zip(pushed) {
            let body = &self.bodies[index];
            let (was, now) = (body.was, body.keyed);
            let solid = &mut self.world.bodies[body.handle];
            solid.set_position(pose(now), true);
            solid.set_body_type(RigidBodyType::Dynamic, true);
            let middle = Vec3::from_array(solid.local_center_of_mass().to_array());
            let turn = (now.rot * was.rot.conjugate()).normalize();
            let turn = if turn.w < 0.0 { -turn } else { turn };
            solid.set_linvel(vector((now.point(middle) - was.point(middle)) / self.dt + push), true);
            solid.set_angvel(vector(turn.to_scaled_axis() / self.dt), true);
        }
        for index in members {
            self.join(index, settings.stiffness);
        }
    }

    /// Puts a Ragdoll back on its keys.
    fn catch(&mut self, fall: usize) {
        for index in 0..self.bodies.len() {
            if self.bodies[index].fall != fall {
                continue;
            }
            let body = &mut self.bodies[index];
            body.stops.clear();
            let joints: Vec<ImpulseJointHandle> = body.joints.drain(..).chain(body.motor.take()).collect();
            let (handle, keyed) = (body.handle, body.keyed);
            for joint in joints {
                self.world.impulse_joints.remove(joint, true);
            }
            let solid = &mut self.world.bodies[handle];
            solid.set_body_type(RigidBodyType::KinematicPositionBased, true);
            solid.set_position(pose(keyed), true);
            solid.set_next_kinematic_position(pose(keyed));
        }
    }

    /// The speed each body gets as it's let loose, on top of what it had. A push's
    /// strength is how fast it sends the whole of it, and most of that goes to what's near the
    /// bone the Ragdoll is on, so the rest trails behind.
    fn pushes(&self, scene: &Scene, fall: usize, members: &[usize]) -> Vec<Vec3> {
        let settings = self.falls[fall].settings;
        let owner = self.falls[fall].owner;
        if settings.push == 0.0 {
            let moving = members.iter().any(|i| self.bodies[*i].was.pos.distance(self.bodies[*i].keyed.pos) > self.dt);
            let tip = if settings.affects_body && !moving { TIP * (1.0 - settings.stiffness) } else { 0.0 };
            // A little to one side as well, as nobody falls dead straight.
            let way = push_way(scene, owner, 160.0, 0.0) * tip;
            let up = |index: usize| (self.bodies[index].keyed.pos.y - scene.dynamics.floor) / 5.0;
            return members.iter().map(|i| way * up(*i).clamp(0.0, 1.0)).collect();
        }
        let above = |bone: BoneId| std::iter::successors(Some(bone), |b| scene.bones[*b].parent).collect::<Vec<_>>();
        let from_owner = above(owner);
        let hops = |bone: BoneId| {
            let way = above(bone);
            way.iter().enumerate().find_map(|(up, b)| from_owner.iter().position(|o| o == b).map(|down| up + down)).unwrap_or(way.len() + from_owner.len())
        };
        let mass = |index: usize| self.world.bodies[self.bodies[index].handle].mass();
        let shares: Vec<f32> = members.iter().map(|i| PUSH_ALL + (1.0 - PUSH_ALL) * 0.5f32.powi(hops(self.bodies[*i].bone) as i32)).collect();
        let total: f32 = members.iter().map(|i| mass(*i)).sum();
        let spread: f32 = members.iter().zip(&shares).map(|(i, share)| mass(*i) * share).sum();
        let way = push_way(scene, owner, settings.push_direction, settings.push_lift);
        shares.iter().map(|share| way * settings.push * share * total / spread.max(1e-6)).collect()
    }

    fn join(&mut self, index: usize, stiffness: f32) {
        let Some((on, from)) = self.joined_to(index) else {
            return;
        };
        let body = &self.bodies[index];
        let at = from.inverse() * self.at(index);
        let (handle, along) = (body.handle, body.along);
        let mut stops = Vec::new();
        let mut joints = Vec::new();
        // Rapier's own angle for each is about X, so the limb's length or a hinge's axis goes there.
        match body.give.clone() {
            Give::Ball { cones, twist } => {
                let two = from_x(along);
                let rest = body.hung.rot;
                for (number, (way, angle)) in cones.into_iter().enumerate() {
                    let one = Quat::from_rotation_arc(rest * along, way) * rest * two;
                    let locked = if number == 0 { JointAxesMask::LIN_AXES } else { JointAxesMask::empty() };
                    let mut builder = GenericJointBuilder::new(locked)
                        .local_frame1(pose(Xf::new(one, at.pos)))
                        .local_frame2(pose(Xf::new(two, Vec3::ZERO)))
                        .coupled_axes(JointAxesMask::ANG_Y | JointAxesMask::ANG_Z);
                    let mut limits = vec![(true, [0.0, angle])];
                    if number == 0 {
                        limits.push((false, [-twist, twist]));
                    }
                    let first = stops.len();
                    for (cone, meant) in limits {
                        let mut stop = Stop { joint: ImpulseJointHandle::invalid(), cone, one, two, meant, now: meant };
                        stop.now = widened(meant, stop.angle(at.rot));
                        builder = builder.limits(stop.axis(), stop.now);
                        stops.push(stop);
                    }
                    let joint = self.world.insert_impulse_joint(on, handle, builder);
                    stops[first..].iter_mut().for_each(|s| s.joint = joint);
                    joints.push(joint);
                }
            }
            Give::Hinge { axis, most } => {
                let rest = body.hung.rot;
                let two = from_x(rest.conjugate() * axis);
                // Whatever turn it has about any other axis stays, as a twisted forearm does.
                let turned = (at.rot * rest.conjugate()).normalize();
                let folded = 2.0 * Vec3::new(turned.x, turned.y, turned.z).dot(axis).atan2(turned.w);
                let folded = if folded > PI { folded - 2.0 * PI } else if folded < -PI { folded + 2.0 * PI } else { folded };
                let bent = turned * Quat::from_axis_angle(axis, -folded);
                let one = bent * rest * two;
                let now = widened([0.0, most], folded);
                let builder = GenericJointBuilder::new(JointAxesMask::LOCKED_REVOLUTE_AXES)
                    .local_frame1(pose(Xf::new(one, at.pos)))
                    .local_frame2(pose(Xf::new(two, Vec3::ZERO)))
                    .limits(JointAxis::AngX, now);
                let joint = self.world.insert_impulse_joint(on, handle, builder);
                stops.push(Stop { joint, cone: false, one, two, meant: [0.0, most], now });
                joints.push(joint);
            }
        }
        // Set to where the keys have it, so there's no angle left at that pose about any axis.
        let (holds, slows) = firmness(stiffness, 0.0);
        let keyed = self.keyed_turn(index);
        let mut motor = GenericJointBuilder::new(JointAxesMask::empty()).local_frame1(pose(Xf::new(keyed, at.pos)));
        for axis in [JointAxis::AngX, JointAxis::AngY, JointAxis::AngZ] {
            motor = motor.motor_model(axis, MotorModel::AccelerationBased).motor_position(axis, 0.0, holds, slows);
        }
        let motor = self.world.insert_impulse_joint(on, handle, motor);
        let body = &mut self.bodies[index];
        (body.anchor, body.stops, body.joints, body.motor) = (at.pos, stops, joints, Some(motor));
    }

    /// Brings limbs that were let loose from past where they stop back to where they can be, and
    /// lets ones that are held to their keys go wherever those say.
    fn ease_back(&mut self) {
        for index in 0..self.bodies.len() {
            let modifiers::Ragdoll { stiffness, gravity, .. } = self.falls[self.bodies[index].fall].settings;
            if stiffness == 0.0 && !self.bodies[index].stops.iter().any(Stop::is_wide) {
                continue;
            }
            let Some((_, from)) = self.joined_to(index) else {
                continue;
            };
            let turned = from.rot.conjugate() * self.at(index).rot;
            let keyed = self.keyed_turn(index);
            let back = COMES_BACK * (1.0 - stiffness) * (gravity / DEFAULT_GRAVITY).min(1.0) * self.dt;
            for stop in &mut self.bodies[index].stops {
                let meant = if stiffness > 0.0 { widened(stop.meant, stop.angle(keyed)) } else { stop.meant };
                let (angle, mut now) = (stop.angle(turned), meant);
                if angle < meant[0] {
                    now[0] = (angle + back).max(stop.now[0]).min(meant[0]);
                }
                if angle > meant[1] {
                    now[1] = (angle - back).min(stop.now[1]).max(meant[1]);
                }
                if now != stop.now {
                    stop.now = now;
                    let axis = stop.axis();
                    if let Some(joint) = self.world.impulse_joints.get_mut(stop.joint, now != meant) {
                        joint.data.set_limits(axis, now);
                    }
                }
            }
        }
    }

    /// Each body's pose, relative to a base that hangs from its parent as that really landed.
    /// Joints give a hair under load, so the turns are what counts and the sockets hold.
    fn poses(&self) -> Vec<Xf> {
        let mut frames: Vec<Xf> = Vec::with_capacity(self.bodies.len());
        let mut out = Vec::with_capacity(self.bodies.len());
        for (index, body) in self.bodies.iter().enumerate() {
            let base = match body.link {
                Link::Body(parent) => frames[parent] * body.hung,
                _ => body.base,
            };
            let shown = if self.falls[body.fall].loose {
                let at = self.at(index);
                match body.link {
                    Link::Free => at,
                    Link::Held(_) => Xf::new(at.rot, body.base.point(body.anchor)),
                    Link::Body(parent) => Xf::new(at.rot, frames[parent].point(body.anchor)),
                }
            } else {
                body.keyed
            };
            frames.push(shown);
            out.push(base.inverse() * shown);
        }
        out
    }
}

/// How far a joint may turn, with as much more as it takes to leave it where it is.
fn widened(meant: [f32; 2], angle: f32) -> [f32; 2] {
    const SLACK: f32 = 0.02;
    [if angle < meant[0] { angle - SLACK } else { meant[0] }, if angle > meant[1] { angle + SLACK } else { meant[1] }]
}

/// Which way a push goes, from the way the rig is facing right now: 0 is forward, 90 to its
/// right and 180 back.
pub(crate) fn push_way(scene: &Scene, bone: BoneId, direction: f32, lift: f32) -> Vec3 {
    let top = std::iter::successors(Some(bone), |b| scene.bones[*b].parent).last().unwrap_or(bone);
    let rig = &scene.rigs[scene.bones[bone].rig];
    let standing_on = rig.parts.iter().find(|p| scene.parts[**p].drive == Drive::Root);
    let still = standing_on.map_or(Quat::IDENTITY, |p| scene.parts[*p].world.rot) * Vec3::NEG_Z;
    // Turned by its keys, it's facing another way than where it was put.
    let turned = scene.bones[top].frame.rot * scene.bones[top].joint_base.rot.conjugate() * still;
    let level = |v: Vec3| Vec3::new(v.x, 0.0, v.z).try_normalize();
    let facing = level(turned).or_else(|| level(still)).unwrap_or(Vec3::NEG_Z);
    let way = Quat::from_rotation_y(-direction.to_radians()) * facing;
    let (up, along) = lift.to_radians().sin_cos();
    way * along + Vec3::Y * up
}
