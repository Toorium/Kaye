//! The column down the right side: the Workspace on top, which lists everything in the scene,
//! and Properties and Modifiers under it, laid out like Roblox Studio.

mod objects;

use egui::{Align2, CentralPanel, DragValue, Frame, Label, Margin, Panel, Rect, RichText, ScrollArea, Sense, Slider, SliderClamping, Stroke, TextEdit, Ui, Vec2, collapsing_header::CollapsingState, vec2};
use glam::{EulerRot, Quat, Vec3};

use super::chrome::{self, icon_button};
use super::icons::{self, Icon};
use super::{KayeApp, Named, PropsTab, RowKey, Selection, theme};
use crate::animation::{CHANNEL_NAMES, VALUE_CHANNEL, angles_near};
use crate::camera_effects::{self, CameraEffect};
use crate::lighting::{self, Holds};
use crate::export::Item;
use crate::math::Xf;
use crate::modifiers::{self, Collides, CopyBone, Ik, IkEnd, Limit, LookAt, Modifier, ModifierKind, Ragdoll, Shake, Spring, Unparent};
use crate::movers::{self, Does, Mover};
use crate::onion::{self, OnionMode};
use crate::props::{self, Fades, Prop};
use crate::scene::{BoneId, BoneKind, BoneLink, Drive, FolderId, MAX_FOV, PartId, PartShape, RigId, RigKind};
use crate::settings::{Action, Shading};
use crate::templates::Template;

pub(super) const ROW_HEIGHT: f32 = 21.0;
const INDENT: f32 = 13.0;
/// The space on both sides of everything in Properties.
const MARGIN: f32 = 12.0;
/// One line of Properties: a label ending at `LABEL_END`, a field from `FIELD_START`, and room
/// at the right for the diamond of a value that can have keys.
const FIELD_HEIGHT: f32 = 20.0;
const LABEL_END: f32 = 86.0;
const FIELD_START: f32 = 96.0;
const KEY_WIDTH: f32 = 28.0;

pub fn panel(app: &mut KayeApp, ui: &mut Ui) {
    Panel::right("side")
        .default_size(304.0)
        .size_range(220.0..=520.0)
        // The two sections sit on one fill, since filling each would double up on
        // transparency when an image is behind the UI.
        .frame(Frame::new().fill(theme::panel()))
        .show(ui, |ui| {
            // A share of the column, so a short window or a big interface scale still
            // leaves room for Properties.
            let height = (ui.available_height() * 0.34).max(110.0);
            let rigging = app.mode == super::rig_mode::Mode::Rigging;
            Panel::top("workspace")
                .resizable(true)
                .default_size(height)
                .size_range(110.0..=640.0)
                .frame(Frame::new())
                .show(ui, |ui| if rigging { super::rig_mode::workspace(app, ui) } else { outliner(app, ui) });
            CentralPanel::default().frame(Frame::new()).show(ui, |ui| if rigging { super::rig_mode::properties(app, ui) } else { properties(app, ui) });
        });
}

#[derive(Clone, Copy)]
enum RowKind {
    Folder(FolderId),
    Rig(RigId),
    Bone(BoneId),
    /// Lighting, which is always listed. It has a control once it's been opened.
    Lighting(Option<BoneId>),
    PartsFolder,
    Part(PartId),
    /// A camera's root, which stands where it does in Roblox. It's the camera rig's
    /// placement, so moving it takes the whole camera move along.
    Root(RigId),
    /// A rig's onion skin, listed first under it.
    Onion(RigId),
}

struct Row {
    depth: usize,
    kind: RowKind,
    key: Option<RowKey>,
    expandable: bool,
    /// The rig the row belongs to, which says where something dropped on it goes.
    rig: Option<RigId>,
}

/// What's being dragged around the Workspace: the row picked up, or everything selected
/// when that row was part of it. A camera or shape is the only thing in its rig.
#[derive(Clone, Debug, PartialEq)]
pub struct Dragged(pub Vec<Item>);

/// Where letting go would put what's being dragged.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Drop {
    /// Into this folder, or the top of the Workspace.
    Into(Option<FolderId>),
    /// A camera or shape following this bone around, as its Follow setting does.
    Follow(BoneId),
}

fn flatten(app: &KayeApp) -> Vec<Row> {
    let mut rows = Vec::new();
    let scene = &app.scene;
    let filter = app.outliner_filter.trim().to_lowercase();
    if !filter.is_empty() {
        for (id, f) in scene.folders.iter().enumerate() {
            if scene.folder_is_live(id) && f.name.to_lowercase().contains(&filter) {
                rows.push(Row { depth: 0, kind: RowKind::Folder(id), key: None, expandable: false, rig: None });
            }
        }
        if "lighting".contains(&filter) || lighting::LightSetting::ALL.iter().any(|s| s.label().to_lowercase().contains(&filter)) {
            rows.push(lighting_row(app));
        }
        for (id, b) in scene.bones.iter().enumerate() {
            let own_row = crate::instances::owner(scene, id).is_none();
            if !b.removed && own_row && !b.kind.is_lighting() && b.name.to_lowercase().contains(&filter) {
                rows.push(Row { depth: 0, kind: RowKind::Bone(id), key: None, expandable: false, rig: Some(b.rig) });
            }
        }
        for (id, p) in scene.parts.iter().enumerate() {
            // A spawned shape is listed by its bone, as a camera is.
            if scene.rigs[p.rig].kind != RigKind::Shape && !scene.part_is_removed(id) && p.name.to_lowercase().contains(&filter) {
                rows.push(Row { depth: 0, kind: RowKind::Part(id), key: None, expandable: false, rig: Some(p.rig) });
            }
        }
        return rows;
    }
    // What each folder holds, sorted out in one pass so the list costs the same however
    // deep the folders go. Slot 0 is the top of the Workspace, and folder `f` is slot `f + 1`.
    let slot = |folder: Option<FolderId>| folder.map_or(0, |f| f + 1);
    let mut folders = vec![Vec::new(); scene.folders.len() + 1];
    let mut rigs = vec![Vec::new(); scene.folders.len() + 1];
    for (id, folder) in scene.folders.iter().enumerate() {
        if scene.folder_is_live(id) {
            folders[slot(folder.parent)].push(id);
        }
    }
    for id in 0..scene.rigs.len() {
        if !scene.rigs[id].removed {
            rigs[slot(scene.rig_folder(id))].push(id);
        }
    }
    rows.push(lighting_row(app));
    push_contents(app, 0, 0, &folders, &rigs, &mut rows);
    rows
}

fn lighting_row(app: &KayeApp) -> Row {
    Row { depth: 0, kind: RowKind::Lighting(lighting::object(&app.scene)), key: None, expandable: false, rig: None }
}

/// A folder's own folders first, then everything else in it, as Roblox Studio lists them.
fn push_contents(app: &KayeApp, slot: usize, depth: usize, folders: &[Vec<FolderId>], rigs: &[Vec<RigId>], rows: &mut Vec<Row>) {
    for &folder in &folders[slot] {
        let (key, inside) = (RowKey::Folder(folder), folder + 1);
        let expandable = !folders[inside].is_empty() || !rigs[inside].is_empty();
        rows.push(Row { depth, kind: RowKind::Folder(folder), key: Some(key), expandable, rig: None });
        if !app.collapsed.contains(&key) {
            push_contents(app, inside, depth + 1, folders, rigs, rows);
        }
    }
    for &rig in &rigs[slot] {
        push_rig(app, rig, depth, rows);
    }
}

fn push_rig(app: &KayeApp, rig_id: RigId, depth: usize, rows: &mut Vec<Row>) {
    let rig = &app.scene.rigs[rig_id];
    if rig.kind == RigKind::Lighting {
        return;
    }
    let onion = rig.onion.is_some();
    // A camera or shape is one thing, not a rig with a bone in it.
    if rig.kind.is_single() {
        if let Some(&object) = rig.bones.first().filter(|b| !app.scene.bones[**b].removed) {
            let has_root = rig.kind == RigKind::Camera;
            let inside: Vec<BoneId> = rig.bones.iter().copied().skip(1).filter(|b| is_listed(app, *b) && instance_parent(app, *b) == Some(object)).collect();
            // What its Look At and its path have to move.
            let controls: Vec<BoneId> = rig.bones.iter().copied().filter(|b| app.scene.bones[*b].kind.is_control() && !app.scene.bones[*b].kind.is_hidden() && !app.scene.bones[*b].removed).collect();
            let key = (has_root || onion || !controls.is_empty() || !inside.is_empty()).then_some(RowKey::Bone(object));
            rows.push(Row { depth, kind: RowKind::Bone(object), key, expandable: key.is_some(), rig: Some(rig_id) });
            if key.is_some_and(|key| !app.collapsed.contains(&key)) {
                if onion {
                    rows.push(Row { depth: depth + 1, kind: RowKind::Onion(rig_id), key: None, expandable: false, rig: Some(rig_id) });
                }
                if has_root {
                    rows.push(Row { depth: depth + 1, kind: RowKind::Root(rig_id), key: None, expandable: false, rig: Some(rig_id) });
                }
                rows.extend(controls.into_iter().map(|b| Row { depth: depth + 1, kind: RowKind::Bone(b), key: None, expandable: false, rig: Some(rig_id) }));
                let held = held_in(app, rig_id);
                inside.into_iter().for_each(|b| push_instance(app, b, depth + 1, rig_id, &held, rows));
            }
        }
        return;
    }
    let rig_key = RowKey::Rig(rig_id);
    rows.push(Row { depth, kind: RowKind::Rig(rig_id), key: Some(rig_key), expandable: true, rig: Some(rig_id) });
    if app.collapsed.contains(&rig_key) {
        return;
    }
    if onion {
        rows.push(Row { depth: depth + 1, kind: RowKind::Onion(rig_id), key: None, expandable: false, rig: Some(rig_id) });
    }
    let held = held_in(app, rig_id);
    for &b in &rig.bones {
        // A Shake's control is only for its keys, and what shakes says so on its own row.
        let bone = &app.scene.bones[b];
        if bone.parent.is_none() && !bone.removed && !bone.kind.is_hidden() && !matches!(bone.kind, BoneKind::Instance(_)) {
            push_bone(app, b, depth + 1, rig_id, &held, rows);
        }
    }
    held.get(&None).into_iter().flatten().for_each(|b| push_instance(app, *b, depth + 1, rig_id, &held, rows));
    // Collapsed by default: the bones are what people are here for.
    let parts_key = RowKey::Parts(rig_id);
    rows.push(Row { depth: depth + 1, kind: RowKind::PartsFolder, key: Some(parts_key), expandable: true, rig: Some(rig_id) });
    if app.collapsed.contains(&parts_key) {
        for &p in rig.parts.iter().filter(|p| !app.scene.part_is_removed(**p)) {
            rows.push(Row { depth: depth + 2, kind: RowKind::Part(p), key: None, expandable: false, rig: Some(rig_id) });
        }
    }
}

fn is_listed(app: &KayeApp, bone: BoneId) -> bool {
    matches!(app.scene.bones[bone].kind, BoneKind::Instance(_)) && !app.scene.bones[bone].removed
}

/// The row a light, an effect or an Attachment is listed under: what it's in, or the bone that
/// moves the part it's in.
fn instance_parent(app: &KayeApp, bone: BoneId) -> Option<BoneId> {
    match crate::instances::holder(&app.scene, bone)? {
        crate::instances::Holder::Bone(b) => Some(b),
        crate::instances::Holder::Part(p) => app.scene.part_owner(p),
    }
}

type HeldIn = std::collections::HashMap<Option<BoneId>, Vec<BoneId>>;

fn held_in(app: &KayeApp, rig: RigId) -> HeldIn {
    let mut held = HeldIn::new();
    for &b in app.scene.rigs[rig].bones.iter().filter(|b| is_listed(app, **b)) {
        held.entry(instance_parent(app, b)).or_default().push(b);
    }
    held
}

fn push_instance(app: &KayeApp, bone: BoneId, depth: usize, rig: RigId, held: &HeldIn, rows: &mut Vec<Row>) {
    let inside = held.get(&Some(bone));
    let key = inside.map(|_| RowKey::Bone(bone));
    rows.push(Row { depth, kind: RowKind::Bone(bone), key, expandable: key.is_some(), rig: Some(rig) });
    if key.is_some_and(|key| !app.collapsed.contains(&key)) {
        inside.into_iter().flatten().for_each(|b| push_instance(app, *b, depth + 1, rig, held, rows));
    }
}

fn push_bone(app: &KayeApp, bone: BoneId, depth: usize, rig: RigId, held: &HeldIn, rows: &mut Vec<Row>) {
    let key = RowKey::Bone(bone);
    let live = |c: &&BoneId| !app.scene.bones[**c].removed;
    let children = &app.scene.bones[bone].children;
    rows.push(Row { depth, kind: RowKind::Bone(bone), key: Some(key), expandable: children.iter().any(|c| live(&c)) || held.contains_key(&Some(bone)), rig: Some(rig) });
    if !app.collapsed.contains(&key) {
        held.get(&Some(bone)).into_iter().flatten().for_each(|b| push_instance(app, *b, depth + 1, rig, held, rows));
        for &c in children.iter().filter(live) {
            push_bone(app, c, depth + 1, rig, held, rows);
        }
    }
}

