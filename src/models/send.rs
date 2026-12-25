//! Puts meshes Kaye keeps on Roblox, where a MeshPart needs them to be. No interface code.
//!
//! They go up as one `.glb` model, which Roblox makes into MeshParts. Kaye then only wants the
//! IDs of the meshes and pictures in those: the parts, bones and animations it writes itself,
//! as for any other rig. Each mesh is read back first, since Roblox doesn't promise to keep
//! bones and weights.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex, PoisonError};

use glam::{Mat3, Quat, Vec3};
use rbx_dom_weak::types::{ContentId, Ref, Variant};
use rbx_dom_weak::{InstanceBuilder, WeakDom};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ustr::ustr;

use super::MOST_TRIANGLES;
use super::kept::{mesh_id, picture_id, print_of};
use crate::assets::NoAsset;
use crate::import::{MESH_PROPS, TEXTURE_PROPS, content_prop};
use crate::login::Login;
use crate::math::Xf;
use crate::publish::{self, Creator, Kind, Servers, Trouble, Upload};
use crate::rbxmesh::{self, RobloxMesh, Weights, asset_id};
use crate::scene::{BoneId, PartId, RigId, Scene};
use crate::skeleton;
use crate::weights::{kept_mesh, kept_parts, mesh_fit};

/// What the meshes in the file are called, with their place after it.
const NAME: &str = "KayeMesh";
/// How far a bone can be from where it was when its mesh went up, in studs and radians.
const CLOSE: f32 = 2e-3;

/// What's on Roblox already. It's no part of undo, since undoing takes nothing off Roblox.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sent {
    meshes: Vec<SentMesh>,
    /// Pictures by Kaye's own IDs, and Roblox's.
    pictures: Vec<(u64, u64)>,
}

/// A mesh as it went up, with where its bones were, which is part of the file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct SentMesh {
    print: u64,
    size: Vec3,
    binds: Vec<(String, Xf)>,
    /// More than one when it had too many triangles for a single mesh.
    ids: Vec<u64>,
}

impl Sent {
    pub fn is_empty(&self) -> bool {
        self.meshes.is_empty() && self.pictures.is_empty()
    }

    pub fn take_in(&mut self, other: Sent) {
        for mesh in other.meshes {
            self.meshes.retain(|m| !same(m, &mesh));
            self.meshes.push(mesh);
        }
        for (ours, theirs) in other.pictures {
            self.pictures.retain(|(id, _)| *id != ours);
            self.pictures.push((ours, theirs));
        }
    }

    fn mesh(&self, wanted: &SentMesh) -> Option<&SentMesh> {
        self.meshes.iter().find(|m| same(m, wanted))
    }

    fn picture(&self, id: u64) -> Option<u64> {
        self.pictures.iter().find(|(ours, _)| *ours == id).map(|(_, theirs)| *theirs)
    }
}

fn same(a: &SentMesh, b: &SentMesh) -> bool {
    let near = |a: &Xf, b: &Xf| a.pos.distance(b.pos) < CLOSE && a.rot.angle_between(b.rot) < CLOSE * 2.0;
    a.print == b.print && a.size.distance(b.size) < CLOSE && a.binds.len() == b.binds.len() && a.binds.iter().zip(&b.binds).all(|((n, x), (m, y))| n == m && near(x, y))
}

/// A part's mesh as it would go up now.
fn as_it_is(scene: &Scene, rest: &crate::scene::RestPose, part: PartId) -> Option<SentMesh> {
    let mesh = kept_mesh(scene, part)?;
    let used: HashSet<&str> = mesh.weights.iter().flat_map(|w| (0..4).filter(|i| w.amounts[*i] > 0).filter_map(|i| mesh.bones.get(w.bones[i] as usize))).map(String::as_str).collect();
    let from = rest.parts[part].inverse();
    let mut binds: Vec<(String, Xf)> = skeleton::bones(scene, scene.parts[part].rig).into_iter().filter(|b| used.contains(scene.bones[*b].name.as_str())).map(|b| (scene.bones[b].name.clone(), from * rest.bones[b])).collect();
    binds.sort_by(|a, b| a.0.cmp(&b.0));
    Some(SentMesh { print: print_of(mesh), size: scene.parts[part].size, binds, ids: Vec::new() })
}

