//! Rigs from other 3D programs: `.fbx`, `.gltf`, `.glb` and `.obj`. Each comes in as what
//! Roblox would make of it, MeshParts with Bones, so everything else in Kaye works on it as it
//! does on a rig from Studio. The meshes and pictures aren't on Roblox yet, so the project keeps
//! them itself, and the parts name them as `kaye://mesh/…` and `kaye://picture/…`.
//!
//! `fbx` and `gltf` read a file into `Raw`. This turns that into a rig.

mod fbx;
mod gltf;
pub mod kept;
pub mod send;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{Mat3, Mat4, Quat, Vec3};
use rbx_dom_weak::{InstanceBuilder, WeakDom};
use rbx_types::{Color3uint8, ContentId, Ref, Variant, Vector3};

use crate::export::cframe;
use crate::import::{self, Imported};
use crate::math::Xf;
use crate::rbxmesh::{RobloxMesh, Weights};
use crate::sequences::{Found, Keyframe, PoseRow, Sequence};
use kept::{KeptMesh, KeptPicture};

pub const EXTENSIONS: [&str; 4] = ["fbx", "gltf", "glb", "obj"];
/// The most triangles Roblox takes in one mesh.
pub const MOST_TRIANGLES: usize = 20_000;
/// How many studs a meter is.
const STUDS: f32 = 1.0 / 0.28;
/// Something with bones that's taller than this was made with a stud as its unit, in meters.
const TALL: f32 = 3.0;
/// More frames than this is a mistake in the file.
const MOST_FRAMES: usize = 20_000;
/// How far a key can be from where the ones beside it put the bone, before it's worth keeping.
const STRAY: f32 = 0.002;

/// What a file holds, with Y up and in meters.
#[derive(Default)]
struct Raw {
    /// Parents come before children.
    nodes: Vec<RawNode>,
    surfaces: Vec<Surface>,
    motions: Vec<Motion>,
    warnings: Vec<String>,
    /// Its unit says nothing, as in an OBJ, so it's taken as a stud.
    unitless: bool,
}

struct RawNode {
    name: String,
    parent: Option<usize>,
    /// Where it is at rest, against its parent.
    local: Mat4,
    /// Where it was when its mesh was attached, which is the rest pose that counts.
    bound: Option<Mat4>,
    bone: bool,
}

/// One mesh with one material.
#[derive(Clone, Default)]
struct Surface {
    name: String,
    node: usize,
    positions: Vec<Vec3>,
    normals: Vec<Vec3>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
    /// What moves each vertex, or nothing for a mesh that isn't skinned.
    pulls: Vec<Vec<(usize, f32)>>,
    /// Its color, as sRGB.
    color: [f32; 3],
    transparency: f32,
    picture: Option<Arc<Vec<u8>>>,
}

struct Motion {
    name: String,
    fps: f32,
    /// Every node against its parent, frame by frame.
    frames: Vec<Vec<Mat4>>,
}

pub fn is_model(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

pub fn import_file(path: &Path) -> Result<Imported, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("Could not read the file: {e}"))?;
    let name = path.file_name().map_or("model".into(), |n| n.to_string_lossy().into_owned());
    let ending = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    // The libraries that read these can panic on a file that breaks its format's rules.
    let read = || -> Result<Imported, String> {
        let raw = match ending.as_str() {
            "gltf" | "glb" => gltf::read(&bytes, path)?,
            _ => fbx::read(&bytes, path)?,
        };
        build(raw, &name)
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(read)).unwrap_or_else(|_| Err("That file is damaged.".to_string()))
}

/// A file named in a model, looked for beside it. What a model says is only trusted as far as
/// its own folder.
fn beside(model: &Path, named: &str) -> Option<Vec<u8>> {
    let folder = model.parent()?;
    let named = named.replace('\\', "/");
    let file = named.rsplit('/').next().filter(|f| !f.is_empty() && !f.contains(':'))?;
    let inside = !named.starts_with('/') && !named.contains(':') && !named.split('/').any(|step| step == "..");
    let mut places: Vec<PathBuf> = Vec::new();
    if inside {
        places.push(folder.join(&named));
    }
    places.push(folder.join(file));
    places.extend(["textures", "Textures"].map(|sub| folder.join(sub).join(file)));
    if let Some(stem) = model.file_stem() {
        places.push(folder.join(format!("{}.fbm", stem.to_string_lossy())).join(file));
    }
    places.into_iter().find_map(|p| std::fs::read(p).ok())
}

