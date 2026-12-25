//! The Publish to Roblox window: which animation, what to call it and whose it is, then the
//! ID it gets. The upload runs on another thread, see `crate::publish`, and carries on if the
//! window is closed. It comes back up with how that went.

use std::sync::mpsc::{Receiver, TryRecvError, channel};

use egui::{Id, Key, Modal, RichText, Spinner, TextEdit, Ui, vec2};

use super::{KayeApp, chrome, theme};
use crate::animation::OnRoblox;
use crate::export;
use crate::login::Login;
use crate::publish::{self, Account, Creator, Published, Trouble, Upload};
use crate::scene::RigId;

const WIDTH: f32 = 400.0;
const LABELS: f32 = 78.0;
const ROW: f32 = 24.0;

#[derive(Default)]
pub struct PublishPopup {
    form: Option<Form>,
    /// The last login Roblox was asked about, and what it said.
    account: Option<(Login, Result<Account, Trouble>)>,
    checking: Option<(Login, Receiver<Result<Account, Trouble>>)>,
    sending: Option<Sending>,
}

struct Form {
    /// The animation's place in `Animation::clips`.
    clip: usize,
    name: String,
    description: String,
    creator: Creator,
    trouble: Option<Trouble>,
    done: Option<Published>,
    /// It has only just opened, and nothing has the keyboard yet.
    opening: bool,
    /// Closed while an upload was still going.
    hidden: bool,
}

struct Sending {
    answer: Receiver<Result<Published, Trouble>>,
    /// The rig and animation to note the ID on, unless the project has been closed since.
    from: Option<(RigId, String)>,
    creator: Creator,
}

/// What the buttons asked for.
#[derive(Default)]
struct Asked {
    publish: bool,
    close: bool,
    change_key: bool,
}

impl PublishPopup {
    pub fn is_open(&self) -> bool {
        self.form.as_ref().is_some_and(|f| !f.hidden)
    }

    /// The project is going, so an ID still on its way has nothing left to be noted on.
    pub fn leave_project(&mut self) {
        match &mut self.sending {
            Some(sending) => sending.from = None,
            None => self.form = None,
        }
    }

    pub(super) fn account(&self, login: &Login) -> Option<&Result<Account, Trouble>> {
        self.account.as_ref().filter(|(about, _)| about == login).map(|(_, account)| account)
    }

    /// Its permissions can be changed on Roblox without the key changing.
    pub(super) fn forget_account(&mut self) {
        self.account = None;
    }

    /// Asks Roblox who it is, once for each login.
    pub(super) fn check(&mut self, login: &Login, ctx: &egui::Context) {
        if let Some((about, answer)) = &self.checking {
            match answer.try_recv() {
                Ok(account) => self.account = Some((about.clone(), account)),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => self.account = Some((about.clone(), Err(Trouble::Unclear))),
            }
            self.checking = None;
        }
        if self.account(login).is_some() {
            return;
        }
        let (tx, rx) = channel();
        let (about, repaint) = (login.clone(), ctx.clone());
        self.checking = Some((login.clone(), rx));
        std::thread::spawn(move || {
            let _ = tx.send(publish::account(&publish::servers(), &about));
            repaint.request_repaint();
        });
    }
}

impl KayeApp {
    /// The animations there are to publish, as places in `Animation::clips`.
    fn publishable(&self) -> Vec<usize> {
        (0..self.animation.clips.len()).filter(|c| {
            let rig = self.animation.clips[*c].rig;
            !self.scene.live_bones(rig).is_empty() && self.scene.rigs[rig].kind != crate::scene::RigKind::Lighting
        }).collect()
    }

    /// The animation Publish to Roblox would start with.
    pub fn clip_to_publish(&self) -> Option<usize> {
        self.export_rig().and_then(|rig| self.animation.active_clip(rig))
    }

    /// Opens the window on an animation. Without an account it asks for that first.
    pub fn open_publish(&mut self, clip: usize) {
        if let (Some(form), true) = (&mut self.publish.form, self.publish.sending.is_some()) {
            form.hidden = false;
            return;
        }
        self.pause();
        if self.may_upload() {
            self.publish.form = Some(self.publish_form(clip));
        }
    }

