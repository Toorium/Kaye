//! Interactive transforms: the on-screen handles and the shared drag logic used
//! by both the handles and Blender-style G/R.

use std::f32::consts::{PI, TAU};

use egui::{Color32, Painter, Pos2, Rect, Stroke};
use glam::{Quat, Vec3};

use crate::camera::{OrbitCamera, Ray};
use crate::math::{Xf, closest_on_line};
use crate::scene::{BoneId, PartId, RigId, Scene};

/// The handle colors, which the theme sets: X, Y and Z, then a handle under the mouse,
/// then the handles that move or turn freely.
static COLORS: std::sync::RwLock<([Color32; 3], Color32, Color32)> = std::sync::RwLock::new((
    [Color32::from_rgb(232, 72, 84), Color32::from_rgb(130, 201, 60), Color32::from_rgb(64, 148, 235)],
    Color32::from_rgb(0xFF, 0xE4, 0x38),
    Color32::from_rgb(0xB4, 0xB4, 0xB4),
));

pub fn set_colors(axes: [Color32; 3], hot: Color32, free: Color32) {
    *COLORS.write().unwrap() = (axes, hot, free);
}

/// X, Y and Z, wherever an axis is shown.
pub fn axis_colors() -> [Color32; 3] {
    COLORS.read().unwrap().0
}

pub(crate) fn hot_color() -> Color32 {
    COLORS.read().unwrap().1
}

fn free_color() -> Color32 {
    COLORS.read().unwrap().2
}
const AXIS_NAMES: [&str; 3] = ["X", "Y", "Z"];

const MOVE_LENGTH: f32 = 84.0;
const RING_RADIUS: f32 = 76.0;
const VIEW_RING_RADIUS: f32 = 90.0;
/// How far R R turns a bone for each point the mouse moves, in radians.
const TRACKBALL_SPEED: f32 = 0.009;
const PICK_DISTANCE: f32 = 9.0;
const RING_SEGMENTS: usize = 72;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
    Global,
    Local,
}

impl Space {
    pub fn label(self) -> &'static str {
        match self {
            Space::Global => "Global",
            Space::Local => "Local",
        }
    }
}

/// What a drag turns things around.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pivot {
    /// Each one around its own joint.
    Each,
    /// All of them around the middle of where they are.
    Middle,
    /// Each limb around the point put down for it, which goes along with it, or its joint if it
    /// has none. Whole rigs, and things in the Rigging tab, share one point.
    Point,
}

impl Pivot {
    pub const ALL: [Pivot; 3] = [Pivot::Each, Pivot::Middle, Pivot::Point];

    pub fn label(self) -> &'static str {
        match self {
            Pivot::Each => "Each Bone",
            Pivot::Middle => "Shared Middle",
            Pivot::Point => "Placed Point",
        }
    }
}

/// How heavy G, R and R R make what they move. At 0 it follows the mouse exactly, and
/// at 0.5 it goes half as far, like an influence turned down to half.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Weights {
    pub grab: f32,
    pub rotate: f32,
    pub free_rotate: f32,
}

/// Past this, a bone would barely move at all.
pub const MAX_WEIGHT: f32 = 0.95;

/// Steps a drag goes in, like Studio's Move and Rotate increments. Each is measured from
/// where the drag began, so a bone off the grid keeps its own offset.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Snap {
    /// Studs.
    pub step_move: Option<f32>,
    /// Radians.
    pub step_rotate: Option<f32>,
    /// A share of the size it was, so 0.1 goes by tenths.
    pub step_scale: Option<f32>,
}

fn snap_to(value: f32, step: Option<f32>) -> f32 {
    match step.filter(|s| *s > 1e-6) {
        Some(step) => (value / step).round() * step,
        None => value,
    }
}

