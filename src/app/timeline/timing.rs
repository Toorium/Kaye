//! Changing when keys happen. S scales the picked keys around the playhead with the mouse or
//! a typed amount, F5 and Shift+F5 put frames in after it or take them out, and P marks the
//! part of the animation that plays while working on it.

use std::collections::HashSet;

use egui::{Align2, DragValue, Frame, Pos2, Rect, Stroke, Ui, pos2, vec2};

use super::{Drag, Layout2};
use crate::animation::{Animation, FrameNumber, KeyId, LAST_FRAME};
use crate::app::{KayeApp, chrome, graph, theme, viewport};
use crate::retime::{self, Shift};
use crate::scene::RigId;
use crate::settings::Action;

/// How near the playhead scaling can start, in points. Any nearer and a small move of the
/// mouse would be a huge one for the keys.
const NEAREST: f32 = 40.0;
/// Room for the box asking how many frames.
const FRAMES_WIDTH: f32 = 190.0;
/// How many frames go in or come out until someone types another number.
pub(super) const FRAME_COUNT: FrameNumber = 10;

/// The picked keys, being scaled around the playhead.
pub(super) struct Scaling {
    around: FrameNumber,
    before: Animation,
    keys: HashSet<KeyId>,
    points: HashSet<graph::Point>,
    /// The frame the mouse started over, and how many frames from there to a scale of 0.
    grip: Option<(f32, f32)>,
    typed: String,
    amount: f32,
}

/// Frames going in or coming out, with how many still open to change.
pub(super) struct Frames {
    insert: bool,
    after: FrameNumber,
    rig: RigId,
    before: Animation,
    keys: HashSet<KeyId>,
    /// The most that can go in.
    room: FrameNumber,
    /// The number takes the keyboard on the first frame it shows.
    focus: bool,
}

impl KayeApp {
    /// Starts scaling the picked keys around the playhead. It follows the mouse until a click
    /// or Enter, as G and R do in the 3D view.
    pub fn scale_selected_keys(&mut self) {
        if self.timeline.selected.is_empty() || self.timeline.is_dragging() || self.timeline.graph.is_dragging() {
            return;
        }
        self.pause();
        self.commit_open_edits();
        self.timeline.scaling = Some(Scaling {
            around: self.whole_frame(),
            before: self.animation.clone(),
            keys: self.timeline.selected.clone(),
            points: self.timeline.graph.selected.clone(),
            grip: None,
            typed: String::new(),
            amount: 1.0,
        });
    }

    /// Puts frames in after the playhead, or takes out the ones after it, with a field to
    /// change how many.
    pub fn change_frames(&mut self, insert: bool) {
        let Some(rig) = self.focused_rig() else { return };
        finish_frames(self);
        self.pause();
        self.commit_open_edits();
        let room = retime::room_for_frames(&self.scene, &self.animation, rig);
        let frames = Frames { insert, after: self.whole_frame(), rig, before: self.animation.clone(), keys: self.timeline.selected.clone(), room, focus: true };
        self.timeline.frames = Some(frames);
        run_frames(self);
    }

    /// The next drag along the timeline marks the preview range.
    pub fn mark_preview(&mut self) {
        self.timeline.marking_preview = self.animation.shown.is_some();
    }

    /// Sets the preview range to what the picked keys cover.
    pub fn preview_selected_keys(&mut self) {
        let frames = || self.timeline.selected.iter().map(|k| k.1);
        if let (Some(start), Some(end)) = (frames().min(), frames().max()) {
            self.edit_animation("Preview range", |a| a.set_preview(Some((start, end))));
        }
    }

    pub fn clear_preview(&mut self) {
        self.timeline.marking_preview = false;
        self.edit_animation("Clear preview range", |a| a.set_preview(None));
    }
}

/// While keys are being scaled, the keyboard types an amount, and Enter and Esc end it.
/// Returns whether they are, when nothing else should take a key.
pub fn scaling_keys(app: &mut KayeApp, ctx: &egui::Context) -> bool {
    let Some(scaling) = &mut app.timeline.scaling else {
        return false;
    };
    type_number(ctx, &mut scaling.typed);
    if app.pressed(ctx, Action::Cancel) {
        cancel_scaling(app);
    } else if app.pressed(ctx, Action::Confirm) {
        finish_scaling(app);
    }
    true
}

