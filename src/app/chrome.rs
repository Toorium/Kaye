//! Everything around the viewport: the top bar, the left toolbar and the menus, plus dialogs
//! and the controls every editor shares. Each command has one place, and nothing here is
//! only for looks.

use egui::{
    Align, Align2, Button, Color32, ComboBox, CornerRadius, DragValue, Frame, Label, Layout, Margin, Panel, Pos2, Rect, RichText, ScrollArea, Sense, Stroke, Ui, UiBuilder, Vec2, pos2, vec2,
};

use super::icons::{self, Icon};
use super::rig_mode::{self, Mode};
use super::theme;
use super::{KayeApp, Leave, Selection, Tool};
use crate::camera::ViewPreset;
use crate::export::{self, Pack};
use crate::lighting::LightSetting;
use crate::instances::Kind;
use crate::props::Prop;
use crate::scene::{BoneKind, PartShape, RigId};
use crate::settings::{Action, Shading};
use crate::templates::Template;

/// The strip along the top of an editor, holding its tabs or menus.
pub const STRIP_HEIGHT: f32 = 30.0;
const TOP_BAR_HEIGHT: f32 = 30.0;
/// How tall a control in one of those strips is.
pub const CONTROL_HEIGHT: f32 = 22.0;

pub fn bar_frame(fill: Color32, x: i8, y: i8) -> Frame {
    Frame::new().fill(fill).inner_margin(Margin::symmetric(x, y))
}

/// The frame of an editor's strip.
pub fn strip_frame() -> Frame {
    bar_frame(theme::panel(), 7, 0)
}

/// How far a tab's fill goes past its text.
const TAB_PADDING: f32 = 11.0;

fn tab_width(ui: &Ui, label: &str) -> f32 {
    ui.painter().layout_no_wrap(label.to_string(), theme::font(), theme::text()).size().x + TAB_PADDING * 2.0
}

/// A flat text tab. The active one is a lighter block.
pub fn editor_tab(ui: &mut Ui, label: &str, active: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(tab_width(ui, label), 20.0), Sense::click());
    if active {
        ui.painter().rect_filled(rect, theme::RADIUS, theme::toggled());
    }
    let color = if active || response.hovered() { theme::ink() } else { theme::text_dim() };
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, label, theme::font(), color);
    response
}

/// One line of text cut off with an ellipsis once it's wider than `width`.
pub fn one_line(ui: &Ui, text: String, font: egui::FontId, color: Color32, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple(text, font, color, width);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    ui.painter().layout_job(job)
}

/// The name of a panel that has no tabs.
pub fn strip_title(ui: &mut Ui, title: &str) {
    ui.add_space(5.0);
    ui.label(RichText::new(title).font(theme::strong_font(theme::TEXT_SIZE)).color(theme::ink()));
}

/// The icon and icon color for anything stored as a bone.
pub fn bone_icon(kind: BoneKind) -> (Icon, Color32) {
    match kind {
        BoneKind::Camera => (Icon::Camera, theme::camera_icon()),
        BoneKind::IkTarget | BoneKind::IkPole | BoneKind::IkTop | BoneKind::LookTarget => (Icon::Target, theme::accent_soft()),
        BoneKind::Effect(_) => (Icon::Effect, theme::camera_icon()),
        BoneKind::LightSetting(LightSetting::ClockTime | LightSetting::Latitude) => (Icon::Sun, theme::lighting_icon()),
        BoneKind::Lighting | BoneKind::LightSetting(_) => (Icon::Lighting, theme::lighting_icon()),
        BoneKind::Setting(Prop::Transparency) => (Icon::Transparency, theme::part_icon()),
        BoneKind::Setting(Prop::Emit) => (Icon::Emitter, theme::modifier_icon()),
        BoneKind::Setting(_) => (Icon::Dial, theme::text_dim()),
        BoneKind::Instance(kind) => (super::objects::icon(kind), super::objects::tint(kind)),
        BoneKind::Dial => (Icon::Dial, theme::modifier_icon()),
        BoneKind::Shake => (Icon::Shake, theme::modifier_icon()),
        BoneKind::Shape => (Icon::Part, theme::part_icon()),
        _ => (Icon::Bone, theme::bone_icon()),
    }
}

/// The arrow on anything that opens: a row, a part of Properties or a drop-down.
pub fn paint_caret(painter: &egui::Painter, center: Pos2, open: bool, color: Color32) {
    let icon = if open { Icon::CaretDown } else { Icon::CaretRight };
    icons::paint(painter, Rect::from_center_size(center, Vec2::splat(12.0)), icon, color);
}

/// A drop-down with Kaye's arrow on it.
pub fn dropdown(id: impl std::hash::Hash + std::fmt::Debug) -> ComboBox<'static> {
    ComboBox::from_id_salt(id).icon(|ui, rect, visuals, _open| paint_caret(ui.painter(), rect.center(), true, visuals.fg_stroke.color))
}

/// A number with its name inside the field, which is dim so the value stands out.
pub fn named_number(ui: &mut Ui, name: &str, field: DragValue<'_>, width: f32) -> egui::Response {
    ui.scope(|ui| {
        theme::sunken(ui);
        let name = RichText::new(format!("{name}  ")).color(theme::text_dim());
        ui.add(field.prefix(name).min_size(vec2(width, CONTROL_HEIGHT)))
    })
    .inner
}

/// Square icon button. The tooltip names it, for anyone who doesn't know the icon.
pub fn icon_button(ui: &mut Ui, icon: Icon, enabled: bool, active: bool, tip: &str) -> egui::Response {
    let highlight = active.then_some((theme::toggled(), theme::ink()));
    sized_icon_button(ui, icon, enabled, None, highlight, tip, Vec2::splat(CONTROL_HEIGHT), 15.0)
}