fn outliner(app: &mut KayeApp, ui: &mut Ui) {
    chrome::strip_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_height(chrome::STRIP_HEIGHT);
        ui.horizontal_centered(|ui| {
            chrome::strip_title(ui, "Workspace");
            ui.add_space(6.0);
            let search = ui.add(
                TextEdit::singleline(&mut app.outliner_filter)
                    .hint_text("Search")
                    .margin(Margin { left: 26, right: 5, top: 3, bottom: 3 })
                    .desired_width(f32::INFINITY),
            );
            let icon = Rect::from_center_size(search.rect.left_center() + vec2(14.0, 0.0), Vec2::splat(12.0));
            icons::paint(ui.painter(), icon, Icon::Search, theme::text_faint());
        });
    });

    let rows = flatten(app);
    let dragging = egui::DragAndDrop::payload::<Dragged>(ui.ctx()).map(|d| (*d).clone());
    Frame::new().fill(theme::panel_deep()).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        // Only the rows on screen get built. A model can have tens of thousands.
        let empty = ScrollArea::vertical().auto_shrink(false).id_salt("outliner_rows").show_rows(ui, ROW_HEIGHT, rows.len(), |ui, shown| {
            // Under the rows, so a right click or a drop on empty space lands here.
            let visible = ui.clip_rect();
            let empty = ui.interact(visible, ui.make_persistent_id("outliner_empty"), Sense::click());
            if app.scroll_to_selection {
                // The row may be off screen and not built, so its place has to be worked out.
                if let Some(index) = rows.iter().rposition(|row| row_is_selected(app, row)) {
                    let top = ui.max_rect().top() + (index as f32 - shown.start as f32) * ROW_HEIGHT;
                    ui.scroll_to_rect(Rect::from_x_y_ranges(ui.max_rect().x_range(), top..=top + ROW_HEIGHT), None);
                }
            }
            for index in shown {
                outliner_row(app, ui, &rows, index);
            }
            // Holding something near the top or bottom edge scrolls, to reach rows past it.
            if let (Some(_), Some(pointer)) = (&dragging, ui.ctx().pointer_latest_pos()) {
                let edge = ROW_HEIGHT;
                let step = if pointer.y < visible.top() + edge && visible.x_range().contains(pointer.x) {
                    6.0
                } else if pointer.y > visible.bottom() - edge && visible.x_range().contains(pointer.x) {
                    -6.0
                } else {
                    0.0
                };
                if step != 0.0 {
                    ui.scroll_with_delta(vec2(0.0, step));
                    ui.ctx().request_repaint();
                }
            }
            empty
        });
        let empty = empty.inner;
        if let Some(dragged) = empty.dnd_release_payload::<Dragged>() {
            if drop_changes(app, &dragged, Drop::Into(None)) {
                drop_into(app, &dragged, Drop::Into(None));
            }
        }
        empty.context_menu(|ui| {
            chrome::menu_rows(ui);
            new_items(app, ui, None);
        });
    });
    if let (Some(dragged), Some(pointer)) = (&dragging, ui.ctx().pointer_latest_pos()) {
        paint_drag_ghost(app, ui.ctx(), dragged, pointer);
    }
    app.scroll_to_selection = false;
}

fn row_selection(row: &Row) -> Selection {
    match row.kind {
        RowKind::Folder(f) => Selection::Folder(f),
        RowKind::Rig(r) | RowKind::Root(r) => Selection::Rig(r),
        RowKind::Bone(b) => Selection::Bone(b),
        RowKind::Lighting(object) => object.map_or(Selection::None, Selection::Bone),
        RowKind::PartsFolder => Selection::None,
        RowKind::Part(p) => Selection::Part(p),
        RowKind::Onion(r) => Selection::Onion(r),
    }
}

fn row_is_selected(app: &KayeApp, row: &Row) -> bool {
    match row.kind {
        // Any of its settings picked in the timeline counts as well.
        RowKind::Lighting(_) => app.selected_bone().is_some_and(|b| app.scene.bones[b].kind.is_lighting()),
        _ => app.is_selected(row_selection(row)),
    }
}

/// What this row stands for when it's dragged, if it can be moved at all. Bones and parts
/// belong to their rig, so they stay put.
fn item_of(app: &KayeApp, row: &Row) -> Option<Item> {
    match row.kind {
        RowKind::Folder(f) => Some(Item::Folder(f)),
        RowKind::Rig(r) => Some(Item::Rig(r)),
        // What's in an Attachment stays in it.
        RowKind::Bone(b) if is_listed(app, b) && crate::instances::holder(&app.scene, b).is_some() => None,
        RowKind::Bone(b) if app.scene.rigs[app.scene.bones[b].rig].kind.is_single() => Some(Item::Rig(app.scene.bones[b].rig)),
        _ => None,
    }
}

/// What picking up this row drags: everything selected when it's part of the selection, as
/// in Roblox Studio's Explorer, or else just the row.
fn dragged_of(app: &KayeApp, row: &Row) -> Option<Dragged> {
    let item = item_of(app, row)?;
    if !row_is_selected(app, row) {
        return Some(Dragged(vec![item]));
    }
    let mut items = app.selected_items();
    if !items.contains(&item) {
        items.insert(0, item);
    }
    Some(Dragged(items))
}

/// The object a camera or shape's rig holds.
fn single_object(app: &KayeApp, item: Item) -> Option<BoneId> {
    match item {
        Item::Rig(r) if app.scene.rigs[r].kind.is_single() => app.scene.rigs[r].bones.first().copied(),
        _ => None,
    }
}

/// Where letting go over this row would put what's being dragged, if anywhere new. A folder
/// takes it in, a bone takes cameras and shapes to follow it, and anything else means beside
/// that row, in the same folder.
fn drop_target(app: &KayeApp, row: &Row, dragged: &Dragged) -> Option<Drop> {
    let scene = &app.scene;
    let follows = |b: BoneId| dragged.0.iter().all(|item| single_object(app, *item).is_some_and(|object| scene.bones[object].rig != scene.bones[b].rig));
    let target = match row.kind {
        RowKind::Folder(f) => Drop::Into(Some(f)),
        RowKind::Bone(b) if scene.bones[b].kind.is_joint() && follows(b) => Drop::Follow(b),
        _ => Drop::Into(scene.rig_folder(row.rig?)),
    };
    drop_changes(app, dragged, target).then_some(target)
}

/// Whether a drop there would change anything, and could happen at all. A folder can't go
/// inside itself.
fn drop_changes(app: &KayeApp, dragged: &Dragged, target: Drop) -> bool {
    let scene = &app.scene;
    dragged.0.iter().any(|item| match (*item, target) {
        (Item::Rig(r), Drop::Into(folder)) => scene.rig_folder(r) != folder,
        (Item::Folder(f), Drop::Into(into)) => scene.folders[f].parent != into && !into.is_some_and(|i| scene.folder_is_within(i, f)),
        (item, Drop::Follow(bone)) => single_object(app, item).is_some_and(|b| !matches!(scene.bones[b].link, BoneLink::Free { follow: Some(f), .. } if f == bone)),
    })
}

fn drop_into(app: &mut KayeApp, dragged: &Dragged, target: Drop) {
    match target {
        Drop::Into(folder) => app.move_items_to(&dragged.0, folder),
        Drop::Follow(bone) => {
            let objects: Vec<BoneId> = dragged.0.iter().filter_map(|item| single_object(app, *item)).collect();
            app.edit_rig("Change follow", |scene, _| {
                for object in objects {
                    modifiers::set_follow(scene, object, Some(bone));
                }
            });
        }
    }
}

/// The name of what's being dragged, beside the pointer.
fn paint_drag_ghost(app: &KayeApp, ctx: &egui::Context, dragged: &Dragged, at: egui::Pos2) {
    let scene = &app.scene;
    let Some(&first) = dragged.0.first() else {
        return;
    };
    let (icon, tint, mut name) = match first {
        Item::Folder(f) => (Icon::Folder, theme::text_dim(), scene.folders[f].name.clone()),
        Item::Rig(r) => match single_object(app, first) {
            Some(object) => {
                let (icon, tint) = chrome::bone_icon(scene.bones[object].kind);
                (icon, tint, scene.bones[object].name.clone())
            }
            None => (Icon::Rig, theme::rig_icon(), scene.rigs[r].name.clone()),
        },
    };
    if dragged.0.len() > 1 {
        name = format!("{name} and {} more", dragged.0.len() - 1);
    }
    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("workspace_drag")));
    let galley = painter.layout_no_wrap(name, theme::font(), theme::ink());
    let rect = Rect::from_min_size(at + vec2(14.0, 8.0), vec2(galley.size().x + 32.0, ROW_HEIGHT + 2.0));
    painter.rect_filled(rect, 3.0, theme::section());
    painter.rect_stroke(rect, 3.0, Stroke::new(1.0, theme::accent()), egui::StrokeKind::Inside);
    icons::paint(&painter, Rect::from_center_size(rect.left_center() + vec2(13.0, 0.0), Vec2::splat(13.0)), icon, tint);
    painter.galley(rect.left_center() + vec2(25.0, -galley.size().y * 0.5), galley, theme::ink());
}

/// Whether the eye on a row is open: a folder's is while anything in it shows.
fn row_visible(app: &KayeApp, row: &Row) -> Option<bool> {
    let scene = &app.scene;
    match row.kind {
        RowKind::Folder(f) => {
            let rigs = scene.rigs_in_folder(f);
            (!rigs.is_empty()).then(|| rigs.iter().any(|r| scene.rigs[*r].visible))
        }
        RowKind::Rig(r) => Some(scene.rigs[r].visible),
        RowKind::Part(p) => Some(scene.parts[p].visible),
        RowKind::Bone(b) if is_listed(app, b) && crate::instances::holder(scene, b).is_some() => None,
        RowKind::Bone(b) if scene.rigs[scene.bones[b].rig].kind.is_single() => Some(scene.rigs[scene.bones[b].rig].visible),
        RowKind::Onion(r) => scene.rigs[r].onion.map(|o| o.shown),
        _ => None,
    }
}

fn toggle_visible(app: &mut KayeApp, row: &Row, visible: bool) {
    match row.kind {
        RowKind::Folder(f) => {
            for rig in app.scene.rigs_in_folder(f) {
                app.scene.rigs[rig].visible = !visible;
            }
        }
        RowKind::Rig(r) => app.scene.rigs[r].visible = !visible,
        RowKind::Part(p) => app.scene.parts[p].visible = !visible,
        RowKind::Bone(b) => {
            let rig = app.scene.bones[b].rig;
            app.scene.rigs[rig].visible = !visible;
        }
        // Saved with the project, so it's an undo step, unlike a rig's eye.
        RowKind::Onion(r) => {
            let label = if visible { "Hide onion skin" } else { "Show onion skin" };
            app.edit_rig(label, |scene, _| {
                if let Some(onion) = &mut scene.rigs[r].onion {
                    onion.shown = !visible;
                }
            });
        }
        RowKind::PartsFolder | RowKind::Root(_) | RowKind::Lighting(_) => {}
    }
}

fn outliner_row(app: &mut KayeApp, ui: &mut Ui, rows: &[Row], index: usize) {
    let row = &rows[index];
    let draggable = item_of(app, row).is_some();
    let sense = if draggable { Sense::click_and_drag() } else { Sense::click() };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), sense);
    let selection = row_selection(row);
    let (name, trailing, icon, tint) = match row.kind {
        RowKind::Folder(f) => (app.scene.folders[f].name.clone(), None, Icon::Folder, theme::text_dim()),
        RowKind::Rig(r) => {
            let rig = &app.scene.rigs[r];
            (rig.name.clone(), Some(rig.kind.label().to_string()), Icon::Rig, theme::rig_icon())
        }
        RowKind::Bone(b) => {
            let bone = &app.scene.bones[b];
            let (icon, tint) = chrome::bone_icon(app.scene.bones[b].kind);
            // Named in words, so what a bone has on it doesn't rest on color.
            let on_bone: Vec<&str> = app.scene.modifiers.iter().filter(|m| m.bone == b).map(Modifier::short_label).collect();
            (bone.name.clone(), (!on_bone.is_empty()).then(|| on_bone.join(", ")), icon, tint)
        }
        RowKind::Lighting(_) => (lighting::NAME.to_string(), None, Icon::Lighting, theme::lighting_icon()),
        RowKind::PartsFolder => ("Parts".to_string(), None, Icon::Folder, theme::text_dim()),
        RowKind::Part(p) => (app.scene.parts[p].name.clone(), None, Icon::Part, theme::part_icon()),
        RowKind::Root(_) => ("Root".to_string(), None, Icon::Part, theme::part_icon()),
        RowKind::Onion(r) => {
            let mode = app.scene.rigs[r].onion.map(|o| o.mode.label().to_string());
            ("Onion Skin".to_string(), mode, Icon::Onion, theme::onion_icon())
        }
    };
    let is_selected = row_is_selected(app, row);
    let is_active = selection != Selection::None && app.selection == selection;
    let is_hovered = selection != Selection::None && app.hover == selection;

    let indent = 6.0 + row.depth as f32 * INDENT;
    let expander = rect.left_center() + vec2(indent + 6.0, 0.0);
    let expander_rect = Rect::from_center_size(expander, Vec2::splat(11.0));
    let icon_rect = Rect::from_center_size(rect.left_center() + vec2(indent + 24.0, 0.0), Vec2::splat(14.0));
    let eye_rect = Rect::from_center_size(rect.right_center() - vec2(14.0, 0.0), Vec2::splat(14.0));
    let visible = row_visible(app, row);
    let drop = response.dnd_hover_payload::<Dragged>().and_then(|dragged| drop_target(app, row, &dragged));

    let painter = ui.painter();
    if is_active {
        painter.rect_filled(rect, 0.0, theme::active_row());
    } else if is_selected {
        painter.rect_filled(rect, 0.0, theme::selected_row());
    } else if response.hovered() || is_hovered {
        painter.rect_filled(rect, 0.0, theme::header());
    }
    if drop.is_some() {
        painter.rect_stroke(rect.shrink(0.5), 0.0, Stroke::new(1.0, theme::accent()), egui::StrokeKind::Inside);
    }
    // Parts start collapsed, so that folder's stored flag means "open".
    let open = match row.key {
        Some(key @ RowKey::Parts(_)) => app.collapsed.contains(&key),
        Some(key) => !app.collapsed.contains(&key),
        None => false,
    };
    if row.expandable {
        chrome::paint_caret(painter, expander, open, if is_selected { theme::ink() } else { theme::text_dim() });
    }
    icons::paint(painter, icon_rect, icon, tint);
    let text_at = icon_rect.right_center() + vec2(6.0, 0.0);
    let color = if is_selected { theme::ink() } else { theme::text() };
    let renaming = matches!((row.kind, &app.renaming), (RowKind::Folder(f), Some(rename)) if rename.of == Named::Folder(f));
    if !renaming {
        let galley = painter.layout_no_wrap(name, theme::font(), color);
        let text_width = galley.size().x;
        painter.galley(text_at - vec2(0.0, galley.size().y * 0.5), galley, color);
        if let Some(trailing) = trailing {
            painter.text(
                text_at + vec2(text_width + 7.0, 0.0),
                Align2::LEFT_CENTER,
                trailing,
                theme::small_font(),
                if is_selected { theme::ink() } else { theme::text_faint() },
            );
        }
    }
    if let Some(visible) = visible {
        let (icon, color) = if visible { (Icon::Eye, theme::text_dim()) } else { (Icon::EyeOff, theme::text_faint()) };
        icons::paint(painter, eye_rect, icon, color);
    }
    if renaming {
        rename_field(app, ui, Rect::from_min_max(text_at - vec2(3.0, 9.0), egui::pos2(eye_rect.left() - 6.0, text_at.y + 9.0)));
    }

    if response.hovered() {
        app.hover = selection;
        app.outliner_hovering = true;
    }
    if let Some(dragged) = response.drag_started().then(|| dragged_of(app, row)).flatten() {
        if !is_selected {
            app.select(selection);
        }
        super::dragout::prepare(app, &dragged.0);
        egui::DragAndDrop::set_payload(ui.ctx(), dragged);
    }
    if let Some(dragged) = response.dnd_release_payload::<Dragged>() {
        if let Some(target) = drop_target(app, row, &dragged) {
            drop_into(app, &dragged, target);
        }
    }
    if response.secondary_clicked() && selection != Selection::None && !is_selected {
        app.select(selection);
    }
    response.context_menu(|ui| {
        chrome::menu_rows(ui);
        row_menu(app, ui, &row.kind);
    });
    if let (RowKind::Folder(f), true) = (row.kind, response.double_clicked()) {
        app.start_rename(Named::Folder(f));
    } else if response.clicked() {
        let at = response.interact_pointer_pos().unwrap_or(rect.center());
        if let Some(visible) = visible.filter(|_| eye_rect.expand(3.0).contains(at)) {
            toggle_visible(app, row, visible);
        } else if row.expandable && (expander_rect.expand(4.0).contains(at) || matches!(row.kind, RowKind::PartsFolder)) {
            if let Some(key) = row.key {
                if !app.collapsed.remove(&key) {
                    app.collapsed.insert(key);
                }
            }
        } else if matches!(row.kind, RowKind::Lighting(_)) {
            app.open_lighting();
        } else if selection != Selection::None {
            // As in Roblox Studio's Explorer: Ctrl adds or takes out one row, and Shift
            // selects every row from the last one clicked.
            let (ctrl, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
            if shift {
                app.select_run(row_run(app, rows, index), selection, ctrl);
            } else if ctrl {
                app.toggle(selection);
            } else {
                app.select(selection);
            }
        }
    }
}

