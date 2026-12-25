//! Bottom panel: the timeline for keys, and the frame that hosts the graph tab.

use std::collections::HashSet;

use egui::scroll_area::ScrollBarVisibility;
use egui::{Align, Align2, Button, Color32, DragValue, Frame, Layout, Panel, PointerButton, Pos2, Rect, ScrollArea, Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder, Vec2, pos2, vec2};

use super::chrome::{self, wide_icon_button};
use super::graph;
use super::icons::Icon;
use super::kept::{Kept, Signature};
use super::{BottomTab, HandleKind, KayeApp, Selection, theme};
use crate::animation::{Animation, EaseDirection, EaseStyle, FrameNumber, HandleType, Key, KeyId, KeyKind, LAST_FRAME, Priority};
use crate::scene::{BoneId, RigId};
use crate::settings::Action;

mod markers;
mod strips;
mod timing;

pub use timing::{scaling_keys, type_number};

const TRACK_LIST_WIDTH: f32 = 170.0;
const ANIMATION_MENU_WIDTH: f32 = 230.0;
/// How tall the animation list gets before it scrolls, and how many it takes to get a search.
const ANIMATION_LIST_HEIGHT: f32 = 198.0;
const ENOUGH_TO_SEARCH: usize = 9;
const RULER_HEIGHT: f32 = 24.0;
pub(super) const ROW_HEIGHT: f32 = 21.0;
/// Where the names down the side start, past the arrow that opens a bone's channels.
pub(super) const NAME_X: f32 = 24.0;
pub(super) const KEY_PICK: f32 = 7.0;
/// The strip at the left of a bone's row that opens its channels.
const EXPANDER_WIDTH: f32 = 21.0;
pub struct TimelineState {
    view_start: f32,
    view_end: f32,
    pub(super) scroll: f32,
    pub selected: HashSet<KeyId>,
    drag: Option<Drag>,
    easing_before: Option<Animation>,
    menu: MenuTarget,
    /// The selected bone the track list last scrolled to.
    shown_bone: Option<BoneId>,
    /// The pointer was over this panel last frame, so Home fits this view.
    pub hovered: bool,
    pub graph: graph::GraphState,
    /// What's typed in the animation list's search field.
    animation_search: String,
    /// Bones whose Position and Rotation rows are open under them.
    pub open_channels: HashSet<BoneId>,
    /// The channel row a right click landed on, for taking just that channel out of keys.
    menu_channel: Option<usize>,
    /// The keys as last drawn, see `kept.rs`.
    kept: Kept,
    kept_waveforms: Kept,
    /// The selected marker, by its animation and place in that animation's list.
    marker: Option<(usize, usize)>,
    /// The picked videos and sounds. Nothing else is picked along with them.
    strips: Vec<strips::Owner>,
    /// The mouse went down with Ctrl or Shift, which adds to what's picked.
    adding: bool,
    marker_edit: Option<markers::Edit>,
    scaling: Option<timing::Scaling>,
    frames: Option<timing::Frames>,
    /// How many frames Insert Frames last put in, to start from next time.
    frame_count: FrameNumber,
    /// The next drag marks the preview range.
    marking_preview: bool,
    /// Where R opened the menu of key types.
    key_types_at: Pos2,
}

impl TimelineState {
    /// A box for how many frames to put in, or for a marker's name, is open and has the keyboard.
    pub fn is_typing(&self) -> bool {
        self.frames.is_some() || self.marker_edit.is_some()
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn unpick_strips(&mut self) {
        self.strips.clear();
    }

    /// Opens the menu of what the picked keys are for, where the mouse is.
    pub fn pick_key_type(&mut self, ctx: &egui::Context) {
        if let Some(mouse) = ctx.input(|i| i.pointer.latest_pos()) {
            self.key_types_at = mouse;
            egui::Popup::open_id(ctx, key_types_menu());
        }
    }
}

fn key_types_menu() -> egui::Id {
    egui::Id::unique("kaye key types")
}

pub use strips::prune as prune_strips;

/// Something is following the mouse until a click. The click is for ending that, and not for
/// whatever it lands on.
fn follows_mouse(app: &KayeApp) -> bool {
    app.timeline.scaling.is_some() || app.breakdown.is_some() || app.session.as_ref().is_some_and(|s| s.modal)
}

impl Default for TimelineState {
    fn default() -> Self {
        Self {
            view_start: -6.0,
            view_end: 126.0,
            scroll: 0.0,
            selected: HashSet::new(),
            drag: None,
            easing_before: None,
            menu: MenuTarget::Empty(0),
            shown_bone: None,
            hovered: false,
            graph: graph::GraphState::default(),
            animation_search: String::new(),
            open_channels: HashSet::new(),
            menu_channel: None,
            kept: Kept::default(),
            kept_waveforms: Kept::default(),
            marker: None,
            strips: Vec::new(),
            adding: false,
            marker_edit: None,
            scaling: None,
            frames: None,
            frame_count: timing::FRAME_COUNT,
            marking_preview: false,
            key_types_at: Pos2::ZERO,
        }
    }
}

enum Drag {
    Scrub,
    MoveKeys {
        grab: FrameNumber,
        before: Animation,
        keys: HashSet<KeyId>,
        delta: FrameNumber,
    },
    BoxSelect {
        anchor: Pos2,
        base: HashSet<KeyId>,
    },
    /// A marker, moved by `delta` frames from where it was in `before`.
    Marker {
        index: usize,
        grab: FrameNumber,
        before: Animation,
        delta: FrameNumber,
    },
    /// The preview range, marked from `anchor` to the mouse.
    Preview {
        anchor: FrameNumber,
        before: Animation,
    },
    /// References' and sounds' strips, moved whole or by one end.
    Strips(strips::Held),
}

/// Puts a key drag back as it was. Returns true when there was one to cancel.
pub fn cancel_drag(app: &mut KayeApp) -> bool {
    if graph::cancel_drag(app) || timing::cancel_scaling(app) || std::mem::take(&mut app.timeline.marking_preview) {
        return true;
    }
    let drag = app.timeline.drag.take();
    match drag {
        Some(Drag::MoveKeys { before, keys, .. }) => {
            app.animation = before;
            app.timeline.selected = keys;
            app.show_frame();
            true
        }
        Some(Drag::BoxSelect { base, .. }) => {
            app.timeline.selected = base;
            true
        }
        Some(Drag::Marker { before, .. } | Drag::Preview { before, .. }) => {
            app.animation = before;
            true
        }
        Some(Drag::Strips(held)) => {
            strips::put_back(app, held);
            true
        }
        Some(Drag::Scrub) => true,
        None => false,
    }
}

/// Fits the whole animation in the view.
pub fn fit_view(app: &mut KayeApp) {
    let span = (app.animation.end - app.animation.start).max(1) as f32;
    app.timeline.view_start = app.animation.start as f32 - span * 0.05;
    app.timeline.view_end = app.animation.end as f32 + span * 0.05;
    if app.bottom_tab == BottomTab::Graph {
        graph::fit_values(app);
    }
}

pub fn panel(app: &mut KayeApp, ui: &mut Ui) {
    // Curves need the height keys don't, so each tab keeps its own.
    let (id, height) = match app.bottom_tab {
        BottomTab::Timeline => ("timeline", 264.0),
        BottomTab::Graph => ("graph", 330.0),
    };
    Panel::bottom(id)
        .resizable(true)
        .default_size(height)
        .size_range(80.0..=620.0)
        .frame(Frame::new().fill(theme::panel()))
        .show(ui, |ui| {
            header(app, ui);
            let rect = ui.available_rect_before_wrap();
            body(app, ui, rect);
            app.timeline.hovered = ui.rect_contains_pointer(ui.max_rect());
        });
}

fn header(app: &mut KayeApp, ui: &mut Ui) {
    chrome::strip_frame().show(ui, |ui| {
        ui.set_height(chrome::STRIP_HEIGHT);
        // Its scroll goes sideways, so the wheel reaches what a narrow window hides.
        ui.style_mut().always_scroll_the_only_direction = true;
        ScrollArea::horizontal().id_salt("timeline_header").auto_shrink(false).scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
            let part = |ui: &mut Ui, rect: Rect, layout: Layout| ui.new_child(UiBuilder::new().max_rect(rect).layout(layout));
            let start = ui.cursor().min;
            let room = ui.available_width();
            let mut left = part(ui, Rect::from_min_size(start, vec2(room, chrome::STRIP_HEIGHT)), Layout::left_to_right(Align::Center));
            tabs(app, &mut left);
            animation_menu(app, &mut left);
            // The transport sits in the middle, unless what's on either side is in its way. A
            // header too narrow for everything scrolls sideways.
            let left_end = left.min_rect().right() + 12.0;
            let needed = left_end - start.x + TRANSPORT_WIDTH + 12.0 + FIELDS_WIDTH;
            let (row, _) = ui.allocate_exact_size(vec2(room.max(needed), chrome::STRIP_HEIGHT), Sense::hover());
            let middle = (row.center().x - TRANSPORT_WIDTH * 0.5).clamp(left_end, row.right() - FIELDS_WIDTH - 12.0 - TRANSPORT_WIDTH);
            let middle = Rect::from_min_size(pos2(middle, row.top()), vec2(TRANSPORT_WIDTH, row.height()));
            transport(app, &mut part(ui, middle, Layout::left_to_right(Align::Center)));
            range_fields(app, &mut part(ui, row, Layout::right_to_left(Align::Center)));
        });
    });
}

