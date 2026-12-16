//! Motion paths: the line a bone follows through the animation, with a dot on every frame and
//! a bigger one on each key. Picking up a key's dot goes to its frame and moves the bone
//! there, with the path following along.

use egui::{FontId, Painter, Pos2, Rect, Stroke, vec2};

use super::{KayeApp, Selection, graph, theme, viewport};
use crate::animation::{Animation, FrameNumber};
use crate::gizmo::{self, Moving, OpKind, Session};
use crate::modifiers;
use crate::scene::BoneId;

/// How close the mouse has to be to a key's dot to pick it up.
const PICK: f32 = 8.0;

/// A key's dot on a motion path.
#[derive(Clone, Copy, PartialEq)]
pub struct Dot {
    bone: BoneId,
    /// The bone that's keyed, which under IK is the target and not the one with the path.
    keyed: BoneId,
    frame: FrameNumber,
}

/// A key picked up by its dot, while `KayeApp::session` moves its bone.
pub struct HeldKey {
    dot: Dot,
    before: Animation,
}

impl KayeApp {
    /// Goes to a key and picks it up by its dot. Letting go without moving it only goes there.
    pub fn pick_up_key(&mut self, dot: Dot, mouse: Pos2) {
        self.pause();
        self.set_frame(dot.frame as f32);
        if !self.selected_bones().contains(&dot.bone) {
            self.select(Selection::Bone(dot.bone));
            self.scroll_to_selection = true;
        }
        self.timeline.selected = [(dot.keyed, dot.frame)].into_iter().collect();
        graph::follow_keys(self);
        self.held_key = Some(HeldKey { dot, before: self.animation.clone() });
        self.session = Some(Session::new(&self.scene, dot.keyed, OpKind::Move, None, false, mouse));
    }

    /// Writes where the held key's bone has been moved to, so the path shows it right away.
    pub fn move_held_key(&mut self) {
        let (Some(HeldKey { dot, before }), Some(session)) = (&self.held_key, &self.session) else {
            return;
        };
        let Moving::Bone(bone) = session.moving else {
            return;
        };
        let bone_now = &self.scene.bones[bone];
        let mut animation = before.clone();
        let moved = animation.move_key(bone, dot.frame, session.start_pose, bone_now.pose);
        animation.close_loop(bone_now.rig, bone, dot.frame, moved);
        self.animation = animation;
    }

    /// Lets go of a held key, keeping where it is or putting it back. Returns whether there was one.
    pub fn let_go_of_key(&mut self, keep: bool) -> bool {
        let Some(held) = self.held_key.take() else {
            return false;
        };
        self.session = None;
        if !keep {
            self.animation = held.before;
        } else if self.animation != held.before {
            self.history.push_edit("Move key", Vec::new(), held.before, self.animation.clone());
        }
        self.show_frame();
        true
    }
}

/// Where each frame of a bone's path is on screen.
fn on_screen(app: &KayeApp, rect: Rect, bone: BoneId) -> Vec<Option<Pos2>> {
    let paths = &app.motion_path_points;
    let mut points = paths.points.get(&bone).cloned().unwrap_or_default();
    // The path catches up a moment after a change, so the frame showing goes by the bone itself.
    let is_whole = app.frame == app.frame.round();
    if is_whole && !app.playing && !app.view.stepped {
        if let Some(point) = usize::try_from(app.whole_frame() - paths.start).ok().and_then(|i| points.get_mut(i)) {
            *point = app.scene.bones[bone].widest();
        }
    }
    let to_screen = app.camera.projector(rect);
    points.iter().map(|p| to_screen(*p)).collect()
}

fn paths_shown(app: &KayeApp) -> impl Iterator<Item = BoneId> {
    app.motion_paths.iter().copied().filter(|b| app.scene.bone_is_visible(*b))
}

/// The dots of a path's keys, with where each is on screen.
fn dots(app: &KayeApp, bone: BoneId, points: &[Option<Pos2>]) -> Vec<(Dot, Pos2)> {
    let keyed = modifiers::control_of(&app.scene, bone);
    let at = |frame: FrameNumber| usize::try_from(frame - app.motion_path_points.start).ok().and_then(|i| *points.get(i)?);
    app.animation.key_frames(&[keyed]).into_iter().filter_map(|frame| Some((Dot { bone, keyed, frame }, at(frame)?))).collect()
}

/// The key whose dot is under the mouse. Where several share a spot, as they do in a pose
/// that's held, the one on the frame showing goes first.
pub fn dot_at(app: &KayeApp, rect: Rect, mouse: Pos2) -> Option<Dot> {
    // Nothing done by hand can move a bone that IK fully decides.
    let movable = paths_shown(app).filter(|b| !modifiers::locked_by_ik(&app.scene, *b));
    let all = movable.flat_map(|bone| dots(app, bone, &on_screen(app, rect, bone)));
    let near = all.map(|(dot, at)| (at.distance(mouse), dot)).filter(|(distance, _)| *distance < PICK);
    near.min_by_key(|(distance, dot)| (distance.round() as i32, dot.frame != app.whole_frame(), dot.frame)).map(|(_, dot)| dot)
}

/// A line through every frame, a dot on each keyed one, and a ring on the frame showing. The
/// stretch already played is dimmer, as in Blender.
pub fn paint(app: &KayeApp, painter: &Painter, rect: Rect) {
    let now = app.frame - app.motion_path_points.start as f32;
    let color = theme::accent();
    let hot = app.held_key.as_ref().map(|held| held.dot).or(app.hovered_dot);
    for bone in paths_shown(app) {
        let points = on_screen(app, rect, bone);
        for (index, ends) in points.windows(2).enumerate() {
            if let [Some(a), Some(b)] = ends {
                let played = (index as f32) < now;
                painter.line_segment([*a, *b], Stroke::new(1.5, if played { color.gamma_multiply(0.45) } else { color }));
            }
        }
        for at in points.iter().flatten() {
            painter.circle_filled(*at, 1.3, color);
        }
        let dots = dots(app, bone, &points);
        for (_, at) in &dots {
            painter.circle_filled(*at, 3.5, theme::overlay());
        }
        if let Some(Some(at)) = usize::try_from(now.round() as i32).ok().and_then(|i| points.get(i)) {
            painter.circle_stroke(*at, 5.0, Stroke::new(1.5, theme::overlay()));
        }
        if let Some((dot, at)) = dots.into_iter().find(|(dot, _)| Some(*dot) == hot) {
            painter.circle_filled(at, 5.0, gizmo::hot_color());
            viewport::overlay_text(painter, at + vec2(9.0, -20.0), dot.frame.to_string(), FontId::proportional(12.0), theme::overlay());
        }
    }
}