/// Adds what's typed this frame to a number typed while something follows the mouse.
pub fn type_number(ctx: &egui::Context, typed: &mut String) {
    ctx.input(|i| {
        for event in &i.events {
            match event {
                egui::Event::Text(text) => typed.extend(text.chars().filter(|c| c.is_ascii_digit() || matches!(c, '.' | '-'))),
                egui::Event::Key { key: egui::Key::Backspace, pressed: true, .. } => {
                    typed.pop();
                }
                _ => {}
            }
        }
    });
}

/// Follows the mouse while keys are being scaled, until a click.
pub(super) fn scale(app: &mut KayeApp, ui: &Ui, layout: &Layout2) {
    let allow_negative = app.settings.animation.allow_negative_frames;
    let Some(scaling) = &mut app.timeline.scaling else {
        return;
    };
    let (mouse, pressed, secondary) = ui.input(|i| (i.pointer.latest_pos(), i.pointer.primary_pressed(), i.pointer.secondary_pressed()));
    if secondary {
        cancel_scaling(app);
        // This right click was for cancelling, not for opening a menu.
        app.suppress_menu = true;
        return;
    }
    let mut wanted = scaling.amount;
    if !scaling.typed.is_empty() {
        wanted = scaling.typed.parse().unwrap_or(1.0);
    } else if let Some(mouse) = mouse.filter(|m| scaling.grip.is_some() || layout.area.contains(*m)) {
        // Started from a menu, it counts from where the mouse reaches the keys.
        let at = layout.frame_at(mouse.x);
        let (start, reach) = *scaling.grip.get_or_insert_with(|| {
            let away = at - scaling.around as f32;
            let nearest = layout.frame_at(layout.area.left() + NEAREST) - layout.start;
            (at, away.abs().max(nearest).copysign(away))
        });
        wanted = 1.0 + (at - start) / reach;
    }
    let earliest = scaling.keys.iter().map(|k| k.1).min().unwrap_or(0);
    let lowest = if allow_negative { -LAST_FRAME } else { earliest.min(0) };
    let (least, most) = retime::scale_limits(&scaling.keys, scaling.around, lowest);
    let amount = wanted.clamp(least, most);
    if amount != scaling.amount {
        scaling.amount = amount;
        let (animation, moves) = retime::scaled(&app.scene, &scaling.before, &scaling.keys, scaling.around, amount);
        app.timeline.selected = moves.iter().map(|((bone, _), frame)| (*bone, *frame)).collect();
        app.timeline.graph.selected = scaling.points.iter().map(|p| graph::Point { frame: moves.get(&(p.bone, p.frame)).copied().unwrap_or(p.frame), ..*p }).collect();
        app.animation = animation;
        app.show_frame();
    }
    if pressed {
        finish_scaling(app);
        // The click ends this and does nothing else, wherever it landed.
        app.swallow_click = true;
    }
}

/// Puts the keys being scaled back. Returns true when there were any.
pub(super) fn cancel_scaling(app: &mut KayeApp) -> bool {
    let Some(scaling) = app.timeline.scaling.take() else {
        return false;
    };
    app.animation = scaling.before;
    app.timeline.selected = scaling.keys;
    app.timeline.graph.selected = scaling.points;
    app.show_frame();
    true
}

fn finish_scaling(app: &mut KayeApp) {
    if let Some(scaling) = app.timeline.scaling.take() {
        if scaling.before != app.animation {
            app.history.push_edit("Scale keys", Vec::new(), scaling.before, app.animation.clone());
            app.history.tag_keys(&scaling.keys, &app.timeline.selected);
        }
    }
}

/// How much the keys are scaled by, in a corner of the keys as the 3D view has it for a move.
pub(super) fn paint_amount(app: &KayeApp, painter: &egui::Painter, layout: &Layout2) {
    if let Some(scaling) = &app.timeline.scaling {
        let typed = if scaling.typed.is_empty() { String::new() } else { format!(" [{}]", scaling.typed) };
        let text = format!("Scale {:.3}{typed}", scaling.amount);
        viewport::overlay_text(painter, layout.area.left_bottom() + vec2(10.0, -22.0), text, egui::FontId::proportional(12.0), theme::overlay());
    }
}

/// Puts the frames in or takes them out again, from how everything was before.
fn run_frames(app: &mut KayeApp) {
    let Some(frames) = &app.timeline.frames else {
        return;
    };
    let count = app.timeline.frame_count;
    let shift = Shift { after: frames.after, count: if frames.insert { count.min(frames.room) } else { -count } };
    let mut animation = frames.before.clone();
    retime::shift_frames(&app.scene, &mut animation, frames.rig, shift);
    app.timeline.selected = frames.keys.iter().filter_map(|(bone, frame)| Some((*bone, shift.moved(*frame)?))).collect();
    app.animation = animation;
    app.show_frame();
    graph::follow_keys(app);
}

