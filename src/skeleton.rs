//! Making and changing skeletons in the Rigging tab: Roblox `Bone`s, which bend a mesh from
//! inside. A bone is a point with a turn, and what it bends reaches from it to the bones that
//! hang from it. Everything works on the rig at rest, as in `rigging`. No interface code.
//!
//! Moving a bone leaves the ones below where they are, since placing a knee shouldn't move the
//! foot. No change here moves the mesh, which is bound to wherever the bones rest.

use std::collections::{HashMap, HashSet};

use glam::{Quat, Vec3};

use crate::math::Xf;
use crate::modifiers;
use crate::posing::mirrored_name;
use crate::rigging;
use crate::scene::{Bone, BoneId, BoneKind, BoneLink, Drive, PartId, RigId, RigKind, Scene};
use crate::weights;

/// How long a new bone is when nothing says, against how tall the rig is.
const NEW_LENGTH: f32 = 0.08;
/// Closer to the middle than this, against how wide the rig is, and a bone is a middle one.
const MIDDLE: f32 = 0.02;

/// Whether it's one of these bones, and still there.
pub fn is_bone(scene: &Scene, bone: BoneId) -> bool {
    scene.bones.get(bone).is_some_and(|b| !b.removed && b.kind == BoneKind::Skinned)
}

/// A rig's bones, each after what it hangs from.
pub fn bones(scene: &Scene, rig: RigId) -> Vec<BoneId> {
    scene.skinned_order.iter().copied().filter(|b| scene.bones[*b].rig == rig && is_bone(scene, *b)).collect()
}

/// The bone it hangs from.
pub fn parent(scene: &Scene, bone: BoneId) -> Option<BoneId> {
    match scene.bones[bone].link {
        BoneLink::Skinned { parent_bone, .. } => parent_bone,
        _ => None,
    }
}

pub fn children(scene: &Scene, bone: BoneId) -> Vec<BoneId> {
    bones(scene, scene.bones[bone].rig).into_iter().filter(|b| parent(scene, *b) == Some(bone)).collect()
}

/// The bone and everything below it.
pub fn branch(scene: &Scene, bone: BoneId) -> Vec<BoneId> {
    let mut found = vec![bone];
    for b in bones(scene, scene.bones[bone].rig) {
        if parent(scene, b).is_some_and(|p| found.contains(&p)) && !found.contains(&b) {
            found.push(b);
        }
    }
    found
}

/// The part a skeleton's first bone sits in.
fn base(scene: &Scene, rig: RigId) -> Option<PartId> {
    let parts = || scene.rigs[rig].parts.iter().copied().filter(|p| !scene.part_is_removed(*p));
    parts().find(|p| scene.parts[*p].drive == Drive::Root).or_else(|| parts().next())
}

/// Puts a bone somewhere without moving the ones that hang from it.
pub fn set_frame(scene: &mut Scene, bone: BoneId, world: Xf) {
    let below: Vec<(BoneId, Xf)> = children(scene, bone).into_iter().map(|b| (b, scene.bones[b].frame)).collect();
    put(scene, bone, world);
    for (child, at) in &below {
        put_against(scene, *child, world, *at);
    }
    scene.rigs[scene.bones[bone].rig].rigged = true;
    scene.evaluate();
    retail(scene, bone);
}

/// Writes a bone's place against what it hangs from, as that stands now.
fn put(scene: &mut Scene, bone: BoneId, world: Xf) {
    let BoneLink::Skinned { parent_part, parent_bone, .. } = scene.bones[bone].link else { return };
    let from = parent_bone.map(|p| scene.bones[p].frame).or(parent_part.map(|p| scene.parts[p].world)).unwrap_or_default();
    put_against(scene, bone, from, world);
}

fn put_against(scene: &mut Scene, bone: BoneId, from: Xf, world: Xf) {
    if let BoneLink::Skinned { local, .. } = &mut scene.bones[bone].link {
        *local = from.inverse() * world;
        local.rot = local.rot.normalize();
    }
}

