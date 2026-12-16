//! Spring: hair, tails, capes and accessories that swing behind whatever carries them and
//! settle by themselves. Like the rig logic, this has no interface code.
//!
//! Each bone is a weight hanging from its joint, and the joint pulls it toward the pose its
//! keys say, so it gets there late. The weights of a chain drag on each other, which is what
//! makes a tail whip without flying off.
//!
//! What comes out is a turn on top of the keyed pose, so joints never come apart and a bone
//! can still be posed by hand. It depends on what already happened, so `dynamics::bake`
//! plays the animation through once and keeps the turn for every frame.

use std::f32::consts::TAU;

use glam::{Mat3, Quat, Vec3};

use crate::animation::{Animation, FrameNumber};
use crate::dynamics;
use crate::math::Xf;
use crate::modifiers::{ModifierKind, SPRING_KIND, Spring};
use crate::scene::{BoneId, RigId, Scene};

/// Steps a second, so it comes out the same whatever the frame rate.
const RATE: f32 = 240.0;
/// Swings a second at full Stiffness. Half of it is 2 a second, about what a ponytail does.
const QUICKEST: f32 = 8.0;
/// The slowest swing that Damping goes by, so something with no stiffness still settles.
const SLOWEST: f32 = 1.0;
/// How quickly something comes round to face the right way again with no stiffness to do it,
/// in swings a second.
const COMES_ROUND: f32 = 2.0;
/// Over how much drag there is, the seconds until a thousandth of a swing is left.
const SETTLED: f32 = 14.0;
/// The longest a loop is gone round before it's kept, in seconds.
const WARM_UP: f32 = 10.0;

/// The turns a Spring gives one bone on top of its pose, frame by frame.
#[derive(Debug)]
pub(crate) struct Swing {
    pub bone: BoneId,
    /// The bone holding the Spring, whose value says how strongly it acts.
    pub owner: BoneId,
    start: FrameNumber,
    turns: Vec<Quat>,
}

impl Swing {
    pub fn at(&self, frame: f32) -> Quat {
        let last = self.turns.len() - 1;
        let at = (frame - self.start as f32).clamp(0.0, last as f32);
        let first = at.floor() as usize;
        self.turns[first].slerp(self.turns[(first + 1).min(last)], at.fract())
    }
}

fn holds_spring(scene: &Scene, bone: BoneId) -> bool {
    scene.modifiers.iter().any(|m| m.bone == bone && matches!(m.kind, ModifierKind::Spring(_)))
}

/// Which bones a Spring swings: its own and the chain below it, parents first. It stops where
/// several bones hang from one, and at a bone with a Spring of its own.
pub fn spring_bones(scene: &Scene, bone: BoneId) -> Vec<BoneId> {
    let chain = dynamics::ragdoll_bones(scene, bone, false);
    chain.into_iter().take_while(|b| *b == bone || !holds_spring(scene, *b)).collect()
}

/// A bone that swings.
#[derive(Clone)]
struct Weight {
    bone: BoneId,
    mass: f32,
    /// The middle of its weight, in its own space.
    middle: Vec3,
    /// How hard it is to turn about the middle of its weight.
    inertia: f32,
    /// Skin follows it. Turning about its own length would wring that, so it doesn't.
    skinned: bool,
    /// How hard its joint pulls it back, per radian.
    hold: f32,
    /// How much harder than that it's held from turning about its own length.
    twist: f32,
    /// How its keys say it's turned, hanging from wherever the one above has got to.
    home: Quat,
    rot: Quat,
    joint: Vec3,
    /// How fast the middle of its weight is going, and how fast it's turning.
    velocity: Vec3,
    spin: Vec3,
    /// Where it shows, with how strongly its Spring acts.
    shown: Xf,
}