/// Every row that can be selected, from the last one clicked to this one. With nothing
/// clicked yet, or that row gone from the list, it's just this row.
fn row_run(app: &KayeApp, rows: &[Row], index: usize) -> Vec<Selection> {
    let anchor = app.outliner_anchor.and_then(|anchor| rows.iter().position(|row| row_selection(row) == anchor)).unwrap_or(index);
    let (from, to) = (anchor.min(index), anchor.max(index));
    rows[from..=to].iter().map(row_selection).filter(|s| match s {
        Selection::None | Selection::Part(_) | Selection::Onion(_) => false,
        Selection::Bone(b) => !app.scene.bones[*b].kind.is_lighting(),
        _ => true,
    }).collect()
}

/// Typing a new name in its row. Enter or clicking away keeps it, and Esc doesn't.
pub(super) fn rename_field(app: &mut KayeApp, ui: &mut Ui, rect: Rect) {
    let Some(rename) = app.renaming.as_mut() else {
        return;
    };
    // A child of its own, so the field can't move the rows under it.
    let mut field = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
    let edit = field.add_sized(rect.size(), TextEdit::singleline(&mut rename.text).font(theme::font()).margin(Margin::symmetric(2, 1)));
    if rename.focus {
        rename.focus = false;
        chrome::type_over(ui.ctx(), &edit, &rename.text);
    } else if edit.lost_focus() {
        let cancelled = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if let Some(rename) = app.renaming.take().filter(|_| !cancelled) {
            app.finish_rename(rename);
        }
    }
}

fn row_menu(app: &mut KayeApp, ui: &mut Ui, kind: &RowKind) {
    match kind {
        RowKind::Folder(f) => {
            new_items(app, ui, Some(*f));
            ui.separator();
            paste_item(app, ui, Some(*f), String::new());
            if ui.button("Rename").clicked() {
                app.start_rename(Named::Folder(*f));
                ui.close();
            }
            if ui.button("Frame").clicked() {
                app.frame_selection();
                ui.close();
            }
            delete_row(app, ui);
        }
        RowKind::Lighting(_) => lighting_items(app, ui),
        RowKind::Bone(b) => {
            let rig = app.scene.bones[*b].rig;
            if app.scene.rigs[rig].kind.is_single() {
                new_items(app, ui, app.scene.rig_folder(rig));
                ui.separator();
                copy_items(app, ui, rig);
                ui.separator();
            }
            super::viewport::bone_menu(app, ui);
        }
        RowKind::Rig(r) => {
            new_items(app, ui, app.scene.rig_folder(*r));
            ui.separator();
            copy_items(app, ui, *r);
            ui.separator();
            if ui.button("Insert Keyframes").clicked() {
                app.insert_key();
                ui.close();
            }
            if ui.button("Delete Keyframes on This Frame").clicked() {
                app.delete_keys_at_frame();
                ui.close();
            }
            if ui.button("Clear Pose").clicked() {
                let poses = app.scene.rigs[*r].bones.iter().filter(|b| !matches!(app.scene.bones[**b].kind, BoneKind::Setting(_) | BoneKind::Instance(_))).map(|b| (*b, Xf::IDENTITY)).collect();
                app.apply_poses("Clear rig pose", poses);
                ui.close();
            }
            if crate::onion::can_have(&app.scene, *r) {
                ui.separator();
                super::viewport::onion_items(app, ui);
            }
            if app.scene.rigs[*r].can_sharpen() {
                ui.separator();
                let mut sharp = app.scene.rigs[*r].sharp;
                if ui.checkbox(&mut sharp, "Sharpen").on_hover_text("Square edges on the body, in place of Roblox's beveled ones. Only how it looks in Kaye.").clicked() {
                    app.edit_rig(if sharp { "Sharpen rig" } else { "Undo sharpen" }, |scene, _| scene.rigs[*r].sharp = sharp);
                    ui.close();
                }
            }
            ui.separator();
            if ui.button("Frame").clicked() {
                app.frame_selection();
                ui.close();
            }
            let visible = app.scene.rigs[*r].visible;
            if ui.button(if visible { "Hide" } else { "Show" }).clicked() {
                app.scene.rigs[*r].visible = !visible;
                ui.close();
            }
            chrome::menu(ui, "Replace With", |ui| {
                for template in chrome::templates_for(app, chrome::RigFor::Replacing(*r)) {
                    if ui.button(template.name()).clicked() {
                        app.replace_with_template(*r, template);
                        ui.close();
                    }
                }
                if ui.button("From PC").clicked() {
                    app.open_replace_dialog(ui.ctx(), *r);
                    ui.close();
                }
            });
            delete_row(app, ui);
        }
        RowKind::Part(p) => {
            if ui.button("Frame").clicked() {
                app.frame_selection();
                ui.close();
            }
            let visible = app.scene.parts[*p].visible;
            if ui.button(if visible { "Hide" } else { "Show" }).clicked() {
                app.scene.parts[*p].visible = !visible;
                ui.close();
            }
            delete_row(app, ui);
        }
        RowKind::Root(_) => {
            if ui.add(egui::Button::new("Clear Position").shortcut_text(app.key_text(Action::ClearPosition))).clicked() {
                app.reset_selected(true, false);
                ui.close();
            }
            if ui.add(egui::Button::new("Clear Rotation").shortcut_text(app.key_text(Action::ClearRotation))).clicked() {
                app.reset_selected(false, true);
                ui.close();
            }
            ui.separator();
            if ui.button("Frame").clicked() {
                app.frame_selection();
                ui.close();
            }
        }
        RowKind::Onion(r) => {
            let shown = app.scene.rigs[*r].onion.is_some_and(|o| o.shown);
            if ui.button(if shown { "Hide" } else { "Show" }).clicked() {
                toggle_visible(app, &Row { depth: 0, kind: *kind, key: None, expandable: false, rig: Some(*r) }, shown);
                ui.close();
            }
            if ui.button("Frame").clicked() {
                app.frame_selection();
                ui.close();
            }
            ui.separator();
            if ui.add(egui::Button::new("Delete").shortcut_text(app.key_text(Action::Delete))).clicked() {
                app.delete_selection();
                ui.close();
            }
        }
        RowKind::PartsFolder => {}
    }
}

/// Roblox Studio's Insert Object, cut down to what Kaye has. New things go in `folder`.
fn new_items(app: &mut KayeApp, ui: &mut Ui, folder: Option<FolderId>) {
    if ui.button("New Folder").clicked() {
        app.new_folder(folder);
        ui.close();
    }
    chrome::menu(ui, "Import Rig", |ui| {
        for template in Template::ALL {
            if ui.button(template.name()).clicked() {
                app.add_template_in(template, folder);
                ui.close();
            }
        }
        if ui.button("From PC").clicked() {
            app.open_import_dialog(ui.ctx());
            ui.close();
        }
    });
    chrome::menu(ui, "New Object", |ui| {
        if ui.button("Camera").clicked() {
            app.add_camera_in(folder);
            ui.close();
        }
        ui.separator();
        for shape in PartShape::ALL {
            if ui.button(shape.label()).clicked() {
                app.add_shape_in(shape, folder);
                ui.close();
            }
        }
        ui.separator();
        if ui.button("Baseplate").clicked() {
            app.add_baseplate_in(folder);
            ui.close();
        }
        ui.separator();
        super::objects::new_items(app, ui, folder, None);
    });
}

/// Copy, Paste and Duplicate for a whole rig, camera or shape. On one of several that are
/// picked, they're for all of those.
fn copy_items(app: &mut KayeApp, ui: &mut Ui, rig: RigId) {
    let picked = app.picked_rigs();
    let rigs = if picked.contains(&rig) { picked } else { vec![rig] };
    let single = app.scene.rigs[rig].kind.is_single();
    // Ctrl+C on a camera or shape copies its pose, as on any bone.
    let keys = |action| if single { String::new() } else { app.key_text(action) };
    let (copy_key, paste_key) = (keys(Action::CopyPose), keys(Action::PastePose));
    if ui.add(egui::Button::new("Copy").shortcut_text(copy_key)).clicked() {
        app.copy_rigs(ui.ctx(), &rigs);
        ui.close();
    }
    paste_item(app, ui, app.scene.rig_folder(rig), paste_key);
    if ui.button("Duplicate").clicked() {
        app.duplicate_rigs(&rigs);
        ui.close();
    }
}

fn paste_item(app: &mut KayeApp, ui: &mut Ui, folder: Option<FolderId>, shortcut: String) {
    if ui.add_enabled(app.can_paste_rigs(), egui::Button::new("Paste").shortcut_text(shortcut)).clicked() {
        app.paste_rigs(folder);
        ui.close();
    }
}

fn delete_row(app: &mut KayeApp, ui: &mut Ui) {
    ui.separator();
    if ui.add(egui::Button::new("Delete").shortcut_text(app.key_text(Action::Delete))).clicked() {
        app.delete_selection();
        ui.close();
    }
}

/// Under the Workspace, as Properties sits under Explorer in Roblox Studio.
fn properties(app: &mut KayeApp, ui: &mut Ui) {
    // Cameras and an empty selection have no modifiers, and a blank tab says nothing.
    let shown = if app.modifier_bone().is_some() { app.props_tab } else { PropsTab::Item };
    chrome::strip_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_height(chrome::STRIP_HEIGHT);
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (tab, label) in [(PropsTab::Item, "Properties"), (PropsTab::Modifiers, "Modifiers")] {
                if chrome::editor_tab(ui, label, shown == tab).clicked() {
                    app.props_tab = tab;
                }
            }
        });
    });
    ScrollArea::vertical().auto_shrink(false).id_salt("properties").show(ui, |ui| {
        Frame::new().inner_margin(Margin { top: 8, bottom: 12, ..Margin::ZERO }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 2.0;
            match shown {
                PropsTab::Item => selected_tab(app, ui),
                PropsTab::Modifiers => modifiers_tab(app, ui),
            }
        });
    });
}

fn selected_tab(app: &mut KayeApp, ui: &mut Ui) {
    match app.selection {
        Selection::Bone(b) if app.scene.bones[b].kind.is_lighting() => lighting_properties(app, ui),
        // A setting's row in the timeline shows everything about what it's of.
        Selection::Bone(b) => bone_properties(app, ui, crate::instances::owner(&app.scene, b).unwrap_or(b)),
        Selection::Part(p) => part_properties(app, ui, p),
        Selection::Rig(r) => rig_properties(app, ui, r),
        Selection::Folder(f) => folder_properties(app, ui, f),
        Selection::Onion(r) => onion_properties(app, ui, r),
        Selection::None | Selection::Attachment(_) => scene_properties(app, ui),
    }
}

/// What the row's menu and the button in Properties both have.
fn lighting_items(app: &mut KayeApp, ui: &mut Ui) {
    if ui.button("Copy From a Place File").clicked() {
        app.copy_lighting();
        ui.close();
    }
    if ui.button("Reset Lighting").clicked() {
        app.reset_lighting();
        ui.close();
    }
}

