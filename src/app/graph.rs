//! The Graph Editor: every channel of the selected bones as a curve to grab. Keys move
//! in time and value, and handles shape how motion speeds up and slows down around
//! them. Everything dragged here can also be typed into the inspector on the right.

use std::collections::{BTreeMap, HashSet};

use egui::{Align2, Color32, DragValue, FontId, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder, Vec2, pos2, vec2};

use super::icons::{self, Icon};
use super::kept::{Kept, Signature};
use super::timeline::{KEY_PICK, Layout2, ROW_HEIGHT, easing_editor, key_shape};
use super::{HandleKind, KayeApp, chrome, theme};
use crate::animation::{Animation, CHANNEL_NAMES, CHANNELS, EaseStyle, FrameNumber, HandleType, KeyId, Track, VALUE_CHANNEL, angles_near};
use crate::gizmo::axis_colors;
use crate::modifiers::ModifierKind;
use crate::scene::{BoneId, BoneKind};

pub const CHANNEL_WIDTH: f32 = 176.0;
pub const INSPECTOR_WIDTH: f32 = 204.0;
const VALUE_TICK_SPACING: f32 = 30.0;
const HANDLE_RADIUS: f32 = 3.5;
const CURVE_COLUMN: f32 = 2.0;
/// How far the mouse goes before a press on a key or handle starts moving it. Without this,
/// a plain click could change a curve.
const DRAG_START: f32 = 4.0;
/// Curves leave this much room above and below when fitted.
const FIT_MARGIN: f32 = 0.12;
const MIN_SPAN: f32 = 0.05;
const MAX_SPAN: f32 = 100_000.0;

/// Which part of a key on a curve.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Grip {
    Key,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Point {
    pub bone: BoneId,
    pub frame: FrameNumber,
    pub channel: usize,
    pub grip: Grip,
}

impl Point {
    fn key(bone: BoneId, frame: FrameNumber, channel: usize) -> Self {
        Self { bone, frame, channel, grip: Grip::Key }
    }
}

enum GraphDrag {
    Keys {
        start: Pos2,
        before: Animation,
        points: Vec<Point>,
        moved: (FrameNumber, f32),
    },
    Handle {
        point: Point,
        start: Pos2,
        /// From the mouse to the handle's middle, so it isn't pulled over to the mouse.
        grab: Vec2,
        before: Animation,
    },
    Box {
        anchor: Pos2,
        base: HashSet<Point>,
    },
}

pub struct GraphState {
    /// The values at the plot's bottom and top.
    low: f32,
    high: f32,
    hidden: HashSet<(BoneId, usize)>,
    /// Every point selected on the bones being shown.
    pub selected: HashSet<Point>,
    /// The point the inspector shows.
    pub active: Option<Point>,
    drag: Option<GraphDrag>,
    /// The mouse has gone far enough since the press for it to be a drag.
    moving: bool,
    /// The bones the view was last set up for, active one first.
    bones: Vec<BoneId>,
    /// The curves as last drawn, see `kept.rs`.
    kept: Kept,
}

impl GraphState {
    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }
}

impl Default for GraphState {
    fn default() -> Self {
        Self {
            low: -90.0,
            high: 90.0,
            hidden: HashSet::new(),
            selected: HashSet::new(),
            active: None,
            drag: None,
            moving: false,
            bones: Vec::new(),
            kept: Kept::default(),
        }
    }
}

/// Maps between values and the plot's height.
#[derive(Clone, Copy)]
struct Plot {
    rect: Rect,
    low: f32,
    high: f32,
}

impl Plot {
    fn new(app: &KayeApp, layout: &Layout2) -> Self {
        Self { rect: layout.area, low: app.timeline.graph.low, high: app.timeline.graph.high }
    }

    fn y(&self, value: f32) -> f32 {
        self.rect.bottom() - (value - self.low) / (self.high - self.low) * self.rect.height()
    }

    fn value_at(&self, y: f32) -> f32 {
        self.low + (self.rect.bottom() - y) / self.rect.height() * (self.high - self.low)
    }

    /// How much value is drawn as long as one frame is.
    fn value_per_frame(&self, layout: &Layout2) -> f32 {
        (layout.x(1.0) - layout.x(0.0)) * (self.high - self.low) / self.rect.height()
    }
}

pub(super) fn channel_color(channel: usize) -> Color32 {
    match channel {
        VALUE_CHANNEL => theme::ink(),
        c => axis_colors()[c % 3],
    }
}

/// Bones with an extra number have a seventh channel.
fn value_name(app: &KayeApp, bone: BoneId) -> Option<&'static str> {
    match app.scene.bones[bone].kind {
        BoneKind::Camera => Some("Field of View"),
        BoneKind::IkTarget | BoneKind::LookTarget | BoneKind::Shake | BoneKind::Dial => Some("Influence"),
        BoneKind::Effect(effect) => effect.settings().iter().find(|s| s.channel == VALUE_CHANNEL).map(|s| s.name),
        _ => app.scene.modifiers.iter().any(|m| m.influence_bone() == Some(bone)).then_some("Influence"),
    }
}

pub(super) fn channel_name(app: &KayeApp, bone: BoneId, channel: usize) -> &'static str {
    if let BoneKind::Effect(effect) = app.scene.bones[bone].kind {
        return effect.settings().iter().find(|s| s.channel == channel).map_or("", |s| s.name);
    }
    if let BoneKind::LightSetting(setting) = app.scene.bones[bone].kind {
        return if setting.width() == 1 { setting.label() } else { ["Red", "Green", "Blue"].get(channel).copied().unwrap_or("") };
    }
    if app.scene.bones[bone].kind == BoneKind::Dial && channel == 0 {
        return "Along Path";
    }
    match CHANNEL_NAMES.get(channel) {
        Some(name) => name,
        None => value_name(app, bone).unwrap_or(""),
    }
}

