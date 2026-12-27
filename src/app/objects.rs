//! Attachments, lights and effects in the 3D view and the menus that add them.

use std::collections::HashMap;

use egui::{Color32, Pos2, Rect, Shape, Stroke, Ui, Vec2, vec2};
use glam::Vec3;

use super::icons::{self, Icon};
use super::{KayeApp, RowKey, Selection, chrome, theme};
use crate::animation::Animation;
use crate::instances::{self, Holder, Kind, Object};
use crate::math::Xf;
use crate::props::Prop;
use crate::scene::{BoneId, BoneKind, Drive, FolderId, Scene};

/// How far from an icon's middle a click still lands on it.
const REACH: f32 = 9.0;
const ICON_SIZE: f32 = 15.0;

pub fn icon(kind: Kind) -> Icon {
    match kind {
        Kind::Attachment => Icon::AttachmentPoint,
        Kind::PointLight => Icon::PointLight,
        Kind::SpotLight => Icon::SpotLight,
        Kind::SurfaceLight => Icon::SurfaceLight,
        Kind::Emitter => Icon::Emitter,
        Kind::Beam => Icon::Beam,
        Kind::Trail => Icon::Trail,
    }
}

pub fn tint(kind: Kind) -> Color32 {
    match kind {
        Kind::Attachment => theme::part_icon(),
        _ if kind.is_light() => theme::lighting_icon(),
        _ => theme::modifier_icon(),
    }
}

/// The items that add one, for menus.
pub fn new_items(app: &mut KayeApp, ui: &mut Ui, folder: Option<FolderId>, into: Option<Holder>) {
    for kind in Kind::offered() {
        if matches!(kind, Kind::PointLight | Kind::Emitter) {
            ui.separator();
        }
        if ui.button(kind.label()).clicked() {
            app.add_instance(kind, folder, into);
            ui.close();
        }
    }
}

impl KayeApp {
    /// What a new one goes in: whatever's selected, as Roblox Studio's Insert Object does.
    pub fn instance_holder(&self) -> Option<Holder> {
        let scene = &self.scene;
        match self.selection {
            Selection::Part(part) => Some(Holder::Part(part)),
            Selection::Bone(bone) => {
                let bone = instances::owner(scene, bone).unwrap_or(bone);
                let b = &scene.bones[bone];
                match b.kind {
                    BoneKind::Instance(Kind::Attachment) => Some(Holder::Bone(bone)),
                    BoneKind::Instance(_) => instances::holder(scene, bone),
                    BoneKind::Shape => b.part.map(Holder::Part),
                    BoneKind::Skinned => Some(Holder::Bone(bone)),
                    _ => scene.rigs[b.rig].parts.iter().copied().find(|p| scene.parts[*p].drive == Drive::Bone(bone) && !scene.part_is_removed(*p)).map(Holder::Part),
                }
            }
            _ => None,
        }
    }

    pub fn add_instance(&mut self, kind: Kind, folder: Option<FolderId>, into: Option<Holder>) {
        // An Attachment can't be in another, so it goes beside it.
        let into = match into {
            Some(Holder::Bone(b)) if kind == Kind::Attachment && instances::kind_of(&self.scene, b).is_some() => instances::holder(&self.scene, b),
            into => into,
        };
        let spot = self.instance_spot();
        let mut ends: Vec<BoneId> = if kind.has_ends() { self.selected_bones().into_iter().filter(|b| instances::kind_of(&self.scene, *b) == Some(Kind::Attachment)).collect() } else { Vec::new() };
        let mut bone = 0;
        self.edit_rig(&format!("Add {}", kind.label().to_lowercase()), |scene, _| {
            let mut object = Object::new(kind);
            let mut into = into;
            if kind.has_ends() {
                if ends.len() < 2 {
                    let beside = match into {
                        Some(Holder::Bone(b)) if instances::kind_of(scene, b).is_some() => instances::holder(scene, b),
                        into => into,
                    };
                    // Between two new ones: side by side for a Beam. For a Trail, at the two ends
                    // of the part, or one above the other, so it's left by all of a sword or an arm.
                    let apart = match beside {
                        _ if kind == Kind::Beam => Vec3::X * 2.0,
                        Some(Holder::Part(part)) => instances::longest_way(scene.parts[part].size) * 0.5,
                        _ => Vec3::Y * 0.5,
                    };
                    ends = [-1.0, 1.0]
                        .map(|side| {
                            let name = instances::new_name(scene, Kind::Attachment);
                            let at = if beside.is_some() { Xf::IDENTITY } else { spot };
                            let made = instances::add(scene, Kind::Attachment, beside, &name, Object::new(Kind::Attachment), Xf::new(at.rot, at.pos + apart * side));
                            let rig = scene.bones[made].rig;
                            if beside.is_none() {
                                scene.rigs[rig].folder = folder;
                            }
                            made
                        })
                        .to_vec();
                }
                object.ends = [Some(ends[0]), Some(ends[1])];
                into = Some(Holder::Bone(ends[0]));
            }
            let name = instances::new_name(scene, kind);
            bone = instances::add(scene, kind, into, &name, object, if into.is_some() { Xf::IDENTITY } else { spot });
            if into.is_none() {
                let rig = scene.bones[bone].rig;
                scene.rigs[rig].folder = folder;
            }
        });
        if let Some(folder) = folder {
            self.collapsed.remove(&RowKey::Folder(folder));
        }
        self.select(Selection::Bone(bone));
        self.scroll_to_selection = true;
    }

