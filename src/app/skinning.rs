//! Bones and weights in the Rigging tab: placing bones with clicks, and painting which of them
//! moves each spot of a mesh. The logic is in `crate::skeleton` and `crate::weights`.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use egui::{Align2, Checkbox, Color32, Popup, Pos2, Rect, Slider, Stroke, Ui, ecolor::Hsva, vec2};
use glam::{Mat4, Quat, Vec3};

use super::chrome::{self, ToolButton};
use super::icons::Icon;
use super::rig_mode::Mode;
use super::side::{info, prop_row, section, title_row, wide_button};
use super::{KayeApp, Selection, ToastKind, theme, viewport};
use crate::gizmo::OpKind;
use crate::math::Xf;
use crate::models::kept::is_kept;
use crate::rbxmesh::{RobloxMesh, asset_id};
use crate::scene::{BoneId, PartId, RigId};
use crate::settings::Action;
use crate::skeleton::{self, Ready};
use crate::weights::{self, Brush, Dab, Problems, Skin, Stroke as BrushStroke, Worked};

/// The brush's size, in points across the screen from its middle.
const SIZES: std::ops::RangeInclusive<f32> = 4.0..=250.0;
/// A stroke is a row of dabs this far apart, against the brush's size.
const SPACING: f32 = 0.2;
/// How far Wiggle turns a bone, in radians.
const WIGGLE: f32 = 0.55;

/// How the brush is set, which it keeps between uses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushSettings {
    pub brush: Brush,
    /// Clicks give whole pieces to the bone instead of painting.
    pub pieces: bool,
    pub size: f32,
    pub strength: f32,
    pub mirror: bool,
    pub wiggle: bool,
}

impl Default for BrushSettings {
    fn default() -> Self {
        Self { brush: Brush::Add, pieces: false, size: 45.0, strength: 0.35, mirror: true, wiggle: false }
    }
}

/// Painting one rig's weights.
pub struct Painting {
    pub rig: RigId,
    skins: Vec<Skin>,
    /// What `skins` was made from.
    shape: u64,
    /// Left to right, seen from the rig.
    middle: f32,
    stroke: Option<(BrushStroke, Pos2)>,
    /// Where the brush is over the mesh.
    over: Option<Hit>,
    problems: Problems,
    /// What `problems` was counted from.
    counted: u64,
}

/// A spot on a mesh under the mouse.
#[derive(Clone, Copy)]
struct Hit {
    skin: usize,
    face: usize,
    /// Where it is at rest, and where it shows now.
    rest: Vec3,
    shown: Vec3,
}

/// Weights being worked out on another thread.
pub struct Attaching {
    rig: RigId,
    done: Receiver<Worked>,
}

/// Every bone's own color, by its place in the rig, each far from the last.
pub fn bone_color(place: usize) -> Color32 {
    let place = place as f32;
    Hsva::new((0.02 + place * 0.618_034).fract(), 0.62 + 0.2 * (place * 0.37).fract(), 0.98, 1.0).into()
}

impl KayeApp {
    /// The rig that bones go in: the one something's picked on, or the only one there is.
    pub(super) fn boning_rig(&self) -> Option<RigId> {
        let picked = match self.selection {
            Selection::Rig(r) => Some(r),
            Selection::Part(p) => Some(self.scene.parts[p].rig),
            Selection::Bone(b) => Some(self.scene.bones[b].rig),
            Selection::Attachment(a) => Some(self.scene.parts[self.scene.attachments[a].part].rig),
            _ => None,
        };
        let fits = |r: &RigId| !self.scene.rigs[*r].removed && !self.scene.rigs[*r].kind.is_single();
        let mut all = (0..self.scene.rigs.len()).filter(fits);
        picked.filter(fits).or_else(|| all.next().filter(|_| all.next().is_none()))
    }

    /// The picked bone, when it's one a mesh bends with.
    fn picked_bone(&self) -> Option<BoneId> {
        self.selected_bone().filter(|b| skeleton::is_bone(&self.scene, *b))
    }

    fn picked_bones(&self) -> Vec<BoneId> {
        self.selected_bones().into_iter().filter(|b| skeleton::is_bone(&self.scene, *b)).collect()
    }

    pub fn toggle_bone_tool(&mut self) {
        self.stop_painting();
        self.rigging.placing = !self.rigging.placing;
    }

    /// Adds a bone where a click landed, hanging from the one that's picked.
    pub fn place_bone(&mut self, rig: RigId, at: Vec3) {
        let from = self.picked_bone().filter(|b| self.scene.bones[*b].rig == rig);
        let mut result = Err(String::new());
        self.edit_rig("Add bone", |scene, _| result = skeleton::add(scene, rig, from, at, ""));
        self.picked_result(result.map(|b| vec![b]));
    }