/// The channels worth showing. Where a control is that's only there for its numbers means
/// nothing, apart from the ones it keeps something else in.
pub(super) fn channels(app: &KayeApp, bone: BoneId) -> Vec<usize> {
    match app.scene.bones[bone].kind {
        BoneKind::Effect(effect) => effect.settings().iter().map(|s| s.channel).collect(),
        BoneKind::LightSetting(setting) => (0..setting.width()).collect(),
        BoneKind::Lighting => Vec::new(),
        BoneKind::Shake => vec![VALUE_CHANNEL],
        BoneKind::Dial => {
            let along = app.scene.modifiers.iter().any(|m| matches!(m.kind, ModifierKind::Mover(mover) if mover.control == bone && mover.does.index() == crate::movers::PATH));
            if along { vec![0, VALUE_CHANNEL] } else { vec![VALUE_CHANNEL] }
        }
        _ => (0..if value_name(app, bone).is_some() { CHANNELS } else { VALUE_CHANNEL }).collect(),
    }
}

fn visible_channels(app: &KayeApp, bone: BoneId) -> Vec<usize> {
    channels(app, bone).into_iter().filter(|c| !app.timeline.graph.hidden.contains(&(bone, *c))).collect()
}

/// A bone's channels at this moment, from its live pose.
fn live_channels(app: &KayeApp, bone: BoneId) -> [f32; CHANNELS] {
    let b = &app.scene.bones[bone];
    let (p, r) = (b.pose.pos, angles_near(b.pose.rot, [0.0; 3]));
    [p.x, p.y, p.z, r[0], r[1], r[2], b.value]
}

/// A key's left handle only matters if the span arriving at it is a curve, and its
/// right handle only if the span leaving it is.
fn handle_shown(track: &Track, index: usize, grip: Grip) -> bool {
    match grip {
        Grip::Key => true,
        Grip::Left => index > 0 && track.keys[index - 1].easing.style == EaseStyle::Bezier,
        Grip::Right => index + 1 < track.keys.len() && track.keys[index].easing.style == EaseStyle::Bezier,
    }
}

/// A point on screen, and the key it belongs to.
struct Marker {
    point: Point,
    pos: Pos2,
    key: Pos2,
}

/// Every point that can be grabbed: all keys, plus the handles of selected keys.
fn markers(app: &KayeApp, layout: &Layout2, plot: &Plot) -> Vec<Marker> {
    let selected = &app.timeline.graph.selected;
    let mut out = Vec::new();
    // Keys well off to the side can't be seen or clicked, unless their handles reach in.
    let (left, right) = (layout.area.left() - 60.0, layout.area.right() + 60.0);
    for &bone in &app.timeline.graph.bones {
        let Some(track) = app.animation.tracks.get(&bone) else {
            continue;
        };
        let curves = app.animation.curves_of(&app.scene, bone, track);
        for channel in visible_channels(app, bone) {
            for (index, key) in track.keys.iter().enumerate() {
                let point = &curves.points()[channel][index];
                let at = |offset: [f32; 2]| pos2(layout.x(key.frame as f32 + offset[0]), plot.y(point.value + offset[1]));
                let pos = at([0.0, 0.0]);
                let open = !selected.is_empty() && [Grip::Key, Grip::Left, Grip::Right].iter().any(|grip| selected.contains(&Point { bone, frame: key.frame, channel, grip: *grip }));
                if !open && (pos.x < left || pos.x > right) {
                    continue;
                }
                if open {
                    for (grip, offset) in [(Grip::Left, point.left), (Grip::Right, point.right)] {
                        if handle_shown(track, index, grip) {
                            out.push(Marker { point: Point { bone, frame: key.frame, channel, grip }, pos: at(offset), key: pos });
                        }
                    }
                }
                out.push(Marker { point: Point::key(bone, key.frame, channel), pos, key: pos });
            }
        }
    }
    out
}

/// What's under the mouse, and how far off its middle. Handles go first, except where one or
/// the mouse is on the key itself. Keys a frame or two apart have their handles that close, and
/// going for the key would bend its curve instead of moving it.
fn hit(app: &KayeApp, layout: &Layout2, plot: &Plot, pos: Pos2) -> Option<(Point, Vec2)> {
    let all = markers(app, layout, plot);
    let clear = |m: &&Marker| [m.pos, pos].iter().all(|p| p.distance(m.key) > app.settings.animation.key_size);
    let closest = |handles: bool| {
        all.iter()
            .filter(|m| (m.point.grip != Grip::Key) == handles && (!handles || clear(m)))
            .map(|m| (m.point, m.pos - pos))
            .filter(|(_, off)| off.length() <= KEY_PICK)
            .min_by(|a, b| a.1.length().total_cmp(&b.1.length()))
    };
    closest(true).or_else(|| closest(false))
}

/// The timeline's selection follows the graph's, so its menus and Delete act on it.
fn sync_keys(app: &mut KayeApp) {
    app.timeline.selected = app.timeline.graph.selected.iter().map(|p| (p.bone, p.frame)).collect();
}

