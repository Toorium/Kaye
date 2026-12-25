//! `.fbx` and `.obj`, read with ufbx.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use glam::{Mat3, Mat4, Quat, Vec3, Vec4};

use super::{MOST_FRAMES, Motion, Raw, RawNode, Surface, beside};

fn vec3(v: ufbx::Vec3) -> Vec3 {
    Vec3::new(v.x as f32, v.y as f32, v.z as f32)
}

fn mat4(m: &ufbx::Matrix) -> Mat4 {
    let column = |x: f64, y: f64, z: f64, w: f32| Vec4::new(x as f32, y as f32, z as f32, w);
    Mat4::from_cols(column(m.m00, m.m10, m.m20, 0.0), column(m.m01, m.m11, m.m21, 0.0), column(m.m02, m.m12, m.m22, 0.0), column(m.m03, m.m13, m.m23, 1.0))
}

fn transform(t: &ufbx::Transform) -> Mat4 {
    let r = t.rotation;
    Mat4::from_scale_rotation_translation(vec3(t.scale), Quat::from_xyzw(r.x as f32, r.y as f32, r.z as f32, r.w as f32).normalize(), vec3(t.translation))
}

pub(super) fn read(bytes: &[u8], path: &Path) -> Result<Raw, String> {
    let is_obj = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("obj"));
    let text = path.to_string_lossy();
    let options = ufbx::LoadOpts {
        target_axes: ufbx::CoordinateAxes::right_handed_y_up(),
        target_unit_meters: if is_obj { 0.0 } else { 1.0 },
        space_conversion: ufbx::SpaceConversion::ModifyGeometry,
        generate_missing_normals: true,
        // An OBJ says its colors and pictures in a file beside it.
        load_external_files: is_obj,
        ignore_missing_external_files: true,
        filename: ufbx::StringOpt::Ref(&text),
        ..Default::default()
    };
    let scene = ufbx::load_memory(bytes, options).map_err(|e| format!("Not a file Kaye can read: {}", e.description))?;
    let mut raw = Raw { unitless: is_obj, ..Default::default() };
    // ufbx lists parents before children.
    let nodes: Vec<&ufbx::Node> = scene.nodes.iter().map(|n| &**n).collect();
    let place: HashMap<u32, usize> = nodes.iter().enumerate().map(|(i, n)| (n.element.element_id, i)).collect();
    for node in &nodes {
        raw.nodes.push(RawNode {
            name: node.element.name.to_string(),
            parent: node.parent.as_ref().and_then(|p| place.get(&p.element.element_id)).copied(),
            local: transform(&node.local_transform),
            bound: None,
            bone: node.bone.is_some(),
        });
    }
    let mut shapes = false;
    for (index, node) in nodes.iter().enumerate() {
        let Some(mesh) = &node.mesh else { continue };
        shapes |= !mesh.blend_deformers.is_empty();
        let world = mat4(&node.geometry_to_world);
        let skin = mesh.skin_deformers.first();
        // Which node each of the skin's clusters is.
        let mut pullers: Vec<Option<usize>> = Vec::new();
        for cluster in skin.iter().flat_map(|s| s.clusters.iter()) {
            let bone = cluster.bone_node.as_ref().and_then(|b| place.get(&b.element.element_id)).copied();
            if let Some(bone) = bone {
                raw.nodes[bone].bone = true;
                let bind = mat4(&cluster.geometry_to_bone);
                if bind.determinant().abs() > 1e-20 {
                    raw.nodes[bone].bound.get_or_insert(world * bind.inverse());
                }
            }
            pullers.push(bone);
        }
        read_surfaces(&mut raw, path, node, mesh, index, &world, skin.map(|s| &**s), &pullers);
    }
    if shapes {
        raw.warnings.push("Shape keys aren't brought in, since Roblox meshes don't have them.".to_string());
    }
    if is_obj {
        raw.warnings.push("OBJ files don't say how big they are, so each unit is now a stud. If that's the wrong size, change Scale in its Properties.".to_string());
    }
    let fps = scene.settings.frames_per_second.clamp(1.0, 240.0);
    for stack in scene.anim_stacks.iter() {
        let (from, to) = (stack.time_begin, stack.time_end);
        let count = ((to - from) * fps).round().max(0.0) as usize + 1;
        if count < 2 || count > MOST_FRAMES {
            continue;
        }
        let frames = (0..count).map(|f| nodes.iter().map(|n| transform(&ufbx::evaluate_transform(&stack.anim, n, from + f as f64 / fps))).collect()).collect();
        let name = stack.element.name.rsplit('|').next().unwrap_or_default().trim().to_string();
        raw.motions.push(Motion { name: if name.is_empty() { "Animation".into() } else { name }, fps: fps as f32, frames });
    }
    Ok(raw)
}

