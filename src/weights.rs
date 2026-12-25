//! Which bones move each spot on a mesh, and how much. Kaye keeps the meshes this changes, so
//! one that's only on Roblox is copied into the project first. No interface code.
//!
//! A mesh lists a spot once for each face it's on that looks different, so `Skin` joins those
//! back together: anything done here is done to a whole spot, and a seam can't open.
//!
//! `attach` works weights out by how far each spot is from each bone *through the body*, after
//! Dionne and de Lasa's geodesic voxel binding: the rig is filled with small cubes, each bone
//! floods out through the full ones, and near bones win. A hand resting by a hip is close to it
//! but a long way round through the arm, so it stays the hand's.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::sync::Arc;

use glam::{IVec3, Mat4, Vec3};

use crate::math::Xf;
use crate::models::kept::{KeptMesh, mesh_id, mesh_name, new_id};
use crate::models::weights_of;
use crate::posing::mirrored_name;
use crate::rbxmesh::{RobloxMesh, Weights};
use crate::scene::{BoneId, MeshFit, Part, PartId, RigId, Scene};
use crate::skeleton;

/// The most cubes along a rig's longest side.
const FINEST: f32 = 110.0;
/// A bone this many times further than the nearest one doesn't pull at all.
const RIVAL: f32 = 3.0;
/// A separate piece smaller than this, against the whole rig, stays stiff, as an eye or a
/// button should.
const SMALL_PIECE: f32 = 0.16;
/// Shares under this are noise.
const LEAST: f32 = 0.02;

/// Where a mesh goes against its part.
pub fn mesh_fit(part: &Part, mesh: &RobloxMesh) -> Mat4 {
    match part.mesh_fit {
        MeshFit::Size => {
            let (center, size) = mesh.bounds();
            Mat4::from_scale(part.size / size) * Mat4::from_translation(-center)
        }
        MeshFit::Scaled { scale, offset } | MeshFit::Built { scale, offset, .. } => Mat4::from_translation(offset) * Mat4::from_scale(scale),
    }
}

/// The mesh Kaye keeps for a part, if it's one of those.
pub fn kept_mesh(scene: &Scene, part: PartId) -> Option<&Arc<RobloxMesh>> {
    let id = mesh_id(scene.parts[part].mesh_asset.as_deref()?)?;
    scene.meshes.iter().find(|m| m.id == id).map(|m| &m.mesh)
}

/// The parts of a rig whose meshes Kaye keeps.
pub fn kept_parts(scene: &Scene, rig: RigId) -> Vec<PartId> {
    scene.rigs[rig].parts.iter().copied().filter(|p| !scene.part_is_removed(*p) && kept_mesh(scene, *p).is_some()).collect()
}

/// Copies a part's mesh from Roblox into the project, so it can be changed.
pub fn keep(scene: &mut Scene, part: PartId, mesh: &RobloxMesh) {
    let id = new_id();
    scene.meshes.push(KeptMesh { id, mesh: Arc::new(mesh.clone()) });
    scene.parts[part].mesh_asset = Some(mesh_name(id));
    let rig = scene.parts[part].rig;
    scene.rigs[rig].rigged = true;
}

/// Changes every mesh Kaye keeps for a rig.
pub fn each_mesh(scene: &mut Scene, rig: RigId, mut change: impl FnMut(&mut RobloxMesh)) {
    let ids: HashSet<u64> = scene.rigs[rig].parts.iter().filter_map(|p| mesh_id(scene.parts[*p].mesh_asset.as_deref()?)).collect();
    for kept in scene.meshes.iter_mut().filter(|m| ids.contains(&m.id)) {
        change(Arc::make_mut(&mut kept.mesh));
    }
}

/// Gives what one bone moves to another, or to whatever else moves each spot already.
pub fn hand_over(mesh: &mut RobloxMesh, from: &str, to: Option<&str>) {
    let Some(old) = mesh.bones.iter().position(|b| b == from) else { return };
    let heir = to.map(|to| bone_index(mesh, to));
    for weights in &mut mesh.weights {
        let mut pulls = pulls_of(weights);
        if !pulls.iter().any(|(b, _)| *b as usize == old) {
            continue;
        }
        for pull in &mut pulls {
            if pull.0 as usize == old {
                match heir {
                    Some(heir) => pull.0 = heir,
                    None => pull.1 = 0.0,
                }
            }
        }
        *weights = weights_of(joined(pulls));
    }
    mesh.bones.remove(old);
    for weights in &mut mesh.weights {
        for (bone, amount) in weights.bones.iter_mut().zip(weights.amounts) {
            *bone = if amount == 0 { 0 } else if *bone as usize > old { *bone - 1 } else { *bone };
        }
    }
}