/// How much of the mouse's travel a weight lets through.
fn follow(weight: f32) -> f32 {
    if weight.is_finite() { 1.0 - weight.clamp(0.0, MAX_WEIGHT) } else { 1.0 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpKind {
    Move,
    Rotate,
    /// Works out how much bigger, in `Session::factor`, and leaves the rest to whoever
    /// started it, since a rig's keys go along.
    Scale,
}

/// An axis constraint, kept as an index so it can be shown and toggled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AxisLock {
    pub axis: usize,
    pub space: Space,
}

/// What a drag moves. Moving a bone is posing it, and moving a rig is only placing it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moving {
    Bone(BoneId),
    Rig(RigId),
    /// In the Rigging tab: a part at rest, with what hangs from it.
    Part(PartId),
    /// In the Rigging tab: where a joint turns, which moves no part.
    Pivot(BoneId),
    /// In the Rigging tab: an Attachment, by its place in `Scene::attachments`.
    Attachment(usize),
}

impl Moving {
    fn is_rigging(self) -> bool {
        matches!(self, Moving::Part(_) | Moving::Pivot(_) | Moving::Attachment(_))
    }

    /// Where it is now, in the world.
    pub fn frame(self, scene: &Scene) -> Xf {
        match self {
            Moving::Bone(bone) => scene.bones[bone].frame,
            Moving::Rig(rig) => scene.rig_frame(rig),
            Moving::Part(part) => scene.parts[part].world,
            Moving::Pivot(bone) => crate::rigging::pivot(scene, bone).unwrap_or(scene.bones[bone].frame),
            Moving::Attachment(index) => crate::rigging::attachment_frame(scene, index),
        }
    }

    /// Puts a rigging item at a place in the world.
    fn place(self, scene: &mut Scene, frame: Xf) {
        match self {
            Moving::Part(part) => crate::rigging::set_part(scene, part, frame),
            Moving::Pivot(bone) => crate::rigging::set_pivot(scene, bone, frame),
            Moving::Attachment(index) => crate::rigging::set_attachment_frame(scene, index, frame),
            Moving::Bone(_) | Moving::Rig(_) => {}
        }
    }
}

/// Puts several rigging items where they go, parts in the order they hang, so each one's
/// holder is already in place when it's set.
fn place_all(scene: &mut Scene, mut items: Vec<(Moving, Xf)>) {
    let rank = |m: &Moving, scene: &Scene| match m {
        Moving::Part(part) => scene.part_order.iter().position(|p| p == part).unwrap_or(0),
        _ => usize::MAX,
    };
    items.sort_by_key(|(m, _)| rank(m, scene));
    for (moving, frame) in items {
        moving.place(scene, frame);
    }
}

/// One drag from start to confirm or cancel.
#[derive(Clone, Debug)]
pub struct Session {
    pub moving: Moving,
    pub op: OpKind,
    pub lock: Option<AxisLock>,
    /// Modal sessions (G/R) end on a click; handle drags end on release.
    pub modal: bool,
    /// The bone's pose, or the rig's placement.
    pub start_pose: Xf,
    pub start_frame: Xf,
    start_mouse: Pos2,
    last_angle: f32,
    pub angle: f32,
    pub offset: Vec3,
    /// Pressing R again turns a rotate into a free tumble, like Blender.
    pub trackball: bool,
    /// Radians for each point the mouse moves while it tumbles.
    roll: f32,
    last_mouse: Pos2,
    current: Xf,
    /// Where the main bone was when the drag began, however many times the
    /// rotate mode has switched since.
    origin: Xf,
    /// Other selected bones that move along: bone, starting pose, starting frame.
    pub extras: Vec<(BoneId, Xf, Xf)>,
    /// Slows the drag down behind the mouse. Only G and R set these, so a handle
    /// stays under the mouse.
    pub weights: Weights,
    /// Set every frame, since holding Ctrl flips it mid-drag.
    pub snap: Snap,
    /// `angle` after snapping, which is the turn really made.
    turned: f32,
    /// Other parts, pivots or attachments moving along in the Rigging tab, and where each
    /// started.
    pub rig_extras: Vec<(Moving, Xf)>,
    /// The one point everything turns around, or `None` for each thing around itself.
    about: Option<Vec3>,
    /// Each limb's own point, for the bone dragged and then the extras, in place of `about`.
    own: Option<(Vec3, Vec<Vec3>)>,
    /// How many times as big a scale has made it, along its own sides.
    pub factor: Vec3,
    /// Every side scales alike, as a rig's do.
    uniform: bool,
}