    /// Adds a bone to the end of the picked one and starts moving it.
    pub fn extrude_bone(&mut self, ctx: &egui::Context) {
        let Some(from) = self.picked_bone() else { return };
        let (rig, at) = (self.scene.bones[from].rig, skeleton::next_spot(&self.scene, from));
        let mut result = Err(String::new());
        self.edit_rig("Extrude bone", |scene, _| result = skeleton::add(scene, rig, Some(from), at, ""));
        if self.picked_result(result.map(|b| vec![b])) {
            self.begin_modal(ctx, OpKind::Move);
        }
    }

    pub fn mirror_bones(&mut self) {
        let bones = self.picked_bones();
        let mut result = Err(String::new());
        self.edit_rig("Mirror bones", |scene, _| result = skeleton::mirror(scene, &bones));
        self.picked_result(result);
    }

    pub fn add_skeleton(&mut self, which: Ready) {
        let Some(rig) = self.boning_rig() else { return };
        // A tail or wings with nothing picked go on the first bone there is.
        let from = self.picked_bone().or_else(|| skeleton::bones(&self.scene, rig).first().copied()).filter(|_| !which.is_whole());
        let mut result = Err(String::new());
        self.edit_rig(&format!("Add {}", which.label().to_lowercase()), |scene, _| result = skeleton::ready_made(scene, rig, which, from));
        // Its first bone, which the rest hang from.
        self.picked_result(result.map(|made| made.into_iter().take(1).collect()));
    }

    /// Picks the bones an edit made, or says why it didn't. Returns whether it did.
    fn picked_result(&mut self, result: Result<Vec<BoneId>, String>) -> bool {
        self.rest_pose.take();
        match result {
            Ok(bones) => {
                self.select_bones(bones, false);
                true
            }
            Err(error) => {
                self.toast(ToastKind::Warning, error);
                false
            }
        }
    }

    /// A rig's meshes that are only on Roblox, which have to be copied to be changed. Parts a
    /// joint moves aren't bones' to bend.
    fn meshes_to_keep(&self, rig: RigId) -> Result<Vec<(PartId, Arc<RobloxMesh>)>, String> {
        let mut found = Vec::new();
        for &part in &self.scene.rigs[rig].parts {
            let p = &self.scene.parts[part];
            let Some(id) = p.mesh_asset.as_deref().and_then(asset_id).filter(|id| !is_kept(*id)) else { continue };
            if self.scene.part_is_removed(part) || self.scene.part_owner(part).is_some() || p.class != "MeshPart" {
                continue;
            }
            match self.assets.loaded_mesh(id) {
                Some(mesh) => found.push((part, mesh.clone())),
                None => return Err(format!("{}'s mesh hasn't come from Roblox yet. Try again in a moment.", p.name)),
            }
        }
        Ok(found)
    }

    /// Works out what every bone moves, by itself.
    pub fn attach_to_bones(&mut self) {
        let Some(rig) = self.boning_rig() else { return };
        self.hold_still();
        let job = self.meshes_to_keep(rig).and_then(|keep| {
            let mut rest = self.scene.at_rest();
            keep.iter().for_each(|(part, mesh)| weights::keep(&mut rest, *part, mesh));
            weights::job(&rest, rig)
        });
        match job {
            Ok(job) => {
                let (tx, done) = channel();
                std::thread::spawn(move || {
                    let _ = tx.send(weights::work_out(job));
                });
                self.rigging.attaching = Some(Attaching { rig, done });
            }
            Err(error) => self.toast(ToastKind::Warning, error),
        }
    }

    pub fn is_attaching(&self) -> bool {
        self.rigging.attaching.is_some()
    }