/// Works out again how a bone, and those around it, are drawn.
fn retail(scene: &mut Scene, bone: BoneId) {
    let mut around = children(scene, bone);
    around.push(bone);
    around.extend(parent(scene, bone));
    scene.compute_tails_of(&around);
}

/// Sorts bones so each comes after what it hangs from, and ties every parent to its children.
fn relink(scene: &mut Scene, rig: RigId) {
    let mut left: Vec<BoneId> = scene.skinned_order.iter().copied().filter(|b| scene.bones[*b].rig == rig).collect();
    let mut order = Vec::with_capacity(left.len());
    let mut placed = HashSet::new();
    while !left.is_empty() {
        let before = left.len();
        left.retain(|b| {
            let ready = parent(scene, *b).is_none_or(|p| placed.contains(&p));
            if ready {
                placed.insert(*b);
                order.push(*b);
            }
            !ready
        });
        // A loop can't be made here, but nothing should be lost to one.
        if left.len() == before {
            order.append(&mut left);
        }
    }
    for &bone in &order {
        if let BoneLink::Skinned { parent_part, parent_bone, .. } = scene.bones[bone].link {
            scene.bones[bone].parent = parent_bone.or_else(|| parent_part.and_then(|p| scene.part_owner(p)));
        }
    }
    scene.skinned_order.retain(|b| scene.bones[*b].rig != rig);
    scene.skinned_order.append(&mut order);
    rigging::rebuild(scene, rig);
}

fn free_bone_name(scene: &Scene, rig: RigId, wanted: &str, but: Option<BoneId>) -> String {
    let taken = |name: &str| scene.rigs[rig].bones.iter().any(|b| Some(*b) != but && !scene.bones[*b].removed && scene.bones[*b].name == name);
    crate::scene::free_name(if wanted.trim().is_empty() { "Bone" } else { wanted.trim() }, taken)
}

/// Adds a bone, hanging from `from` or starting a skeleton. It takes its parent's turn, and a
/// parent made here that had nothing below it turns to point at it.
pub fn add(scene: &mut Scene, rig: RigId, from: Option<BoneId>, at: Vec3, name: &str) -> Result<BoneId, String> {
    rigging::prepare(scene, rig);
    let part = base(scene, rig).ok_or("That rig has no parts for a bone to go in.")?;
    if let Some(up) = from.filter(|b| scene.bones[*b].source.is_none() && children(scene, *b).is_empty()) {
        aim(scene, up, at);
    }
    let turn = from.map_or(scene.rigs[rig].placement.rot, |b| scene.bones[b].frame.rot);
    let link = BoneLink::Skinned { parent_part: from.is_none().then_some(part), parent_bone: from, local: Xf::IDENTITY };
    let mut bone = Bone::new(free_bone_name(scene, rig, name, None), BoneKind::Skinned, link, from);
    bone.rig = rig;
    let id = scene.bones.len();
    scene.bones.push(bone);
    scene.rigs[rig].bones.push(id);
    scene.skinned_order.push(id);
    put(scene, id, Xf::new(turn, at));
    if matches!(scene.rigs[rig].kind, RigKind::Static | RigKind::Custom) {
        scene.rigs[rig].kind = RigKind::Skinned;
    }
    scene.rigs[rig].rigged = true;
    relink(scene, rig);
    Ok(id)
}

/// Turns a bone so its Y runs toward a point, as Blender has them.
fn aim(scene: &mut Scene, bone: BoneId, at: Vec3) {
    let frame = scene.bones[bone].frame;
    if let Some(way) = (at - frame.pos).try_normalize() {
        let turn = Quat::from_rotation_arc((frame.rot * Vec3::Y).normalize(), way);
        put(scene, bone, Xf::new((turn * frame.rot).normalize(), frame.pos));
        scene.evaluate();
    }
}

