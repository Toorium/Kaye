//! `.gltf` and `.glb`.

use std::path::Path;
use std::sync::Arc;

use base64::Engine;
use glam::{Mat3, Mat4, Quat, Vec3};
use gltf::animation::util::ReadOutputs;
use gltf::animation::{Interpolation, Property};
use gltf::image::Source;

use super::{MOST_FRAMES, Motion, Raw, RawNode, Surface, beside, to_srgb};

/// glTF has no frame rate, only times.
const FPS: f32 = 30.0;

pub(super) fn read(bytes: &[u8], path: &Path) -> Result<Raw, String> {
    let file = gltf::Gltf::from_slice(bytes).map_err(|e| {
        let text = e.to_string();
        if text.contains("draco") { "That file is compressed. Export it again without compression.".to_string() } else { format!("Not a file Kaye can read: {text}") }
    })?;
    let (document, blob) = (file.document, file.blob);
    if document.extensions_required().any(|e| e.contains("draco") || e.contains("meshopt")) {
        return Err("That file is compressed. Export it again without compression.".into());
    }
    let mut buffers: Vec<Vec<u8>> = Vec::new();
    for buffer in document.buffers() {
        let data = match buffer.source() {
            gltf::buffer::Source::Bin => blob.clone(),
            gltf::buffer::Source::Uri(uri) => named(path, uri),
        };
        let data = data.filter(|d| d.len() >= buffer.length()).ok_or("The .bin file that goes with it isn't in the same folder.")?;
        buffers.push(data);
    }
    let data = |buffer: gltf::Buffer| buffers.get(buffer.index()).map(Vec::as_slice);

    let mut raw = Raw::default();
    let start = Mat4::from_translation(middle(bytes).unwrap_or_default());
    // Where each of the file's nodes went, parents first.
    let mut place: Vec<Option<usize>> = vec![None; document.nodes().count()];
    let scene = document.default_scene().or_else(|| document.scenes().next()).ok_or("There's no scene in that file.")?;
    let mut next: Vec<(gltf::Node, Option<usize>)> = scene.nodes().map(|n| (n, None)).collect();
    next.reverse();
    let mut nodes = Vec::new();
    let mut world: Vec<Mat4> = Vec::new();
    while let Some((node, parent)) = next.pop() {
        if place[node.index()].is_some() {
            continue;
        }
        let local = Mat4::from_cols_array_2d(&node.transform().matrix());
        let local = if parent.is_none() { start * local } else { local };
        let at = raw.nodes.len();
        place[node.index()] = Some(at);
        world.push(parent.map_or(Mat4::IDENTITY, |p| world[p]) * local);
        raw.nodes.push(RawNode { name: node.name().unwrap_or_default().to_string(), parent, local, bound: None, bone: false });
        let children: Vec<_> = node.children().map(|c| (c, Some(at))).collect();
        next.extend(children.into_iter().rev());
        nodes.push(node);
    }

    let mut shapes = false;
    for (index, node) in nodes.iter().enumerate() {
        let Some(mesh) = node.mesh() else { continue };
        let mut to_world = world[index];
        let mut joints: Vec<Option<usize>> = Vec::new();
        if let Some(skin) = node.skin() {
            joints = skin.joints().map(|j| place[j.index()]).collect();
            let binds: Vec<Mat4> = skin.reader(data).read_inverse_bind_matrices().map(|b| b.map(|m| Mat4::from_cols_array_2d(&m)).collect()).unwrap_or_default();
            let bind = |i: usize| binds.get(i).copied().filter(|b| b.determinant().abs() > 1e-20).unwrap_or(Mat4::IDENTITY);
            // Where the mesh was attached, which is where its first joint puts it.
            if let Some((first, node)) = joints.iter().enumerate().filter_map(|(i, j)| Some((i, (*j)?))).min_by_key(|(_, node)| *node) {
                to_world = world[node] * bind(first);
            }
            for (i, joint) in joints.iter().enumerate() {
                if let Some(joint) = joint {
                    raw.nodes[*joint].bone = true;
                    raw.nodes[*joint].bound.get_or_insert(to_world * bind(i).inverse());
                }
            }
        }
        let turn = Mat3::from_mat4(to_world);
        let turn = if turn.determinant().abs() > 1e-20 { turn.inverse().transpose() } else { turn };
        for primitive in mesh.primitives() {
            shapes |= primitive.morph_targets().len() > 0;
            let reader = primitive.reader(data);
            let Some(positions) = reader.read_positions() else { continue };
            let positions: Vec<Vec3> = positions.map(|p| to_world.transform_point3(p.into())).collect();
            let list: Vec<u32> = reader.read_indices().map_or_else(|| (0..positions.len() as u32).collect(), |i| i.into_u32().collect());
            use gltf::mesh::Mode;
            let mut indices: Vec<u32> = match primitive.mode() {
                Mode::Triangles => list,
                Mode::TriangleStrip => list.windows(3).enumerate().flat_map(|(i, t)| if i % 2 == 0 { [t[0], t[1], t[2]] } else { [t[1], t[0], t[2]] }).collect(),
                Mode::TriangleFan => list.windows(2).skip(1).flat_map(|t| [list[0], t[0], t[1]]).collect(),
                _ => continue,
            };
            indices.truncate(indices.len() / 3 * 3);
            if indices.iter().any(|i| *i as usize >= positions.len()) {
                return Err("The meshes in that file are damaged.".into());
            }
            if to_world.determinant() < 0.0 {
                indices.chunks_exact_mut(3).for_each(|t| t.swap(1, 2));
            }
            let mut surface = Surface { name: node.name().or(mesh.name()).unwrap_or("Mesh").to_string(), node: index, indices, ..look(path, &buffers, &primitive.material()) };
            surface.normals = match reader.read_normals() {
                Some(normals) => normals.map(|n| (turn * Vec3::from(n)).normalize_or(Vec3::Y)).collect(),
                None => smooth_normals(&positions, &surface.indices),
            };
            surface.uvs = reader.read_tex_coords(0).map(|t| t.into_f32().collect()).unwrap_or_default();
            let count = positions.len();
            surface.normals.resize(count, Vec3::Y);
            surface.uvs.resize(count, [0.0; 2]);
            surface.positions = positions;
            if !joints.is_empty() {
                surface.pulls = vec![Vec::new(); count];
                for set in 0.. {
                    let (Some(which), Some(weights)) = (reader.read_joints(set), reader.read_weights(set)) else { break };
                    for ((pulls, which), weights) in surface.pulls.iter_mut().zip(which.into_u16()).zip(weights.into_f32()) {
                        pulls.extend(which.into_iter().zip(weights).filter(|(_, w)| *w > 0.0).filter_map(|(j, w)| Some(((*joints.get(j as usize)?)?, w))));
                    }
                }
            }
            raw.surfaces.push(surface);
        }
    }
    if shapes {
        raw.warnings.push("Shape keys aren't brought in, since Roblox meshes don't have them.".to_string());
    }
    for animation in document.animations() {
        raw.motions.extend(read_motion(&animation, &data, &place, &raw.nodes));
    }
    Ok(raw)
}