#[allow(clippy::too_many_arguments)]
fn read_surfaces(raw: &mut Raw, path: &Path, node: &ufbx::Node, mesh: &ufbx::Mesh, index: usize, world: &Mat4, skin: Option<&ufbx::SkinDeformer>, pullers: &[Option<usize>]) {
    let turn = Mat3::from_mat4(*world);
    let turn = if turn.determinant().abs() > 1e-20 { turn.inverse().transpose() } else { turn };
    let mirrored = world.determinant() < 0.0;
    let mut corners = vec![0u32; mesh.max_face_triangles * 3];
    for part in mesh.material_parts.iter().filter(|p| p.num_triangles > 0) {
        let material = node.materials.get(part.index as usize).or_else(|| mesh.materials.get(part.index as usize)).map(|m| &**m);
        let mut surface = Surface { name: node.element.name.to_string(), node: index, ..look(path, material) };
        let mut known: HashMap<(u32, [u32; 5]), u32> = HashMap::new();
        for face in part.face_indices.iter() {
            let face = mesh.faces[*face as usize];
            let triangles = mesh.triangulate_face(&mut corners, face) as usize;
            for corner in corners[..triangles * 3].iter().map(|c| *c as usize) {
                let normal = if mesh.vertex_normal.exists { vec3(mesh.vertex_normal[corner]) } else { Vec3::Y };
                let uv = if mesh.vertex_uv.exists { mesh.vertex_uv[corner] } else { ufbx::Vec2::default() };
                let uv = [uv.x as f32, 1.0 - uv.y as f32];
                let vertex = mesh.vertex_indices[corner];
                let bits = [normal.x, normal.y, normal.z, uv[0], uv[1]].map(f32::to_bits);
                let next = surface.positions.len() as u32;
                let at = *known.entry((vertex, bits)).or_insert(next);
                if at == next {
                    surface.positions.push(world.transform_point3(vec3(mesh.vertex_position[corner])));
                    surface.normals.push((turn * normal).normalize_or(Vec3::Y));
                    surface.uvs.push(uv);
                    if let Some(skin) = skin {
                        let list = skin.vertices.get(vertex as usize).map_or(&[][..], |v| &skin.weights.as_ref()[v.weight_begin as usize..(v.weight_begin + v.num_weights) as usize]);
                        surface.pulls.push(list.iter().filter_map(|w| Some(((*pullers.get(w.cluster_index as usize)?)?, w.weight as f32))).collect());
                    }
                }
                surface.indices.push(at);
            }
        }
        if mirrored {
            surface.indices.chunks_exact_mut(3).for_each(|t| t.swap(1, 2));
        }
        raw.surfaces.push(surface);
    }
}

/// A material's color and picture.
fn look(path: &Path, material: Option<&ufbx::Material>) -> Surface {
    let mut surface = Surface { color: [0.64, 0.64, 0.65], ..Default::default() };
    let Some(material) = material else { return surface };
    let color = if material.pbr.base_color.has_value { &material.pbr.base_color } else { &material.fbx.diffuse_color };
    let texture = [&material.pbr.base_color, &material.fbx.diffuse_color].into_iter().filter(|m| m.texture_enabled).find_map(|m| m.texture.as_ref());
    if let Some(texture) = texture {
        let content: &[u8] = &texture.content;
        let named = [&texture.relative_filename, &texture.filename, &texture.absolute_filename];
        let data = if content.is_empty() { named.into_iter().filter(|n| !n.is_empty()).find_map(|n| beside(path, n)) } else { Some(content.to_vec()) };
        surface.picture = data.map(Arc::new);
    }
    if surface.picture.is_some() {
        surface.color = [1.0; 3];
    } else if color.has_value {
        let v = color.value_vec4;
        surface.color = [v.x, v.y, v.z].map(|c| super::to_srgb(c as f32));
    }
    let opacity = &material.pbr.opacity;
    if opacity.has_value && opacity.texture.is_none() {
        surface.transparency = (1.0 - opacity.value_vec4.x as f32).clamp(0.0, 1.0);
    }
    surface
}