/// A bone's place in a mesh's list, adding it if it's new.
fn bone_index(mesh: &mut RobloxMesh, name: &str) -> u16 {
    let at = mesh.bones.iter().position(|b| b == name).unwrap_or_else(|| {
        mesh.bones.push(name.to_string());
        mesh.bones.len() - 1
    });
    at as u16
}

type Pulls = Vec<(u16, f32)>;

fn pulls_of(weights: &Weights) -> Pulls {
    weights.bones.iter().zip(weights.amounts).filter(|(_, a)| *a > 0).map(|(b, a)| (*b, a as f32 / 255.0)).collect()
}

/// The same bone listed twice counts once.
fn joined(pulls: Pulls) -> Pulls {
    let mut out: Pulls = Vec::with_capacity(pulls.len());
    for (bone, amount) in pulls {
        match out.iter_mut().find(|(b, _)| *b == bone) {
            Some(had) => had.1 += amount,
            None => out.push((bone, amount)),
        }
    }
    out
}

/// One mesh with its split-up spots joined, standing in the world at rest.
#[derive(Clone, Debug)]
pub struct Skin {
    pub part: PartId,
    /// Which spot each vertex of the mesh is.
    pub spot_of: Vec<u32>,
    pub spots: Vec<Vec3>,
    /// By spot.
    pub faces: Vec<[u32; 3]>,
    /// What each spot shares an edge with, as a run in `near`.
    near_from: Vec<u32>,
    near: Vec<u32>,
    /// Which separate piece each spot is on, and how many there are.
    pub piece: Vec<u32>,
    pub pieces: usize,
}

impl Skin {
    /// The scene has to be at rest.
    pub fn of(scene: &Scene, part: PartId) -> Option<Skin> {
        let mesh = kept_mesh(scene, part)?;
        let fit = scene.parts[part].world.matrix() * mesh_fit(&scene.parts[part], mesh);
        Some(Self::new(part, mesh, fit))
    }

    pub fn new(part: PartId, mesh: &RobloxMesh, fit: Mat4) -> Skin {
        let (_, size) = mesh.bounds();
        let step = (size.max_element() * 1e-5).max(1e-7);
        let mut known: HashMap<IVec3, u32> = HashMap::with_capacity(mesh.positions.len());
        let mut spots = Vec::new();
        let spot_of: Vec<u32> = mesh.positions.iter().map(|p| {
            *known.entry((*p / step).round().as_ivec3()).or_insert_with(|| {
                spots.push(fit.transform_point3(*p));
                spots.len() as u32 - 1
            })
        }).collect();
        let faces: Vec<[u32; 3]> = mesh.indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]].map(|i| spot_of[i as usize])).collect();
        let mut edges: Vec<(u32, u32)> = faces.iter().flat_map(|[a, b, c]| [(*a, *b), (*b, *a), (*b, *c), (*c, *b), (*a, *c), (*c, *a)]).filter(|(a, b)| a != b).collect();
        edges.sort_unstable();
        edges.dedup();
        let mut near_from = vec![0u32; spots.len() + 1];
        edges.iter().for_each(|(a, _)| near_from[*a as usize + 1] += 1);
        for i in 0..spots.len() {
            near_from[i + 1] += near_from[i];
        }
        let near = edges.into_iter().map(|(_, b)| b).collect();
        let mut skin = Skin { part, piece: vec![u32::MAX; spots.len()], spot_of, spots, faces, near_from, near, pieces: 0 };
        for start in 0..skin.spots.len() {
            if skin.piece[start] != u32::MAX {
                continue;
            }
            let mut next = vec![start as u32];
            skin.piece[start] = skin.pieces as u32;
            while let Some(at) = next.pop() {
                for i in skin.near_from[at as usize]..skin.near_from[at as usize + 1] {
                    let other = skin.near[i as usize];
                    if skin.piece[other as usize] == u32::MAX {
                        skin.piece[other as usize] = skin.pieces as u32;
                        next.push(other);
                    }
                }
            }
            skin.pieces += 1;
        }
        skin
    }

    pub fn near(&self, spot: u32) -> &[u32] {
        &self.near[self.near_from[spot as usize] as usize..self.near_from[spot as usize + 1] as usize]
    }

    /// The mesh's weights by spot, unfilled ones empty.
    fn pulls(&self, mesh: &RobloxMesh) -> Vec<Pulls> {
        let mut out = vec![Pulls::new(); self.spots.len()];
        for (spot, weights) in self.spot_of.iter().zip(&mesh.weights) {
            if out[*spot as usize].is_empty() {
                out[*spot as usize] = pulls_of(weights);
            }
        }
        out
    }

    fn write(&self, mesh: &mut RobloxMesh, pulls: &[Pulls]) {
        let packed: Vec<Weights> = pulls.iter().map(|p| weights_of(p.clone())).collect();
        mesh.weights = self.spot_of.iter().map(|s| packed[*s as usize]).collect();
    }
}