impl Weight {
    /// How heavy a bone is and where comes from every part it carries. A skinned bone carries
    /// none, so it counts as a rod as long as it's drawn.
    fn new(scene: &Scene, bone: BoneId, parts: &[usize]) -> Self {
        let b = &scene.bones[bone];
        let into = b.frame.inverse();
        let boxes: Vec<(Vec3, Vec3)> = parts
            .iter()
            .map(|part| {
                let part = &scene.parts[*part];
                let (offset, size) = part.drawn_box();
                (into.point(part.world.point(offset)), size.max(Vec3::splat(0.05)))
            })
            .collect();
        let weight = |size: Vec3| size.x * size.y * size.z;
        let skinned = boxes.is_empty();
        let (mass, middle, inertia) = if skinned {
            let reach = b.tail_local.length().max(0.05);
            (reach, b.tail_local * 0.5, reach.powi(3) / 12.0)
        } else {
            let mass: f32 = boxes.iter().map(|(_, size)| weight(*size)).sum();
            let middle = boxes.iter().map(|(at, size)| *at * weight(*size)).sum::<Vec3>() / mass;
            let inertia = boxes.iter().map(|(at, size)| weight(*size) * (size.length_squared() / 12.0 + at.distance_squared(middle))).sum();
            (mass, middle, inertia)
        };
        let (still, as_keyed) = (Vec3::ZERO, Quat::IDENTITY);
        Self { bone, mass, middle, inertia, skinned, hold: 0.0, twist: 0.0, home: as_keyed, rot: as_keyed, joint: still, velocity: still, spin: still, shown: Xf::IDENTITY }
    }

    /// The middle of its weight in the world.
    fn center(&self) -> Vec3 {
        self.joint + self.rot * self.middle
    }

    /// Its turn from where its keys have it, in its own space.
    fn turn(&self) -> Quat {
        (self.home.inverse() * self.rot).normalize()
    }

    /// Which way it points from its joint, or `None` when it's held about where it balances.
    fn length(&self) -> Option<Vec3> {
        let held_by_its_middle = self.middle.length_squared() * self.mass < 0.01 * self.inertia;
        if held_by_its_middle { None } else { self.middle.try_normalize() }
    }

    /// How hard its joint pulls it back from a small turn.
    fn pull(&self) -> Mat3 {
        let about_its_length = self.length().map_or(Mat3::IDENTITY, |way| {
            let way = self.rot * way;
            Mat3::from_cols(way * way.x, way * way.y, way * way.z)
        });
        same_every_way(self.hold) + about_its_length * self.twist
    }
}

fn same_every_way(amount: f32) -> Mat3 {
    Mat3::from_diagonal(Vec3::splat(amount))
}

/// Where a point at `arm` goes when it's turned: this times a small turn.
fn swept(arm: Vec3) -> Mat3 {
    Mat3::from_cols(Vec3::X.cross(arm), Vec3::Y.cross(arm), Vec3::Z.cross(arm))
}

/// A turn as its axis, as long as its angle, going the short way round.
fn short_way(turn: Quat) -> Vec3 {
    if turn.w < 0.0 { (-turn).to_scaled_axis() } else { turn.to_scaled_axis() }
}

/// What the keys and the other modifiers say of one Spring's bones on one frame.
struct Keyed {
    /// Each bone's frame from the one before. The first goes by the swinging bone it hangs
    /// from, or else by the world, from where the rig stands so that one placed far away is
    /// as exact as any.
    frames: Vec<Xf>,
    /// How strongly the Spring acts.
    amount: f32,
}

impl Keyed {
    fn toward(&self, next: &Keyed, t: f32) -> Keyed {
        let frames = self.frames.iter().zip(&next.frames).map(|(a, b)| dynamics::lerp(*a, *b, t)).collect();
        Keyed { frames, amount: self.amount + (next.amount - self.amount) * t }
    }
}

/// The effort it takes to move a joint by `x` while what it hangs from turns by `t`, with
/// every bone below giving way as it likes:
/// `x·moving·x / 2 + x·both·t + t·turning·t / 2 + x·push + t·twist`.
struct Effort {
    moving: Mat3,
    both: Mat3,
    turning: Mat3,
    push: Vec3,
    twist: Vec3,
}

