//! Paths in the 3D view: the line a bone follows through the animation, with a dot on every
//! frame and a bigger one on each key. A Motion Path stays on screen for the bone it was made
//! for, and 3D Graph shows one for whatever is selected. Both can be edited like the Graph
//! tab's curves: a key's dot moves the bone there, and its handles bend the path through it.
//! What only turns, such as an arm, is turned to put its path there.

use std::ops::Range;

use egui::{Painter, Pos2, Rect, Shape, Stroke, Vec2, vec2};
use glam::{Quat, Vec3};

use super::rig_mode::Mode;
use super::{KayeApp, Selection, graph, theme, viewport};
use crate::animation::{Animation, EaseStyle, FrameNumber, Track, angles_near};
use crate::camera::Ray;
use crate::dynamics::{PathOf, PathPoint};
use crate::gizmo::{self, Moving, OpKind, Session};
use crate::math::Xf;
use crate::modifiers::{self, ModifierKind};
use crate::scene::{BoneId, BoneKind, Scene};

/// How close the mouse has to be to a dot or a handle to pick it up.
const PICK: f32 = 8.0;
/// How far a handle is drawn from its key at the least. One where the bone comes to a stop
/// has no length, and couldn't be picked up from under its key.
const SHORTEST_HANDLE: f32 = 24.0;
/// How far the mouse goes before a key or handle picked up starts moving.
const STARTS: f32 = 2.0;

/// A key's dot on a path.
#[derive(Clone, Copy, PartialEq)]
pub struct Dot {
    bone: BoneId,
    /// The bone that's keyed, which under IK is the target and not the one with the path.
    keyed: BoneId,
    frame: FrameNumber,
}

/// What can be picked up on a path.
#[derive(Clone, Copy, PartialEq)]
pub enum Spot {
    Key(Dot),
    Handle(Grip),
}

/// The handle a path leaves a key by, or the one it arrives by.
#[derive(Clone, Copy, PartialEq)]
pub struct Grip {
    dot: Dot,
    right: bool,
}

/// A key or handle picked up from a path.
pub struct HeldKey {
    dot: Dot,
    before: Animation,
    how: Hold,
}

enum Hold {
    /// `KayeApp::session` moves the bone.
    Moving,
    Turning(Turning),
    Handle(HeldHandle),
}

/// A key of a bone that only turns.
struct Turning {
    from: Pull,
    ball: Ball,
    base: Xf,
    pose: Xf,
}

struct HeldHandle {
    from: Pull,
    grip: Grip,
    way: Way,
    /// How many frames the handle is from its key.
    run: f32,
    /// How far each channel goes from the key to the handle, as it is now.
    offset: Vec3,
}

/// Where the mouse picked something up, and how far off the middle of it.
struct Pull {
    mouse: Pos2,
    grab: Vec2,
    /// Whether it has gone far enough to mean it.
    started: bool,
}

impl Pull {
    /// Where the thing held should go on screen, once it's being dragged.
    fn to(&mut self, mouse: Pos2) -> Option<Pos2> {
        self.started |= mouse.distance(self.mouse) > STARTS;
        self.started.then(|| mouse + self.grab)
    }
}

/// Everywhere the end of a bone can turn to.
struct Ball {
    middle: Vec3,
    /// From the middle to where it was picked up.
    arm: Vec3,
    /// The way it points now, which says which side of the ball the mouse is on.
    last: Vec3,
}

impl Ball {
    fn new(middle: Vec3, at: Vec3) -> Self {
        Self { middle, arm: at - middle, last: at - middle }
    }

    /// The turn that puts what's held under the mouse, or as near as it gets.
    fn turn_to(&mut self, ray: Ray) -> Quat {
        let radius = self.arm.length();
        let from = ray.origin - self.middle;
        let along = from.dot(ray.dir);
        let nearest = from - ray.dir * along;
        let inside = radius * radius - nearest.length_squared();
        let to = if inside > 0.0 {
            let out = ray.dir * inside.sqrt();
            let (front, back) = (nearest - out, nearest + out);
            if front.distance_squared(self.last) <= back.distance_squared(self.last) { front } else { back }
        } else {
            nearest.normalize_or(self.last.normalize_or(Vec3::Y)) * radius
        };
        self.last = to;
        Quat::from_rotation_arc(self.arm.normalize_or(Vec3::Y), to.normalize_or(Vec3::Y))
    }
}

