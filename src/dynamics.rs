//! Ragdoll, and what it shares with Spring: the modifiers that depend on what already
//! happened, so they can't be worked out from one frame alone. Like the rig logic, this has
//! no interface code. How a Ragdoll falls is in `ragdoll.rs`, and how a Spring swings in
//! `spring.rs`.
//!
//! `bake` plays the whole animation once on a copy of the scene, stepping the physics
//! frame by frame, and keeps each result. `Scene::evaluate` then only has to look up the
//! frame showing, so scrubbing to any frame gives the same answer as playing up to it, and
//! an export carries the result through `Bone::output` like any other modifier.
//!
//! How strongly it acts is `Bone::value`, so turning a Ragdoll's influence on with a key
//! is how a character starts falling partway through an animation. Until then it follows
//! its keys, and it falls with the speed it had.

use std::collections::hash_map::DefaultHasher;
use std::collections::BTreeMap;
use std::hash::Hasher;
use std::sync::Arc;

use glam::{Quat, Vec3};
use serde::Serialize;

use crate::animation::{Animation, FrameNumber};
use crate::effects::{self, Recorded};
use crate::math::Xf;
use crate::modifiers::{self, Modifier, ModifierKind, RAGDOLL_KIND};
use crate::movers::{self, Does, Mover};
use crate::ragdoll::Ragdolls;
use crate::scene::{BoneId, BoneLink, Drive, Scene};
use crate::shake::Clock;
use crate::spring::{self, Swing};

/// A bone whose pose comes from physics, since nothing the keys say matters to something
/// falling.
#[derive(Clone, Copy, Debug)]
struct Effect {
    bone: BoneId,
    /// The bone holding the modifier, whose value says how strongly this acts.
    owner: BoneId,
}

/// Every result for every frame.
#[derive(Debug)]
pub struct Baked {
    start: FrameNumber,
    effects: Vec<Effect>,
    frames: Vec<Vec<Xf>>,
    swings: Vec<Swing>,
    trails: Vec<Trail>,
}

/// Where something with a lag had got to on each frame: what it follows, or itself.
#[derive(Debug)]
struct Trail {
    bone: BoneId,
    kind: u8,
    start: FrameNumber,
    frames: Vec<Xf>,
}

/// What `Scene::evaluate` needs to show physics. Never saved, since it can be worked out.
#[derive(Clone, Debug, Default)]
pub struct Dynamics {
    /// Where the ground is. Ragdolls land on it.
    pub floor: f32,
    /// The frame showing.
    pub(crate) frame: f32,
    /// What moment that is, for a Shake.
    pub(crate) clock: Clock,
    baked: Option<Arc<Baked>>,
    /// When every particle comes out, and where every Trail goes.
    effects: Option<Arc<Recorded>>,
    /// What Ragdoll comes to, while `bake` is still working things out. Springs wait until
    /// it's done.
    live: Option<Vec<(Effect, Xf)>>,
    /// The same for trails: which modifier's, by its bone and kind.
    live_trails: Vec<(BoneId, u8, Xf)>,
}

impl Dynamics {
    pub fn set_baked(&mut self, baked: Option<Arc<Baked>>) {
        self.baked = baked;
    }

    pub fn set_effects(&mut self, effects: Option<Arc<Recorded>>) {
        self.effects = effects;
    }

    pub fn effects(&self) -> Option<Arc<Recorded>> {
        self.effects.clone()
    }

    pub fn baked(&self) -> Option<Arc<Baked>> {
        self.baked.clone()
    }

    /// Where a modifier with a lag has got to by now, or `None` before that's worked out.
    pub(crate) fn late(&self, bone: BoneId, kind: u8) -> Option<Xf> {
        if let Some((.., at)) = self.live_trails.iter().find(|t| (t.0, t.1) == (bone, kind)) {
            return Some(*at);
        }
        let trail = self.baked.as_ref()?.trails.iter().find(|t| (t.bone, t.kind) == (bone, kind))?;
        let last = trail.frames.len().checked_sub(1)?;
        let at = (self.frame - trail.start as f32).clamp(0.0, last as f32);
        let first = at.floor() as usize;
        Some(lerp(trail.frames[first], trail.frames[(first + 1).min(last)], at.fract()))
    }