/// The bones of one Spring, each hanging from the one before.
#[derive(Clone)]
struct Chain {
    /// The bone with the Spring, which is the first.
    owner: BoneId,
    /// The swinging bone it hangs from: which other chain, and where in that.
    above: Option<(usize, usize)>,
    weights: Vec<Weight>,
    gravity: f32,
    /// How quickly it loses speed.
    drag: f32,
}

impl Chain {
    fn keyed(&self, world: &Scene, chains: &[Chain]) -> Keyed {
        let rig = world.bones[self.owner].rig;
        let mut above = match self.above {
            Some((chain, index)) => world.bones[chains[chain].weights[index].bone].frame,
            None => Xf::new(Quat::IDENTITY, world.rigs[rig].placement.pos),
        };
        let mut frames = Vec::with_capacity(self.weights.len());
        for weight in &self.weights {
            let frame = world.bones[weight.bone].frame;
            frames.push(above.inverse() * frame);
            above = frame;
        }
        Keyed { frames, amount: dynamics::strength(world, self.owner, SPRING_KIND) }
    }

    /// Sets how hard each joint pulls, so the whole chain swings at the speed its Stiffness
    /// says whether it's one bone or ten, and bends evenly when it's swung.
    ///
    /// Each joint has to hold back everything below it. With every joint bent the same, what
    /// the chain weighs against how far it moves gives the speed it would swing at, and the
    /// pull is set to make that come out right. This is Rayleigh's way of finding it.
    fn stiffen(&mut self, keyed: &Keyed, spring: Spring) {
        // Only how heavy they are next to each other matters.
        let total: f32 = self.weights.iter().map(|w| w.mass).sum();
        for weight in &mut self.weights {
            weight.mass /= total;
            weight.inertia /= total;
        }
        // How far down the chain each joint is, and each weight, as if it were laid out straight.
        let mut down = 0.0;
        let mut joints = Vec::with_capacity(self.weights.len());
        for (index, frame) in keyed.frames.iter().enumerate() {
            down += if index == 0 { 0.0 } else { frame.pos.length() };
            joints.push(down);
        }
        let at: Vec<f32> = self.weights.iter().zip(&joints).map(|(w, joint)| joint + w.middle.length()).collect();
        let weights = || self.weights.iter().zip(&at);
        let load: Vec<f32> = joints.iter().enumerate().map(|(i, joint)| weights().skip(i).map(|(w, at)| w.mass * at * (at - joint) + w.inertia).sum()).collect();
        let moved = |(index, (w, at)): (usize, (&Weight, &f32))| {
            let shift: f32 = joints[..=index].iter().map(|joint| at - joint).sum();
            w.mass * shift * shift + w.inertia * ((index + 1) as f32).powi(2)
        };
        let moved: f32 = weights().enumerate().map(moved).sum();
        let pull = (TAU * QUICKEST * spring.stiffness.clamp(0.0, 1.0).powi(2)).powi(2);
        let even = pull * moved / load.iter().sum::<f32>();
        // Gravity swings it too, so Damping means the same with either or both.
        self.gravity = spring.gravity.max(0.0);
        let hangs = weights().map(|(w, at)| w.mass * at).sum::<f32>() / load[0];
        let quickness = (pull + self.gravity * hangs).sqrt().max(TAU * SLOWEST);
        // Working in steps already takes some of the swing away.
        let lost = quickness / (2.0 * RATE);
        self.drag = 2.0 * quickness * (spring.damping.clamp(0.0, 1.0) - lost).max(0.0);
        for (weight, load) in self.weights.iter_mut().zip(load) {
            weight.hold = even * load;
            weight.twist = if weight.skinned { weight.inertia * (10.0 * RATE).powi(2) } else { (weight.inertia * (TAU * COMES_ROUND).powi(2) - weight.hold).max(0.0) };
        }
    }

