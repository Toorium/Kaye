//! Turning Live Sync on and off, see `crate::livesync`, and the window that asks which model
//! in Studio a rig is when several could be.

use egui::{Id, Key, Modal, RichText, Ui};

use super::publish_popup::row;
use super::{KayeApp, ToastKind, chrome, theme};
use crate::livesync::{self, Found, LiveSync, Match, State};
use crate::scene::RigId;

#[derive(Default)]
pub struct Live {
    sync: Option<LiveSync>,
    /// What's picked so far for each rig, as a place in what was found.
    picked: Vec<(Match, Option<usize>)>,
}

impl Live {
    pub fn is_on(&self) -> bool {
        self.sync.is_some()
    }

    /// Whether its window is up.
    pub fn is_asking(&self) -> bool {
        !self.picked.is_empty()
    }

    /// Putting the rig back can take Studio a moment, which nobody has to wait for.
    fn stop(&mut self) {
        self.picked.clear();
        if let Some(sync) = self.sync.take() {
            std::thread::spawn(move || drop(sync));
        }
    }
}

impl KayeApp {
    pub fn can_live_sync(&self) -> bool {
        self.live.is_on() || !livesync::wanted(&self.scene).is_empty()
    }

    pub fn toggle_live_sync(&mut self, ctx: &egui::Context) {
        if self.live.is_on() {
            self.live.stop();
        } else {
            self.start_live_sync(ctx);
        }
    }

    fn start_live_sync(&mut self, ctx: &egui::Context) {
        let wanted = livesync::wanted(&self.scene);
        if !wanted.is_empty() {
            let repaint = ctx.clone();
            self.live.sync = Some(LiveSync::start(wanted, livesync::open_line, move || repaint.request_repaint()));
        }
    }

    /// Shows Studio the scene as it was just drawn.
    pub(super) fn update_live_sync(&mut self, ctx: &egui::Context) {
        let Some(sync) = &mut self.live.sync else { return };
        match sync.state() {
            State::Failed(problem) => {
                self.live.stop();
                self.toast(ToastKind::Warning, problem.text());
            }
            // Another project, or a rig that was added, renamed or taken apart.
            _ if livesync::wanted(&self.scene) != sync.wanted => {
                self.live.stop();
                self.start_live_sync(ctx);
            }
            State::Looking => {}
            State::Choosing(matches) => {
                if self.live.picked.is_empty() {
                    self.live.picked = guess(matches);
                }
                ask(self, ctx);
            }
            State::Live(_) => sync.show(&self.scene),
        }
    }
}

/// The best model for each rig, going down the list when it's another rig's already.
fn guess(matches: Vec<Match>) -> Vec<(Match, Option<usize>)> {
    let mut taken: Vec<Found> = Vec::new();
    matches.into_iter().map(|entry| {
        let free = entry.found.iter().position(|f| !taken.contains(f));
        taken.extend(free.map(|at| entry.found[at].clone()));
        (entry, free)
    }).collect()
}

fn ask(app: &mut KayeApp, ctx: &egui::Context) {
    let mut picked = std::mem::take(&mut app.live.picked);
    let several_places = picked.iter().flat_map(|(m, _)| &m.found).any(|f| f.studio != picked[0].0.found[0].studio);
    let label = |found: &Found| if several_places { format!("{} ({})", found.path, found.place) } else { found.path.clone() };
    let (mut start, mut close) = (false, ctx.input(|i| i.key_pressed(Key::Escape)) && !egui::Popup::is_any_open(ctx));
    Modal::new(Id::unique("live_sync")).frame(chrome::dialog_frame(ctx)).show(ctx, |ui| {
        ui.set_width(400.0);
        ui.spacing_mut().item_spacing.y = 6.0;
        chrome::dialog_title(ui, "Live Sync with Studio");
        ui.add_space(2.0);
        ui.label(RichText::new("More than one model in Studio fits. Pick the one to show each rig on.").color(theme::text()));
        ui.add_space(2.0);
        for (at, (entry, choice)) in picked.iter_mut().enumerate() {
            row(ui, &entry.name, |ui: &mut Ui| {
                let width = ui.available_width();
                let shown = choice.map_or_else(|| "None".to_string(), |c| label(&entry.found[c]));
                chrome::dropdown(("live_sync_rig", at)).selected_text(shown).width(width).truncate().show_ui(ui, |ui| {
                    ui.selectable_value(choice, None, "None");
                    for (i, found) in entry.found.iter().enumerate() {
                        ui.selectable_value(choice, Some(i), label(found));
                    }
                });
            });
        }
        let chosen: Vec<_> = picked.iter().filter_map(|(m, c)| c.map(|c| &m.found[c])).collect();
        let twice = chosen.iter().enumerate().any(|(i, f)| chosen[..i].contains(f));
        if twice {
            ui.label(RichText::new("Two rigs can't be the same model.").color(theme::warning()));
        }
        ui.add_space(6.0);
        chrome::dialog_buttons(ui, |ui| {
            start = ui.add_enabled(!chosen.is_empty() && !twice, chrome::main_button("Start")).clicked();
            close |= ui.add(chrome::dialog_button("Cancel")).clicked();
        });
    });
    if close {
        app.live.stop();
        return;
    }
    if start && let Some(sync) = &app.live.sync {
        let chosen: Vec<(RigId, Found)> = picked.iter().filter_map(|(m, c)| Some((m.rig, m.found[(*c)?].clone()))).collect();
        sync.choose(chosen);
        return;
    }
    app.live.picked = picked;
}

/// Shows in the top bar while it's on.
pub fn sign(app: &KayeApp, ui: &mut Ui) {
    let Some(sync) = &app.live.sync else { return };
    let (text, color) = match sync.state() {
        State::Live(_) => ("Live in Studio", theme::text()),
        _ => ("Finding Studio...", theme::text_dim()),
    };
    ui.label(RichText::new(text).color(color)).on_hover_text("Your rig in Roblox Studio shows the pose you have here.\nTurn this off in File > Live Sync with Studio, and the rig goes back to how it was.\n\nStudio can't redo what you undid there once the pose here changes.");
    ui.add_space(8.0);
}