fn picture_of(scene: &Scene, part: PartId) -> Option<u64> {
    scene.parts[part].texture_asset.as_deref().and_then(picture_id)
}

/// The parts of a rig whose meshes or pictures aren't on Roblox as they are now.
pub fn unsent(scene: &Scene, rig: RigId) -> Vec<PartId> {
    let parts = kept_parts(scene, rig);
    if parts.is_empty() {
        return parts;
    }
    let rest = scene.rest_pose();
    let there = |part: PartId| as_it_is(scene, &rest, part).is_none_or(|mesh| scene.sent.mesh(&mesh).is_some()) && picture_of(scene, part).is_none_or(|p| scene.sent.picture(p).is_some());
    parts.into_iter().filter(|p| !there(*p)).collect()
}

/// Everything needed to send a rig's meshes, taken so that it can go on elsewhere.
pub struct Job {
    files: Vec<Part>,
    pictures: HashMap<u64, Arc<Vec<u8>>>,
}

/// One file's worth: parts that are turned the same way.
struct Part {
    glb: Vec<u8>,
    meshes: Vec<Going>,
}

struct Going {
    mesh: SentMesh,
    picture: Option<u64>,
    pieces: Vec<RobloxMesh>,
}

pub fn job(scene: &Scene, rig: RigId) -> Result<Job, String> {
    let rest = scene.rest_pose();
    let base = scene.rigs[rig].placement.inverse();
    // A mesh comes back the way it lies in the file, which has to be how it lies in its part.
    let mut turns: Vec<(Quat, Vec<PartId>)> = Vec::new();
    for part in unsent(scene, rig) {
        let turn = (base * rest.parts[part]).rot;
        match turns.iter_mut().find(|(t, _)| t.angle_between(turn) < 1e-3) {
            Some((_, parts)) => parts.push(part),
            None => turns.push((turn, vec![part])),
        }
    }
    if turns.is_empty() {
        return Err("Its meshes are all on Roblox already.".to_string());
    }
    let mut files = Vec::new();
    for (turn, parts) in turns {
        let (glb, pieces) = write(scene, rig, &parts, turn)?;
        let meshes = parts.iter().zip(pieces).filter_map(|(part, pieces)| Some(Going { mesh: as_it_is(scene, &rest, *part)?, picture: picture_of(scene, *part), pieces })).collect();
        files.push(Part { glb, meshes });
    }
    let pictures = scene.pictures.iter().map(|p| (p.id, p.data.clone())).collect();
    Ok(Job { files, pictures })
}

/// The rig's meshes and bones as a `.glb`, for Studio's own Importer.
pub fn model_file(scene: &Scene, rig: RigId) -> Result<Vec<u8>, String> {
    let parts = kept_parts(scene, rig);
    if parts.is_empty() {
        return Err("Its meshes are on Roblox already, so Studio can use it as a .rbxm.".to_string());
    }
    write(scene, rig, &parts, Quat::IDENTITY).map(|(file, _)| file)
}

/// Files that are on Roblox already, and their IDs. Sending can fail after that, and trying
/// again mustn't leave a second copy on someone's account.
#[derive(Default)]
pub struct Already(HashMap<(u64, Creator), u64>);