/// Where a bone added to the end of this one would go.
pub fn next_spot(scene: &Scene, bone: BoneId) -> Vec3 {
    let b = &scene.bones[bone];
    if children(scene, bone).is_empty() {
        let length = parent(scene, bone).map_or(0.0, |p| scene.bones[p].frame.pos.distance(b.frame.pos));
        let way = (b.tail() - b.head()).normalize_or(Vec3::Y);
        let length = if length > 1e-3 { length * 0.75 } else { height(scene, b.rig) * NEW_LENGTH };
        return b.head() + way * length;
    }
    b.tail()
}

fn height(scene: &Scene, rig: RigId) -> f32 {
    bounds(scene, rig).map_or(1.0, |(low, high)| (high - low).max_element())
}

/// The box around a rig's parts, seen from the rig itself. A part that can't be seen, such as
/// a RootPart, doesn't count unless there's nothing else.
fn bounds(scene: &Scene, rig: RigId) -> Option<(Vec3, Vec3)> {
    let points = surface(scene, rig);
    let (low, high) = points.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(low, high), p| (low.min(*p), high.max(*p)));
    (!points.is_empty()).then_some((low, high))
}

/// Points all over a rig's meshes, or the corners of its boxes, seen from the rig itself.
fn surface(scene: &Scene, rig: RigId) -> Vec<Vec3> {
    let back = scene.rigs[rig].placement.inverse();
    let of = |hidden: bool| -> Vec<Vec3> {
        let mut points = Vec::new();
        for &id in &scene.rigs[rig].parts {
            let part = &scene.parts[id];
            if scene.part_is_removed(id) || (part.transparency > 0.98) != hidden {
                continue;
            }
            match weights::kept_mesh(scene, id) {
                Some(kept) => {
                    let fit = (back * part.world).matrix() * weights::mesh_fit(part, kept);
                    points.extend(kept.positions.iter().map(|p| fit.transform_point3(*p)));
                }
                None => points.extend(crate::scene::BOX_CORNERS.iter().map(|c| (back * part.world).point(*c * part.size * 0.5))),
            }
        }
        points
    };
    let seen = of(false);
    if seen.is_empty() { of(true) } else { seen }
}

/// Deletes bones. What hung from one hangs from its parent now, which also takes over what it
/// moved. Returns every bone that went, with any controls it had.
pub fn delete(scene: &mut Scene, doomed: &[BoneId]) -> Vec<BoneId> {
    let mut gone = Vec::new();
    for &bone in doomed {
        if !is_bone(scene, bone) {
            continue;
        }
        let rig = scene.bones[bone].rig;
        rigging::prepare(scene, rig);
        let BoneLink::Skinned { parent_part, parent_bone, .. } = scene.bones[bone].link else { continue };
        for child in children(scene, bone) {
            let at = scene.bones[child].frame;
            if let BoneLink::Skinned { parent_part: part, parent_bone: up, .. } = &mut scene.bones[child].link {
                (*part, *up) = (parent_part, parent_bone);
            }
            put(scene, child, at);
        }
        let (name, heir) = (scene.bones[bone].name.clone(), parent_bone.map(|p| scene.bones[p].name.clone()));
        weights::each_mesh(scene, rig, |mesh| weights::hand_over(mesh, &name, heir.as_deref()));
        relink(scene, rig);
        gone.extend(modifiers::delete_bones(scene, &[bone]));
        relink(scene, rig);
        scene.rigs[rig].rigged = true;
    }
    scene.evaluate();
    gone
}

/// Whether a bone can be given another name. A mesh on Roblox knows its bones by name, so one
/// of those has to be kept by Kaye first.
pub fn can_rename(scene: &Scene, bone: BoneId) -> bool {
    let parts = &scene.rigs[scene.bones[bone].rig].parts;
    scene.bones[bone].source.is_none() || parts.iter().all(|p| scene.part_is_removed(*p) || scene.parts[*p].mesh_asset.is_none() || weights::kept_mesh(scene, *p).is_some())
}

