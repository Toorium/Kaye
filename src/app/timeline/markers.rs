//! The Markers row: named moments in the animation showing, which a game waits for with
//! `GetMarkerReachedSignal`. The row only shows once the animation has a marker. M adds
//! one at the playhead, a drag moves it, and a double click or its menu renames it.

use egui::{Align2, FontId, Frame, Pos2, Rect, Shape, Stroke, Ui, pos2};

use super::{Drag, KEY_PICK, Layout2, ROW_HEIGHT, row_y};
use crate::animation::{FrameNumber, MARKER_NAME};
use crate::app::{BottomTab, KayeApp, chrome, theme};
use crate::settings::Action;

const NAME_FONT: FontId = FontId::proportional(theme::SMALL_SIZE);
/// From a flag to its name.
const NAME_GAP: f32 = 8.0;
/// A box to type in. A grid gives a text box only the room its column has so far, so it
/// has to be told its size.
const FIELD: egui::Vec2 = egui::vec2(150.0, 20.0);

/// A marker's name and value open to type in, by its animation and place in its list.
#[derive(Clone, Copy, Debug)]
pub(super) struct Edit {
    clip: usize,
    index: usize,
    /// The name field takes the keyboard on the first frame it shows.
    focus: bool,
}

/// The selected marker of the animation showing.
pub(super) fn selected(app: &KayeApp) -> Option<usize> {
    let (clip, index) = app.timeline.marker?;
    (app.animation.shown == Some(clip) && index < app.animation.markers().len()).then_some(index)
}

/// The markers in the order they run along the row, each with where its flag stands and
/// where its name has to end, which is at the next marker.
fn along(app: &KayeApp, layout: &Layout2) -> Vec<(usize, f32, f32)> {
    let markers = app.animation.markers();
    let mut order: Vec<usize> = (0..markers.len()).collect();
    order.sort_by_key(|i| (markers[*i].frame, *i));
    let flags: Vec<f32> = order.iter().map(|i| layout.x(markers[*i].frame as f32)).collect();
    order.into_iter().enumerate().map(|(place, index)| (index, flags[place], flags.get(place + 1).copied().unwrap_or(layout.area.right()))).collect()
}

/// The marker under the mouse on the Markers row: the closest flag, or the name it's over.
pub(super) fn hit(app: &KayeApp, ctx: &egui::Context, layout: &Layout2, pos: Pos2) -> Option<usize> {
    let along = along(app, layout);
    let flag = along.iter().map(|(i, x, _)| (*i, (x - pos.x).abs())).filter(|(_, d)| *d <= KEY_PICK).min_by(|a, b| a.1.total_cmp(&b.1));
    if let Some((index, _)) = flag {
        return Some(index);
    }
    let (index, x, end) = *along.iter().rfind(|(_, x, _)| *x < pos.x)?;
    let name = app.animation.markers()[index].name.clone();
    let width = ctx.fonts_mut(|f| f.layout_no_wrap(name, NAME_FONT, theme::text())).size().x;
    (pos.x <= (x + NAME_GAP + width).min(end)).then_some(index)
}

/// A press on the Markers row: picks the marker there and starts moving it.
pub(super) fn press(app: &mut KayeApp, ctx: &egui::Context, layout: &Layout2, pos: Pos2) {
    let Some(clip) = app.animation.shown else {
        return;
    };
    let Some(index) = hit(app, ctx, layout, pos) else {
        app.timeline.marker = None;
        return;
    };
    app.timeline.marker = Some((clip, index));
    app.timeline.selected.clear();
    app.timeline.unpick_strips();
    app.pause();
    app.commit_open_edits();
    app.timeline.drag = Some(Drag::Marker { index, grab: layout.frame_at(pos.x).round() as FrameNumber, before: app.animation.clone(), delta: 0 });
}

/// Moves the marker being dragged, and stores the move once the mouse lets go. Letting go of
/// a double click opens the marker to rename.
pub(super) fn drag(app: &mut KayeApp, layout: &Layout2, mouse: Pos2, released: bool, double: bool) {
    let Some(Drag::Marker { index, grab, before, delta }) = &mut app.timeline.drag else {
        return;
    };
    let Some(from) = before.markers().get(*index).map(|m| m.frame) else {
        app.timeline.drag = None;
        return;
    };
    let lowest = if app.settings.animation.allow_negative_frames { FrameNumber::MIN } else { (-from).min(0) };
    let wanted = (layout.frame_at(mouse.x).round() as FrameNumber - *grab).max(lowest);
    if wanted != *delta {
        *delta = wanted;
        let mut moved = before.clone();
        if let Some(marker) = moved.markers_mut().and_then(|m| m.get_mut(*index)) {
            marker.frame = from + wanted;
        }
        app.animation = moved;
    }
    if released {
        if let Some(Drag::Marker { index, before, delta, .. }) = app.timeline.drag.take() {
            if delta != 0 {
                app.history.push_edit("Move marker", Vec::new(), before, app.animation.clone());
            } else if let Some(clip) = app.animation.shown.filter(|_| double) {
                app.timeline.marker_edit = Some(Edit { clip, index, focus: true });
            }
        }
    }
}