    /// The same, for an AI app that has a name and description ready. Whether it goes up is
    /// still up to whoever is at the window. Returns false if the window is already in use.
    pub fn offer_publish(&mut self, clip: usize, name: Option<String>, description: Option<String>) -> bool {
        if self.publish.form.is_some() {
            return false;
        }
        self.open_publish(clip);
        if let Some(form) = &mut self.publish.form {
            form.name = name.map_or(std::mem::take(&mut form.name), |n| cut(&n, publish::NAME_LENGTH));
            form.description = description.map_or(String::new(), |d| cut(&d, publish::DESCRIPTION_LENGTH));
        }
        true
    }

    fn publish_form(&self, clip: usize) -> Form {
        let clips = &self.animation.clips;
        // Whoever has this one, or else the project's others, since those are for one game.
        let last = clips[clip].published.or_else(|| clips.iter().rev().find_map(|c| c.published));
        Form {
            clip,
            name: cut(&clips[clip].name, publish::NAME_LENGTH),
            description: String::new(),
            creator: last.and_then(|p| p.group).map_or(Creator::Me, Creator::Group),
            trouble: None,
            done: None,
            opening: true,
            hidden: false,
        }
    }

    fn send_to_roblox(&mut self, ctx: &egui::Context) {
        let login = self.login();
        let (Some(Ok(account)), Some(form)) = (self.publish.account(&login), &self.publish.form) else {
            return;
        };
        let (user, clip, creator) = (account.user, form.clip, form.creator);
        let name = form.name.trim().to_string();
        // Roblox wants a description, so one left empty is the name again.
        let description = Some(form.description.trim()).filter(|d| !d.is_empty()).unwrap_or(&name).to_string();
        self.animation.store_range();
        let (scene, animation) = (self.scene.clone(), self.animation.clone());
        let from = Some((animation.clips[clip].rig, animation.clips[clip].name.clone()));
        let (tx, rx) = channel();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let file = export::clip_bytes(&scene, &animation, clip).map_err(Trouble::File);
            let _ = tx.send(file.and_then(|file| publish::publish(&publish::servers(), &login, user, &Upload { name, description, creator, kind: publish::Kind::Animation, file })));
            repaint.request_repaint();
        });
        self.publish.sending = Some(Sending { answer: rx, from, creator });
    }

    fn poll_publish(&mut self) {
        let Some(sending) = &self.publish.sending else { return };
        let answer = match sending.answer.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(Trouble::Unclear),
        };
        let Some(sending) = self.publish.sending.take() else { return };
        if let (Ok(published), Some((rig, name))) = (&answer, &sending.from) {
            let group = match sending.creator {
                Creator::Me => None,
                Creator::Group(id) => Some(id),
            };
            if let Some(clip) = self.animation.clips.iter_mut().find(|c| c.rig == *rig && c.name == *name) {
                clip.published = Some(OnRoblox { id: published.id, group });
            }
        }
        if let Some(form) = &mut self.publish.form {
            form.hidden = false;
            match answer {
                Ok(published) => form.done = Some(published),
                Err(trouble) => form.trouble = Some(trouble),
            }
        }
    }
}

fn cut(text: &str, length: usize) -> String {
    text.trim().chars().take(length).collect()
}

/// How an ID is written wherever Roblox wants one.
fn address(id: u64) -> String {
    format!("rbxassetid://{id}")
}