/// Every mesh of a rig that Kaye keeps, for painting and checking. The scene has to be at rest.
pub fn skins(scene: &Scene, rig: RigId) -> Vec<Skin> {
    kept_parts(scene, rig).into_iter().filter_map(|p| Skin::of(scene, p)).collect()
}

/// A bone to work weights out for: its name, and the lines it runs along.
#[derive(Clone, Debug)]
pub struct Reach {
    name: String,
    lines: Vec<(Vec3, Vec3)>,
    /// The first bone of a skeleton with one below it, which is often only there to move it
    /// all, standing between the feet.
    leads: bool,
}

/// What `work_out` needs, all of it copied, so it can run beside everything else.
pub struct Job {
    skins: Vec<Skin>,
    reaches: Vec<Reach>,
}

/// Gets attaching a rig's meshes to its bones ready. The scene has to be at rest.
pub fn job(scene: &Scene, rig: RigId) -> Result<Job, String> {
    let bones = skeleton::bones(scene, rig);
    if bones.is_empty() {
        return Err("There are no bones to attach to yet. Add some first, or pick a ready-made skeleton.".to_string());
    }
    let skins = skins(scene, rig);
    if skins.is_empty() {
        return Err("This rig has no mesh that bones can bend. Roblox only bends MeshParts.".to_string());
    }
    let reaches = bones.iter().map(|&b| {
        let below = skeleton::children(scene, b);
        let head = scene.bones[b].head();
        let lines = if below.is_empty() { vec![(head, scene.bones[b].tail())] } else { below.iter().map(|c| (head, scene.bones[*c].head())).collect() };
        Reach { name: scene.bones[b].name.clone(), lines, leads: skeleton::parent(scene, b).is_none() && below.len() == 1 }
    }).collect();
    Ok(Job { skins, reaches })
}

/// The weights worked out for each mesh, by spot, with bones numbered as `names`.
pub struct Worked {
    names: Vec<String>,
    meshes: Vec<(Skin, Vec<Pulls>)>,
}

/// Which cubes of space the rig fills.
struct Cubes {
    low: Vec3,
    step: f32,
    size: IVec3,
    full: Vec<bool>,
}

impl Cubes {
    fn new(skins: &[Skin]) -> Cubes {
        let all = || skins.iter().flat_map(|s| &s.spots);
        let low = all().fold(Vec3::INFINITY, |a, b| a.min(*b));
        let high = all().fold(Vec3::NEG_INFINITY, |a, b| a.max(*b));
        let step = ((high - low).max_element() / FINEST).max(1e-4);
        // Two empty ones all round, for the outside to run through.
        let size = ((high - low) / step).ceil().as_ivec3() + IVec3::splat(5);
        let mut cubes = Cubes { low: low - Vec3::splat(step * 2.0), step, size, full: vec![false; (size.x * size.y * size.z) as usize] };
        for skin in skins {
            for face in &skin.faces {
                let [a, b, c] = face.map(|i| skin.spots[i as usize]);
                let longest = a.distance(b).max(b.distance(c)).max(c.distance(a));
                let steps = (longest / (step * 0.6)).ceil().max(1.0) as usize;
                for i in 0..=steps {
                    for j in 0..=steps - i {
                        let (u, v) = (i as f32 / steps as f32, j as f32 / steps as f32);
                        let at = cubes.index(cubes.cell(a + (b - a) * u + (c - a) * v));
                        cubes.full[at] = true;
                    }
                }
            }
        }
        // What the outside can't reach is inside.
        let mut outside = vec![false; cubes.full.len()];
        let mut next = vec![IVec3::ZERO];
        outside[0] = true;
        while let Some(at) = next.pop() {
            for way in [IVec3::X, IVec3::NEG_X, IVec3::Y, IVec3::NEG_Y, IVec3::Z, IVec3::NEG_Z] {
                let to = at + way;
                if cubes.holds(to) {
                    let i = cubes.index(to);
                    if !outside[i] && !cubes.full[i] {
                        outside[i] = true;
                        next.push(to);
                    }
                }
            }
        }
        cubes.full = outside.into_iter().map(|out| !out).collect();
        cubes
    }

    fn cell(&self, at: Vec3) -> IVec3 {
        ((at - self.low) / self.step).floor().as_ivec3()
    }