/// Gives a bone a name nothing else in its rig has, in the meshes too.
pub fn rename(scene: &mut Scene, bone: BoneId, wanted: &str) {
    let rig = scene.bones[bone].rig;
    let name = free_bone_name(scene, rig, wanted, Some(bone));
    let old = std::mem::replace(&mut scene.bones[bone].name, name.clone());
    if old != name {
        weights::each_mesh(scene, rig, |mesh| mesh.bones.iter_mut().filter(|b| **b == old).for_each(|b| b.clone_from(&name)));
        scene.rigs[rig].rigged = true;
    }
}

/// Hangs a bone from another, or from none, leaving it where it is.
pub fn set_parent(scene: &mut Scene, bone: BoneId, up: Option<BoneId>) -> Result<(), String> {
    let rig = scene.bones[bone].rig;
    if let Some(up) = up {
        if !is_bone(scene, up) || scene.bones[up].rig != rig {
            return Err("Only a bone in the same rig can be its parent.".to_string());
        }
        if branch(scene, bone).contains(&up) {
            return Err(format!("{} already hangs from {}, so that would make a loop.", scene.bones[up].name, scene.bones[bone].name));
        }
    }
    rigging::prepare(scene, rig);
    let part = base(scene, rig);
    let at = scene.bones[bone].frame;
    if let BoneLink::Skinned { parent_part, parent_bone, .. } = &mut scene.bones[bone].link {
        (*parent_part, *parent_bone) = (if up.is_none() { part } else { None }, up);
    }
    put(scene, bone, at);
    scene.rigs[rig].rigged = true;
    relink(scene, rig);
    Ok(())
}

/// The share of a body a bone has to hold, with all that hangs from it, to count as a part of it.
const COUNTS: f32 = 0.02;

/// The middle of a body, such as a person's torso, for a root part to go. It goes by how the
/// bones branch and how much of the mesh each one holds, since rigs name their bones anyhow.
/// `ups` are their parents, `at` where they are and `held` how much of the mesh they hold.
pub fn main_spot(ups: &[Option<usize>], at: &[Vec3], held: &[f32]) -> Option<Vec3> {
    let whole: f32 = held.iter().sum();
    if whole <= 0.0 {
        return at.first().copied();
    }
    let mut branch = vec![0.0; ups.len()];
    for (bone, holds) in held.iter().enumerate() {
        let mut up = Some(bone);
        // A loop would never end otherwise.
        for _ in 0..ups.len() {
            let Some(b) = up else { break };
            branch[b] += holds;
            up = ups[b];
        }
    }
    let limbs = |bone: usize| -> Vec<usize> { (0..ups.len()).filter(|b| ups[*b] == Some(bone) && branch[*b] > whole * COUNTS).collect() };
    let mut hips = (0..ups.len()).filter(|b| ups[*b].is_none()).max_by(|a, b| branch[*a].total_cmp(&branch[*b]))?;
    // One that holds nothing and carries it all is there to move the whole rig, often from
    // between the feet.
    while held[hips] <= whole * COUNTS {
        let Some(next) = limbs(hips).into_iter().find(|b| branch[*b] >= branch[hips] * 0.9) else { break };
        hips = next;
    }
    // The next place that limbs come out of is the other end of the torso.
    let chest = |mut bone: usize| {
        for _ in 0..ups.len() {
            let limbs = limbs(bone);
            match limbs.len() {
                0 => return None,
                1 | 2 => bone = *limbs.iter().max_by(|a, b| branch[**a].total_cmp(&branch[**b]))?,
                _ => return Some(bone),
            }
        }
        None
    };
    let out = limbs(hips);
    let chests: Vec<usize> = out.iter().filter_map(|b| chest(*b)).collect();
    Some(if out.len() > 1 && chests.len() == 1 { (at[hips] + at[chests[0]]) * 0.5 } else { at[hips] })
}

