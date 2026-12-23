//! The rows of reference videos and sounds: their strips, which a drag moves or trims, and
//! what their menus do. A sound's row is twice as tall, so its waveform can be read, and
//! holds a strip for each place it plays.

use std::path::Path;

use egui::{Align2, Color32, CursorIcon, Mesh, Painter, Pos2, Rect, Shape, Slider, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

use super::{Drag, Layout2, ROW_HEIGHT, TrackRow, hit_row, row_y, track_rows};
use crate::app::icons::{self, Icon};
use crate::app::kept::{Kept, Signature};
use crate::app::{KayeApp, chrome, references, sounds, theme};
use crate::media::{MediaKind, PLAYS_VIDEOS};
use crate::scene::BoneId;
use crate::settings::Action;
use crate::strip::{Clips, Edge, Strip};

/// The eye or speaker at the right of a row.
const TOGGLE_WIDTH: f32 = 22.0;
/// How close to a strip's end a drag trims it instead of moving it.
const EDGE: f32 = 6.0;

/// Whose strip one is: a reference's, or one of a sound's, by its place in that sound's list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Owner {
    Reference(u64),
    Sound(u64, usize),
}

impl Owner {
    fn strip(self, app: &mut KayeApp) -> Option<&mut Strip> {
        match self {
            Owner::Reference(id) => app.scene.references.iter_mut().find(|r| r.id == id).map(|r| &mut r.strip),
            Owner::Sound(id, place) => app.scene.sounds.iter_mut().find(|s| s.id == id)?.strips.get_mut(place),
        }
    }

    /// Timeline frames for each second of it.
    fn rate(self, app: &KayeApp) -> f64 {
        match self {
            Owner::Reference(id) => app.scene.references.iter().find(|r| r.id == id).map_or(1.0, |r| references::rate(app, r)),
            Owner::Sound(..) => sounds::rate(app),
        }
    }
}

/// The strip under the mouse, and which end of it if it's near one.
fn at(app: &KayeApp, layout: &Layout2, bones: &[BoneId], pos: Pos2) -> Option<(Owner, Strip, Option<Edge>)> {
    if !layout.area.contains(pos) {
        return None;
    }
    let rows = track_rows(app, bones);
    // Later strips are drawn over earlier ones.
    let strips: Vec<(Owner, Strip)> = match hit_row(app, layout, pos.y, rows.len()).map(|r| rows[r])? {
        TrackRow::Reference(index) => {
            let reference = &app.scene.references[index];
            vec![(Owner::Reference(reference.id), reference.strip)]
        }
        TrackRow::Sound { index, .. } => {
            let sound = &app.scene.sounds[index];
            sound.strips.iter().enumerate().map(|(place, strip)| (Owner::Sound(sound.id, place), *strip)).rev().collect()
        }
        _ => return None,
    };
    strips.into_iter().find_map(|(owner, strip)| {
        let (start, end) = strip.span(owner.rate(app));
        let (left, right) = (layout.x(start as f32), layout.x(end as f32));
        // A short strip still keeps some middle to grab.
        let reach = EDGE.min((right - left) * 0.3);
        let edge = if (pos.x - left).abs() <= reach {
            Some(Edge::Start)
        } else if (pos.x - right).abs() <= reach {
            Some(Edge::End)
        } else if pos.x > left && pos.x < right {
            None
        } else {
            return None;
        };
        Some((owner, strip, edge))
    })
}

/// Strips say they can be moved and trimmed when the mouse is over them.
pub(super) fn hover(app: &KayeApp, ui: &Ui, layout: &Layout2, bones: &[BoneId], pos: Pos2) {
    if let Some((_, _, edge)) = at(app, layout, bones, pos) {
        ui.ctx().set_cursor_icon(if edge.is_some() { CursorIcon::ResizeHorizontal } else { CursorIcon::Grab });
    }
}

/// Strips on their way somewhere: which the mouse took and where, and how they all lay.
pub(super) struct Held {
    owner: Owner,
    edge: Option<Edge>,
    /// The frame the mouse took it at.
    grab: f64,
    /// Every strip that goes along.
    before: Vec<(Owner, Strip)>,
    clips: Clips,
}