/// Sends it all, and gives what to note in the project. `fetch` downloads an asset by its ID.
#[allow(clippy::too_many_arguments)]
pub fn send(servers: &Servers, login: &Login, user: u64, creator: Creator, name: &str, job: &Job, fetch: &dyn Fn(u64) -> Result<Vec<u8>, NoAsset>, already: &Mutex<Already>) -> Result<Sent, Trouble> {
    let mut sent = Sent::default();
    let print = |file: &[u8]| {
        let mut hasher = DefaultHasher::new();
        file.hash(&mut hasher);
        (hasher.finish(), creator)
    };
    let known = || already.lock().unwrap_or_else(PoisonError::into_inner);
    let upload = |kind: Kind, name: String, file: Vec<u8>| -> Result<u64, Trouble> {
        let print = print(&file);
        if let Some(id) = known().0.get(&print) {
            return Ok(*id);
        }
        let id = publish::publish(servers, login, user, &Upload { description: name.clone(), name, creator, kind, file })?.id;
        known().0.insert(print, id);
        Ok(id)
    };
    // One that came out wrong is no use, so trying again sends a new one.
    let spoiled = |file: &[u8], trouble: Trouble| {
        known().0.remove(&print(file));
        trouble
    };
    for (index, part) in job.files.iter().enumerate() {
        let title = if index == 0 { name.to_string() } else { format!("{name} {}", index + 1) };
        let model = upload(Kind::Glb, title, part.glb.clone())?;
        let came = parts_in(&patient(servers, fetch, model)?).ok_or_else(|| spoiled(&part.glb, lost("Kaye couldn't read the model Roblox made")))?;
        let mut number = 0;
        for going in &part.meshes {
            let mut ids = Vec::new();
            for piece in &going.pieces {
                let made = came.iter().find(|m| m.number == Some(number)).or(came.first().filter(|_| came.len() == 1)).ok_or_else(|| spoiled(&part.glb, lost("Roblox left a mesh out")))?;
                number += 1;
                let file = patient(servers, fetch, made.mesh)?;
                rbxmesh::parse(&file).map_err(Trouble::File).and_then(|theirs| check(piece, &theirs)).map_err(|trouble| spoiled(&part.glb, trouble))?;
                ids.push(made.mesh);
                if let (Some(ours), Some(theirs)) = (going.picture, made.picture) {
                    sent.take_in(Sent { pictures: vec![(ours, theirs)], ..Sent::default() });
                }
            }
            sent.meshes.push(SentMesh { ids, ..going.mesh.clone() });
        }
    }
    // Any picture that didn't come through with its mesh goes up by itself.
    for picture in job.files.iter().flat_map(|f| &f.meshes).filter_map(|m| m.picture) {
        if let Some(file) = job.pictures.get(&picture).filter(|_| sent.picture(picture).is_none()) {
            let (file, jpeg) = as_web_picture(file).map_err(Trouble::File)?;
            let up = upload(if jpeg { Kind::Jpeg } else { Kind::Png }, format!("{name} Texture"), file)?;
            sent.pictures.push((picture, up));
        }
    }
    Ok(sent)
}

fn lost(what: &str) -> Trouble {
    Trouble::Lost(what.to_string())
}

/// A new asset can take a moment before it can be downloaded.
fn patient(servers: &Servers, fetch: &dyn Fn(u64) -> Result<Vec<u8>, NoAsset>, id: u64) -> Result<Vec<u8>, Trouble> {
    for _ in 0..40 {
        match fetch(id) {
            Ok(bytes) => return Ok(bytes),
            Err(NoAsset::Key) => return Err(Trouble::Download),
            Err(_) => std::thread::sleep(servers.pause),
        }
    }
    Err(lost("Roblox hasn't let Kaye download it yet"))
}

struct Made {
    number: Option<usize>,
    mesh: u64,
    picture: Option<u64>,
}

/// The MeshParts in the model Roblox made.
fn parts_in(file: &[u8]) -> Option<Vec<Made>> {
    let dom = if file.starts_with(b"<roblox!") { rbx_binary::from_reader(file).ok()? } else { rbx_xml::from_reader_default(file).ok()? };
    let number_in = |name: &str| {
        let after = &name[name.find(NAME)? + NAME.len()..];
        after.chars().take_while(char::is_ascii_digit).collect::<String>().parse().ok()
    };
    let mut made = Vec::new();
    for part in dom.descendants().filter(|i| i.class == "MeshPart") {
        let mut number = number_in(&part.name);
        let mut up = part.parent();
        while let Some(inst) = dom.get_by_ref(up).filter(|_| number.is_none()) {
            number = number_in(&inst.name);
            up = inst.parent();
        }
        let look = part.children().iter().filter_map(|c| dom.get_by_ref(*c)).find(|c| c.class == "SurfaceAppearance");
        let picture = look.and_then(|l| content_prop(l, crate::import::COLOR_MAP_PROPS)).or_else(|| content_prop(part, TEXTURE_PROPS));
        made.extend(content_prop(part, MESH_PROPS).as_deref().and_then(asset_id).map(|mesh| Made { number, mesh, picture: picture.as_deref().and_then(asset_id) }));
    }
    (!made.is_empty()).then_some(made)
}