fn tabs(app: &mut KayeApp, ui: &mut Ui) {
    ui.spacing_mut().item_spacing.x = 2.0;
    for (kind, label) in [(BottomTab::Timeline, "Timeline"), (BottomTab::Graph, "Graph")] {
        if chrome::editor_tab(ui, label, app.bottom_tab == kind).clicked() && app.bottom_tab != kind {
            app.bottom_tab = kind;
            // Each tab has its own list down the side, which shouldn't inherit
            // how far the other one was scrolled.
            app.timeline.scroll = 0.0;
            app.timeline.shown_bone = None;
            if kind == BottomTab::Graph {
                graph::opened(app);
            }
        }
    }
    ui.add_space(6.0);
}

/// The name of the animation playing, which opens everything there is to do with it: the rig's
/// others to pick from, its name, and how it plays. It goes by the rig in focus, so nothing
/// here asks which rig.
fn animation_menu(app: &mut KayeApp, ui: &mut Ui) {
    let rig = app.focused_rig();
    let active = rig.and_then(|rig| app.animation.active_clip(rig));
    let name = active.map_or("Animation", |clip| app.animation.clips[clip].name.as_str());
    let shown: String = if name.chars().count() > 24 { name.chars().take(23).chain(['\u{2026}']).collect() } else { name.to_string() };
    let text = ui.painter().layout_no_wrap(shown, theme::font(), if active.is_some() { theme::text() } else { theme::text_faint() });
    let sense = if active.is_some() { Sense::click() } else { Sense::hover() };
    let (rect, button) = ui.allocate_exact_size(vec2(text.size().x + 32.0, chrome::CONTROL_HEIGHT), sense);
    let fill = if active.is_some() && button.hovered() { theme::field_hover() } else { theme::well() };
    ui.painter().rect_filled(rect, theme::RADIUS, fill);
    chrome::paint_caret(ui.painter(), rect.right_center() - vec2(13.0, 0.0), true, if active.is_some() { theme::text() } else { theme::text_faint() });
    ui.painter().galley(rect.left_center() + vec2(8.0, -text.size().y * 0.5), text, theme::text());
    let (Some(rig), Some(active)) = (rig, active) else {
        return;
    };
    let button = chrome::tooltip(button, "Animations");
    egui::Popup::menu(&button).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        chrome::menu_rows(ui);
        ui.set_width(ANIMATION_MENU_WIDTH);
        animation_list(app, ui, rig, active);
        ui.separator();
        animation_name(app, ui, active);
        ui.separator();
        if chrome::item(ui, "New Animation", "", true) {
            app.new_animation(rig);
        }
        if chrome::item(ui, "Duplicate Animation", "", true) {
            app.duplicate_animation(active);
        }
        if chrome::item(ui, "Delete Animation", "", app.animation.clips_of(rig).len() > 1) {
            app.delete_animation(active);
        }
        ui.separator();
        // Only means anything while it loops.
        let mut smooth = app.animation.looping && app.animation.smooth_loop;
        if chrome::switch(ui, app.animation.looping, &mut smooth, "Smooth Loop") {
            app.edit_animation("Smooth Loop", |a| a.smooth_loop = smooth);
        }
        let mut stepped = app.view.stepped;
        if chrome::switch(ui, true, &mut stepped, "Stepped Preview") {
            app.toggle_stepped();
        }
        ui.separator();
        let rig_moves = !app.scene.rigs[rig].kind.is_single();
        if chrome::item(ui, "Mirror Cycle", "", rig_moves) {
            app.mirror_cycle();
        }
        if chrome::item(ui, "Clean Up Keys", "", true) {
            app.clean_up_keys(&app.rig_keys());
        }
        ui.separator();
        chrome::menu(ui, "Priority", |ui| {
            let current = app.animation.priority();
            for priority in Priority::ALL {
                if chrome::pick(ui, priority.label(), current == priority) {
                    app.edit_animation("Priority", |a| a.set_priority(priority));
                }
            }
        });
        let others: Vec<RigId> = (0..app.scene.rigs.len()).filter(|r| *r != rig && !app.scene.rigs[*r].removed && !app.scene.rigs[*r].kind.is_single()).collect();
        ui.add_enabled_ui(!others.is_empty() && !app.scene.rigs[rig].kind.is_single(), |ui| {
            chrome::menu(ui, "Copy Animation To", |ui| {
                for rig in others {
                    if chrome::item(ui, &app.scene.rigs[rig].name.clone(), "", true) {
                        app.copy_animation_to(rig);
                    }
                }
            });
        });
    });
}

fn animation_list(app: &mut KayeApp, ui: &mut Ui, rig: RigId, active: usize) {
    let clips = app.animation.clips_of(rig);
    if clips.len() >= ENOUGH_TO_SEARCH {
        ui.scope(|ui| {
            theme::sunken(ui);
            ui.add(egui::TextEdit::singleline(&mut app.timeline.animation_search).hint_text("Search").desired_width(f32::INFINITY).margin(vec2(8.0, 3.0)));
        });
    } else {
        app.timeline.animation_search.clear();
    }
    let wanted = app.timeline.animation_search.to_lowercase();
    let mut picked = None;
    ScrollArea::vertical().max_height(ANIMATION_LIST_HEIGHT).show(ui, |ui| {
        ui.set_width(ui.available_width());
        for clip in clips {
            let name = app.animation.clips[clip].name.as_str();
            if !wanted.is_empty() && !name.to_lowercase().contains(&wanted) {
                continue;
            }
            if ui.add(Button::new(name).selected(active == clip).truncate().min_size(vec2(ui.available_width(), 22.0))).clicked() {
                picked = Some(clip);
            }
        }
    });
    if let Some(clip) = picked {
        app.switch_animation(clip);
        app.timeline.animation_search.clear();
        ui.close();
    }
}

fn animation_name(app: &mut KayeApp, ui: &mut Ui, active: usize) {
    let mut name = app.animation.clips[active].name.clone();
    let field = ui
        .horizontal(|ui| {
            ui.add_space(ui.spacing().button_padding.x);
            ui.label(egui::RichText::new("Name").color(theme::text_dim()));
            theme::sunken(ui);
            ui.add(egui::TextEdit::singleline(&mut name).desired_width(f32::INFINITY).margin(vec2(6.0, 3.0)))
        })
        .inner;
    if field.changed() {
        app.touch_keys("Rename animation", |a| a.clips[active].name = name);
    }
    // Names only have to be different once typing is done, or "Walk" couldn't pass through
    // "W" while another animation has that name.
    if field.lost_focus() {
        app.finish_animation_name(active);
    }
}

/// Nine buttons 26 wide, two dividers, and the gaps between them all.
const TRANSPORT_WIDTH: f32 = 9.0 * 26.0 + 2.0 * 17.0 + 10.0 * 2.0;

/// Keys, playing, and looping.
fn transport(app: &mut KayeApp, ui: &mut Ui) {
    ui.spacing_mut().item_spacing.x = 2.0;
    let line = |ui: &mut Ui| {
        ui.add_space(3.0);
        chrome::divider(ui, 14.0);
        ui.add_space(3.0);
    };
    let auto_key = app.settings.animation.auto_key;
    if chrome::record_button(ui, auto_key, "Auto Key").clicked() {
        app.settings.animation.auto_key = !auto_key;
    }
    let can_key = !app.key_targets().is_empty();
    if wide_icon_button(ui, Icon::Key, can_key, false, &app.tip(Action::InsertKey)).clicked() {
        app.insert_key();
    }
    if wide_icon_button(ui, Icon::Eraser, can_key, false, &app.tip(Action::DeleteKey)).clicked() {
        app.delete_keys_at_frame();
    }
    line(ui);
    let has_keys = !app.animation.tracks.is_empty();
    if wide_icon_button(ui, Icon::SkipStart, true, false, &app.tip(Action::JumpStart)).clicked() {
        app.jump_to_end(false);
    }
    if wide_icon_button(ui, Icon::PrevKey, has_keys, false, &app.tip(Action::PrevKey)).clicked() {
        app.jump_key(false);
    }
    let icon = if app.playing { Icon::Pause } else { Icon::Play };
    if wide_icon_button(ui, icon, true, false, &app.tip(Action::PlayPause)).clicked() {
        app.toggle_play();
    }
    if wide_icon_button(ui, Icon::NextKey, has_keys, false, &app.tip(Action::NextKey)).clicked() {
        app.jump_key(true);
    }
    if wide_icon_button(ui, Icon::SkipEnd, true, false, &app.tip(Action::JumpEnd)).clicked() {
        app.jump_to_end(true);
    }
    line(ui);
    if wide_icon_button(ui, Icon::Loop, true, app.animation.looping, "Loop").clicked() {
        app.edit_animation("Loop", |a| a.looping = !a.looping);
    }
}