/// Where a bone was given to turn around, or its joint.
pub fn own_pivot(scene: &Scene, bone: BoneId) -> Vec3 {
    let bone = &scene.bones[bone];
    bone.pivot.map_or(bone.frame.pos, |at| bone.frame.point(at))
}

/// The other selected bones that move along with a dragged one. A bone whose parent is also
/// moving already follows it, and moving it again would apply the change twice.
pub fn moving_along(scene: &Scene, main: BoneId, selected: &[BoneId]) -> Vec<BoneId> {
    let moving: Vec<BoneId> = selected.iter().copied().filter(|b| *b != main).collect();
    let related = |a: BoneId, b: BoneId| std::iter::successors(scene.bones[a].parent, |p| scene.bones[*p].parent).any(|p| p == b);
    let apart = |b: &BoneId| !related(*b, main) && !related(main, *b) && !moving.iter().any(|other| related(*b, *other));
    moving.iter().copied().filter(apart).collect()
}

impl Session {
    pub fn new(scene: &Scene, bone: BoneId, op: OpKind, lock: Option<AxisLock>, modal: bool, mouse: Pos2) -> Self {
        let b = &scene.bones[bone];
        Self::starting(Moving::Bone(bone), b.pose, b.frame, op, lock, modal, mouse)
    }

    /// A drag of a whole rig, around the part it stands on.
    pub fn for_rig(scene: &Scene, rig: RigId, op: OpKind, lock: Option<AxisLock>, modal: bool, mouse: Pos2) -> Self {
        Self::starting(Moving::Rig(rig), scene.rigs[rig].placement, scene.rig_frame(rig), op, lock, modal, mouse)
    }

    fn starting(moving: Moving, start_pose: Xf, frame: Xf, op: OpKind, lock: Option<AxisLock>, modal: bool, mouse: Pos2) -> Self {
        Self {
            moving,
            op,
            lock,
            modal,
            start_pose,
            start_frame: frame,
            start_mouse: mouse,
            last_angle: f32::NAN,
            angle: 0.0,
            offset: Vec3::ZERO,
            trackball: false,
            roll: TRACKBALL_SPEED,
            last_mouse: mouse,
            current: frame,
            origin: frame,
            extras: Vec::new(),
            weights: Weights::default(),
            snap: Snap::default(),
            turned: 0.0,
            rig_extras: Vec::new(),
            about: None,
            own: None,
            factor: Vec3::ONE,
            uniform: false,
        }
    }

    /// A drag that only works out how much bigger something gets. `uniform` keeps every side
    /// alike.
    pub fn for_scale(moving: Moving, frame: Xf, uniform: bool, lock: Option<AxisLock>, modal: bool, mouse: Pos2) -> Self {
        let mut session = Self::starting(moving, frame, frame, OpKind::Scale, lock, modal, mouse);
        session.uniform = uniform;
        session
    }

    /// As in Blender, how far the mouse is from the middle over how far it was. A handle goes
    /// by how far along its own line that is.
    fn scale_by(&self, camera: &OrbitCamera, rect: Rect, mouse: Pos2) -> Vec3 {
        let center = camera.world_to_screen(self.start_frame.pos, rect).unwrap_or(rect.center());
        let (start, now) = (self.start_mouse - center, mouse - center);
        let along = self.lock.filter(|_| !self.modal).and_then(|lock| {
            let tip = self.start_frame.pos + self.axis_dir(lock) * camera.world_per_point(self.start_frame.pos, rect) * MOVE_LENGTH;
            let dir = (camera.world_to_screen(tip, rect)? - center).normalized();
            (start.dot(dir) > 1.0).then(|| now.dot(dir) / start.dot(dir))
        });
        // Beginning right on the middle would have the smallest move make it enormous.
        let ratio = along.unwrap_or_else(|| now.length() / start.length().max(12.0));
        let ratio = snap_to(ratio, self.snap.step_scale).clamp(crate::scale::LEAST, crate::scale::MOST);
        match self.lock.filter(|_| !self.uniform) {
            Some(lock) => {
                let mut by = Vec3::ONE;
                by[lock.axis] = ratio;
                by
            }
            None => Vec3::splat(ratio),
        }
    }