/// Whether what Roblox made still is the mesh that went up.
fn check(ours: &RobloxMesh, theirs: &RobloxMesh) -> Result<(), Trouble> {
    if !ours.weights.is_empty() {
        let names = |mesh: &RobloxMesh| -> HashSet<String> { mesh.weights.iter().flat_map(|w| (0..4).filter(|i| w.amounts[*i] > 0).filter_map(|i| mesh.bones.get(w.bones[i] as usize).cloned())).collect() };
        if theirs.weights.is_empty() || !names(ours).is_subset(&names(theirs)) {
            return Err(lost("Roblox didn't keep its bones"));
        }
    }
    let (a, b) = (shape_of(ours), shape_of(theirs));
    let grown = b.0 / a.0;
    let most = a.0.max_element();
    let stretched = (0..3).filter(|i| a.0[*i] > most * 0.02).any(|i| (grown[i] / (b.0.max_element() / most) - 1.0).abs() > 0.03);
    if stretched || (a.1 - b.1).abs().max_element() > 0.05 {
        return Err(lost("Roblox turned or changed its shape"));
    }
    if !ours.weights.is_empty() && !held_alike(ours, theirs) {
        return Err(lost("its bones came out holding other places"));
    }
    Ok(())
}

/// Whether spots all over a mesh are still held by the bones they were. A few can differ, where
/// two bones share one about evenly.
fn held_alike(ours: &RobloxMesh, theirs: &RobloxMesh) -> bool {
    let within = |mesh: &RobloxMesh| {
        let (middle, size) = mesh.bounds();
        move |p: Vec3| (p - middle) / size.max_element()
    };
    let (from, to) = (within(ours), within(theirs));
    let holder = |mesh: &RobloxMesh, v: usize| {
        let w = mesh.weights.get(v)?;
        let most = (0..4).max_by_key(|i| w.amounts[*i])?;
        mesh.bones.get(w.bones[most] as usize).filter(|_| w.amounts[most] > 0).cloned()
    };
    let there: Vec<Vec3> = theirs.positions.iter().map(|p| to(*p)).collect();
    let step = (ours.positions.len() / 200).max(1);
    let (mut looked, mut right) = (0, 0);
    for v in (0..ours.positions.len()).step_by(step) {
        let (Some(bone), at) = (holder(ours, v), from(ours.positions[v])) else { continue };
        looked += 1;
        // Corners in the same place can be any of the ones that meet there.
        let near = there.iter().map(|p| p.distance(at)).fold(f32::INFINITY, f32::min) + 1e-4;
        right += usize::from(near < 0.02 && there.iter().enumerate().any(|(i, p)| p.distance(at) <= near && holder(theirs, i).as_ref() == Some(&bone)));
    }
    right * 10 >= looked * 9
}

/// How big a mesh is, and where most of it is within that, which says which way it's turned.
fn shape_of(mesh: &RobloxMesh) -> (Vec3, Vec3) {
    let (middle, size) = mesh.bounds();
    let (mut whole, mut sum) = (0.0, Vec3::ZERO);
    for t in mesh.indices.chunks_exact(3) {
        let [a, b, c] = [t[0], t[1], t[2]].map(|i| mesh.positions[i as usize]);
        let area = (b - a).cross(c - a).length();
        whole += area;
        sum += (a + b + c) / 3.0 * area;
    }
    (size, if whole > 0.0 { (sum / whole - middle) / size.max(Vec3::splat(size.max_element() * 0.02)) } else { Vec3::ZERO })
}