    fn poll_attaching(&mut self) {
        let Some(attaching) = &self.rigging.attaching else { return };
        match attaching.done.try_recv() {
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.rigging.attaching = None;
                self.toast(ToastKind::Error, "The weights couldn't be worked out.");
            }
            Ok(worked) => {
                let rig = attaching.rig;
                self.rigging.attaching = None;
                let keep = self.meshes_to_keep(rig).unwrap_or_default();
                let mut fits = false;
                self.edit_rig("Attach to bones", |scene, _| {
                    keep.iter().for_each(|(part, mesh)| weights::keep(scene, *part, mesh));
                    fits = weights::apply(scene, &worked);
                });
                if !fits {
                    self.toast(ToastKind::Warning, "The rig changed while its weights were being worked out. Try again.");
                }
            }
        }
    }

    pub fn is_painting(&self) -> bool {
        self.rigging.paint.is_some()
    }

    pub fn toggle_painting(&mut self) {
        if self.rigging.paint.is_some() {
            self.stop_painting();
            return;
        }
        let Some(rig) = self.boning_rig() else { return };
        let bones = skeleton::bones(&self.scene, rig);
        let Some(&first) = bones.first() else {
            self.toast(ToastKind::Warning, "There are no bones to paint for yet. Add some first, or pick a ready-made skeleton.");
            return;
        };
        match self.meshes_to_keep(rig) {
            Err(error) => return self.toast(ToastKind::Warning, error),
            Ok(keep) if !keep.is_empty() => self.edit_rig("Copy meshes", |scene, _| keep.iter().for_each(|(part, mesh)| weights::keep(scene, *part, mesh))),
            Ok(_) => {}
        }
        if weights::kept_parts(&self.scene, rig).is_empty() {
            self.toast(ToastKind::Warning, "This rig has no mesh that bones can bend. Roblox only bends MeshParts.");
            return;
        }
        self.rigging.placing = false;
        if self.picked_bone().is_none_or(|b| !bones.contains(&b)) {
            self.select(Selection::Bone(first));
        } else if let Some(bone) = self.picked_bone().filter(|_| !self.extra_bones.is_empty()) {
            self.select(Selection::Bone(bone));
        }
        self.rigging.paint = Some(Painting { rig, skins: Vec::new(), shape: 0, middle: 0.0, stroke: None, over: None, problems: Problems::default(), counted: 0 });
    }

    pub fn stop_painting(&mut self) {
        self.end_stroke();
        self.rigging.paint = None;
        self.hold_still();
    }

    /// Lets go of a bone Wiggle has turned, which every change to the rig needs first.
    pub(super) fn hold_still(&mut self) {
        if self.scene.at_rest.1.take().is_some() {
            self.scene.evaluate();
        }
    }

    pub(super) fn end_stroke(&mut self) {
        if self.rigging.paint.as_mut().and_then(|p| p.stroke.take()).is_some() {
            self.finish_rig_edit("Paint weights");
        }
    }

    /// Keeps what's being painted in step with the rig, every frame.
    pub(super) fn sync_skinning(&mut self, ctx: &egui::Context) {
        self.poll_attaching();
        if self.rigging.attaching.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }
        if self.mode != Mode::Rigging {
            self.rigging.placing = false;
            if self.rigging.paint.is_some() {
                self.stop_painting();
            }
            return;
        }
        if self.scene.bones.iter().any(|b| b.kind == crate::scene::BoneKind::Skinned) {
            // Bones rest wherever they've been put now.
            self.rest_pose.take();
        }
        let Some(rig) = self.rigging.paint.as_ref().map(|p| p.rig) else { return };
        if self.scene.rigs.get(rig).is_none_or(|r| r.removed) || weights::kept_parts(&self.scene, rig).is_empty() || skeleton::bones(&self.scene, rig).is_empty() {
            self.stop_painting();
            return;
        }
        let shape = shape_of(self, rig);
        if self.rigging.paint.as_ref().is_some_and(|p| p.shape != shape) {
            self.end_stroke();
            self.hold_still();
            let (skins, middle) = (weights::skins(&self.scene, rig), skeleton::middle(&self.scene, rig));
            if let Some(paint) = &mut self.rigging.paint {
                (paint.skins, paint.middle, paint.shape, paint.over) = (skins, middle, shape, None);
            }
        }
        let counted = weights_of(self, rig);
        if self.rigging.paint.as_ref().is_some_and(|p| p.stroke.is_none() && p.counted != counted) {
            let problems = weights::check(&self.scene, rig, &self.rigging.paint.as_ref().expect("checked just above").skins);
            if let Some(paint) = &mut self.rigging.paint {
                (paint.problems, paint.counted) = (problems, counted);
            }
        }
        let wiggle = self.picked_bone().filter(|b| self.rigging.brush.wiggle && self.scene.bones[*b].rig == rig && self.session.is_none());
        match wiggle {
            Some(bone) => {
                let t = ctx.input(|i| i.time) as f32;
                let turn = Quat::from_rotation_x((t * 2.6).sin() * WIGGLE) * Quat::from_rotation_z((t * 1.7).sin() * WIGGLE * 0.8);
                self.scene.at_rest.1 = Some((bone, turn));
                self.scene.evaluate();
                ctx.request_repaint();
            }
            None => self.hold_still(),
        }
    }

    /// The color of each of a mesh's bones while its rig is painted. The picked one keeps its
    /// own and the rest are dulled, so what it moves stands out.
    pub(super) fn paint_colors(&self, part: PartId, mesh: &RobloxMesh) -> Option<Vec<Vec3>> {
        let paint = self.rigging.paint.as_ref()?;
        if !paint.skins.iter().any(|s| s.part == part) {
            return None;
        }
        let picked = self.picked_bone();
        let bones = skeleton::bones(&self.scene, paint.rig);
        let colors = mesh.bones.iter().map(|name| match bones.iter().position(|b| self.scene.bones[*b].name == *name) {
            Some(place) => shown_color(place, picked == Some(bones[place])),
            None => Vec3::ZERO,
        });
        Some(colors.collect())
    }

    /// How a bone is drawn while its rig is painted.
    pub(super) fn painted_bone_color(&self, bone: BoneId) -> Option<Color32> {
        let paint = self.rigging.paint.as_ref()?;
        (self.scene.bones[bone].rig == paint.rig).then(|| skeleton::bones(&self.scene, paint.rig).iter().position(|b| *b == bone).map(bone_color)).flatten()
    }
}