/// The same, a little wider, for the row of buttons over the timeline.
pub fn wide_icon_button(ui: &mut Ui, icon: Icon, enabled: bool, active: bool, tip: &str) -> egui::Response {
    let highlight = active.then_some((theme::toggled(), theme::ink()));
    sized_icon_button(ui, icon, enabled, None, highlight, tip, vec2(26.0, CONTROL_HEIGHT), 15.0)
}

/// `tint` is the icon's color, or the text's for `None`. `highlight` is the fill and icon color
/// for an active button.
#[allow(clippy::too_many_arguments)]
fn sized_icon_button(ui: &mut Ui, icon: Icon, enabled: bool, tint: Option<Color32>, highlight: Option<(Color32, Color32)>, tip: &str, size: Vec2, icon_size: f32) -> egui::Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let painter = ui.painter();
    let fill = if let Some((fill, _)) = highlight {
        fill
    } else if enabled && response.is_pointer_button_down_on() {
        theme::field_active()
    } else if enabled && response.hovered() {
        theme::field_hover()
    } else {
        Color32::TRANSPARENT
    };
    painter.rect_filled(rect, theme::RADIUS, fill);
    let color = if let Some((_, color)) = highlight {
        color
    } else if !enabled {
        theme::text_faint().gamma_multiply(0.45)
    } else if let Some(tint) = tint {
        tint
    } else if response.hovered() {
        theme::ink()
    } else {
        theme::text()
    };
    icons::paint(painter, egui::Rect::from_center_size(rect.center(), Vec2::splat(icon_size)), icon, color);
    tooltip(response, tip)
}

/// Auto Key's button, red while it's on, as a recording light is.
pub fn record_button(ui: &mut Ui, on: bool, tip: &str) -> egui::Response {
    sized_icon_button(ui, Icon::AutoKey, true, on.then(theme::record), None, tip, vec2(26.0, CONTROL_HEIGHT), 15.0)
}

/// Joined buttons, one for each choice, with the one that's set lighter than the rest. They
/// share `width`, or are as wide as their names without one. Returns which was clicked.
pub fn choices(ui: &mut Ui, names: &[&str], set: Option<usize>, width: Option<f32>) -> Option<usize> {
    let mut picked = None;
    theme::sunken(ui);
    ui.spacing_mut().item_spacing.x = 1.0;
    let each = width.map_or(0.0, |width| (width - (names.len() - 1) as f32) / names.len() as f32);
    for (i, name) in names.iter().enumerate() {
        let corners = joined_corners(i, names.len());
        ui.scope(|ui| {
            round_widgets(ui, corners);
            if width.is_none() {
                ui.spacing_mut().button_padding.x = 10.0;
            }
            let on = set == Some(i);
            let text = RichText::new(*name).color(if on { theme::ink() } else { theme::text_dim() });
            if ui.add(Button::new(text).selected(on).corner_radius(corners).min_size(vec2(each, 20.0))).clicked() {
                picked = Some(i);
            }
        });
    }
    picked
}

/// The strip along the top of a window: its name, and an X. Returns true when that's clicked.
pub fn window_title(ui: &mut Ui, title: &str) -> bool {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), STRIP_HEIGHT), Sense::hover());
    let painter = ui.painter();
    let r = theme::WINDOW_RADIUS;
    painter.rect_filled(rect, CornerRadius { nw: r, ne: r, sw: 0, se: 0 }, theme::header());
    painter.hline(rect.x_range(), painter.round_to_pixel_center(rect.bottom() - 1.0), Stroke::new(1.0, theme::border()));
    painter.text(rect.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, title, theme::strong_font(theme::TEXT_SIZE), theme::ink());
    let mut side = ui.new_child(UiBuilder::new().max_rect(rect.shrink2(vec2(4.0, 0.0))).layout(Layout::right_to_left(Align::Center)));
    icon_button(&mut side, Icon::Close, true, false, "Close").clicked()
}

/// The corners of button `index` in a joined row of `count`.
fn joined_corners(index: usize, count: usize) -> CornerRadius {
    let r = theme::SECTION_RADIUS;
    CornerRadius {
        nw: if index == 0 { r } else { 0 },
        sw: if index == 0 { r } else { 0 },
        ne: if index + 1 == count { r } else { 0 },
        se: if index + 1 == count { r } else { 0 },
    }
}

/// Rounds the next widgets in this `ui` for their place in a joined row or column.
pub fn round_widgets(ui: &mut Ui, corners: CornerRadius) {
    let w = &mut ui.visuals_mut().widgets;
    w.inactive.corner_radius = corners;
    w.hovered.corner_radius = corners;
    w.active.corner_radius = corners;
}

/// Adds a tooltip, unless they're turned off in Preferences.
pub fn tooltip(response: egui::Response, text: &str) -> egui::Response {
    if theme::tooltips() { response.on_hover_text(text) } else { response }
}

/// A thin line between groups of controls.
pub fn divider(ui: &mut Ui, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(9.0, height), Sense::hover());
    let x = ui.painter().round_to_pixel_center(rect.center().x);
    ui.painter().vline(x, rect.y_range(), Stroke::new(1.0, theme::toggled()));
}

/// Menu rows light up in the color of a picked row.
pub fn menu_rows(ui: &mut Ui) {
    ui.set_min_width(190.0);
    ui.spacing_mut().interact_size.y = 22.0;
    ui.spacing_mut().button_padding = vec2(8.0, 2.0);
    let visuals = ui.visuals_mut();
    visuals.override_text_color = None;
    let w = &mut visuals.widgets;
    for state in [&mut w.hovered, &mut w.active, &mut w.open] {
        state.weak_bg_fill = theme::active_row();
        state.bg_fill = theme::active_row();
    }
}

