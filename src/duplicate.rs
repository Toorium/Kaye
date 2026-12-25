//! Copying rigs, cameras and shapes whole: their parts, bones, clothes, modifiers and
//! animations. A copy keeps working after the project it came from is closed, so it can be
//! pasted into another one.

use std::collections::{BTreeMap, HashMap};

use glam::Vec3;

use crate::animation::{Animation, Clip, Track};
use crate::dynamics::Dynamics;
use crate::math::Xf;
use crate::models::kept::{KeptMesh, mesh_id, mesh_name, new_id, picture_id};
use crate::modifiers::{self, Modifier, ModifierKind, Setup};
use crate::scene::{Bone, BoneId, BoneLink, Drive, PartId, RigId, Scene, free_name};

/// Some rigs on the clipboard, with the scene they were in as it was then.
#[derive(Clone, Debug)]
pub struct RigCopy {
    scene: Scene,
    animation: Animation,
    rigs: Vec<RigId>,
}

pub fn copy(scene: &Scene, animation: &Animation, rigs: &[RigId]) -> RigCopy {
    let mut scene = scene.clone();
    scene.dynamics = Dynamics::default();
    let mut animation = animation.clone();
    // The showing animation's range is only on it once it's been put there.
    animation.store_range();
    let rigs = rigs.iter().copied().filter(|r| scene.rigs.get(*r).is_some_and(|r| !r.removed && r.kind != crate::scene::RigKind::Lighting)).collect();
    RigCopy { scene, animation, rigs }
}

/// Where each copied part, bone and rig goes among the ones already there.
struct Places<'a> {
    parts: HashMap<PartId, PartId>,
    bones: HashMap<BoneId, BoneId>,
    rigs: HashMap<RigId, RigId>,
    from: &'a Scene,
    /// The scene pasted into, when it's the one the copy came from. What a copy points at
    /// outside itself, such as a part it looks at, is still there then.
    still_there: Option<&'a Scene>,
}

impl Places<'_> {
    fn bone(&self, id: BoneId) -> Option<BoneId> {
        let outside = |scene: &&Scene| scene.bones.get(id).is_some_and(|b| !b.removed && b.name == self.from.bones[id].name);
        self.bones.get(&id).copied().or_else(|| self.still_there.filter(outside).map(|_| id))
    }

    fn rig(&self, id: RigId) -> Option<RigId> {
        let outside = |scene: &&Scene| scene.rigs.get(id).is_some_and(|r| !r.removed);
        self.rigs.get(&id).copied().or_else(|| self.still_there.filter(outside).map(|_| id))
    }

    /// Where the rig that has this bone stands.
    fn placement(&self, bone: BoneId) -> Xf {
        self.from.rigs[self.from.bones[bone].rig].placement
    }

    fn link(&self, bone: BoneId, link: BoneLink) -> BoneLink {
        match link {
            BoneLink::Joint { part0, part1, c0, c1 } => BoneLink::Joint { part0: self.parts[&part0], part1: self.parts[&part1], c0, c1 },
            BoneLink::Skinned { parent_part, parent_bone, local } => {
                BoneLink::Skinned { parent_part: parent_part.map(|p| self.parts[&p]), parent_bone: parent_bone.map(|b| self.bones[&b]), local }
            }
            BoneLink::Free { rest, follow } => match follow.map(|f| (f, self.bone(f))) {
                None => BoneLink::Free { rest, follow: None },
                Some((_, Some(follow))) => BoneLink::Free { rest, follow: Some(follow) },
                // What it followed didn't come along, so it stays where it was.
                Some((lost, None)) => BoneLink::Free { rest: self.placement(bone).inverse() * self.from.bones[lost].frame * rest, follow: None },
            },
        }
    }

    fn modifier(&self, modifier: &Modifier) -> Option<Modifier> {
        let mut out = modifiers::moved(modifier, |b| self.bone(b), |r| self.rig(r))?;
        if let (ModifierKind::Unparent(was), ModifierKind::Unparent(now)) = (&modifier.kind, &mut out.kind) {
            if let Some(lost) = was.anchor.filter(|_| now.anchor.is_none()) {
                now.hold = self.placement(modifier.bone).inverse() * self.from.bones[lost].frame * was.hold;
            }
        }
        Some(out)
    }

    fn tracks(&self, tracks: &BTreeMap<BoneId, Track>) -> BTreeMap<BoneId, Track> {
        tracks.iter().filter_map(|(bone, track)| Some((*self.bones.get(bone)?, track.clone()))).collect()
    }

    fn setup(&self, setup: &Setup) -> Setup {
        Setup {
            modifiers: setup.modifiers.iter().filter_map(|m| self.modifier(m)).collect(),
            controls: setup.controls.iter().filter_map(|(bone, link)| Some((*self.bones.get(bone)?, self.link(*bone, *link)))).collect(),
        }
    }
}