/// Where the middle of a file Kaye made was in its rig.
fn middle(bytes: &[u8]) -> Option<Vec3> {
    let length = u32::from_le_bytes(bytes.strip_prefix(b"glTF")?.get(8..12)?.try_into().ok()?) as usize;
    let head: serde_json::Value = serde_json::from_slice(bytes.get(20..20 + length)?).ok()?;
    let at = &head["asset"]["extras"]["kayeMiddle"];
    let at = Vec3::new(at[0].as_f64()? as f32, at[1].as_f64()? as f32, at[2].as_f64()? as f32);
    at.is_finite().then_some(at)
}

/// Data written in the file itself, or in one beside it.
fn named(path: &Path, uri: &str) -> Option<Vec<u8>> {
    match uri.strip_prefix("data:") {
        Some(inline) => base64::engine::general_purpose::STANDARD.decode(inline.split_once(";base64,")?.1).ok(),
        None => beside(path, &unescaped(uri)),
    }
}

fn unescaped(uri: &str) -> String {
    let bytes = uri.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let code = (bytes[at] == b'%').then(|| uri.get(at + 1..at + 3)).flatten().and_then(|hex| u8::from_str_radix(hex, 16).ok());
        out.push(code.unwrap_or(bytes[at]));
        at += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn look(path: &Path, buffers: &[Vec<u8>], material: &gltf::Material) -> Surface {
    let plain = material.pbr_metallic_roughness();
    let old = material.pbr_specular_glossiness();
    let color = old.as_ref().map_or(plain.base_color_factor(), |o| o.diffuse_factor());
    let texture = old.as_ref().and_then(|o| o.diffuse_texture()).or(plain.base_color_texture());
    let picture = texture.and_then(|t| match t.texture().source().source() {
        Source::View { view, .. } => buffers.get(view.buffer().index())?.get(view.offset()..view.offset() + view.length()).map(<[u8]>::to_vec),
        Source::Uri { uri, .. } => named(path, uri),
    });
    let transparency = if material.alpha_mode() == gltf::material::AlphaMode::Blend { (1.0 - color[3]).clamp(0.0, 1.0) } else { 0.0 };
    Surface { color: [color[0], color[1], color[2]].map(to_srgb), transparency, picture: picture.map(Arc::new), ..Default::default() }
}

/// Normals for a mesh that came without any.
fn smooth_normals(positions: &[Vec3], indices: &[u32]) -> Vec<Vec3> {
    let mut normals = vec![Vec3::ZERO; positions.len()];
    for t in indices.chunks_exact(3) {
        let [a, b, c] = [t[0], t[1], t[2]].map(|i| positions[i as usize]);
        let out = (b - a).cross(c - a);
        t.iter().for_each(|i| normals[*i as usize] += out);
    }
    normals.iter().map(|n| n.normalize_or(Vec3::Y)).collect()
}

/// What one channel does to a node over time.
struct Channel {
    node: usize,
    times: Vec<f32>,
    values: Values,
    how: Interpolation,
}

enum Values {
    Move(Vec<Vec3>),
    Turn(Vec<Quat>),
    Size(Vec<Vec3>),
}

impl Channel {
    /// The keys either side of a time, and how far between them it is.
    fn between(&self, time: f32) -> (usize, usize, f32, f32) {
        let after = self.times.partition_point(|t| *t <= time);
        if after == 0 {
            return (0, 0, 0.0, 0.0);
        }
        if after == self.times.len() {
            return (after - 1, after - 1, 0.0, 0.0);
        }
        let length = self.times[after] - self.times[after - 1];
        (after - 1, after, if self.how == Interpolation::Step { 0.0 } else { (time - self.times[after - 1]) / length.max(1e-9) }, length)
    }

    /// Mixes the keys around a time. A cubic one keeps a slope either side of each value.
    fn mix<T: Copy + std::ops::Mul<f32, Output = T> + std::ops::Add<Output = T>>(&self, values: &[T], time: f32, plain: impl Fn(T, T, f32) -> T) -> Option<T> {
        let (a, b, t, length) = self.between(time);
        if self.how != Interpolation::CubicSpline {
            return Some(plain(*values.get(a)?, *values.get(b)?, t));
        }
        let (from, out, into, to) = (*values.get(a * 3 + 1)?, *values.get(a * 3 + 2)?, *values.get(b * 3)?, *values.get(b * 3 + 1)?);
        let (t2, t3) = (t * t, t * t * t);
        Some(from * (2.0 * t3 - 3.0 * t2 + 1.0) + out * ((t3 - 2.0 * t2 + t) * length) + to * (3.0 * t2 - 2.0 * t3) + into * ((t3 - t2) * length))
    }
}

fn read_motion<'a, 's>(animation: &gltf::Animation<'a>, data: &(impl Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>), place: &[Option<usize>], nodes: &[RawNode]) -> Option<Motion> {
    let mut channels = Vec::new();
    for channel in animation.channels() {
        let Some(node) = place[channel.target().node().index()] else { continue };
        let reader = channel.reader(data.clone());
        let (Some(times), Some(values)) = (reader.read_inputs(), reader.read_outputs()) else { continue };
        let values = match values {
            ReadOutputs::Translations(v) => Values::Move(v.map(Vec3::from).collect()),
            ReadOutputs::Rotations(v) => Values::Turn(v.into_f32().map(Quat::from_array).collect()),
            ReadOutputs::Scales(v) => Values::Size(v.map(Vec3::from).collect()),
            ReadOutputs::MorphTargetWeights(_) => continue,
        };
        debug_assert!(channel.target().property() != Property::MorphTargetWeights);
        let times: Vec<f32> = times.collect();
        if !times.is_empty() && times.iter().all(|t| t.is_finite()) {
            channels.push(Channel { node, times, values, how: channel.sampler().interpolation() });
        }
    }
    let first = channels.iter().map(|c| c.times[0]).fold(f32::INFINITY, f32::min);
    let last = channels.iter().map(|c| c.times[c.times.len() - 1]).fold(f32::NEG_INFINITY, f32::max);
    let fps = rate_of(&channels, first);
    let count = ((last - first) * fps).round() as usize + 1;
    if channels.is_empty() || count < 2 || count > MOST_FRAMES {
        return None;
    }
    let rest: Vec<(Vec3, Quat, Vec3)> = nodes.iter().map(|n| n.local.to_scale_rotation_translation()).collect();
    let frames = (0..count)
        .map(|frame| {
            let time = first + frame as f32 / fps;
            let mut now = rest.clone();
            for channel in &channels {
                let (scale, turn, at) = &mut now[channel.node];
                match &channel.values {
                    Values::Move(v) => *at = channel.mix(v, time, |a, b, t| a.lerp(b, t)).unwrap_or(*at),
                    Values::Size(v) => *scale = channel.mix(v, time, |a, b, t| a.lerp(b, t)).unwrap_or(*scale),
                    Values::Turn(v) => *turn = channel.mix(v, time, |a, b, t| a.slerp(b, t)).unwrap_or(*turn).normalize(),
                }
            }
            now.into_iter().map(|(scale, turn, at)| Mat4::from_scale_rotation_translation(scale, turn, at)).collect()
        })
        .collect();
    Some(Motion { name: animation.name().filter(|n| !n.is_empty()).unwrap_or("Animation").to_string(), fps, frames })
}

/// The frame rate that puts every key on a whole frame, or 30.
fn rate_of(channels: &[Channel], first: f32) -> f32 {
    let fits = |fps: f32| channels.iter().flat_map(|c| &c.times).all(|t| {
        let frame = (t - first) * fps;
        (frame - frame.round()).abs() < 0.03
    });
    [24.0, 25.0, 30.0, 60.0].into_iter().find(|fps| fits(*fps)).unwrap_or(FPS)
}