/// The turn and place of a matrix, with any scale left out. A mirrored one is turned the right
/// way out, since a CFrame can't be mirrored.
fn frame_of(m: &Mat4) -> Xf {
    let x = m.x_axis.truncate().normalize_or(Vec3::X);
    let y = m.y_axis.truncate();
    let y = (y - x * x.dot(y)).normalize_or(x.any_orthonormal_vector());
    Xf::new(Quat::from_mat3(&Mat3::from_cols(x, y, x.cross(y))).normalize(), m.w_axis.truncate())
}

fn build(mut raw: Raw, file_name: &str) -> Result<Imported, String> {
    raw.surfaces.retain(|s| !s.indices.is_empty() && !s.positions.is_empty());
    if raw.surfaces.is_empty() {
        return Err("There are no meshes in that file.".into());
    }
    let mut rest: Vec<Mat4> = Vec::with_capacity(raw.nodes.len());
    for node in &raw.nodes {
        rest.push(node.bound.unwrap_or_else(|| node.parent.map_or(Mat4::IDENTITY, |p| rest[p]) * node.local));
    }
    // A file saved in the middle of a pose has its meshes in that pose, but its bones rest where
    // they were attached. A sword in a hand goes back there with the hand.
    let mut posed: Vec<Mat4> = Vec::with_capacity(raw.nodes.len());
    for node in &raw.nodes {
        posed.push(node.parent.map_or(Mat4::IDENTITY, |p| posed[p]) * node.local);
    }
    for surface in raw.surfaces.iter_mut().filter(|s| s.pulls.is_empty()) {
        let (was, is) = (posed[surface.node], rest[surface.node]);
        if was.determinant().abs() < 1e-20 || was.abs_diff_eq(is, 1e-5) {
            continue;
        }
        let back = is * was.inverse();
        let turn = Mat3::from_mat4(back);
        let turn = if turn.determinant().abs() > 1e-20 { turn.inverse().transpose() } else { turn };
        surface.positions.iter_mut().for_each(|p| *p = back.transform_point3(*p));
        surface.normals.iter_mut().for_each(|n| *n = (turn * *n).normalize_or(Vec3::Y));
    }
    // A mesh that moves by itself needs a bone to do it, and so does whatever carries one.
    let moves: HashSet<usize> = (0..raw.nodes.len()).filter(|n| raw.motions.iter().any(|m| m.frames.iter().any(|f| !f[*n].abs_diff_eq(m.frames[0][*n], 1e-5)))).collect();
    if !raw.nodes.iter().any(|n| n.bone) {
        for surface in &raw.surfaces {
            let mut at = Some(surface.node);
            while let Some(node) = at {
                raw.nodes[node].bone |= moves.contains(&node);
                at = raw.nodes[node].parent;
            }
        }
    }
    let above = |mut at: Option<usize>| {
        while let Some(node) = at.filter(|n| !raw.nodes[*n].bone) {
            at = raw.nodes[node].parent;
        }
        at
    };
    let used: HashSet<usize> = raw.surfaces.iter().flat_map(|s| s.pulls.iter().flatten().map(|(b, _)| *b)).collect();
    let carries: HashSet<usize> = raw.surfaces.iter().filter(|s| s.pulls.is_empty()).filter_map(|s| above(Some(s.node))).collect();
    // Blender puts one of these past the end of every chain, only to say how long it is.
    let is_end = |n: usize| {
        raw.nodes[n].name.ends_with("_end") && !used.contains(&n) && !carries.contains(&n) && !raw.nodes.iter().any(|c| c.parent == Some(n))
    };
    let bones: Vec<usize> = (0..raw.nodes.len()).filter(|n| raw.nodes[*n].bone && !is_end(*n)).collect();

    let (mut low, mut high) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
    for p in raw.surfaces.iter().flat_map(|s| &s.positions) {
        (low, high) = (low.min(*p), high.max(*p));
    }
    if !(low.is_finite() && high.is_finite()) {
        return Err("The meshes in that file are damaged.".into());
    }
    let in_studs = raw.unitless || (!bones.is_empty() && high.y - low.y > TALL);
    // Other programs have a character face the other way along Z than Roblox does.
    let turn = if raw.unitless { Mat4::IDENTITY } else { Mat4::from_rotation_y(std::f32::consts::PI) };
    let fit = turn * Mat4::from_scale(Vec3::splat(if in_studs { 1.0 } else { STUDS }));
    let frames: Vec<Xf> = rest.iter().map(|m| frame_of(&(fit * *m))).collect();

    // Poses and weights go by name, so every bone needs one of its own.
    let mut names: HashMap<usize, String> = HashMap::new();
    let mut taken: HashSet<String> = HashSet::new();
    for &bone in &bones {
        let wanted = raw.nodes[bone].name.trim();
        let wanted = if wanted.is_empty() { "Bone" } else { wanted };
        let mut name = wanted.to_string();
        let mut number = 1;
        while !taken.insert(name.clone()) {
            number += 1;
            name = format!("{wanted}.{number}");
        }
        names.insert(bone, name);
    }

    let stem = file_name.rsplit_once('.').map_or(file_name, |(s, _)| s);
    let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
    let root = dom.root_ref();
    let model = dom.insert(root, InstanceBuilder::new("Model").with_name(stem));
    let (mut meshes, mut pictures) = (Vec::new(), Vec::new());
    let mut known: Vec<(Arc<Vec<u8>>, u64)> = Vec::new();
    let mut parts: Vec<(Ref, Xf)> = Vec::new();
    // Several meshes on one skeleton share it, so it sits in a part of its own.
    if raw.surfaces.len() > 1 && !bones.is_empty() {
        let place: HashMap<usize, usize> = bones.iter().enumerate().map(|(i, b)| (*b, i)).collect();
        let mut held = vec![0.0; bones.len()];
        for surface in &raw.surfaces {
            let areas = crate::skeleton::areas(&surface.positions, &surface.indices);
            let carrier = above(Some(surface.node)).filter(|_| surface.pulls.is_empty());
            for (i, area) in areas.iter().enumerate() {
                let pulls = surface.pulls.get(i).into_iter().flatten().copied().chain(carrier.map(|b| (b, 1.0)));
                pulls.for_each(|(b, w)| if let Some(at) = place.get(&b) { held[*at] += w * area });
            }
        }
        let ups: Vec<Option<usize>> = bones.iter().map(|b| above(raw.nodes[*b].parent).and_then(|p| place.get(&p).copied())).collect();
        let spots: Vec<Vec3> = bones.iter().map(|b| frames[*b].pos).collect();
        let at = Xf::new(Quat::IDENTITY, crate::skeleton::main_spot(&ups, &spots, &held).unwrap_or(spots[0]));
        let part = InstanceBuilder::new("Part").with_name("RootPart").with_property("CFrame", cframe(at)).with_property("Size", Vector3::new(1.0, 1.0, 1.0)).with_property("Transparency", 1.0f32).with_property("CanCollide", false);
        parts.push((dom.insert(model, part), at));
    }
    let mut heavy = Vec::new();
    for surface in &raw.surfaces {
        let mesh = mesh_of(surface, &fit, &names, above(Some(surface.node)).filter(|b| names.contains_key(b)));
        if mesh.indices.len() / 3 > MOST_TRIANGLES {
            heavy.push(surface.name.clone());
        }
        let (middle, size) = mesh.bounds();
        // Something flat still has to be some size.
        let size = size.max(Vec3::splat(0.001));
        let at = Xf::new(Quat::IDENTITY, middle);
        let id = kept::new_id();
        let [r, g, b] = surface.color.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
        let mut part = InstanceBuilder::new("MeshPart")
            .with_name(if surface.name.is_empty() { "Mesh" } else { surface.name.as_str() })
            .with_property("CFrame", cframe(at))
            .with_property("Size", Vector3::new(size.x, size.y, size.z))
            .with_property("Color", Variant::Color3uint8(Color3uint8::new(r, g, b)))
            .with_property("Transparency", surface.transparency)
            .with_property("MeshId", ContentId::from(kept::mesh_name(id)));
        if let Some(picture) = &surface.picture {
            let id = match known.iter().find(|(p, _)| p == picture) {
                Some((_, id)) => *id,
                None => {
                    let id = kept::new_id();
                    known.push((picture.clone(), id));
                    pictures.push(KeptPicture { id, data: picture.clone() });
                    id
                }
            };
            part = part.with_property("TextureID", ContentId::from(kept::picture_name(id)));
        }
        meshes.push(KeptMesh { id, mesh: Arc::new(mesh) });
        parts.push((dom.insert(model, part), at));
    }
    let (base, base_at) = parts[0];
    for (part, _) in &parts[1..] {
        dom.insert(*part, InstanceBuilder::new("WeldConstraint").with_property("Part0", Variant::Ref(base)).with_property("Part1", Variant::Ref(*part)));
    }
    if !bones.is_empty() {
        dom.insert(model, InstanceBuilder::new("AnimationController"));
    }
    let mut made: HashMap<usize, Ref> = HashMap::new();
    for &bone in &bones {
        let parent = above(raw.nodes[bone].parent);
        let (under, from) = parent.map_or((base, base_at), |p| (made[&p], frames[p]));
        let local = from.inverse() * frames[bone];
        made.insert(bone, dom.insert(under, InstanceBuilder::new("Bone").with_name(names[&bone].as_str()).with_property("CFrame", cframe(local))));
    }
    if let Some(m) = dom.get_by_ref_mut(model) {
        m.properties.insert(ustr::ustr("PrimaryPart"), Variant::Ref(base));
    }

    let mut out = import::import_dom(&dom, file_name)?;
    out.scene.meshes = meshes;
    out.scene.pictures = pictures;
    out.warnings.append(&mut raw.warnings);
    if !heavy.is_empty() {
        out.warnings.push(format!("{} has more than {MOST_TRIANGLES} triangles, which is the most Roblox takes in one mesh.", heavy.join(", ")));
    }
    let crowded = raw.surfaces.iter().flat_map(|s| &s.pulls).filter(|pulls| pulls.iter().filter(|(b, w)| names.contains_key(b) && *w > 0.005).count() > 4).count();
    if crowded > 0 {
        out.warnings.push(format!("{crowded} points were moved by more than 4 bones, which is the most Roblox has. The strongest 4 were kept."));
    }
    for motion in &raw.motions {
        if let Some(sequence) = sequence_of(motion, &raw, &bones, &names, &frames, &fit, &above) {
            out.sequences.push(Found { rig: Some(0), sequence });
        }
    }
    Ok(out)
}