    /// Chest height beside what's there.
    fn instance_spot(&self) -> Xf {
        let spot = self.spawn_spot(Vec3::ONE);
        Xf::new(spot.rot, spot.pos + Vec3::Y * 2.5)
    }

    /// An edit to when effects play, as one undo step.
    pub fn edit_effects(&mut self, label: &str, edit: impl FnOnce(&mut Scene, &mut Animation)) {
        self.edit_rig(label, edit);
    }

    /// What selecting a light or an effect lets a key be put on. A light's settings are all keyed
    /// together, and an effect's key is whether it's playing.
    pub fn instance_keys(&self, bone: BoneId) -> Vec<BoneId> {
        let Some(kind) = instances::kind_of(&self.scene, bone) else {
            return Vec::new();
        };
        let own = (!instances::is_fixed(&self.scene, bone)).then_some(bone);
        let settings = instances::controls(&self.scene, bone).filter(|(_, p)| kind.is_light() || *p == Prop::Enabled).map(|(c, _)| c);
        own.into_iter().chain(settings).collect()
    }
}

/// Where each one's icon is drawn, and so where a click lands on it. Several in one part stand
/// in a row, and what's in an Attachment only shows while it's selected.
pub fn placed_icons(app: &KayeApp, rect: Rect) -> Vec<(BoneId, Kind, Pos2)> {
    let scene = &app.scene;
    let mut out = Vec::new();
    let mut beside: HashMap<Holder, usize> = HashMap::new();
    let to_screen = app.camera.projector(rect);
    for (id, bone) in scene.bones.iter().enumerate() {
        let BoneKind::Instance(kind) = bone.kind else { continue };
        if !instances::shows(scene, id) {
            continue;
        }
        let fixed = instances::is_fixed(scene, id);
        let selected = app.is_bone_selected(id);
        let holder = instances::holder(scene, id).filter(|_| fixed);
        let in_attachment = matches!(holder, Some(Holder::Bone(_)));
        if !selected && (!app.view.show_bones || in_attachment) {
            continue;
        }
        let Some(at) = to_screen(bone.frame.pos) else { continue };
        let along = holder.map_or(0.0, |h| {
            let count = beside.entry(h).or_default();
            *count += 1;
            *count as f32 * 18.0
        });
        out.push((id, kind, at + vec2(along, 0.0)));
    }
    out
}

pub fn pick(app: &KayeApp, rect: Rect, mouse: Pos2) -> Option<BoneId> {
    let near = placed_icons(app, rect).into_iter().map(|(id, _, at)| (id, at.distance(mouse))).filter(|(_, d)| *d < REACH);
    near.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(id, _)| id)
}