/// How a bone gets about, and so which of its channels its path is.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    Moves,
    Turns,
}

impl Way {
    /// A limb hangs from the body, so it turns. The body itself, controls, cameras and shapes
    /// go wherever they're put, and so does what Unparent has let go of.
    fn of(scene: &Scene, bone: BoneId) -> Self {
        let b = &scene.bones[bone];
        if b.kind.is_joint() && b.parent.is_some() && !modifiers::is_unparented(scene, bone) { Way::Turns } else { Way::Moves }
    }

    fn channels(self) -> Range<usize> {
        match self {
            Way::Moves => 0..3,
            Way::Turns => 3..6,
        }
    }
}

fn turned(angles: Vec3) -> Quat {
    let [x, y, z] = angles.to_array().map(f32::to_radians);
    Quat::from_euler(glam::EulerRot::XYZ, x, y, z).normalize()
}

impl KayeApp {
    /// Goes to a key and picks it up by its dot. Letting go without moving it only goes there.
    fn pick_up_key(&mut self, dot: Dot, rect: Rect, mouse: Pos2) {
        self.pause();
        self.set_frame(dot.frame as f32);
        if !self.selected_bones().iter().any(|b| *b == dot.bone || modifiers::control_of(&self.scene, *b) == dot.bone) {
            self.select(Selection::Bone(dot.bone));
            self.scroll_to_selection = true;
        }
        self.pick_only(dot);
        let how = match Way::of(&self.scene, dot.keyed) {
            Way::Moves => {
                self.session = Some(Session::new(&self.scene, dot.keyed, OpKind::Move, None, false, mouse));
                Hold::Moving
            }
            Way::Turns => {
                let Some(at) = lines(self).into_iter().find(|l| l.of.bone == dot.bone).and_then(|l| l.at(dot.frame)) else {
                    return;
                };
                let bone = &self.scene.bones[dot.keyed];
                let from = Pull { mouse, grab: self.camera.world_to_screen(at, rect).map_or(Vec2::ZERO, |on| on - mouse), started: false };
                Hold::Turning(Turning { from, ball: Ball::new(bone.base.point(bone.pose.pos), at), base: bone.base, pose: bone.pose })
            }
        };
        self.held_key = Some(HeldKey { dot, before: self.animation.clone(), how });
    }

    fn pick_only(&mut self, dot: Dot) {
        self.timeline.selected = [(dot.keyed, dot.frame)].into_iter().collect();
        graph::follow_keys(self);
    }

    /// Picks up whatever is under the mouse.
    pub fn pick_up_spot(&mut self, spot: Spot, rect: Rect, mouse: Pos2) {
        let grip = match spot {
            Spot::Key(dot) => return self.pick_up_key(dot, rect, mouse),
            Spot::Handle(grip) => grip,
        };
        self.pause();
        self.pick_only(grip.dot);
        let to_screen = self.camera.projector(rect);
        let found = lines(self).iter().find_map(|line| handles(self, line, &to_screen).into_iter().find(|h| h.grip == grip));
        if let Some(handle) = found {
            let from = Pull { mouse, grab: handle.on_screen - mouse, started: false };
            let how = Hold::Handle(HeldHandle { from, grip, way: Way::of(&self.scene, grip.dot.keyed), run: handle.run, offset: handle.offset });
            self.held_key = Some(HeldKey { dot: grip.dot, before: self.animation.clone(), how });
        }
    }