/// Room for the four fields, with longer numbers in them than usual.
const FIELDS_WIDTH: f32 = 300.0;

/// Laid out right to left.
fn range_fields(app: &mut KayeApp, ui: &mut Ui) {
    ui.spacing_mut().item_spacing.x = 6.0;
    let field = |ui: &mut Ui, name: &str, value: &mut i32, width: f32| chrome::named_number(ui, name, DragValue::new(value).speed(0.25), width).changed();
    let mut fps = app.animation.fps as i32;
    if field(ui, "FPS", &mut fps, 61.0) {
        app.touch_range("Frame rate", |a| a.fps = fps.clamp(1, 240) as f32);
    }
    let mut end = app.animation.end;
    let smart = app.settings.animation.smart_timeline;
    if ui.add_enabled_ui(!smart, |ui| field(ui, "End", &mut end, 62.0)).inner {
        app.touch_range("Set end", |a| a.end = end.min(LAST_FRAME).max(a.start + 1));
    }
    let mut start = app.animation.start;
    if field(ui, "Start", &mut start, 62.0) {
        app.touch_range("Set start", |a| a.start = start.max(-LAST_FRAME).min(a.end - 1));
    }
    let mut frame = app.whole_frame();
    if field(ui, "Frame", &mut frame, 74.0) {
        app.pause();
        app.set_frame(frame as f32);
    }
}

/// The view's mapping between frames and screen position.
#[derive(Clone, Copy)]
pub(super) struct Layout2 {
    pub(super) side: Rect,
    pub(super) ruler: Rect,
    pub(super) area: Rect,
    pub(super) start: f32,
    pub(super) end: f32,
    pub(super) tick_spacing: f32,
    /// Set to label the ruler in seconds at this frame rate.
    pub(super) seconds_at: Option<f32>,
}

impl Layout2 {
    pub(super) fn x(&self, frame: f32) -> f32 {
        self.area.left() + (frame - self.start) / (self.end - self.start) * self.area.width()
    }

    pub(super) fn frame_at(&self, x: f32) -> f32 {
        self.start + (x - self.area.left()) / self.area.width() * (self.end - self.start)
    }
}

/// One row of the track list.
#[derive(Clone, Copy, Debug, PartialEq)]
enum TrackRow {
    /// Every key in the rig.
    Summary,
    Bone(BoneId),
    /// One of a bone's channels, open under it, with only the keys that set it.
    Channel(BoneId, usize),
    /// A reference's strip, by its place in `Scene::references`.
    Reference(usize),
    /// A sound's strips, by its place in `Scene::sounds`. Each has two of these, one over
    /// the other, so its waveform has room.
    Sound { index: usize, lower: bool },
    /// The animation's markers, under the summary once it has any.
    Markers,
}

/// The rows the track list shows, top to bottom: the summary, then each bone with any
/// channels open under it.
fn track_rows(app: &KayeApp, bones: &[BoneId]) -> Vec<TrackRow> {
    let mut rows = vec![TrackRow::Summary];
    if !app.animation.markers().is_empty() {
        rows.push(TrackRow::Markers);
    }
    rows.extend((0..app.scene.references.len()).map(TrackRow::Reference));
    rows.extend((0..app.scene.sounds.len()).flat_map(|index| [false, true].map(|lower| TrackRow::Sound { index, lower })));
    for &bone in bones {
        rows.push(TrackRow::Bone(bone));
        if app.timeline.open_channels.contains(&bone) && app.animation.tracks.contains_key(&bone) {
            rows.extend(graph::channels(app, bone).into_iter().map(|c| TrackRow::Channel(bone, c)));
        }
    }
    rows
}

/// The rig whose bones the panel lists.
fn focused_bones(app: &KayeApp) -> Vec<BoneId> {
    let mut bones = app.focused_rig().map_or_else(Vec::new, |r| app.scene.live_bones(r));
    // Lighting's own holds nothing to key.
    // A setting only takes up a row with keys on it, or while what it's of is selected.
    let picked = app.selection_bone();
    let of_picked = |b: BoneId| picked.is_some_and(|p| p == b || crate::modifiers::owner_of(&app.scene, p) == crate::modifiers::owner_of(&app.scene, b));
    // An effect standing by itself plays along with whatever's being animated.
    let focused = app.focused_rig();
    for (rig, details) in app.scene.rigs.iter().enumerate() {
        if details.kind == crate::scene::RigKind::Object && !details.removed && Some(rig) != focused {
            bones.extend(app.scene.live_bones(rig));
        }
    }
    bones.retain(|b| match app.scene.bones[*b].kind {
        crate::scene::BoneKind::Instance(_) => app.animation.tracks.contains_key(b) || (picked == Some(*b) && !crate::instances::is_fixed(&app.scene, *b)),
        // An effect always has the row that says when it plays.
        crate::scene::BoneKind::Setting(prop) if crate::instances::owner(&app.scene, *b).is_some() => {
            let effect = crate::instances::owner(&app.scene, *b).and_then(|o| crate::instances::kind_of(&app.scene, o)).is_some_and(|k| k.is_effect());
            (effect && prop == crate::props::Prop::Enabled) || app.animation.tracks.contains_key(b) || of_picked(*b)
        }
        crate::scene::BoneKind::Lighting => false,
        crate::scene::BoneKind::Setting(_) => app.animation.tracks.contains_key(b) || picked.is_some_and(|p| p == *b || p == crate::modifiers::owner_of(&app.scene, *b)),
        _ => true,
    });
    bones
}

/// Brings the selected bone's track into view, once each time the selection changes.
fn reveal_selected_track(app: &mut KayeApp, layout: &Layout2, bones: &[BoneId]) {
    let selected = app.selected_bone();
    if selected == app.timeline.shown_bone {
        return;
    }
    app.timeline.shown_bone = selected;
    let rows = track_rows(app, bones);
    let Some(row) = selected.and_then(|bone| rows.iter().position(|r| *r == TrackRow::Bone(bone))) else {
        return;
    };
    let top = row as f32 * ROW_HEIGHT;
    let height = layout.area.height();
    if top < app.timeline.scroll || top + ROW_HEIGHT > app.timeline.scroll + height {
        app.timeline.scroll = (top + ROW_HEIGHT * 0.5 - height * 0.5).max(0.0);
    }
}

fn body(app: &mut KayeApp, ui: &mut Ui, rect: Rect) {
    let (side_width, right) = match app.bottom_tab {
        BottomTab::Timeline => (TRACK_LIST_WIDTH, rect.right()),
        BottomTab::Graph => (graph::CHANNEL_WIDTH, rect.right() - graph::INSPECTOR_WIDTH),
    };
    let side = Rect::from_min_max(rect.min, pos2(rect.left() + side_width, rect.bottom()));
    let layout = Layout2 {
        side,
        ruler: Rect::from_min_max(pos2(side.right(), rect.top()), pos2(right, rect.top() + RULER_HEIGHT)),
        area: Rect::from_min_max(pos2(side.right(), rect.top() + RULER_HEIGHT), pos2(right, rect.bottom())),
        start: app.timeline.view_start,
        end: app.timeline.view_end,
        tick_spacing: app.settings.animation.tick_spacing,
        seconds_at: app.settings.animation.show_seconds.then_some(app.animation.fps),
    };
    let response = ui.allocate_rect(rect, Sense::click_and_drag());
    let busy = follows_mouse(app);
    navigate(app, ui, &layout, &response);
    if app.bottom_tab == BottomTab::Graph {
        graph::navigate(app, ui, &layout, &response);
    }
    // Navigation may have changed the view, so read it again for drawing.
    let layout = Layout2 {
        start: app.timeline.view_start,
        end: app.timeline.view_end,
        ..layout
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::panel_deep());
    paint_range_shade(app, &painter, &layout);
    paint_grid(&painter, &layout);

    // A press outside these closes them, which has to happen before it acts on the keys.
    markers::editor(app, ui, &layout);
    timing::frames_editor(app, ui, &layout);
    timing::scale(app, ui, &layout);
    match app.bottom_tab {
        BottomTab::Timeline => {
            let bones = focused_bones(app);
            reveal_selected_track(app, &layout, &bones);
            if !busy {
                key_input(app, ui, &layout, &response, &bones);
            }
            paint_tracks(app, ui, &layout, &bones);
        }
        BottomTab::Graph => {
            if !busy {
                graph::input(app, ui, &layout, &response);
            }
            graph::paint(app, ui, &layout);
        }
    }
    paint_ruler(&painter, &layout);
    timing::paint_preview(app, &painter, &layout);
    paint_playhead(app, &painter, &layout);
    timing::paint_amount(app, &painter, &layout);
    if app.bottom_tab == BottomTab::Graph {
        graph::side_panels(app, ui, rect, &layout);
    }
    // The corner above the track list, so nothing scrolls under it.
    ui.painter().rect_filled(Rect::from_min_size(layout.side.min, vec2(layout.side.width(), RULER_HEIGHT)), 0.0, theme::panel());
    context_menus(app, &layout, &response);
    let menu = egui::Popup::new(key_types_menu(), ui.ctx().clone(), app.timeline.key_types_at, ui.layer_id()).kind(egui::PopupKind::Menu);
    menu.layout(Layout::top_down_justified(Align::Min)).style(egui::containers::menu::menu_style).open_memory(None).show(|ui| {
        chrome::menu_rows(ui);
        key_types(app, ui);
    });
    if let Some(Drag::BoxSelect { anchor, .. }) = &app.timeline.drag {
        if let Some(mouse) = ui.input(|i| i.pointer.latest_pos()) {
            let area = Rect::from_two_pos(*anchor, mouse).intersect(layout.area);
            painter.rect_filled(area, 0.0, theme::accent().gamma_multiply(0.14));
            painter.rect_stroke(area, 0.0, Stroke::new(1.0, theme::accent()), StrokeKind::Inside);
        }
    }
}