    /// Turns everything around this one point.
    pub fn turning_about(mut self, about: Option<Vec3>) -> Self {
        self.about = about;
        self
    }

    /// Turns each bone around the point put down for it. Goes after the extras are in.
    pub fn turning_about_own(mut self, scene: &Scene, bone: BoneId) -> Self {
        self.own = Some((own_pivot(scene, bone), self.extras.iter().map(|(b, _, _)| own_pivot(scene, *b)).collect()));
        self
    }

    /// The point the drag turns around.
    pub fn pivot(&self) -> Vec3 {
        self.about.or(self.own.as_ref().map(|o| o.0)).unwrap_or(self.start_frame.pos)
    }

    pub fn with_weights(mut self, weights: Weights) -> Self {
        self.weights = weights;
        self
    }

    /// Rolls the bone like a ball as big as the rings, so its near side stays under the mouse.
    pub fn rolling(mut self, gizmo_size: f32) -> Self {
        self.trackball = true;
        self.roll = 1.0 / (RING_RADIUS * gizmo_size.max(0.1));
        self
    }

    /// Adds other selected bones to the drag.
    pub fn with_extras(mut self, scene: &Scene, selected: &[BoneId]) -> Self {
        if let Moving::Bone(main) = self.moving {
            self.extras = moving_along(scene, main, selected).into_iter().map(|b| (b, scene.bones[b].pose, scene.bones[b].frame)).collect();
        }
        self
    }

        fn axis_dir(&self, lock: AxisLock) -> Vec3 {
        axis_vector(lock.axis, lock.space, self.start_frame)
    }

    /// Applies the current mouse position to the bone.
    pub fn update(&mut self, scene: &mut Scene, camera: &OrbitCamera, rect: Rect, mouse: Pos2) {
        if self.op == OpKind::Scale {
            self.last_mouse = mouse;
            self.factor = self.scale_by(camera, rect, mouse);
            return;
        }
        let pivot = self.pivot();
        let turned = |turn: Quat| Xf::new((turn * self.start_frame.rot).normalize(), pivot + turn * (self.start_frame.pos - pivot));
        let frame = match self.op {
            OpKind::Move => {
                let start = camera.screen_ray(self.start_mouse, rect);
                let now = camera.screen_ray(mouse, rect);
                let follow = follow(self.weights.grab);
                let step = self.snap.step_move;
                self.offset = match self.lock {
                    Some(lock) => {
                        let dir = self.axis_dir(lock);
                        match (
                            closest_on_line(pivot, dir, start.origin, start.dir),
                            closest_on_line(pivot, dir, now.origin, now.dir),
                        ) {
                            (Some(a), Some(b)) => dir * snap_to(((b - a) * follow).clamp(-5000.0, 5000.0), step),
                            _ => self.offset,
                        }
                    }
                    None => {
                        let n = camera.to_camera();
                        match (ray_plane(start, pivot, n), ray_plane(now, pivot, n)) {
                            // Each world axis in whole steps, the way Studio's grid works.
                            (Some(a), Some(b)) => {
                                let d = (b - a) * follow;
                                Vec3::new(snap_to(d.x, step), snap_to(d.y, step), snap_to(d.z, step))
                            }
                            _ => self.offset,
                        }
                    }
                };
                Xf::new(self.start_frame.rot, self.start_frame.pos + self.offset)
            }
            OpKind::Rotate if self.trackball => {
                // Rolls the bone like a ball under the cursor, going by how far the mouse is
                // from where it began. Adding up each step instead leaves a twist behind
                // after a circle, so bringing the mouse back wouldn't bring the bone back.
                let d = (mouse - self.start_mouse) * self.roll * follow(self.weights.free_rotate);
                turned(Quat::from_scaled_axis(camera.up() * d.x + camera.right() * d.y))
            }
            OpKind::Rotate => {
                let center = camera.world_to_screen(pivot, rect).unwrap_or(rect.center());
                let d = mouse - center;
                let screen_angle = (-d.y).atan2(d.x);
                if self.last_angle.is_nan() {
                    let d0 = self.start_mouse - center;
                    self.last_angle = (-d0.y).atan2(d0.x);
                }
                // Unwrapped, so spinning past 180 degrees keeps going.
                let mut step = screen_angle - self.last_angle;
                if step > PI {
                    step -= TAU;
                } else if step < -PI {
                    step += TAU;
                }
                self.last_angle = screen_angle;
                // Kept as the turn the bone makes, so the readout shows what it did.
                self.angle += step * follow(self.weights.rotate);
                self.turned = snap_to(self.angle, self.snap.step_rotate);
                let to_camera = camera.to_camera();
                // Counter-clockwise on screen is positive around an axis aimed at the viewer.
                let (axis, sign) = match self.lock {
                    Some(lock) => {
                        let a = self.axis_dir(lock);
                        (a, if a.dot(to_camera) >= 0.0 { 1.0 } else { -1.0 })
                    }
                    None => (to_camera, 1.0),
                };
                turned(Quat::from_axis_angle(axis, self.turned * sign))
            }
            OpKind::Scale => return,
        };
        self.last_mouse = mouse;
        self.current = frame;
        // Each extra turns the same way around its own middle, and moves as far. Turning about
        // one point, they all go round it as if they were joined.
        let turn = frame.rot * self.origin.rot.inverse();
        let shift = frame.pos - self.origin.pos;
        let whole = frame * self.origin.inverse();
        let carried = |start: &Xf| match self.about {
            Some(_) => whole * *start,
            None => Xf::new((turn * start.rot).normalize(), start.pos + shift),
        };
        let bone = match self.moving {
            Moving::Bone(bone) => bone,
            Moving::Rig(rig) => {
                scene.set_rig_placement(rig, whole * self.start_pose);
                return;
            }
            moving => {
                let mut items = vec![(moving, frame)];
                items.extend(self.rig_extras.iter().map(|(m, start)| (*m, carried(start))));
                place_all(scene, items);
                return;
            }
        };
        for (i, (bone, _, start)) in self.extras.iter().enumerate() {
            let to = match &self.own {
                // The same turn around its own point, and as far as the dragged one's went.
                Some((main, others)) => {
                    let moved = whole.point(*main) - *main;
                    Xf::new((turn * start.rot).normalize(), others[i] + turn * (start.pos - others[i]) + moved)
                }
                None => carried(start),
            };
            scene.bones[*bone].pose = scene.pose_at(*bone, to);
        }
        scene.set_bone_frame(bone, frame);
    }