    fn center(&self, cell: IVec3) -> Vec3 {
        self.low + (cell.as_vec3() + Vec3::splat(0.5)) * self.step
    }

    fn holds(&self, cell: IVec3) -> bool {
        cell.cmpge(IVec3::ZERO).all() && cell.cmplt(self.size).all()
    }

    fn index(&self, cell: IVec3) -> usize {
        (cell.x + self.size.x * (cell.y + self.size.y * cell.z)) as usize
    }

    fn is_full(&self, cell: IVec3) -> bool {
        self.holds(cell) && self.full[self.index(cell)]
    }

    /// The full cubes a line goes through, or the nearest one to it if it misses them all.
    fn along(&self, a: Vec3, b: Vec3) -> Vec<(IVec3, f32)> {
        let steps = (a.distance(b) / (self.step * 0.5)).ceil().clamp(1.0, 4000.0) as usize;
        let mut found: Vec<(IVec3, f32)> = (0..=steps).map(|i| self.cell(a.lerp(b, i as f32 / steps as f32))).filter(|c| self.is_full(*c)).map(|c| (c, 0.0)).collect();
        found.dedup();
        found
    }

    fn nearest(&self, at: Vec3) -> Option<(IVec3, f32)> {
        let mut best: Option<(IVec3, f32)> = None;
        for z in 0..self.size.z {
            for y in 0..self.size.y {
                for x in 0..self.size.x {
                    let cell = IVec3::new(x, y, z);
                    if self.full[self.index(cell)] {
                        let far = self.center(cell).distance(at) / self.step;
                        if best.is_none_or(|(_, b)| far < b) {
                            best = Some((cell, far));
                        }
                    }
                }
            }
        }
        best
    }

    /// Runs out from some cubes through the full ones, as far as `goes_on` lets it. Distances
    /// are in cubes.
    fn flood(&self, seeds: &[(IVec3, f32)], mut reach: impl FnMut(usize, f32) -> bool) {
        // Whole numbers order without fuss: 256 to a cube.
        let mut next: BinaryHeap<Reverse<(u32, [i32; 3])>> = seeds.iter().map(|(c, d)| Reverse(((d * 256.0) as u32, c.to_array()))).collect();
        while let Some(Reverse((far, cell))) = next.pop() {
            let cell = IVec3::from_array(cell);
            if !reach(self.index(cell), far as f32 / 256.0) {
                continue;
            }
            for z in -1..=1 {
                for y in -1..=1 {
                    for x in -1..=1 {
                        let steps = [0, 256, 362, 443][(x * x + y * y + z * z) as usize];
                        let to = cell + IVec3::new(x, y, z);
                        if steps > 0 && self.is_full(to) {
                            next.push(Reverse((far + steps, to.to_array())));
                        }
                    }
                }
            }
        }
    }
}

/// Works weights out. Takes a second or so on a big rig.
pub fn work_out(job: Job) -> Worked {
    let Job { skins, reaches } = job;
    let cubes = Cubes::new(&skins);
    let several = reaches.len() > 1;
    let mut seeds: Vec<Vec<(IVec3, f32)>> = Vec::new();
    for reach in &reaches {
        // One that only leads, from outside the mesh, isn't there to bend it.
        if several && reach.leads && !cubes.is_full(cubes.cell(reach.lines[0].0)) {
            seeds.push(Vec::new());
            continue;
        }
        let mut found: Vec<(IVec3, f32)> = reach.lines.iter().flat_map(|(a, b)| cubes.along(*a, *b)).collect();
        if found.is_empty() {
            found.extend(cubes.nearest(reach.lines[0].0));
        }
        seeds.push(found);
    }
    // How far the nearest bone is from every cube, which tells the rest when to stop.
    let mut nearest = vec![f32::INFINITY; cubes.full.len()];
    let all: Vec<(IVec3, f32)> = seeds.iter().flatten().copied().collect();
    cubes.flood(&all, |at, far| {
        let better = far < nearest[at];
        if better {
            nearest[at] = far;
        }
        better
    });
    // The cubes that hold a spot are all that's asked about.
    let mut asked: HashMap<usize, Pulls> = skins.iter().flat_map(|s| &s.spots).map(|p| (cubes.index(cubes.cell(*p)), Pulls::new())).collect();
    let mut been = vec![(u32::MAX, f32::INFINITY); cubes.full.len()];
    for (bone, seeds) in seeds.iter().enumerate() {
        cubes.flood(seeds, |at, far| {
            let (by, had) = been[at];
            if (by == bone as u32 && far >= had) || far > nearest[at] * RIVAL + 2.0 {
                return false;
            }
            been[at] = (bone as u32, far);
            if let Some(pulls) = asked.get_mut(&at) {
                let pull = (far + 0.5).powi(-4);
                match pulls.last_mut().filter(|(b, _)| *b as usize == bone) {
                    Some(had) => had.1 = had.1.max(pull),
                    None => pulls.push((bone as u16, pull)),
                }
            }
            true
        });
    }
    let whole = skins.iter().flat_map(|s| &s.spots).fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(l, h), p| (l.min(*p), h.max(*p)));
    let whole = whole.0.distance(whole.1);
    let mut meshes = Vec::new();
    for skin in skins {
        let mut pulls: Vec<Pulls> = skin.spots.iter().map(|p| evened(asked[&cubes.index(cubes.cell(*p))].clone())).collect();
        fill_gaps(&skin, &mut pulls);
        // A loose piece no bone goes through takes the nearest bone.
        for (spot, pulls) in pulls.iter_mut().enumerate().filter(|(_, p)| p.is_empty()) {
            let from = |r: &Reach| r.lines.iter().map(|(a, b)| from_line(skin.spots[spot], *a, *b)).fold(f32::INFINITY, f32::min);
            let near = (0..reaches.len()).filter(|b| !seeds[*b].is_empty() || !several).min_by(|a, b| from(&reaches[*a]).total_cmp(&from(&reaches[*b])));
            pulls.extend(near.map(|b| (b as u16, 1.0)));
        }
        for _ in 0..3 {
            smooth_all(&skin, &mut pulls, cubes.step * 3.0);
        }
        stiffen_small(&skin, &mut pulls, whole * SMALL_PIECE);
        meshes.push((skin, pulls));
    }
    Worked { names: reaches.into_iter().map(|r| r.name).collect(), meshes }
}