/// Lighting's settings, by the names Studio has for them. Each has a key of its own.
fn lighting_properties(app: &mut KayeApp, ui: &mut Ui) {
    let mut reset = false;
    title_row(ui, lighting::NAME, lighting::NAME, |ui| {
        reset = icon_button(ui, Icon::Reset, true, false, "Reset Lighting").clicked();
    });
    if app.settings.viewport.shading != Shading::Accustomed {
        prop_row(ui, "Shows in", |ui| {
            if wide_button(ui, "Switch to Accustomed").clicked() {
                app.settings.viewport.shading = Shading::Accustomed;
            }
        });
    }
    LABEL_ROOM.set(42.0);
    let controls = lighting::controls(&app.scene);
    for title in ["Time", "Light", "Shadows", "Sky"] {
        section(ui, title, |ui| {
            for (control, setting) in controls.iter().filter(|(_, s)| s.section() == title) {
                match setting.holds() {
                    Holds::Number { min, max, suffix } => number_row(app, ui, *control, 0, setting.label(), min..=max, suffix),
                    Holds::Color => color_row(app, ui, *control, setting.label()),
                    Holds::Switch => tick_row(app, ui, *control, setting.label()),
                }
            }
        });
    }
    prop_row(ui, "", |ui| {
        if wide_button(ui, "Copy From a Place File").clicked() {
            app.copy_lighting();
        }
    });
    LABEL_ROOM.set(0.0);
    if reset {
        app.reset_lighting();
    }
}

/// An onion skin's settings. Each change becomes one undo step once it settles.
fn onion_properties(app: &mut KayeApp, ui: &mut Ui, rig: RigId) {
    let Some(before) = app.scene.rigs[rig].onion else {
        return;
    };
    let mut onion = before;
    let mut delete = false;
    let name = app.scene.rigs[rig].name.clone();
    title_row(ui, "Onion Skin", &name, |ui| {
        delete = icon_button(ui, Icon::Close, true, false, &app.tip(Action::DeleteOnionSkin)).clicked();
    });
    section(ui, "Onion Skin", |ui| {
        prop_row(ui, "Show", |ui| {
            theme::sunken(ui);
            chrome::dropdown("onion_mode").selected_text(onion.mode.label()).width(ui.available_width()).show_ui(ui, |ui| {
                for mode in OnionMode::ALL {
                    ui.selectable_value(&mut onion.mode, mode, mode.label());
                }
            });
        });
        prop_row(ui, "Before", |ui| {
            wide_number(ui, DragValue::new(&mut onion.before).range(0..=onion::MAX_GHOSTS).speed(0.05));
        });
        prop_row(ui, "After", |ui| {
            wide_number(ui, DragValue::new(&mut onion.after).range(0..=onion::MAX_GHOSTS).speed(0.05));
        });
        if onion.mode == OnionMode::Frames {
            prop_row(ui, "Every", |ui| {
                let suffix = if onion.step == 1 { " frame" } else { " frames" };
                wide_number(ui, DragValue::new(&mut onion.step).range(1..=onion::MAX_STEP).speed(0.1).suffix(suffix));
            });
        }
        prop_row(ui, "Opacity", |ui| {
            ui.spacing_mut().slider_width = (ui.available_width() - 50.0).max(30.0);
            theme::sunken(ui);
            ui.add(Slider::new(&mut onion.opacity, 0.05..=1.0).clamping(SliderClamping::Edits).max_decimals(2));
        });
        prop_row(ui, "Before Color", |ui| {
            ui.color_edit_button_srgb(&mut onion.before_color);
        });
        prop_row(ui, "After Color", |ui| {
            ui.color_edit_button_srgb(&mut onion.after_color);
        });
    });
    if delete {
        app.edit_rig("Delete onion skin", |scene, _| scene.rigs[rig].onion = None);
    } else if onion != before {
        app.touch_rig("Change onion skin", |scene| scene.rigs[rig].onion = Some(onion.clamped()));
    }
}

/// With nothing selected, the panel describes the whole scene instead of sitting empty.
fn scene_properties(app: &mut KayeApp, ui: &mut Ui) {
    let s = &app.scene;
    let counts = app.counts();
    section(ui, "Statistics", |ui| {
        let rigs = s.rigs.iter().filter(|r| !r.kind.is_single() && !r.removed).count();
        info(ui, "Rigs", &rigs.to_string());
        info(ui, "Bones", &counts.bones.to_string());
        info(ui, "Parts", &counts.parts.to_string());
        info(ui, "Cameras", &s.cameras().count().to_string());
    });
    let a = &app.animation;
    section(ui, "Animation", |ui| {
        info(ui, "Frames", &format!("{} to {}", a.start, a.end));
        info(ui, "Frame Rate", &format!("{} fps", a.fps));
        info(ui, "Keys", &a.tracks.values().map(|t| t.keys.len()).sum::<usize>().to_string());
    });
}

/// What the panel is showing: its name, what kind of thing it is, and any buttons that act on
/// the whole thing.
pub(super) fn title_row(ui: &mut Ui, title: &str, kind: &str, buttons: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_height(chrome::CONTROL_HEIGHT);
        ui.add_space(MARGIN);
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(3.0);
            buttons(ui);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(Label::new(RichText::new(title).font(theme::strong_font(theme::TEXT_SIZE + 0.5)).color(theme::ink())).truncate());
                if kind != title {
                    ui.add(Label::new(RichText::new(kind).small().color(theme::text_dim())).truncate());
                }
            });
        });
    });
    ui.add_space(6.0);
}

/// The line, arrow and title at the top of anything in Properties that opens and closes.
/// `right` is how much of it is left for buttons.
fn section_header(ui: &mut Ui, title: &str, open: bool, right: f32) -> (Rect, bool) {
    // With nothing above it, the first one needs no line to set it apart.
    let first = ui.min_rect().height() < 1.0;
    if !first {
        ui.add_space(4.0);
    }
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    let press = Rect::from_min_max(rect.min, rect.max - vec2(right, 0.0));
    let response = ui.interact(press, ui.make_persistent_id(("section title", title)), Sense::click());
    let painter = ui.painter();
    if !first {
        painter.hline(rect.x_range(), painter.round_to_pixel_center(rect.top()), Stroke::new(1.0, theme::border()));
    }
    let color = if response.hovered() { theme::ink() } else { theme::text() };
    chrome::paint_caret(painter, rect.left_center() + vec2(16.0, 1.0), open, color);
    painter.with_clip_rect(press.intersect(ui.clip_rect())).text(rect.left_center() + vec2(28.0, 1.0), Align2::LEFT_CENTER, title, theme::strong_font(theme::TEXT_SIZE), color);
    (rect, response.clicked())
}

/// A part of Properties under its own title. Ones with the same title share whether they're
/// open, so moving between bones doesn't reset them.
pub(super) fn section(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Ui)) {
    let id = ui.make_persistent_id(("section", title));
    let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, true);
    if section_header(ui, title, state.is_open(), 0.0).1 {
        state.toggle(ui);
    }
    state.show_body_unindented(ui, content);
    state.store(ui.ctx());
}

/// How a value relates to the keys, which the diamond beside it shows.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum KeyMark {
    /// It has a key on this frame.
    Keyed,
    /// It has keys, on other frames.
    Animated,
    /// It has none.
    Still,
}

thread_local! {
    /// How much further along the fields start, where the names are long.
    static LABEL_ROOM: std::cell::Cell<f32> = const { std::cell::Cell::new(0.0) };
}

/// One line of Properties. Returns what `content` did, and whether the diamond was clicked.
fn line<R>(ui: &mut Ui, label: &str, mark: Option<KeyMark>, content: impl FnOnce(&mut Ui) -> R) -> (R, bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), FIELD_HEIGHT), Sense::hover());
    let extra = LABEL_ROOM.get();
    ui.painter().text(rect.left_center() + vec2(LABEL_END + extra, 0.0), Align2::RIGHT_CENTER, label, theme::font(), theme::text_dim());
    let field = Rect::from_min_max(rect.min + vec2(FIELD_START + extra, 0.0), rect.max - vec2(KEY_WIDTH, 0.0));
    let mut inside = ui.new_child(egui::UiBuilder::new().max_rect(field).layout(egui::Layout::left_to_right(egui::Align::Center)));
    inside.spacing_mut().item_spacing.x = 4.0;
    inside.spacing_mut().interact_size.y = FIELD_HEIGHT;
    let done = content(&mut inside);
    let clicked = mark.is_some_and(|mark| {
        let spot = Rect::from_center_size(rect.right_center() - vec2(KEY_WIDTH * 0.5 - 1.0, 0.0), Vec2::splat(FIELD_HEIGHT));
        let response = ui.interact(spot, inside.unique_id().with("key"), Sense::click());
        let (icon, color, tip) = match mark {
            KeyMark::Keyed => (Icon::Key, theme::keyed_field(), "Delete Keyframe"),
            KeyMark::Animated => (Icon::KeyOutline, theme::animated_field(), "Insert Keyframe"),
            KeyMark::Still => (Icon::KeyOutline, theme::text_faint().gamma_multiply(0.75), "Insert Keyframe"),
        };
        icons::paint(ui.painter(), Rect::from_center_size(spot.center(), Vec2::splat(12.0)), icon, if response.hovered() { theme::ink() } else { color });
        chrome::tooltip(response, tip).clicked()
    });
    (done, clicked)
}

/// One label and what it is, for something that can't be changed here.
pub(super) fn info(ui: &mut Ui, label: &str, value: &str) {
    line(ui, label, None, |ui| ui.add(Label::new(value).truncate()));
}

/// A number's text, showing only the digits it needs.
pub(super) fn channel_field(value: &mut f32, speed: f64) -> DragValue<'_> {
    DragValue::new(value).speed(speed).custom_formatter(|value, _| {
        let text = format!("{value:.3}");
        let text = text.trim_end_matches('0').trim_end_matches('.');
        if text == "-0" { "0".to_string() } else { text.to_string() }
    })
}

/// One number with its name beside it, and a diamond when it can have keys. The second and
/// third of a group only need their letter.
pub(super) fn channel_row(ui: &mut Ui, label: &str, field: DragValue<'_>, mark: Option<KeyMark>) -> (egui::Response, bool) {
    let label = match label.rsplit_once(' ') {
        Some((_, axis @ ("Y" | "Z"))) => axis,
        _ => label,
    };
    line(ui, label, mark, |ui| {
        theme::sunken(ui);
        ui.add_sized(ui.available_size(), field)
    })
}

/// The space between the three numbers of a position and the three of a rotation.
pub(super) fn channel_gap(ui: &mut Ui) {
    ui.add_space(6.0);
}

fn bone_properties(app: &mut KayeApp, ui: &mut Ui, id: BoneId) {
    let bone = &app.scene.bones[id];
    let frame = app.whole_frame();
    let control = modifiers::control_of(&app.scene, id);
    let key_channels = app.animation.key_at(control, frame).map(|k| k.channels);
    let animated = app.animation.tracks.get(&control).map_or(0, |t| t.keys.iter().fold(0, |set, k| set | k.channels));
    // A key that only sets some channels only marks those.
    let mark = |channel: usize| {
        Some(if key_channels.is_some_and(|set| set & (1 << channel) != 0) {
            KeyMark::Keyed
        } else if animated & (1 << channel) != 0 {
            KeyMark::Animated
        } else {
            KeyMark::Still
        })
    };
    title_row(ui, &bone.name, bone.kind.label(), |_| {});
    match bone.kind {
        BoneKind::Effect(effect) => return effect_rows(app, ui, id, effect),
        BoneKind::Setting(prop) => return setting_rows(app, ui, id, prop),
        BoneKind::Instance(kind) if crate::instances::is_fixed(&app.scene, id) => return objects::instance_section(app, ui, id, kind),
        kind if kind.is_hidden() => return value_row(app, ui, id, "Influence", 0.0..=1.0, ""),
        _ => {}
    }

    let pose = app.scene.bones[id].pose;
    let mut pos = pose.pos.to_array();
    // The same angles the Graph tab shows. Tiny float noise around zero would
    // otherwise display as "-0.0".
    let mut rot = angles_near(pose.rot, [0.0; 3]).map(|degrees| if degrees.abs() < 0.0005 { 0.0 } else { degrees });
    let rot_before = rot;
    let mut responses = Vec::with_capacity(6);
    let mut toggled = None;
    for i in 0..6 {
        let field = if i < 3 { channel_field(&mut pos[i], 0.01) } else { channel_field(&mut rot[i - 3], 0.5).suffix("\u{b0}") };
        if i == 3 {
            channel_gap(ui);
        }
        let (response, clicked) = channel_row(ui, CHANNEL_NAMES[i], field, mark(i));
        responses.push(response);
        toggled = toggled.or(clicked.then_some(i));
    }
    ui.add_space(6.0);
    if let Some(channel) = toggled {
        app.toggle_channel_key(id, channel);
        return;
    }

    let started = responses.iter().any(|r| r.drag_started() || r.gained_focus());
    let changed = responses.iter().any(|r| r.changed());
    let stopped = responses.iter().any(|r| r.drag_stopped() || r.lost_focus());
    if (started || changed) && app.panel_edit.is_none() {
        app.pause();
        app.panel_edit = Some((id, app.scene.bones[id].pose));
    }
    if changed {
        // Converting back only when rotation really changed stops a position
        // edit from nudging the rotation through Euler rounding.
        let new_rot = if rot == rot_before {
            pose.rot
        } else {
            Quat::from_euler(EulerRot::XYZ, rot[0].to_radians(), rot[1].to_radians(), rot[2].to_radians())
        };
        app.scene.set_bone_pose(id, Xf::new(new_rot, Vec3::from_array(pos)));
    }
    if stopped {
        app.commit_panel_edit();
    }

    match app.scene.bones[id].kind {
        BoneKind::Camera => camera_section(app, ui, id),
        BoneKind::IkTarget => section(ui, "Inverse Kinematics", |ui| value_row(app, ui, id, "Influence", 0.0..=1.0, "")),
        BoneKind::LookTarget => section(ui, "Look At", |ui| value_row(app, ui, id, "Influence", 0.0..=1.0, "")),
        BoneKind::Shape => shape_section(app, ui, id),
        BoneKind::Instance(kind) => objects::instance_section(app, ui, id, kind),
        BoneKind::IkPole | BoneKind::IkTop | BoneKind::Shake | BoneKind::Dial | BoneKind::Effect(_) | BoneKind::Setting(_) => {}
        _ => {
            let bone = &app.scene.bones[id];
            let scene = &app.scene;
            section(ui, "Joint", |ui| match bone.link {
                BoneLink::Joint { part0, part1, .. } => {
                    info(ui, "Part0", &scene.parts[part0].name);
                    info(ui, "Part1", &scene.parts[part1].name);
                }
                BoneLink::Skinned { parent_part, parent_bone, .. } => {
                    let parent = parent_bone
                        .map(|b| scene.bones[b].name.as_str())
                        .or_else(|| parent_part.map(|p| scene.parts[p].name.as_str()))
                        .unwrap_or("-");
                    info(ui, "Parent", parent);
                }
                BoneLink::Free { .. } => {}
            });
            // The limb it moves, which is what anyone clicking an arm means.
            let limb = app.scene.rigs[app.scene.bones[id].rig].parts.iter().copied().find(|p| app.scene.parts[*p].drive == Drive::Bone(id) && !app.scene.part_is_removed(*p));
            if let Some(limb) = limb {
                section(ui, "Part", |ui| fade_row(app, ui, Fades::Part(limb)));
            }
        }
    }
}