/// How many frames, in a box under the playhead. What it does shows as the number changes.
pub(super) fn frames_editor(app: &mut KayeApp, ui: &mut Ui, layout: &Layout2) {
    let Some(frames) = &app.timeline.frames else {
        return;
    };
    let (name, focus) = (if frames.insert { "Insert Frames" } else { "Remove Frames" }, frames.focus);
    let mut count = app.timeline.frame_count;
    // Before the playhead if it fits there, since it's the keys after it that move.
    let x = layout.x(frames.after as f32).clamp(layout.area.left(), layout.area.right());
    let (side, away) = if x - FRAMES_WIDTH > layout.area.left() { (Align2::RIGHT_TOP, -8.0) } else { (Align2::LEFT_TOP, 8.0) };
    let at = pos2(x + away, layout.ruler.bottom() + 6.0);
    let shown = egui::Area::new(egui::Id::unique("kaye frames")).order(egui::Order::Foreground).pivot(side).fixed_pos(at).show(ui.ctx(), |ui| {
        Frame::popup(ui.style()).fill(theme::panel()).inner_margin(egui::Margin::symmetric(8, 5)).show(ui, |ui| {
            theme::sunken(ui);
            ui.horizontal(|ui| {
                ui.label(name);
                ui.add_sized([64.0, 22.0], DragValue::new(&mut count).speed(0.25).range(1..=LAST_FRAME))
            })
            .inner
        })
        .inner
    });
    if focus {
        chrome::type_over(ui.ctx(), &shown.inner, &count.to_string());
        if let Some(frames) = &mut app.timeline.frames {
            frames.focus = false;
        }
    }
    if count != app.timeline.frame_count {
        app.timeline.frame_count = count;
        run_frames(app);
    }
    let (enter, escape, clicked_at) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape), i.pointer.press_origin().filter(|_| i.pointer.any_pressed())));
    if escape {
        cancel_frames(app);
    } else if enter || (!focus && clicked_at.is_some_and(|p| !shown.response.rect.contains(p))) {
        finish_frames(app);
    }
}

fn cancel_frames(app: &mut KayeApp) {
    if let Some(frames) = app.timeline.frames.take() {
        app.animation = frames.before;
        app.timeline.selected = frames.keys;
        app.show_frame();
        graph::follow_keys(app);
    }
}

fn finish_frames(app: &mut KayeApp) {
    if let Some(frames) = app.timeline.frames.take() {
        if frames.before != app.animation {
            let label = if frames.insert { "Insert frames" } else { "Remove frames" };
            app.history.push_edit(label, Vec::new(), frames.before, app.animation.clone());
            app.history.tag_keys(&frames.keys, &app.timeline.selected);
        }
    }
}

/// Marks the preview range from where the mouse went down to where it is now.
pub(super) fn drag_preview(app: &mut KayeApp, layout: &Layout2, mouse: Pos2, released: bool) {
    let Some(Drag::Preview { anchor, before }) = &app.timeline.drag else {
        return;
    };
    let at = layout.frame_at(mouse.x).round() as FrameNumber;
    let lowest = if app.settings.animation.allow_negative_frames { -LAST_FRAME } else { app.animation.start.min(0) };
    let range = (at.min(*anchor).max(lowest), at.max(*anchor).min(LAST_FRAME));
    // Until it has some length, the one there before still counts.
    let wanted = if range.1 > range.0 { Some(range) } else { before.preview() };
    app.animation.set_preview(wanted);
    if released {
        if let Some(Drag::Preview { before, .. }) = app.timeline.drag.take() {
            if before != app.animation {
                app.history.push_edit("Preview range", Vec::new(), before, app.animation.clone());
            }
        }
    }
}

/// The preview range, as a band on the ruler with an edge down either side of the keys.
pub(super) fn paint_preview(app: &KayeApp, painter: &egui::Painter, layout: &Layout2) {
    let Some((start, end)) = app.animation.preview() else {
        return;
    };
    let band = Rect::from_x_y_ranges(layout.x(start as f32)..=layout.x(end as f32), layout.ruler.y_range());
    let shown = band.intersect(layout.ruler);
    if shown.is_positive() {
        painter.rect_filled(shown, 0.0, theme::accent().gamma_multiply(0.28));
    }
    for x in [band.left(), band.right()].into_iter().filter(|x| layout.ruler.x_range().contains(*x)) {
        painter.vline(x, layout.ruler.top()..=layout.area.bottom(), Stroke::new(1.0, theme::accent().gamma_multiply(0.7)));
    }
}