    /// Carries on from the current pose after switching rotate modes.
    fn rebase(&mut self) {
        self.start_frame = self.current;
        self.start_mouse = self.last_mouse;
        self.last_angle = f32::NAN;
        self.angle = 0.0;
        self.turned = 0.0;
    }

    /// R during a rotate switches between view rotation and free rotation.
    pub fn press_rotate(&mut self) {
        if self.op == OpKind::Rotate {
            self.rebase();
            self.lock = None;
            self.trackball = !self.trackball;
            self.roll = TRACKBALL_SPEED;
        }
    }

    /// Blender's X, X, X cycle: global axis, then local axis, then free.
    pub fn press_axis(&mut self, axis: usize) {
        if self.op == OpKind::Scale {
            // Sides only grow along themselves, so there's one way to lock each, and a rig
            // has none.
            let lock = AxisLock { axis, space: Space::Local };
            self.lock = if self.uniform || self.lock == Some(lock) { None } else { Some(lock) };
            return;
        }
        if self.trackball {
            self.rebase();
            self.trackball = false;
        }
        self.lock = match self.lock {
            Some(l) if l.axis == axis && l.space == Space::Global => Some(AxisLock {
                axis,
                space: Space::Local,
            }),
            Some(l) if l.axis == axis => None,
            _ => Some(AxisLock {
                axis,
                space: Space::Global,
            }),
        };
    }

    pub fn cancel(&self, scene: &mut Scene) {
        for (bone, pose, _) in &self.extras {
            scene.bones[*bone].pose = *pose;
        }
        match self.moving {
            Moving::Bone(bone) => scene.set_bone_pose(bone, self.start_pose),
            Moving::Rig(rig) => scene.set_rig_placement(rig, self.start_pose),
            moving => {
                let mut items = vec![(moving, self.start_pose)];
                items.extend(self.rig_extras.iter().copied());
                place_all(scene, items);
            }
        }
    }