/// A row of menu titles.
pub fn menu_titles<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    egui::MenuBar::new()
        .ui(ui, |ui| {
            ui.spacing_mut().button_padding = vec2(8.0, 3.0);
            ui.spacing_mut().item_spacing.x = 0.0;
            content(ui)
        })
        .inner
}

/// A menu title that opens rows styled by `menu_rows`.
pub fn menu(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Ui)) {
    ui.menu_button(title, |ui| {
        menu_rows(ui);
        content(ui);
    });
}

/// Gives a field the keyboard with all of its text picked, so typing replaces it.
pub fn type_over(ctx: &egui::Context, field: &egui::Response, text: &str) {
    field.request_focus();
    let mut state = egui::TextEdit::load_state(ctx, field.id).unwrap_or_default();
    state.cursor.set_char_range(Some(egui::text::CCursorRange::select_all_str(text)));
    state.store(ctx, field.id);
}

/// A menu entry that shows whether it's the one chosen. Returns true when clicked.
pub fn pick(ui: &mut Ui, label: &str, selected: bool) -> bool {
    let clicked = ui.add(Button::new(label).selected(selected)).clicked();
    if clicked {
        ui.close();
    }
    clicked
}

/// A menu entry that's on or off, lined up with the ones around it. Returns true when changed.
pub fn switch(ui: &mut Ui, enabled: bool, on: &mut bool, label: &str) -> bool {
    ui.horizontal(|ui| {
        ui.add_space(ui.spacing().button_padding.x);
        theme::sunken(ui);
        ui.add_enabled(enabled, egui::Checkbox::new(on, label)).changed()
    })
    .inner
}

/// `switch` with its shortcut right-aligned.
fn switch_with(ui: &mut Ui, on: &mut bool, label: &str, shortcut: &str) {
    ui.horizontal(|ui| {
        switch(ui, true, on, label);
        let shortcut = |ui: &mut Ui| {
            ui.add_space(ui.spacing().button_padding.x);
            ui.label(RichText::new(shortcut).color(theme::text_faint()));
        };
        // Going right to left takes all the width there is, which while a menu is finding
        // out how wide to be is the whole window's.
        if ui.is_sizing_pass() {
            shortcut(ui);
        } else {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), shortcut);
        }
    });
}

/// A menu entry with its shortcut right-aligned. Returns true when clicked.
pub fn item(ui: &mut Ui, text: &str, shortcut: &str, enabled: bool) -> bool {
    let clicked = ui
        .add_enabled(enabled, Button::new(text).shortcut_text(RichText::new(shortcut).color(theme::text_faint())))
        .clicked();
    if clicked {
        ui.close();
    }
    clicked
}

/// The menus, the Animation and Rigging tabs, and what's true of the whole project.
pub fn top_bar(app: &mut KayeApp, ui: &mut Ui) {
    Panel::top("top_bar").exact_size(TOP_BAR_HEIGHT).frame(bar_frame(theme::panel(), 8, 0)).show(ui, |ui| {
        ui.horizontal_centered(|ui| {
            logo(ui);
            // MenuBar claims the whole row, so the rest of the bar lives inside it.
            menu_titles(ui, |ui| {
                file_menu(app, ui);
                // The rest work on what's in the viewport, which the home page hides.
                if !app.home.open {
                    edit_menu(app, ui);
                }
                help_menu(app, ui);
                let left = if app.home.open { ui.cursor().left() } else { mode_tabs(app, ui) };
                let bar = ui.max_rect();
                let place = Rect::from_min_max(pos2(left + 12.0, bar.top()), bar.max);
                let mut side = ui.new_child(UiBuilder::new().max_rect(place).layout(Layout::right_to_left(Align::Center)));
                project_side(app, &mut side);
            });
        });
    });
}

fn logo(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(22.0, 18.0), Sense::hover());
    // The picture has a margin around the K, so it's drawn past the K's own size.
    icons::paint_logo(ui.painter(), Rect::from_center_size(rect.left_center() + vec2(8.0, 0.0), Vec2::splat(25.0)), theme::ink());
}

/// The Animation and Rigging tabs, in the middle of the window. Returns where they end.
fn mode_tabs(app: &mut KayeApp, ui: &mut Ui) -> f32 {
    const TABS: [(Mode, &str); 2] = [(Mode::Animation, "Animation"), (Mode::Rigging, "Rigging")];
    let width: f32 = TABS.iter().map(|(_, label)| tab_width(ui, label)).sum::<f32>() + 1.0;
    let row = ui.max_rect();
    let middle = ui.ctx().content_rect().center().x;
    let place = Rect::from_min_size(pos2(middle - width * 0.5, row.top()), vec2(width, row.height()));
    let mut tabs = ui.new_child(UiBuilder::new().max_rect(place).layout(Layout::left_to_right(Align::Center)));
    tabs.spacing_mut().item_spacing.x = 1.0;
    for (mode, label) in TABS {
        if editor_tab(&mut tabs, label, app.mode == mode).clicked() {
            app.set_mode(mode);
        }
    }
    place.right()
}