    pub fn has_baked(&self) -> bool {
        self.baked.is_some()
    }
}

pub(crate) fn lerp(a: Xf, b: Xf, t: f32) -> Xf {
    Xf::new(a.rot.slerp(b.rot, t).normalize(), a.pos.lerp(b.pos, t))
}

/// Where Ragdoll has each bone at this point in time.
fn results(scene: &Scene) -> Vec<(Effect, Xf)> {
    if let Some(live) = &scene.dynamics.live {
        return live.clone();
    }
    let Some(baked) = &scene.dynamics.baked else {
        return Vec::new();
    };
    let Some(last) = baked.frames.len().checked_sub(1) else {
        return Vec::new();
    };
    let at = (scene.dynamics.frame - baked.start as f32).clamp(0.0, last as f32);
    let (first, t) = (at.floor() as usize, at.fract());
    let (a, b) = (&baked.frames[first], &baked.frames[(first + 1).min(last)]);
    baked.effects.iter().enumerate().map(|(i, effect)| (*effect, lerp(a[i], b[i], t))).collect()
}

/// How strongly a bone's Ragdoll or Spring acts right now.
pub(crate) fn strength(scene: &Scene, owner: BoneId, kind: u8) -> f32 {
    scene.modifiers.iter().find(|m| m.bone == owner && m.kind.index() == kind).map_or(0.0, |m| modifiers::influence(scene, m))
}

/// Puts the physics results on top of what the keys and other modifiers said.
pub(crate) fn apply(scene: &mut Scene) {
    let mut changed = false;
    for (effect, result) in results(scene) {
        let amount = strength(scene, effect.owner, RAGDOLL_KIND);
        // A replay of a project that's since been closed can still be arriving.
        if let Some(bone) = scene.bones.get_mut(effect.bone).filter(|_| amount > 0.0) {
            bone.solved = lerp(bone.solved, result, amount);
            changed = true;
        }
    }
    let baked = scene.dynamics.baked.clone().filter(|_| scene.dynamics.live.is_none());
    for swing in baked.iter().flat_map(|b| &b.swings) {
        let amount = strength(scene, swing.owner, swing.kind);
        let turn = swing.at(scene.dynamics.frame);
        if let Some(bone) = scene.bones.get_mut(swing.bone).filter(|_| amount > 0.0) {
            bone.swing = Quat::IDENTITY.slerp(turn, amount);
            bone.solved.rot = (bone.solved.rot * bone.swing).normalize();
            changed = true;
        }
    }
    if changed {
        scene.place_all();
    }
}

fn is_dynamic(modifier: &Modifier) -> bool {
    matches!(modifier.kind, ModifierKind::Ragdoll(_)) || modifiers::swings(&modifier.kind) || lag_of(modifier).is_some()
}

/// How long a modifier takes to catch up, in seconds, for one that has to.
fn lag_of(modifier: &Modifier) -> Option<f32> {
    match modifier.kind {
        ModifierKind::Mover(Mover { does: Does::Follow { lag, .. }, target: Some(_), .. }) => Some(lag),
        _ => None,
    }
    .filter(|lag| *lag > 0.0)
}

pub fn has_dynamics(scene: &Scene) -> bool {
    scene.modifiers.iter().any(is_dynamic)
}

fn subtree(scene: &Scene, bone: BoneId, into: &mut Vec<BoneId>) {
    if scene.bones[bone].removed {
        return;
    }
    into.push(bone);
    for child in &scene.bones[bone].children {
        subtree(scene, *child, into);
    }
}