/// A label, then its control.
pub(super) fn prop_row(ui: &mut Ui, label: &str, content: impl FnOnce(&mut Ui)) {
    line(ui, label, None, content);
}

/// A button filling the rest of its row.
pub(super) fn wide_button(ui: &mut Ui, text: impl Into<String>) -> egui::Response {
    let width = ui.available_width();
    ui.add(egui::Button::new(text.into()).truncate().min_size(vec2(width, 20.0)))
}

/// A whole number or angle filling the rest of its row.
fn wide_number<'a>(ui: &mut Ui, field: egui::DragValue<'a>) -> egui::Response {
    let width = ui.available_width();
    ui.scope(|ui| {
        theme::sunken(ui);
        ui.add_sized([width, 20.0], field)
    })
    .inner
}

/// An animated number, with the diamond that keys it on this frame.
fn value_row(app: &mut KayeApp, ui: &mut Ui, bone: BoneId, label: &str, range: std::ops::RangeInclusive<f32>, suffix: &str) {
    let mut value = app.scene.bones[bone].value;
    let mark = match app.animation.tracks.get(&bone) {
        _ if app.animation.key_at(bone, app.whole_frame()).is_some() => KeyMark::Keyed,
        Some(_) => KeyMark::Animated,
        None => KeyMark::Still,
    };
    let (changed, toggle) = line(ui, label, Some(mark), |ui| {
        ui.spacing_mut().slider_width = (ui.available_width() - 50.0).max(30.0);
        // The default clamping rounds the existing value every frame and calls that a
        // change, so an animated number would drop a key on every frame scrubbed to.
        let slider = Slider::new(&mut value, range).suffix(suffix).max_decimals(2).clamping(SliderClamping::Edits);
        theme::sunken(ui);
        ui.add(slider).changed()
    });
    if changed {
        app.touch_value(bone, value);
    }
    if toggle {
        app.toggle_key(bone);
    }
}

fn camera_section(app: &mut KayeApp, ui: &mut Ui, id: BoneId) {
    section(ui, "Camera", |ui| {
        value_row(app, ui, id, "Field of View", 1.0..=MAX_FOV, "\u{b0}");
        prop_row(ui, "Frame", |ui| {
            let mut shape = app.camera_view.shape;
            theme::sunken(ui);
            chrome::dropdown("camera_shape").selected_text(shape.label()).width(ui.available_width()).show_ui(ui, |ui| {
                for option in super::FrameShape::ALL {
                    ui.selectable_value(&mut shape, option, option.label());
                }
            });
            app.camera_view.shape = shape;
        });
        prop_row(ui, "", |ui| {
            if wide_button(ui, "Align to View").clicked() {
                app.camera_to_view(id);
            }
        });
        prop_row(ui, "Effects", |ui| {
            let add = egui::Button::new("Add Effect").min_size(vec2(ui.available_width(), 20.0));
            egui::containers::menu::MenuButton::from_button(add).ui(ui, |ui| {
                chrome::menu_rows(ui);
                for effect in CameraEffect::ALL {
                    let free = camera_effects::find(&app.scene, id, effect).is_none();
                    if ui.add_enabled(free, egui::Button::new(effect.label())).clicked() {
                        app.add_camera_effect(id, effect);
                        ui.close();
                    }
                }
            });
        });
    });
    let effects: Vec<(BoneId, CameraEffect)> = camera_effects::effects_of(&app.scene, id).filter(|(_, e)| *e != CameraEffect::Tint).collect();
    for (control, effect) in effects {
        effect_card(app, ui, control, effect);
    }
}

/// One of a camera's effects under its own title, with a button that takes it off.
fn effect_card(app: &mut KayeApp, ui: &mut Ui, control: BoneId, effect: CameraEffect) {
    let id = ui.make_persistent_id(("effect", effect.label()));
    let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, true);
    let (rect, clicked) = section_header(ui, effect.label(), state.is_open(), 26.0);
    if clicked {
        state.toggle(ui);
    }
    let mut buttons = ui.new_child(egui::UiBuilder::new().max_rect(rect.with_max_x(rect.right() - 3.0)).layout(egui::Layout::right_to_left(egui::Align::Center)));
    let remove = icon_button(&mut buttons, Icon::Close, true, false, "Remove").clicked();
    state.show_body_unindented(ui, |ui| ui.push_id(control, |ui| effect_rows(app, ui, control, effect)));
    state.store(ui.ctx());
    if remove {
        app.remove_camera_effect(control);
    }
}

fn effect_rows(app: &mut KayeApp, ui: &mut Ui, control: BoneId, effect: CameraEffect) {
    match effect {
        CameraEffect::Tint => return color_row(app, ui, control, "Tint"),
        // It's one or the other, so a tick says it better than a number.
        CameraEffect::ColorGrading => return tick_row(app, ui, control, "Retro"),
        _ => {}
    }
    for setting in effect.settings() {
        number_row(app, ui, control, setting.channel, setting.name, setting.min..=setting.max, "");
    }
    if effect == CameraEffect::ColorCorrection {
        let tint = camera_effects::camera_of(&app.scene, control).and_then(|camera| camera_effects::find(&app.scene, camera, CameraEffect::Tint));
        if let Some(tint) = tint {
            color_row(app, ui, tint, "Tint");
        }
    }
}

/// Three numbers from 0 to 1 as one color.
fn color_row(app: &mut KayeApp, ui: &mut Ui, control: BoneId, label: &str) {
    let now = app.scene.bones[control].pose.pos;
    let mark = channel_mark(app, control, 0);
    let mut color = now.to_array().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    let (changed, toggle) = line(ui, label, Some(mark), |ui| ui.color_edit_button_srgb(&mut color).changed());
    if changed {
        for (channel, value) in color.into_iter().enumerate() {
            pose_number(app, control, channel, value as f32 / 255.0);
        }
    }
    if toggle {
        app.toggle_key(control);
    }
    settle_number(app, ui, control);
}

/// A number that's 0 or 1, as a tick.
fn tick_row(app: &mut KayeApp, ui: &mut Ui, control: BoneId, label: &str) {
    let mark = channel_mark(app, control, 0);
    let mut on = app.scene.bones[control].pose.pos.x > 0.5;
    let (changed, toggle) = line(ui, label, Some(mark), |ui| ui.checkbox(&mut on, "").changed());
    if changed {
        pose_number(app, control, 0, if on { 1.0 } else { 0.0 });
    }
    if toggle {
        app.toggle_channel_key(control, 0);
    }
    settle_number(app, ui, control);
}

fn channel_mark(app: &KayeApp, bone: BoneId, channel: usize) -> KeyMark {
    if app.animation.key_at(bone, app.whole_frame()).is_some_and(|k| k.sets(channel)) {
        KeyMark::Keyed
    } else if app.animation.tracks.get(&bone).is_some_and(|t| t.keys.iter().any(|k| k.sets(channel))) {
        KeyMark::Animated
    } else {
        KeyMark::Still
    }
}

/// A number a control keeps in its pose, or in its value, as a slider that can be keyed.
fn number_row(app: &mut KayeApp, ui: &mut Ui, control: BoneId, channel: usize, label: &str, range: std::ops::RangeInclusive<f32>, suffix: &str) {
    if channel == VALUE_CHANNEL {
        return value_row(app, ui, control, label, range, suffix);
    }
    let mut value = app.scene.bones[control].pose.pos[channel];
    let mark = channel_mark(app, control, channel);
    let (changed, toggle) = line(ui, label, Some(mark), |ui| {
        ui.spacing_mut().slider_width = (ui.available_width() - 50.0).max(30.0);
        let slider = Slider::new(&mut value, range).suffix(suffix).max_decimals(2).clamping(SliderClamping::Edits);
        theme::sunken(ui);
        ui.add(slider).changed()
    });
    if changed {
        pose_number(app, control, channel, value);
    }
    if toggle {
        app.toggle_channel_key(control, channel);
    }
    settle_number(app, ui, control);
}

fn pose_number(app: &mut KayeApp, control: BoneId, channel: usize, value: f32) {
    if app.panel_edit.is_none_or(|(b, _)| b != control) {
        app.commit_panel_edit();
        app.pause();
        app.panel_edit = Some((control, app.scene.bones[control].pose));
    }
    let mut pose = app.scene.bones[control].pose;
    pose.pos[channel] = value;
    app.scene.set_bone_pose(control, pose);
}

/// Stores what `pose_number` changed, once the mouse is up and nothing's being typed.
fn settle_number(app: &mut KayeApp, ui: &Ui, control: BoneId) {
    let busy = ui.input(|i| i.pointer.any_down()) || ui.memory(|m| m.focused().is_some());
    if !busy && app.panel_edit.is_some_and(|(b, _)| b == control) {
        app.commit_panel_edit();
    }
}

/// How see-through a part or a whole rig is. It only gets a control, and so a place on the
/// timeline, once it's changed or keyed.
fn fade_row(app: &mut KayeApp, ui: &mut Ui, what: Fades) {
    let control = props::fade_of(&app.scene, what);
    let mark = control.map_or(KeyMark::Still, |c| channel_mark(app, c, 0));
    let mut value = props::fade(&app.scene, what);
    let (changed, toggle) = line(ui, Prop::Transparency.label(), Some(mark), |ui| {
        ui.spacing_mut().slider_width = (ui.available_width() - 50.0).max(30.0);
        theme::sunken(ui);
        ui.add(Slider::new(&mut value, 0.0..=1.0).max_decimals(2).clamping(SliderClamping::Edits)).changed()
    });
    if changed || toggle {
        // It starts as things already look, so having one is no change of its own to undo.
        let control = props::add_fade(&mut app.scene, what);
        if changed {
            pose_number(app, control, 0, value);
        }
        if toggle {
            app.toggle_channel_key(control, 0);
        }
    }
    if let Some(control) = control {
        settle_number(app, ui, control);
    }
}

/// One of the settings in `props.rs`, by what it holds.
fn setting_rows(app: &mut KayeApp, ui: &mut Ui, control: BoneId, prop: Prop) {
    objects::setting_rows(app, ui, control, prop);
}

/// What can be changed about a spawned shape.
fn shape_section(app: &mut KayeApp, ui: &mut Ui, id: BoneId) {
    let Some(part) = app.scene.bones[id].part else {
        return;
    };
    section(ui, "Shape", |ui| {
        let mut size = app.scene.parts[part].size.to_array();
        for (i, axis) in ["Size X", "Size Y", "Size Z"].into_iter().enumerate() {
            let field = channel_field(&mut size[i], 0.05).range(0.05..=2048.0);
            if channel_row(ui, axis, field, None).0.changed() {
                app.touch_rig("Change shape", |scene| crate::scale::set_part_size(scene, part, Vec3::from_array(size)));
            }
        }
        channel_gap(ui);
        prop_row(ui, "Color", |ui| {
            let mut color = app.scene.parts[part].color;
            if ui.color_edit_button_rgb(&mut color).changed() {
                app.touch_rig("Change shape", |scene| scene.parts[part].color = color);
            }
        });
        prop_row(ui, "Material", |ui| {
            let mut material = app.scene.parts[part].material;
            theme::sunken(ui);
            chrome::dropdown("shape_material").selected_text(material.label()).width(ui.available_width()).height(320.0).show_ui(ui, |ui| {
                for option in crate::materials::Material::ALL {
                    ui.selectable_value(&mut material, *option, option.label());
                }
            });
            if material != app.scene.parts[part].material {
                app.touch_rig("Change material", |scene| scene.parts[part].material = material);
            }
        });
        fade_row(app, ui, Fades::Part(part));
        prop_row(ui, "Locked", |ui| {
            let mut locked = app.scene.parts[part].locked;
            let tip = "A locked shape can't be clicked in the 3D view, so clicks pass through it. Pick it in the Workspace instead.";
            if ui.checkbox(&mut locked, "").on_hover_text(tip).changed() {
                app.touch_rig("Change shape", |scene| scene.parts[part].locked = locked);
            }
        });
        let BoneLink::Free { follow, .. } = app.scene.bones[id].link else {
            return;
        };
        prop_row(ui, "Follow", |ui| {
            let choices = (0..app.scene.bones.len()).filter(|b| app.scene.bones[*b].kind.is_joint() && !app.scene.bones[*b].removed).collect();
            if let Some(choice) = follow_combo(app, ui, id, follow, choices, "World") {
                app.edit_rig("Change follow", |scene, _| modifiers::set_follow(scene, id, choice));
            }
        });
    });
}

/// `rbxassetid://123` and `http://www.roblox.com/asset/?id=123` both show as `123`.
fn asset_label(asset: Option<&str>) -> &str {
    let Some(asset) = asset else {
        return "-";
    };
    match asset.rsplit(|c: char| !c.is_ascii_digit()).next() {
        Some(id) if !id.is_empty() => id,
        _ => asset,
    }
}