/// The row's name down the side, and each marker as a flag with its name beside it.
pub(super) fn paint_row(app: &KayeApp, list_painter: &egui::Painter, key_painter: &egui::Painter, layout: &Layout2, list: Rect, y: f32) {
    list_painter.text(pos2(list.left() + super::NAME_X, y), Align2::LEFT_CENTER, "Markers", theme::font(), theme::text());
    let chosen = selected(app);
    for (index, x, next) in along(app, layout) {
        let marker = &app.animation.markers()[index];
        if next < layout.area.left() || x > layout.area.right() + 10.0 {
            continue;
        }
        let picked = chosen == Some(index);
        if picked {
            key_painter.vline(x, layout.area.y_range(), Stroke::new(1.0, theme::accent().gamma_multiply(0.45)));
        }
        let fill = if picked { theme::accent() } else { theme::text() };
        let flag = vec![pos2(x - 5.0, y - 5.0), pos2(x + 5.0, y - 5.0), pos2(x, y + 5.0)];
        key_painter.add(Shape::convex_polygon(flag, fill, Stroke::new(1.0, theme::window())));
        let text_area = Rect::from_x_y_ranges((x + NAME_GAP)..=(next - 4.0), (y - ROW_HEIGHT * 0.5)..=(y + ROW_HEIGHT * 0.5)).intersect(layout.area);
        if text_area.width() > 6.0 {
            let color = if picked { theme::ink() } else { theme::text_dim() };
            key_painter.with_clip_rect(text_area).text(pos2(x + NAME_GAP, y - 1.0), Align2::LEFT_CENTER, &marker.name, NAME_FONT, color);
        }
    }
}

/// The name and value of the marker being renamed, under its flag.
pub(super) fn editor(app: &mut KayeApp, ui: &mut Ui, layout: &Layout2) {
    let Some(edit) = app.timeline.marker_edit else {
        return;
    };
    let marker = app.animation.markers().get(edit.index).filter(|_| app.animation.shown == Some(edit.clip) && app.bottom_tab == BottomTab::Timeline).cloned();
    let Some(marker) = marker else {
        app.timeline.marker_edit = None;
        return;
    };
    let at = pos2(layout.x(marker.frame as f32) - 12.0, row_y(app, layout, 1) + ROW_HEIGHT * 0.5 + 2.0);
    let (mut name, mut value) = (marker.name.clone(), marker.value.clone());
    let shown = egui::Area::new(egui::Id::unique("kaye marker editor")).order(egui::Order::Foreground).fixed_pos(at).show(ui.ctx(), |ui| {
        Frame::popup(ui.style()).fill(theme::panel()).show(ui, |ui| {
            theme::sunken(ui);
            egui::Grid::new("marker fields").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                ui.label("Name");
                let name_field = ui.add_sized(FIELD, egui::TextEdit::singleline(&mut name));
                ui.end_row();
                ui.label("Value");
                let value_field = ui.add_sized(FIELD, egui::TextEdit::singleline(&mut value));
                ui.end_row();
                (name_field, value_field)
            })
            .inner
        })
        .inner
    });
    let (name_field, value_field) = shown.inner;
    if edit.focus {
        chrome::type_over(ui.ctx(), &name_field, &name);
        if let Some(open) = &mut app.timeline.marker_edit {
            open.focus = false;
        }
    }
    let index = edit.index;
    if name_field.changed() || value_field.changed() {
        app.touch_keys("Rename marker", |a| {
            if let Some(marker) = a.markers_mut().and_then(|m| m.get_mut(index)) {
                marker.name = name.clone();
                marker.value = value.clone();
            }
        });
    }
    let (enter, escape, clicked_at) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape), i.pointer.press_origin().filter(|_| i.pointer.any_pressed())));
    let clicked_away = !edit.focus && clicked_at.is_some_and(|p| !shown.response.rect.contains(p));
    if enter || escape || clicked_away {
        app.timeline.marker_edit = None;
        // A game can't listen for a marker with no name.
        if app.animation.markers().get(index).is_some_and(|m| m.name.trim().is_empty()) {
            app.touch_keys("Rename marker", |a| {
                if let Some(marker) = a.markers_mut().and_then(|m| m.get_mut(index)) {
                    marker.name = MARKER_NAME.to_string();
                }
            });
        }
        app.commit_live_edit();
    }
}

/// The right click menu of a marker.
pub(super) fn menu(app: &mut KayeApp, ui: &mut Ui, index: usize) {
    let Some(clip) = app.animation.shown else {
        return;
    };
    if chrome::item(ui, "Rename Marker", "", true) {
        app.timeline.marker_edit = Some(Edit { clip, index, focus: true });
    }
    if chrome::item(ui, "Jump to Marker", "", true) {
        if let Some(frame) = app.animation.markers().get(index).map(|m| m.frame) {
            app.pause();
            app.set_frame(frame as f32);
        }
    }
    ui.separator();
    if chrome::item(ui, "Delete Marker", &app.key_text(Action::DeleteSelectedKeys), true) {
        app.delete_marker(index);
    }
}

impl KayeApp {
    /// Adds a marker at the playhead to the animation showing, with its name open to type.
    pub fn add_marker(&mut self) {
        let Some(clip) = self.animation.shown else {
            return;
        };
        let frame = self.whole_frame();
        let mut added = None;
        self.edit_animation("Add marker", |a| added = a.add_marker(frame, MARKER_NAME));
        let Some(index) = added else {
            return;
        };
        self.timeline.selected.clear();
        self.timeline.marker = Some((clip, index));
        if self.bottom_tab == BottomTab::Timeline {
            self.timeline.marker_edit = Some(Edit { clip, index, focus: true });
        }
    }

    pub fn delete_marker(&mut self, index: usize) {
        self.edit_animation("Delete marker", |a| {
            if let Some(markers) = a.markers_mut().filter(|m| index < m.len()) {
                markers.remove(index);
            }
        });
        self.timeline.marker = None;
        self.timeline.marker_edit = None;
    }

    /// Deletes the selected marker while no keys are picked. Returns whether it did.
    pub fn delete_selected_marker(&mut self) -> bool {
        match selected(self).filter(|_| self.timeline.selected.is_empty()) {
            Some(index) => {
                self.delete_marker(index);
                true
            }
            None => false,
        }
    }
}