/// A bone's color on the mesh, as light.
fn shown_color(place: usize, picked: bool) -> Vec3 {
    let c = egui::Rgba::from(bone_color(place));
    let color = Vec3::new(c.r(), c.g(), c.b());
    if picked { color } else { Vec3::splat(0.07).lerp(color, 0.42) }
}

/// Changes whenever the meshes themselves, or where they stand, do.
fn shape_of(app: &KayeApp, rig: RigId) -> u64 {
    let mut hash = DefaultHasher::new();
    for part in weights::kept_parts(&app.scene, rig) {
        let p = &app.scene.parts[part];
        (part, &p.mesh_asset).hash(&mut hash);
        for f in p.world.pos.to_array().into_iter().chain(p.world.rot.to_array()).chain(p.size.to_array()) {
            f.to_bits().hash(&mut hash);
        }
    }
    // A mirror goes by where the middle bones are.
    skeleton::bones(&app.scene, rig).len().hash(&mut hash);
    hash.finish() | 1
}

/// Changes whenever any weight does, or a bone's name.
fn weights_of(app: &KayeApp, rig: RigId) -> u64 {
    let mut hash = DefaultHasher::new();
    for part in weights::kept_parts(&app.scene, rig) {
        weights::kept_mesh(&app.scene, part).map(Arc::as_ptr).hash(&mut hash);
    }
    for bone in skeleton::bones(&app.scene, rig) {
        app.scene.bones[bone].name.hash(&mut hash);
    }
    (app.history.revision(), hash.finish()).hash(&mut hash);
    hash.finish() | 1
}

/// Colors a mesh's vertices by what moves them. The shader takes a color from the edge of a
/// vertex when that's below zero, which no edge is.
pub(super) fn color_vertices(vertices: &mut [crate::render::meshes::Vertex], mesh: &RobloxMesh, colors: &[Vec3]) {
    for (i, vertex) in vertices.iter_mut().enumerate() {
        let weights = mesh.weights.get(i).copied().unwrap_or_default();
        let mut color = Vec3::ZERO;
        for (bone, amount) in weights.bones.into_iter().zip(weights.amounts) {
            color += colors.get(bone as usize).copied().unwrap_or_default() * (amount as f32 / 255.0);
        }
        vertex.edge = (-color - Vec3::ONE).to_array();
    }
}

/// Every place a ray goes through one of a rig's meshes or boxes, nearest first.
fn crossings(app: &KayeApp, part: PartId, ray: &crate::camera::Ray) -> Vec<f32> {
    let p = &app.scene.parts[part];
    let Some((_, mesh)) = viewport::part_mesh(app, p) else {
        let (origin, dir) = (p.world.inverse().point(ray.origin), p.world.rot.inverse() * ray.dir);
        let (a, b) = ((-p.size * 0.5 - origin) / dir, (p.size * 0.5 - origin) / dir);
        let (near, far) = (a.min(b).max_element(), a.max(b).min_element());
        return if near <= far && far > 0.0 { vec![near.max(0.0), far] } else { Vec::new() };
    };
    let fit = p.world.matrix() * weights::mesh_fit(p, mesh);
    let corner = |i: u32| fit.transform_point3(mesh.positions[i as usize]);
    let mut hits: Vec<f32> = mesh.indices.chunks_exact(3).filter_map(|t| crate::math::ray_triangle(ray.origin, ray.dir, [corner(t[0]), corner(t[1]), corner(t[2])])).collect();
    hits.sort_by(f32::total_cmp);
    hits
}

/// Where a bone put down by a click goes: the middle of the limb under the mouse, or level
/// with the picked bone when there's nothing under it.
fn spot_inside(app: &KayeApp, rect: Rect, mouse: Pos2) -> Option<(RigId, Vec3)> {
    let ray = app.camera.screen_ray(mouse, rect);
    let only = app.boning_rig();
    let mut best: Option<(RigId, f32, f32)> = None;
    for (id, part) in app.scene.parts.iter().enumerate() {
        if !app.scene.part_is_visible(id) || app.scene.rigs[part.rig].kind.is_single() || only.is_some_and(|r| r != part.rig) || part.transparency > 0.98 {
            continue;
        }
        let hits = crossings(app, id, &ray);
        let Some(&near) = hits.first() else { continue };
        if best.is_none_or(|(_, b, _)| near < b) {
            // Two faces meeting on an edge are one way in.
            let far = hits.iter().copied().find(|t| *t > near + 1e-3).unwrap_or(near);
            best = Some((part.rig, near, far));
        }
    }
    if let Some((rig, near, far)) = best {
        return Some((rig, ray.origin + ray.dir * (near + far) * 0.5));
    }
    let rig = only?;
    let level = match app.picked_bone() {
        Some(bone) => app.scene.bones[bone].frame.pos,
        None => app.scene.rig_frame(rig).pos,
    };
    let facing = -app.camera.to_camera();
    let t = (level - ray.origin).dot(facing) / ray.dir.dot(facing);
    (t > 0.0).then(|| (rig, ray.origin + ray.dir * t))
}

