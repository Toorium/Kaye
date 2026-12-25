//! Meshes and pictures the project keeps itself, since they aren't on Roblox yet.

use std::hash::{BuildHasher, Hasher, RandomState};
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use glam::Vec3;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::rbxmesh::{RobloxMesh, Weights};

const MESH: &str = "kaye://mesh/";
const PICTURE: &str = "kaye://picture/";
/// Every id of Kaye's own has this, which is far past Roblox's.
const OURS: u64 = 1 << 62;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeptMesh {
    pub id: u64,
    #[serde(serialize_with = "write_mesh", deserialize_with = "read_mesh")]
    pub mesh: Arc<RobloxMesh>,
}

/// A picture file, just as it was.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeptPicture {
    pub id: u64,
    #[serde(serialize_with = "write_bytes", deserialize_with = "read_bytes")]
    pub data: Arc<Vec<u8>>,
}

pub fn new_id() -> u64 {
    // Seeded afresh each time by the system.
    RandomState::new().build_hasher().finish() & (OURS - 1) | OURS
}

pub fn is_kept(id: u64) -> bool {
    id & (OURS | 1 << 63) == OURS
}

/// What a part calls a mesh Kaye keeps.
pub fn mesh_name(id: u64) -> String {
    format!("{MESH}{id}")
}

pub fn picture_name(id: u64) -> String {
    format!("{PICTURE}{id}")
}

pub fn mesh_id(text: &str) -> Option<u64> {
    text.strip_prefix(MESH)?.parse().ok()
}

pub fn picture_id(text: &str) -> Option<u64> {
    text.strip_prefix(PICTURE)?.parse().ok()
}

fn write_bytes<S: Serializer>(bytes: &Arc<Vec<u8>>, out: S) -> Result<S::Ok, S::Error> {
    out.serialize_str(&STANDARD.encode(bytes.as_slice()))
}

fn read_bytes<'de, D: Deserializer<'de>>(input: D) -> Result<Arc<Vec<u8>>, D::Error> {
    STANDARD.decode(String::deserialize(input)?).map(Arc::new).map_err(serde::de::Error::custom)
}

fn write_mesh<S: Serializer>(mesh: &Arc<RobloxMesh>, out: S) -> Result<S::Ok, S::Error> {
    out.serialize_str(&STANDARD.encode(to_bytes(mesh)))
}

fn read_mesh<'de, D: Deserializer<'de>>(input: D) -> Result<Arc<RobloxMesh>, D::Error> {
    let bytes = STANDARD.decode(String::deserialize(input)?).map_err(serde::de::Error::custom)?;
    from_bytes(&bytes).map(Arc::new).ok_or_else(|| serde::de::Error::custom("a mesh is cut short"))
}

/// A number that's the same for two meshes only when they're the same, in every version of Kaye.
pub fn print_of(mesh: &RobloxMesh) -> u64 {
    to_bytes(mesh).iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3))
}

/// Counts first, then each list, all little-endian.
fn to_bytes(mesh: &RobloxMesh) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + mesh.positions.len() * 44 + mesh.indices.len() * 4);
    for count in [mesh.positions.len(), mesh.indices.len(), mesh.bones.len(), mesh.weights.len()] {
        out.extend((count as u32).to_le_bytes());
    }
    let mut floats = |list: &[f32]| list.iter().for_each(|f| out.extend(f.to_le_bytes()));
    mesh.positions.iter().chain(&mesh.normals).for_each(|p| floats(&p.to_array()));
    mesh.uvs.iter().for_each(|uv| floats(uv));
    mesh.indices.iter().for_each(|i| out.extend(i.to_le_bytes()));
    for bone in &mesh.bones {
        out.extend((bone.len() as u32).to_le_bytes());
        out.extend(bone.as_bytes());
    }
    for weights in &mesh.weights {
        weights.bones.iter().for_each(|b| out.extend(b.to_le_bytes()));
        out.extend(weights.amounts);
    }
    out
}

fn from_bytes(bytes: &[u8]) -> Option<RobloxMesh> {
    let mut left = bytes;
    let mut take = |count: usize| {
        let (now, rest) = left.split_at_checked(count)?;
        left = rest;
        Some(now)
    };
    let number = |b: &[u8]| u32::from_le_bytes(b.try_into().unwrap());
    let float = |b: &[u8]| f32::from_le_bytes(b.try_into().unwrap());
    let head: Vec<usize> = take(16)?.chunks_exact(4).map(|c| number(c) as usize).collect();
    let (vertices, indices, bones, weights) = (head[0], head[1], head[2], head[3]);
    let vectors = |b: &[u8]| -> Vec<Vec3> { b.chunks_exact(12).map(|c| Vec3::new(float(&c[..4]), float(&c[4..8]), float(&c[8..]))).collect() };
    let mut mesh = RobloxMesh { positions: vectors(take(vertices.checked_mul(12)?)?), normals: vectors(take(vertices * 12)?), ..Default::default() };
    mesh.uvs = take(vertices * 8)?.chunks_exact(8).map(|c| [float(&c[..4]), float(&c[4..])]).collect();
    mesh.indices = take(indices.checked_mul(4)?)?.chunks_exact(4).map(number).collect();
    for _ in 0..bones {
        let length = number(take(4)?) as usize;
        mesh.bones.push(String::from_utf8(take(length)?.to_vec()).ok()?);
    }
    mesh.weights = take(weights.checked_mul(12)?)?
        .chunks_exact(12)
        .map(|c| Weights { bones: std::array::from_fn(|i| u16::from_le_bytes([c[i * 2], c[i * 2 + 1]])), amounts: std::array::from_fn(|i| c[8 + i]) })
        .collect();
    // Drawing trusts these.
    let sound = mesh.indices.iter().all(|i| (*i as usize) < vertices) && (weights == 0 || weights == vertices) && mesh.weights.iter().all(|w| (0..4).all(|i| w.amounts[i] == 0 || (w.bones[i] as usize) < bones));
    sound.then_some(mesh)
}