/// How much surface each corner of a mesh stands for.
pub fn areas(positions: &[Vec3], indices: &[u32]) -> Vec<f32> {
    let mut areas = vec![0.0; positions.len()];
    for t in indices.chunks_exact(3) {
        let [a, b, c] = [t[0], t[1], t[2]].map(|i| positions[i as usize]);
        let area = (b - a).cross(c - a).length() / 6.0;
        t.iter().for_each(|i| areas[*i as usize] += area);
    }
    areas
}

/// Where the rig's middle is, left to right, seen from the rig itself.
pub fn middle(scene: &Scene, rig: RigId) -> f32 {
    let back = scene.rigs[rig].placement.inverse();
    // The bones with no side to them say it best.
    let mut spine: Vec<f32> = bones(scene, rig).into_iter().filter(|b| mirrored_name(&scene.bones[*b].name).is_none()).map(|b| back.point(scene.bones[b].frame.pos).x).collect();
    let from_mesh = bounds(scene, rig).map_or(0.0, |(low, high)| (low.x + high.x) * 0.5);
    if spine.is_empty() {
        return from_mesh;
    }
    spine.sort_by(f32::total_cmp);
    let spine = spine[spine.len() / 2];
    // Unless they're all off to one side, as the first few of an arm are.
    let width = bounds(scene, rig).map_or(1.0, |(low, high)| high.x - low.x);
    if (spine - from_mesh).abs() < width * 0.05 { spine } else { from_mesh }
}

/// A frame in the rig's own space, seen in a mirror across its middle.
fn reflected(frame: Xf, middle: f32) -> Xf {
    let q = frame.rot;
    Xf::new(Quat::from_xyzw(q.x, -q.y, -q.z, q.w), Vec3::new(middle * 2.0 - frame.pos.x, frame.pos.y, frame.pos.z))
}

/// Makes the other side of these bones, or moves it into place if it's there. A bone that
/// doesn't say which side it's on is given a name that does.
pub fn mirror(scene: &mut Scene, chosen: &[BoneId]) -> Result<Vec<BoneId>, String> {
    let Some(rig) = chosen.first().map(|b| scene.bones[*b].rig) else { return Ok(Vec::new()) };
    let (place, middle) = (scene.rigs[rig].placement, middle(scene, rig));
    let near = bounds(scene, rig).map_or(1.0, |(low, high)| high.x - low.x) * MIDDLE;
    let back = place.inverse();
    let mut pairs: HashMap<BoneId, BoneId> = HashMap::new();
    let mut made = Vec::new();
    for bone in bones(scene, rig).into_iter().filter(|b| chosen.contains(b)) {
        let at = back * scene.bones[bone].frame;
        if mirrored_name(&scene.bones[bone].name).is_none() {
            if (at.pos.x - middle).abs() < near || !can_rename(scene, bone) {
                continue;
            }
            // A character faces -Z, so its right is toward +X.
            let side = if at.pos.x > middle { "R" } else { "L" };
            let name = format!("{}.{side}", scene.bones[bone].name);
            rename(scene, bone, &name);
        }
        // Both sides were picked, so there's nothing to tell which one to copy.
        if made.contains(&bone) {
            continue;
        }
        let Some(name) = mirrored_name(&scene.bones[bone].name) else { continue };
        let to = place * reflected(at, middle);
        let other = match bones(scene, rig).into_iter().find(|b| scene.bones[*b].name == name) {
            Some(other) => other,
            None => {
                let up = parent(scene, bone).map(|p| {
                    let twin = mirrored_name(&scene.bones[p].name).and_then(|n| bones(scene, rig).into_iter().find(|b| scene.bones[*b].name == n));
                    pairs.get(&p).copied().or(twin).unwrap_or(p)
                });
                add(scene, rig, up, to.pos, &name)?
            }
        };
        set_frame(scene, other, to);
        pairs.insert(bone, other);
        made.push(other);
    }
    if made.is_empty() {
        return Err("Those bones are all in the middle, so there's no other side to make.".to_string());
    }
    Ok(made)
}