/// Sets the plot's height to fit what's visible.
pub fn fit_values(app: &mut KayeApp) {
    let (mut low, mut high) = (f32::INFINITY, f32::NEG_INFINITY);
    let mut include = |value: f32| {
        low = low.min(value);
        high = high.max(value);
    };
    for bone in app.curve_bones() {
        let channels = visible_channels(app, bone);
        match app.animation.tracks.get(&bone) {
            Some(track) => {
                let curves = app.animation.curves_of(&app.scene, bone, track);
                for channel in &channels {
                    for (index, point) in curves.points()[*channel].iter().enumerate() {
                        include(point.value);
                        for (grip, offset) in [(Grip::Left, point.left), (Grip::Right, point.right)] {
                            if handle_shown(track, index, grip) {
                                include(point.value + offset[1]);
                            }
                        }
                    }
                }
            }
            None => {
                let live = live_channels(app, bone);
                channels.iter().for_each(|c| include(live[*c]));
            }
        }
    }
    if !low.is_finite() {
        return;
    }
    let span = (high - low).max(2.0);
    let middle = (high + low) * 0.5;
    let graph = &mut app.timeline.graph;
    graph.low = middle - span * (0.5 + FIT_MARGIN);
    graph.high = middle + span * (0.5 + FIT_MARGIN);
}

/// Switching to the tab brings along keys picked on the timeline.
pub fn opened(app: &mut KayeApp) {
    let bones = app.curve_bones();
    let mut selected = HashSet::new();
    for (bone, frame) in app.timeline.selected.iter().filter(|(b, _)| bones.contains(b)) {
        selected.extend(visible_channels(app, *bone).into_iter().map(|c| Point::key(*bone, *frame, c)));
    }
    let graph = &mut app.timeline.graph;
    // Noted as what's showing, or the first frame would take these for another bone's
    // and let them go.
    graph.bones = bones;
    graph.selected = selected;
    graph.active = None;
    graph.drag = None;
    fit_values(app);
}

/// Drops points whose keys have gone, after undo for example.
pub fn prune(app: &mut KayeApp) {
    let animation = &app.animation;
    let exists = |p: &Point| animation.key_at(p.bone, p.frame).is_some();
    let graph = &mut app.timeline.graph;
    graph.selected.retain(exists);
    if graph.active.is_some_and(|p| !exists(&p)) {
        graph.active = None;
    }
}

/// The channels picked on the graph, for Handle Type.
pub fn picked_channels(app: &KayeApp) -> Vec<(KeyId, usize)> {
    let mut picked: Vec<(KeyId, usize)> = app.timeline.graph.selected.iter().map(|p| ((p.bone, p.frame), p.channel)).collect();
    picked.sort_unstable();
    picked.dedup();
    picked
}

/// Puts a graph drag back as it was. Returns true when there was one to cancel.
pub fn cancel_drag(app: &mut KayeApp) -> bool {
    match app.timeline.graph.drag.take() {
        Some(GraphDrag::Keys { before, points, moved, .. }) => {
            app.animation = before;
            let graph = &mut app.timeline.graph;
            graph.selected = points.into_iter().collect();
            graph.active = graph.active.map(|p| Point { frame: p.frame - moved.0, ..p });
            app.show_frame();
            sync_keys(app);
            true
        }
        Some(GraphDrag::Handle { before, .. }) => {
            app.animation = before;
            app.show_frame();
            true
        }
        Some(GraphDrag::Box { base, .. }) => {
            app.timeline.graph.selected = base;
            true
        }
        None => false,
    }
}

/// The keys a right click means, selecting the point it landed on.
pub(super) fn keys_at(app: &mut KayeApp, layout: &Layout2, pos: Pos2) -> Vec<KeyId> {
    let plot = Plot::new(app, layout);
    let Some((point, _)) = hit(app, layout, &plot, pos) else {
        return Vec::new();
    };
    let graph = &mut app.timeline.graph;
    if !graph.selected.contains(&point) {
        graph.selected = [point].into_iter().collect();
    }
    graph.active = Some(point);
    sync_keys(app);
    vec![(point.bone, point.frame)]
}

/// Zooming and panning the value axis. Time is shared with the timeline.
pub(super) fn navigate(app: &mut KayeApp, ui: &mut Ui, layout: &Layout2, response: &egui::Response) {
    let (zoom, delta) = ui.input(|i| (i.zoom_delta(), i.pointer.delta()));
    let graph = &mut app.timeline.graph;
    if let Some(pos) = response.hover_pos().filter(|p| layout.area.contains(*p)) {
        if zoom != 1.0 {
            let plot = Plot { rect: layout.area, low: graph.low, high: graph.high };
            let at = plot.value_at(pos.y);
            let span = ((graph.high - graph.low) / zoom).clamp(MIN_SPAN, MAX_SPAN);
            let share = (at - graph.low) / (graph.high - graph.low);
            graph.low = at - span * share;
            graph.high = graph.low + span;
        }
    }
    if response.dragged_by(egui::PointerButton::Middle) {
        let shift = delta.y * (graph.high - graph.low) / layout.area.height().max(1.0);
        graph.low += shift;
        graph.high += shift;
    }
}