fn from_line(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let along = b - a;
    let t = ((p - a).dot(along) / along.length_squared().max(1e-12)).clamp(0.0, 1.0);
    p.distance(a + along * t)
}

/// Shares that add up to one, without the smallest.
fn evened(mut pulls: Pulls) -> Pulls {
    let total: f32 = pulls.iter().map(|(_, p)| p).sum();
    if total <= 0.0 {
        return Pulls::new();
    }
    pulls.iter_mut().for_each(|(_, p)| *p /= total);
    if pulls.iter().any(|(_, p)| *p < LEAST) {
        pulls.retain(|(_, p)| *p >= LEAST);
        let total: f32 = pulls.iter().map(|(_, p)| p).sum();
        pulls.iter_mut().for_each(|(_, p)| *p /= total);
    }
    pulls
}

/// Spots nothing reached take after the ones they're joined to.
fn fill_gaps(skin: &Skin, pulls: &mut [Pulls]) {
    let mut next: Vec<u32> = (0..pulls.len() as u32).filter(|s| !pulls[*s as usize].is_empty()).collect();
    let mut at = 0;
    while at < next.len() {
        let spot = next[at];
        at += 1;
        for &other in skin.near(spot) {
            if pulls[other as usize].is_empty() {
                pulls[other as usize] = pulls[spot as usize].clone();
                next.push(other);
            }
        }
    }
}

/// What a spot's neighbors have, nearer ones counting more.
fn around(skin: &Skin, pulls: &[Pulls], spot: u32, soft: f32) -> Pulls {
    let mut sum = Pulls::new();
    let here = skin.spots[spot as usize];
    for &other in skin.near(spot) {
        let share = 1.0 / (1.0 + here.distance(skin.spots[other as usize]) / soft);
        for (bone, pull) in &pulls[other as usize] {
            match sum.iter_mut().find(|(b, _)| b == bone) {
                Some(had) => had.1 += pull * share,
                None => sum.push((*bone, pull * share)),
            }
        }
    }
    sum
}

fn smooth_all(skin: &Skin, pulls: &mut Vec<Pulls>, soft: f32) {
    *pulls = (0..pulls.len() as u32).map(|spot| {
        let own = &pulls[spot as usize];
        let sum = around(skin, pulls, spot, soft);
        // The nearer its neighbors, the more a spot goes along with them.
        let count = skin.near(spot).len().max(1) as f32;
        let mut mixed: Pulls = own.iter().map(|(b, p)| (*b, *p)).collect();
        for (bone, pull) in sum {
            mixed.push((bone, pull / count));
        }
        evened(joined(mixed))
    }).collect();
}