    /// A drag in the Rigging tab of a part, pivot or attachment, carrying other selected
    /// ones along.
    pub fn for_rigging(scene: &Scene, moving: Moving, others: &[Moving], op: OpKind, lock: Option<AxisLock>, modal: bool, mouse: Pos2) -> Self {
        let frame = moving.frame(scene);
        let mut session = Self::starting(moving, frame, frame, op, lock, modal, mouse);
        session.rig_extras = others.iter().filter(|m| **m != moving && m.is_rigging()).map(|m| (*m, m.frame(scene))).collect();
        session
    }

    /// Short text for the viewport while dragging.
    pub fn readout(&self) -> String {
        let axis = match self.lock {
            Some(l) => format!(
                " along {} ({})",
                AXIS_NAMES[l.axis],
                l.space.label().to_lowercase()
            ),
            None => String::new(),
        };
        match self.op {
            OpKind::Move => format!("Move {:.3} studs{axis}", self.offset.length()),
            OpKind::Rotate if self.trackball => "Free Rotate".to_string(),
            OpKind::Rotate => format!("Rotate {:.1}\u{b0}{axis}", self.turned.to_degrees()),
            OpKind::Scale => {
                let by = self.lock.map_or(self.factor.x, |l| self.factor[l.axis]);
                let axis = self.lock.map_or(String::new(), |l| format!(" along {}", AXIS_NAMES[l.axis]));
                format!("Scale {by:.3}{axis}")
            }
        }
    }
}

fn axis_vector(axis: usize, space: Space, frame: Xf) -> Vec3 {
    let v = [Vec3::X, Vec3::Y, Vec3::Z][axis];
    match space {
        Space::Global => v,
        Space::Local => frame.rot * v,
    }
}

fn ray_plane(ray: Ray, point: Vec3, normal: Vec3) -> Option<Vec3> {
    let denom = ray.dir.dot(normal);
    if denom.abs() < 1e-6 {
        return None;
    }
    Some(ray.origin + ray.dir * ((point - ray.origin).dot(normal) / denom))
}

/// A handle on the gizmo under the mouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    MoveAxis(usize),
    MoveFree,
    RotateAxis(usize),
    RotateView,
    /// Anywhere inside the rings. A drag rolls freely, and a click goes to what's behind.
    RotateFree,
    ScaleAxis(usize),
    ScaleAll,
}

impl Handle {
    pub fn session_args(self, space: Space) -> (OpKind, Option<AxisLock>) {
        match self {
            Handle::MoveAxis(axis) => (OpKind::Move, Some(AxisLock { axis, space })),
            Handle::MoveFree => (OpKind::Move, None),
            Handle::RotateAxis(axis) => (OpKind::Rotate, Some(AxisLock { axis, space })),
            Handle::RotateView | Handle::RotateFree => (OpKind::Rotate, None),
            Handle::ScaleAxis(axis) => (OpKind::Scale, Some(AxisLock { axis, space: Space::Local })),
            Handle::ScaleAll => (OpKind::Scale, None),
        }
    }
}

fn segment_distance(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(1e-4)).clamp(0.0, 1.0);
    (p - (a + ab * t)).length()
}

/// The screen-space polyline of a ring, with a flag for the half facing the viewer.
fn ring_points(camera: &OrbitCamera, rect: Rect, center: Vec3, axis: Vec3, radius: f32) -> Vec<(Pos2, bool)> {
    let u = axis.any_orthonormal_vector();
    let v = axis.cross(u);
    let to_camera = if camera.is_ortho() {
        camera.to_camera()
    } else {
        (camera.eye() - center).normalize()
    };
    // A ring nearly facing the viewer has no meaningful back half. Off-center
    // perspective would otherwise hide half of a ring that looks fully round.
    let face_on = axis.dot(to_camera).abs() > 0.8;
    let to_screen = camera.projector(rect);
    (0..=RING_SEGMENTS)
        .filter_map(|i| {
            let a = TAU * i as f32 / RING_SEGMENTS as f32;
            let dir = u * a.cos() + v * a.sin();
            let facing = face_on || dir.dot(to_camera) > -0.02;
            to_screen(center + dir * radius).map(|s| (s, facing))
        })
        .collect()
}