/// Which bones a Ragdoll sets loose, parents always before children. Without Affects Body
/// that's only the limb: the bone and the chain below it, stopping at a hub. On a torso,
/// that's just the torso, and the other limbs stay as they are.
pub fn ragdoll_bones(scene: &Scene, bone: BoneId, affects_body: bool) -> Vec<BoneId> {
    if !affects_body {
        let mut bones = vec![bone];
        let mut at = bone;
        loop {
            let below: Vec<BoneId> = scene.bones[at].children.iter().copied().filter(|b| !scene.bones[*b].removed).collect();
            let [only] = below.as_slice() else {
                return bones;
            };
            bones.push(*only);
            at = *only;
        }
    }
    let rig = scene.bones[bone].rig;
    let joints = scene.joints(rig);
    let mut bones = Vec::with_capacity(joints.len());
    for joint in &joints {
        if scene.bones[*joint].parent.is_none_or(|p| !joints.contains(&p)) {
            subtree(scene, *joint, &mut bones);
        }
    }
    bones
}

pub(crate) fn depth(scene: &Scene, mut bone: BoneId) -> usize {
    let mut count = 0;
    while let Some(parent) = scene.bones[bone].parent {
        bone = parent;
        count += 1;
    }
    count
}

/// Plays the animation once and keeps what Ragdoll and Spring do on every frame. Returns
/// `None` when nothing in the scene needs it.
pub fn bake(scene: &Scene, animation: &Animation) -> Option<Arc<Baked>> {
    bake_over(scene, animation, animation.start, animation.end)
}

/// `bake` over frames of its own choosing, for when rigs' animations end at different
/// frames and all of them are wanted.
pub fn bake_over(scene: &Scene, animation: &Animation, start: FrameNumber, end: FrameNumber) -> Option<Arc<Baked>> {
    if !has_dynamics(scene) {
        return None;
    }
    let mut world = scene.clone();
    world.dynamics.baked = None;
    let end = end.max(start);
    let mut frames: Vec<Vec<Xf>> = Vec::new();
    // First what the keys and the other modifiers say, with no physics at all.
    world.dynamics.live = Some(Vec::new());
    animation.apply(&mut world, start as f32);
    let mut ragdolls = Ragdolls::new(&world, 1.0 / animation.fps);
    let effects: Vec<Effect> = ragdolls.iter().flat_map(Ragdolls::effects).map(|(bone, owner)| Effect { bone, owner }).collect();
    if let Some(ragdolls) = &mut ragdolls {
        for frame in start..=end {
            animation.apply(&mut world, frame as f32);
            frames.push(ragdolls.step(&world));
        }
    }
    // Then springs, since the hair on something falling swings as it goes.
    let swings = spring::bake(&mut world, animation, end, |world, frame| {
        if let Some(poses) = frames.get((frame.clamp(start, end) - start) as usize) {
            world.dynamics.live = Some(effects.iter().copied().zip(poses.iter().copied()).collect());
        }
        animation.apply(world, frame as f32);
    });
    world.dynamics.live = None;
    let baked = Baked { start, effects, frames, swings, trails: Vec::new() };
    if !world.modifiers.iter().any(|m| lag_of(m).is_some()) {
        return Some(Arc::new(baked));
    }
    // Last of all what trails behind, since what it follows may be falling or swinging.
    let baked = Arc::new(baked);
    world.dynamics.baked = Some(baked.clone());
    let trails = trail(&mut world, animation, start, end);
    drop(world);
    Arc::into_inner(baked).map(|baked| Arc::new(Baked { trails, ..baked }))
}