/// Every spot of a small separate piece gets the same share, so it keeps its shape.
fn stiffen_small(skin: &Skin, pulls: &mut [Pulls], small: f32) {
    let mut boxes = vec![(Vec3::INFINITY, Vec3::NEG_INFINITY); skin.pieces];
    let mut sums = vec![Pulls::new(); skin.pieces];
    for (spot, piece) in skin.piece.iter().enumerate() {
        let (low, high) = &mut boxes[*piece as usize];
        (*low, *high) = (low.min(skin.spots[spot]), high.max(skin.spots[spot]));
        let sum = &mut sums[*piece as usize];
        for (bone, pull) in &pulls[spot] {
            match sum.iter_mut().find(|(b, _)| b == bone) {
                Some(had) => had.1 += pull,
                None => sum.push((*bone, *pull)),
            }
        }
    }
    for (spot, piece) in skin.piece.iter().enumerate() {
        let (low, high) = boxes[*piece as usize];
        if low.distance(high) < small {
            pulls[spot].clone_from(&sums[*piece as usize]);
        }
    }
}

/// Puts worked out weights on the rig's meshes. Returns whether they still fit: the rig can
/// have changed while they were being worked out.
pub fn apply(scene: &mut Scene, worked: &Worked) -> bool {
    let fits = worked.meshes.iter().all(|(skin, _)| kept_mesh(scene, skin.part).is_some_and(|m| m.positions.len() == skin.spot_of.len()));
    let now = |part: PartId| -> HashSet<&str> { skeleton::bones(scene, scene.parts[part].rig).into_iter().map(|b| scene.bones[b].name.as_str()).collect() };
    let named = || worked.meshes.first().is_none_or(|(skin, _)| now(skin.part) == worked.names.iter().map(String::as_str).collect());
    if !fits || !named() {
        return false;
    }
    for (skin, pulls) in &worked.meshes {
        change_mesh(scene, skin.part, |mesh| {
            mesh.bones.clone_from(&worked.names);
            skin.write(mesh, pulls);
        });
    }
    true
}

fn change_mesh<R>(scene: &mut Scene, part: PartId, change: impl FnOnce(&mut RobloxMesh) -> R) -> Option<R> {
    let id = mesh_id(scene.parts[part].mesh_asset.as_deref()?)?;
    let kept = scene.meshes.iter_mut().find(|m| m.id == id)?;
    Some(change(Arc::make_mut(&mut kept.mesh)))
}

/// Works out and puts on weights in one go.
pub fn attach(scene: &mut Scene, rig: RigId) -> Result<(), String> {
    let worked = work_out(job(&scene.at_rest(), rig)?);
    apply(scene, &worked);
    Ok(())
}