/// Takes hold of the strip under the mouse, and picks it. Adding to what's picked takes one
/// back out if it's already in. Returns false when there isn't one.
pub(super) fn press(app: &mut KayeApp, layout: &Layout2, bones: &[BoneId], pos: Pos2, adding: bool) -> bool {
    let Some((owner, _, edge)) = at(app, layout, bones, pos) else {
        return false;
    };
    app.pause();
    app.commit_open_edits();
    let picked = app.timeline.strips.contains(&owner);
    if adding && picked {
        app.timeline.strips.retain(|o| *o != owner);
        return true;
    }
    if !picked {
        pick(app, vec![owner], adding);
    }
    // An end is dragged on its own. The middle takes every picked strip along.
    let along = if edge.is_some() { vec![owner] } else { app.timeline.strips.clone() };
    let before = along.into_iter().filter_map(|o| Some((o, *o.strip(app)?))).collect();
    app.timeline.drag = Some(Drag::Strips(Held { owner, edge, grab: layout.frame_at(pos.x) as f64, before, clips: app.scene.clips() }));
    true
}

/// Picks strips in place of whatever else the timeline had picked.
fn pick(app: &mut KayeApp, owners: Vec<Owner>, adding: bool) {
    app.timeline.selected.clear();
    app.timeline.marker = None;
    if !adding {
        app.timeline.strips.clear();
    }
    app.timeline.strips.extend(owners);
}

pub(super) fn drag(app: &mut KayeApp, layout: &Layout2, mouse: Pos2, released: bool) {
    let Some(Drag::Strips(held)) = &app.timeline.drag else {
        return;
    };
    // Whole frames, so a strip lines up with keys.
    let frame = layout.frame_at(mouse.x) as f64;
    let moved: Vec<(Owner, Strip)> = held
        .before
        .iter()
        .map(|(owner, strip)| {
            let mut strip = *strip;
            match held.edge {
                None => strip.move_by((frame - held.grab).round()),
                Some(edge) => strip.drag_edge(edge, frame.round(), owner.rate(app)),
            }
            (*owner, strip)
        })
        .collect();
    let still = moved.iter().zip(&held.before).all(|((_, now), (_, before))| now == before);
    for (owner, strip) in moved {
        put(app, owner, strip);
    }
    if released {
        if let Some(Drag::Strips(held)) = app.timeline.drag.take() {
            if !still {
                let label = if held.edge.is_some() { "Trim clip" } else { "Move clip" };
                app.history.push_clips(label, held.clips, app.scene.clips());
            } else if !app.timeline.adding {
                // A click on one of several picks just that one.
                app.timeline.strips.retain(|o| *o == held.owner);
            }
        }
    }
}

/// Puts strips back where a drag took them from.
pub(super) fn put_back(app: &mut KayeApp, held: Held) {
    for (owner, strip) in held.before {
        put(app, owner, strip);
    }
}

fn put(app: &mut KayeApp, owner: Owner, strip: Strip) {
    if let Some(own) = owner.strip(app) {
        *own = strip;
    }
}

/// Lets go of picked strips that aren't there any more, as after an undo.
pub fn prune(app: &mut KayeApp) {
    let mut strips = std::mem::take(&mut app.timeline.strips);
    strips.retain(|owner| owner.strip(app).is_some());
    app.timeline.strips = strips;
}

/// Takes strips off the timeline. A sound goes with its last one.
fn delete(app: &mut KayeApp, owners: &[Owner]) {
    app.edit_clips("Delete clip", |app| {
        let gone = |owner: Owner| owners.contains(&owner);
        app.scene.references.retain(|r| !gone(Owner::Reference(r.id)));
        for sound in &mut app.scene.sounds {
            let mut place = 0;
            sound.strips.retain(|_| {
                place += 1;
                !gone(Owner::Sound(sound.id, place - 1))
            });
        }
        app.scene.sounds.retain(|s| !s.strips.is_empty());
    });
    // The places of a sound's other strips have moved up.
    app.timeline.strips.clear();
}

/// Every strip of a sound.
fn all_of(app: &KayeApp, id: u64) -> Vec<Owner> {
    let count = app.scene.sounds.iter().find(|s| s.id == id).map_or(0, |s| s.strips.len());
    (0..count).map(|place| Owner::Sound(id, place)).collect()
}

