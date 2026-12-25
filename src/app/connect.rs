//! The popup that asks for a way into Roblox: signing in, or an Open Cloud API key for anyone
//! who'd rather. It comes up the first time something needs one, since rigs stay grey boxes
//! without it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use egui::{CornerRadius, FontId, Frame, Id, Key, Margin, Modal, Rect, RichText, ScrollArea, Sense, Spinner, TextEdit, Ui, Vec2, pos2, vec2};

use super::loading::PlayOnce;
use super::{KayeApp, chrome, theme};
use crate::login::{self, Session, SigningIn};
use crate::publish::Trouble;

/// Where Roblox makes API keys, on the API Keys tab.
const API_KEYS_PAGE: &str = "https://create.roblox.com/dashboard/credentials?activeTab=ApiKeysTab";

const WHY_KEY: &str = "Your rigs use meshes and textures that are stored on Roblox, and Kaye needs an Open Cloud API key to download them. \
    Without one, rigs still open, but their parts show up as plain grey boxes. \
    The key stays on this computer, and it only takes a minute to make.";

/// For a key that's here already but was made without the permission to publish.
const WHY_KEY_PUBLISH: &str = "Publishing puts an animation on your Roblox account, and your API key isn't allowed to do that yet. \
    You can allow it on Roblox, and the key stays the same.";

const WHY: &str = "Your rigs use meshes and textures that are stored on Roblox, and Kaye needs to be let in to download them. \
    Without that, rigs still open, but their parts show up as plain grey boxes.";
const WHY_PUBLISH: &str = "Kaye uploads to your own Roblox account, so it has to be let in first.";
const HOW: &str = "You sign in on Roblox's own page in your browser, and Kaye never sees your password. You can sign out any time in Preferences.";

const WIDTH: f32 = 500.0;
const TEXT_SIZE: f32 = 12.5;
/// The tallest the animation gets, and what it shrinks to in a small window.
const ART_HEIGHT: (f32, f32) = (96.0, 220.0);
/// How much of the window everything but the animation can take.
const OTHER_CONTENT: f32 = 393.0;
/// The title, key field and buttons, which always have to fit.
const FIXED_CONTENT: f32 = 130.0;

pub struct Connect {
    open: bool,
    /// What's typed so far, which only becomes the key once it's saved.
    key: String,
    /// It's about uploading, rather than seeing a rig.
    publishing: bool,
    /// The page for an API key, rather than for signing in.
    by_key: bool,
    signing: Option<Signing>,
    trouble: Option<String>,
    /// It has come up by itself, which is only done once.
    offered: bool,
    art: PlayOnce,
}

/// A sign-in that's under way in the browser.
struct Signing {
    stop: Arc<AtomicBool>,
    answer: Receiver<Result<Arc<Session>, Trouble>>,
}

impl Drop for Signing {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Default for Connect {
    fn default() -> Self {
        Self { open: false, key: String::new(), publishing: false, by_key: !login::available(), signing: None, trouble: None, offered: false, art: PlayOnce::connect() }
    }
}

impl Connect {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn close(&mut self) {
        self.open = false;
        self.signing = None;
    }

    /// Brings it up, with the animation from the start.
    pub fn ask(&mut self) {
        *self = Self { open: true, offered: true, ..Self::default() };
    }

    /// On the page about API keys.
    pub fn ask_for_key(&mut self, key: &str) {
        self.ask();
        (self.by_key, self.key) = (true, key.to_string());
    }

    /// For uploading, which needs more than looking at a rig does.
    pub fn ask_to_publish(&mut self) {
        self.ask();
        self.publishing = true;
    }

    fn sign_in(&mut self, ctx: &egui::Context) {
        self.trouble = None;
        let signing = login::place().ok_or_else(|| "Kaye can't sign in on this computer.".to_string()).and_then(SigningIn::start);
        let signing = match signing {
            Ok(signing) => signing,
            Err(why) => {
                self.trouble = Some(why);
                return;
            }
        };
        open_page(ctx, &signing.page);
        let (tx, answer) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        self.signing = Some(Signing { stop: stop.clone(), answer });
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            if let Some(answer) = signing.finish(&stop) {
                let _ = tx.send(answer);
                repaint.request_repaint();
            }
        });
    }
}