/// Icons over the view, and how far a selected light reaches.
pub fn paint(app: &KayeApp, painter: &egui::Painter, rect: Rect) {
    for (id, kind, at) in placed_icons(app, rect) {
        let selected = app.is_bone_selected(id);
        let color = if app.selection == Selection::Bone(id) {
            theme::accent()
        } else if selected || app.hover == Selection::Bone(id) {
            theme::accent_soft()
        } else {
            tint(kind)
        };
        if selected && kind.is_light() {
            paint_reach(app, painter, rect, id, kind, color.gamma_multiply(0.7));
        }
        // On a dark disc, so it reads on any part.
        painter.circle_filled(at, ICON_SIZE * 0.72, Color32::from_black_alpha(120));
        icons::paint(painter, Rect::from_center_size(at, Vec2::splat(ICON_SIZE)), icon(kind), color);
    }
    paint_ends(app, painter, rect);
}

/// A dashed line between the two Attachments of a selected Beam or Trail.
fn paint_ends(app: &KayeApp, painter: &egui::Painter, rect: Rect) {
    let Some(bone) = app.selected_bone() else { return };
    let Some([Some(a), Some(b)]) = app.scene.bones[bone].object.as_ref().map(|o| o.ends) else {
        return;
    };
    let to_screen = app.camera.projector(rect);
    if let (Some(a), Some(b)) = (to_screen(app.scene.bones[a].frame.pos), to_screen(app.scene.bones[b].frame.pos)) {
        painter.extend(Shape::dashed_line(&[a, b], Stroke::new(1.0, theme::accent_soft()), 5.0, 4.0));
    }
}

fn paint_reach(app: &KayeApp, painter: &egui::Painter, rect: Rect, id: BoneId, kind: Kind, color: Color32) {
    let scene = &app.scene;
    let to_screen = app.camera.projector(rect);
    let range = instances::number(scene, id, Prop::Range).x;
    let frame = scene.bones[id].frame;
    let stroke = Stroke::new(1.0, color);
    let ring = |center: Vec3, x: Vec3, y: Vec3| {
        let points = (0..=48).map(|i| {
            let (sin, cos) = (i as f32 / 48.0 * std::f32::consts::TAU).sin_cos();
            to_screen(center + x * cos + y * sin)
        });
        // Broken where it goes behind the view.
        let points: Vec<Option<Pos2>> = points.collect();
        for pair in points.windows(2) {
            if let [Some(a), Some(b)] = pair {
                painter.line_segment([*a, *b], stroke);
            }
        }
    };
    let line = |a: Vec3, b: Vec3| {
        if let (Some(a), Some(b)) = (to_screen(a), to_screen(b)) {
            painter.line_segment([a, b], stroke);
        }
    };
    let turn = |v: Vec3| frame.rot * v;
    if kind == Kind::PointLight {
        ring(frame.pos, turn(Vec3::X) * range, turn(Vec3::Y) * range);
        ring(frame.pos, turn(Vec3::X) * range, turn(Vec3::Z) * range);
        ring(frame.pos, turn(Vec3::Z) * range, turn(Vec3::Y) * range);
        return;
    }
    let face = scene.bones[id].object.as_ref().map_or_else(Default::default, |o| o.face);
    let (out, right, down) = face.axes();
    let (out, right, down) = (turn(out), turn(right), turn(down));
    let half = (instances::number(scene, id, Prop::Angle).x * 0.5).to_radians().min(1.5);
    let size = instances::part_size(scene, id).unwrap_or(Vec3::ZERO) * 0.5;
    let surface = |along: Vec3| (frame.rot.inverse() * along).abs().dot(size);
    if kind == Kind::SurfaceLight {
        let start = frame.pos + out * surface(out);
        let corners = [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)];
        let near = corners.map(|(x, y)| start + right * surface(right) * x + down * surface(down) * y);
        let spread = range * half.sin();
        let far = corners.map(|(x, y)| start + right * (surface(right) + spread) * x + down * (surface(down) + spread) * y + out * range * half.cos());
        for i in 0..4 {
            line(near[i], near[(i + 1) % 4]);
            line(far[i], far[(i + 1) % 4]);
            line(near[i], far[i]);
        }
        return;
    }
    let (wide, deep) = (range * half.sin(), range * half.cos());
    ring(frame.pos + out * deep, right * wide, down * wide);
    for (x, y) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
        line(frame.pos, frame.pos + out * deep + (right * x + down * y) * wide);
    }
}

pub fn menu(app: &mut KayeApp, ui: &mut Ui) {
    let Some(into) = app.instance_holder() else {
        return;
    };
    chrome::menu(ui, "Insert Object", |ui| new_items(app, ui, None, Some(into)));
    ui.separator();
}