/// Scrubbing, zooming and panning, shared by both tabs.
fn navigate(app: &mut KayeApp, ui: &mut Ui, layout: &Layout2, response: &egui::Response) {
    let (pressed, released, mouse, scroll, delta) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_released(),
            i.pointer.latest_pos(),
            i.smooth_scroll_delta.y + i.smooth_scroll_delta.x,
            i.pointer.delta(),
        )
    });
    let span = app.timeline.view_end - app.timeline.view_start;
    if let Some(pos) = response.hover_pos() {
        if scroll != 0.0 && pos.x <= layout.ruler.right() {
            if layout.side.contains(pos) {
                app.timeline.scroll = (app.timeline.scroll - scroll).max(0.0);
            } else {
                let at = layout.frame_at(pos.x);
                let factor = (-scroll * 0.003).exp();
                let new_span = span * factor;
                if (8.0..=100_000.0).contains(&new_span) {
                    app.timeline.view_start = at + (app.timeline.view_start - at) * factor;
                    app.timeline.view_end = at + (app.timeline.view_end - at) * factor;
                }
            }
        }
        if app.timeline.marking_preview && (layout.ruler.contains(pos) || layout.area.contains(pos)) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            if pressed {
                app.commit_open_edits();
                app.timeline.drag = Some(Drag::Preview { anchor: layout.frame_at(pos.x).round() as FrameNumber, before: app.animation.clone() });
            }
        } else if pressed && layout.ruler.contains(pos) && !follows_mouse(app) {
            app.pause();
            app.timeline.drag = Some(Drag::Scrub);
        }
    }
    if pressed {
        app.timeline.marking_preview = false;
    }
    if response.dragged_by(PointerButton::Middle) {
        let shift = -delta.x * span / layout.area.width().max(1.0);
        app.timeline.view_start += shift;
        app.timeline.view_end += shift;
    }
    if matches!(app.timeline.drag, Some(Drag::Scrub)) {
        if let Some(mouse) = mouse {
            let frame = layout.frame_at(mouse.x).round();
            if frame != app.frame {
                app.set_frame(frame);
            }
        }
        if released {
            app.timeline.drag = None;
        }
    }
    if let Some(mouse) = mouse {
        timing::drag_preview(app, layout, mouse, released);
    }
}

/// Frames between ruler ticks, so labels stay readable at any zoom.
fn tick_step(layout: &Layout2) -> i32 {
    let per_frame = layout.area.width() / (layout.end - layout.start);
    [1, 2, 5, 10, 20, 30, 60, 120, 300, 600, 1200, 3000, 6000, 12000]
        .into_iter()
        .find(|s| *s as f32 * per_frame >= layout.tick_spacing)
        .unwrap_or(30000)
}

fn visible_ticks(layout: &Layout2) -> impl Iterator<Item = i32> {
    let step = tick_step(layout);
    let first = (layout.start / step as f32).floor() as i32;
    let last = (layout.end / step as f32).ceil() as i32;
    (first..=last).map(move |i| i * step)
}

fn paint_range_shade(app: &KayeApp, painter: &egui::Painter, layout: &Layout2) {
    let shade = Color32::from_black_alpha(70);
    let left = layout.x(app.animation.start as f32).clamp(layout.area.left(), layout.area.right());
    let right = layout.x(app.animation.end as f32).clamp(layout.area.left(), layout.area.right());
    let top = layout.area.top();
    let bottom = layout.area.bottom();
    painter.rect_filled(Rect::from_min_max(pos2(layout.area.left(), top), pos2(left, bottom)), 0.0, shade);
    painter.rect_filled(Rect::from_min_max(pos2(right, top), pos2(layout.area.right(), bottom)), 0.0, shade);
}

fn paint_grid(painter: &egui::Painter, layout: &Layout2) {
    for frame in visible_ticks(layout) {
        let x = layout.x(frame as f32);
        if x >= layout.area.left() {
            painter.vline(x, layout.area.y_range(), Stroke::new(1.0, Color32::from_white_alpha(9)));
        }
    }
}

fn paint_ruler(painter: &egui::Painter, layout: &Layout2) {
    painter.rect_filled(layout.ruler, 0.0, theme::panel());
    let step = tick_step(layout);
    let bottom = layout.ruler.bottom();
    let minor = (step / 5).max(1);
    let first = (layout.start / minor as f32).floor() as i32;
    let last = (layout.end / minor as f32).ceil() as i32;
    for i in first..=last {
        let frame = i * minor;
        let x = layout.x(frame as f32);
        if x < layout.ruler.left() {
            continue;
        }
        let major = frame % step == 0;
        painter.vline(x, (bottom - if major { 6.0 } else { 3.0 })..=bottom, Stroke::new(1.0, theme::text_faint()));
        if major {
            painter.text(
                pos2(x, layout.ruler.top() + 10.0),
                Align2::CENTER_CENTER,
                match layout.seconds_at {
                    Some(fps) => format!("{:.2}s", frame as f32 / fps),
                    None => frame.to_string(),
                },
                theme::small_font(),
                theme::text_dim(),
            );
        }
    }
    painter.hline(layout.ruler.x_range(), bottom, Stroke::new(1.0, theme::border()));
    painter.line_segment(
        [layout.side.right_top(), layout.side.right_bottom()],
        Stroke::new(1.0, theme::border()),
    );
}

fn paint_playhead(app: &KayeApp, painter: &egui::Painter, layout: &Layout2) {
    let x = layout.x(app.frame);
    if x < layout.ruler.left() || x > layout.ruler.right() {
        return;
    }
    painter.vline(x, layout.ruler.top()..=layout.area.bottom(), Stroke::new(1.5, theme::accent()));
    let text = app.whole_frame().to_string();
    let galley = painter.layout_no_wrap(text, theme::strong_font(theme::SMALL_SIZE), theme::on_accent());
    let flag = Rect::from_center_size(
        pos2(x, layout.ruler.top() + 10.0),
        vec2((galley.size().x + 10.0).max(20.0), 17.0),
    );
    painter.rect_filled(flag, theme::RADIUS, theme::accent());
    let on_accent = theme::on_accent();
    painter.galley(flag.center() - galley.size() * 0.5, galley, on_accent);
}

/// The vertical center of a row, where row 0 is the summary.
fn row_y(app: &KayeApp, layout: &Layout2, row: usize) -> f32 {
    layout.area.top() + (row as f32 + 0.5) * ROW_HEIGHT - app.timeline.scroll
}

fn hit_row(app: &KayeApp, layout: &Layout2, y: f32, rows: usize) -> Option<usize> {
    let row = ((y - layout.area.top() + app.timeline.scroll) / ROW_HEIGHT).floor();
    (row >= 0.0 && (row as usize) < rows).then_some(row as usize)
}

/// The keys a click at this position would pick. The summary row stands for every
/// key on its frame.
fn keys_at(app: &KayeApp, layout: &Layout2, bones: &[BoneId], pos: Pos2) -> Vec<KeyId> {
    let rows = track_rows(app, bones);
    let Some(row) = hit_row(app, layout, pos.y, rows.len()).map(|r| rows[r]) else {
        return Vec::new();
    };
    let closest = |frames: &mut dyn Iterator<Item = FrameNumber>| {
        frames
            .map(|f| (f, (layout.x(f as f32) - pos.x).abs()))
            .filter(|(_, d)| *d <= KEY_PICK)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(f, _)| f)
    };
    let (bone, channel) = match row {
        TrackRow::Summary => (None, None),
        TrackRow::Bone(bone) => (Some(bone), None),
        TrackRow::Channel(bone, channel) => (Some(bone), Some(channel)),
        TrackRow::Reference(_) | TrackRow::Sound { .. } | TrackRow::Markers => return Vec::new(),
    };
    let Some(bone) = bone else {
        let frames = app.animation.key_frames(bones);
        let Some(frame) = closest(&mut frames.into_iter()) else {
            return Vec::new();
        };
        return bones
            .iter()
            .filter(|b| app.animation.key_at(**b, frame).is_some())
            .map(|b| (*b, frame))
            .collect();
    };
    let Some(track) = app.animation.tracks.get(&bone) else {
        return Vec::new();
    };
    closest(&mut track.keys.iter().filter(|k| channel.is_none_or(|c| k.sets(c))).map(|k| k.frame))
        .map(|f| vec![(bone, f)])
        .unwrap_or_default()
}