pub fn window(app: &mut KayeApp, ctx: &egui::Context) {
    // Not in the middle of a drag, which it would cut off.
    if !ctx.input(|i| i.pointer.any_down()) {
        app.poll_publish();
    }
    if !app.publish.is_open() || app.connect.is_open() {
        return;
    }
    let login = app.login();
    let sending = app.publish.sending.is_some();
    // The window for the key was closed without one.
    if login.is_empty() && !sending {
        app.publish.form = None;
        return;
    }
    app.publish.check(&login, ctx);
    let clips = app.publishable();
    let Some(mut form) = app.publish.form.take() else { return };
    // Undo can take the animation away while this is open, which keeps the window as it is.
    if !clips.contains(&form.clip) {
        match clips.first() {
            Some(first) => form.clip = *first,
            None if !sending && form.done.is_none() => return,
            None => {}
        }
    }
    let mut asked = Asked::default();
    // Clicking outside is ignored, since what's typed would be gone.
    // Each has its own size, which egui remembers by its ID.
    let shown = if form.done.is_some() { "published_to_roblox" } else { "publish_to_roblox" };
    Modal::new(Id::unique(shown)).frame(chrome::dialog_frame(ctx)).show(ctx, |ui| {
        ui.set_width(WIDTH);
        ui.spacing_mut().item_spacing.y = 6.0;
        match form.done {
            Some(published) => result(ui, &form.name, published, &mut asked),
            None => {
                chrome::dialog_title(ui, "Publish to Roblox");
                ui.add_space(4.0);
                ui.add_enabled_ui(!sending, |ui| fields(app, ui, &mut form, &clips, &login));
                ending(app, ui, &form, &login, &mut asked);
            }
        }
    });
    asked.close |= ctx.input(|i| i.key_pressed(Key::Escape)) && !egui::Popup::is_any_open(ctx);
    if asked.close {
        form.hidden = true;
    }
    // One that's still going up needs it for how that went.
    if !asked.close || sending {
        app.publish.form = Some(form);
    }
    if asked.publish {
        if let Some(form) = &mut app.publish.form {
            form.trouble = None;
        }
        app.send_to_roblox(ctx);
    }
    if asked.change_key {
        if let Some(form) = &mut app.publish.form {
            form.trouble = None;
        }
        // Its permissions can be changed on Roblox without the key changing.
        app.publish.account = None;
        if app.change_account() && let Some(form) = &mut app.publish.form {
            form.hidden = true;
        }
    }
}

/// A field with its name in front of it.
pub(super) fn row(ui: &mut Ui, label: &str, content: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(vec2(LABELS, ROW), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_width(LABELS);
            ui.label(RichText::new(label).color(theme::text_dim()));
        });
        ui.vertical(|ui| {
            theme::sunken(ui);
            ui.spacing_mut().interact_size.y = ROW;
            content(ui);
        });
    });
}

fn fields(app: &KayeApp, ui: &mut Ui, form: &mut Form, clips: &[usize], login: &Login) {
    let all = &app.animation.clips;
    let several_rigs = clips.iter().any(|c| all[*c].rig != all[clips[0]].rig);
    let title = |clip: usize| {
        let Some(clip) = all.get(clip) else { return String::new() };
        if several_rigs { format!("{} - {}", app.scene.rigs[clip.rig].name, clip.name) } else { clip.name.clone() }
    };
    row(ui, "Animation", |ui| {
        let width = ui.available_width();
        chrome::dropdown("publish_animation").selected_text(title(form.clip)).width(width).truncate().show_ui(ui, |ui| {
            for clip in clips {
                if ui.selectable_label(form.clip == *clip, title(*clip)).clicked() && form.clip != *clip {
                    let description = std::mem::take(&mut form.description);
                    *form = Form { description, ..app.publish_form(*clip) };
                }
            }
        });
    });
    row(ui, "Name", |ui| {
        let field = ui.add(TextEdit::singleline(&mut form.name).char_limit(publish::NAME_LENGTH).align(egui::Align2::LEFT_CENTER).desired_width(f32::INFINITY));
        if std::mem::take(&mut form.opening) {
            chrome::type_over(ui.ctx(), &field, &form.name);
        }
    });
    row(ui, "Description", |ui| {
        ui.add(TextEdit::multiline(&mut form.description).char_limit(publish::DESCRIPTION_LENGTH).desired_rows(3).desired_width(f32::INFINITY));
    });
    creator_row(app, ui, login, &mut form.creator);
    if let Some(last) = all.get(form.clip).and_then(|c| c.published) {
        row(ui, "Last ID", |ui| id_field(ui, last.id));
    }
}