fn mesh_of(surface: &Surface, fit: &Mat4, names: &HashMap<usize, String>, carrier: Option<usize>) -> RobloxMesh {
    let mut mesh = RobloxMesh { indices: surface.indices.clone(), uvs: surface.uvs.clone(), ..Default::default() };
    let turn = Mat3::from_mat4(*fit);
    mesh.positions = surface.positions.iter().map(|p| fit.transform_point3(*p)).collect();
    mesh.normals = surface.normals.iter().map(|n| (turn * *n).normalize_or(Vec3::Y)).collect();
    let mut listed: BTreeMap<usize, u16> = BTreeMap::new();
    let mut bones = Vec::new();
    let mut index = |bone: usize| {
        *listed.entry(bone).or_insert_with(|| {
            bones.push(names[&bone].clone());
            (bones.len() - 1) as u16
        })
    };
    if !surface.pulls.is_empty() {
        mesh.weights = surface.pulls.iter().map(|pulls| {
            let pulls: Vec<(u16, f32)> = pulls.iter().filter(|(b, w)| names.contains_key(b) && *w > 0.0).map(|(b, w)| (index(*b), *w)).collect();
            weights_of(pulls)
        }).collect();
    } else if let Some(bone) = carrier {
        let whole = weights_of(vec![(index(bone), 1.0)]);
        mesh.weights = vec![whole; mesh.positions.len()];
    }
    mesh.bones = bones;
    mesh
}