/// The mesh under the mouse, bent as it's showing.
fn mesh_under(app: &KayeApp, rect: Rect, mouse: Pos2) -> Option<Hit> {
    let paint = app.rigging.paint.as_ref()?;
    let ray = app.camera.screen_ray(mouse, rect);
    let mut best: Option<(f32, Hit)> = None;
    for (index, skin) in paint.skins.iter().enumerate() {
        if !app.scene.part_is_visible(skin.part) {
            continue;
        }
        let mesh = weights::kept_mesh(&app.scene, skin.part)?;
        let moves = moves_of(app, mesh);
        let bent = mesh.skinned(viewport_fit(app, skin.part, mesh), &moves, Xf::IDENTITY);
        for (face, t) in mesh.indices.chunks_exact(3).enumerate() {
            let corners = [t[0], t[1], t[2]].map(|i| Vec3::from_array(bent[i as usize].pos));
            let Some(far) = crate::math::ray_triangle(ray.origin, ray.dir, corners) else { continue };
            if best.is_some_and(|(b, _)| far >= b) {
                continue;
            }
            let shown = ray.origin + ray.dir * far;
            let rest = skin.faces[face].map(|s| skin.spots[s as usize]);
            let share = shares_of(shown, corners);
            best = Some((far, Hit { skin: index, face, rest: rest[0] * share.x + rest[1] * share.y + rest[2] * share.z, shown }));
        }
    }
    best.map(|(_, hit)| hit)
}

fn viewport_fit(app: &KayeApp, part: PartId, mesh: &RobloxMesh) -> Mat4 {
    app.scene.parts[part].world.matrix() * weights::mesh_fit(&app.scene.parts[part], mesh)
}

/// How far each of a mesh's bones is from rest, which only Wiggle moves here.
fn moves_of(app: &KayeApp, mesh: &RobloxMesh) -> Vec<Option<Xf>> {
    let (rest, scene) = (app.rest_pose(), &app.scene);
    let Some(rig) = app.rigging.paint.as_ref().map(|p| p.rig) else { return Vec::new() };
    let bones = skeleton::bones(scene, rig);
    mesh.bones.iter().map(|name| bones.iter().find(|b| scene.bones[**b].name == *name).map(|b| scene.bones[*b].frame * rest.bones[*b].inverse())).collect()
}

/// How much of each corner a point on a triangle is.
fn shares_of(p: Vec3, [a, b, c]: [Vec3; 3]) -> Vec3 {
    let whole = (b - a).cross(c - a);
    let size = whole.length_squared();
    if size < 1e-20 {
        return Vec3::X;
    }
    let (u, v) = ((c - b).cross(p - b).dot(whole) / size, (a - c).cross(p - c).dot(whole) / size);
    Vec3::new(u, v, 1.0 - u - v)
}