fn key_input(app: &mut KayeApp, ui: &mut Ui, layout: &Layout2, response: &egui::Response, bones: &[BoneId]) {
    let (pressed, released, mouse, shift, double) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_released(),
            i.pointer.latest_pos(),
            // Ctrl adds to a selection everywhere else in Kaye, so it does here too.
            i.modifiers.shift || i.modifiers.command,
            i.pointer.button_double_clicked(PointerButton::Primary),
        )
    });
    let on_markers = |app: &KayeApp, pos: Pos2| {
        let rows = track_rows(app, bones);
        hit_row(app, layout, pos.y, rows.len()).map(|r| rows[r]) == Some(TrackRow::Markers)
    };

    if let Some(pos) = response.hover_pos().filter(|_| app.timeline.drag.is_none()) {
        strips::hover(app, ui, layout, bones, pos);
    }

    if pressed && app.timeline.drag.is_none() {
        if let Some(pos) = response.hover_pos() {
            app.timeline.adding = shift;
            if strips::press(app, layout, bones, pos, shift) {
                // A strip has it, or the switch beside one.
            } else if layout.area.contains(pos) && on_markers(app, pos) {
                markers::press(app, ui.ctx(), layout, pos);
            } else if layout.area.contains(pos) {
                app.timeline.marker = None;
                app.timeline.strips.clear();
                let hit = keys_at(app, layout, bones, pos);
                if hit.is_empty() {
                    let base = if shift { app.timeline.selected.clone() } else { HashSet::new() };
                    app.timeline.selected = base.clone();
                    app.timeline.drag = Some(Drag::BoxSelect { anchor: pos, base });
                } else {
                    let all_selected = hit.iter().all(|k| app.timeline.selected.contains(k));
                    if shift && all_selected {
                        for k in &hit {
                            app.timeline.selected.remove(k);
                        }
                    } else {
                        if !shift && !all_selected {
                            app.timeline.selected.clear();
                        }
                        app.timeline.selected.extend(hit.iter().copied());
                        app.pause();
                        app.commit_open_edits();
                        // Measured from where the mouse went down, not from the key, which
                        // can be most of a frame away, so a click alone moves nothing.
                        app.timeline.drag = Some(Drag::MoveKeys {
                            grab: layout.frame_at(pos.x).round() as FrameNumber,
                            before: app.animation.clone(),
                            keys: app.timeline.selected.clone(),
                            delta: 0,
                        });
                    }
                }
            } else if layout.side.contains(pos) {
                let rows = track_rows(app, bones);
                match hit_row(app, layout, pos.y, rows.len()).map(|r| rows[r]) {
                    Some(TrackRow::Summary) => {
                        if let Some(b) = bones.first() {
                            app.select(Selection::Rig(app.scene.bones[*b].rig));
                        }
                    }
                    Some(TrackRow::Bone(bone)) if pos.x < layout.side.left() + EXPANDER_WIDTH && app.animation.tracks.contains_key(&bone) => {
                        if !app.timeline.open_channels.remove(&bone) {
                            app.timeline.open_channels.insert(bone);
                        }
                    }
                    Some(TrackRow::Bone(bone) | TrackRow::Channel(bone, _)) => {
                        app.select(Selection::Bone(bone));
                        app.scroll_to_selection = true;
                    }
                    Some(row @ (TrackRow::Reference(_) | TrackRow::Sound { .. })) => strips::click_name(app, layout, row, pos),
                    Some(TrackRow::Markers) | None => {}
                }
            }
        }
    }

    let Some(mouse) = mouse else {
        return;
    };
    match &mut app.timeline.drag {
        Some(Drag::MoveKeys { grab, before, keys, delta }) => {
            let earliest = keys.iter().map(|k| k.1).min().unwrap_or(0);
            // Keys stop at frame zero instead of running into negative time. Keys already
            // before zero can still move, as long as they don't go further back.
            let lowest = if app.settings.animation.allow_negative_frames { FrameNumber::MIN } else { (-earliest).min(0) };
            let wanted = (layout.frame_at(mouse.x).round() as FrameNumber - *grab).max(lowest);
            if wanted != *delta {
                *delta = wanted;
                let moved = before.moved(keys, wanted);
                let selected = keys.iter().map(|(b, f)| (*b, f + wanted)).collect();
                app.animation = moved;
                app.timeline.selected = selected;
                app.show_frame();
            }
            if released {
                if let Some(Drag::MoveKeys { before, delta, keys, .. }) = app.timeline.drag.take() {
                    if delta != 0 {
                        app.history.push_edit("Move keys", Vec::new(), before, app.animation.clone());
                        app.history.tag_keys(&keys, &app.timeline.selected);
                    }
                }
            }
        }
        Some(Drag::BoxSelect { anchor, base }) => {
            let area = Rect::from_two_pos(*anchor, mouse);
            let mut selected = base.clone();
            // The summary row stands for every key on its frames, as a click on it does.
            let summary_y = row_y(app, layout, 0);
            let on_summary = summary_y >= area.top() && summary_y <= area.bottom();
            for (row, kind) in track_rows(app, bones).into_iter().enumerate().skip(1) {
                let y = row_y(app, layout, row);
                if !on_summary && (y < area.top() || y > area.bottom()) {
                    continue;
                }
                let (TrackRow::Bone(bone) | TrackRow::Channel(bone, _)) = kind else {
                    continue;
                };
                let channel = if let TrackRow::Channel(_, c) = kind { Some(c) } else { None };
                if let Some(track) = app.animation.tracks.get(&bone) {
                    for key in track.keys.iter().filter(|k| on_summary || channel.is_none_or(|c| k.sets(c))) {
                        let x = layout.x(key.frame as f32);
                        if x >= area.left() && x <= area.right() {
                            selected.insert((bone, key.frame));
                        }
                    }
                }
            }
            app.timeline.selected = selected;
            if released {
                app.timeline.drag = None;
            }
        }
        Some(Drag::Marker { .. }) => markers::drag(app, layout, mouse, released, double),
        Some(Drag::Strips(_)) => strips::drag(app, layout, mouse, released),
        _ => {}
    }
}

/// A key's diamond, or a square for one that holds.
pub(super) fn key_shape(shapes: &mut Vec<Shape>, center: Pos2, radius: f32, square: bool, fill: Color32) {
    let outline = Stroke::new(1.0, theme::window());
    if square {
        let rect = Rect::from_center_size(center, Vec2::splat(radius * 1.6));
        shapes.push(Shape::rect_filled(rect, 0.0, fill));
        shapes.push(Shape::rect_stroke(rect, 0.0, outline, StrokeKind::Outside));
    } else {
        let points = vec![
            center - vec2(0.0, radius),
            center + vec2(radius, 0.0),
            center + vec2(0.0, radius),
            center - vec2(radius, 0.0),
        ];
        shapes.push(Shape::convex_polygon(points, fill, outline));
    }
}