/// The skeletons Kaye can lay out by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ready {
    Biped,
    Quadruped,
    Tail,
    Wings,
}

impl Ready {
    pub const ALL: [Ready; 4] = [Ready::Biped, Ready::Quadruped, Ready::Tail, Ready::Wings];

    pub fn label(self) -> &'static str {
        match self {
            Ready::Biped => "Biped",
            Ready::Quadruped => "Quadruped",
            Ready::Tail => "Tail",
            Ready::Wings => "Wings",
        }
    }

    /// Whether it's a whole skeleton, not something added to one.
    pub fn is_whole(self) -> bool {
        matches!(self, Ready::Biped | Ready::Quadruped)
    }
}

/// The shape of a rig's mesh, to place joints by.
struct Shape {
    points: Vec<Vec3>,
    low: Vec3,
    size: Vec3,
    middle: f32,
}

impl Shape {
    /// The middle of the mesh around a point, along the axes given as 1.
    fn centered(&self, at: Vec3, along: Vec3) -> Vec3 {
        let reach = self.size.max_element() * 0.07;
        let (mut low, mut high) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        for p in self.points.iter().filter(|p| ((**p - at) * (Vec3::ONE - along)).length() < reach && ((**p - at) * along).length() < reach * 3.0) {
            (low, high) = (low.min(*p), high.max(*p));
        }
        if low.x > high.x { at } else { at + ((low + high) * 0.5 - at) * along }
    }

    /// The middle of whatever passes the test, or nothing.
    fn mean(&self, test: impl Fn(&Vec3) -> bool) -> Option<Vec3> {
        let (sum, count) = self.points.iter().filter(|p| test(p)).fold((Vec3::ZERO, 0), |(sum, n), p| (sum + *p, n + 1));
        (count > 0).then(|| sum / count as f32)
    }

    fn at(&self, x: f32, y: f32, z: f32) -> Vec3 {
        self.low + self.size * Vec3::new(x, y, z)
    }
}

/// Lays a ready-made skeleton out to fit a rig. A tail or wings hang from `from`. The names
/// are the ones Roblox characters have, so animations made for those fit.
pub fn ready_made(scene: &mut Scene, rig: RigId, which: Ready, from: Option<BoneId>) -> Result<Vec<BoneId>, String> {
    let (low, high) = bounds(scene, rig).ok_or("That rig has no parts for bones to go in.")?;
    if which.is_whole() && !bones(scene, rig).is_empty() {
        return Err("That rig already has bones. Delete them first, or add a Tail or Wings to them.".to_string());
    }
    let shape = Shape { points: surface(scene, rig), low, size: (high - low).max(Vec3::splat(1e-3)), middle: middle(scene, rig) };
    // Name, what it hangs from, and where it goes.
    let mut plan: Vec<(String, Option<String>, Vec3)> = Vec::new();
    match which {
        Ready::Biped => biped(&shape, &mut plan),
        Ready::Quadruped => quadruped(&shape, &mut plan),
        Ready::Tail => tail(&shape, from.map(|b| scene.rigs[rig].placement.inverse().point(scene.bones[b].frame.pos)), &mut plan),
        Ready::Wings => wings(&shape, from.map(|b| scene.rigs[rig].placement.inverse().point(scene.bones[b].frame.pos)), &mut plan),
    }
    let place = scene.rigs[rig].placement;
    let mut ids: HashMap<String, BoneId> = HashMap::new();
    let mut made = Vec::new();
    for (name, up, at) in plan {
        let up = up.map_or(from, |up| ids.get(&up).copied());
        let id = add(scene, rig, up, place.point(at), &name)?;
        ids.insert(name, id);
        made.push(id);
    }
    // Those with several bones below don't aim at any of them, so they stand straight.
    for &id in &made {
        if children(scene, id).len() > 1 {
            let at = scene.bones[id].frame.pos;
            set_frame(scene, id, Xf::new(place.rot, at));
        }
    }
    Ok(made)
}