/// The mouse in the 3D view while bones are placed or weights painted. Returns whether it was
/// taken.
pub(super) fn input(app: &mut KayeApp, ctx: &egui::Context, response: &egui::Response, mouse: Pos2, modifiers: egui::Modifiers, inside: bool, rect: Rect) -> bool {
    if app.mode != Mode::Rigging || app.session.is_some() || app.box_select.is_some() {
        return false;
    }
    let (pressed, down, secondary) = ctx.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.secondary_pressed()));
    if app.rigging.placing {
        app.hover = Selection::None;
        app.rigging.spot = spot_inside(app, rect, mouse).filter(|_| inside).map(|(_, at)| at);
        if secondary && inside {
            app.rigging.placing = false;
            app.suppress_menu = true;
        } else if response.clicked() && !modifiers.alt {
            if app.swallow_click {
                app.swallow_click = false;
            } else if let Some((rig, at)) = spot_inside(app, rect, mouse) {
                app.place_bone(rig, at);
            }
        }
        return !modifiers.alt;
    }
    app.rigging.spot = None;
    if app.rigging.paint.is_none() {
        return false;
    }
    let stroking = app.rigging.paint.as_ref().is_some_and(|p| p.stroke.is_some());
    if modifiers.alt && !stroking {
        return false;
    }
    app.hover = Selection::None;
    let over = if inside || stroking { mesh_under(app, rect, mouse) } else { None };
    if let Some(paint) = &mut app.rigging.paint {
        paint.over = over;
    }
    if secondary && inside {
        // Picks the bone that holds what's under the mouse.
        app.suppress_menu = true;
        if let Some(bone) = over.and_then(|hit| holder(app, hit)) {
            app.select(Selection::Bone(bone));
        }
        return true;
    }
    if stroking && !down {
        app.end_stroke();
        return true;
    }
    let Some(bone) = app.picked_bone().filter(|b| app.rigging.paint.as_ref().is_some_and(|p| p.rig == app.scene.bones[*b].rig)) else {
        if pressed && inside && over.is_some() {
            app.toast(ToastKind::Warning, "Pick a bone to paint for, in the Workspace or with a right click on the mesh.");
        }
        return true;
    };
    if pressed && inside && over.is_none() {
        // Off the mesh, a click can still reach a bone.
        if let Selection::Bone(other) = viewport::pick(app, rect, mouse) {
            app.select(Selection::Bone(other));
        }
        return true;
    }
    if pressed && inside {
        let Some(hit) = over else { return true };
        if app.rigging.brush.pieces {
            give_piece(app, hit, bone);
            return true;
        }
        app.begin_rig_edit();
        if let Some(paint) = &mut app.rigging.paint {
            paint.stroke = Some((BrushStroke::new(&paint.skins), mouse));
        }
        dab(app, hit, bone, modifiers, rect);
    } else if stroking {
        let from = app.rigging.paint.as_ref().and_then(|p| p.stroke.as_ref()).map_or(mouse, |(_, at)| *at);
        let step = (app.rigging.brush.size * SPACING).max(2.0);
        let count = ((mouse - from).length() / step).floor();
        // A long flick makes the most dabs it can in one frame, a little further apart.
        let dabs = count.min(16.0) as usize;
        for i in 1..=dabs {
            let at = from + (mouse - from) * (i as f32 / dabs as f32);
            if let Some(hit) = mesh_under(app, rect, at) {
                dab(app, hit, bone, modifiers, rect);
            }
        }
        if dabs > 0 {
            if let Some((_, last)) = app.rigging.paint.as_mut().and_then(|p| p.stroke.as_mut()) {
                *last = mouse;
            }
        }
        ctx.request_repaint();
    }
    true
}

/// The bone that moves a spot the most.
fn holder(app: &KayeApp, hit: Hit) -> Option<BoneId> {
    let paint = app.rigging.paint.as_ref()?;
    let skin = &paint.skins[hit.skin];
    let mesh = weights::kept_mesh(&app.scene, skin.part)?;
    let nearest = mesh.indices.chunks_exact(3).nth(hit.face)?.iter().copied().min_by(|a, b| {
        let far = |v: &u32| skin.spots[skin.spot_of[*v as usize] as usize].distance(hit.rest);
        far(a).total_cmp(&far(b))
    })?;
    let held = mesh.weights.get(nearest as usize)?;
    let most = (0..4).filter(|i| held.amounts[*i] > 0).max_by_key(|i| held.amounts[*i])?;
    let name = mesh.bones.get(held.bones[most] as usize)?;
    skeleton::bones(&app.scene, paint.rig).into_iter().find(|b| app.scene.bones[*b].name == *name)
}

fn give_piece(app: &mut KayeApp, hit: Hit, bone: BoneId) {
    let Some(skin) = app.rigging.paint.as_ref().map(|p| p.skins[hit.skin].clone()) else { return };
    let spot = skin.faces[hit.face][0];
    app.edit_rig("Give piece to bone", |scene, _| weights::give_piece(scene, &skin, spot, bone));
}

/// Ctrl takes away and Shift smooths, whichever brush is picked.
fn brush_now(app: &KayeApp, modifiers: egui::Modifiers) -> Brush {
    if modifiers.command {
        Brush::Remove
    } else if modifiers.shift {
        Brush::Smooth
    } else {
        app.rigging.brush.brush
    }
}

fn dab(app: &mut KayeApp, hit: Hit, bone: BoneId, modifiers: egui::Modifiers, rect: Rect) {
    let brush = app.rigging.brush;
    let radius = brush.size * app.camera.point_scale(rect)(hit.shown);
    let kind = brush_now(app, modifiers);
    let Some(paint) = &mut app.rigging.paint else { return };
    let mirror = brush.mirror.then(|| (app.scene.rigs[paint.rig].placement, paint.middle));
    if let Some((stroke, _)) = &mut paint.stroke {
        let dab = Dab { skin: hit.skin, face: hit.face, at: hit.rest, radius, strength: brush.strength, brush: kind };
        stroke.dab(&mut app.scene, &paint.skins, bone, dab, mirror);
    }
}