    /// Writes where the held key's bone has been moved to, so the path shows it right away.
    pub fn move_held_key(&mut self) {
        let (Some(HeldKey { dot, before, .. }), Some(session)) = (&self.held_key, &self.session) else {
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

    /// Has a held handle, or the key of something that only turns, follow the mouse.
    pub fn drag_on_path(&mut self, rect: Rect, mouse: Pos2, alone: bool) {
        let Some(mut held) = self.held_key.take() else {
            return;
        };
        let bone = held.dot.keyed;
        let rig = self.scene.bones[bone].rig;
        let mut animation = None;
        match &mut held.how {
            Hold::Moving => {}
            Hold::Turning(key) => {
                if let Some(at) = key.from.to(mouse) {
                    let turn = key.ball.turn_to(self.camera.screen_ray(at, rect));
                    let rot = (key.base.rot.inverse() * turn * key.base.rot * key.pose.rot).normalize();
                    let mut next = held.before.clone();
                    let channels = next.turn_key(bone, held.dot.frame, key.pose.rot, rot);
                    next.close_loop(rig, bone, held.dot.frame, channels);
                    animation = Some(next);
                }
            }
            Hold::Handle(handle) => {
                if let Some(at) = handle.from.to(mouse) {
                    if let Some(offset) = self.pulled(&held.before, handle, self.camera.screen_ray(at, rect)) {
                        handle.offset = offset;
                    }
                    let mut next = held.before.clone();
                    let bend = crate::animation::Bend { channel: handle.way.channels().start, right: handle.grip.right, run: handle.run, offset: handle.offset.to_array(), alone };
                    next.bend_path(rig, bone, held.dot.frame, bend, self.scene.bones[bone].pose);
                    animation = Some(next);
                }
            }
        }
        self.held_key = Some(held);
        if let Some(animation) = animation {
            self.animation = animation;
            self.show_frame();
        }
    }

    /// How far each channel has to go from a key for its handle to be under the mouse.
    fn pulled(&self, before: &Animation, handle: &HeldHandle, ray: Ray) -> Option<Vec3> {
        let dot = handle.grip.dot;
        let line = lines(self).into_iter().find(|l| l.of.bone == dot.bone)?;
        let track = before.tracks.get(&dot.keyed)?;
        let (stand, at) = (Stand::of(self, &line, track, dot.frame)?, line.at(dot.frame)?);
        match handle.way {
            Way::Moves => {
                let from = at + stand.base.rot * handle.offset;
                let facing = self.camera.to_camera();
                let depth = (from - ray.origin).dot(facing) / ray.dir.dot(facing);
                let to = ray.origin + ray.dir * depth;
                to.is_finite().then(|| stand.base.rot.inverse() * (to - at))
            }
            Way::Turns => {
                let mut ball = Ball::new(stand.middle(), at);
                ball.last = stand.reach(Way::Turns, at, handle.offset) - ball.middle;
                // From where the handle is, so that how the limb is twisted there stays.
                ball.arm = ball.last;
                let turn = ball.turn_to(ray);
                let near = stand.angles + handle.offset;
                let rot = stand.base.rot.inverse() * turn * stand.base.rot * turned(near);
                Some(Vec3::from(angles_near(rot.normalize(), near.to_array())) - stand.angles)
            }
        }
    }

    /// Whether something other than a session has hold of a key or handle.
    pub fn holds_path(&self) -> bool {
        self.held_key.as_ref().is_some_and(|held| !matches!(held.how, Hold::Moving))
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
            let label = if matches!(held.how, Hold::Handle(_)) { "Bend path" } else { "Move key" };
            self.history.push_edit(label, Vec::new(), held.before, self.animation.clone());
        }
        self.show_frame();
        true
    }
}

/// The paths on screen: one for each Motion Path, and with 3D Graph on, one for each bone
/// selected. Under IK that's the control, since that's what the keys are on.
pub fn wanted(app: &KayeApp) -> Vec<PathOf> {
    let mut wanted: Vec<PathOf> = Vec::new();
    if app.settings.viewport.graph_3d && app.mode == Mode::Animation {
        for bone in app.selected_bones() {
            let bone = modifiers::control_of(&app.scene, bone);
            let point = if Way::of(&app.scene, bone) == Way::Turns { PathPoint::Tip } else { PathPoint::Joint };
            if app.scene.bones[bone].kind != BoneKind::Shake && wanted.iter().all(|w| w.bone != bone) {
                wanted.push(PathOf { bone, point });
            }
        }
    }
    let kept = app.motion_paths.iter().map(|b| PathOf { bone: *b, point: PathPoint::Widest });
    let kept: Vec<PathOf> = kept.filter(|k| wanted.iter().all(|w| w.bone != modifiers::control_of(&app.scene, k.bone))).collect();
    wanted.extend(kept);
    wanted
}

/// A path as it's drawn.
struct Line {
    of: PathOf,
    keyed: BoneId,
    start: FrameNumber,
    points: Vec<Vec3>,
}

impl Line {
    fn at(&self, frame: FrameNumber) -> Option<Vec3> {
        self.points.get(usize::try_from(frame - self.start).ok()?).copied()
    }
}

fn lines(app: &KayeApp) -> Vec<Line> {
    let paths = &app.motion_path_points;
    let shown = wanted(app).into_iter().filter(|of| app.scene.bone_is_visible(of.bone) || app.scene.bones[of.bone].kind.is_control());
    shown
        .filter_map(|of| {
            let way = paths.ways.get(&of)?;
            let keyed = modifiers::control_of(&app.scene, of.bone);
            let mut line = Line { of, keyed, start: paths.start, points: way.points.clone() };
            // The path catches up a moment after a change, so until then it goes the way its
            // own keys have changed.
            if app.replaying || app.held_key.is_some() {
                if let (Some(held), Some(track)) = (way.held.get(&keyed), app.animation.tracks.get(&keyed)) {
                    let wrap = app.animation.wrap_of(app.scene.bones[keyed].rig);
                    for (i, (point, (base, was))) in line.points.iter_mut().zip(held).enumerate() {
                        let now = track.sample_looped((paths.start + i as FrameNumber) as f32, app.animation.smoothing, (*was, 1.0), wrap);
                        if let Some((now, _)) = now.filter(|(now, _)| !now.approx_eq(*was)) {
                            *point = (*base * now * (*base * *was).inverse()).point(*point);
                        }
                    }
                }
            }
            // So does the frame showing, which goes by the bone itself.
            let shaking = app.scene.modifiers.iter().any(|m| matches!(m.kind, ModifierKind::Shake(_)));
            if app.frame == app.frame.round() && !app.playing && !app.view.stepped && !shaking {
                if let Some(point) = usize::try_from(app.whole_frame() - paths.start).ok().and_then(|i| line.points.get_mut(i)) {
                    *point = of.at(&app.scene);
                }
            }
            Some(line)
        })
        .collect()
}

/// A key's own place in its path, and what its handles are measured from.
struct Stand {
    /// Where the bone is with no pose.
    base: Xf,
    pos: Vec3,
    angles: Vec3,
}

impl Stand {
    fn of(app: &KayeApp, line: &Line, track: &Track, frame: FrameNumber) -> Option<Self> {
        let held = app.motion_path_points.ways.get(&line.of)?.held.get(&line.keyed)?;
        let (base, _) = held.get(usize::try_from(frame - line.start).ok()?)?;
        let now = app.animation.curves_of(&app.scene, line.keyed, track).at(frame as f32)?;
        Some(Self { base: *base, pos: Vec3::from_slice(&now[..3]), angles: Vec3::from_slice(&now[3..6]) })
    }