impl KayeApp {
    /// Deletes the picked videos and sounds. Returns whether there were any.
    pub fn delete_picked_strips(&mut self) -> bool {
        if self.timeline.strips.is_empty() || self.timeline.is_dragging() {
            return false;
        }
        let picked = self.timeline.strips.clone();
        delete(self, &picked);
        true
    }
}

/// A click on a row's name. The eye at the right of a reference shows and hides its window,
/// and the rest of the row brings it up. The speaker at the right of a sound mutes it.
pub(super) fn click_name(app: &mut KayeApp, layout: &Layout2, row: TrackRow, pos: Pos2) {
    let on_toggle = pos.x > layout.side.right() - TOGGLE_WIDTH;
    match row {
        TrackRow::Reference(index) => {
            let id = app.scene.references[index].id;
            if on_toggle && app.references.is_open(id) {
                app.references.hide(id);
            } else {
                app.references.show(id);
            }
            if !on_toggle {
                pick(app, vec![Owner::Reference(id)], false);
            }
        }
        TrackRow::Sound { index, .. } if on_toggle => mute(app, app.scene.sounds[index].id),
        TrackRow::Sound { index, .. } => {
            let owners = all_of(app, app.scene.sounds[index].id);
            pick(app, owners, false);
        }
        _ => {}
    }
}

fn mute(app: &mut KayeApp, id: u64) {
    app.edit_clips("Mute sound", |app| {
        if let Some(sound) = app.scene.sounds.iter_mut().find(|s| s.id == id) {
            sound.muted = !sound.muted;
        }
    });
}

/// Whose menu a right click here opens. Beside a sound's strips it's the sound's own.
pub(super) fn menu_at(app: &KayeApp, layout: &Layout2, bones: &[BoneId], row: TrackRow, pos: Pos2) -> Option<super::MenuTarget> {
    match row {
        TrackRow::Reference(index) => Some(super::MenuTarget::Reference(app.scene.references[index].id)),
        TrackRow::Sound { index, .. } => {
            let place = at(app, layout, bones, pos).and_then(|(owner, ..)| if let Owner::Sound(_, place) = owner { Some(place) } else { None });
            Some(super::MenuTarget::Sound(app.scene.sounds[index].id, place))
        }
        _ => None,
    }
}

pub(super) fn reference_menu(app: &mut KayeApp, ui: &mut Ui, id: u64) {
    let Some(reference) = app.scene.references.iter().find(|r| r.id == id).cloned() else {
        return;
    };
    let open = app.references.is_open(id);
    if chrome::item(ui, if open { "Hide Window" } else { "Show Window" }, "", true) {
        if open {
            app.references.hide(id);
        } else {
            app.references.show(id);
        }
    }
    if chrome::item(ui, "Start Here", "", true) {
        start_here(app, Owner::Reference(id));
    }
    if PLAYS_VIDEOS && MediaKind::of(Path::new(&reference.path)) == Some(MediaKind::Video) {
        let added = app.scene.sounds.iter().any(|s| s.path == reference.path);
        if chrome::item(ui, "Add Its Sound", "", !added) {
            app.edit_clips("Add sound", |app| sounds::add_from(app, &reference));
        }
    }
    ui.separator();
    if chrome::item(ui, "Delete Reference", &app.key_text(Action::Delete), true) {
        delete(app, &[Owner::Reference(id)]);
    }
}

/// A sound's menu, and the strip it was opened on's when there is one.
pub(super) fn sound_menu(app: &mut KayeApp, ui: &mut Ui, id: u64, place: Option<usize>) {
    let Some(index) = app.scene.sounds.iter().position(|s| s.id == id) else {
        return;
    };
    let count = app.scene.sounds[index].strips.len();
    let place = place.filter(|p| *p < count);
    if let Some(place) = place {
        if chrome::item(ui, "Start Here", "", true) {
            start_here(app, Owner::Sound(id, place));
        }
    }
    if chrome::item(ui, "Duplicate Here", "", true) {
        app.edit_clips("Duplicate sound", |app| {
            let copy = app.scene.sounds[index].strips[place.unwrap_or(0)];
            app.scene.sounds[index].strips.push(copy);
            line_up(app, Owner::Sound(id, count));
        });
    }
    if let Some(place) = place.filter(|_| count > 1) {
        if chrome::item(ui, "Remove", &app.key_text(Action::Delete), true) {
            delete(app, &[Owner::Sound(id, place)]);
            return;
        }
    }
    ui.separator();
    let (volume, muted) = (app.scene.sounds[index].volume, app.scene.sounds[index].muted);
    ui.horizontal(|ui| {
        ui.add_space(ui.spacing().button_padding.x);
        ui.label("Volume");
        ui.spacing_mut().slider_width = 84.0;
        let mut percent = (volume * 100.0).round();
        if ui.add(Slider::new(&mut percent, 0.0..=100.0).show_value(false)).changed() {
            app.touch_clips("Change volume", |scene| scene.sounds[index].volume = percent.round() / 100.0);
        }
        ui.label(format!("{percent:.0}%"));
    });
    if chrome::pick(ui, "Mute", muted) {
        mute(app, id);
    }
    ui.separator();
    if chrome::item(ui, "Replace File...", "", true) {
        sounds::pick_replacement(app, ui.ctx(), id);
    }
    if chrome::item(ui, "Delete Sound", "", true) {
        let all = all_of(app, id);
        delete(app, &all);
    }
}