    /// Hangs every bone from the one before, turned as they are.
    fn hang(&mut self, top: Xf, keyed: &Keyed) {
        let (mut above, mut shown) = (top, top);
        for (weight, frame) in self.weights.iter_mut().zip(&keyed.frames) {
            let home = above * *frame;
            (weight.home, weight.joint) = (home.rot, home.pos);
            above = Xf::new(weight.rot, home.pos);
            let base = shown * *frame;
            shown = Xf::new((base.rot * Quat::IDENTITY.slerp(weight.turn(), keyed.amount)).normalize(), base.pos);
            weight.shown = shown;
        }
    }

    /// Goes on from another frame, as far from its keys as it was and still moving the same way.
    fn jump(&mut self, top: Xf, keyed: &Keyed) {
        let mut above = top.rot;
        for (weight, frame) in self.weights.iter_mut().zip(&keyed.frames) {
            let change = above * frame.rot * weight.home.inverse();
            weight.rot = (change * weight.rot).normalize();
            weight.velocity = change * weight.velocity;
            weight.spin = change * weight.spin;
            above = weight.rot;
        }
        self.hang(top, keyed);
    }

    /// Moves on by a moment. `top` is what it hangs from, and `keyed` is for where that ends.
    fn step(&mut self, top: Xf, keyed: &Keyed, h: f32) {
        let was: Vec<(Vec3, Quat)> = self.weights.iter().map(|w| (w.center(), w.rot)).collect();
        for weight in &mut self.weights {
            weight.rot = (Quat::from_scaled_axis(weight.spin * h) * weight.rot).normalize();
        }
        self.hang(top, keyed);
        let fall = Vec3::Y * (self.gravity * h * h);
        let missed: Vec<Vec3> = self.weights.iter().zip(&was).map(|(w, (center, _))| center + w.velocity * h - fall - w.center()).collect();
        let turns = give_way(&self.weights, keyed, &missed, h);
        for (weight, turn) in self.weights.iter_mut().zip(turns) {
            // Worked out as a straight push, so a long one only swings it round to face that way.
            let turn = turn.normalize_or_zero() * turn.length().atan();
            weight.rot = (Quat::from_scaled_axis(turn) * weight.rot).normalize();
        }
        self.hang(top, keyed);
        let kept = (-self.drag * h).exp() / h;
        for (weight, (center, rot)) in self.weights.iter_mut().zip(was) {
            weight.velocity = (weight.center() - center) * kept;
            weight.spin = short_way(weight.rot * rot.inverse()) * kept;
        }
    }
}

/// How far each bone of a chain turns from the way it was going, to stay on its joint and be
/// pulled by it. `missed` is how far hanging there leaves each from where it was heading.
///
/// What happens is what takes the least effort: to push a weight off its course, to turn it,
/// and to bend a joint. Every bone depends on all the others, but in a chain they can be
/// worked out one at a time. Going up from the tip, each joint's `Effort` takes in all that's
/// below it. Then from the top down, each bone turns as far as is easiest, now that it's known
/// what the one above did.
fn give_way(weights: &[Weight], keyed: &Keyed, missed: &[Vec3], h: f32) -> Vec<Vec3> {
    let mut below = Effort { moving: Mat3::ZERO, both: Mat3::ZERO, turning: Mat3::ZERO, push: Vec3::ZERO, twist: Vec3::ZERO };
    let mut joints = Vec::with_capacity(weights.len());
    for (index, weight) in weights.iter().enumerate().rev() {
        let (mass, inertia) = (weight.mass / (h * h), weight.inertia / (h * h));
        let middle = swept(weight.rot * weight.middle);
        let next = swept(keyed.frames.get(index + 1).map_or(Vec3::ZERO, |f| weight.rot * f.pos));
        let pull = weight.pull();
        let lean = short_way(weight.rot * weight.home.inverse());
        // What moving its joint and turning it takes, with the bones below along.
        let carried = below.moving * next + below.both;
        let both = middle * mass + carried;
        let turning = middle.transpose() * middle * mass + same_every_way(inertia) + pull + next.transpose() * carried + below.both.transpose() * next + below.turning;
        let push = below.push - missed[index] * mass;
        let twist = pull * lean - middle.transpose() * missed[index] * mass + next.transpose() * below.push + below.twist;
        // Then without its turn, since it'll turn however far is easiest.
        let give = turning.inverse();
        let held = both * give;
        below = Effort {
            moving: below.moving + same_every_way(mass) - held * both.transpose(),
            both: held * pull,
            turning: pull - pull * give * pull,
            push: push - held * twist,
            twist: pull * (give * twist - lean),
        };
        joints.push((give, both, twist, pull, next));
    }
    let (mut moved, mut turned) = (Vec3::ZERO, Vec3::ZERO);
    let mut turns = Vec::with_capacity(weights.len());
    for (give, both, twist, pull, next) in joints.into_iter().rev() {
        turned = give * (pull * turned - twist - both.transpose() * moved);
        moved += next * turned;
        turns.push(turned);
    }
    turns
}