/// Plays the animation through for everything with a lag. Each frame it goes part of the way
/// to where it's headed, so at a steady speed it runs exactly its lag behind.
fn trail(world: &mut Scene, animation: &Animation, start: FrameNumber, end: FrameNumber) -> Vec<Trail> {
    let late: Vec<(Modifier, f32)> = world.modifiers.iter().filter_map(|m| Some((*m, lag_of(m)?))).collect();
    let heading = |world: &Scene, m: &Modifier| world.bones[movers::follows(m).unwrap_or(m.bone)].frame;
    let ranges: Vec<(FrameNumber, FrameNumber, bool)> = late
        .iter()
        .map(|(m, _)| {
            let rig = world.bones[m.bone].rig;
            let (first, last) = animation.range_of(rig);
            (first, last, animation.loops(rig) && last > first)
        })
        .collect();
    let mut trails: Vec<Trail> = late.iter().zip(&ranges).map(|((m, _), (first, ..))| Trail { bone: m.bone, kind: m.kind.index(), start: *first, frames: Vec::new() }).collect();
    // One can follow another, so each is worked out by itself with the rest as they are, again
    // and again until the last in line has it right.
    let rounds = late.len().min(4);
    for _ in 0..rounds {
        for index in 0..late.len() {
            let ((modifier, lag), (first, last, loops)) = (&late[index], ranges[index]);
            let others: Vec<(BoneId, u8, Vec<Xf>, FrameNumber)> = trails.iter().enumerate().filter(|(i, t)| *i != index && !t.frames.is_empty()).map(|(_, t)| (t.bone, t.kind, t.frames.clone(), t.start)).collect();
            let to = if loops { last } else { last.max(end) };
            let from = if loops { first } else { first.min(start) };
            let mut headings = Vec::with_capacity((to - from + 1).max(1) as usize);
            for frame in from..=to.max(from) {
                world.dynamics.live_trails = others.iter().map(|(bone, kind, frames, start)| (*bone, *kind, frames[((frame - start).max(0) as usize).min(frames.len() - 1)])).collect();
                animation.apply(world, frame as f32);
                headings.push(heading(world, modifier));
            }
            let kept = (-1.0 / (lag * animation.fps.max(1.0))).exp();
            let catch_up = |at: Xf, headings: &[Xf]| {
                let mut at = at;
                let mut way = vec![at];
                for next in &headings[1.min(headings.len())..] {
                    at = lerp(*next, at, kept);
                    way.push(at);
                }
                way
            };
            let mut way = catch_up(headings[0], &headings);
            if loops {
                // Gone round until how it began doesn't show, so its end runs into its start.
                let laps = (lag * animation.fps * 7.0 / (last - first) as f32).ceil().min(40.0) as usize;
                for _ in 0..laps {
                    way = catch_up(way[way.len() - 1], &headings);
                }
            }
            (trails[index].frames, trails[index].start) = (way, from);
        }
        if late.len() == 1 {
            break;
        }
    }
    world.dynamics.live_trails.clear();
    trails
}

/// What `bake` found, along with what effects do and where each motion path runs.
pub struct Replay {
    pub baked: Option<Arc<Baked>>,
    pub effects: Option<Arc<Recorded>>,
    pub paths: MotionPaths,
}

/// Which point of a bone a path follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum PathPoint {
    /// Where the bone is, for something that goes places.
    Joint,
    /// The biggest part of the bone as it's drawn, just past its joint.
    Widest,
    /// The far end of the limb it's in, for one that only turns: an upper arm swings the hand.
    Tip,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct PathOf {
    pub bone: BoneId,
    pub point: PathPoint,
}

impl PathOf {
    /// The point as the scene has it now.
    pub fn at(&self, scene: &Scene) -> Vec3 {
        let bone = &scene.bones[self.bone];
        match self.point {
            PathPoint::Joint => bone.head(),
            PathPoint::Widest => bone.widest(),
            PathPoint::Tip => scene.bones[modifiers::limb_tip(scene, self.bone)].tail(),
        }
    }
}