const SIDES: [(&str, f32); 2] = [("Left", -1.0), ("Right", 1.0)];

fn biped(shape: &Shape, plan: &mut Vec<(String, Option<String>, Vec3)>) {
    let tall = shape.size.y;
    let spine = |y: f32| {
        let at = Vec3::new(shape.middle, shape.low.y + tall * y, shape.low.z + shape.size.z * 0.5);
        shape.centered(at, Vec3::Z)
    };
    let mut row = |name: &str, up: Option<&str>, at: Vec3| plan.push((name.to_string(), up.map(str::to_string), at));
    row("LowerTorso", None, spine(0.53));
    row("UpperTorso", Some("LowerTorso"), spine(0.62));
    row("Head", Some("UpperTorso"), spine(0.84));
    for (side, way) in SIDES {
        let out = |p: &Vec3| (p.x - shape.middle) * way;
        let reach = shape.points.iter().map(out).fold(0.0f32, f32::max);
        // The end of the hand, wherever the arms are held.
        let outer = |p: &Vec3| out(p) > reach * 0.94 && p.y > shape.low.y + tall * 0.25;
        let (from, to) = shape.points.iter().filter(|p| outer(p)).fold((f32::INFINITY, f32::NEG_INFINITY), |(l, h), p| (l.min(p.y), h.max(p.y)));
        // An arm hanging straight down is all as far out as its hand, which is the low end.
        let hangs = to - from > tall * 0.15;
        let tip = shape.mean(|p| outer(p) && (!hangs || p.y < from + tall * 0.03)).unwrap_or(Vec3::new(shape.middle + way * reach, shape.low.y + tall * 0.5, spine(0.5).z));
        // Arms held out reach further than shoulders do.
        let wide = (reach * 0.42).min(tall * 0.115);
        let shoulder = Vec3::new(shape.middle + way * wide, shape.low.y + tall * 0.79, spine(0.78).z);
        let along = |t: f32| {
            let at = shoulder.lerp(tip, t);
            // Across the arm, which is up and down for one held out.
            let across = if (tip.x - shoulder.x).abs() > (tip.y - shoulder.y).abs() { Vec3::new(0.0, 1.0, 1.0) } else { Vec3::Z };
            shape.centered(at, across)
        };
        row(&format!("{side}UpperArm"), Some("UpperTorso"), shoulder);
        row(&format!("{side}LowerArm"), Some(&format!("{side}UpperArm")), along(0.42));
        row(&format!("{side}Hand"), Some(&format!("{side}LowerArm")), along(0.8));
        let foot = shape.mean(|p| out(p) > 0.0 && p.y < shape.low.y + tall * 0.06).unwrap_or(Vec3::new(shape.middle + way * tall * 0.06, shape.low.y, spine(0.1).z));
        let hip = Vec3::new(shape.middle + way * out(&foot).clamp(tall * 0.03, tall * 0.1), shape.low.y + tall * 0.5, spine(0.5).z);
        let ankle = shape.centered(Vec3::new(foot.x, shape.low.y + tall * 0.05, hip.z), Vec3::ZERO);
        row(&format!("{side}UpperLeg"), Some("LowerTorso"), hip);
        // A touch forward, so IK knows which way a knee goes.
        row(&format!("{side}LowerLeg"), Some(&format!("{side}UpperLeg")), hip.lerp(ankle, 0.5) - Vec3::Z * tall * 0.008);
        row(&format!("{side}Foot"), Some(&format!("{side}LowerLeg")), ankle);
    }
}