/// The right of the top bar, laid out right to left.
fn project_side(app: &mut KayeApp, ui: &mut Ui) {
    ui.spacing_mut().item_spacing.x = 4.0;
    let tip = app.tip(Action::Preferences);
    if icon_button(ui, Icon::Settings, true, app.prefs_open, &tip).clicked() {
        app.prefs_open = !app.prefs_open;
    }
    if !app.home.open {
        let (undo, redo) = (app.tip(Action::Undo), app.tip(Action::Redo));
        if icon_button(ui, Icon::Redo, app.history.can_redo(), false, &redo).clicked() {
            app.redo();
        }
        if icon_button(ui, Icon::Undo, app.history.can_undo(), false, &undo).clicked() {
            app.undo();
        }
        ui.add_space(4.0);
        let title = app.project_name().unwrap_or_else(|| "Untitled".to_string());
        ui.scope(|ui| {
            ui.set_max_width(ui.available_width().min(220.0));
            ui.add(Label::new(RichText::new(title).color(theme::text_dim())).truncate());
        });
        if app.is_importing() || app.is_saving() {
            ui.spinner();
        }
    }
    ui.add_space(8.0);
    // After Later, the update stays a click away until Kaye closes.
    if let Some(version) = app.update.waiting().map(str::to_string) {
        let link = Button::new(RichText::new(format!("Update to {version}")).color(theme::accent_soft())).frame(false);
        if ui.add(link).clicked() {
            app.update.reopen();
        }
        ui.add_space(8.0);
    }
    if !app.home.open {
        ai_sign(app, ui);
        super::live_popup::sign(app, ui);
    }
}

/// Shows while an AI app is connected over MCP, or when AI Apps is on but can't listen.
/// Laid out right to left, like the rest of its side of the bar.
fn ai_sign(app: &KayeApp, ui: &mut Ui) {
    let clients = app.ai.clients();
    let (text, color, tip) = if !clients.is_empty() {
        let who = clients.join(", ");
        let last = app.ai.last.as_ref().map_or_else(String::new, |last| format!("\n\nLast: {last}"));
        let tip = format!("{who} can work in Kaye. Each change it makes is one undo step.\nTurn this off in Preferences > System > AI Apps.{last}");
        (format!("{who} connected"), theme::text(), tip)
    } else if let Some(problem) = &app.ai.problem {
        ("AI Apps can't connect".to_string(), theme::warning(), problem.clone())
    } else {
        return;
    };
    ui.add(Label::new(RichText::new(text).color(color)).truncate()).on_hover_text(tip);
}

fn file_menu(app: &mut KayeApp, ui: &mut Ui) {
    menu(ui, "File", |ui| {
        let editing = !app.home.open;
        if editing {
            if item(ui, "Home", "", true) {
                app.go_home();
            }
            ui.separator();
        }
        if item(ui, "New", &app.key_text(Action::NewProject), true) {
            app.request_leave(ui.ctx(), Leave::New);
        }
        if item(ui, "Open Project...", &app.key_text(Action::OpenProject), true) {
            app.request_leave(ui.ctx(), Leave::Open(None));
        }
        ui.separator();
        if item(ui, "Save", &app.key_text(Action::Save), editing) {
            app.save_project(ui.ctx());
        }
        if item(ui, "Save As...", &app.key_text(Action::SaveAs), editing) {
            app.save_project_as(ui.ctx());
        }
        ui.separator();
        if item(ui, "Import...", &app.key_text(Action::Import), true) {
            app.open_import_dialog(ui.ctx());
        }
        let has_rig = app.scene.rigs.iter().any(|r| !r.removed && !r.kind.is_single());
        if item(ui, "Import Animation by ID...", "", editing && has_rig) {
            app.by_id.open();
        }
        ui.separator();
        let own = app.rig_to_send();
        ui.add_enabled_ui((editing && app.export_rig().is_some()) || own.is_some(), |ui| {
            menu(ui, "Export", |ui| {
                menu(ui, &format!(".{}", export::EXTENSION), |ui| {
                    if item(ui, "Rig", "", true) {
                        app.export_animation(Pack::Rig);
                    }
                    if item(ui, "Keyframe", "", true) {
                        app.export_animation(Pack::Keyframe);
                    }
                    if item(ui, "Current Keyframe", "", true) {
                        app.export_animation(Pack::CurrentKeyframe);
                    }
                });
                if own.is_some() {
                    menu(ui, ".glb", |ui| {
                        if item(ui, "Model for Studio's Importer", "", true) {
                            app.export_animation(Pack::Glb);
                        }
                    });
                }
            });
        });
        if (crate::LATER || own.is_some()) && item(ui, "Upload Model to Roblox...", "", own.is_some_and(|r| !crate::models::send::unsent(&app.scene, r).is_empty())) {
            if let Some(rig) = own {
                app.open_send(rig);
            }
        }
        let clip = app.clip_to_publish().filter(|_| editing);
        if item(ui, "Publish to Roblox...", "", clip.is_some()) {
            if let Some(clip) = clip {
                app.open_publish(clip);
            }
        }
        let mut live = app.live.is_on();
        if switch(ui, editing && app.can_live_sync(), &mut live, "Live Sync with Studio") {
            app.toggle_live_sync(ui.ctx());
            ui.close();
        }
        if item(ui, "Render Animation...", "", editing && !app.scene.is_empty()) {
            app.open_render(app.render_choices());
        }
        if item(ui, "Bake Animation", "", editing && !app.scene.modifiers.is_empty()) {
            app.bake_all_modifiers();
        }
        ui.separator();
        if item(ui, "Quit", "", true) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
    });
}