/// Puts Roblox's IDs in place of Kaye's own in a rig's model. Whatever isn't on Roblox stays.
pub fn put_ids(dom: &mut WeakDom, scene: &Scene, rig: RigId) {
    let parts = kept_parts(scene, rig);
    if parts.is_empty() && scene.pictures.is_empty() {
        return;
    }
    let rest = scene.rest_pose();
    let known: HashMap<u64, Vec<u64>> = parts.iter().filter_map(|p| Some((mesh_id(scene.parts[*p].mesh_asset.as_deref()?)?, scene.sent.mesh(&as_it_is(scene, &rest, *p)?)?.ids.clone()))).collect();
    let all: Vec<Ref> = dom.descendants().filter(|i| i.class == "MeshPart").map(|i| i.referent()).collect();
    for part in all {
        let Some(inst) = dom.get_by_ref_mut(part) else { continue };
        if let Some(theirs) = content_prop(inst, TEXTURE_PROPS).as_deref().and_then(picture_id).and_then(|p| scene.sent.picture(p)) {
            inst.properties.remove(&ustr("TextureContent"));
            inst.properties.insert(ustr("TextureID"), Variant::ContentId(address(theirs)));
        }
        let Some(ids) = content_prop(inst, MESH_PROPS).as_deref().and_then(mesh_id).and_then(|id| known.get(&id)) else { continue };
        inst.properties.remove(&ustr("MeshContent"));
        inst.properties.insert(ustr("MeshId"), Variant::ContentId(address(ids[0])));
        let (name, under, like) = (inst.name.clone(), inst.parent(), inst.properties.clone());
        // Every piece lies in its part as the whole does, so they all go in the same place.
        for id in &ids[1..] {
            let mut piece = InstanceBuilder::new("MeshPart").with_name(name.clone());
            for (key, value) in &like {
                piece = piece.with_property(*key, value.clone());
            }
            let piece = dom.insert(under, piece.with_property("MeshId", Variant::ContentId(address(*id))));
            dom.insert(piece, InstanceBuilder::new("WeldConstraint").with_property("Part0", Variant::Ref(part)).with_property("Part1", Variant::Ref(piece)));
        }
    }
}

fn address(id: u64) -> ContentId {
    format!("rbxassetid://{id}").as_str().into()
}

/// Cuts a mesh into ones Roblox takes, each across the way it's longest. Every piece gets a
/// speck at both ends of the whole, so that all of them have its size and middle.
fn cut(mesh: &RobloxMesh) -> Vec<RobloxMesh> {
    let faces: Vec<[u32; 3]> = mesh.indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
    if faces.len() <= MOST_TRIANGLES {
        return vec![mesh.clone()];
    }
    let middle = |f: &[u32; 3]| f.iter().map(|i| mesh.positions[*i as usize]).sum::<Vec3>() / 3.0;
    let (mut whole, mut done) = (vec![faces], Vec::new());
    while let Some(mut faces) = whole.pop() {
        // Room for the specks.
        if faces.len() <= MOST_TRIANGLES - 2 {
            done.push(faces);
            continue;
        }
        let (low, high) = faces.iter().map(middle).fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(l, h), p| (l.min(p), h.max(p)));
        let across = (high - low).max_position();
        faces.sort_by(|a, b| middle(a)[across].total_cmp(&middle(b)[across]));
        let rest = faces.split_off(faces.len() / 2);
        whole.push(rest);
        whole.push(faces);
    }
    let (center, size) = mesh.bounds();
    let speck = size.max_element() * 1e-4;
    done.into_iter().map(|faces| {
        let mut piece = RobloxMesh { bones: mesh.bones.clone(), ..Default::default() };
        let mut placed: HashMap<u32, u32> = HashMap::new();
        for vertex in faces.iter().flatten() {
            let index = *placed.entry(*vertex).or_insert_with(|| {
                let from = *vertex as usize;
                piece.positions.push(mesh.positions[from]);
                piece.normals.push(mesh.normals[from]);
                piece.uvs.push(mesh.uvs[from]);
                piece.weights.extend(mesh.weights.get(from));
                piece.positions.len() as u32 - 1
            });
            piece.indices.push(index);
        }
        for way in [-1.0, 1.0] {
            let corner = center + size * 0.5 * way;
            let first = piece.positions.len() as u32;
            for off in [Vec3::ZERO, Vec3::new(-speck, 0.0, 0.0) * way, Vec3::new(0.0, -speck, 0.0) * way] {
                piece.positions.push(corner + off);
                piece.normals.push(Vec3::Z);
                piece.uvs.push([0.0; 2]);
                if let Some(weights) = piece.weights.first().copied() {
                    piece.weights.push(weights);
                }
            }
            piece.indices.extend([first, first + 1, first + 2]);
        }
        piece
    }).collect()
}