    fn middle(&self) -> Vec3 {
        self.base.point(self.pos)
    }

    /// Where a handle is, with its key's dot `at` that point.
    fn reach(&self, way: Way, at: Vec3, offset: Vec3) -> Vec3 {
        match way {
            Way::Moves => at + self.base.rot * offset,
            Way::Turns => {
                let rot = |angles: Vec3| self.base.rot * turned(angles);
                self.middle() + rot(self.angles + offset) * (rot(self.angles).inverse() * (at - self.middle()))
            }
        }
    }
}

struct Handle3 {
    grip: Grip,
    run: f32,
    offset: Vec3,
    on_screen: Pos2,
    key: Pos2,
}

/// The keys whose handles show: the ones picked, and the ones on either side of the frame
/// showing. All of them at once would bury a path with a lot of keys.
fn has_handles(app: &KayeApp, keyed: BoneId, track: &Track) -> Vec<usize> {
    if app.playing {
        return Vec::new();
    }
    let next = track.keys.partition_point(|k| (k.frame as f32) <= app.frame);
    let on = next > 0 && track.keys[next - 1].frame as f32 == app.frame;
    let near = next.saturating_sub(if on { 2 } else { 1 })..next + 1;
    (0..track.keys.len()).filter(|i| near.contains(i) || app.timeline.selected.contains(&(keyed, track.keys[*i].frame))).collect()
}

/// The handles of a path, with where each is on screen.
fn handles(app: &KayeApp, line: &Line, to_screen: &impl Fn(Vec3) -> Option<Pos2>) -> Vec<Handle3> {
    let Some(track) = app.animation.tracks.get(&line.keyed).filter(|_| !modifiers::locked_by_ik(&app.scene, line.of.bone)) else {
        return Vec::new();
    };
    let way = Way::of(&app.scene, line.keyed);
    // A Motion Path runs by the joint, which a limb doesn't move by turning, so there's
    // nothing for a handle to bend. The 3D Graph follows the limb's end instead.
    if way == Way::Turns && line.of.point != PathPoint::Tip {
        return Vec::new();
    }
    let mut out = Vec::new();
    for index in has_handles(app, line.keyed, track) {
        let frame = track.keys[index].frame;
        let (Some(at), Some(stand)) = (line.at(frame), Stand::of(app, line, track, frame)) else {
            continue;
        };
        let Some(key) = to_screen(at) else {
            continue;
        };
        for right in [false, true] {
            // Only where the path is a curve on that side, as in the Graph tab.
            let span = if right { Some(index).filter(|i| i + 1 < track.keys.len()) } else { index.checked_sub(1) };
            if span.is_none_or(|i| track.keys[i].easing.style != EaseStyle::Bezier) {
                continue;
            }
            let wrap = app.animation.wrap_of(app.scene.bones[line.keyed].rig);
            let (run, offset) = track.path_handle(index, way.channels().start, right, app.animation.smoothing, wrap);
            let offset = Vec3::from(offset);
            let Some(end) = to_screen(stand.reach(way, at, offset)) else {
                continue;
            };
            let on_screen = if end.distance(key) >= SHORTEST_HANDLE {
                end
            } else {
                // Along itself, or toward the next key where it has no length at all.
                let other = track.keys[if right { index + 1 } else { index - 1 }].frame;
                let toward = line.at(other).and_then(to_screen).map_or(Vec2::ZERO, |on| on - key);
                let own = end - key;
                let aim = if own.length() > 1.0 { own } else { toward };
                let aim = if aim.length() > 1.0 { aim.normalized() } else { vec2(if right { 1.0 } else { -1.0 }, 0.0) };
                key + aim * SHORTEST_HANDLE
            };
            out.push(Handle3 { grip: Grip { dot: Dot { bone: line.of.bone, keyed: line.keyed, frame }, right }, run, offset, on_screen, key });
        }
    }
    out
}

/// The dots of a path's keys, with where each is on screen.
fn dots(app: &KayeApp, line: &Line, points: &[Option<Pos2>]) -> Vec<(Dot, Pos2)> {
    let at = |frame: FrameNumber| usize::try_from(frame - line.start).ok().and_then(|i| *points.get(i)?);
    let dot = |frame| Dot { bone: line.of.bone, keyed: line.keyed, frame };
    app.animation.key_frames(&[line.keyed]).into_iter().filter_map(|frame| Some((dot(frame), at(frame)?))).collect()
}

/// The key or handle under the mouse. Where several keys share a spot, as they do in a pose
/// that's held, the one on the frame showing goes first.
pub fn spot_at(app: &KayeApp, rect: Rect, mouse: Pos2) -> Option<Spot> {
    let to_screen = app.camera.projector(rect);
    let mut near: Vec<(f32, Spot)> = Vec::new();
    // Nothing done by hand can move a bone that IK fully decides.
    for line in lines(app).iter().filter(|l| !modifiers::locked_by_ik(&app.scene, l.of.bone)) {
        let points: Vec<Option<Pos2>> = line.points.iter().map(|p| to_screen(*p)).collect();
        near.extend(dots(app, line, &points).into_iter().map(|(dot, at)| (at.distance(mouse), Spot::Key(dot))));
        near.extend(handles(app, line, &to_screen).into_iter().map(|h| (h.on_screen.distance(mouse), Spot::Handle(h.grip))));
    }
    let order = |spot: &Spot| match spot {
        Spot::Key(dot) => (dot.frame != app.whole_frame(), dot.frame, false),
        Spot::Handle(grip) => (grip.dot.frame != app.whole_frame(), grip.dot.frame, true),
    };
    near.into_iter().filter(|(distance, _)| *distance < PICK).min_by_key(|(distance, spot)| (distance.round() as i32, order(spot))).map(|(_, spot)| spot)
}

/// A line through every frame, a dot on each keyed one, and a ring on the frame showing. The
/// stretch already played is dimmer, as in Blender.
pub fn paint(app: &KayeApp, painter: &Painter, rect: Rect) {
    let now = app.frame - app.motion_path_points.start as f32;
    let color = theme::accent();
    let held = app.held_key.as_ref().map(|held| match &held.how {
        Hold::Handle(handle) => Spot::Handle(handle.grip),
        _ => Spot::Key(held.dot),
    });
    let hot = held.or(app.hovered_spot);
    let to_screen = app.camera.projector(rect);
    for line in &lines(app) {
        let points: Vec<Option<Pos2>> = line.points.iter().map(|p| to_screen(*p)).collect();
        // An edge in the window's color keeps it in sight over a part of any color.
        for ends in points.windows(2) {
            if let [Some(a), Some(b)] = ends {
                painter.line_segment([*a, *b], Stroke::new(3.5, theme::window()));
            }
        }
        for (index, ends) in points.windows(2).enumerate() {
            if let [Some(a), Some(b)] = ends {
                let played = (index as f32) < now;
                painter.line_segment([*a, *b], Stroke::new(1.5, if played { color.gamma_multiply(0.45) } else { color }));
            }
        }
        for at in points.iter().flatten() {
            painter.circle_filled(*at, 1.8, color);
        }
        let handles = handles(app, line, &to_screen);
        for handle in &handles {
            painter.line_segment([handle.key, handle.on_screen], Stroke::new(3.0, theme::window()));
            painter.line_segment([handle.key, handle.on_screen], Stroke::new(1.2, theme::overlay()));
        }
        let dots = dots(app, line, &points);
        for (dot, at) in &dots {
            let picked = app.timeline.selected.contains(&(dot.keyed, dot.frame));
            painter.circle_filled(*at, 3.5, if picked { color } else { theme::overlay() });
            painter.circle_stroke(*at, 3.5, Stroke::new(1.0, theme::overlay()));
        }
        for handle in handles {
            let fill = if hot == Some(Spot::Handle(handle.grip)) { gizmo::hot_color() } else { theme::window() };
            painter.add(Shape::circle_filled(handle.on_screen, 4.0, fill));
            painter.add(Shape::circle_stroke(handle.on_screen, 4.0, Stroke::new(1.5, theme::overlay())));
        }
        if let Some(Some(at)) = usize::try_from(now.round() as i32).ok().and_then(|i| points.get(i)) {
            painter.circle_stroke(*at, 5.5, Stroke::new(1.5, theme::overlay()));
        }
        if let Some((dot, at)) = dots.into_iter().find(|(dot, _)| hot == Some(Spot::Key(*dot))) {
            painter.circle_filled(at, 5.0, gizmo::hot_color());
            viewport::overlay_text(painter, at + vec2(9.0, -20.0), dot.frame.to_string(), theme::font(), theme::overlay());
        }
    }
}