/// Gives the whole piece a spot is on to one bone.
pub fn give_piece(scene: &mut Scene, skin: &Skin, spot: u32, bone: BoneId) {
    let name = scene.bones[bone].name.clone();
    let piece = skin.piece[spot as usize];
    change_mesh(scene, skin.part, |mesh| {
        let index = bone_index(mesh, &name);
        mesh.weights.resize(mesh.positions.len(), Weights::default());
        for (weights, spot) in mesh.weights.iter_mut().zip(&skin.spot_of) {
            if skin.piece[*spot as usize] == piece {
                *weights = weights_of(vec![(index, 1.0)]);
            }
        }
    });
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Brush {
    #[default]
    Add,
    Remove,
    Smooth,
}

/// One press of the brush, from when it goes down to when it comes up. It keeps exact shares
/// all the while, since a mesh only stores 255 steps and a light touch would be rounded away.
pub struct Stroke {
    /// By place in the skins it was started with.
    pulls: Vec<Option<Vec<Pulls>>>,
}

/// Where the brush is: a spot on one of the skins, and how wide and strong.
#[derive(Clone, Copy, Debug)]
pub struct Dab {
    pub skin: usize,
    pub face: usize,
    pub at: Vec3,
    pub radius: f32,
    pub strength: f32,
    pub brush: Brush,
}

impl Stroke {
    pub fn new(skins: &[Skin]) -> Stroke {
        Stroke { pulls: vec![None; skins.len()] }
    }

    /// Paints with a bone, and with its twin on the other side when `middle` says where the
    /// mirror is. Only what's joined to where the brush is gets painted, so it can't reach
    /// through to the other leg.
    pub fn dab(&mut self, scene: &mut Scene, skins: &[Skin], bone: BoneId, dab: Dab, mirror: Option<(Xf, f32)>) {
        let rig = scene.bones[bone].rig;
        let mut jobs = vec![(bone, dab.skin, touched(&skins[dab.skin], &skins[dab.skin].faces[dab.face], dab.at, dab.radius))];
        if let Some((place, middle)) = mirror {
            let mut at = place.inverse().point(dab.at);
            at.x = middle * 2.0 - at.x;
            let at = place.point(at);
            let twin = mirrored_name(&scene.bones[bone].name).and_then(|n| skeleton::bones(scene, rig).into_iter().find(|b| scene.bones[*b].name == n)).unwrap_or(bone);
            let nearest = skins.iter().enumerate().flat_map(|(s, skin)| skin.spots.iter().enumerate().map(move |(i, p)| (s, i as u32, p.distance_squared(at)))).min_by(|a, b| a.2.total_cmp(&b.2));
            // Nothing there means the rig isn't the same on both sides.
            if let Some((skin, spot, _)) = nearest.filter(|(.., far)| far.sqrt() < dab.radius) {
                let there = touched(&skins[skin], &[spot; 3], at, dab.radius);
                if twin == bone && skin == dab.skin {
                    // On the middle both are the same paint, which goes on once.
                    let have = &mut jobs[0].2;
                    for (spot, much) in there {
                        match have.iter_mut().find(|(s, _)| *s == spot) {
                            Some(had) => had.1 = had.1.max(much),
                            None => have.push((spot, much)),
                        }
                    }
                } else {
                    jobs.push((twin, skin, there));
                }
            }
        }
        for (bone, skin, spots) in jobs {
            let name = scene.bones[bone].name.clone();
            let up = skeleton::parent(scene, bone).map(|p| scene.bones[p].name.clone());
            let slot = &mut self.pulls[skin];
            change_mesh(scene, skins[skin].part, |mesh| paint(mesh, &skins[skin], slot, &spots, &name, up.as_deref(), dab));
        }
    }
}

/// The spots joined to a face within a brush, and how much of it each gets.
fn touched(skin: &Skin, face: &[u32; 3], at: Vec3, radius: f32) -> Vec<(u32, f32)> {
    let far = |spot: u32| skin.spots[spot as usize].distance(at);
    let mut found: Vec<(u32, f32)> = Vec::new();
    let mut seen: HashSet<u32> = HashSet::new();
    let mut next: Vec<u32> = face.to_vec();
    while let Some(spot) = next.pop() {
        if far(spot) >= radius || !seen.insert(spot) {
            continue;
        }
        let t = 1.0 - (far(spot) / radius).powi(2);
        found.push((spot, t * t));
        next.extend(skin.near(spot));
    }
    // A big face can have all its corners outside the brush. The nearest still counts.
    if found.is_empty() {
        found.extend(face.iter().copied().min_by(|a, b| far(*a).total_cmp(&far(*b))).map(|s| (s, 0.6)));
    }
    found
}

fn paint(mesh: &mut RobloxMesh, skin: &Skin, slot: &mut Option<Vec<Pulls>>, spots: &[(u32, f32)], bone: &str, up: Option<&str>, dab: Dab) {
    let index = bone_index(mesh, bone);
    // What's taken off a spot only this bone moves has to go to something.
    let heir = up.filter(|_| dab.brush == Brush::Remove).map(|up| bone_index(mesh, up));
    let all = slot.get_or_insert_with(|| skin.pulls(mesh));
    let before: Vec<(u32, Pulls)> = if dab.brush == Brush::Smooth { spots.iter().map(|(s, _)| (*s, evened(around(skin, all, *s, dab.radius)))).collect() } else { Vec::new() };
    let mut changed: HashMap<u32, Weights> = HashMap::with_capacity(spots.len());
    for (i, (spot, much)) in spots.iter().enumerate() {
        let much = (much * dab.strength).clamp(0.0, 1.0);
        let pulls = &mut all[*spot as usize];
        match dab.brush {
            Brush::Add => {
                pulls.iter_mut().for_each(|(_, p)| *p *= 1.0 - much);
                // Nothing held it, so there's nothing to share it with.
                pulls.push((index, if pulls.is_empty() { 1.0 } else { much }));
            }
            Brush::Remove => {
                let own: f32 = pulls.iter().filter(|(b, _)| *b == index).map(|(_, p)| p).sum();
                let others: f32 = pulls.iter().filter(|(b, _)| *b != index).map(|(_, p)| p).sum();
                let off = own * much;
                if off <= 0.0 || (others < 1e-4 && heir.is_none()) {
                    continue;
                }
                pulls.iter_mut().filter(|(b, _)| *b == index).for_each(|(_, p)| *p -= off);
                if others >= 1e-4 {
                    pulls.iter_mut().filter(|(b, _)| *b != index).for_each(|(_, p)| *p += off * *p / others);
                } else {
                    pulls.extend(heir.map(|h| (h, off)));
                }
            }
            Brush::Smooth => {
                let aim = &before[i].1;
                if aim.is_empty() {
                    continue;
                }
                pulls.iter_mut().for_each(|(_, p)| *p *= 1.0 - much);
                pulls.extend(aim.iter().map(|(b, p)| (*b, p * much)));
            }
        }
        // No sharper than what can be stored, so a stroke can finish what it starts.
        let mut whole = joined(std::mem::take(pulls));
        whole.retain(|(_, p)| *p > 0.002);
        whole.sort_by(|a, b| b.1.total_cmp(&a.1));
        whole.truncate(4);
        let total: f32 = whole.iter().map(|(_, p)| p).sum();
        whole.iter_mut().for_each(|(_, p)| *p /= total);
        changed.insert(*spot, weights_of(whole.clone()));
        *pulls = whole;
    }
    mesh.weights.resize(mesh.positions.len(), Weights::default());
    for (weights, spot) in mesh.weights.iter_mut().zip(&skin.spot_of) {
        if let Some(new) = changed.get(spot) {
            *weights = *new;
        }
    }
}

/// What Check finds wrong with a rig's weights, counted in spots.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Problems {
    /// No bone moves these, so they'd stay behind.
    pub unmoved: usize,
    /// Moved by a bone that isn't in the rig any more.
    pub lost: usize,
}

