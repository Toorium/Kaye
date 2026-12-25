//! Making rigs, parts and shapes bigger or smaller. No interface code.
//!
//! A rig scales about its feet, so it stays standing where it stood. Every part, joint and
//! attachment goes with it, and so do the positions in its keys, so its animations still fit.
//! A Roblox Pose is a CFrame, which has no scale, so none of this can be keyed. A Rig export
//! writes it as real part sizes and joint offsets, see `rigging::write_into`.

use glam::Vec3;
use rbx_dom_weak::WeakDom;
use rbx_dom_weak::types::{Ref, Variant, Vector3};
use ustr::ustr;

use crate::animation::{Animation, Track};
use crate::math::Xf;
use crate::modifiers::{Modifier, ModifierKind};
use crate::scene::{BOX_CORNERS, BoneId, BoneKind, BoneLink, Drive, MeshFit, Part, PartId, RigId, RigKind, Scene};

/// How far one change can go, so a slip of the mouse can't lose a rig.
pub const LEAST: f32 = 0.01;
pub const MOST: f32 = 100.0;
/// The sizes a Roblox part can have, in studs.
pub const SIZES: std::ops::RangeInclusive<f32> = 0.05..=2048.0;

/// What can be scaled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scaled {
    /// All of it at once, by one amount, since turned joints would shear under three.
    Rig(RigId),
    /// One part or shape, along its own sides.
    Part(PartId),
}

pub fn scale(scene: &mut Scene, animation: &mut Animation, what: Scaled, by: Vec3) {
    match what {
        Scaled::Rig(rig) => scale_rig(scene, animation, rig, by.x),
        Scaled::Part(part) => scale_part(scene, part, by),
    }
}

/// Changes one part's size, leaving where it is and its joints alone, as Studio does.
pub fn scale_part(scene: &mut Scene, part: PartId, by: Vec3) {
    let size = scene.parts[part].size * by.abs();
    set_part_size(scene, part, size);
}

pub fn set_part_size(scene: &mut Scene, part: PartId, size: Vec3) {
    let rig = scene.parts[part].rig;
    crate::rigging::prepare(scene, rig);
    let p = &mut scene.parts[part];
    let size = size.clamp(Vec3::splat(*SIZES.start()), Vec3::splat(*SIZES.end()));
    // A mesh with a file ignores its part's size, and has a scale of its own.
    if let MeshFit::Scaled { scale, offset } = &mut p.mesh_fit {
        let by = size / p.size.max(Vec3::splat(1e-6));
        *scale *= by;
        *offset *= by;
    }
    p.size = size;
    if !scene.rigs[rig].kind.is_single() {
        scene.rigs[rig].rigged = true;
    }
    scene.evaluate();
}

/// The point a rig scales about, in the space it was placed in: under its root part, level
/// with its lowest corner.
fn feet(scene: &Scene, rig: RigId) -> Vec3 {
    let rest = scene.at_rest();
    let to_rig = rest.rigs[rig].placement.inverse();
    let parts = || rest.rigs[rig].parts.iter().copied().filter(|p| !rest.part_is_removed(*p)).map(|p| &rest.parts[p]);
    let Some(root) = parts().find(|p| p.drive == Drive::Root).or_else(|| parts().next()) else {
        return Vec3::ZERO;
    };
    let corners = parts().flat_map(|p| BOX_CORNERS.map(|c| (to_rig * p.world).point(c * p.size * 0.5).y));
    let at = (to_rig * root.world).pos;
    Vec3::new(at.x, corners.fold(f32::INFINITY, f32::min), at.z)
}

/// Whether what a bone keeps in its position is a distance.
fn grows(kind: BoneKind) -> bool {
    !matches!(kind, BoneKind::Setting(prop) if !prop.is_length()) && !matches!(kind, BoneKind::LightSetting(_))
}

fn grow(xf: &mut Xf, by: f32) {
    xf.pos *= by;
}