pub(super) fn input(app: &mut KayeApp, ui: &mut Ui, layout: &Layout2, response: &egui::Response) {
    let bones = app.curve_bones();
    if app.timeline.graph.bones != bones {
        let graph = &mut app.timeline.graph;
        graph.bones = bones;
        graph.selected.clear();
        graph.active = None;
        graph.drag = None;
        fit_values(app);
    }
    let plot = Plot::new(app, layout);
    let (pressed, released, mouse, modifiers) = ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_released(), i.pointer.latest_pos(), i.modifiers));

    if pressed && app.timeline.graph.drag.is_none() && !app.timeline.is_dragging() {
        if let Some(pos) = response.hover_pos().filter(|p| layout.area.contains(*p)) {
            press(app, layout, &plot, pos, modifiers.shift);
        }
    }
    let Some(mouse) = mouse else {
        return;
    };
    let graph = &mut app.timeline.graph;
    if let Some(GraphDrag::Keys { start, .. } | GraphDrag::Handle { start, .. }) = &graph.drag {
        graph.moving |= start.distance(mouse) >= DRAG_START;
    }
    match &graph.drag {
        Some(GraphDrag::Keys { .. }) if graph.moving => drag_keys(app, layout, &plot, mouse, modifiers.shift),
        Some(GraphDrag::Handle { .. }) if graph.moving => drag_handle(app, layout, &plot, mouse, modifiers.alt),
        Some(GraphDrag::Box { .. }) => drag_box(app, layout, &plot, mouse),
        _ => {}
    }
    if released {
        release(app);
    }
}

fn press(app: &mut KayeApp, layout: &Layout2, plot: &Plot, pos: Pos2, shift: bool) {
    app.timeline.graph.moving = false;
    let Some((point, grab)) = hit(app, layout, plot, pos) else {
        let base = if shift { app.timeline.graph.selected.clone() } else { HashSet::new() };
        let graph = &mut app.timeline.graph;
        graph.selected = base.clone();
        graph.active = None;
        graph.drag = Some(GraphDrag::Box { anchor: pos, base });
        sync_keys(app);
        return;
    };
    app.pause();
    app.commit_open_edits();
    let before = app.animation.clone();
    let graph = &mut app.timeline.graph;
    if point.grip != Grip::Key {
        graph.selected.insert(point);
        graph.active = Some(point);
        graph.drag = Some(GraphDrag::Handle { point, start: pos, grab, before });
        return;
    }
    if shift && graph.selected.remove(&point) {
        graph.active = None;
        sync_keys(app);
        return;
    }
    if !shift && !graph.selected.contains(&point) {
        graph.selected.clear();
    }
    graph.selected.insert(point);
    graph.active = Some(point);
    let points: Vec<Point> = graph.selected.iter().copied().filter(|p| p.grip == Grip::Key).collect();
    graph.drag = Some(GraphDrag::Keys { start: pos, before, points, moved: (0, 0.0) });
    sync_keys(app);
}

fn drag_keys(app: &mut KayeApp, layout: &Layout2, plot: &Plot, mouse: Pos2, lock: bool) {
    let Some(GraphDrag::Keys { start, before, points, moved }) = &app.timeline.graph.drag else {
        return;
    };
    let (start, previous) = (*start, *moved);
    let mut frames = (layout.frame_at(mouse.x) - layout.frame_at(start.x)).round() as FrameNumber;
    let mut value = plot.value_at(mouse.y) - plot.value_at(start.y);
    // Shift holds a key to whichever direction it has moved furthest.
    if lock {
        if (mouse.x - start.x).abs() >= (mouse.y - start.y).abs() {
            value = 0.0;
        } else {
            frames = 0;
        }
    }
    if !app.settings.animation.allow_negative_frames {
        frames = frames.max((-points.iter().map(|p| p.frame).min().unwrap_or(0)).min(0));
    }
    if (frames, value) == previous {
        return;
    }
    let keys: HashSet<KeyId> = points.iter().map(|p| (p.bone, p.frame)).collect();
    let rig_of = |bone: BoneId| app.scene.bones[bone].rig;
    let mut shown = before.clone();
    for (bone, frame) in &keys {
        shown.refresh_loop_end(rig_of(*bone), *bone, *frame);
    }
    let mut next = if frames != 0 { shown.moved(&keys, frames) } else { shown.clone() };
    let mut starts: BTreeMap<BoneId, Vec<[f32; CHANNELS]>> = BTreeMap::new();
    for p in points {
        let (Some(old), Some(track)) = (shown.tracks.get(&p.bone), next.tracks.get_mut(&p.bone)) else {
            continue;
        };
        let values = starts.entry(p.bone).or_insert_with(|| old.key_channels());
        if let (Some(from), Some(to)) = (old.index(p.frame), track.index(p.frame + frames)) {
            track.set_channel(to, p.channel, values[from][p.channel] + value);
        }
    }
    if frames == 0 {
        for p in points {
            next.close_loop(rig_of(p.bone), p.bone, p.frame, 1 << p.channel);
        }
    }
    app.animation = next;
    let shifted = |p: &Point| Point { frame: p.frame + frames - previous.0, ..*p };
    let graph = &mut app.timeline.graph;
    graph.selected = graph.selected.iter().map(shifted).collect();
    graph.active = graph.active.as_ref().map(shifted);
    if let Some(GraphDrag::Keys { moved, .. }) = &mut graph.drag {
        *moved = (frames, value);
    }
    sync_keys(app);
    app.show_frame();
}

fn drag_handle(app: &mut KayeApp, layout: &Layout2, plot: &Plot, mouse: Pos2, break_handle: bool) {
    let Some(GraphDrag::Handle { point, grab, before, .. }) = &app.timeline.graph.drag else {
        return;
    };
    let (point, at) = (*point, mouse + *grab);
    let mut next = before.clone();
    let rig = app.scene.bones[point.bone].rig;
    let (wrap, twin) = (before.wrap_of(rig), before.loop_twin(rig, point.bone, point.frame));
    next.refresh_loop_end(rig, point.bone, point.frame);
    if let Some(track) = next.tracks.get_mut(&point.bone) {
        if let Some(index) = track.index(point.frame) {
            let value = track.key_channels()[index][point.channel];
            let offset = [layout.frame_at(at.x) - point.frame as f32, plot.value_at(at.y) - value];
            // Alt breaks a handle free of its partner, and it stays free after that.
            let aligned = !break_handle && track.handle_mode(index, point.channel).unwrap_or(true);
            let aligned = aligned.then(|| plot.value_per_frame(layout));
            for index in [Some(index), twin.and_then(|f| track.index(f))].into_iter().flatten() {
                track.set_handle(index, point.channel, point.grip == Grip::Right, offset, aligned, app.animation.smoothing, wrap);
            }
        }
    }
    app.animation = next;
    app.show_frame();
}