/// In the browser, or for a scripted run into a file, which keeps the real browser out of it.
fn open_page(ctx: &egui::Context, page: &str) {
    #[cfg(feature = "devtools")]
    if let Some(file) = std::env::var_os("KAYE_DEV_PAGE") {
        let _ = std::fs::write(file, page);
        return;
    }
    ctx.open_url(egui::OpenUrl::new_tab(page));
}

/// Asks for a way into Roblox the first time something needs one, and once a launch at most.
fn offer(app: &mut KayeApp, ctx: &egui::Context) {
    let busy = app.home.open || app.loader.is_covering() || app.publish.is_open() || app.send.is_open() || ctx.input(|i| i.pointer.any_down()) || egui::Popup::is_any_open(ctx) || ctx.egui_wants_keyboard_input();
    if app.assets.needs_login && !app.connect.offered && !busy && !app.playing {
        app.connect.ask();
    }
}

pub fn window(app: &mut KayeApp, ctx: &egui::Context) {
    if !app.connect.open {
        offer(app, ctx);
        return;
    }
    let answer = app.connect.signing.as_ref().and_then(|s| match s.answer.try_recv() {
        Ok(answer) => Some(answer),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => Some(Err(Trouble::Unclear)),
    });
    if let Some(answer) = answer {
        app.connect.signing = None;
        // Back from the browser.
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        match answer {
            Ok(session) => {
                app.roblox = Some(session);
                app.connect.close();
                return;
            }
            Err(trouble) => app.connect.trouble = Some(trouble.text()),
        }
    }
    let by_key = app.connect.by_key;
    let art = app.connect.art.frame(ctx);
    let window_height = ctx.content_rect().height();
    let art_height = (window_height - OTHER_CONTENT).clamp(ART_HEIGHT.0, ART_HEIGHT.1);
    let text_height = (window_height - art_height - FIXED_CONTENT).max(40.0);
    let mut close = ctx.input(|i| i.key_pressed(Key::Escape));
    let (mut save, mut turn) = (false, false);
    let own_key = app.settings.system.roblox_api_key.clone();
    let changing_key = app.connect.publishing && !own_key.is_empty();
    // Clicking outside is ignored, since coming back from the browser can be that click.
    // Each page has its own size, which egui remembers by its ID.
    Modal::new(Id::unique(if by_key { "connect_to_roblox" } else { "sign_in_with_roblox" })).frame(Frame::window(&ctx.global_style()).inner_margin(Margin::ZERO)).show(ctx, |ui| {
        ui.set_width(WIDTH);
        let (band, _) = ui.allocate_exact_size(vec2(WIDTH, art_height), Sense::hover());
        let top = theme::WINDOW_RADIUS;
        ui.painter().rect_filled(band, CornerRadius { nw: top, ne: top, sw: 0, se: 0 }, theme::art_backdrop());
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        ui.painter().image(art, Rect::from_center_size(band.center(), vec2(art_height * 2.0, art_height)), uv, egui::Color32::WHITE);
        Frame::new().inner_margin(Margin { left: 18, right: 18, top: 15, bottom: 14 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            if by_key {
                chrome::dialog_title(ui, if changing_key { "Let Kaye Publish" } else { "Connect Kaye to Roblox" });
                ui.add_space(2.0);
                // A small window or a large UI scale scrolls this, and keeps the buttons in reach.
                ScrollArea::vertical().max_height(text_height).auto_shrink([false, true]).show(ui, |ui| {
                    paragraph(ui, if changing_key { WHY_KEY_PUBLISH } else { WHY_KEY });
                    ui.add_space(8.0);
                    if changing_key {
                        steps_to_publish(ui);
                    } else {
                        steps(ui);
                    }
                });
                ui.add_space(6.0);
                theme::sunken(ui);
                let field = ui.add(TextEdit::singleline(&mut app.connect.key).password(true).hint_text("Paste your key here").desired_width(f32::INFINITY));
                let has_key = !app.connect.key.trim().is_empty();
                save = has_key && field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                ui.add_space(8.0);
                chrome::dialog_buttons(ui, |ui| {
                    save |= ui.add_enabled(has_key, chrome::main_button("Save Key")).clicked();
                    close |= ui.add(chrome::dialog_button("Later")).clicked();
                    turn = login::available() && ui.add(chrome::dialog_button("Sign In Instead")).clicked();
                });
                return;
            }
            let signing = app.connect.signing.is_some();
            chrome::dialog_title(ui, "Sign In with Roblox");
            ui.add_space(2.0);
            paragraph(ui, if app.connect.publishing { WHY_PUBLISH } else { WHY });
            ui.add_space(4.0);
            paragraph(ui, HOW);
            if let Some(trouble) = &app.connect.trouble {
                ui.add_space(4.0);
                ui.label(RichText::new(trouble).size(TEXT_SIZE).color(theme::warning()));
            }
            ui.add_space(10.0);
            chrome::dialog_buttons(ui, |ui| {
                // Again as well, for a browser page that was closed.
                if ui.add(chrome::main_button(if signing { "Open Again" } else { "Sign In" })).clicked() {
                    app.connect.sign_in(ctx);
                }
                close |= ui.add(chrome::dialog_button(if signing { "Cancel" } else { "Later" })).clicked();
                if signing {
                    ui.add_space(4.0);
                    ui.label(RichText::new("Finish in your browser...").color(theme::text_dim()));
                    ui.add(Spinner::new().size(14.0).color(theme::text_dim()));
                } else {
                    turn = ui.add(chrome::dialog_button("Use an API Key")).clicked();
                }
            });
        });
    });
    if save {
        app.settings.system.roblox_api_key = app.connect.key.trim().to_string();
    }
    if turn {
        app.connect.by_key = !by_key;
        app.connect.key = own_key;
    }
    if save || close {
        app.connect.close();
    }
}