fn grow_part(part: &mut Part, by: f32) {
    part.size *= by;
    match &mut part.mesh_fit {
        MeshFit::Size => {}
        MeshFit::Scaled { scale, offset } => {
            *scale *= by;
            *offset *= by;
        }
        // Its scale is a share of the part, which has already grown.
        MeshFit::Built { offset, .. } => *offset *= by,
    }
    for tiling in part.decals.iter_mut().filter_map(|d| d.tiling.as_mut()) {
        for studs in [&mut tiling.studs_u, &mut tiling.studs_v, &mut tiling.offset_u, &mut tiling.offset_v] {
            *studs *= by;
        }
    }
}

fn grow_track(track: &mut Track, by: f32) {
    // Reading first keeps a track with no positions shared with its copies.
    let moves = |key: &crate::animation::Key| key.pose.pos != Vec3::ZERO || key.handles[..3].iter().any(Option::is_some);
    if !track.keys.iter().any(moves) {
        return;
    }
    for key in track.keys.iter_mut() {
        grow(&mut key.pose, by);
        for handles in key.handles[..3].iter_mut().flatten() {
            handles.left[1] *= by;
            handles.right[1] *= by;
        }
    }
}

/// Makes a whole rig `by` times as big, with everything that belongs to it.
pub fn scale_rig(scene: &mut Scene, animation: &mut Animation, rig: RigId, by: f32) {
    let by = if by.is_finite() { by.clamp(LEAST, MOST) } else { 1.0 };
    if by == 1.0 || scene.rigs[rig].kind == RigKind::Camera {
        return;
    }
    crate::rigging::prepare(scene, rig);
    let middle = feet(scene, rig);
    let about = |xf: Xf| Xf::new(xf.rot, middle + (xf.pos - middle) * by);
    let ours: Vec<bool> = scene.bones.iter().map(|b| b.rig == rig).collect();
    let keys_grow: Vec<bool> = scene.bones.iter().map(|b| b.rig == rig && grows(b.kind)).collect();
    let grown_link = |link: BoneLink| match link {
        BoneLink::Joint { part0, part1, mut c0, mut c1 } => {
            grow(&mut c0, by);
            grow(&mut c1, by);
            BoneLink::Joint { part0, part1, c0, c1 }
        }
        BoneLink::Skinned { parent_part: None, parent_bone: None, local } => BoneLink::Skinned { parent_part: None, parent_bone: None, local: about(local) },
        BoneLink::Skinned { parent_part, parent_bone, mut local } => {
            grow(&mut local, by);
            BoneLink::Skinned { parent_part, parent_bone, local }
        }
        BoneLink::Free { rest, follow: None } => BoneLink::Free { rest: about(rest), follow: None },
        // Something on another rig is as far away as it ever was.
        BoneLink::Free { mut rest, follow: Some(on) } => {
            if ours[on] {
                grow(&mut rest, by);
            }
            BoneLink::Free { rest, follow: Some(on) }
        }
    };
    let grow_modifier = |modifier: &mut Modifier| {
        if !ours[modifier.bone] {
            return;
        }
        match &mut modifier.kind {
            ModifierKind::Unparent(unparent) => match unparent.anchor {
                None => unparent.hold = about(unparent.hold),
                Some(on) if ours[on] => grow(&mut unparent.hold, by),
                Some(_) => {}
            },
            ModifierKind::Copy(copy) => {
                if copy.source.is_some_and(|s: BoneId| ours[s]) {
                    grow(&mut copy.offset, by);
                }
            }
            ModifierKind::Shake(shake) => shake.movement *= by,
            ModifierKind::Mover(mover) => mover.scaled(by),
            ModifierKind::Ik(_) | ModifierKind::LookAt(_) | ModifierKind::Limit(_) | ModifierKind::Inherit(_) | ModifierKind::Ragdoll(_) | ModifierKind::Spring(_) => {}
        }
    };

    for part in scene.parts.iter_mut().filter(|p| p.rig == rig) {
        grow_part(part, by);
        part.file_cframe = about(part.file_cframe);
        if let Drive::Rigid { offset, .. } = &mut part.drive {
            grow(offset, by);
        }
    }
    for bone in scene.bones.iter_mut().filter(|b| b.rig == rig) {
        bone.link = grown_link(bone.link);
        if grows(bone.kind) {
            grow(&mut bone.pose, by);
        }
        bone.tail_local *= by;
        bone.pivot = bone.pivot.map(|at| at * by);
        if let Some(object) = &mut bone.object {
            std::sync::Arc::make_mut(object).grow(by);
        }
    }
    for attachment in &mut scene.attachments {
        if scene.parts[attachment.part].rig == rig {
            grow(&mut attachment.local, by);
        }
    }
    scene.modifiers.iter_mut().for_each(grow_modifier);

    for (_, track) in animation.tracks.iter_mut().filter(|(bone, _)| keys_grow[**bone]) {
        grow_track(track, by);
    }
    for clip in &mut animation.clips {
        for (_, track) in clip.tracks.iter_mut().filter(|(bone, _)| keys_grow[**bone]) {
            grow_track(track, by);
        }
        if let Some(setup) = &mut clip.setup {
            setup.modifiers.iter_mut().for_each(grow_modifier);
            for (bone, link) in &mut setup.controls {
                if ours[*bone] {
                    *link = grown_link(*link);
                }
            }
        }
    }
    let rig = &mut scene.rigs[rig];
    rig.scale *= by;
    if !rig.kind.is_single() {
        rig.rigged = true;
    }
    scene.evaluate();
}