/// `name` without the number an earlier copy was given, so a copy of "R6 2" is "R6 3".
fn without_number(name: &str) -> &str {
    match name.rsplit_once(' ') {
        Some((base, number)) if !base.is_empty() && !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()) => base,
        _ => name,
    }
}

impl RigCopy {
    pub fn is_empty(&self) -> bool {
        self.rigs.is_empty()
    }

    pub fn len(&self) -> usize {
        self.rigs.len()
    }

    /// The box around everything copied, or `None` for cameras, which have no size.
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        let boxes = self.rigs.iter().filter_map(|r| self.scene.bounds(Some(*r)));
        boxes.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    }

    /// Adds the copied rigs, moved over by `shift`, and gives their ids. `same_project` says
    /// this is the scene they were copied from, so what they point at in it still counts.
    pub fn paste(&self, scene: &mut Scene, animation: &mut Animation, shift: Vec3, same_project: bool) -> Vec<RigId> {
        let from = &self.scene;
        let (mut parts, mut bones, mut rigs) = (HashMap::new(), HashMap::new(), HashMap::new());
        let (mut part_ids, mut bone_ids) = (Vec::new(), Vec::new());
        for &rig in &self.rigs {
            rigs.insert(rig, scene.rigs.len() + rigs.len());
        }
        // By the rig each says it's in, so one a rig's own list has let go of isn't lost.
        for id in (0..from.parts.len()).filter(|id| rigs.contains_key(&from.parts[*id].rig)) {
            parts.insert(id, scene.parts.len() + part_ids.len());
            part_ids.push(id);
        }
        for id in (0..from.bones.len()).filter(|id| rigs.contains_key(&from.bones[*id].rig)) {
            bones.insert(id, scene.bones.len() + bone_ids.len());
            bone_ids.push(id);
        }
        let there = same_project.then(|| scene.clone());
        let places = Places { parts, bones, rigs, from, still_there: there.as_ref() };

        // A mesh Kaye keeps gets a copy too, or painting one rig would paint the other.
        let mut meshes: HashMap<u64, u64> = HashMap::new();
        for &id in &part_ids {
            let mut part = from.parts[id].clone();
            if let Some(kept) = part.mesh_asset.as_deref().and_then(mesh_id).and_then(|id| from.meshes.iter().find(|m| m.id == id)) {
                let id = *meshes.entry(kept.id).or_insert_with(|| {
                    let id = new_id();
                    scene.meshes.push(KeptMesh { id, mesh: kept.mesh.clone() });
                    id
                });
                part.mesh_asset = Some(mesh_name(id));
            }
            if let Some(kept) = part.texture_asset.as_deref().and_then(picture_id).and_then(|id| from.pictures.iter().find(|p| p.id == id)) {
                if !scene.pictures.iter().any(|p| p.id == kept.id) {
                    scene.pictures.push(kept.clone());
                }
            }
            part.rig = places.rigs[&part.rig];
            part.drive = match part.drive {
                Drive::Root => Drive::Root,
                Drive::Bone(b) => Drive::Bone(places.bones[&b]),
                Drive::Rigid { parent, offset } => Drive::Rigid { parent: places.parts[&parent], offset },
            };
            part.file_parent = part.file_parent.and_then(|p| places.parts.get(&p).copied());
            scene.parts.push(part);
        }
        for &id in &bone_ids {
            let was = &from.bones[id];
            scene.bones.push(Bone {
                rig: places.rigs[&was.rig],
                parent: was.parent.and_then(|p| places.bones.get(&p).copied()),
                children: was.children.iter().filter_map(|c| places.bones.get(c).copied()).collect(),
                link: places.link(id, was.link),
                part: was.part.and_then(|p| places.parts.get(&p).copied()),
                on: was.on.and_then(|p| places.parts.get(&p).copied()),
                object: was.object.as_ref().map(|o| {
                    let ends = o.ends.map(|e| e.and_then(|e| places.bones.get(&e).copied()));
                    if ends == o.ends { o.clone() } else { std::sync::Arc::new(crate::instances::Object { ends, ..(**o).clone() }) }
                }),
                ..was.clone()
            });
        }
        for &id in &self.rigs {
            let mut rig = from.rigs[id].clone();
            let old_name = rig.name.clone();
            // The model it came from names the meshes it had before.
            rig.rigged |= from.rigs[id].parts.iter().any(|p| from.parts[*p].mesh_asset.as_deref().and_then(mesh_id).is_some());
            rig.name = free_name(without_number(&rig.name), |name| scene.rigs.iter().any(|r| !r.removed && r.name == name));
            rig.parts = rig.parts.iter().filter_map(|p| places.parts.get(p).copied()).collect();
            rig.bones = rig.bones.iter().filter_map(|b| places.bones.get(b).copied()).collect();
            for set in &mut rig.sets {
                set.bones = set.bones.iter().filter_map(|b| places.bones.get(b).copied()).collect();
            }
            rig.folder = rig.folder.filter(|f| same_project && scene.folders.get(*f).is_some_and(|f| !f.removed));
            rig.placement.pos += shift;
            // A camera or a shape is one object, so its bone goes by the same name.
            if rig.kind.is_single() {
                for bone in &rig.bones {
                    let bone = &mut scene.bones[*bone];
                    if bone.name == old_name {
                        bone.name.clone_from(&rig.name);
                    }
                }
            }
            scene.rigs.push(rig);
        }
        let moved = |order: &[usize], places: &HashMap<usize, usize>| order.iter().filter_map(|id| places.get(id).copied()).collect::<Vec<_>>();
        scene.part_order.extend(moved(&from.part_order, &places.parts));
        scene.skinned_order.extend(moved(&from.skinned_order, &places.bones));
        scene.free_order.extend(moved(&from.free_order, &places.bones));
        for attachment in &from.attachments {
            if let Some(&part) = places.parts.get(&attachment.part) {
                scene.attachments.push(crate::scene::Attachment { part, ..attachment.clone() });
            }
        }
        let copied = |m: &&Modifier| places.bones.contains_key(&m.bone);
        scene.modifiers.extend(from.modifiers.iter().filter(copied).filter_map(|m| places.modifier(m)));

        if !same_project && !meshes.is_empty() {
            scene.sent.take_in(from.sent.clone());
        }
        animation.tracks.extend(places.tracks(&self.animation.tracks));
        for clip in &self.animation.clips {
            let Some(&rig) = places.rigs.get(&clip.rig) else {
                continue;
            };
            animation.clips.push(Clip {
                rig,
                tracks: places.tracks(&clip.tracks),
                fps: clip.fps.or(animation.separate.then_some(self.animation.fps)),
                setup: clip.setup.as_ref().map(|s| places.setup(s)),
                // Publishing the copy mustn't write over the one it came from.
                published: None,
                ..clip.clone()
            });
        }
        animation.ensure_clips(scene);
        scene.evaluate();
        self.rigs.iter().map(|r| places.rigs[r]).collect()
    }
}