fn edit_menu(app: &mut KayeApp, ui: &mut Ui) {
    menu(ui, "Edit", |ui| {
        if item(ui, "Undo", &app.key_text(Action::Undo), app.history.can_undo()) {
            app.undo();
        }
        if item(ui, "Redo", &app.key_text(Action::Redo), app.history.can_redo()) {
            app.redo();
        }
        ui.separator();
        if item(ui, "Select All Bones", "", app.focused_rig().is_some()) {
            app.select_all_bones();
        }
        if item(ui, "Deselect All", &app.key_text(Action::Deselect), app.selection != Selection::None) {
            app.select(Selection::None);
        }
        ui.separator();
        let can_copy = !app.key_targets().is_empty();
        if item(ui, "Copy Pose", &app.key_text(Action::CopyPose), can_copy) {
            app.copy_pose(ui.ctx());
        }
        if item(ui, "Paste Pose", &app.key_text(Action::PastePose), !app.pose_clipboard.is_empty()) {
            app.paste_pose();
        }
        let can_paste = if app.copied == super::Copied::Keys { !app.key_clipboard.is_empty() } else { !app.pose_clipboard.is_empty() };
        if item(ui, "Paste Mirrored", &app.key_text(Action::PasteMirrored), can_paste) {
            app.paste_mirrored();
        }
        ui.separator();
        let rigs = app.picked_rigs();
        if item(ui, "Copy Rig", "", !rigs.is_empty()) {
            app.copy_rigs(ui.ctx(), &rigs);
        }
        if item(ui, "Paste Rig", "", app.can_paste_rigs()) {
            app.paste_rigs(app.selected_folder());
        }
        if item(ui, "Duplicate Rig", "", !rigs.is_empty()) {
            app.duplicate_rigs(&rigs);
        }
        ui.separator();
        if item(ui, "Delete", &app.key_text(Action::Delete), app.selection != Selection::None) {
            if app.mode == Mode::Rigging {
                app.rig_delete();
            } else {
                app.delete_selection();
            }
        }
        ui.separator();
        if item(ui, "Preferences...", &app.key_text(Action::Preferences), true) {
            app.prefs_open = true;
        }
    });
}

/// What changes the pose, beside the 3D view's other menus. Each of the last two adds the
/// first time and takes it away the next.
pub fn pose_menu(app: &mut KayeApp, ui: &mut Ui) {
    menu(ui, "Pose", |ui| {
        let posable = app.selected_bone().is_some() || app.movable_rig().is_some();
        if item(ui, "Clear Pose", "", posable) {
            app.reset_selected(true, true);
        }
        if item(ui, "Clear Position", &app.key_text(Action::ClearPosition), posable) {
            app.reset_selected(true, false);
        }
        if item(ui, "Clear Rotation", &app.key_text(Action::ClearRotation), posable) {
            app.reset_selected(false, true);
        }
        if item(ui, "Clear All Poses", "", !app.scene.bones.is_empty()) {
            app.reset_all_poses();
        }
        ui.separator();
        if item(ui, "Mirror Pose", &app.key_text(Action::MirrorPose), !app.key_targets().is_empty()) {
            app.mirror_pose();
        }
        if item(ui, "Breakdown", &app.key_text(Action::Breakdown), !app.breakdown_bones().is_empty()) {
            app.start_breakdown();
        }
        ui.separator();
        if app.can_add_onion() || !app.can_delete_onion() {
            if item(ui, "Add Onion Skin", &app.key_text(Action::AddOnionSkin), app.can_add_onion()) {
                app.add_onion_skins();
            }
        } else if item(ui, "Delete Onion Skin", &app.key_text(Action::DeleteOnionSkin), true) {
            app.delete_onion_skins();
        }
        let bones = app.selected_bones();
        if !bones.is_empty() && bones.iter().all(|b| app.motion_paths.contains(b)) {
            if item(ui, "Clear Motion Path", "", true) {
                app.clear_motion_paths();
            }
        } else if item(ui, "Create Motion Path", "", app.selected_bone().is_some()) {
            app.create_motion_paths();
        }
    });
}

/// The entries for the preview range, on the timeline's ruler.
pub fn preview_items(app: &mut KayeApp, ui: &mut Ui) {
    if item(ui, "Set Preview Range", &app.key_text(Action::MarkPreview), app.animation.shown.is_some()) {
        app.mark_preview();
    }
    if item(ui, "Preview Selected Keys", &app.key_text(Action::PreviewSelected), !app.timeline.selected.is_empty()) {
        app.preview_selected_keys();
    }
    if item(ui, "Clear Preview Range", &app.key_text(Action::ClearPreview), app.animation.preview().is_some()) {
        app.clear_preview();
    }
}

fn help_menu(app: &mut KayeApp, ui: &mut Ui) {
    menu(ui, "Help", |ui| {
        if item(ui, "Keyboard Shortcuts", "", true) {
            app.prefs_open = true;
            app.prefs.tab = super::preferences::PrefsTab::Keymap;
        }
        if item(ui, "About Kaye", "", true) {
            app.about_open = true;
        }
    });
}

/// In the 3D view's own row of menus.
pub fn view_menu(app: &mut KayeApp, ui: &mut Ui) {
    menu(ui, "View", |ui| {
        if item(ui, "Frame All", &app.key_text(Action::FrameAll), true) {
            app.frame_all();
        }
        if item(ui, "Frame Selected", &app.key_text(Action::FrameSelected), true) {
            app.frame_selection();
        }
        ui.separator();
        for (preset, action) in [
            (ViewPreset::Front, Action::ViewFront),
            (ViewPreset::Back, Action::ViewBack),
            (ViewPreset::Right, Action::ViewRight),
            (ViewPreset::Left, Action::ViewLeft),
            (ViewPreset::Top, Action::ViewTop),
            (ViewPreset::Bottom, Action::ViewBottom),
        ] {
            if item(ui, preset.label(), &app.key_text(action), true) {
                app.camera_view.through = false;
                app.camera.set_preset(preset);
            }
        }
        ui.separator();
        let mut ortho = app.camera.ortho;
        switch(ui, true, &mut ortho, "Orthographic");
        if ortho != app.camera.ortho {
            app.camera.set_ortho(ortho);
        }
        let has_camera = app.active_camera().is_some();
        if item(ui, "Camera View", &app.key_text(Action::CameraView), has_camera) {
            app.toggle_camera_view();
        }
        if item(ui, "Camera Preview", &app.key_text(Action::CameraPreview), has_camera) {
            app.toggle_camera_preview();
        }
        ui.separator();
        switch(ui, true, &mut app.view.show_parts, "Parts");
        switch(ui, true, &mut app.view.show_bones, "Bones");
        switch(ui, true, &mut app.view.bones_on_top, "Bones on Top");
        switch(ui, true, &mut app.settings.viewport.show_grid, "Grid");
        let shortcut = app.key_text(Action::Graph3d);
        switch_with(ui, &mut app.settings.viewport.graph_3d, "3D Graph", &shortcut);
        switch(ui, app.mode == Mode::Animation, &mut app.settings.viewport.walk, "Walk Speed");
        ui.separator();
        if item(ui, "Fullscreen", &app.key_text(Action::Fullscreen), true) {
            app.toggle_fullscreen(ui.ctx());
        }
    });
}