fn drag_box(app: &mut KayeApp, layout: &Layout2, plot: &Plot, mouse: Pos2) {
    let Some(GraphDrag::Box { anchor, base }) = &app.timeline.graph.drag else {
        return;
    };
    let area = Rect::from_two_pos(*anchor, mouse);
    let mut selected = base.clone();
    for marker in markers(app, layout, plot) {
        if marker.point.grip == Grip::Key && area.contains(marker.pos) {
            selected.insert(marker.point);
        }
    }
    app.timeline.graph.selected = selected;
    sync_keys(app);
}

fn release(app: &mut KayeApp) {
    match app.timeline.graph.drag.take() {
        Some(GraphDrag::Keys { before, points, .. }) => {
            sync_keys(app);
            if before != app.animation {
                app.history.push_edit("Edit curve", Vec::new(), before, app.animation.clone());
                let picked: HashSet<KeyId> = points.iter().map(|p| (p.bone, p.frame)).collect();
                app.history.tag_keys(&picked, &app.timeline.selected);
            }
        }
        Some(GraphDrag::Handle { before, .. }) => {
            if before != app.animation {
                app.history.push_edit("Edit curve", Vec::new(), before, app.animation.clone());
            }
            sync_keys(app);
        }
        _ => {}
    }
}

/// After undo or redo picks keys again, the points on their curves are picked to match:
/// the ones still picked stay, and a key with none gets every curve it shows.
pub fn follow_keys(app: &mut KayeApp) {
    let keys = app.timeline.selected.clone();
    let graph = &mut app.timeline.graph;
    graph.selected.retain(|p| keys.contains(&(p.bone, p.frame)));
    let covered: HashSet<KeyId> = graph.selected.iter().map(|p| (p.bone, p.frame)).collect();
    let bones = graph.bones.clone();
    let mut added = Vec::new();
    for key in keys.iter().filter(|k| !covered.contains(k) && bones.contains(&k.0)) {
        added.extend(visible_channels(app, key.0).into_iter().map(|c| Point::key(key.0, key.1, c)));
    }
    let graph = &mut app.timeline.graph;
    graph.selected.extend(added);
    if graph.active.is_some_and(|p| !keys.contains(&(p.bone, p.frame))) {
        graph.active = None;
    }
}

/// How far apart the value lines sit, so they stay readable at any zoom.
fn value_step(plot: &Plot) -> f32 {
    let wanted = (plot.high - plot.low) * VALUE_TICK_SPACING / plot.rect.height().max(1.0);
    let scale = 10f32.powf(wanted.log10().floor());
    [1.0, 2.0, 5.0, 10.0].into_iter().map(|m| m * scale).find(|s| *s >= wanted).unwrap_or(scale * 10.0)
}

fn paint_value_grid(painter: &egui::Painter, plot: &Plot) {
    let step = value_step(plot);
    let first = (plot.low / step).ceil() as i32;
    let last = (plot.high / step).floor() as i32;
    for i in first..=last {
        let value = i as f32 * step;
        let y = plot.y(value);
        let alpha = if i == 0 { 30 } else { 9 };
        painter.hline(plot.rect.x_range(), y, Stroke::new(1.0, Color32::from_white_alpha(alpha)));
        let text = if step < 1.0 { format!("{value:.2}") } else { format!("{value:.0}") };
        painter.text(pos2(plot.rect.left() + 4.0, y - 1.0), Align2::LEFT_BOTTOM, text, FontId::proportional(10.0), theme::text_faint());
    }
}

/// Position is dashed and rotation is solid, so the two can be told apart with no
/// help from color. Each curve also carries its name at the plot's edge.
fn curve_shape(shapes: &mut Vec<Shape>, points: Vec<Pos2>, channel: usize, strong: bool) {
    let color = channel_color(channel);
    let width = if strong { 2.2 } else { 1.5 };
    if channel < 3 {
        shapes.extend(Shape::dashed_line(&points, Stroke::new(width, color), 7.0, 4.0));
    } else {
        shapes.push(Shape::line(points, Stroke::new(width, color)));
    }
}

pub(super) fn paint(app: &mut KayeApp, ui: &Ui, layout: &Layout2) {
    let plot = Plot::new(app, layout);
    let painter = ui.painter_at(layout.area);
    paint_value_grid(&painter, &plot);
    paint_curve_names(app, &painter, layout, &plot);
    // Curves, handles and keys only change when keys, the selection or the view do, so
    // playing back reuses them.
    let signature = curves_signature(app, layout, &plot);
    let mut kept = std::mem::take(&mut app.timeline.graph.kept);
    let shape = kept.shape(ui.ctx(), signature, |shapes| curve_shapes(app, layout, &plot, shapes));
    app.timeline.graph.kept = kept;
    painter.add(shape);
    let graph = &app.timeline.graph;
    if let (Some(GraphDrag::Box { anchor, .. }), Some(mouse)) = (&graph.drag, ui.input(|i| i.pointer.latest_pos())) {
        let area = Rect::from_two_pos(*anchor, mouse).intersect(layout.area);
        painter.rect_filled(area, 0.0, theme::accent().gamma_multiply(0.14));
        painter.rect_stroke(area, 0.0, Stroke::new(1.0, theme::accent()), StrokeKind::Inside);
    }
}