impl Problems {
    pub fn is_empty(self) -> bool {
        self == Problems::default()
    }
}

pub fn check(scene: &Scene, rig: RigId, skins: &[Skin]) -> Problems {
    let names: HashSet<&str> = skeleton::bones(scene, rig).into_iter().map(|b| scene.bones[b].name.as_str()).collect();
    let mut found = Problems::default();
    for skin in skins {
        let Some(mesh) = kept_mesh(scene, skin.part) else { continue };
        for pulls in skin.pulls(mesh) {
            let gone = pulls.iter().any(|(b, _)| !mesh.bones.get(*b as usize).is_some_and(|n| names.contains(n.as_str())));
            if pulls.is_empty() {
                found.unmoved += 1;
            } else if gone {
                found.lost += 1;
            }
        }
    }
    found
}

/// Fixes everything `check` finds: a lost bone's share goes to the others, and a spot nothing
/// moves takes after the nearest one that something does.
pub fn fix(scene: &mut Scene, rig: RigId, skins: &[Skin]) {
    let names: HashSet<String> = skeleton::bones(scene, rig).into_iter().map(|b| scene.bones[b].name.clone()).collect();
    for skin in skins {
        change_mesh(scene, skin.part, |mesh| {
            let lost: Vec<String> = mesh.bones.iter().filter(|b| !names.contains(*b)).cloned().collect();
            lost.iter().for_each(|bone| hand_over(mesh, bone, None));
            let mut pulls = skin.pulls(mesh);
            if pulls.iter().all(|p| !p.is_empty()) {
                return;
            }
            fill_gaps(skin, &mut pulls);
            let held: Vec<u32> = (0..pulls.len() as u32).filter(|s| !pulls[*s as usize].is_empty()).collect();
            for spot in 0..pulls.len() {
                if pulls[spot].is_empty() {
                    let near = held.iter().min_by(|a, b| skin.spots[**a as usize].distance_squared(skin.spots[spot]).total_cmp(&skin.spots[**b as usize].distance_squared(skin.spots[spot])));
                    pulls[spot] = near.map(|n| pulls[*n as usize].clone()).unwrap_or_default();
                }
            }
            skin.write(mesh, &pulls);
        });
    }
    // A mesh nothing moves at all goes to the bone nearest its middle.
    for skin in skins {
        let bare = kept_mesh(scene, skin.part).is_some_and(|m| m.weights.iter().all(|w| w.amounts == [0; 4]));
        if !bare {
            continue;
        }
        let middle = skin.spots.iter().sum::<Vec3>() / skin.spots.len().max(1) as f32;
        let near = skeleton::bones(scene, rig).into_iter().min_by(|a, b| {
            let far = |b: &BoneId| from_line(middle, scene.bones[*b].head(), scene.bones[*b].tail());
            far(a).total_cmp(&far(b))
        });
        if let Some(bone) = near {
            for piece in 0..skin.pieces {
                let spot = skin.piece.iter().position(|p| *p as usize == piece).unwrap_or(0) as u32;
                give_piece(scene, skin, spot, bone);
            }
        }
    }
}

/// How much each spot is moved by a bone, by its place in the mesh's list. For tests and AI
/// apps to look at.
pub fn share(mesh: &RobloxMesh, vertex: usize, bone: &str) -> f32 {
    let Some(index) = mesh.bones.iter().position(|b| b == bone) else { return 0.0 };
    mesh.weights.get(vertex).map_or(0.0, |w| pulls_of(w).iter().filter(|(b, _)| *b as usize == index).map(|(_, p)| p).sum())
}