/// Whose it will be: their own or one of their groups'.
pub(super) fn creator_row(app: &KayeApp, ui: &mut Ui, login: &Login, creator: &mut Creator) {
    let groups = match app.publish.account(login) {
        Some(Ok(account)) => account.groups.as_slice(),
        _ => &[],
    };
    row(ui, "Publish As", |ui| {
        let chosen = match *creator {
            Creator::Me => "Me".to_string(),
            Creator::Group(id) => groups.iter().find(|g| g.id == id).map_or_else(|| format!("Group {id}"), |g| g.name.clone()),
        };
        let width = ui.available_width();
        chrome::dropdown("publish_as").selected_text(chosen).width(width).truncate().show_ui(ui, |ui| {
            if ui.selectable_label(*creator == Creator::Me, "Me").clicked() {
                *creator = Creator::Me;
            }
            for group in groups {
                if ui.selectable_label(*creator == Creator::Group(group.id), group.name.as_str()).clicked() {
                    *creator = Creator::Group(group.id);
                }
            }
        });
    });
}

/// An ID to copy, whole or by hand.
fn id_field(ui: &mut Ui, id: u64) {
    ui.horizontal(|ui| {
        let copy = 60.0;
        // Typing in it changes nothing, since it's made again every frame.
        let mut text = address(id);
        let width = ui.available_width() - copy - ui.spacing().item_spacing.x;
        ui.add(TextEdit::singleline(&mut text).align(egui::Align2::LEFT_CENTER).desired_width(width).min_size(vec2(width, ROW)));
        theme::raised(ui);
        if ui.add(egui::Button::new("Copy").min_size(vec2(copy, ROW))).clicked() {
            ui.ctx().copy_text(address(id));
        }
    });
}

/// What went wrong, if anything did, and the buttons.
fn ending(app: &KayeApp, ui: &mut Ui, form: &Form, login: &Login, asked: &mut Asked) {
    let account = app.publish.account(login);
    let sending = app.publish.sending.is_some();
    let trouble = form.trouble.as_ref().or(match account {
        Some(Err(trouble)) => Some(trouble),
        _ => None,
    });
    if let Some(trouble) = trouble.filter(|_| !sending) {
        ui.add_space(2.0);
        let words = match (trouble, form.creator) {
            // The key itself is fine, or it would have been caught before this.
            (Trouble::Permission, Creator::Group(_)) if matches!(account, Some(Ok(_))) => "You can't publish for this group.".to_string(),
            _ => trouble.text(),
        };
        ui.label(RichText::new(words).color(theme::warning()));
    }
    ui.add_space(6.0);
    let about_key = !sending && matches!(trouble, Some(Trouble::Key | Trouble::Permission | Trouble::SignIn));
    chrome::dialog_buttons(ui, |ui| {
        let ready = !sending && matches!(account, Some(Ok(_))) && !form.name.trim().is_empty();
        let again = app.animation.clips.get(form.clip).is_some_and(|c| c.published.is_some());
        asked.publish = ui.add_enabled(ready, chrome::main_button(if again { "Publish New" } else { "Publish" })).clicked();
        asked.close = ui.add(chrome::dialog_button(if sending { "Close" } else { "Cancel" })).clicked();
        if about_key {
            asked.change_key = ui.add(chrome::dialog_button("Connect...")).clicked();
        } else if sending || account.is_none() {
            ui.add_space(4.0);
            ui.label(RichText::new(if sending { "Publishing..." } else { "Checking your account..." }).color(theme::text_dim()));
            ui.add(Spinner::new().size(14.0).color(theme::text_dim()));
        }
    });
}

fn result(ui: &mut Ui, name: &str, published: Published, asked: &mut Asked) {
    chrome::dialog_title(ui, "Published to Roblox");
    ui.add_space(4.0);
    row(ui, "Name", |ui| {
        ui.add_space(4.0);
        ui.label(name);
    });
    row(ui, "ID", |ui| id_field(ui, published.id));
    if published.in_review {
        row(ui, "Status", |ui| {
            ui.add_space(4.0);
            ui.label("In review");
        });
    }
    ui.add_space(6.0);
    chrome::dialog_buttons(ui, |ui| {
        asked.close = ui.add(chrome::main_button("Done")).clicked();
        if ui.add(chrome::dialog_button("Open on Roblox")).clicked() {
            let page = format!("https://create.roblox.com/dashboard/creations/store/{}/configure", published.id);
            ui.ctx().open_url(egui::OpenUrl::new_tab(page));
        }
    });
}