fn paint_tracks(app: &mut KayeApp, ui: &Ui, layout: &Layout2, bones: &[BoneId]) {
    let list = Rect::from_min_max(pos2(layout.side.left(), layout.area.top()), layout.side.max);
    ui.painter().rect_filled(layout.side, 0.0, theme::panel());
    let list_painter = ui.painter_at(list);
    let key_painter = ui.painter_at(layout.area);
    let full = list.union(layout.area);
    let row_painter = ui.painter_at(full);
    let rows = track_rows(app, bones);

    // The summary row sits first and collects every key in the rig.
    let center = row_y(app, layout, 0);
    let row_rect = |y: f32| Rect::from_center_size(pos2(full.center().x, y), vec2(full.width(), ROW_HEIGHT));
    row_painter.rect_filled(row_rect(center), 0.0, theme::header());
    list_painter.text(pos2(list.left() + NAME_X, center), Align2::LEFT_CENTER, "Summary", theme::strong_font(theme::TEXT_SIZE), theme::text());

    let mut shaded = false;
    for (row, kind) in rows.iter().copied().enumerate().skip(1) {
        let y = row_y(app, layout, row);
        let on_screen = y + ROW_HEIGHT >= full.top() && y - ROW_HEIGHT <= full.bottom();
        let bone = match kind {
            TrackRow::Bone(bone) => {
                shaded = !shaded;
                bone
            }
            TrackRow::Channel(bone, channel) => {
                if on_screen {
                    paint_channel_name(app, &list_painter, list, y, bone, channel);
                }
                continue;
            }
            TrackRow::Reference(index) => {
                if on_screen {
                    row_painter.rect_filled(row_rect(y), 0.0, Color32::from_black_alpha(28));
                    strips::paint_reference(app, &list_painter, &key_painter, layout, list, y, index);
                }
                continue;
            }
            TrackRow::Sound { index, lower: false } => {
                // Both rows at once, from the one on top.
                let middle = y + ROW_HEIGHT * 0.5;
                if middle + ROW_HEIGHT >= full.top() && middle - ROW_HEIGHT <= full.bottom() {
                    row_painter.rect_filled(row_rect(middle).expand2(vec2(0.0, ROW_HEIGHT * 0.5)), 0.0, Color32::from_black_alpha(28));
                    strips::paint_sound(app, &list_painter, &key_painter, layout, list, middle, index);
                }
                continue;
            }
            TrackRow::Sound { lower: true, .. } => continue,
            TrackRow::Markers => {
                if on_screen {
                    row_painter.rect_filled(row_rect(y), 0.0, Color32::from_black_alpha(28));
                    markers::paint_row(app, &list_painter, &key_painter, layout, list, y);
                }
                continue;
            }
            TrackRow::Summary => continue,
        };
        if !on_screen {
            continue;
        }
        let effect = crate::instances::owner(&app.scene, bone).filter(|_| app.scene.bones[bone].kind == crate::scene::BoneKind::Setting(crate::props::Prop::Enabled));
        let selected = app.is_bone_selected(bone) || effect.is_some_and(|e| app.is_bone_selected(e));
        if selected {
            row_painter.rect_filled(row_rect(y), 0.0, theme::selected_row());
        } else if shaded {
            row_painter.rect_filled(row_rect(y), 0.0, Color32::from_white_alpha(4));
        }
        if app.animation.tracks.contains_key(&bone) {
            let open = app.timeline.open_channels.contains(&bone);
            chrome::paint_caret(&list_painter, pos2(list.left() + 13.0, y), open, if selected { theme::ink() } else { theme::text_dim() });
        }
        list_painter.text(
            pos2(list.left() + NAME_X, y),
            Align2::LEFT_CENTER,
            &app.scene.bones[bone].name,
            theme::font(),
            if selected { theme::ink() } else { theme::text() },
        );
    }

    let mut kept = std::mem::take(&mut app.timeline.kept_waveforms);
    key_painter.add(strips::waveforms(app, ui.ctx(), &mut kept, layout, &rows));
    app.timeline.kept_waveforms = kept;

    // Keys and the bars between them only change when keys, the selection or the view do,
    // so playing back reuses them.
    let signature = keys_signature(app, layout, bones, &rows);
    let mut kept = std::mem::take(&mut app.timeline.kept);
    let shape = kept.shape(ui.ctx(), signature, |shapes| key_shapes(app, layout, bones, &rows, shapes));
    app.timeline.kept = kept;
    key_painter.add(shape);
}

/// Everything the keys' drawing depends on.
fn keys_signature(app: &KayeApp, layout: &Layout2, bones: &[BoneId], rows: &[TrackRow]) -> u64 {
    let mut s = Signature::new();
    s.add_rect(layout.area);
    s.add_f32(layout.start);
    s.add_f32(layout.end);
    s.add_f32(app.timeline.scroll);
    s.add_f32(app.settings.animation.key_size);
    for color in [theme::accent(), theme::ink(), theme::text(), theme::text_dim(), theme::window(), theme::extreme_key(), theme::breakdown_key()] {
        s.add_color(color);
    }
    for row in rows {
        match *row {
            TrackRow::Summary => s.add(0u8),
            TrackRow::Bone(bone) => s.add((1u8, bone)),
            TrackRow::Channel(bone, channel) => s.add((2u8, bone, channel)),
            TrackRow::Reference(index) => s.add((3u8, index)),
            TrackRow::Markers => s.add(4u8),
            TrackRow::Sound { index, lower } => s.add((5u8, index, lower)),
        }
    }
    for bone in bones {
        s.add(app.animation.tracks.get(bone).map_or(0, |t| t.keys.generation()));
        s.add(app.scene.bones[*bone].kind == crate::scene::BoneKind::Setting(crate::props::Prop::Enabled) && app.scene.bones[*bone].pose.pos.x > 0.5);
    }
    s.add((app.animation.start, app.animation.end));
    s.add_set(app.timeline.selected.iter());
    s.finish()
}

/// The keys of a track that can show between these frames, plus one on each side so a bar
/// running off the edge still draws.
fn keys_in_view<'a>(keys: &'a [Key], layout: &Layout2, pad: f32) -> &'a [Key] {
    let first = layout.frame_at(layout.area.left() - pad).floor() as FrameNumber;
    let last = layout.frame_at(layout.area.right() + pad).ceil() as FrameNumber;
    let start = keys.partition_point(|k| k.frame < first).saturating_sub(1);
    let end = (keys.partition_point(|k| k.frame <= last) + 1).min(keys.len());
    &keys[start..end.max(start)]
}

/// Leaves out a marker landing on the one just drawn, which would be hidden under it anyway.
/// Only happens once whole frames are narrower than a pixel.
struct Markers {
    last: Option<(f32, Color32, bool)>,
}

impl Markers {
    fn new() -> Self {
        Self { last: None }
    }

    fn add(&mut self, shapes: &mut Vec<Shape>, center: Pos2, radius: f32, square: bool, fill: Color32) {
        if self.last.is_some_and(|(x, f, s)| (center.x - x).abs() < 0.5 && f == fill && s == square) {
            return;
        }
        self.last = Some((center.x, fill, square));
        key_shape(shapes, center, radius, square, fill);
    }
}

/// Bars between keys, with neighbors of the same kind joined into one line.
fn add_bars(shapes: &mut Vec<Shape>, bars: impl Iterator<Item = (f32, f32, Stroke)>, y: f32) {
    let mut run: Option<(f32, f32, Stroke)> = None;
    for (a, b, stroke) in bars {
        run = match run {
            Some((start, end, s)) if s == stroke && (a - end).abs() < 0.01 => Some((start, b, s)),
            Some((start, end, s)) => {
                shapes.push(Shape::hline(start..=end, y, s));
                Some((a, b, stroke))
            }
            None => Some((a, b, stroke)),
        };
    }
    if let Some((start, end, s)) = run {
        shapes.push(Shape::hline(start..=end, y, s));
    }
}

/// A key's color, with `plain` for one that isn't marked as anything. Breakdowns are a little
/// smaller, so they still stand apart while they're picked.
fn key_look(kind: KeyKind, selected: bool, plain: Color32, size: f32) -> (Color32, f32) {
    let color = match kind {
        _ if selected => theme::accent(),
        KeyKind::Key => plain,
        KeyKind::Extreme => theme::extreme_key(),
        KeyKind::Breakdown => theme::breakdown_key(),
    };
    (color, if kind == KeyKind::Breakdown { size - 1.0 } else { size })
}

fn key_shapes(app: &KayeApp, layout: &Layout2, bones: &[BoneId], rows: &[TrackRow], shapes: &mut Vec<Shape>) {
    let size = app.settings.animation.key_size;
    let pad = size * 2.0;
    let area = layout.area;
    // Every keyed frame on screen, whether all its keys are picked, and what they're for when
    // that's the same for all of them.
    let center = row_y(app, layout, 0);
    let mut frames: std::collections::BTreeMap<FrameNumber, (bool, KeyKind)> = std::collections::BTreeMap::new();
    for bone in bones {
        let Some(track) = app.animation.tracks.get(bone) else {
            continue;
        };
        for key in keys_in_view(&track.keys, layout, pad) {
            let (selected, kind) = frames.entry(key.frame).or_insert((true, key.kind));
            *selected &= app.timeline.selected.contains(&(*bone, key.frame));
            if *kind != key.kind {
                *kind = KeyKind::Key;
            }
        }
    }
    let mut markers = Markers::new();
    for (frame, (selected, kind)) in frames {
        let (fill, size) = key_look(kind, selected, theme::text_dim(), size - 1.0);
        markers.add(shapes, pos2(layout.x(frame as f32), center), size, false, fill);
    }

    for (row, kind) in rows.iter().copied().enumerate().skip(1) {
        let y = row_y(app, layout, row);
        if y + ROW_HEIGHT < area.top() || y - ROW_HEIGHT > area.bottom() {
            continue;
        }
        let (bone, channel) = match kind {
            TrackRow::Bone(bone) => (bone, None),
            TrackRow::Channel(bone, channel) => (bone, Some(channel)),
            TrackRow::Summary | TrackRow::Reference(_) | TrackRow::Sound { .. } | TrackRow::Markers => continue,
        };
        if channel.is_none() && app.scene.bones[bone].kind == crate::scene::BoneKind::Setting(crate::props::Prop::Enabled) {
            on_bars(app, layout, bone, y, shapes);
        }
        let Some(track) = app.animation.tracks.get(&bone) else {
            continue;
        };
        let keys = keys_in_view(&track.keys, layout, pad);
        let mut markers = Markers::new();
        match channel {
            None => {
                let bars = keys.windows(2).map(|pair| {
                    // A solid bar means the pose holds still between these keys.
                    let still = pair[0].pose.approx_eq(pair[1].pose) || pair[0].easing.style == EaseStyle::Constant;
                    let width = if still { 3.0 } else { 1.0 };
                    (layout.x(pair[0].frame as f32), layout.x(pair[1].frame as f32), Stroke::new(width, Color32::from_white_alpha(28)))
                });
                add_bars(shapes, bars, y);
                for key in keys {
                    let (fill, size) = key_look(key.kind, app.timeline.selected.contains(&(bone, key.frame)), theme::ink(), size);
                    markers.add(shapes, pos2(layout.x(key.frame as f32), y), size, key.easing.style == EaseStyle::Constant, fill);
                }
            }
            Some(channel) => {
                // The channel's keys are only the ones that set it, so a bar can skip keys
                // that don't, and has to start from the last one before the view.
                let all = &track.keys[..];
                let first = keys.first().map_or(0, |k| all.partition_point(|a| a.frame < k.frame));
                let before = all[..first].iter().rev().find(|k| k.sets(channel));
                let last = keys.last().map_or(0, |k| all.partition_point(|a| a.frame <= k.frame));
                let after = all[last..].iter().find(|k| k.sets(channel));
                let set: Vec<&Key> = before.into_iter().chain(keys.iter().filter(|k| k.sets(channel))).chain(after).collect();
                let bars = set.windows(2).map(|pair| (layout.x(pair[0].frame as f32), layout.x(pair[1].frame as f32), Stroke::new(1.0, Color32::from_white_alpha(20))));
                add_bars(shapes, bars, y);
                for key in set {
                    let (fill, size) = key_look(key.kind, app.timeline.selected.contains(&(bone, key.frame)), theme::text(), size - 1.0);
                    markers.add(shapes, pos2(layout.x(key.frame as f32), y), size, key.easing.style == EaseStyle::Constant, fill);
                }
            }
        }
    }
}