/// What a chain hangs from, or the world when nothing above it swings.
fn top_of(chains: &[Chain], index: usize) -> Xf {
    chains[index].above.map_or(Xf::IDENTITY, |(chain, weight)| chains[chain].weights[weight].shown)
}

fn jump(chains: &mut [Chain], keyed: &[Keyed]) {
    for index in 0..chains.len() {
        let top = top_of(chains, index);
        chains[index].jump(top, &keyed[index]);
    }
}

/// Goes from one frame to another in small steps.
fn play(chains: &mut [Chain], was: &[Keyed], now: &[Keyed], seconds: f32) {
    let steps = (seconds * RATE).round().max(1.0);
    for number in 1..=steps as usize {
        for index in 0..chains.len() {
            let top = top_of(chains, index);
            let keyed = was[index].toward(&now[index], number as f32 / steps);
            chains[index].step(top, &keyed, seconds / steps);
        }
    }
}

/// Plays these frames through, and says how far every bone is turned on each.
fn follow(chains: &mut [Chain], frames: &[Vec<Keyed>], dt: f32) -> Vec<Vec<Quat>> {
    let turns = |chains: &[Chain]| chains.iter().flat_map(|c| &c.weights).map(Weight::turn).collect();
    let mut all = vec![turns(chains)];
    for pair in frames.windows(2) {
        play(chains, &pair[0], &pair[1], dt);
        all.push(turns(chains));
    }
    all
}

/// How far every bone is turned on every frame. `round` is where a loop ends, which is the
/// same moment as its first frame.
fn swing(chains: &mut [Chain], frames: &[Vec<Keyed>], round: Option<usize>, dt: f32) -> Vec<Vec<Quat>> {
    let settle = chains.iter().map(|c| SETTLED / c.drag).fold(0.0, f32::max).min(WARM_UP);
    jump(chains, &frames[0]);
    let Some(round) = round else {
        // One that plays once starts out still, however gravity leaves it hanging.
        play(chains, &frames[0], &frames[0], settle);
        return follow(chains, frames, dt);
    };
    // A loop starts out swinging already, so it's gone round until how it began doesn't show.
    let lap = &frames[..=round];
    for _ in 0..(settle / (round as f32 * dt)).ceil() as usize {
        follow(chains, lap, dt);
        jump(chains, &frames[0]);
    }
    let mut turns = follow(chains, lap, dt);
    let mut ahead = chains.to_vec();
    jump(chains, &frames[0]);
    // The next time round comes out the same, or close to it. This one starts as that one and
    // goes over to itself, so either way its last frame runs right into its first.
    for (index, (turns, again)) in turns.iter_mut().zip(follow(chains, lap, dt)).enumerate() {
        let t = index as f32 / round as f32;
        let t = t * t * (3.0 - 2.0 * t);
        for (turn, again) in turns.iter_mut().zip(again) {
            *turn = again.slerp(*turn, t).normalize();
        }
    }
    turns.extend(follow(&mut ahead, &frames[round..], dt).into_iter().skip(1));
    turns
}

