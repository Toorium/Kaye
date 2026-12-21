//! The Breakdown slider. Shift+E keys a mix of the poses on either side of the playhead, with
//! the mouse choosing how much of each, as Blender's Breakdowner does. It follows the mouse
//! until a click or Enter, as G and R do.

use egui::{Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};

use super::{KayeApp, ToastKind, theme, timeline, viewport};
use crate::animation::{Animation, FrameNumber};
use crate::breakdown;
use crate::math::Xf;
use crate::scene::BoneId;
use crate::settings::Action;

/// How far the mouse goes from one pose to the other, in points, which is also how long the
/// slider is drawn.
const REACH: f32 = 240.0;
/// How far past either pose the slider goes.
const PAST: f32 = 0.5;
/// How far the mouse has to push against either end before it goes past it, so landing on a
/// pose exactly is easy.
const CATCH: f32 = 0.12;
/// Ctrl moves it in steps of this much.
const STEP: f32 = 0.1;

pub struct Slider {
    frame: FrameNumber,
    bones: Vec<BoneId>,
    before: Animation,
    /// How the bones were posed, which the keys can't say with Auto Key off.
    poses: Vec<(BoneId, Xf, f32)>,
    amount: f32,
    /// Where the mouse was on its first frame.
    grip: Option<f32>,
    typed: String,
}

impl KayeApp {
    /// The bones a breakdown would key, which are the picked ones or else the whole rig's,
    /// as long as they have a key on each side of the playhead.
    pub fn breakdown_bones(&self) -> Vec<BoneId> {
        let mut bones = self.key_targets();
        if bones.is_empty() {
            bones = self.focused_rig().map_or_else(Vec::new, |rig| self.scene.live_bones(rig));
        }
        let frame = self.whole_frame();
        bones.retain(|bone| breakdown::has_both_sides(&self.animation, &self.scene, *bone, frame));
        bones
    }

    /// Keys a pose halfway between the ones on either side of the playhead, then lets the
    /// mouse change how far.
    pub fn start_breakdown(&mut self) {
        if self.breakdown.is_some() || self.timeline.is_dragging() || self.timeline.graph.is_dragging() {
            return;
        }
        self.pause();
        self.commit_open_edits();
        let bones = self.breakdown_bones();
        if bones.is_empty() {
            self.toast(ToastKind::Warning, "There's no key on both sides of the playhead.");
            return;
        }
        let poses = bones.iter().map(|b| (*b, self.scene.bones[*b].pose, self.scene.bones[*b].value)).collect();
        self.breakdown = Some(Slider { frame: self.whole_frame(), bones, before: self.animation.clone(), poses, amount: 0.5, grip: None, typed: String::new() });
        self.slide_breakdown(0.5);
    }

    fn slide_breakdown(&mut self, amount: f32) {
        let Some(slider) = &mut self.breakdown else {
            return;
        };
        slider.amount = amount;
        let mut animation = slider.before.clone();
        breakdown::add(&mut animation, &self.scene, &slider.bones, slider.frame, amount);
        self.animation = animation;
        self.show_frame();
    }

    fn finish_breakdown(&mut self) {
        if let Some(slider) = self.breakdown.take() {
            if slider.before != self.animation {
                self.history.push_edit("Breakdown", Vec::new(), slider.before, self.animation.clone());
            }
        }
    }

    pub fn cancel_breakdown(&mut self) {
        if let Some(slider) = self.breakdown.take() {
            self.animation = slider.before;
            self.show_frame();
            for (bone, pose, value) in slider.poses {
                (self.scene.bones[bone].pose, self.scene.bones[bone].value) = (pose, value);
            }
            self.scene.evaluate();
        }
    }
}

/// While the slider is up, the keyboard types a percentage, and Enter and Esc end it.
/// Returns whether it is, when nothing else should take a key.
pub fn keys(app: &mut KayeApp, ctx: &egui::Context) -> bool {
    let Some(slider) = &mut app.breakdown else {
        return false;
    };
    timeline::type_number(ctx, &mut slider.typed);
    if app.pressed(ctx, Action::Cancel) {
        app.cancel_breakdown();
    } else if app.pressed(ctx, Action::Confirm) {
        app.finish_breakdown();
    }
    true
}

/// Follows the mouse until a click. Returns whether the slider had it.
pub fn follow(app: &mut KayeApp, ctx: &egui::Context, mouse: Pos2) -> bool {
    let Some(slider) = &mut app.breakdown else {
        return false;
    };
    let (pressed, secondary, snap) = ctx.input(|i| (i.pointer.primary_pressed(), i.pointer.secondary_pressed(), i.modifiers.command));
    let wanted = if slider.typed.is_empty() {
        let start = *slider.grip.get_or_insert(mouse.x);
        let amount = caught(0.5 + (mouse.x - start) / REACH);
        if snap { (amount / STEP).round() * STEP } else { amount }
    } else {
        slider.typed.parse::<f32>().map_or(0.5, |percent| percent / 100.0)
    };
    let wanted = wanted.clamp(-PAST, 1.0 + PAST);
    if wanted != slider.amount {
        app.slide_breakdown(wanted);
    }
    if secondary {
        app.cancel_breakdown();
        // This right click was for cancelling, not for opening a menu.
        app.suppress_menu = true;
    } else if pressed {
        app.finish_breakdown();
        // The click ends this and does nothing else, wherever it landed.
        app.swallow_click = true;
    }
    true
}

/// Where the slider is for how far the mouse has gone, staying on either pose for a bit.
fn caught(amount: f32) -> f32 {
    if amount > 1.0 {
        (amount - CATCH).max(1.0)
    } else if amount < 0.0 {
        (amount + CATCH).min(0.0)
    } else {
        amount
    }
}

/// The slider along the top of the 3D view: a line from one pose to the other and a bit past
/// each, with the key being made on it.
pub fn paint(app: &KayeApp, painter: &Painter, rect: Rect) {
    let Some(slider) = &app.breakdown else {
        return;
    };
    let y = rect.top() + 44.0;
    let x = |amount: f32| rect.center().x + (amount - 0.5) * REACH;
    let line = |from: f32, to: f32, width: f32, color| painter.line_segment([pos2(x(from), y), pos2(x(to), y)], Stroke::new(width, color));
    let color = theme::overlay();
    line(-PAST, 1.0 + PAST, 4.0, Color32::from_black_alpha(130));
    line(-PAST, 1.0 + PAST, 2.0, color.gamma_multiply(0.35));
    line(0.0, 1.0, 2.0, color);
    for end in [0.0, 1.0] {
        painter.vline(x(end), (y - 5.0)..=(y + 5.0), Stroke::new(2.0, color));
    }
    let mut shapes: Vec<Shape> = Vec::new();
    timeline::key_shape(&mut shapes, pos2(x(slider.amount), y), 8.0, false, theme::breakdown_key());
    painter.extend(shapes);
    let typed = if slider.typed.is_empty() { String::new() } else { format!(" [{}]", slider.typed) };
    let text = format!("{:.0}%{typed}", slider.amount * 100.0);
    let font = FontId::proportional(13.0);
    let width = painter.layout_no_wrap(text.clone(), font.clone(), color).size().x;
    viewport::overlay_text(painter, pos2(x(slider.amount) - width * 0.5, y) - vec2(0.0, 28.0), text, font, color);
}