/// Where an effect or a light is switched on, as a bar behind its keys.
fn on_bars(app: &KayeApp, layout: &Layout2, bone: BoneId, y: f32, shapes: &mut Vec<Shape>) {
    let (start, end) = (app.animation.start as f32, app.animation.end as f32);
    let mut bar = |from: f32, to: f32| {
        let (left, right) = (layout.x(from.max(start)).max(layout.area.left()), layout.x(to.min(end)).min(layout.area.right()));
        if right > left {
            shapes.push(Shape::rect_filled(Rect::from_min_max(pos2(left, y - 5.0), pos2(right, y + 5.0)), 2.0, theme::modifier_icon().gamma_multiply(0.35)));
        }
    };
    let on = |key: &Key| key.pose.pos.x > 0.5;
    let Some(track) = app.animation.tracks.get(&bone).filter(|t| !t.keys.is_empty()) else {
        if app.scene.bones[bone].pose.pos.x > 0.5 {
            bar(start, end);
        }
        return;
    };
    // It's as its first key says until then, and as the last one says after.
    let mut from = on(&track.keys[0]).then_some(start);
    for key in track.keys.iter() {
        match (from, on(key)) {
            (Some(since), false) => {
                bar(since, key.frame as f32);
                from = None;
            }
            (None, true) => from = Some(key.frame as f32),
            _ => {}
        }
    }
    if let Some(since) = from {
        bar(since, end);
    }
}

/// One channel open under its bone: its name beside the keys that set it.
fn paint_channel_name(app: &KayeApp, list_painter: &egui::Painter, list: Rect, y: f32, bone: BoneId, channel: usize) {
    list_painter.hline(list.left() + NAME_X..=list.right(), y - ROW_HEIGHT * 0.5, Stroke::new(1.0, Color32::from_white_alpha(6)));
    let swatch = Rect::from_center_size(pos2(list.left() + 32.0, y), vec2(3.0, 11.0));
    list_painter.rect_filled(swatch, 1.0, graph::channel_color(channel));
    list_painter.text(pos2(list.left() + 40.0, y), Align2::LEFT_CENTER, graph::channel_name(app, bone, channel), theme::small_font(), theme::text_dim());
}

/// Shows and edits how a span eases, inside `area`.
pub(super) fn easing_editor(app: &mut KayeApp, ui: &mut Ui, area: Rect) {
    let targets = app.easing_targets();
    let Some(easing) = targets.first().and_then(|(b, f)| app.animation.key_at(*b, *f)).map(|k| k.easing) else {
        return;
    };
    // Square plot with room above and below, since Back and Elastic overshoot.
    let size = (area.height() - 14.0).min(area.width() - 20.0).max(20.0);
    let plot = Rect::from_center_size(area.center(), Vec2::splat(size));
    let to_screen = |x: f32, y: f32| {
        pos2(
            plot.left() + x * plot.width(),
            plot.bottom() - (y + 0.25) / 1.5 * plot.height(),
        )
    };
    let from_screen = |p: Pos2| {
        (
            ((p.x - plot.left()) / plot.width()).clamp(0.0, 1.0),
            ((plot.bottom() - p.y) / plot.height() * 1.5 - 0.25).clamp(-0.25, 1.25),
        )
    };
    let painter = ui.painter_at(area);
    painter.rect_filled(plot, 2.0, theme::panel_deep());
    let (zero, one) = (to_screen(0.0, 0.0), to_screen(1.0, 1.0));
    let faint = Stroke::new(1.0, theme::field());
    painter.hline(plot.x_range(), zero.y, faint);
    painter.hline(plot.x_range(), one.y, faint);
    painter.vline(zero.x, plot.y_range(), faint);
    painter.vline(one.x, plot.y_range(), faint);
    painter.line_segment([zero, one], Stroke::new(1.0, Color32::from_white_alpha(14)));

    if easing.style == EaseStyle::Custom {
        let [x1, y1, x2, y2] = easing.handles;
        let (p1, p2) = (to_screen(x1, y1), to_screen(x2, y2));
        let arm = Stroke::new(1.0, theme::text_faint());
        painter.line_segment([zero, p1], arm);
        painter.line_segment([one, p2], arm);
    }
    let curve: Vec<Pos2> = (0..=80)
        .map(|i| {
            let t = i as f32 / 80.0;
            to_screen(t, easing.apply(t).clamp(-0.25, 1.25))
        })
        .collect();
    painter.add(Shape::line(curve, Stroke::new(1.8, theme::accent())));

    if easing.style != EaseStyle::Custom {
        return;
    }
    let [x1, y1, x2, y2] = easing.handles;
    let mut handles = [(x1, y1), (x2, y2)];
    let mut changed = false;
    let mut started = false;
    let mut stopped = false;
    for (i, handle) in handles.iter_mut().enumerate() {
        let center = to_screen(handle.0, handle.1);
        let hit = Rect::from_center_size(center, Vec2::splat(16.0));
        let response = ui.interact(hit, ui.scope_id().with(("bezier_handle", i)), Sense::drag());
        started |= response.drag_started();
        stopped |= response.drag_stopped();
        if response.dragged() {
            if let Some(pos) = response.interact_pointer_pos() {
                *handle = from_screen(pos);
                changed = true;
            }
        }
        let fill = if response.hovered() || response.dragged() { theme::accent_soft() } else { theme::ink() };
        painter.circle(center, 4.0, fill, Stroke::new(1.0, theme::window()));
    }
    if started && app.timeline.easing_before.is_none() {
        app.commit_open_edits();
        app.timeline.easing_before = Some(app.animation.clone());
    }
    if changed {
        let handles = [handles[0].0, handles[0].1, handles[1].0, handles[1].1];
        for (bone, frame) in &targets {
            if let Some(track) = app.animation.tracks.get_mut(bone) {
                if let Some(key) = track.keys.iter_mut().find(|k| k.frame == *frame) {
                    key.easing.handles = handles;
                }
            }
        }
        app.show_frame();
    }
    if stopped {
        if let Some(before) = app.timeline.easing_before.take() {
            if before != app.animation {
                app.history.push_edit("Edit easing", Vec::new(), before, app.animation.clone());
            }
        }
    }
}

/// What a right click landed on, remembered while its menu stays open.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MenuTarget {
    Keys,
    Empty(FrameNumber),
    Ruler(FrameNumber),
    Reference(u64),
    /// A sound, and the strip of it that was clicked.
    Sound(u64, Option<usize>),
    Marker(usize),
}

