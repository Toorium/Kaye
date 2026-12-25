//! The Clean Up Keys box: a slider for how far the motion may stray, and how many keys that
//! leaves. The keys thin out as it moves, and the animation can be played to see it. It's one
//! undo step from the start, which the slider rewrites, so anything else done meanwhile simply
//! comes after it.

use std::collections::HashSet;

use egui::{Align2, Area, Id, Order, RichText, Slider, SliderClamping, Ui, vec2};

use super::rig_mode::Mode;
use super::{KayeApp, ToastKind, chrome, theme};
use crate::animation::{Animation, KeyId};
use crate::settings::Action;
use crate::simplify::{self, CleanUp};

pub struct Cleaning {
    clean: CleanUp,
    before: Animation,
    /// The keys that were picked when it opened.
    picked: HashSet<KeyId>,
    allowed: f32,
    left: usize,
    /// Whether there's a step in the history, which there isn't until something changes.
    pushed: bool,
    /// The history as this left it. When it's different, something else has been done since.
    revision: u64,
}

impl KayeApp {
    /// Every key of the animation playing on the rig in focus.
    pub fn rig_keys(&self) -> Vec<KeyId> {
        let bones = self.focused_rig().map_or_else(Vec::new, |rig| self.scene.live_bones(rig));
        let tracks = bones.into_iter().filter_map(|b| Some((b, self.animation.tracks.get(&b)?)));
        tracks.flat_map(|(b, track)| track.keys.iter().map(move |k| (b, k.frame))).collect()
    }

    /// Thins these keys out and opens the box that says by how much.
    pub fn clean_up_keys(&mut self, keys: &[KeyId]) {
        self.commit_open_edits();
        self.correcting = None;
        let Some(clean) = CleanUp::new(&self.scene, &self.animation, keys) else {
            self.toast(ToastKind::Warning, "There are no keys to clean up.");
            return;
        };
        self.clean_up = Some(Cleaning {
            left: clean.keys,
            clean,
            before: self.animation.clone(),
            picked: self.timeline.selected.clone(),
            allowed: simplify::ALLOWED,
            pushed: false,
            revision: self.history.revision(),
        });
        self.slide_clean_up();
    }

    fn slide_clean_up(&mut self) {
        let Some(mut cleaning) = self.clean_up.take() else {
            return;
        };
        let mut animation = cleaning.before.clone();
        cleaning.left = cleaning.clean.apply(&mut animation, cleaning.allowed);
        self.timeline.selected = cleaning.picked.iter().filter(|(b, f)| animation.key_at(*b, *f).is_some()).copied().collect();
        if cleaning.pushed {
            self.history.amend(&animation, &self.timeline.selected);
            self.animation = animation;
            self.show_frame();
            super::graph::prune(self);
        } else {
            self.edit_animation("Clean Up Keys", |a| *a = animation);
            cleaning.pushed = self.history.revision() != cleaning.revision;
            if cleaning.pushed {
                self.history.tag_keys(&cleaning.picked, &self.timeline.selected);
            }
        }
        cleaning.revision = self.history.revision();
        self.clean_up = Some(cleaning);
    }

    fn finish_clean_up(&mut self) {
        // Nothing to undo if it left every key where it was.
        if self.clean_up.as_ref().is_some_and(|c| c.before == self.animation) {
            self.cancel_clean_up();
        }
        self.clean_up = None;
    }

    fn cancel_clean_up(&mut self) {
        if self.clean_up.take().is_some_and(|c| c.pushed) {
            self.history.take_back(&mut self.scene, &mut self.animation);
            self.after_history();
        }
    }
}

/// Enter and Esc end it, and every other key still does what it does. Returns whether it took one.
pub fn keys(app: &mut KayeApp, ctx: &egui::Context) -> bool {
    if app.clean_up.is_none() {
        return false;
    }
    if app.pressed(ctx, Action::Cancel) {
        app.cancel_clean_up();
    } else if app.pressed(ctx, Action::Confirm) {
        app.finish_clean_up();
    } else {
        return false;
    }
    true
}

/// The box itself, which can be dragged anywhere. It starts out in the bottom right of the 3D
/// view, clear of the character.
pub fn window(app: &mut KayeApp, ctx: &egui::Context, view: egui::Rect) {
    let (revision, animating) = (app.history.revision(), app.mode == Mode::Animation);
    app.clean_up.take_if(|cleaning| cleaning.revision != revision || !animating);
    let Some(cleaning) = &mut app.clean_up else {
        return;
    };
    let was = cleaning.allowed;
    let area = Area::new(Id::unique("clean_up")).order(Order::Foreground).movable(true).pivot(Align2::RIGHT_BOTTOM);
    let shown = area.default_pos(view.right_bottom() - vec2(12.0, 12.0)).show(ctx, |ui| {
        chrome::dialog_frame(ctx).show(ui, |ui| contents(ui, cleaning)).inner
    });
    if cleaning.allowed != was {
        app.slide_clean_up();
    }
    match shown.inner {
        Some(true) => app.finish_clean_up(),
        Some(false) => app.cancel_clean_up(),
        None => {}
    }
}

/// Returns true for Apply and false for Cancel.
fn contents(ui: &mut Ui, cleaning: &mut Cleaning) -> Option<bool> {
    ui.set_width(286.0);
    chrome::dialog_title(ui, "Clean Up Keys");
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.label("Tolerance");
        theme::sunken(ui);
        ui.spacing_mut().slider_width = 138.0;
        ui.add(Slider::new(&mut cleaning.allowed, 0.001..=0.5).logarithmic(true).clamping(SliderClamping::Edits).max_decimals(3).suffix(" studs"));
    });
    ui.add_space(6.0);
    ui.label(RichText::new(format!("{} to {} keys", cleaning.clean.keys, cleaning.left)).color(theme::text_dim()));
    ui.add_space(12.0);
    chrome::dialog_buttons(ui, |ui| {
        let apply = ui.add(chrome::main_button("Apply")).clicked();
        let cancel = ui.add(chrome::dialog_button("Cancel")).clicked();
        (apply || cancel).then_some(apply)
    })
}