/// The x of the last column a curve is drawn through.
fn last_column(plot: &Plot) -> f32 {
    plot.rect.left() + (plot.rect.width() / CURVE_COLUMN).floor() * CURVE_COLUMN
}

/// Each curve's name where it leaves the plot.
fn paint_curve_names(app: &KayeApp, painter: &egui::Painter, layout: &Layout2, plot: &Plot) {
    let graph = &app.timeline.graph;
    let several = graph.bones.len() > 1;
    let mut labels: Vec<f32> = Vec::new();
    let x = last_column(plot);
    for &bone in &graph.bones {
        let Some(track) = app.animation.tracks.get(&bone) else {
            continue;
        };
        let curves = app.animation.curves_of(&app.scene, bone, track);
        let Some(values) = curves.at(layout.frame_at(x)) else {
            continue;
        };
        for channel in visible_channels(app, bone) {
            let end = pos2(x, plot.y(values[channel]));
            // Curves that end together would stack their names into a smudge.
            if labels.iter().any(|y| (y - end.y).abs() < 11.0) || !plot.rect.y_range().contains(end.y) {
                continue;
            }
            labels.push(end.y);
            let name = match channel {
                VALUE_CHANNEL => "V".to_string(),
                c if app.scene.bones[bone].kind.is_hidden() => channel_name(app, bone, c).to_string(),
                c => format!("{}{}", if c < 3 { "P" } else { "R" }, ["X", "Y", "Z"][c % 3]),
            };
            let name = if several && name != app.scene.bones[bone].name { format!("{} {name}", app.scene.bones[bone].name) } else { name };
            painter.text(end + vec2(-3.0, -1.0), Align2::RIGHT_BOTTOM, name, FontId::proportional(10.0), channel_color(channel));
        }
    }
}

/// Everything the curves' drawing depends on.
fn curves_signature(app: &KayeApp, layout: &Layout2, plot: &Plot) -> u64 {
    let graph = &app.timeline.graph;
    let mut s = Signature::new();
    s.add_rect(plot.rect);
    s.add_f32(plot.low);
    s.add_f32(plot.high);
    s.add_f32(layout.start);
    s.add_f32(layout.end);
    s.add_f32(app.settings.animation.key_size);
    s.add(app.animation.smoothing as u8);
    for color in axis_colors().into_iter().chain([theme::ink(), theme::accent(), theme::text_faint(), theme::window()]) {
        s.add_color(color);
    }
    for &bone in &graph.bones {
        s.add(bone);
        s.add(app.animation.tracks.get(&bone).map_or(0, |t| t.keys.generation()));
        s.add(channels(app, bone));
        s.add(app.animation.wrap_of(app.scene.bones[bone].rig).map(|w| (w.start, w.end)));
    }
    s.add_set(graph.hidden.iter());
    s.add_set(graph.selected.iter());
    s.add(graph.active);
    s.finish()
}

fn curve_shapes(app: &KayeApp, layout: &Layout2, plot: &Plot, shapes: &mut Vec<Shape>) {
    let graph = &app.timeline.graph;
    for &bone in &graph.bones {
        let Some(track) = app.animation.tracks.get(&bone) else {
            continue;
        };
        let curves = app.animation.curves_of(&app.scene, bone, track);
        let channels = visible_channels(app, bone);
        let columns = (plot.rect.width() / CURVE_COLUMN) as usize;
        let mut lines: Vec<Vec<Pos2>> = vec![Vec::with_capacity(columns + 1); channels.len()];
        for column in 0..=columns {
            let x = plot.rect.left() + column as f32 * CURVE_COLUMN;
            if let Some(values) = curves.at(layout.frame_at(x)) {
                for (line, channel) in lines.iter_mut().zip(&channels) {
                    line.push(pos2(x, plot.y(values[*channel])));
                }
            }
        }
        for (line, channel) in lines.into_iter().zip(&channels) {
            let strong = graph.active.is_some_and(|p| p.bone == bone && p.channel == *channel);
            curve_shape(shapes, line, *channel, strong);
        }
    }
    let all = markers(app, layout, plot);
    for marker in all.iter().filter(|m| m.point.grip != Grip::Key) {
        let selected = graph.active == Some(marker.point);
        shapes.push(Shape::line_segment([marker.key, marker.pos], Stroke::new(1.0, theme::text_faint())));
        let fill = if selected { theme::accent() } else { theme::ink() };
        shapes.push(Shape::circle_filled(marker.pos, HANDLE_RADIUS, fill));
        shapes.push(Shape::circle_stroke(marker.pos, HANDLE_RADIUS, Stroke::new(1.0, theme::window())));
    }
    let size = app.settings.animation.key_size;
    let margin = size * 2.0;
    let shown = plot.rect.expand(margin);
    for marker in all.iter().filter(|m| m.point.grip == Grip::Key && shown.contains(m.pos)) {
        let selected = graph.selected.contains(&marker.point);
        let fill = if selected { theme::accent() } else { channel_color(marker.point.channel) };
        let square = app.animation.key_at(marker.point.bone, marker.point.frame).is_some_and(|k| k.easing.style == EaseStyle::Constant);
        key_shape(shapes, marker.pos, size, square, fill);
    }
}