/// Lines the strip's start up with the frame showing.
fn start_here(app: &mut KayeApp, owner: Owner) {
    app.edit_clips("Move clip", |app| line_up(app, owner));
}

fn line_up(app: &mut KayeApp, owner: Owner) {
    let (frame, rate) = (app.frame.round() as f64, owner.rate(app));
    if let Some(strip) = owner.strip(app) {
        strip.start_at(frame, rate);
    }
}

/// A row's name and the switch at its right.
fn paint_name(painter: &Painter, list: Rect, y: f32, name: &str, switch: Icon) {
    // Clipped short of the switch.
    let room = Rect::from_x_y_ranges(list.left()..=list.right() - TOGGLE_WIDTH, painter.clip_rect().y_range());
    painter.with_clip_rect(room.intersect(painter.clip_rect())).text(pos2(list.left() + super::NAME_X, y), Align2::LEFT_CENTER, name, theme::font(), theme::text());
    icons::paint(painter, Rect::from_center_size(pos2(list.right() - TOGGLE_WIDTH * 0.5, y), Vec2::splat(13.0)), switch, theme::text_dim());
}

/// The box a strip is drawn in, in a row `height` tall around `y`.
fn strip_rect(layout: &Layout2, strip: &Strip, rate: f64, y: f32, height: f32) -> Rect {
    let (start, end) = strip.span(rate);
    Rect::from_min_max(pos2(layout.x(start as f32), y - height * 0.5 + 2.0), pos2(layout.x(end as f32), y + height * 0.5 - 2.0))
}

fn paint_strip(app: &KayeApp, painter: &Painter, owner: Owner, rect: Rect, color: Color32) {
    let picked = app.timeline.strips.contains(&owner);
    painter.rect_filled(rect, 3.0, color.gamma_multiply(if picked { 0.5 } else { 0.35 }));
    let edge = if picked { Stroke::new(1.5, theme::accent()) } else { Stroke::new(1.0, color) };
    painter.rect_stroke(rect, 3.0, edge, StrokeKind::Inside);
}

/// Text along a strip, or nothing when it's too short for any.
fn paint_label(painter: &Painter, layout: &Layout2, rect: Rect, y: f32, text: &str) {
    // Only clipped at the sides, so a tall letter isn't cut.
    let area = Rect::from_x_y_ranges(rect.shrink2(vec2(8.0, 0.0)).x_range(), (y - ROW_HEIGHT * 0.5)..=(y + ROW_HEIGHT * 0.5)).intersect(layout.area);
    if area.width() > 8.0 {
        painter.with_clip_rect(area).text(pos2(area.left(), y), Align2::LEFT_CENTER, text, theme::small_font(), theme::ink());
    }
}