fn paragraph(ui: &mut Ui, words: &str) {
    ui.label(RichText::new(words).size(TEXT_SIZE).color(theme::text()));
}

/// How to make a key. The names in bold are what Roblox's page calls them.
fn steps(ui: &mut Ui) {
    step(ui, 1, |ui| {
        ui.hyperlink_to("Open the API Keys page", API_KEYS_PAGE);
        text(ui, " and sign in. Use your own account, because a group's key won't work.");
    });
    step(ui, 2, |ui| {
        text(ui, "Click ");
        name(ui, "Create API Key");
        text(ui, " and name it Kaye.");
    });
    step(ui, 3, |ui| {
        text(ui, "Under ");
        name(ui, "Access Permissions");
        text(ui, ", pick ");
        name(ui, "legacy-asset");
        text(ui, ", then pick ");
        name(ui, "manage");
        text(ui, " under ");
        name(ui, "Select Operations");
        text(ui, ".");
    });
    step(ui, 4, |ui| {
        text(ui, "To publish animations, pick ");
        assets(ui);
        text(ui, " the same way.");
    });
    step(ui, 5, |ui| {
        text(ui, "Click ");
        name(ui, "Save & Generate key");
        text(ui, ", then copy the key.");
    });
    step(ui, 6, |ui| text(ui, "Paste it below."));
}

/// How to let a key that's already here publish.
fn steps_to_publish(ui: &mut Ui) {
    step(ui, 1, |ui| {
        ui.hyperlink_to("Open the API Keys page", API_KEYS_PAGE);
        text(ui, " and edit the key you made for Kaye.");
    });
    step(ui, 2, |ui| {
        text(ui, "Under ");
        name(ui, "Access Permissions");
        text(ui, ", pick ");
        assets(ui);
        text(ui, ".");
    });
    step(ui, 3, |ui| text(ui, "Save it there, then click Save Key here."));
}

fn assets(ui: &mut Ui) {
    name(ui, "assets");
    text(ui, " with ");
    name(ui, "read");
    text(ui, " and ");
    name(ui, "write");
}

fn step(ui: &mut Ui, number: u32, content: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(16.0, 16.0), Sense::hover());
        ui.painter().text(rect.left_center(), egui::Align2::LEFT_CENTER, format!("{number}."), FontId::proportional(TEXT_SIZE), theme::text_dim());
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            ui.spacing_mut().interact_size.y = 16.0;
            ui.style_mut().override_font_id = Some(FontId::proportional(TEXT_SIZE));
            content(ui);
        });
    });
}

fn text(ui: &mut Ui, words: &str) {
    ui.label(RichText::new(words).color(theme::text()));
}

fn name(ui: &mut Ui, words: &str) {
    ui.label(RichText::new(words).font(theme::strong_font(TEXT_SIZE)).color(theme::ink()));
}