pub fn shading_menu(app: &mut KayeApp, ui: &mut Ui) {
    menu(ui, "Shading", |ui| {
        let current = app.settings.viewport.shading;
        for (shading, label) in Shading::ALL {
            let shortcut = app.key_text(Action::ToggleShading);
            let button = Button::new(label).selected(current == shading).shortcut_text(RichText::new(shortcut).color(theme::text_faint()));
            if ui.add(button).clicked() {
                app.settings.viewport.shading = shading;
                ui.close();
            }
        }
        ui.separator();
        switch(ui, true, &mut app.settings.viewport.part_colors, "Part Colors");
        if app.settings.viewport.shading == Shading::Accustomed {
            let was = crate::lighting::of(&app.scene).global_shadows;
            let mut on = was;
            switch(ui, true, &mut on, "Shadows");
            if on != was {
                app.set_light(crate::lighting::LightSetting::GlobalShadows, if on { glam::Vec3::X } else { glam::Vec3::ZERO });
            }
        } else {
            switch(ui, true, &mut app.settings.lighting.shadows, "Shadows");
        }
    });
}

/// One button of the left toolbar.
pub struct ToolButton {
    icon: Icon,
    /// Which family it belongs to, or `None` for the text's color.
    tint: Option<Color32>,
    enabled: bool,
    /// The fill and icon color while it's lit.
    highlight: Option<(Color32, Color32)>,
    tip: String,
    run: Box<dyn FnOnce(&mut KayeApp, &egui::Context)>,
    /// What a click opens beside it.
    popup: Option<fn(&mut KayeApp, &egui::Response)>,
}

impl ToolButton {
    pub fn new(icon: Icon, tint: Option<Color32>, enabled: bool, tip: impl Into<String>, run: impl FnOnce(&mut KayeApp, &egui::Context) + 'static) -> Self {
        Self { icon, tint, enabled, highlight: None, tip: tip.into(), run: Box::new(run), popup: None }
    }

    /// Lit while something it added is on for what's selected, so another click switches
    /// that off.
    pub fn lit(self, on: bool) -> Self {
        Self { highlight: on.then(|| (theme::toggled(), self.tint.unwrap_or(theme::ink()))), ..self }
    }

    pub fn opening(self, popup: fn(&mut KayeApp, &egui::Response)) -> Self {
        Self { popup: Some(popup), ..self }
    }
}

const TOOL_SIZE: Vec2 = vec2(29.0, 28.0);
const TOOL_ICON: f32 = 18.0;
const TOOL_GAP: f32 = 3.0;
const TOOL_MARGIN: f32 = 5.0;
/// From the last button of one group to the first of the next, with a line halfway.
const TOOL_GROUP_GAP: f32 = 15.0;
/// How many buttons side by side the toolbar goes to in a short window.
const TOOL_COLUMNS: usize = 3;

/// How tall the toolbar is with this many buttons side by side.
fn tools_height(groups: &[usize], columns: usize) -> f32 {
    let rows: usize = groups.iter().map(|count| count.div_ceil(columns)).sum();
    let gaps = groups.len().saturating_sub(1);
    rows as f32 * TOOL_SIZE.y + (rows - groups.len()) as f32 * TOOL_GAP + gaps as f32 * TOOL_GROUP_GAP + TOOL_MARGIN * 2.0
}

/// Import Rig, then Select, Move and Rotate, then everything else there is to add. In the Rigging tab, what joins
/// parts. A window too short for one column of them gets two or three.
pub fn toolbar(app: &mut KayeApp, ui: &mut Ui) {
    let groups = if app.mode == Mode::Rigging {
        std::iter::once(drag_tools(app)).chain(rig_mode::tools(app)).collect()
    } else {
        vec![rig_tools(), drag_tools(app), add_tools(app), object_tools(), import_tools(), modifier_tools(app)]
    };
    let counts: Vec<usize> = groups.iter().map(Vec::len).collect();
    let room = ui.available_height();
    let columns = (1..TOOL_COLUMNS).find(|c| tools_height(&counts, *c) <= room).unwrap_or(TOOL_COLUMNS);
    let width = columns as f32 * (TOOL_SIZE.x + TOOL_GAP) - TOOL_GAP + TOOL_MARGIN * 2.0;
    Panel::left("toolbar").exact_size(width).resizable(false).frame(Frame::new().fill(theme::panel())).show(ui, |ui| {
        ScrollArea::vertical().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).auto_shrink(false).show(ui, |ui| {
            let (all, _) = ui.allocate_exact_size(vec2(ui.available_width(), tools_height(&counts, columns)), Sense::hover());
            let mut top = all.top() + TOOL_MARGIN;
            let place = |top: f32, index: usize| {
                let (row, column) = ((index / columns) as f32, (index % columns) as f32);
                Rect::from_min_size(pos2(all.left() + TOOL_MARGIN + column * (TOOL_SIZE.x + TOOL_GAP), top + row * (TOOL_SIZE.y + TOOL_GAP)), TOOL_SIZE)
            };
            let mut clicked = None;
            for (number, group) in groups.into_iter().enumerate() {
                if number > 0 {
                    let line = ui.painter().round_to_pixel_center(top + TOOL_GROUP_GAP * 0.5);
                    ui.painter().hline(all.shrink2(vec2(8.0, 0.0)).x_range(), line, Stroke::new(1.0, theme::toggled()));
                    top += TOOL_GROUP_GAP;
                }
                let last = group.len().saturating_sub(1);
                for (index, button) in group.into_iter().enumerate() {
                    let response = tool_at(ui, place(top, index), button.icon, button.enabled, button.tint, button.highlight, &button.tip);
                    if let Some(popup) = button.popup {
                        popup(app, &response);
                    } else if response.clicked() {
                        clicked = Some(button.run);
                    }
                }
                top = place(top, last).bottom();
            }
            if let Some(run) = clicked {
                run(app, ui.ctx());
            }
        });
    });
}