/// The brush, or where the next bone goes, over the 3D view.
pub(super) fn paint_over(app: &KayeApp, painter: &egui::Painter, rect: Rect) {
    if app.mode != Mode::Rigging {
        return;
    }
    let hint = |text: &str| {
        let at = rect.center_bottom() - vec2(0.0, 26.0);
        let galley = painter.layout_no_wrap(text.to_string(), theme::font(), theme::text());
        let frame = Align2::CENTER_CENTER.anchor_size(at, galley.size()).expand2(vec2(10.0, 5.0));
        painter.rect_filled(frame, 4.0, theme::cover());
        painter.galley(frame.min + vec2(10.0, 5.0), galley, theme::text());
    };
    let to_screen = app.camera.projector(rect);
    if app.rigging.placing {
        if let Some(at) = app.rigging.spot.and_then(&to_screen) {
            if let Some(from) = app.picked_bone().and_then(|b| to_screen(app.scene.bones[b].frame.pos)) {
                painter.line_segment([from, at], Stroke::new(2.0, theme::accent()));
            }
            painter.circle_filled(at, 5.0, theme::accent());
            painter.circle_stroke(at, 5.0, Stroke::new(1.0, Color32::WHITE));
        }
        hint("Click to place bones. Right click when done.");
        return;
    }
    let Some(paint) = &app.rigging.paint else {
        if app.is_attaching() {
            hint("Attaching to bones...");
        }
        return;
    };
    if app.is_attaching() {
        hint("Attaching to bones...");
    }
    let Some(at) = paint.over.and_then(|hit| to_screen(hit.shown)) else { return };
    let color = app.picked_bone().and_then(|b| app.painted_bone_color(b)).unwrap_or(theme::ink());
    if app.rigging.brush.pieces {
        painter.circle_filled(at, 5.0, color);
        painter.circle_stroke(at, 5.0, Stroke::new(1.0, Color32::BLACK));
        return;
    }
    let size = app.rigging.brush.size;
    painter.circle_stroke(at, size + 1.0, Stroke::new(1.0, Color32::from_black_alpha(150)));
    painter.circle_stroke(at, size, Stroke::new(1.5, color));
    let modifiers = painter.ctx().input(|i| i.modifiers);
    let mark = match brush_now(app, modifiers) {
        Brush::Add => "+",
        Brush::Remove => "\u{2212}",
        Brush::Smooth => "~",
    };
    painter.text(at + vec2(size * 0.71 + 8.0, size * 0.71 + 6.0), Align2::CENTER_CENTER, mark, theme::strong_font(14.0), color);
}

/// What the left toolbar has for bones and weights.
pub(super) fn tools(app: &KayeApp) -> Vec<Vec<ToolButton>> {
    let tint = Some(theme::bone_icon());
    let rig = app.boning_rig();
    let (bone, any) = (app.picked_bone().is_some(), rig.is_some_and(|r| !skeleton::bones(&app.scene, r).is_empty()));
    vec![
        vec![
            ToolButton::new(Icon::AddBone, tint, rig.is_some(), app.tip(Action::AddBone), |app, _| app.toggle_bone_tool()).lit(app.rigging.placing),
            ToolButton::new(Icon::ExtrudeBone, tint, bone, app.tip(Action::ExtrudeBone), |app, ctx| app.extrude_bone(ctx)),
            ToolButton::new(Icon::MirrorBones, tint, bone, app.tip(Action::MirrorBones), |app, _| app.mirror_bones()),
            ToolButton::new(Icon::Skeleton, tint, rig.is_some(), "Ready-Made Skeleton", |_, _| {}).opening(skeleton_popup),
        ],
        vec![
            ToolButton::new(Icon::AttachBones, tint, any && !app.is_attaching(), "Attach to Bones", |app, _| app.attach_to_bones()),
            ToolButton::new(Icon::Brush, tint, any || app.is_painting(), app.tip(Action::PaintWeights), |app, _| app.toggle_painting()).lit(app.is_painting()),
        ],
    ]
}

fn skeleton_popup(app: &mut KayeApp, button: &egui::Response) {
    let Some(rig) = app.boning_rig() else { return };
    let bare = skeleton::bones(&app.scene, rig).is_empty();
    Popup::menu(button).align(egui::RectAlign::RIGHT_START).gap(6.0).show(|ui| {
        chrome::menu_rows(ui);
        for which in Ready::ALL {
            if chrome::item(ui, which.label(), "", bare || !which.is_whole()) {
                app.add_skeleton(which);
            }
        }
    });
}