fn part_properties(app: &mut KayeApp, ui: &mut Ui, id: PartId) {
    let part = &app.scene.parts[id];
    title_row(ui, &part.name, &part.class, |_| {});
    let mut size = part.size.to_array();
    section(ui, "Size", |ui| {
        for (i, axis) in ["Size X", "Size Y", "Size Z"].into_iter().enumerate() {
            let field = channel_field(&mut size[i], 0.05).range(crate::scale::SIZES);
            if channel_row(ui, axis, field, None).0.changed() {
                app.touch_rig("Scale part", |scene| crate::scale::set_part_size(scene, id, Vec3::from_array(size)));
            }
        }
    });
    section(ui, "Part", |ui| {
        let part = &app.scene.parts[id];
        info(ui, "Material", part.material.label());
        if !part.decals.is_empty() {
            info(ui, "Decals", &part.decals.len().to_string());
        }
        match part.drive {
            Drive::Root => {}
            Drive::Bone(b) => info(ui, "Bone", &app.scene.bones[b].name),
            Drive::Rigid { parent, .. } => info(ui, "Welded to", &app.scene.parts[parent].name),
        }
        fade_row(app, ui, Fades::Part(id));
    });
    let part = &app.scene.parts[id];
    let missing = part.mesh_asset.as_deref().and_then(crate::rbxmesh::asset_id).is_some_and(|id| app.assets.is_missing_mesh(id));
    section(ui, "Assets", |ui| {
        let mesh = asset_label(part.mesh_asset.as_deref());
        info(ui, "Mesh", &if missing { format!("{mesh} (unavailable)") } else { mesh.to_string() });
        info(ui, "Texture", asset_label(part.texture_asset.as_deref()));
    });
}

fn folder_properties(app: &mut KayeApp, ui: &mut Ui, id: FolderId) {
    let scene = &app.scene;
    let mut rename = false;
    title_row(ui, &scene.folders[id].name, "Folder", |ui| {
        rename = ui.button("Rename").clicked();
    });
    let inside = scene.rigs_in_folder(id);
    let rigs = inside.iter().filter(|r| !scene.rigs[**r].kind.is_single()).count();
    let folders = (0..scene.folders.len()).filter(|f| *f != id && scene.folder_is_live(*f) && scene.folder_is_within(*f, id)).count();
    section(ui, "Folder", |ui| {
        info(ui, "Rigs", &rigs.to_string());
        info(ui, "Objects", &(inside.len() - rigs).to_string());
        info(ui, "Folders", &folders.to_string());
    });
    if rename {
        app.start_rename(Named::Folder(id));
    }
}

fn rig_properties(app: &mut KayeApp, ui: &mut Ui, id: RigId) {
    let bones = app.scene.joints(id);
    let rig = &app.scene.rigs[id];
    if rig.kind == RigKind::Camera {
        title_row(ui, "Root", &rig.name, |_| {});
        placement_section(app, ui, id);
        return;
    }
    if rig.kind.is_single() {
        return;
    }
    let any_posed = bones.iter().any(|b| !app.scene.bones[*b].pose.approx_eq(Xf::IDENTITY));
    let mut clear = false;
    title_row(ui, &rig.name, rig.kind.label(), |ui| {
        clear = icon_button(ui, Icon::Reset, any_posed, false, "Clear Rig Pose").clicked();
    });
    let mut replace = None;
    section(ui, "Rig", |ui| {
        info(ui, "File", &rig.source_file);
        info(ui, "Bones", &bones.len().to_string());
        info(ui, "Parts", &rig.parts.iter().filter(|p| !app.scene.part_is_removed(**p)).count().to_string());
        replace = Some(line(ui, "", None, |ui| ui.add_sized(ui.available_size(), egui::Button::new("Replace"))).0);
    });
    if let Some(button) = replace {
        chrome::import_rig_popup(app, &button, chrome::RigFor::Replacing(id));
    }
    if clear {
        let poses = bones.into_iter().map(|b| (b, Xf::IDENTITY)).collect();
        app.apply_poses("Clear rig pose", poses);
    }
    placement_section(app, ui, id);
    section(ui, "Scale", |ui| {
        let was = app.scene.rigs[id].scale;
        let mut scale = was;
        let field = channel_field(&mut scale, 0.01).range(crate::scale::LEAST..=crate::scale::MOST);
        if channel_row(ui, "Scale", field, None).0.changed() {
            app.touch_scale(id, scale);
        }
    });
    section(ui, "Appearance", |ui| fade_row(app, ui, Fades::Rig(id)));
}

/// Where the whole rig stands. It's an undo step, and it stays out of the animation.
fn placement_section(app: &mut KayeApp, ui: &mut Ui, id: RigId) {
    section(ui, "Placement", |ui| {
        let placement = app.scene.rigs[id].placement;
        let mut pos = placement.pos.to_array();
        let mut rot = angles_near(placement.rot, [0.0; 3]).map(|degrees| if degrees.abs() < 0.0005 { 0.0 } else { degrees });
        let rot_before = rot;
        let mut changed = false;
        for i in 0..3 {
            changed |= channel_row(ui, CHANNEL_NAMES[i], channel_field(&mut pos[i], 0.05), None).0.changed();
        }
        channel_gap(ui);
        for i in 0..3 {
            changed |= channel_row(ui, CHANNEL_NAMES[i + 3], channel_field(&mut rot[i], 0.5).suffix("\u{b0}"), None).0.changed();
        }
        if changed {
            let mut moved = Xf::new(placement.rot, Vec3::from_array(pos));
            if rot != rot_before {
                // Turns on the part it stands on, the same as dragging the handles.
                let pivot = app.scene.rig_frame(id).pos;
                moved.rot = Quat::from_euler(EulerRot::XYZ, rot[0].to_radians(), rot[1].to_radians(), rot[2].to_radians());
                moved.pos = pivot + (moved.rot * placement.rot.inverse()) * (moved.pos - pivot);
            }
            app.touch_rig("Move rig", |scene| scene.rigs[id].placement = moved);
        }
    });
}

fn modifiers_tab(app: &mut KayeApp, ui: &mut Ui) {
    let Some(bone) = app.modifier_bone() else {
        return;
    };
    title_row(ui, &app.scene.bones[bone].name.clone(), app.scene.bones[bone].kind.label(), |_| {});
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(MARGIN);
        let add = egui::Button::new("Add Modifier").min_size(vec2(ui.available_width() - MARGIN, chrome::CONTROL_HEIGHT));
        egui::containers::menu::MenuButton::from_button(add).ui(ui, |ui| {
            chrome::menu_rows(ui);
            add_modifier_items(app, ui, bone);
        });
    });
    ui.add_space(6.0);
    // IK shows on every part of the limb it bends.
    let limb_ik = modifiers::ik_moving(&app.scene, bone);
    let mut cards: Vec<usize> = (0..app.scene.modifiers.len()).filter(|i| app.scene.modifiers[*i].bone == bone || limb_ik == Some(*i)).collect();
    // And with one comes any Shake on its controls.
    let controls: Vec<BoneId> = cards.iter().flat_map(|i| modifiers::controls_of(&app.scene.modifiers[*i])).collect();
    cards.extend((0..app.scene.modifiers.len()).filter(|i| controls.contains(&app.scene.modifiers[*i].bone)));
    // Cards are read before any can be removed, so a removal waits until they're done.
    let mut remove = None;
    for index in cards {
        if modifier_card(app, ui, index) {
            remove = Some(index);
        }
    }
    if let Some(index) = remove {
        app.remove_modifier(index);
    }
}

/// The entries of the Add Modifier menu, shared with the bone's right-click menu.
pub fn add_modifier_items(app: &mut KayeApp, ui: &mut Ui, bone: BoneId) {
    let add: [(&str, u8, fn(&mut KayeApp, BoneId)); 9] = [
        ("Inverse Kinematics", 0, |app, bone| app.add_ik(&[app.limb_of(bone)])),
        ("Unparent", 1, KayeApp::add_unparent),
        ("Look At", 2, KayeApp::add_look_at),
        ("Copy Bone", 3, KayeApp::add_copy),
        ("Limit Rotation", 4, KayeApp::add_limit),
        ("Inherit Rotation", 5, KayeApp::add_inherit),
        ("Ragdoll", modifiers::RAGDOLL_KIND, KayeApp::add_ragdoll),
        ("Spring", modifiers::SPRING_KIND, KayeApp::add_spring),
        ("Shake", modifiers::SHAKE_KIND, KayeApp::add_shake),
    ];
    let is_joint = app.scene.bones[bone].kind.is_joint();
    for (label, kind, add) in add {
        let shake = kind == modifiers::SHAKE_KIND;
        // Look At, Copy and Limit Rotation do for a camera or a shape as well. The others need a limb.
        if !is_joint && !shake && !matches!(kind, 2..=4) {
            continue;
        }
        // With a control picked, it's that which shakes.
        let bone = if shake { app.shakes_on().unwrap_or(bone) } else { bone };
        let free = if kind == 0 { !app.has_ik(bone) } else { !app.has_modifier(bone, kind) };
        if ui.add_enabled(free, egui::Button::new(label)).clicked() {
            add(app, bone);
            ui.close();
        }
    }
    ui.separator();
    // With a foot under IK these go on its target, which is what moves it.
    let bone = app.shakes_on().unwrap_or(bone);
    for kind in movers::KINDS {
        if !movers::fits(kind, app.scene.bones[bone].kind) {
            continue;
        }
        if ui.add_enabled(!app.has_modifier(bone, kind), egui::Button::new(movers::label(kind))).clicked() {
            app.add_mover(bone, kind);
            ui.close();
        }
    }
}

/// Draws one modifier under its own title. Returns true when its remove button was clicked.
fn modifier_card(app: &mut KayeApp, ui: &mut Ui, index: usize) -> bool {
    let modifier = app.scene.modifiers[index];
    let key = RowKey::Modifier(modifier.bone, modifier.kind.index());
    let open = !app.collapsed.contains(&key);
    let mut remove = false;
    let mut bake = false;
    // More than one of a limb's controls can shake.
    let shaking = &app.scene.bones[modifier.bone];
    let title = if shaking.kind.is_control() { format!("{} ({})", modifier.label(), shaking.name) } else { modifier.label().to_string() };
    let (rect, clicked) = section_header(ui, &title, open, 52.0);
    if clicked && !app.collapsed.remove(&key) {
        app.collapsed.insert(key);
    }
    let mut buttons = ui.new_child(egui::UiBuilder::new().max_rect(rect.with_max_x(rect.right() - 3.0)).layout(egui::Layout::right_to_left(egui::Align::Center)));
    buttons.spacing_mut().item_spacing.x = 1.0;
    remove |= icon_button(&mut buttons, Icon::Close, true, false, "Remove").clicked();
    let (eye, tip) = if modifier.enabled { (Icon::Eye, "Hide Effect") } else { (Icon::EyeOff, "Show Effect") };
    if icon_button(&mut buttons, eye, true, false, tip).clicked() {
        let enabled = !modifier.enabled;
        app.touch_rig("Toggle modifier", |scene| scene.modifiers[index].enabled = enabled);
    }
    if open {
        ui.push_id(index, |ui| {
            ui.add_enabled_ui(modifier.enabled, |ui| match modifier.kind {
                ModifierKind::Ik(ik) => ik_properties(app, ui, index, modifier.bone, ik),
                ModifierKind::Unparent(unparent) => unparent_properties(app, ui, index, modifier.bone, unparent),
                ModifierKind::LookAt(look) => look_at_properties(app, ui, modifier.bone, look),
                ModifierKind::Copy(copy) => copy_properties(app, ui, index, modifier.bone, copy),
                ModifierKind::Limit(limit) => limit_properties(app, ui, index, limit),
                ModifierKind::Inherit(_) => value_row(app, ui, modifier.bone, "Influence", 0.0..=1.0, ""),
                ModifierKind::Ragdoll(ragdoll) => ragdoll_properties(app, ui, index, modifier.bone, ragdoll),
                ModifierKind::Spring(spring) => spring_properties(app, ui, modifier.bone, spring),
                ModifierKind::Shake(shake) => shake_properties(app, ui, modifier.bone, shake),
                ModifierKind::Mover(mover) => mover_properties(app, ui, index, modifier.bone, mover),
            });
            let bakes = !matches!(modifier.kind, ModifierKind::Limit(_) | ModifierKind::Inherit(_));
            if bakes && ui.is_enabled() {
                prop_row(ui, "", |ui| {
                    if wide_button(ui, "Bake to Keys").clicked() {
                        bake = true;
                    }
                });
            }
        });
    }
    if bake {
        app.bake_modifier(index);
    }
    remove
}

/// A row of choices that share the width of a field.
fn choice_row(ui: &mut Ui, label: &str, choices: &[&str], set: usize) -> Option<usize> {
    line(ui, label, None, |ui| chrome::choices(ui, choices, Some(set), Some(ui.available_width()))).0
}

/// A switch between two ways of driving a bone. Returns which one was clicked, when it isn't
/// the one already set.
fn switch_row(ui: &mut Ui, on: bool, labels: [&str; 2]) -> Option<bool> {
    choice_row(ui, "Mode", &labels, usize::from(!on)).map(|picked| picked == 0).filter(|picked| *picked != on)
}

fn with_ik(scene: &mut crate::scene::Scene, index: usize, change: impl FnOnce(&mut Ik)) {
    if let ModifierKind::Ik(ik) = &mut scene.modifiers[index].kind {
        change(ik);
    }
}

fn with_unparent(scene: &mut crate::scene::Scene, index: usize, change: impl FnOnce(&mut Unparent)) {
    if let ModifierKind::Unparent(unparent) = &mut scene.modifiers[index].kind {
        change(unparent);
    }
}

fn with_copy(scene: &mut crate::scene::Scene, index: usize, change: impl FnOnce(&mut CopyBone)) {
    if let ModifierKind::Copy(copy) = &mut scene.modifiers[index].kind {
        change(copy);
    }
}

fn with_ragdoll(scene: &mut crate::scene::Scene, index: usize, change: impl FnOnce(&mut Ragdoll)) {
    if let ModifierKind::Ragdoll(ragdoll) = &mut scene.modifiers[index].kind {
        change(ragdoll);
    }
}