/// A reference's row: its name and eye on the left, and its strip on the timeline.
pub(super) fn paint_reference(app: &KayeApp, list_painter: &Painter, key_painter: &Painter, layout: &Layout2, list: Rect, y: f32, index: usize) {
    let reference = &app.scene.references[index];
    let eye = if app.references.is_open(reference.id) { Icon::Eye } else { Icon::EyeOff };
    paint_name(list_painter, list, y, &reference.name, eye);

    let rect = strip_rect(layout, &reference.strip, references::rate(app, reference), y, ROW_HEIGHT);
    let color = theme::camera_icon();
    paint_strip(app, key_painter, Owner::Reference(reference.id), rect, color);
    // Grips at both ends say they can be dragged. A sound's waveform needs the room.
    for x in [rect.left() + 3.5, rect.right() - 3.5] {
        if rect.width() > 14.0 {
            key_painter.vline(x, rect.shrink2(vec2(0.0, 3.0)).y_range(), Stroke::new(1.0, color));
        }
    }
    if let Some(progress) = app.references.loading(reference.id) {
        let bar = Rect::from_min_size(rect.left_bottom() - vec2(0.0, 2.0), vec2(rect.width() * progress, 2.0));
        key_painter.rect_filled(bar, 0.0, theme::ink());
    }
    paint_label(key_painter, layout, rect, y, &reference.name);
}

/// The color a sound's strips are drawn in.
fn sound_color(muted: bool) -> Color32 {
    if muted { theme::text_faint().gamma_multiply(0.6) } else { theme::sound_icon() }
}

/// A sound's rows: its name and speaker on the left, and its strips on the timeline. `y` is
/// the middle of both rows. The waveforms go over them in `waveforms`.
pub(super) fn paint_sound(app: &KayeApp, list_painter: &Painter, key_painter: &Painter, layout: &Layout2, list: Rect, y: f32, index: usize) {
    let sound = &app.scene.sounds[index];
    let speaker = if sound.muted { Icon::SpeakerOff } else { Icon::Speaker };
    paint_name(list_painter, list, y, &sound.name, speaker);
    for (place, strip) in sound.strips.iter().enumerate() {
        let rect = strip_rect(layout, strip, sounds::rate(app), y, ROW_HEIGHT * 2.0);
        paint_strip(app, key_painter, Owner::Sound(sound.id, place), rect, sound_color(sound.muted));
        if let Some(error) = app.sounds.error(sound.id) {
            paint_label(key_painter, layout, rect, y, error);
        }
    }
}

/// Every sound's waveform, kept between frames since a long sound takes a lot of them.
pub(super) fn waveforms(app: &KayeApp, ctx: &egui::Context, kept: &mut Kept, layout: &Layout2, rows: &[TrackRow]) -> Shape {
    let rate = sounds::rate(app);
    let pixel = 1.0 / ctx.pixels_per_point();
    let mut s = Signature::new();
    s.add_rect(layout.area);
    for value in [layout.start, layout.end, app.timeline.scroll, rate as f32] {
        s.add_f32(value);
    }
    s.add_color(theme::sound_icon());
    s.add_color(sound_color(true));
    let mut waves = Vec::new();
    for (row, kind) in rows.iter().enumerate() {
        let TrackRow::Sound { index, lower: false } = *kind else {
            continue;
        };
        let sound = &app.scene.sounds[index];
        let Some(samples) = app.sounds.samples(sound.id) else {
            continue;
        };
        s.add((std::sync::Arc::as_ptr(samples) as usize, row, sound.muted));
        s.add_f32(sound.volume);
        for strip in &sound.strips {
            let rect = strip_rect(layout, strip, rate, row_y(app, layout, row) + ROW_HEIGHT * 0.5, ROW_HEIGHT * 2.0);
            s.add_rect(rect);
            waves.push((samples, sound.volume, strip, rect, sound_color(sound.muted)));
        }
    }
    kept.shape(ctx, s.finish(), |shapes| {
        for (samples, volume, strip, rect, color) in waves {
            let shown = rect.shrink2(vec2(1.0, 0.0)).intersect(layout.area);
            let mut mesh = Mesh::default();
            // A line for each pixel across, as tall as that moment is loud. Measured against
            // the sound's own loudest, so a quiet recording can be read too.
            let mut x = (shown.left() / pixel).ceil() * pixel;
            let time = |x: f32| (layout.frame_at(x) as f64 - strip.offset) / rate;
            let height = (rect.height() * 0.5 - 2.0) * volume / samples.loudest().max(1e-4);
            while x < shown.right() {
                let tall = (samples.peak(time(x), time(x + pixel)) * height).max(0.5);
                mesh.add_colored_rect(Rect::from_min_max(pos2(x, rect.center().y - tall), pos2(x + pixel, rect.center().y + tall)), color);
                x += pixel;
            }
            shapes.push(Shape::mesh(mesh));
        }
    })
}