pub struct GizmoView<'a> {
    pub camera: &'a OrbitCamera,
    pub rect: Rect,
    pub frame: Xf,
    pub space: Space,
    pub op: OpKind,
    /// Multiplies every handle's on-screen size.
    pub size: f32,
}

impl GizmoView<'_> {
    fn axis(&self, i: usize) -> Vec3 {
        // Something scales along its own sides, whichever way the other handles go.
        let space = if self.op == OpKind::Scale { Space::Local } else { self.space };
        axis_vector(i, space, self.frame)
    }

    fn middle(&self) -> Handle {
        if self.op == OpKind::Scale { Handle::ScaleAll } else { Handle::MoveFree }
    }

    fn arm(&self, i: usize) -> Handle {
        if self.op == OpKind::Scale { Handle::ScaleAxis(i) } else { Handle::MoveAxis(i) }
    }

    fn world_scale(&self) -> f32 {
        self.camera.world_per_point(self.frame.pos, self.rect) * self.size
    }

    pub fn hit_test(&self, mouse: Pos2) -> Option<Handle> {
        let center = self.camera.world_to_screen(self.frame.pos, self.rect)?;
        let scale = self.world_scale();
        match self.op {
            OpKind::Move | OpKind::Scale => {
                if (mouse - center).length() < 11.0 {
                    return Some(self.middle());
                }
                let mut best = None;
                let mut best_dist = PICK_DISTANCE;
                for i in 0..3 {
                    let end = self.frame.pos + self.axis(i) * MOVE_LENGTH * scale;
                    if let Some(end) = self.camera.world_to_screen(end, self.rect) {
                        let d = segment_distance(mouse, center, end);
                        if d < best_dist {
                            best_dist = d;
                            best = Some(self.arm(i));
                        }
                    }
                }
                best
            }
            OpKind::Rotate => {
                let mut best = None;
                let mut best_dist = PICK_DISTANCE;
                for i in 0..3 {
                    let pts = ring_points(self.camera, self.rect, self.frame.pos, self.axis(i), RING_RADIUS * scale);
                    for w in pts.windows(2) {
                        if w[0].1 && w[1].1 {
                            let d = segment_distance(mouse, w[0].0, w[1].0);
                            if d < best_dist {
                                best_dist = d;
                                best = Some(Handle::RotateAxis(i));
                            }
                        }
                    }
                }
                if best.is_none() {
                    let out = (mouse - center).length();
                    if (out - VIEW_RING_RADIUS * self.size).abs() < PICK_DISTANCE {
                        return Some(Handle::RotateView);
                    }
                    if out < RING_RADIUS * self.size {
                        return Some(Handle::RotateFree);
                    }
                }
                best
            }
        }
    }

    pub fn paint(&self, painter: &Painter, hot: Option<Handle>) {
        let Some(center) = self.camera.world_to_screen(self.frame.pos, self.rect) else {
            return;
        };
        match self.op {
            OpKind::Move | OpKind::Scale => self.paint_move(painter, center, hot),
            OpKind::Rotate => self.paint_rotate(painter, center, hot),
        }
    }

    fn paint_move(&self, painter: &Painter, center: Pos2, hot: Option<Handle>) {
        let scale = self.world_scale();
        let mut order = [0, 1, 2];
        // Farthest arrow first so the nearest stays on top.
        order.sort_by(|a, b| {
            let (a, b) = (self.axis(*a).dot(self.camera.to_camera()), self.axis(*b).dot(self.camera.to_camera()));
            a.total_cmp(&b)
        });
        for i in order {
            let color = if hot == Some(self.arm(i)) { hot_color() } else { axis_colors()[i] };
            let end = self.frame.pos + self.axis(i) * MOVE_LENGTH * scale;
            let Some(end) = self.camera.world_to_screen(end, self.rect) else {
                continue;
            };
            painter.line_segment([center, end], Stroke::new(1.8, color));
            let dir = (end - center).normalized();
            if self.op == OpKind::Scale {
                painter.rect_filled(Rect::from_center_size(end, egui::vec2(9.0, 9.0)), 1.0, color);
            } else if dir.length() > 0.5 {
                let side = dir.rot90() * 4.5;
                let tip = end + dir * 12.0;
                painter.add(egui::Shape::convex_polygon(
                    vec![tip, end + side, end - side],
                    color,
                    Stroke::NONE,
                ));
            }
        }
        let color = if hot == Some(self.middle()) { hot_color() } else { free_color() };
        if self.op == OpKind::Scale {
            painter.rect_filled(Rect::from_center_size(center, egui::vec2(10.0, 10.0)), 1.0, color);
        } else {
            painter.circle_stroke(center, 5.0, Stroke::new(1.5, color));
        }
    }

    fn paint_rotate(&self, painter: &Painter, center: Pos2, hot: Option<Handle>) {
        let scale = self.world_scale();
        if hot == Some(Handle::RotateFree) {
            painter.circle_filled(center, RING_RADIUS * self.size, free_color().gamma_multiply(0.14));
        }
        for i in 0..3 {
            let color = if hot == Some(Handle::RotateAxis(i)) { hot_color() } else { axis_colors()[i] };
            let width = if hot == Some(Handle::RotateAxis(i)) { 2.6 } else { 1.8 };
            let pts = ring_points(self.camera, self.rect, self.frame.pos, self.axis(i), RING_RADIUS * scale);
            for w in pts.windows(2) {
                let stroke = if w[0].1 && w[1].1 {
                    Stroke::new(width, color)
                } else {
                    Stroke::new(1.0, color.gamma_multiply(0.18))
                };
                painter.line_segment([w[0].0, w[1].0], stroke);
            }
        }
        let color = if hot == Some(Handle::RotateView) { hot_color() } else { free_color() };
        painter.circle_stroke(center, VIEW_RING_RADIUS * self.size, Stroke::new(1.2, color));
            }
}

