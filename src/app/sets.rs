//! Selection sets: some of a rig's bones kept under a name, so one click picks them all again.
//! They're listed in Properties and in the right-click menu of the 3D view.

use egui::{Align2, Button, FontId, Rect, Sense, Ui, Vec2, pos2, vec2};

use super::icons::{self, Icon};
use super::{KayeApp, Named, PropsTab, chrome, side, theme};
use crate::scene::{BoneId, RigId};

const ROW_HEIGHT: f32 = 20.0;

impl KayeApp {
    /// The rig whose sets are showing. Cameras and shapes are a single bone, with nothing to sort.
    fn rig_with_sets(&self) -> Option<RigId> {
        self.focused_rig().filter(|rig| !self.scene.rigs[*rig].kind.is_single())
    }

    /// The picked bones a set of this rig could hold.
    fn picked_in(&self, rig: RigId) -> Vec<BoneId> {
        self.selected_bones().into_iter().filter(|b| self.scene.bones[*b].rig == rig).collect()
    }

    /// Keeps the picked bones as a set and starts naming it.
    fn new_set(&mut self, rig: RigId) {
        let bones = self.picked_in(rig);
        let mut set = 0;
        self.edit_rig("New selection set", |scene, _| set = scene.add_set(rig, bones));
        self.props_tab = PropsTab::Item;
        self.start_rename(Named::Set(rig, set));
    }

    fn pick_set(&mut self, rig: RigId, set: usize, add: bool) {
        self.select_bones(self.scene.set_bones(rig, set), add);
        self.scroll_to_selection = true;
    }

    pub fn rename_set(&mut self, rig: RigId, set: usize, name: String) {
        let name = name.trim().to_string();
        if !name.is_empty() && self.scene.rigs[rig].sets.get(set).is_some_and(|s| s.name != name) {
            self.edit_rig("Rename selection set", |scene, _| scene.rigs[rig].sets[set].name = name);
        }
    }
}

/// What a row or its menu asked for, which waits until every row is drawn.
enum Change {
    Pick { add: bool },
    Rename,
    Replace,
    Delete,
}

/// The sets of the rig being worked on, as a section of Properties.
pub fn section(app: &mut KayeApp, ui: &mut Ui) {
    let Some(rig) = app.rig_with_sets() else {
        return;
    };
    let picked = app.picked_in(rig);
    let count = app.scene.rigs[rig].sets.len();
    if count == 0 && picked.is_empty() {
        return;
    }
    let naming = app.renaming.as_ref().is_some_and(|r| matches!(r.of, Named::Set(of, _) if of == rig));
    let mut change = None;
    let mut add = false;
    side::section_held_open(ui, "Selection Sets", naming, |ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        for set in 0..count {
            change = change.take().or(row(app, ui, rig, set, &picked).map(|c| (set, c)));
        }
        if !picked.is_empty() {
            ui.add_space(if count == 0 { 0.0 } else { 3.0 });
            add = side::wide_button(ui, "New Set").clicked();
        }
    });
    if add {
        app.new_set(rig);
    }
    match change {
        Some((set, Change::Pick { add })) => app.pick_set(rig, set, add),
        Some((set, Change::Rename)) => app.start_rename(Named::Set(rig, set)),
        Some((set, Change::Replace)) => app.edit_rig("Replace selection set", |scene, _| scene.rigs[rig].sets[set].bones = picked),
        Some((set, Change::Delete)) => app.edit_rig("Delete selection set", |scene, _| {
            scene.rigs[rig].sets.remove(set);
        }),
        None => {}
    }
}

fn row(app: &mut KayeApp, ui: &mut Ui, rig: RigId, set: usize, picked: &[BoneId]) -> Option<Change> {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    let bones = app.scene.set_bones(rig, set);
    let is_picked = !bones.is_empty() && bones.len() == picked.len() && bones.iter().all(|b| picked.contains(b));
    let close = Rect::from_center_size(rect.right_center() - vec2(12.0, 0.0), Vec2::splat(ROW_HEIGHT));
    let mouse = ui.input(|i| i.pointer.hover_pos());
    let on_close = response.hovered() && mouse.is_some_and(|at| close.contains(at));

    let painter = ui.painter_at(rect);
    let hovered = response.hovered() || response.context_menu_opened();
    if is_picked {
        painter.rect_filled(rect, 0.0, theme::active_row());
    } else if hovered {
        painter.rect_filled(rect, 0.0, theme::field_hover());
    }
    let naming = app.renaming.as_ref().is_some_and(|r| r.of == Named::Set(rig, set));
    if naming {
        ui.scroll_to_rect(rect, None);
        side::rename_field(app, ui, Rect::from_min_max(rect.min + vec2(5.0, 1.0), pos2(close.left(), rect.bottom() - 1.0)));
    } else {
        let color = if is_picked || hovered { theme::ink() } else { theme::text() };
        painter.with_clip_rect(Rect::from_min_max(rect.min, pos2(close.left(), rect.bottom()))).text(
            rect.left_center() + vec2(8.0, 0.0),
            Align2::LEFT_CENTER,
            &app.scene.rigs[rig].sets[set].name,
            FontId::proportional(12.0),
            color,
        );
    }
    if hovered && !naming {
        icons::paint(&painter, Rect::from_center_size(close.center(), Vec2::splat(12.0)), Icon::Close, if on_close { theme::ink() } else { theme::text_dim() });
    }

    let mut change = None;
    response.context_menu(|ui| {
        chrome::menu_rows(ui);
        let mut choose = |ui: &mut Ui, label: &str, enabled: bool, to: Change| {
            if ui.add_enabled(enabled, Button::new(label)).clicked() {
                change = Some(to);
                ui.close();
            }
        };
        choose(ui, "Rename", true, Change::Rename);
        choose(ui, "Replace with Selection", !picked.is_empty() && !is_picked, Change::Replace);
        ui.separator();
        choose(ui, "Delete", true, Change::Delete);
    });
    if response.clicked() && on_close {
        change = Some(Change::Delete);
    } else if response.double_clicked() {
        change = Some(Change::Rename);
    } else if response.clicked() {
        change = Some(Change::Pick { add: ui.input(|i| i.modifiers.shift || i.modifiers.command) });
    }
    change
}

/// The same sets as a menu, so they can be picked without leaving the 3D view. Returns whether
/// there was anything to put in it.
pub fn menu(app: &mut KayeApp, ui: &mut Ui) -> bool {
    let Some(rig) = app.rig_with_sets() else {
        return false;
    };
    let names: Vec<String> = app.scene.rigs[rig].sets.iter().map(|s| s.name.clone()).collect();
    let can_add = !app.picked_in(rig).is_empty();
    if names.is_empty() && !can_add {
        return false;
    }
    chrome::menu(ui, "Selection Sets", |ui| {
        for (set, name) in names.iter().enumerate() {
            if ui.button(name).clicked() {
                app.pick_set(rig, set, ui.input(|i| i.modifiers.shift || i.modifiers.command));
                ui.close();
            }
        }
        if can_add {
            if !names.is_empty() {
                ui.separator();
            }
            if ui.button("New Set").clicked() {
                app.new_set(rig);
                ui.close();
            }
        }
    });
    true
}