/// Where one path goes, on each frame of the animation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WayTaken {
    pub points: Vec<Vec3>,
    /// The bone's own base and pose on each frame, and those of any control moving it.
    pub held: BTreeMap<BoneId, Vec<(Xf, Xf)>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MotionPaths {
    pub start: FrameNumber,
    pub ways: BTreeMap<PathOf, WayTaken>,
}

/// Plays the animation through, for what can't be worked out from one frame. This is the
/// slow part, so it's given its own copies and can run on another thread.
pub fn replay(scene: Scene, animation: Animation, paths: Vec<PathOf>) -> Replay {
    let mut scene = scene;
    let baked = bake(&scene, &animation);
    scene.dynamics.baked = baked.clone();
    let effects = effects::record(&scene, &animation);
    replay_baked(scene, animation, paths, baked, effects)
}

/// `replay` with the physics and effects already done.
pub fn replay_baked(mut scene: Scene, animation: Animation, paths: Vec<PathOf>, baked: Option<Arc<Baked>>, effects: Option<Arc<Recorded>>) -> Replay {
    let mut taken = MotionPaths { start: animation.start, ways: BTreeMap::new() };
    // A path is for moving keys, which a Shake would leave jumping about under the mouse.
    scene.steady = true;
    if !paths.is_empty() {
        scene.dynamics.baked = baked.clone();
        scene.dynamics.live = None;
        for path in paths.iter().filter(|p| p.bone < scene.bones.len()) {
            let mut holding = vec![path.bone];
            holding.extend(modifiers::ik_moving(&scene, path.bone).into_iter().flat_map(|index| modifiers::controls_of(&scene.modifiers[index])));
            taken.ways.insert(*path, WayTaken { points: Vec::new(), held: holding.into_iter().map(|b| (b, Vec::new())).collect() });
        }
        for frame in animation.start..=animation.end.max(animation.start) {
            animation.apply(&mut scene, frame as f32);
            for (path, way) in &mut taken.ways {
                way.points.push(path.at(&scene));
                for (bone, held) in &mut way.held {
                    held.push((scene.bones[*bone].base, scene.bones[*bone].pose));
                }
            }
        }
    }
    Replay { baked, effects, paths: taken }
}

struct HashWriter(DefaultHasher);

impl std::io::Write for HashWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.write(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Stands for everything a replay depends on, so a new one only runs when it would come
/// out different. It compares the work itself, so no edit can forget to ask for one.
pub fn signature(scene: &Scene, animation: &Animation, paths: &[PathOf]) -> u64 {
    let unkeyed: Vec<(BoneId, Xf, f32)> = scene.bones.iter().enumerate().filter(|(id, _)| !animation.tracks.contains_key(id)).map(|(id, b)| (id, b.pose, b.value)).collect();
    let links: Vec<(BoneLink, Vec3, bool)> = scene.bones.iter().map(|b| (b.link, b.tail_local, b.removed)).collect();
    let parts: Vec<(Vec3, Drive, f32, bool)> = scene.parts.iter().map(|p| (p.size, p.drive, p.transparency, p.removed)).collect();
    let objects: Vec<_> = scene.bones.iter().map(|b| (&b.object, b.on)).filter(|(o, _)| o.is_some()).collect();
    let rigs: Vec<(Xf, bool)> = scene.rigs.iter().map(|r| (r.placement, r.removed)).collect();
    let mut writer = HashWriter(DefaultHasher::new());
    // Smooth Loop bends curves by where the loop ends, and a Spring goes round with it.
    let loops: Vec<_> = animation.clips.iter().filter(|c| c.active).map(|c| (c.start, c.end, c.looping, c.smooth_loop)).collect();
    let range = (animation.start, animation.end, animation.fps, animation.looping, animation.smooth_loop, loops);
    let work = (&scene.modifiers, &animation.tracks, range, (animation.smoothing, scene.dynamics.floor, paths), (unkeyed, links, parts, rigs, objects));
    serde_json::to_writer(&mut writer, &work).expect("this can always be written");
    writer.0.finish()
}