/// Draws the guide shown during a drag: an infinite-looking line on the locked
/// axis, or a rubber band from the pivot to the mouse when rotating.
pub fn paint_session_guides(painter: &Painter, session: &Session, camera: &OrbitCamera, rect: Rect, mouse: Pos2) {
    let pivot = session.pivot();
    let Some(center) = camera.world_to_screen(pivot, rect) else {
        return;
    };
    if let Some(lock) = session.lock {
        let dir = session.axis_dir(lock);
        let reach = camera.world_per_point(pivot, rect) * 4000.0;
        if session.op != OpKind::Rotate {
            if let (Some(a), Some(b)) = (
                camera.world_to_screen(pivot - dir * reach, rect),
                camera.world_to_screen(pivot + dir * reach, rect),
            ) {
                painter.line_segment([a, b], Stroke::new(1.5, axis_colors()[lock.axis]));
            }
        } else {
            let radius = camera.world_per_point(pivot, rect) * RING_RADIUS;
            let pts = ring_points(camera, rect, pivot, dir, radius);
            for w in pts.windows(2) {
                painter.line_segment([w[0].0, w[1].0], Stroke::new(1.8, axis_colors()[lock.axis]));
            }
        }
    }
    if session.trackball {
        painter.circle_stroke(center, VIEW_RING_RADIUS, Stroke::new(1.2, Color32::from_white_alpha(120)));
    } else if session.op != OpKind::Move {
        painter.line_segment([center, mouse], Stroke::new(1.0, Color32::from_white_alpha(90)));
    }
}

/// Screen distance from a point to a bone's drawn segment, for picking. `to_screen` is
/// the camera's `projector`, made once for every bone being tried.
pub fn bone_screen_distance(scene: &Scene, bone: BoneId, to_screen: &impl Fn(Vec3) -> Option<Pos2>, mouse: Pos2) -> Option<f32> {
    let b = &scene.bones[bone];
    let a = to_screen(b.head())?;
    let c = to_screen(b.tail())?;
    Some(segment_distance(mouse, a, c))
}