/// Shortcuts for both.
pub(super) fn shortcuts(app: &mut KayeApp, ctx: &egui::Context) {
    if (app.rigging.placing || app.is_painting()) && app.pressed(ctx, Action::Cancel) {
        if app.rigging.placing {
            app.rigging.placing = false;
        } else {
            app.stop_painting();
        }
    }
    if app.picked_bone().is_some() && !app.is_painting() && app.pressed(ctx, Action::ExtrudeBone) {
        app.extrude_bone(ctx);
    }
    if app.pressed(ctx, Action::AddBone) && app.boning_rig().is_some() {
        app.toggle_bone_tool();
    }
    if app.pressed(ctx, Action::MirrorBones) && app.picked_bone().is_some() {
        app.mirror_bones();
    }
    if app.pressed(ctx, Action::PaintWeights) {
        app.toggle_painting();
    }
    for (action, by) in [(Action::SmallerBrush, 1.0 / 1.15), (Action::LargerBrush, 1.15)] {
        if app.is_painting() && app.pressed(ctx, action) {
            app.rigging.brush.size = (app.rigging.brush.size * by).clamp(*SIZES.start(), *SIZES.end());
        }
    }
}

/// The Rigging tab's Properties while weights are painted.
pub(super) fn paint_properties(app: &mut KayeApp, ui: &mut Ui) {
    let Some((rig, problems)) = app.rigging.paint.as_ref().map(|p| (p.rig, p.problems)) else { return };
    let bone = app.picked_bone();
    let name = bone.map_or("No Bone Picked".to_string(), |b| app.scene.bones[b].name.clone());
    title_row(ui, &name, "Weights", |ui| {
        if let Some(color) = bone.and_then(|b| app.painted_bone_color(b)) {
            let (spot, _) = ui.allocate_exact_size(vec2(12.0, 12.0), egui::Sense::hover());
            ui.painter().circle_filled(spot.center(), 5.0, color);
        }
    });
    section(ui, "Brush", |ui| {
        let brush = &mut app.rigging.brush;
        const BRUSHES: [Brush; 3] = [Brush::Add, Brush::Remove, Brush::Smooth];
        let set = if brush.pieces { 3 } else { BRUSHES.iter().position(|b| *b == brush.brush).unwrap_or(0) };
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            let width = ui.available_width() - 12.0;
            if let Some(i) = chrome::choices(ui, &["Add", "Remove", "Smooth", "Piece"], Some(set), Some(width)) {
                brush.pieces = i == 3;
                if let Some(kind) = BRUSHES.get(i) {
                    brush.brush = *kind;
                }
            }
        });
        ui.add_space(4.0);
        if brush.pieces {
            info(ui, "Click", "Gives a whole piece to the bone");
        } else {
            prop_row(ui, "Size", |ui| slider(ui, &mut brush.size, SIZES, true, 1.0));
            prop_row(ui, "Strength", |ui| slider(ui, &mut brush.strength, 0.02..=1.0, false, 100.0));
            prop_row(ui, "Mirror", |ui| {
                theme::sunken(ui);
                ui.add(Checkbox::without_text(&mut brush.mirror));
            });
        }
        prop_row(ui, "Wiggle", |ui| {
            theme::sunken(ui);
            let response = ui.add(Checkbox::without_text(&mut brush.wiggle));
            chrome::tooltip(response, "Swings the bone, to see what bends with it");
        });
    });
    section(ui, "Check", |ui| {
        let spots = |n: usize| if n == 1 { "1 spot".to_string() } else { format!("{n} spots") };
        if problems.is_empty() {
            info(ui, "Result", "Every spot has a bone");
        }
        if problems.unmoved > 0 {
            info(ui, "No bone", &spots(problems.unmoved));
        }
        if problems.lost > 0 {
            info(ui, "Bone gone", &spots(problems.lost));
        }
        if !problems.is_empty() {
            prop_row(ui, "", |ui| {
                if wide_button(ui, "Fix").clicked() {
                    let skins = app.rigging.paint.as_ref().map(|p| p.skins.clone()).unwrap_or_default();
                    app.hold_still();
                    app.edit_rig("Fix weights", |scene, _| weights::fix(scene, rig, &skins));
                }
            });
        }
        prop_row(ui, "", |ui| {
            let tip = "Works out all the weights again by how near each bone is through the body";
            if chrome::tooltip(wide_button(ui, "Attach to Bones"), tip).clicked() && !app.is_attaching() {
                app.attach_to_bones();
            }
        });
        prop_row(ui, "", |ui| {
            if wide_button(ui, "Done").clicked() {
                app.stop_painting();
            }
        });
    });
}

fn slider(ui: &mut Ui, value: &mut f32, range: std::ops::RangeInclusive<f32>, logarithmic: bool, shown: f64) {
    theme::sunken(ui);
    ui.spacing_mut().slider_width = (ui.available_width() - 48.0).max(40.0);
    ui.add(
        Slider::new(value, range)
            .logarithmic(logarithmic)
            .custom_formatter(move |v, _| format!("{:.0}{}", v * shown, if shown > 1.0 { "%" } else { "" }))
            .custom_parser(move |s| s.trim_end_matches('%').trim().parse::<f64>().ok().map(|v| v / shown)),
    );
}