/// Every Spring on a rig, after whatever it hangs from.
fn chains_of(scene: &Scene, rig: RigId) -> Vec<Chain> {
    let mut springs: Vec<(BoneId, Spring)> = Vec::new();
    for modifier in &scene.modifiers {
        let bone = &scene.bones[modifier.bone];
        if let ModifierKind::Spring(spring) = modifier.kind {
            if bone.rig == rig && !bone.removed {
                springs.push((modifier.bone, spring));
            }
        }
    }
    springs.sort_by_key(|(bone, _)| (dynamics::depth(scene, *bone), *bone));
    let mut chains: Vec<Chain> = Vec::with_capacity(springs.len());
    for (owner, spring) in springs {
        let bones = spring_bones(scene, owner);
        let carried = |bone: BoneId| -> Vec<usize> {
            let parts = scene.rigs[rig].parts.iter().copied();
            parts.filter(|p| !scene.part_is_removed(*p) && scene.part_owner(*p) == Some(bone)).collect()
        };
        let weights = bones.iter().map(|b| Weight::new(scene, *b, &carried(*b))).collect();
        let mut above = None;
        let mut at = scene.bones[owner].parent;
        while let Some(bone) = at.filter(|_| above.is_none()) {
            above = chains.iter().enumerate().find_map(|(i, c)| Some((i, c.weights.iter().position(|w| w.bone == bone)?)));
            at = scene.bones[bone].parent;
        }
        let mut chain = Chain { owner, above, weights, gravity: 0.0, drag: 0.0 };
        let keyed = chain.keyed(scene, &chains);
        chain.stiffen(&keyed, spring);
        chains.push(chain);
    }
    chains
}

/// One rig's Springs, over the frames its animation plays.
struct Group {
    chains: Vec<Chain>,
    first: FrameNumber,
    last: FrameNumber,
    /// Where its loop ends, counted from its first frame.
    round: Option<usize>,
    frames: Vec<Vec<Keyed>>,
}

/// Plays every Spring through. `pose` puts the world on a frame with everything but springs
/// at work. Each rig starts on its own animation's first frame, and goes on to at least `end`.
pub(crate) fn bake(world: &mut Scene, animation: &Animation, end: FrameNumber, pose: impl Fn(&mut Scene, FrameNumber)) -> Vec<Swing> {
    let sprung = world.modifiers.iter().filter(|m| matches!(m.kind, ModifierKind::Spring(_)));
    let mut rigs: Vec<RigId> = sprung.map(|m| world.bones[m.bone].rig).collect();
    rigs.sort_unstable();
    rigs.dedup();
    let mut groups = Vec::new();
    for rig in rigs {
        let (first, last) = animation.range_of(rig);
        let loops = animation.loops(rig) && last > first;
        let chains = chains_of(world, rig);
        if !chains.is_empty() {
            let last = if loops { last } else { first };
            groups.push(Group { chains, first, last: end.max(last), round: loops.then_some((last - first) as usize), frames: Vec::new() });
        }
    }
    let (Some(first), Some(last)) = (groups.iter().map(|g| g.first).min(), groups.iter().map(|g| g.last).max()) else {
        return Vec::new();
    };
    for frame in first..=last {
        pose(world, frame);
        for group in groups.iter_mut().filter(|g| (g.first..=g.last).contains(&frame)) {
            group.frames.push(group.chains.iter().map(|c| c.keyed(world, &group.chains)).collect());
        }
    }
    let mut swings = Vec::new();
    for group in &mut groups {
        let turns = swing(&mut group.chains, &group.frames, group.round, 1.0 / animation.fps);
        let bones = group.chains.iter().flat_map(|c| c.weights.iter().map(|w| (w.bone, c.owner)));
        for (index, (bone, owner)) in bones.enumerate() {
            swings.push(Swing { bone, owner, start: group.first, turns: turns.iter().map(|t| t[index]).collect() });
        }
    }
    swings
}
