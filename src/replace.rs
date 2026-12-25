//! Puts another rig in the place of one that's already animated, for the same character with
//! other accessories. Bones are matched by name and keep their ids, so keys, modifiers and
//! everything that follows a bone carry on with nothing to change. No interface code.

use crate::animation::Animation;
use crate::math::Xf;
use crate::modifiers;
use crate::scene::{BOX_CORNERS, Bone, BoneId, BoneKind, BoneLink, Drive, PartId, RigId, Scene, free_name};

/// How far apart two rigs' feet have to end up before the new one is lifted or lowered.
const LEVEL: f32 = 0.02;

/// The bones two rigs share, as the old one's beside the new one's, and the old one's that the
/// new one doesn't have. Of several with one name, the first goes with the first.
fn shared(scene: &Scene, rig: RigId, file: &Scene, from: RigId) -> (Vec<(BoneId, BoneId)>, Vec<BoneId>) {
    let mut theirs = file.joints(from);
    let (mut pairs, mut missing) = (Vec::new(), Vec::new());
    for old in scene.joints(rig) {
        match theirs.iter().position(|new| file.bones[*new].name == scene.bones[old].name) {
            Some(at) => pairs.push((old, theirs.remove(at))),
            None => missing.push(old),
        }
    }
    (pairs, missing)
}

/// The part a rig's joints all hang from, which is where it stands.
fn root_part(scene: &Scene, rig: RigId) -> Option<PartId> {
    let top = |mut part: PartId| {
        for _ in 0..scene.parts.len() {
            part = match scene.parts[part].drive {
                Drive::Root => break,
                Drive::Rigid { parent, .. } => parent,
                Drive::Bone(bone) => match scene.bones[bone].link {
                    BoneLink::Joint { part0, .. } => part0,
                    _ => break,
                },
            };
        }
        part
    };
    let holds = scene.joints(rig).into_iter().filter_map(|b| match scene.bones[b].link {
        BoneLink::Joint { part0, .. } => Some(top(part0)),
        BoneLink::Skinned { parent_part, .. } => parent_part.map(top),
        BoneLink::Free { .. } => None,
    });
    let holds: Vec<PartId> = holds.collect();
    let most = holds.iter().copied().max_by_key(|p| (holds.iter().filter(|h| *h == p).count(), std::cmp::Reverse(*p)));
    most.or_else(|| scene.rigs[rig].parts.iter().copied().find(|p| scene.parts[*p].drive == Drive::Root))
}

/// How low a rig's limbs reach once moved by `by`. Hats and capes don't count, since what a
/// character wears shouldn't lift its feet off the floor.
fn lowest(scene: &Scene, rig: RigId, by: Xf) -> Option<f32> {
    let limbs = scene.rigs[rig].parts.iter().map(|p| &scene.parts[*p]).filter(|p| !p.removed && matches!(p.drive, Drive::Bone(_)));
    let corners = limbs.flat_map(|p| BOX_CORNERS.map(|c| by.point(p.world.point(c * p.size * 0.5)).y));
    let skinned = scene.joints(rig).into_iter().map(|b| &scene.bones[b]).filter(|b| matches!(b.link, BoneLink::Skinned { .. }));
    corners.chain(skinned.map(|b| by.point(b.head()).y)).reduce(f32::min)
}

