//! Walk Speed: the floor goes by under a rig as it would in a game, so sliding feet show, with
//! the speed its feet match beside the one it's set to. It's only for looking.

use std::sync::mpsc::{Receiver, Sender, channel};

use egui::{Align, DragValue, Frame, Layout, Margin, Rect, Ui, UiBuilder, vec2};
use glam::{Vec2, Vec3};

use super::icons::Icon;
use super::rig_mode::Mode;
use super::{KayeApp, chrome, theme};
use crate::dynamics;
use crate::scene::RigId;
use crate::walk;

/// The grid repeats this often, in studs, so the floor can go back by it unseen.
const REPEATS: f32 = 100.0;
/// How tall the strip is, with the space around it.
pub const STRIP: f32 = 38.0;

type Found = ((RigId, u64), Option<f32>);

pub struct Walking {
    /// How far the floor has gone by.
    floor: Vec2,
    /// The frame that was showing last.
    seen: f32,
    /// The speed the feet match, and what it was worked out from.
    feet: Option<Found>,
    finding: bool,
    found_tx: Sender<Found>,
    found_rx: Receiver<Found>,
}

impl Default for Walking {
    fn default() -> Self {
        let (found_tx, found_rx) = channel();
        Self { floor: Vec2::ZERO, seen: 0.0, feet: None, finding: false, found_tx, found_rx }
    }
}

/// The rig that walks: the one in focus, or else the first there is.
fn walker(app: &KayeApp) -> Option<RigId> {
    let is_rig = |rig: &RigId| !app.scene.rigs[*rig].kind.is_single() && !app.scene.rigs[*rig].removed;
    app.focused_rig().filter(is_rig).or_else(|| (0..app.scene.rigs.len()).find(is_rig))
}

/// The rig the floor goes by under, while it does.
fn walking(app: &KayeApp) -> Option<RigId> {
    walker(app).filter(|_| app.settings.viewport.walk && app.mode == Mode::Animation)
}

pub fn is_on(app: &KayeApp) -> bool {
    walking(app).is_some()
}

/// Moves the floor on by as much as the playhead has gone since last time. Returns how far
/// the grid is from where it belongs, or `None` when it's standing still there.
pub fn roll(app: &mut KayeApp) -> Option<Vec2> {
    let seen = std::mem::replace(&mut app.walking.seen, app.frame);
    let rig = walking(app)?;
    let mut passed = app.frame - seen;
    if app.playing && passed < 0.0 {
        // It went round the loop, which the floor doesn't.
        let (start, end) = app.animation.played_range();
        passed += (end - start) as f32;
    }
    let back: Vec3 = -walk::facing(&app.scene, rig) * passed / app.animation.fps.max(1.0) * app.settings.viewport.walk_speed;
    let gone = app.walking.floor + Vec2::new(back.x, back.z);
    app.walking.floor = Vec2::new(gone.x.rem_euclid(REPEATS), gone.y.rem_euclid(REPEATS));
    Some(app.walking.floor)
}

/// Works out the speed the feet match whenever something it depends on has changed, on another
/// thread since the whole animation has to be gone through.
fn find_feet(app: &mut KayeApp, ctx: &egui::Context, rig: RigId) {
    while let Ok(found) = app.walking.found_rx.try_recv() {
        app.walking.finding = false;
        app.walking.feet = Some(found);
    }
    if app.walking.finding || app.session.is_some() {
        return;
    }
    let made_from = (rig, dynamics::signature(&app.scene, &app.animation, &[]));
    if app.walking.feet.as_ref().is_some_and(|(from, _)| *from == made_from) {
        return;
    }
    app.walking.finding = true;
    let (scene, animation) = (app.scene.clone(), app.animation.clone());
    let (tx, repaint) = (app.walking.found_tx.clone(), ctx.clone());
    std::thread::spawn(move || {
        let _ = tx.send((made_from, walk::matching_speed(&scene, &animation, rig)));
        repaint.request_repaint();
    });
}

/// The strip in the corner of the 3D view with both speeds.
pub fn strip(app: &mut KayeApp, ui: &mut Ui, rect: Rect) {
    let Some(rig) = walking(app) else {
        return;
    };
    find_feet(app, ui.ctx(), rig);
    let feet = app.walking.feet.as_ref().and_then(|(_, speed)| *speed);
    let space = Rect::from_min_size(rect.min + vec2(8.0, 6.0), vec2((rect.width() - 16.0).max(0.0), STRIP - 8.0));
    let mut strip = ui.new_child(UiBuilder::new().max_rect(space).layout(Layout::left_to_right(Align::Center)));
    Frame::new().fill(theme::panel()).corner_radius(theme::RADIUS).inner_margin(Margin::symmetric(5, 3)).show(&mut strip, |ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let field = DragValue::new(&mut app.settings.viewport.walk_speed).range(0.0..=500.0).speed(0.1).max_decimals(1);
        chrome::named_number(ui, "Walk Speed", field, 116.0);
        theme::raised(ui);
        let label = feet.map_or("Match Feet".to_string(), |speed| format!("Match Feet  {speed:.1}"));
        let button = ui.add_enabled(feet.is_some(), egui::Button::new(label).min_size(vec2(108.0, chrome::CONTROL_HEIGHT)));
        if let Some(speed) = feet.filter(|_| button.clicked()) {
            app.settings.viewport.walk_speed = (speed * 10.0).round() / 10.0;
        }
        if chrome::icon_button(ui, Icon::Close, true, false, "Close").clicked() {
            app.settings.viewport.walk = false;
        }
    });
}