fn tool_at(ui: &mut Ui, rect: Rect, icon: Icon, enabled: bool, tint: Option<Color32>, highlight: Option<(Color32, Color32)>, tip: &str) -> egui::Response {
    let mut spot = ui.new_child(UiBuilder::new().max_rect(rect));
    sized_icon_button(&mut spot, icon, enabled, tint, highlight, tip, rect.size(), TOOL_ICON)
}

fn drag_tools(app: &KayeApp) -> Vec<ToolButton> {
    let tools = [(Tool::Select, Icon::Select, Action::ToolSelect), (Tool::Move, Icon::Move, Action::ToolMove), (Tool::Rotate, Icon::Rotate, Action::ToolRotate), (Tool::Scale, Icon::Scale, Action::ToolScale)];
    let button = |(tool, icon, action)| {
        // The current tool is the one button on screen with a full accent fill.
        let highlight = (app.tool == tool).then(|| (theme::accent(), theme::on_accent()));
        ToolButton { highlight, ..ToolButton::new(icon, None, true, app.tip(action), move |app, _| app.tool = tool) }
    };
    tools.map(button).into()
}

/// Its popup says which rig, so a click on the button itself does nothing more.
fn rig_tools() -> Vec<ToolButton> {
    vec![ToolButton { popup: Some(|app, button| import_rig_popup(app, button, RigFor::Scene)), ..ToolButton::new(Icon::Rig, Some(theme::rig_icon()), true, "Import Rig", |_, _| {}) }]
}

const CHOICE_SIZE: Vec2 = vec2(124.0, 176.0);

/// Where a rig picked in the popup goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RigFor {
    Scene,
    NewProject,
    /// The place of this one, which keeps its animation.
    Replacing(RigId),
}

/// What Import Rig offers: the rigs Kaye comes with, and one from a file.
pub fn import_rig_popup(app: &mut KayeApp, button: &egui::Response, going: RigFor) {
    let ctx = button.ctx.clone();
    let side = if matches!(going, RigFor::Replacing(_)) { egui::RectAlign::LEFT_START } else { egui::RectAlign::RIGHT_START };
    egui::Popup::menu(button).align(side).gap(6.0).show(|ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for template in templates_for(app, going) {
                if rig_choice(ui, template.name(), Some(template)) {
                    match going {
                        RigFor::Scene => app.add_template(template),
                        RigFor::NewProject => app.request_leave(&ctx, Leave::NewWith(template)),
                        RigFor::Replacing(rig) => app.replace_with_template(rig, template),
                    }
                }
            }
            if rig_choice(ui, "From PC", None) {
                match going {
                    RigFor::Replacing(rig) => app.open_replace_dialog(&ctx, rig),
                    _ => app.open_import_dialog(&ctx),
                }
            }
        });
    });
}

/// The rigs Kaye comes with that can go there. Only one with the same bones can replace another.
pub fn templates_for(app: &KayeApp, going: RigFor) -> Vec<Template> {
    let fits = |template: &Template| match going {
        RigFor::Replacing(rig) => template.kinds().contains(&app.scene.rigs[rig].kind),
        _ => true,
    };
    Template::ALL.into_iter().filter(fits).collect()
}

/// A picture with its name under it. The one for a file has a folder in place of a rig.
fn rig_choice(ui: &mut Ui, name: &str, rig: Option<Template>) -> bool {
    let (rect, response) = ui.allocate_exact_size(CHOICE_SIZE, Sense::click());
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(rect, theme::RADIUS, theme::active_row());
    }
    let color = if response.hovered() { theme::ink() } else { theme::text() };
    let picture = Rect::from_min_max(rect.min + vec2(10.0, 12.0), rect.max - vec2(10.0, 34.0));
    match rig {
        Some(rig) => icons::paint_rig(painter, picture, rig),
        None => icons::paint(painter, Rect::from_center_size(picture.center(), Vec2::splat(52.0)), Icon::Folder, color),
    }
    painter.text(rect.center_bottom() - vec2(0.0, 17.0), Align2::CENTER_CENTER, name, theme::font(), color);
    response.clicked()
}

fn add_tools(app: &KayeApp) -> Vec<ToolButton> {
    let mut tools = vec![ToolButton::new(Icon::Camera, Some(theme::camera_icon()), true, app.tip(Action::AddCamera), |app, _| app.add_camera())];
    for shape in PartShape::ALL {
        let icon = match shape {
            PartShape::Block => Icon::Part,
            PartShape::Ball => Icon::Sphere,
            PartShape::Cylinder => Icon::Cylinder,
            PartShape::Wedge => Icon::Wedge,
            PartShape::CornerWedge => Icon::CornerWedge,
        };
        tools.push(ToolButton::new(icon, Some(theme::part_icon()), true, shape.label(), move |app, _| app.add_shape(shape)));
    }
    tools.push(ToolButton::new(Icon::Baseplate, Some(theme::part_icon()), true, "Baseplate", |app, _| app.add_baseplate()));
    tools
}