/// The four strongest pulls on a vertex, adding up to 255.
pub fn weights_of(mut pulls: Vec<(u16, f32)>) -> Weights {
    pulls.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    pulls.truncate(4);
    let total: f32 = pulls.iter().map(|(_, w)| w).sum();
    let mut out = Weights::default();
    if total <= 0.0 {
        return out;
    }
    for (i, (bone, weight)) in pulls.iter().enumerate() {
        out.bones[i] = *bone;
        out.amounts[i] = (weight / total * 255.0).round() as u8;
    }
    let sum: i32 = out.amounts.iter().map(|a| *a as i32).sum();
    out.amounts[0] = (out.amounts[0] as i32 + 255 - sum).clamp(0, 255) as u8;
    out
}

/// One animation, as the KeyframeSequence Studio would have saved, with only the keys it needs.
#[allow(clippy::too_many_arguments)]
fn sequence_of(motion: &Motion, raw: &Raw, bones: &[usize], names: &HashMap<usize, String>, rest: &[Xf], fit: &Mat4, above: &dyn Fn(Option<usize>) -> Option<usize>) -> Option<Sequence> {
    let mut poses: Vec<Vec<Xf>> = vec![Vec::with_capacity(motion.frames.len()); bones.len()];
    for locals in &motion.frames {
        let mut world: Vec<Mat4> = Vec::with_capacity(locals.len());
        for (node, local) in raw.nodes.iter().zip(locals) {
            world.push(node.parent.map_or(Mat4::IDENTITY, |p| world[p]) * *local);
        }
        let now = |bone: usize| frame_of(&(*fit * world[bone]));
        for (track, &bone) in poses.iter_mut().zip(bones) {
            let (was, is) = match above(raw.nodes[bone].parent) {
                Some(p) => (rest[p].inverse() * rest[bone], now(p).inverse() * now(bone)),
                None => (rest[bone], now(bone)),
            };
            let mut pose = was.inverse() * is;
            if track.last().is_some_and(|last: &Xf| last.rot.dot(pose.rot) < 0.0) {
                pose.rot = -pose.rot;
            }
            track.push(pose);
        }
    }
    let still = |track: &[Xf]| track.iter().all(|p| apart(*p, Xf::IDENTITY) < STRAY);
    let mut frames: BTreeMap<usize, Vec<PoseRow>> = BTreeMap::new();
    for (track, &bone) in poses.iter().zip(bones).filter(|(t, _)| !still(t)) {
        let parent = above(raw.nodes[bone].parent).map(|p| names[&p].clone());
        for frame in needed(track) {
            frames.entry(frame).or_default().push(PoseRow::linear(names[&bone].clone(), parent.clone(), track[frame]));
        }
    }
    if frames.is_empty() {
        return None;
    }
    let last = motion.frames.len() - 1;
    // Its length is where its last key is.
    frames.entry(last).or_default();
    let looping = last > 0 && poses.iter().all(|t| apart(t[0], t[last]) < 0.01);
    let keyframes = frames.into_iter().map(|(frame, poses)| Keyframe { time: frame as f32 / motion.fps, poses, markers: Vec::new() }).collect();
    Some(Sequence { name: motion.name.clone(), looping, priority: None, keyframes, curves: Vec::new(), unreadable: 0 })
}