fn context_menus(app: &mut KayeApp, layout: &Layout2, response: &egui::Response) {
    if app.suppress_menu || follows_mouse(app) {
        return;
    }
    if response.secondary_clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            let frame = layout.frame_at(pos.x).round() as FrameNumber;
            let bones = focused_bones(app);
            let rows = track_rows(app, &bones);
            let row = hit_row(app, layout, pos.y, rows.len()).map(|r| rows[r]).filter(|_| app.bottom_tab == BottomTab::Timeline && !layout.ruler.contains(pos));
            let on_strip = row.and_then(|row| strips::menu_at(app, layout, &bones, row, pos));
            let on_marker = (row == Some(TrackRow::Markers)).then(|| markers::hit(app, &response.ctx, layout, pos)).flatten();
            app.timeline.menu = if layout.ruler.contains(pos) {
                MenuTarget::Ruler(frame)
            } else if let Some(target) = on_strip {
                target
            } else if let Some(index) = on_marker {
                app.timeline.marker = app.animation.shown.map(|clip| (clip, index));
                app.timeline.selected.clear();
                MenuTarget::Marker(index)
            } else {
                let hit = match app.bottom_tab {
                    BottomTab::Timeline => keys_at(app, layout, &focused_bones(app), pos),
                    BottomTab::Graph => graph::keys_at(app, layout, pos),
                };
                let rows = track_rows(app, &focused_bones(app));
                app.timeline.menu_channel = match (app.bottom_tab, hit_row(app, layout, pos.y, rows.len()).map(|r| rows[r])) {
                    (BottomTab::Timeline, Some(TrackRow::Channel(_, channel))) => Some(channel),
                    _ => None,
                };
                if hit.is_empty() {
                    MenuTarget::Empty(frame)
                } else {
                    // Right clicking an unselected key means that key, as elsewhere.
                    if !hit.iter().all(|k| app.timeline.selected.contains(k)) {
                        app.timeline.selected = hit.into_iter().collect();
                    }
                    MenuTarget::Keys
                }
            };
        }
    }
    response.context_menu(|ui| {
        chrome::menu_rows(ui);
        match app.timeline.menu {
            MenuTarget::Keys => key_menu(app, ui),
            MenuTarget::Empty(frame) => empty_menu(app, ui, frame),
            MenuTarget::Ruler(frame) => ruler_menu(app, ui, frame),
            MenuTarget::Reference(id) => strips::reference_menu(app, ui, id),
            MenuTarget::Sound(id, place) => strips::sound_menu(app, ui, id, place),
            MenuTarget::Marker(index) => markers::menu(app, ui, index),
        }
    });
}

/// What the picked keys are for. Nothing is marked when they're not all the same.
pub fn key_types(app: &mut KayeApp, ui: &mut Ui) {
    let mut kinds = app.timeline.selected.iter().filter_map(|(b, f)| app.animation.key_at(*b, *f)).map(|k| k.kind);
    let current = kinds.next().filter(|first| kinds.all(|kind| kind == *first));
    for kind in KeyKind::ALL {
        if chrome::pick(ui, kind.label(), current == Some(kind)) {
            app.set_key_kind(kind);
        }
    }
}

fn key_menu(app: &mut KayeApp, ui: &mut Ui) {
    let targets = app.easing_targets();
    let current = targets.first().and_then(|(b, f)| app.animation.key_at(*b, *f)).map(|k| k.easing).unwrap_or_default();

    chrome::menu(ui, "Interpolation", |ui| {
        for style in [EaseStyle::Bezier, EaseStyle::Linear, EaseStyle::Constant, EaseStyle::Custom] {
            if chrome::pick(ui, style.label(), current.style == style) {
                app.modify_easing(&targets, |e| e.style = style);
            }
        }
    });
    chrome::menu(ui, "Easing", |ui| {
        for style in EaseStyle::ALL.into_iter().filter(|s| s.has_direction()) {
            chrome::menu(ui, style.label(), |ui| {
                for direction in EaseDirection::ALL {
                    if chrome::pick(ui, direction.label(), current.style == style && current.direction == direction) {
                        app.modify_easing(&targets, |e| {
                            e.style = style;
                            e.direction = direction;
                        });
                    }
                }
            });
        }
    });
    chrome::menu(ui, "Handle Type", |ui| {
        for handle in HandleType::ALL {
            if chrome::pick(ui, handle.label(), current.handle_type == handle) {
                app.set_handle_kind(HandleKind::Auto(handle));
            }
        }
        ui.separator();
        if chrome::pick(ui, "Aligned", false) {
            app.set_handle_kind(HandleKind::Aligned);
        }
        if chrome::pick(ui, "Free", false) {
            app.set_handle_kind(HandleKind::Free);
        }
    });
    chrome::menu(ui, "Key Type", |ui| key_types(app, ui));
    ui.separator();
    if ui.add(Button::new("Jump to Key")).clicked() {
        if let Some((_, frame)) = targets.first() {
            app.pause();
            app.set_frame(*frame as f32);
        }
        ui.close();
    }
    if ui.add(Button::new("Duplicate to Playhead").shortcut_text(app.key_text(Action::DuplicateKeys))).clicked() {
        app.duplicate_selected_keys();
        ui.close();
    }
    if ui.add(Button::new("Copy").shortcut_text(app.key_text(Action::CopyPose))).clicked() {
        app.copy_keys(ui.ctx());
        ui.close();
    }
    if ui.add_enabled(!app.key_clipboard.is_empty(), Button::new("Paste to Playhead").shortcut_text(app.key_text(Action::PastePose))).clicked() {
        app.paste_keys();
        ui.close();
    }
    if ui.add_enabled(!app.key_clipboard.is_empty(), Button::new("Paste Mirrored to Playhead").shortcut_text(app.key_text(Action::PasteMirrored))).clicked() {
        app.paste_keys_mirrored();
        ui.close();
    }
    if ui.add(Button::new("Mirror").shortcut_text(app.key_text(Action::MirrorPose))).clicked() {
        app.mirror_selected_keys();
        ui.close();
    }
    if ui.add(Button::new("Scale").shortcut_text(app.key_text(Action::ScaleKeys))).clicked() {
        app.scale_selected_keys();
        ui.close();
    }
    if ui.add_enabled(targets.len() > 1, Button::new("Clean Up")).clicked() {
        app.clean_up_keys(&targets);
        ui.close();
    }
    if ui.add(Button::new("Delete").shortcut_text(app.key_text(Action::DeleteSelectedKeys))).clicked() {
        app.delete_selected_keys();
        ui.close();
    }
    if let Some(channel) = app.timeline.menu_channel {
        let bone = targets.first().map(|(b, _)| *b);
        let name = bone.map_or("", |b| graph::channel_name(app, b, channel));
        if ui.button(format!("Delete {name} Only")).clicked() {
            app.delete_selected_channel(channel);
            ui.close();
        }
    }
}

fn empty_menu(app: &mut KayeApp, ui: &mut Ui, frame: FrameNumber) {
    let can_key = !app.key_targets().is_empty();
    if ui.add_enabled(can_key, Button::new("Insert Keyframe Here")).clicked() {
        app.pause();
        app.set_frame(frame as f32);
        app.insert_key();
        ui.close();
    }
    if ui.add_enabled(!app.key_clipboard.is_empty(), Button::new("Paste Keys Here").shortcut_text(app.key_text(Action::PastePose))).clicked() {
        app.pause();
        app.set_frame(frame as f32);
        app.paste_keys();
        ui.close();
    }
    if ui.add_enabled(!app.key_clipboard.is_empty(), Button::new("Paste Mirrored Keys Here").shortcut_text(app.key_text(Action::PasteMirrored))).clicked() {
        app.pause();
        app.set_frame(frame as f32);
        app.paste_keys_mirrored();
        ui.close();
    }
    add_marker_here(app, ui, frame);
    if ui.button("Select All Keys").clicked() {
        let bones = focused_bones(app);
        app.timeline.selected = bones
            .iter()
            .filter_map(|b| app.animation.tracks.get(b).map(|t| (b, t)))
            .flat_map(|(b, t)| t.keys.iter().map(|k| (*b, k.frame)))
            .collect();
        ui.close();
    }
    ui.separator();
    if ui.button("Fit View").clicked() {
        fit_view(app);
        ui.close();
    }
}

fn add_marker_here(app: &mut KayeApp, ui: &mut Ui, frame: FrameNumber) {
    if ui.add_enabled(app.animation.shown.is_some(), Button::new("Add Marker Here").shortcut_text(app.key_text(Action::AddMarker))).clicked() {
        app.pause();
        app.set_frame(frame as f32);
        app.add_marker();
        ui.close();
    }
}

fn ruler_menu(app: &mut KayeApp, ui: &mut Ui, frame: FrameNumber) {
    if ui.button("Jump Here").clicked() {
        app.pause();
        app.set_frame(frame as f32);
        ui.close();
    }
    ui.separator();
    if ui.add_enabled(frame < app.animation.end, Button::new("Set Start Here")).clicked() {
        app.edit_animation("Set start", |a| a.start = frame);
        ui.close();
    }
    if ui.add_enabled(frame > app.animation.start && !app.settings.animation.smart_timeline, Button::new("Set End Here")).clicked() {
        app.edit_animation("Set end", |a| a.end = frame);
        ui.close();
    }
    ui.separator();
    for (name, action, insert) in [("Insert Frames Here", Action::InsertFrames, true), ("Remove Frames Here", Action::RemoveFrames, false)] {
        if chrome::item(ui, name, &app.key_text(action), app.focused_rig().is_some()) {
            app.pause();
            app.set_frame(frame as f32);
            app.change_frames(insert);
        }
    }
    ui.separator();
    chrome::preview_items(app, ui);
    ui.separator();
    add_marker_here(app, ui, frame);
    ui.separator();
    if ui.button("Fit View").clicked() {
        fit_view(app);
        ui.close();
    }
}