fn with_limit(scene: &mut crate::scene::Scene, index: usize, change: impl FnOnce(&mut Limit)) {
    if let ModifierKind::Limit(limit) = &mut scene.modifiers[index].kind {
        change(limit);
    }
}

/// A drop-down of what something can move with. Returns the choice when one is made.
fn follow_combo(app: &KayeApp, ui: &mut Ui, id: BoneId, current: Option<BoneId>, choices: Vec<BoneId>, nothing: &str) -> Option<Option<BoneId>> {
    let shown = current.map_or(nothing.to_string(), |a| app.scene.bones[a].name.clone());
    let mut picked = None;
    theme::sunken(ui);
    chrome::dropdown(("follow", id)).selected_text(shown).truncate().width(ui.available_width()).show_ui(ui, |ui| {
        if ui.selectable_label(current.is_none(), nothing).clicked() {
            picked = Some(None);
        }
        for choice in choices {
            if ui.selectable_label(current == Some(choice), app.scene.bones[choice].name.as_str()).clicked() {
                picked = Some(Some(choice));
            }
        }
    });
    picked
}

/// What an IK control moves with. Anything the chain itself moves would chase its
/// own tail, so those aren't offered.
fn control_follow_row(app: &mut KayeApp, ui: &mut Ui, control: BoneId, root: BoneId) {
    let BoneLink::Free { follow, .. } = app.scene.bones[control].link else {
        return;
    };
    prop_row(ui, "Follow", |ui| {
        if !app.scene.bones[root].kind.is_joint() {
            let choices = crate::movers::targets_for(&app.scene, root).into_iter().filter(|b| !crate::movers::leads_back(&app.scene, *b, control)).collect();
            if let Some(choice) = follow_combo(app, ui, control, follow, choices, "World") {
                app.edit_rig("Change follow", |scene, _| modifiers::set_follow(scene, control, choice));
            }
            return;
        }
        if let Some(choice) = follow_combo(app, ui, control, follow, anchor_choices(app, root), "World") {
            app.edit_rig("Change follow", |scene, _| modifiers::set_follow(scene, control, choice));
        }
    });
}

/// A button with a control's name on it, which selects it.
fn control_button(app: &mut KayeApp, ui: &mut Ui, control: BoneId) {
    let name = app.scene.bones[control].name.clone();
    if wide_button(ui, name).clicked() {
        app.select(Selection::Bone(control));
        app.scroll_to_selection = true;
    }
}

/// A control IK can do without: a tick that adds or takes it away, its button, and what it
/// moves with.
fn control_row(app: &mut KayeApp, ui: &mut Ui, label: &str, control: Option<BoneId>, root: BoneId, change: impl FnOnce(&mut KayeApp, bool)) {
    prop_row(ui, label, |ui| {
        let mut used = control.is_some();
        if ui.checkbox(&mut used, "").changed() {
            change(app, used);
        }
        if let Some(control) = control {
            control_button(app, ui, control);
        }
    });
    if let Some(control) = control {
        control_follow_row(app, ui, control, root);
    }
}

/// The pole, and the turn that goes with it or stands in for it.
fn pole_rows(app: &mut KayeApp, ui: &mut Ui, index: usize, root: BoneId, ik: Ik) {
    control_row(app, ui, "Pole", ik.pole, root, |app, used| {
        app.edit_rig("Change IK pole", |scene, animation| {
            if used {
                modifiers::add_pole(scene, index);
            } else {
                modifiers::remove_pole(scene, index).into_iter().for_each(|gone| animation.forget_gone(scene, gone));
            }
        });
    });
    prop_row(ui, if ik.pole.is_some() { "Pole Angle" } else { "Twist" }, |ui| {
        let mut twist = ik.twist;
        if wide_number(ui, egui::DragValue::new(&mut twist).range(-180.0..=180.0).speed(0.5).suffix("\u{b0}").max_decimals(1)).changed() {
            app.touch_rig("Change IK", |scene| with_ik(scene, index, |ik| ik.twist = twist));
        }
    });
}

/// How far a one-bone limb leans as its end comes closer.
fn lean_row(app: &mut KayeApp, ui: &mut Ui, index: usize, ik: Ik) {
    prop_row(ui, "Sensitivity", |ui| {
        let mut lean = ik.lean;
        theme::sunken(ui);
        if ui.add(Slider::new(&mut lean, 0.0..=modifiers::MAX_LEAN).clamping(SliderClamping::Edits).fixed_decimals(2)).changed() {
            app.touch_rig("Change IK", |scene| with_ik(scene, index, |ik| ik.lean = lean));
        }
    });
}

fn ik_properties(app: &mut KayeApp, ui: &mut Ui, index: usize, bone: BoneId, ik: Ik) {
    let root = modifiers::chain_of(&app.scene, bone, &ik).first().copied().unwrap_or(bone);
    if let Some(on) = switch_row(ui, modifiers::is_on(&app.scene, index), ["IK", "FK"]) {
        app.switch_ik_at(&[index], on);
    }
    value_row(app, ui, ik.target, "Influence", 0.0..=1.0, "");
    prop_row(ui, "Target", |ui| control_button(app, ui, ik.target));
    control_follow_row(app, ui, ik.target, root);
    control_row(app, ui, "Top", ik.top, root, |app, used| {
        app.edit_rig("Change IK top control", |scene, animation| {
            if used {
                modifiers::add_top(scene, index);
            } else {
                modifiers::remove_top(scene, index).into_iter().for_each(|gone| animation.forget_gone(scene, gone));
            }
        });
    });
    let ends = IkEnd::ALL.map(IkEnd::label);
    let set = IkEnd::ALL.iter().position(|end| *end == ik.end).unwrap_or(0);
    if let Some(end) = choice_row(ui, "End", &ends, set).map(|i| IkEnd::ALL[i]).filter(|end| *end != ik.end) {
        app.touch_rig("Change IK", |scene| {
            modifiers::set_limb(scene, index, ik.chain, end);
            modifiers::snap_target(scene, index);
        });
    }
    prop_row(ui, "Chain", |ui| {
        let longest = modifiers::longest_chain(&app.scene, bone, ik.end);
        let mut chain = ik.chain;
        let unit = if chain == 1 { " bone" } else { " bones" };
        if wide_number(ui, egui::DragValue::new(&mut chain).range(1..=longest).speed(0.05).suffix(unit)).changed() {
            app.touch_rig("Change IK", |scene| modifiers::set_limb(scene, index, chain, ik.end));
        }
    });
    if ik.end == IkEnd::Joint {
        prop_row(ui, "Rotation", |ui| {
            let mut matched = ik.match_rotation;
            if ui.checkbox(&mut matched, "Match Target").changed() {
                app.touch_rig("Change IK", |scene| with_ik(scene, index, |ik| ik.match_rotation = matched));
            }
        });
    }
    // One solid block is always on its target, since its top is what gives way.
    if !ik.is_one_bone() {
        prop_row(ui, "Foot", |ui| {
            let mut planted = ik.stays_planted();
            if ui.checkbox(&mut planted, "Keep Planted").changed() {
                app.edit_rig("Change IK", |scene, _| modifiers::set_planted(scene, index, planted));
            }
        });
    }
    pole_rows(app, ui, index, root, ik);
    if !ik.is_one_bone() && ik.chain > 1 {
        prop_row(ui, "Bend Limit", |ui| {
            let mut limited = ik.limit.is_some();
            if ui.checkbox(&mut limited, "").changed() {
                app.touch_rig("Change IK", |scene| with_ik(scene, index, |ik| ik.limit = limited.then_some(150.0)));
            }
            if let Some(mut limit) = ik.limit {
                if wide_number(ui, egui::DragValue::new(&mut limit).range(10.0..=180.0).speed(0.5).suffix("\u{b0}").max_decimals(1)).changed() {
                    app.touch_rig("Change IK", |scene| with_ik(scene, index, |ik| ik.limit = Some(limit)));
                }
            }
        });
    }
    if ik.is_one_bone() {
        lean_row(app, ui, index, ik);
    }
    prop_row(ui, "", |ui| {
        if wide_button(ui, "Snap Target to Bone").clicked() {
            let pose_before = app.scene.bones[ik.target].pose;
            modifiers::snap_target(&mut app.scene, index);
            let after = app.scene.bones[ik.target].pose;
            app.scene.bones[ik.target].pose = pose_before;
            app.apply_poses("Snap IK target", vec![(ik.target, after)]);
        }
    });
}

/// The list of what a Ragdoll lands on, and the button that adds to it.
fn object_rows(app: &mut KayeApp, ui: &mut Ui, index: usize, bone: BoneId, objects: [Option<RigId>; modifiers::MAX_OBJECTS]) {
    let own_rig = app.scene.bones[bone].rig;
    // Older projects can still have a rig left behind by a deleted shape.
    let is_there = |rig: RigId| !app.scene.rigs[rig].removed && app.scene.rigs[rig].kind != RigKind::Lighting && !(app.scene.rigs[rig].kind.is_single() && app.scene.live_bones(rig).is_empty());
    let others: Vec<RigId> = (0..app.scene.rigs.len()).filter(|r| *r != own_rig && is_there(*r) && !objects.contains(&Some(*r))).collect();
    prop_row(ui, "Objects", |ui| {
        let has_room = objects.iter().any(Option::is_none);
        let add = egui::Button::new("Add Object").min_size(vec2(ui.available_width(), FIELD_HEIGHT));
        ui.add_enabled_ui(has_room && !others.is_empty(), |ui| {
            egui::containers::menu::MenuButton::from_button(add).ui(ui, |ui| {
                chrome::menu_rows(ui);
                for rig in &others {
                    if ui.button(app.scene.rigs[*rig].name.as_str()).clicked() {
                        app.edit_rig("Change objects", |scene, _| modifiers::add_object(scene, index, *rig));
                        ui.close();
                    }
                }
            });
        });
    });
    for object in objects.iter().flatten().copied() {
        prop_row(ui, "", |ui| {
            let (icon, tint) = if app.scene.rigs[object].kind.is_single() { (Icon::Part, theme::part_icon()) } else { (Icon::Rig, theme::rig_icon()) };
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
            icons::paint(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(13.0)), icon, tint);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_button(ui, Icon::Close, true, false, "Remove").clicked() {
                    app.edit_rig("Change objects", |scene, _| modifiers::remove_object(scene, index, object));
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(Label::new(app.scene.rigs[object].name.as_str()).truncate());
                });
            });
        });
    }
}

fn ragdoll_properties(app: &mut KayeApp, ui: &mut Ui, index: usize, bone: BoneId, ragdoll: Ragdoll) {
    type Row = (&'static str, f32, std::ops::RangeInclusive<f32>, &'static str, fn(&mut Ragdoll, f32));
    fn rows(app: &mut KayeApp, ui: &mut Ui, index: usize, rows: &[Row]) {
        for (label, mut value, range, suffix, set) in rows.iter().cloned() {
            prop_row(ui, label, |ui| {
                ui.spacing_mut().slider_width = (ui.available_width() - 50.0).max(30.0);
                theme::sunken(ui);
                let decimals = if *range.end() > 1.0 { 0 } else { 2 };
                if ui.add(Slider::new(&mut value, range).suffix(suffix).clamping(SliderClamping::Edits).max_decimals(decimals)).changed() {
                    app.touch_rig("Change Ragdoll", |scene| with_ragdoll(scene, index, |r| set(r, value)));
                }
            });
        }
    }
    rows(app, ui, index, &[("Gravity", ragdoll.gravity, 0.0..=500.0, "", |r, v| r.gravity = v), ("Stiffness", ragdoll.stiffness, 0.0..=1.0, "", |r, v| r.stiffness = v)]);
    value_row(app, ui, bone, "Influence", 0.0..=1.0, "");
    prop_row(ui, "", |ui| {
        let mut whole = ragdoll.affects_body;
        if ui.checkbox(&mut whole, "Affects Body").changed() {
            app.touch_rig("Change Ragdoll", |scene| with_ragdoll(scene, index, |r| r.affects_body = whole));
        }
    });
    rows(app, ui, index, &[("Push", ragdoll.push, 0.0..=200.0, "", |r, v| r.push = v)]);
    if ragdoll.push > 0.0 {
        rows(app, ui, index, &[("Direction", ragdoll.push_direction, -180.0..=180.0, "\u{b0}", |r, v| r.push_direction = v), ("Lift", ragdoll.push_lift, -90.0..=90.0, "\u{b0}", |r, v| r.push_lift = v)]);
    }
    prop_row(ui, "Collides With", |ui| {
        let mut picked = ragdoll.collides;
        theme::sunken(ui);
        chrome::dropdown(("collides", bone)).selected_text(picked.label()).truncate().width(ui.available_width()).show_ui(ui, |ui| {
            for choice in Collides::ALL {
                ui.selectable_value(&mut picked, choice, choice.label());
            }
        });
        if picked != ragdoll.collides {
            app.edit_rig("Change Ragdoll", |scene, _| with_ragdoll(scene, index, |r| r.collides = picked));
        }
    });
    if ragdoll.collides == Collides::Chosen {
        object_rows(app, ui, index, bone, ragdoll.objects);
    }
}

fn spring_properties(app: &mut KayeApp, ui: &mut Ui, bone: BoneId, spring: Spring) {
    let rows: [(&str, f32, f32, fn(&mut Spring, f32)); 3] = [
        ("Stiffness", spring.stiffness, 1.0, |s, v| s.stiffness = v),
        ("Damping", spring.damping, 1.0, |s, v| s.damping = v),
        ("Gravity", spring.gravity, 500.0, |s, v| s.gravity = v),
    ];
    for (label, mut value, most, set) in rows {
        prop_row(ui, label, |ui| {
            ui.spacing_mut().slider_width = (ui.available_width() - 50.0).max(30.0);
            theme::sunken(ui);
            if ui.add(egui::Slider::new(&mut value, 0.0..=most).clamping(SliderClamping::Edits).max_decimals(2)).changed() {
                app.touch_springs(bone, |spring| set(spring, value));
            }
        });
    }
    value_row(app, ui, bone, "Influence", 0.0..=1.0, "");
}