fn quadruped(shape: &Shape, plan: &mut Vec<(String, Option<String>, Vec3)>) {
    // It faces -Z, so its front is where Z is lowest.
    let body = |y: f32, z: f32| {
        let mut at = shape.at(0.5, y, z);
        at.x = shape.middle;
        at
    };
    let mut row = |name: &str, up: Option<&str>, at: Vec3| plan.push((name.to_string(), up.map(str::to_string), at));
    row("LowerTorso", None, body(0.62, 0.76));
    row("UpperTorso", Some("LowerTorso"), body(0.62, 0.45));
    row("Neck", Some("UpperTorso"), body(0.7, 0.24));
    row("Head", Some("Neck"), body(0.85, 0.12));
    for (end, up, z) in [("Front", "UpperTorso", 0.28), ("Back", "LowerTorso", 0.8)] {
        for (side, way) in SIDES {
            let half = shape.low.z + shape.size.z * 0.5;
            let here = |p: &Vec3| (p.x - shape.middle) * way > 0.0 && (p.z < half) == (end == "Front") && p.y < shape.low.y + shape.size.y * 0.08;
            let foot = shape.mean(here).unwrap_or(Vec3::new(shape.middle + way * shape.size.x * 0.3, shape.low.y, shape.low.z + shape.size.z * z));
            let top = Vec3::new(foot.x, shape.low.y + shape.size.y * 0.52, foot.z);
            let ankle = Vec3::new(foot.x, shape.low.y + shape.size.y * 0.06, foot.z);
            let bend = if end == "Front" { 1.0 } else { -1.0 } * shape.size.z * 0.01;
            let name = |part: &str| format!("{side}{end}{part}");
            row(&name("UpperLeg"), Some(up), top);
            row(&name("LowerLeg"), Some(&name("UpperLeg")), top.lerp(ankle, 0.5) + Vec3::Z * bend);
            row(&name("Foot"), Some(&name("LowerLeg")), ankle);
        }
    }
}

fn tail(shape: &Shape, from: Option<Vec3>, plan: &mut Vec<(String, Option<String>, Vec3)>) {
    let back = shape.low.z + shape.size.z;
    let end = shape.mean(|p| p.z > back - shape.size.z * 0.04).unwrap_or(shape.at(0.5, 0.4, 1.0));
    let end = Vec3::new(shape.middle, end.y, back);
    let start = from.unwrap_or(shape.at(0.5, 0.5, 0.5));
    let start = Vec3::new(shape.middle, start.y, start.z);
    const LINKS: usize = 5;
    for i in 0..LINKS {
        // The first sits a little way out of what it hangs from.
        let at = start.lerp(end, 0.2 + 0.8 * i as f32 / LINKS as f32);
        plan.push((format!("Tail{}", i + 1), (i > 0).then(|| format!("Tail{i}")), shape.centered(at, Vec3::Y)));
    }
}

fn wings(shape: &Shape, from: Option<Vec3>, plan: &mut Vec<(String, Option<String>, Vec3)>) {
    let start = from.unwrap_or(shape.at(0.5, 0.7, 0.5));
    for (side, way) in SIDES {
        let out = |p: &Vec3| (p.x - shape.middle) * way;
        let reach = shape.points.iter().map(out).fold(0.0f32, f32::max);
        let tip = shape.mean(|p| out(p) > reach * 0.94).unwrap_or(start + Vec3::X * way * reach);
        let root = Vec3::new(shape.middle + way * reach * 0.1, start.y, start.z);
        for (i, t) in [0.0, 0.35, 0.68].into_iter().enumerate() {
            let at = shape.centered(root.lerp(tip, t), Vec3::Y);
            plan.push((format!("{side}Wing{}", i + 1), (i > 0).then(|| format!("{side}Wing{i}")), if i == 0 { root } else { at }));
        }
    }
}