/// The channel list on the left and the inspector on the right. Drawn after the
/// plot, so the plot's contents can't paint over them.
pub(super) fn side_panels(app: &mut KayeApp, ui: &mut Ui, rect: Rect, layout: &Layout2) {
    ui.painter().rect_filled(layout.side, 0.0, theme::panel());
    let inspector = Rect::from_min_max(pos2(layout.area.right(), rect.top()), rect.max);
    ui.painter().rect_filled(inspector, 0.0, theme::panel());
    ui.painter().vline(inspector.left(), inspector.y_range(), Stroke::new(1.0, theme::border()));
    if !app.timeline.graph.bones.is_empty() {
        channel_list(app, ui, layout);
        inspect(app, ui, inspector, layout);
    }
}

/// One row of the channel list. With several bones, each has a title row over its own.
#[derive(Clone, Copy)]
enum ChannelRow {
    Bone(BoneId),
    Channel(BoneId, usize),
}

fn channel_rows(app: &KayeApp) -> Vec<ChannelRow> {
    let bones = &app.timeline.graph.bones;
    let mut rows = Vec::new();
    for &bone in bones {
        if bones.len() > 1 {
            rows.push(ChannelRow::Bone(bone));
        }
        rows.extend(channels(app, bone).into_iter().map(|c| ChannelRow::Channel(bone, c)));
    }
    rows
}

fn channel_list(app: &mut KayeApp, ui: &mut Ui, layout: &Layout2) {
    // Under the layer picker, which sits level with the ruler.
    let list = Rect::from_min_max(pos2(layout.side.left(), layout.ruler.bottom()), layout.side.max);
    let painter = ui.painter_at(list);
    let rows = channel_rows(app);
    for (index, row_kind) in rows.iter().copied().enumerate() {
        let y = list.top() + (index as f32 + 0.5) * ROW_HEIGHT - app.timeline.scroll;
        if y + ROW_HEIGHT < list.top() || y - ROW_HEIGHT > list.bottom() {
            continue;
        }
        let row = Rect::from_center_size(pos2(list.center().x, y), vec2(list.width(), ROW_HEIGHT));
        let (bone, channel) = match row_kind {
            ChannelRow::Bone(bone) => {
                painter.rect_filled(row, 0.0, theme::header());
                painter.text(pos2(list.left() + 8.0, y), Align2::LEFT_CENTER, &app.scene.bones[bone].name, theme::strong_font(theme::TEXT_SIZE), theme::text());
                continue;
            }
            ChannelRow::Channel(bone, channel) => (bone, channel),
        };
        let live = match app.animation.tracks.get(&bone).and_then(|t| t.curves(app.animation.smoothing).at(app.frame)) {
            Some(values) => values,
            None => live_channels(app, bone),
        };
        let response = ui.interact(row.intersect(list), ui.scope_id().with(("graph_channel", bone, channel)), Sense::click());
        let hidden = app.timeline.graph.hidden.contains(&(bone, channel));
        if response.hovered() {
            painter.rect_filled(row, 0.0, theme::header());
        } else if channel % 2 == 0 {
            painter.rect_filled(row, 0.0, Color32::from_white_alpha(4));
        }
        let eye = Rect::from_center_size(pos2(list.left() + 12.0, y), Vec2::splat(13.0));
        let (icon, tint) = if hidden { (Icon::EyeOff, theme::text_faint()) } else { (Icon::Eye, theme::text_dim()) };
        icons::paint(&painter, eye, icon, tint);

        let swatch = [pos2(list.left() + 23.0, y), pos2(list.left() + 37.0, y)];
        let color = if hidden { theme::text_faint() } else { channel_color(channel) };
        if channel < 3 {
            painter.extend(Shape::dashed_line(&swatch, Stroke::new(2.0, color), 4.0, 2.0));
        } else {
            painter.line_segment(swatch, Stroke::new(2.0, color));
        }
        let text = if hidden { theme::text_faint() } else { theme::text() };
        painter.text(pos2(list.left() + 42.0, y), Align2::LEFT_CENTER, channel_name(app, bone, channel), theme::small_font(), text);
        // The zero added takes the minus off a value that rounds to nothing.
        let value = (live[channel] * 100.0).round() / 100.0 + 0.0;
        painter.text(pos2(list.right() - 6.0, y), Align2::RIGHT_CENTER, format!("{value:.2}"), theme::small_font(), theme::text_dim());

        if response.clicked() {
            let on_eye = response.interact_pointer_pos().is_some_and(|p| p.x < list.left() + 20.0);
            let every: Vec<(BoneId, usize)> = rows.iter().filter_map(|r| if let ChannelRow::Channel(b, c) = r { Some((*b, *c)) } else { None }).collect();
            let picked = (bone, channel);
            let graph = &mut app.timeline.graph;
            if on_eye {
                if !graph.hidden.remove(&picked) {
                    graph.hidden.insert(picked);
                }
            } else {
                // Clicking a name shows only that curve, and clicking again brings the rest back.
                let solo = every.iter().all(|c| graph.hidden.contains(c) == (*c != picked));
                graph.hidden.clear();
                if !solo {
                    graph.hidden.extend(every.into_iter().filter(|c| *c != picked));
                }
            }
            let hidden = graph.hidden.clone();
            graph.selected.retain(|p| !hidden.contains(&(p.bone, p.channel)));
            fit_values(app);
        }
    }
}

fn field_row(ui: &mut Ui, label: &str, content: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        let (rect, _) = ui.allocate_exact_size(vec2(42.0, 20.0), Sense::hover());
        ui.painter().text(rect.right_center(), Align2::RIGHT_CENTER, label, theme::small_font(), theme::text_dim());
        ui.add_space(3.0);
        content(ui);
    });
}