fn shake_properties(app: &mut KayeApp, ui: &mut Ui, bone: BoneId, shake: Shake) {
    let rows: [(&str, f32, std::ops::RangeInclusive<f32>, &str, fn(&mut Shake, f32)); 4] = [
        ("Move", shake.movement, 0.0..=5.0, "", |s, v| s.movement = v),
        ("Turn", shake.turn, 0.0..=90.0, "\u{b0}", |s, v| s.turn = v),
        ("Speed", shake.speed, 0.1..=30.0, "", |s, v| s.speed = v),
        ("Roughness", shake.roughness, 0.0..=1.0, "", |s, v| s.roughness = v),
    ];
    for (label, mut value, range, suffix, set) in rows {
        prop_row(ui, label, |ui| {
            ui.spacing_mut().slider_width = (ui.available_width() - 50.0).max(30.0);
            theme::sunken(ui);
            let logarithmic = *range.end() > 1.0;
            let slider = Slider::new(&mut value, range).suffix(suffix).clamping(SliderClamping::Edits).max_decimals(2).logarithmic(logarithmic).smallest_positive(0.01);
            if ui.add(slider).changed() {
                app.touch_shakes(bone, |shake| set(shake, value));
            }
        });
    }
    prop_row(ui, "Seed", |ui| {
        let mut seed = shake.seed;
        if wide_number(ui, egui::DragValue::new(&mut seed).range(0..=9999).speed(0.1)).changed() {
            app.touch_rig("Change Shake", |scene| {
                for modifier in scene.modifiers.iter_mut().filter(|m| m.bone == bone) {
                    if let ModifierKind::Shake(shake) = &mut modifier.kind {
                        shake.seed = seed;
                    }
                }
            });
        }
    });
    value_row(app, ui, shake.control, "Influence", 0.0..=1.0, "");
}

/// A drop-down of everything in the scene that something on `bone` can go by.
fn target_combo(app: &KayeApp, ui: &mut Ui, bone: BoneId, current: Option<BoneId>, nothing: &str) -> Option<Option<BoneId>> {
    let scene = &app.scene;
    let name = |b: BoneId| {
        let (it, rig) = (&scene.bones[b], &scene.rigs[scene.bones[b].rig]);
        if it.rig == scene.bones[bone].rig || rig.kind.is_single() { it.name.clone() } else { format!("{}: {}", rig.name, it.name) }
    };
    let mut picked = None;
    theme::sunken(ui);
    chrome::dropdown(("target", bone)).selected_text(current.map_or(nothing.to_string(), name)).truncate().width(ui.available_width()).height(320.0).show_ui(ui, |ui| {
        if ui.selectable_label(current.is_none(), nothing).clicked() {
            picked = Some(None);
        }
        // Worked out only while it's open, since it looks through the whole scene.
        for choice in movers::targets_for(scene, bone) {
            if ui.selectable_label(current == Some(choice), name(choice)).clicked() {
                picked = Some(Some(choice));
            }
        }
    });
    picked
}

/// A slider for one of a modifier's settings that has no keys.
fn slide(ui: &mut Ui, label: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>, suffix: &str) -> bool {
    line(ui, label, None, |ui| {
        ui.spacing_mut().slider_width = (ui.available_width() - 50.0).max(30.0);
        theme::sunken(ui);
        ui.add(Slider::new(value, range).suffix(suffix).clamping(SliderClamping::Edits).max_decimals(2)).changed()
    })
    .0
}

fn mover_properties(app: &mut KayeApp, ui: &mut Ui, index: usize, bone: BoneId, mover: Mover) {
    let kind = mover.does.index();
    if movers::needs_target(kind) || kind == movers::SMART {
        prop_row(ui, if kind == movers::SMART { "Point At" } else { "Target" }, |ui| {
            if let Some(target) = target_combo(app, ui, bone, mover.target, "None") {
                app.edit_rig(&format!("Change {}", movers::label(kind)), |scene, _| movers::set_target(scene, index, target));
            }
        });
    }
    let mut does = mover.does;
    let mut changed = false;
    match &mut does {
        Does::Follow { position, rotation, lag, .. } => {
            let was = (*position, *rotation);
            prop_row(ui, "Follow", |ui| {
                ui.checkbox(position, "Position");
                ui.checkbox(rotation, "Rotation");
            });
            if (*position, *rotation) != was {
                // It's held from where it is now, so changing what it follows moves nothing.
                app.edit_rig("Change Follow", |scene, _| {
                    if let ModifierKind::Mover(mover) = &mut scene.modifiers[index].kind {
                        mover.does = does;
                    }
                    movers::set_target(scene, index, mover.target);
                });
                return;
            }
            changed |= slide(ui, "Lag", lag, 0.0..=1.0, " s");
        }
        Does::Orbit { distance, height, start, speed, face } => {
            changed |= slide(ui, "Distance", distance, 0.0..=50.0, "");
            changed |= slide(ui, "Height", height, -89.0..=89.0, "\u{b0}");
            changed |= slide(ui, "Start", start, -180.0..=180.0, "\u{b0}");
            changed |= slide(ui, "Speed", speed, -360.0..=360.0, "\u{b0}/s");
            prop_row(ui, "", |ui| changed |= ui.checkbox(face, "Face Target").changed());
        }
        Does::DollyZoom { width } => changed |= slide(ui, "Size", width, 0.1..=50.0, ""),
        Does::LimitPosition { axes, min, max } => {
            for (axis, name) in ["Position X", "Position Y", "Position Z"].into_iter().enumerate() {
                prop_row(ui, name, |ui| {
                    changed |= ui.checkbox(&mut axes[axis], "").changed();
                    let width = ((ui.available_width() - 4.0) * 0.5).max(30.0);
                    theme::sunken(ui);
                    ui.add_enabled_ui(axes[axis], |ui| {
                        let (low, high) = (min[axis], max[axis]);
                        changed |= ui.add_sized([width, 20.0], DragValue::new(&mut min[axis]).range(-2048.0..=high).speed(0.02).max_decimals(2)).changed();
                        changed |= ui.add_sized([width, 20.0], DragValue::new(&mut max[axis]).range(low..=2048.0).speed(0.02).max_decimals(2)).changed();
                    });
                });
            }
        }
        Does::LimitDistance { min, max } => {
            if slide(ui, "Nearest", min, 0.0..=50.0, "") {
                *max = max.max(*min);
                changed = true;
            }
            if slide(ui, "Furthest", max, 0.0..=50.0, "") {
                *min = min.min(*max);
                changed = true;
            }
        }
        Does::Floor { gap } => changed |= slide(ui, "Gap", gap, 0.0..=10.0, ""),
        Does::Smart(smart) => {
            changed |= slide(ui, "Stiffness", &mut smart.stiffness, 0.0..=1.0, "");
            changed |= slide(ui, "Damping", &mut smart.damping, 0.0..=1.0, "");
            changed |= slide(ui, "Inertia", &mut smart.inertia, 0.0..=1.0, "");
            changed |= slide(ui, "Gravity", &mut smart.gravity, 0.0..=500.0, "");
            changed |= slide(ui, "Wind", &mut smart.wind, 0.0..=200.0, "");
            if smart.wind > 0.0 {
                changed |= slide(ui, "Direction", &mut smart.wind_direction, -180.0..=180.0, "\u{b0}");
                changed |= slide(ui, "Gusts", &mut smart.gusts, 0.0..=1.0, "");
            }
            if smart.collides {
                changed |= slide(ui, "Thickness", &mut smart.thickness, 0.0..=1.0, "");
            }
            prop_row(ui, "", |ui| changed |= ui.checkbox(&mut smart.collides, "Stay Out of Body").changed());
            prop_row(ui, "", |ui| changed |= ui.checkbox(&mut smart.hold, "Hold This Bone").changed());
        }
        Does::Wave { movement, turn, speed, start } => {
            for (i, name) in ["Move X", "Move Y", "Move Z"].into_iter().enumerate() {
                changed |= channel_row(ui, name, channel_field(&mut movement[i], 0.01).range(-50.0..=50.0), None).0.changed();
            }
            channel_gap(ui);
            for (i, name) in ["Turn X", "Turn Y", "Turn Z"].into_iter().enumerate() {
                changed |= channel_row(ui, name, channel_field(&mut turn[i], 0.2).range(-180.0..=180.0).suffix("\u{b0}"), None).0.changed();
            }
            channel_gap(ui);
            changed |= slide(ui, "Speed", speed, 0.0..=10.0, "");
            changed |= slide(ui, "Start", start, 0.0..=1.0, "");
        }
    }
    if changed {
        // Only what was changed goes to the others picked, so each keeps the rest of its own.
        let (was, now) = (mover.does, does);
        app.touch_movers(bone, kind, |other| other.take_changes(&was, &now));
    }
    value_row(app, ui, mover.control, "Influence", 0.0..=1.0, "");
}

/// A bone can follow anything in its rig except itself and what hangs from it.
fn anchor_choices(app: &KayeApp, bone: BoneId) -> Vec<BoneId> {
    let hangs_from_it = |mut at: BoneId| loop {
        if at == bone {
            return true;
        }
        match app.scene.bones[at].parent {
            Some(parent) => at = parent,
            None => return false,
        }
    };
    app.scene.joints(app.scene.bones[bone].rig).into_iter().filter(|b| !hangs_from_it(*b)).collect()
}

fn look_at_properties(app: &mut KayeApp, ui: &mut Ui, bone: BoneId, look: LookAt) {
    value_row(app, ui, look.target, "Influence", 0.0..=1.0, "");
    prop_row(ui, "Target", |ui| {
        let name = app.scene.bones[look.target].name.clone();
        if wide_button(ui, name).clicked() {
            app.select(Selection::Bone(look.target));
            app.scroll_to_selection = true;
        }
    });
    control_follow_row(app, ui, look.target, bone);
}

fn copy_properties(app: &mut KayeApp, ui: &mut Ui, index: usize, bone: BoneId, copy: CopyBone) {
    prop_row(ui, "Source", |ui| {
        let picked = if app.scene.bones[bone].kind.is_joint() { follow_combo(app, ui, bone, copy.source, anchor_choices(app, bone), "None") } else { target_combo(app, ui, bone, copy.source, "None") };
        if let Some(source) = picked {
            app.edit_rig("Change Copy Bone", |scene, _| modifiers::set_copy_source(scene, index, source));
        }
    });
    prop_row(ui, "Copy", |ui| {
        let (mut position, mut rotation) = (copy.position, copy.rotation);
        if ui.checkbox(&mut position, "Position").changed() {
            app.touch_rig("Change Copy Bone", |scene| with_copy(scene, index, |c| c.position = position));
        }
        if ui.checkbox(&mut rotation, "Rotation").changed() {
            app.touch_rig("Change Copy Bone", |scene| with_copy(scene, index, |c| c.rotation = rotation));
        }
    });
    prop_row(ui, "Amount", |ui| {
        let mut amount = copy.amount;
        ui.spacing_mut().slider_width = (ui.available_width() - 50.0).max(30.0);
        theme::sunken(ui);
        if ui.add(Slider::new(&mut amount, 0.0..=1.0).clamping(SliderClamping::Edits).max_decimals(2)).changed() {
            app.touch_rig("Change Copy Bone", |scene| with_copy(scene, index, |c| c.amount = amount));
        }
    });
}

fn limit_properties(app: &mut KayeApp, ui: &mut Ui, index: usize, limit: Limit) {
    for (axis, name) in ["Rotation X", "Rotation Y", "Rotation Z"].into_iter().enumerate() {
        prop_row(ui, name, |ui| {
            let mut used = limit.axes[axis];
            if ui.checkbox(&mut used, "").changed() {
                app.touch_rig("Change Limit", |scene| with_limit(scene, index, |l| l.axes[axis] = used));
            }
            let (mut low, mut high) = (limit.min[axis], limit.max[axis]);
            let width = ((ui.available_width() - 4.0) * 0.5).max(30.0);
            theme::sunken(ui);
            ui.add_enabled_ui(used, |ui| {
                if ui.add_sized([width, 20.0], DragValue::new(&mut low).range(-360.0..=high).speed(0.5).suffix("\u{b0}").max_decimals(1)).changed() {
                    app.touch_rig("Change Limit", |scene| with_limit(scene, index, |l| l.min[axis] = low));
                }
                if ui.add_sized([width, 20.0], DragValue::new(&mut high).range(low..=360.0).speed(0.5).suffix("\u{b0}").max_decimals(1)).changed() {
                    app.touch_rig("Change Limit", |scene| with_limit(scene, index, |l| l.max[axis] = high));
                }
            });
        });
    }
}

fn unparent_properties(app: &mut KayeApp, ui: &mut Ui, index: usize, bone: BoneId, unparent: Unparent) {
    if let Some(on) = switch_row(ui, app.unparent_is_on(bone), ["Unparent", "Parent"]) {
        app.switch_unparent(bone, on);
    }
    value_row(app, ui, bone, "Influence", 0.0..=1.0, "");
    prop_row(ui, "Release", |ui| {
        let (mut position, mut rotation) = (unparent.position, unparent.rotation);
        if ui.checkbox(&mut position, "Position").changed() {
            app.touch_rig("Change Unparent", |scene| with_unparent(scene, index, |u| u.position = position));
        }
        if ui.checkbox(&mut rotation, "Rotation").changed() {
            app.touch_rig("Change Unparent", |scene| with_unparent(scene, index, |u| u.rotation = rotation));
        }
    });
    prop_row(ui, "Follow", |ui| {
        if let Some(anchor) = follow_combo(app, ui, bone, unparent.anchor, anchor_choices(app, bone), "World") {
            app.edit_rig("Change Unparent", |scene, _| modifiers::set_anchor(scene, index, anchor));
        }
    });
    prop_row(ui, "", |ui| {
        if wide_button(ui, "Hold Here").clicked() {
            app.edit_rig("Hold bone", |scene, _| modifiers::hold_here(scene, index));
        }
    });
}