/// Scales everything in a rig's original model that Kaye doesn't keep itself, such as welds'
/// offsets, bones, attachments it left alone and a Humanoid's HipHeight. `write_into` then
/// puts each part, joint and attachment exactly where Kaye has it. `moved` is what's added to
/// a place once it's been scaled.
pub(crate) fn scale_model(dom: &mut WeakDom, by: f32, moved: Vec3) {
    const OFFSETS: [&str; 5] = ["C0", "C1", "CFrame0", "CFrame1", "Offset"];
    let refs: Vec<Ref> = dom.descendants().map(|i| i.referent()).collect();
    for r in refs {
        let Some(inst) = dom.get_by_ref_mut(r) else {
            continue;
        };
        let grown = |v: &Vector3| Vector3::new(v.x * by, v.y * by, v.z * by);
        let mut names: Vec<&str> = OFFSETS.to_vec();
        match inst.class.as_str() {
            "Attachment" | "Bone" => names.push("CFrame"),
            "FileMesh" => names.push("Scale"),
            // One of Roblox's own shapes goes by its part's size already.
            "SpecialMesh" if crate::import::built_shape(inst).is_none() => names.push("Scale"),
            "Texture" => names.extend(["StudsPerTileU", "StudsPerTileV", "OffsetStudsU", "OffsetStudsV"]),
            "Humanoid" => names.push("HipHeight"),
            // An R15 body is sized from these when its height or width is changed.
            "Vector3Value" if inst.name == "OriginalSize" || inst.name == "OriginalPosition" => names.push("Value"),
            _ => {}
        }
        if inst.properties.contains_key(&ustr("CFrame")) {
            names.push("Size");
        }
        for name in names {
            match inst.properties.get_mut(&ustr(name)) {
                Some(Variant::CFrame(at)) => at.position = grown(&at.position),
                Some(Variant::Vector3(v)) => *v = grown(v),
                Some(Variant::Float32(v)) => *v *= by,
                _ => {}
            }
        }
        if let Some(Variant::OptionalCFrame(Some(at))) = inst.properties.get_mut(&ustr("WorldPivotData")) {
            let p = grown(&at.position);
            at.position = Vector3::new(p.x + moved.x, p.y + moved.y, p.z + moved.z);
        }
    }
}