fn apart(a: Xf, b: Xf) -> f32 {
    a.pos.distance(b.pos) + a.rot.angle_between(b.rot)
}

/// The frames that need a key, for straight lines between them to follow the motion.
fn needed(track: &[Xf]) -> Vec<usize> {
    let last = track.len() - 1;
    let mut keep = vec![0];
    let mut from = 0;
    while from < last {
        let fits = |to: usize| (from + 1..to).all(|at| apart(crate::dynamics::lerp(track[from], track[to], (at - from) as f32 / (to - from) as f32), track[at]) < STRAY);
        let mut to = from + 1;
        // Long stretches that keep still or go straight are taken in a leap.
        let mut step = 1;
        while to < last && fits((to + step).min(last)) {
            to = (to + step).min(last);
            step *= 2;
        }
        while to < last && fits(to + 1) {
            to += 1;
        }
        keep.push(to);
        from = to;
    }
    keep
}

/// Both formats keep colors as light, and Roblox as they look.
fn to_srgb(light: f32) -> f32 {
    let light = light.clamp(0.0, 1.0);
    if light <= 0.003_130_8 { light * 12.92 } else { 1.055 * light.powf(1.0 / 2.4) - 0.055 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sword_goes_back_to_rest_with_the_hand() {
        // The hand rests at 1 and was saved lifted to 3, with the sword a step out from it.
        let at = |x: f32, y: f32| Mat4::from_translation(Vec3::new(x, y, 0.0));
        let node = |name: &str, parent, local, bound| RawNode { name: name.into(), parent, local, bound, bone: name == "Hand" };
        let block = |node, x: f32, y: f32| Surface { name: format!("Block{node}"), node, positions: vec![Vec3::new(x, y, 0.0), Vec3::new(x + 0.1, y, 0.0), Vec3::new(x, y + 0.1, 0.1)], normals: vec![Vec3::Y; 3], uvs: vec![[0.0; 2]; 3], indices: vec![0, 1, 2], ..Default::default() };
        let body = Surface { pulls: vec![vec![(0, 1.0)]; 3], ..block(2, 0.0, 1.0) };
        let nodes = vec![node("Hand", None, at(0.0, 3.0), Some(at(0.0, 1.0))), node("Sword", Some(0), at(1.0, 0.0), None), node("Body", None, Mat4::IDENTITY, None)];
        let made = build(Raw { nodes, surfaces: vec![body, block(1, 1.0, 3.0)], unitless: true, ..Default::default() }, "posed.glb").unwrap();
        let low = made.scene.meshes[1].mesh.bounds();
        assert!((low.0.y - low.1.y / 2.0 - 1.0).abs() < 1e-4, "{low:?}");
    }
}