/// The parts of a `.glb` as they're filled in.
#[derive(Default)]
struct Glb {
    bytes: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Glb {
    fn view(&mut self, bytes: &[u8], target: Option<u32>) -> usize {
        while self.bytes.len() % 4 != 0 {
            self.bytes.push(0);
        }
        let mut view = json!({ "buffer": 0, "byteOffset": self.bytes.len(), "byteLength": bytes.len() });
        if let Some(target) = target {
            view["target"] = json!(target);
        }
        self.bytes.extend(bytes);
        self.views.push(view);
        self.views.len() - 1
    }

    fn list(&mut self, bytes: Vec<u8>, count: usize, component: u32, shape: &str, target: Option<u32>) -> usize {
        let view = self.view(&bytes, target);
        self.accessors.push(json!({ "bufferView": view, "componentType": component, "count": count, "type": shape }));
        self.accessors.len() - 1
    }
}

const FLOAT: u32 = 5126;
const VERTICES: Option<u32> = Some(34962);

fn floats(list: impl IntoIterator<Item = f32>) -> Vec<u8> {
    list.into_iter().flat_map(f32::to_le_bytes).collect()
}

/// The middle of a rig's body, seen from the rig itself. Studio's Importer puts the root part
/// at the middle of the file, which would be between the feet.
fn middle_of(scene: &Scene, bones: &[BoneId], frames: &[Xf], parts: &[PartId]) -> Vec3 {
    let place: HashMap<&str, usize> = bones.iter().enumerate().map(|(i, b)| (scene.bones[*b].name.as_str(), i)).collect();
    let mut held = vec![0.0; bones.len()];
    for part in parts {
        let Some(mesh) = kept_mesh(scene, *part) else { continue };
        let fit = mesh_fit(&scene.parts[*part], mesh);
        let positions: Vec<Vec3> = mesh.positions.iter().map(|p| fit.transform_point3(*p)).collect();
        for (area, w) in skeleton::areas(&positions, &mesh.indices).into_iter().zip(&mesh.weights) {
            for i in (0..4).filter(|i| w.amounts[*i] > 0) {
                if let Some(at) = mesh.bones.get(w.bones[i] as usize).and_then(|n| place.get(n.as_str())) {
                    held[*at] += area * f32::from(w.amounts[i]) / 255.0;
                }
            }
        }
    }
    let ups: Vec<Option<usize>> = bones.iter().map(|b| skeleton::parent(scene, *b).and_then(|p| bones.iter().position(|o| *o == p))).collect();
    let spots: Vec<Vec3> = frames.iter().map(|f| f.pos).collect();
    skeleton::main_spot(&ups, &spots, &held).unwrap_or_default()
}

/// Characters look along +Z in a `.glb`, and Roblox turns every one it takes to look along -Z.
/// A point or direction of Roblox's, as it goes in the file.
fn about(v: Vec3) -> Vec3 {
    Vec3::new(-v.x, v.y, -v.z)
}

/// A rig's meshes at rest as a `.glb`, one unit to a stud, with each mesh's pieces as Roblox
/// should make them. `turn` is which way of the rig's is straight ahead once they're there.
fn write(scene: &Scene, rig: RigId, parts: &[PartId], turn: Quat) -> Result<(Vec<u8>, Vec<Vec<RobloxMesh>>), String> {
    let rest = scene.rest_pose();
    let back = scene.rigs[rig].placement.inverse();
    let bones = skeleton::bones(scene, rig);
    let frames: Vec<Xf> = bones.iter().map(|b| back * rest.bones[*b]).collect();
    let middle = middle_of(scene, &bones, &frames, parts);
    let space = Xf::new(turn, Vec3::ZERO).inverse() * Xf::new(Quat::IDENTITY, -middle) * back;
    let half = Xf::new(Quat::from_xyzw(0.0, 1.0, 0.0, 0.0), Vec3::ZERO);
    let frames: Vec<Xf> = bones.iter().map(|b| half * space * rest.bones[*b]).collect();
    let place: HashMap<&str, u16> = bones.iter().enumerate().map(|(i, b)| (scene.bones[*b].name.as_str(), i as u16)).collect();

    let mut glb = Glb::default();
    let (mut nodes, mut roots) = (Vec::new(), Vec::new());
    for (i, bone) in bones.iter().enumerate() {
        let up = skeleton::parent(scene, *bone).and_then(|p| bones.iter().position(|b| *b == p));
        let local = up.map_or(frames[i], |p| frames[p].inverse() * frames[i]);
        let children: Vec<usize> = skeleton::children(scene, *bone).iter().filter_map(|c| bones.iter().position(|b| b == c)).collect();
        let mut node = json!({ "name": scene.bones[*bone].name, "translation": local.pos.to_array(), "rotation": local.rot.normalize().to_array() });
        if !children.is_empty() {
            node["children"] = json!(children);
        }
        nodes.push(node);
        if up.is_none() {
            roots.push(i);
        }
    }
    // Everything that's skinned has to share one node above it.
    let holder = nodes.len();
    let mut held = roots.clone();
    let bound = frames.iter().flat_map(|f| f.inverse().matrix().to_cols_array());
    let binds = (!bones.is_empty()).then(|| glb.list(floats(bound), bones.len(), FLOAT, "MAT4", None));

    let (mut meshes, mut materials, mut images) = (Vec::new(), Vec::new(), Vec::new());
    let mut known: BTreeMap<Option<u64>, usize> = BTreeMap::new();
    let mut out = Vec::new();
    let mut mesh_nodes = Vec::new();
    let mut skinned_any = false;
    for &part in parts {
        let Some(mesh) = kept_mesh(scene, part) else { continue };
        if mesh.indices.is_empty() {
            return Err(format!("{} has nothing in its mesh.", scene.parts[part].name));
        }
        let fit = (space * rest.parts[part]).matrix() * mesh_fit(&scene.parts[part], mesh);
        let normal = Mat3::from_mat4(fit).inverse().transpose();
        let mut there = RobloxMesh::clone(mesh);
        there.positions.iter_mut().for_each(|p| *p = fit.transform_point3(*p));
        there.normals.iter_mut().for_each(|n| *n = (normal * *n).normalize_or(Vec3::Y));
        there.uvs.resize(there.positions.len(), [0.0; 2]);
        let picture = picture_of(scene, part);
        let material = match known.get(&picture) {
            Some(at) => *at,
            None => {
                let mut look = json!({ "metallicFactor": 0.0, "roughnessFactor": 0.8 });
                if let Some(file) = picture.and_then(|id| scene.pictures.iter().find(|p| p.id == id)) {
                    let (file, jpeg) = as_web_picture(&file.data)?;
                    let view = glb.view(&file, None);
                    images.push(json!({ "bufferView": view, "mimeType": if jpeg { "image/jpeg" } else { "image/png" }, "name": format!("KayePicture{}", images.len()) }));
                    look["baseColorTexture"] = json!({ "index": images.len() - 1 });
                }
                materials.push(json!({ "name": format!("KayeLook{}", materials.len()), "pbrMetallicRoughness": look }));
                known.insert(picture, materials.len() - 1);
                materials.len() - 1
            }
        };
        let pieces = cut(&there);
        for piece in &pieces {
            let count = piece.positions.len();
            let (middle, size) = piece.bounds();
            let middle = about(middle);
            let spots = glb.list(floats(piece.positions.iter().flat_map(|p| about(*p).to_array())), count, FLOAT, "VEC3", VERTICES);
            glb.accessors[spots]["min"] = json!((middle - size * 0.5).to_array());
            glb.accessors[spots]["max"] = json!((middle + size * 0.5).to_array());
            let mut has = json!({
                "POSITION": spots,
                "NORMAL": glb.list(floats(piece.normals.iter().flat_map(|n| about(*n).to_array())), count, FLOAT, "VEC3", VERTICES),
                "TEXCOORD_0": glb.list(floats(piece.uvs.iter().flatten().copied()), count, FLOAT, "VEC2", VERTICES),
            });
            let skinned = !piece.weights.is_empty() && !bones.is_empty();
            if skinned {
                let (joints, amounts) = pulls_of(piece, &place);
                has["JOINTS_0"] = json!(glb.list(joints, count, 5123, "VEC4", VERTICES));
                let amounts = glb.list(amounts, count, 5121, "VEC4", VERTICES);
                glb.accessors[amounts]["normalized"] = json!(true);
                has["WEIGHTS_0"] = json!(amounts);
            }
            let corners = glb.list(piece.indices.iter().flat_map(|i| i.to_le_bytes()).collect(), piece.indices.len(), 5125, "SCALAR", Some(34963));
            let name = format!("{NAME}{}", meshes.len());
            let mut node = json!({ "name": name, "mesh": meshes.len() });
            if skinned {
                node["skin"] = json!(0);
                skinned_any = true;
            }
            meshes.push(json!({ "name": name, "primitives": [{ "attributes": has, "indices": corners, "material": material }] }));
            mesh_nodes.push(node);
        }
        out.push(pieces);
    }
    held.extend((0..mesh_nodes.len()).map(|i| holder + 1 + i));
    nodes.push(json!({ "name": "Armature", "children": held }));
    nodes.extend(mesh_nodes);

    let mut file = json!({
        // For opening it in Kaye again, with the rig where it was.
        "asset": { "version": "2.0", "generator": "Kaye", "extras": { "kayeMiddle": about(turn.inverse() * middle).to_array() } },
        "scene": 0,
        "scenes": [{ "nodes": [holder] }],
        "nodes": nodes,
        "meshes": meshes,
        "materials": materials,
        "accessors": glb.accessors,
        "bufferViews": glb.views,
    });
    if let Some(binds) = binds.filter(|_| skinned_any) {
        file["skins"] = json!([{ "joints": (0..bones.len()).collect::<Vec<_>>(), "inverseBindMatrices": binds, "skeleton": holder }]);
    }
    if !images.is_empty() {
        file["textures"] = json!((0..images.len()).map(|i| json!({ "source": i })).collect::<Vec<_>>());
        file["images"] = json!(images);
    }
    while glb.bytes.len() % 4 != 0 {
        glb.bytes.push(0);
    }
    file["buffers"] = json!([{ "byteLength": glb.bytes.len() }]);
    let mut head = file.to_string().into_bytes();
    while head.len() % 4 != 0 {
        head.push(b' ');
    }
    let mut bytes = Vec::with_capacity(28 + head.len() + glb.bytes.len());
    for number in [0x4654_6C67, 2, (28 + head.len() + glb.bytes.len()) as u32, head.len() as u32, 0x4E4F_534A] {
        bytes.extend(number.to_le_bytes());
    }
    bytes.extend(head);
    bytes.extend((glb.bytes.len() as u32).to_le_bytes());
    bytes.extend(0x004E_4942_u32.to_le_bytes());
    bytes.extend(glb.bytes);
    Ok((bytes, out))
}

/// A mesh's weights by each bone's place in the skeleton. Every spot needs one here, so what
/// no bone moves goes with the first.
fn pulls_of(mesh: &RobloxMesh, place: &HashMap<&str, u16>) -> (Vec<u8>, Vec<u8>) {
    let (mut joints, mut amounts) = (Vec::with_capacity(mesh.weights.len() * 8), Vec::with_capacity(mesh.weights.len() * 4));
    for w in &mesh.weights {
        let mut now = Weights::default();
        for i in (0..4).filter(|i| w.amounts[*i] > 0) {
            if let Some(at) = mesh.bones.get(w.bones[i] as usize).and_then(|n| place.get(n.as_str())) {
                (now.bones[i], now.amounts[i]) = (*at, w.amounts[i]);
            }
        }
        let left = 255 - now.amounts.iter().map(|a| u32::from(*a)).sum::<u32>().min(255) as u8;
        let most = (0..4).max_by_key(|i| now.amounts[*i]).unwrap_or(0);
        now.amounts[most] = now.amounts[most].saturating_add(left);
        joints.extend(now.bones.iter().flat_map(|b| b.to_le_bytes()));
        amounts.extend(now.amounts);
    }
    (joints, amounts)
}

/// A picture as a PNG or JPEG, which are the ones both a `.glb` and Roblox take, and whether
/// it's a JPEG.
fn as_web_picture(file: &[u8]) -> Result<(Vec<u8>, bool), String> {
    match image::guess_format(file) {
        Ok(image::ImageFormat::Png) => Ok((file.to_vec(), false)),
        Ok(image::ImageFormat::Jpeg) => Ok((file.to_vec(), true)),
        _ => {
            let mut out = std::io::Cursor::new(Vec::new());
            image::load_from_memory(file).and_then(|p| p.write_to(&mut out, image::ImageFormat::Png)).map_err(|_| "One of its pictures can't be read.".to_string())?;
            Ok((out.into_inner(), false))
        }
    }
}
