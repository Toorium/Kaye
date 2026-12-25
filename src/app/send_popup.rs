//! The Upload Model window: puts a rig's own meshes on Roblox, see `crate::models::send`, so
//! the rig can go into Studio. It carries on if the window is closed.

use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};

use egui::{Id, Key, Modal, RichText, Spinner, TextEdit};

use super::publish_popup::{creator_row, row};
use super::{KayeApp, ToastKind, chrome, theme};
use crate::assets;
use crate::models::send::{self, Already, Sent};
use crate::publish::{self, Creator, Trouble};
use crate::scene::RigId;

const WIDTH: f32 = 400.0;

#[derive(Default)]
pub struct SendPopup {
    form: Option<Form>,
    going: Option<Going>,
    already: Arc<Mutex<Already>>,
    /// They've been told that leaving now loses the upload.
    warned: bool,
}

struct Form {
    rig: RigId,
    name: String,
    creator: Creator,
    trouble: Option<Trouble>,
    opening: bool,
    done: bool,
}

struct Going {
    answer: Receiver<Result<Sent, Trouble>>,
    /// The project and rig it's for.
    project: u64,
    rig: RigId,
    name: String,
}

impl SendPopup {
    pub fn is_open(&self) -> bool {
        self.form.is_some()
    }

    pub fn leave_project(&mut self) {
        self.form = None;
    }

    /// Something to say before the project is left, the first time that's tried.
    pub fn before_leaving(&mut self) -> Option<String> {
        let going = self.going.as_ref()?;
        (!std::mem::replace(&mut self.warned, true)).then(|| format!("{} is still uploading. Leave again if you don't want to wait for it.", going.name))
    }
}

impl KayeApp {
    /// The rig Upload Model would send: the one in focus, when it has meshes of its own.
    pub fn rig_to_send(&self) -> Option<RigId> {
        let own = |r: &RigId| !crate::weights::kept_parts(&self.scene, *r).is_empty() && !self.scene.rigs[*r].removed;
        let mut all = (0..self.scene.rigs.len()).filter(own);
        self.boning_rig().filter(own).or_else(|| all.next().filter(|_| all.next().is_none()))
    }

    pub fn open_send(&mut self, rig: RigId) {
        self.pause();
        let last = self.animation.clips.iter().rev().find_map(|c| c.published).and_then(|p| p.group);
        let name = self.scene.rigs[rig].name.chars().take(publish::NAME_LENGTH).collect();
        self.send.form = Some(Form { rig, name, creator: last.map_or(Creator::Me, Creator::Group), trouble: None, opening: true, done: false });
        if !self.may_upload() {
            self.send.form = None;
        }
    }

    /// Says so when something is on its way to Studio that wouldn't show there.
    pub(super) fn warn_unsent(&mut self, rigs: &[RigId]) {
        if let Some(rig) = rigs.iter().find(|r| !send::unsent(&self.scene, **r).is_empty()) {
            let name = self.scene.rigs[*rig].name.clone();
            self.toast(ToastKind::Warning, format!("{name}'s mesh isn't on Roblox yet, so Studio can't show it. Use File > Upload Model to Roblox first."));
        }
    }

    fn start_sending(&mut self, ctx: &egui::Context) {
        let login = self.login();
        let (Some(Ok(account)), Some(form)) = (self.publish.account(&login), &mut self.send.form) else { return };
        let job = match send::job(&self.scene, form.rig) {
            Ok(job) => job,
            Err(why) => {
                form.trouble = Some(Trouble::File(why));
                return;
            }
        };
        let (rig, user, creator, name) = (form.rig, account.user, form.creator, form.name.trim().to_string());
        let (tx, answer) = channel();
        let already = self.send.already.clone();
        self.send.warned = false;
        let (repaint, title) = (ctx.clone(), name.clone());
        std::thread::spawn(move || {
            let fetch = |id: u64| assets::download_now(id, &login);
            let _ = tx.send(send::send(&publish::servers(), &login, user, creator, &title, &job, &fetch, &already));
            repaint.request_repaint();
        });
        self.send.going = Some(Going { answer, project: self.project_number, rig, name });
    }