fn number(ui: &mut Ui, value: &mut f32, width: f32, speed: f64) -> bool {
    ui.add_sized([width, 20.0], DragValue::new(value).speed(speed).max_decimals(3)).changed()
}

/// The typed side of everything draggable on the plot.
fn inspect(app: &mut KayeApp, ui: &mut Ui, area: Rect, layout: &Layout2) {
    let inner = area.shrink2(vec2(8.0, 6.0));
    let active = app.timeline.graph.active.and_then(|point| {
        let track = app.animation.tracks.get(&point.bone)?;
        let index = track.index(point.frame)?;
        let style = track.keys[index].easing.style;
        Some((point, index, style))
    });
    let Some((point, index, style)) = active else {
        easing_editor(app, ui, inner);
        return;
    };
    let bone = point.bone;
    let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
    let ui = &mut child;
    ui.spacing_mut().item_spacing.y = 2.0;
    let name = channel_name(app, bone, point.channel);
    ui.label(egui::RichText::new(name).size(12.0).strong().color(channel_color(point.channel)));

    let Some(track) = app.animation.tracks.get(&bone) else {
        return;
    };
    let smoothing = app.animation.smoothing;
    // The curves as drawn, which wrap round the loop with Smooth Loop on.
    let curves = app.animation.curves_of(&app.scene, bone, track);
    let shown = curves.points()[point.channel][index];
    let has = [handle_shown(track, index, Grip::Left), handle_shown(track, index, Grip::Right)];
    let mode = track.handle_mode(index, point.channel);
    let auto = track.keys[index].easing.handle_type;

    let mut frame = point.frame;
    let mut value = shown.value;
    let (mut left, mut right) = (
        [point.frame as f32 + shown.left[0], shown.value + shown.left[1]],
        [point.frame as f32 + shown.right[0], shown.value + shown.right[1]],
    );

    let mut new_frame = None;
    let mut new_value = None;
    let mut new_handle = None;
    field_row(ui, "Frame", |ui| {
        if ui.add_sized([60.0, 20.0], DragValue::new(&mut frame).speed(0.25)).changed() {
            new_frame = Some(frame);
        }
    });
    field_row(ui, "Value", |ui| {
        if number(ui, &mut value, 60.0, 0.1) {
            new_value = Some(value);
        }
    });

    if style != EaseStyle::Bezier {
        let plot = Rect::from_min_max(pos2(inner.left(), ui.cursor().top() + 2.0), inner.max);
        easing_editor(app, ui, plot);
    } else {
        field_row(ui, "Handles", |ui| {
            let label = match mode {
                Some(true) => "Aligned",
                Some(false) => "Free",
                None => auto.label(),
            };
            chrome::dropdown("graph_handle_kind").selected_text(label).width(126.0).show_ui(ui, |ui| {
                for handle in HandleType::ALL {
                    if ui.selectable_label(mode.is_none() && auto == handle, handle.label()).clicked() {
                        app.set_handle_kind(HandleKind::Auto(handle));
                    }
                }
                if ui.selectable_label(mode == Some(true), "Aligned").clicked() {
                    app.set_handle_kind(HandleKind::Aligned);
                }
                if ui.selectable_label(mode == Some(false), "Free").clicked() {
                    app.set_handle_kind(HandleKind::Free);
                }
            });
        });
        for (label, handle, shown, right_side) in [("Left", &mut left, has[0], false), ("Right", &mut right, has[1], true)] {
            if shown {
                field_row(ui, label, |ui| {
                    let first = number(ui, &mut handle[0], 62.0, 0.1);
                    let second = number(ui, &mut handle[1], 62.0, 0.1);
                    if first || second {
                        new_handle = Some((right_side, *handle));
                    }
                });
            }
        }
    }

    if let Some(frame) = new_frame.filter(|f| *f != point.frame) {
        let free = app.animation.key_at(bone, frame).is_none();
        if free {
            let key: HashSet<KeyId> = [(bone, point.frame)].into_iter().collect();
            app.touch_keys("Edit key", |a| *a = a.moved(&key, frame - point.frame));
            let graph = &mut app.timeline.graph;
            graph.selected = graph.selected.iter().map(|p| if p.bone == bone && p.frame == point.frame { Point { frame, ..*p } } else { *p }).collect();
            graph.active = Some(Point { frame, ..point });
            sync_keys(app);
        }
    }
    if let Some(value) = new_value {
        let rig = app.scene.bones[bone].rig;
        app.touch_keys("Edit key", |a| {
            a.refresh_loop_end(rig, bone, point.frame);
            if let Some(track) = a.tracks.get_mut(&bone) {
                track.set_channel(index, point.channel, value);
            }
            a.close_loop(rig, bone, point.frame, 1 << point.channel);
        });
    }
    if let Some((right_side, handle)) = new_handle {
        let offset = [handle[0] - point.frame as f32, handle[1] - shown.value];
        let aligned = mode.unwrap_or(true).then(|| Plot::new(app, layout).value_per_frame(layout));
        let rig = app.scene.bones[bone].rig;
        let (wrap, twin) = (app.animation.wrap_of(rig), app.animation.loop_twin(rig, bone, point.frame));
        app.touch_keys("Edit handle", |a| {
            a.refresh_loop_end(rig, bone, point.frame);
            if let Some(track) = a.tracks.get_mut(&bone) {
                for index in [Some(index), twin.and_then(|f| track.index(f))].into_iter().flatten() {
                    track.set_handle(index, point.channel, right_side, offset, aligned, smoothing, wrap);
                }
            }
        });
    }
}