/// Attachments, lights and effects, which go into whatever's selected.
fn object_tools() -> Vec<ToolButton> {
    let add = |kind: Kind| {
        ToolButton::new(super::objects::icon(kind), Some(super::objects::tint(kind)), true, kind.label(), move |app, _| {
            let into = app.instance_holder();
            app.add_instance(kind, app.selected_folder(), into);
        })
    };
    Kind::offered().map(add).collect()
}

fn import_tools() -> Vec<ToolButton> {
    vec![
        ToolButton::new(Icon::Image, None, true, "Reference", super::references::pick_files),
        ToolButton::new(Icon::Sound, None, true, "Sound", super::sounds::pick_files),
    ]
}

/// The two modifiers that switch on and off as an animation goes. The rest are added on the
/// Modifiers tab.
fn modifier_tools(app: &KayeApp) -> Vec<ToolButton> {
    let tint = Some(theme::modifier_icon());
    let bone = app.modifier_bone().filter(|b| app.scene.bones[*b].kind.is_joint());
    let limbs = app.ik_limbs();
    let has_ik = !limbs.is_empty() && limbs.iter().all(|b| app.has_ik(*b));
    let ik_on = has_ik && limbs.iter().all(|b| app.ik_is_on(*b));
    let has_unparent = bone.is_some_and(|b| app.has_unparent(b));
    let unparent_on = bone.is_some_and(|b| app.unparent_is_on(b));
    // Once a bone has one of these, the button switches it, leaving the limb put.
    let ik_tip = if !has_ik { "Inverse Kinematics" } else if ik_on { "Switch to FK" } else { "Switch to IK" };
    let unparent_tip = if has_unparent && unparent_on { "Parent" } else { "Unparent" };
    let any_limb = !limbs.is_empty();
    let ik = move |app: &mut KayeApp, _: &egui::Context| if has_ik { app.switch_ik(&limbs, !ik_on) } else { app.add_ik(&limbs) };
    let unparent = move |app: &mut KayeApp, _: &egui::Context| match bone {
        Some(bone) if has_unparent => app.switch_unparent(bone, !unparent_on),
        Some(bone) => app.add_unparent(bone),
        None => {}
    };
    vec![
        ToolButton::new(Icon::Chain, tint, any_limb, ik_tip, ik).lit(ik_on),
        ToolButton::new(Icon::Unparent, tint, bone.is_some(), unparent_tip, unparent).lit(unparent_on),
    ]
}

pub fn windows(app: &mut KayeApp, ctx: &egui::Context) {
    if app.about_open {
        egui::Window::new("About")
            .title_bar(false)
            .resizable(false)
            .pivot(Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .frame(Frame::window(&ctx.global_style()).inner_margin(Margin::ZERO))
            .show(ctx, |ui| {
                ui.set_width(240.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                app.about_open = !window_title(ui, "About");
                Frame::new().inner_margin(Margin::same(18)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                        icons::paint_logo(ui.painter(), rect.expand(6.0), theme::ink());
                        ui.label(RichText::new(concat!("Kaye ", env!("CARGO_PKG_VERSION"))).font(theme::strong_font(14.0)));
                    });
                });
            });
    }

    super::preferences::window(app, ctx);
    unsaved_dialog(app, ctx);
}

/// The frame every dialog has.
pub fn dialog_frame(ctx: &egui::Context) -> Frame {
    Frame::window(&ctx.global_style()).inner_margin(Margin { left: 18, right: 18, top: 15, bottom: 14 })
}

pub fn dialog_title(ui: &mut Ui, text: impl Into<String>) {
    ui.label(RichText::new(text).font(theme::strong_font(14.0)).color(theme::ink()));
}

/// The row of buttons that ends a dialog. The first one added goes furthest right.
pub fn dialog_buttons<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        theme::raised(ui);
        ui.spacing_mut().button_padding.x = 12.0;
        ui.spacing_mut().item_spacing.x = 6.0;
        content(ui)
    })
    .inner
}

/// The button that does what a dialog is for, the only colored one in it.
pub fn main_button(text: &str) -> Button<'static> {
    Button::new(RichText::new(text).font(theme::strong_font(theme::TEXT_SIZE)).color(theme::on_accent())).fill(theme::accent()).min_size(vec2(84.0, 24.0))
}

/// Any other button of a dialog.
pub fn dialog_button(text: &str) -> Button<'static> {
    Button::new(text.to_string()).min_size(vec2(72.0, 24.0))
}

fn unsaved_dialog(app: &mut KayeApp, ctx: &egui::Context) {
    let Some(leave) = app.leaving.clone() else {
        return;
    };
    let name = app.project_name().unwrap_or_else(|| "this project".to_string());
    let modal = egui::Modal::new(egui::Id::unique("unsaved_work")).frame(dialog_frame(ctx)).show(ctx, |ui| {
        ui.set_width(320.0);
        dialog_title(ui, format!("Save changes to {name}?"));
        ui.add_space(14.0);
        dialog_buttons(ui, |ui| {
            if ui.add(main_button("Save")).clicked() {
                app.leaving = None;
                app.save_then(ctx, leave.clone());
            }
            if ui.add(dialog_button("Don't Save")).clicked() {
                app.leaving = None;
                app.leave_now(ctx, leave.clone());
            }
            if ui.add(dialog_button("Cancel")).clicked() {
                app.leaving = None;
            }
        });
    });
    if modal.should_close() {
        app.leaving = None;
    }
}