    fn poll_sending(&mut self) {
        let Some(going) = &self.send.going else { return };
        let answer = match going.answer.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(Trouble::Unclear),
        };
        let Some(going) = self.send.going.take().filter(|g| g.project == self.project_number) else { return };
        let done = answer.is_ok();
        let trouble = answer.map(|sent| self.scene.sent.take_in(sent)).err();
        let creator = self.send.form.as_ref().map_or(Creator::Me, |f| f.creator);
        self.send.form = Some(Form { rig: going.rig, name: going.name, creator, trouble, opening: false, done });
    }
}

pub fn window(app: &mut KayeApp, ctx: &egui::Context) {
    if !ctx.input(|i| i.pointer.any_down()) {
        app.poll_sending();
    }
    if app.send.form.is_none() || app.connect.is_open() {
        return;
    }
    let login = app.login();
    let going = app.send.going.is_some();
    if login.is_empty() {
        app.send.form = None;
        return;
    }
    app.publish.check(&login, ctx);
    let Some(mut form) = app.send.form.take() else { return };
    let (mut send, mut close, mut change_key) = (false, false, false);
    Modal::new(Id::unique(if form.done { "sent_model" } else { "send_model" })).frame(chrome::dialog_frame(ctx)).show(ctx, |ui| {
        ui.set_width(WIDTH);
        ui.spacing_mut().item_spacing.y = 6.0;
        if form.done {
            chrome::dialog_title(ui, "The Model Is on Roblox");
            ui.add_space(4.0);
            ui.label(format!("Drag {} from the Workspace into Studio, animations and all.", form.name));
            ui.add_space(6.0);
            chrome::dialog_buttons(ui, |ui| close = ui.add(chrome::main_button("Done")).clicked());
            return;
        }
        chrome::dialog_title(ui, "Upload Model to Roblox");
        ui.add_space(4.0);
        ui.add_enabled_ui(!going, |ui| {
            row(ui, "Name", |ui| {
                let field = ui.add(TextEdit::singleline(&mut form.name).char_limit(publish::NAME_LENGTH).align(egui::Align2::LEFT_CENTER).desired_width(f32::INFINITY));
                if std::mem::take(&mut form.opening) {
                    chrome::type_over(ui.ctx(), &field, &form.name);
                }
            });
            creator_row(app, ui, &login, &mut form.creator);
        });
        let account = app.publish.account(&login);
        let no_way_back = matches!(account, Some(Ok(a)) if !a.downloads).then_some(&Trouble::Download);
        let trouble = form.trouble.as_ref().or(account.and_then(|a| a.as_ref().err())).or(no_way_back).filter(|_| !going);
        if let Some(trouble) = trouble {
            ui.add_space(2.0);
            let mut words = trouble.text();
            if matches!(trouble, Trouble::Lost(_)) {
                words.push_str(" Export it as a .glb and use Studio's Importer instead.");
            }
            ui.label(RichText::new(words).color(theme::warning()));
        }
        ui.add_space(6.0);
        chrome::dialog_buttons(ui, |ui| {
            let ready = !going && matches!(account, Some(Ok(a)) if a.downloads) && !form.name.trim().is_empty();
            send = ui.add_enabled(ready, chrome::main_button("Upload")).clicked();
            close = ui.add(chrome::dialog_button(if going { "Close" } else { "Cancel" })).clicked();
            if !going && matches!(trouble, Some(Trouble::Key | Trouble::Permission | Trouble::Denied(_) | Trouble::Download | Trouble::SignIn)) {
                change_key = ui.add(chrome::dialog_button("Connect...")).clicked();
            } else if going || account.is_none() {
                ui.add_space(4.0);
                ui.label(RichText::new(if going { "Uploading..." } else { "Checking your account..." }).color(theme::text_dim()));
                ui.add(Spinner::new().size(14.0).color(theme::text_dim()));
            }
        });
    });
    close |= ctx.input(|i| i.key_pressed(Key::Escape)) && !egui::Popup::is_any_open(ctx);
    if send || change_key {
        form.trouble = None;
    }
    if !close {
        app.send.form = Some(form);
    }
    if send {
        app.start_sending(ctx);
    }
    if change_key {
        app.publish.forget_account();
        if app.change_account() {
            app.send.form = None;
        }
    }
}