/// Replaces `rig` with the rig in `file`, standing on the same spot. Returns the names of the
/// bones the new one doesn't have, whose keys and modifiers go. Nothing changes when the two
/// have too little in common.
pub fn replace(scene: &mut Scene, animation: &mut Animation, rig: RigId, mut file: Scene) -> Result<Vec<String>, String> {
    let from = (0..file.rigs.len()).filter(|r| !file.joints(*r).is_empty()).max_by_key(|r| (shared(scene, rig, &file, *r).0.len(), std::cmp::Reverse(*r)));
    let Some(from) = from else {
        return Err("There's no rig in that file.".to_string());
    };
    let (pairs, mut missing) = shared(scene, rig, &file, from);
    if pairs.len() <= missing.len() {
        return Err(format!("{} has different bones, so it can't take over {}'s animation.", file.rigs[from].name, scene.rigs[rig].name));
    }

    // Its root goes where the old one's is, and then its feet do.
    let (rest, new_rest) = (scene.at_rest(), file.at_rest());
    let placement = scene.rigs[rig].placement;
    let mut place = match (root_part(&rest, rig), root_part(&new_rest, from)) {
        (Some(old), Some(new)) => rest.parts[old].world * new_rest.parts[new].world.inverse(),
        _ => placement,
    };
    if let (Some(floor), Some(feet)) = (lowest(&rest, rig, Xf::IDENTITY), lowest(&new_rest, from, place)) {
        if (floor - feet).abs() > LEVEL {
            place.pos.y += floor - feet;
        }
    }
    let place = placement.inverse() * place * file.rigs[from].placement;

    let (first_part, mut next_bone) = (scene.parts.len(), scene.bones.len());
    let mut bone_ids = vec![None; file.bones.len()];
    for (old, new) in &pairs {
        bone_ids[*new] = Some(*old);
    }
    let theirs: Vec<BoneId> = file.rigs[from].bones.iter().copied().filter(|b| !file.bones[*b].removed).collect();
    for new in &theirs {
        if bone_ids[*new].is_none() {
            bone_ids[*new] = Some(next_bone);
            next_bone += 1;
        }
    }
    let mut part_ids = vec![None; file.parts.len()];
    for (at, part) in file.rigs[from].parts.iter().enumerate() {
        part_ids[*part] = Some(first_part + at);
    }
    let bone_of = |b: BoneId| bone_ids[b].expect("a rig's bones only point at its own");
    let part_of = |p: PartId| part_ids[p].expect("a rig's parts only point at its own");

    for part in scene.rigs[rig].parts.clone() {
        scene.parts[part].removed = true;
    }
    for attachment in scene.attachments.iter_mut().filter(|a| scene.parts[a.part].rig == rig) {
        attachment.removed = true;
    }
    // A part that's gone can't be see-through, and one with its name in the new rig takes over.
    for bone in scene.rigs[rig].bones.clone() {
        if let Some(on) = scene.bones[bone].on {
            let name = &scene.parts[on].name;
            match file.rigs[from].parts.iter().find(|p| file.parts[**p].name == *name) {
                Some(new) => scene.bones[bone].on = part_ids[*new],
                None => missing.push(bone),
            }
        }
    }
    // Loose, so taking these out leaves the new rig alone.
    for old in &missing {
        let bone = &mut scene.bones[*old];
        bone.link = BoneLink::Skinned { parent_part: None, parent_bone: None, local: bone.frame };
        bone.parent = None;
        bone.children.clear();
    }

    for part in &file.rigs[from].parts {
        let mut part = file.parts[*part].clone();
        part.rig = rig;
        part.file_cframe = place * part.file_cframe;
        part.file_parent = part.file_parent.map(part_of);
        part.drive = match part.drive {
            Drive::Root => Drive::Root,
            Drive::Bone(bone) => Drive::Bone(bone_of(bone)),
            Drive::Rigid { parent, offset } => Drive::Rigid { parent: part_of(parent), offset },
        };
        scene.parts.push(part);
    }
    let mut added: Vec<(BoneId, Bone)> = Vec::new();
    for new in &theirs {
        let mut bone = file.bones[*new].clone();
        bone.rig = rig;
        bone.parent = bone.parent.map(bone_of);
        bone.children.retain(|c| bone_ids[*c].is_some());
        bone.children.iter_mut().for_each(|c| *c = bone_of(*c));
        bone.link = match bone.link {
            BoneLink::Joint { part0, part1, c0, c1 } => BoneLink::Joint { part0: part_of(part0), part1: part_of(part1), c0, c1 },
            BoneLink::Skinned { parent_part, parent_bone, local } => {
                let local = if parent_part.is_none() && parent_bone.is_none() { place * local } else { local };
                BoneLink::Skinned { parent_part: parent_part.map(part_of), parent_bone: parent_bone.map(bone_of), local }
            }
            BoneLink::Free { rest, follow } => BoneLink::Free { rest, follow: follow.map(bone_of) },
        };
        bone.on = bone.on.map(part_of);
        if let Some(object) = bone.object.as_mut().filter(|o| o.ends.iter().any(Option::is_some)) {
            let object = std::sync::Arc::make_mut(object);
            object.ends = object.ends.map(|e| e.map(bone_of));
        }
        added.push((bone_of(*new), bone));
    }
    // New ones go on the end in the order their ids were given.
    added.sort_by_key(|(id, _)| *id);
    for (id, bone) in added {
        match scene.bones.get_mut(id) {
            Some(old) => *old = Bone { pose: old.pose, value: old.value, ..bone },
            None => scene.bones.push(bone),
        }
    }

    let old_bones = scene.rigs[rig].bones.clone();
    scene.part_order.retain(|p| scene.parts[*p].rig != rig);
    scene.part_order.extend(file.part_order.iter().filter_map(|p| part_ids[*p]));
    scene.skinned_order.retain(|b| !old_bones.contains(b));
    scene.skinned_order.extend(file.skinned_order.iter().filter_map(|b| bone_ids[*b]));
    let placed: std::collections::HashSet<BoneId> = scene.free_order.iter().copied().collect();
    scene.free_order.extend(file.free_order.iter().filter_map(|b| bone_ids[*b]).filter(|b| !placed.contains(b)));
    for mut attachment in std::mem::take(&mut file.attachments) {
        if let Some(part) = part_ids[attachment.part] {
            attachment.part = part;
            scene.attachments.push(attachment);
        }
    }

    let new = &mut file.rigs[from];
    let mut bones: Vec<BoneId> = theirs.iter().map(|b| bone_of(*b)).collect();
    bones.extend(old_bones.into_iter().filter(|b| !pairs.iter().any(|(old, _)| old == b)));
    let name = free_name(&new.name, |name| scene.rigs.iter().enumerate().any(|(id, r)| id != rig && !r.removed && r.name == name));
    let old = &mut scene.rigs[rig];
    old.name = name;
    old.parts = new.parts.iter().map(|p| part_of(*p)).collect();
    old.bones = bones;
    (old.kind, old.prepared, old.rigged, old.scale) = (new.kind, new.prepared, new.rigged, new.scale);
    old.source_file = std::mem::take(&mut new.source_file);
    (old.shirt, old.pants, old.model) = (new.shirt.take(), new.pants.take(), new.model.take());

    scene.meshes.append(&mut file.meshes);
    scene.pictures.append(&mut file.pictures);
    let names = missing.iter().filter(|b| !matches!(scene.bones[**b].kind, BoneKind::Setting(_))).map(|b| scene.bones[*b].name.clone()).collect();
    for gone in modifiers::delete_bones(scene, &missing) {
        animation.forget_gone(scene, gone);
    }
    scene.evaluate();
    Ok(names)
}
