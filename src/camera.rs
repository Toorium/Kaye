//! Orbit camera. Roblox space is right-handed and Y-up, and characters face -Z,
//! so the Front view looks from -Z toward +Z.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use egui::{Pos2, Rect, pos2};
use glam::camera::rh::proj::directx;
use glam::{EulerRot, Mat4, Quat, Vec3, Vec4Swizzles};

use crate::math::Xf;

/// Looking through a camera in the scene. While set, the orbit camera answers every
/// question with this view, so handles and picking keep working through it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThroughView {
    pub frame: Xf,
    /// Vertical field of view, in radians.
    pub fov: f32,
}

impl ThroughView {
    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        directx::perspective(self.fov, aspect, 0.05, 8000.0) * self.frame.matrix().inverse()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewPreset {
    Front,
    Back,
    Right,
    Left,
    Top,
    Bottom,
}

impl ViewPreset {
    pub fn label(self) -> &'static str {
        match self {
            ViewPreset::Front => "Front",
            ViewPreset::Back => "Back",
            ViewPreset::Right => "Right",
            ViewPreset::Left => "Left",
            ViewPreset::Top => "Top",
            ViewPreset::Bottom => "Bottom",
        }
    }

    pub fn angles(self) -> (f32, f32) {
        match self {
            ViewPreset::Front => (PI, 0.0),
            ViewPreset::Back => (0.0, 0.0),
            ViewPreset::Right => (FRAC_PI_2, 0.0),
            ViewPreset::Left => (-FRAC_PI_2, 0.0),
            ViewPreset::Top => (PI, -FRAC_PI_2),
            ViewPreset::Bottom => (PI, FRAC_PI_2),
        }
    }
}

#[derive(Clone, Debug)]
pub struct OrbitCamera {
    pub target: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    /// How far the view leans over. Only a trackball orbit leaves any.
    pub roll: f32,
    pub dist: f32,
    pub ortho: bool,
    /// Front, Back, Left, Right, Top and Bottom turn Orthographic on by themselves.
    pub auto_ortho: bool,
    /// One of those did, so orbiting away goes back to perspective.
    borrowed_ortho: bool,
    /// Orbiting rolls the view over the top with no stop, in place of keeping it upright.
    pub trackball: bool,
    anim: Option<(f32, f32)>,
    /// The preset this camera is resting on, shown in the viewport label.
    pub preset: Option<ViewPreset>,
    /// Vertical field of view, in radians.
    pub fov: f32,
    pub smooth_views: bool,
    pub view_speed: f32,
    pub through: Option<ThroughView>,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            target: Vec3::new(0.0, 2.5, 0.0),
            yaw: PI - 0.55,
            pitch: -0.28,
            roll: 0.0,
            dist: 14.0,
            ortho: false,
            auto_ortho: true,
            borrowed_ortho: false,
            trackball: false,
            anim: None,
            preset: None,
            fov: 0.6,
            smooth_views: true,
            view_speed: 1.0,
            through: None,
        }
    }
}

/// A ray in world space.
#[derive(Clone, Copy, Debug)]
pub struct Ray {
    pub origin: Vec3,
    pub dir: Vec3,
}

impl OrbitCamera {
    pub fn rotation(&self) -> Quat {
        match self.through {
            Some(view) => view.frame.rot,
            None => self.free_rotation(),
        }
    }

    fn free_rotation(&self) -> Quat {
        Quat::from_euler(EulerRot::YXZ, self.yaw, self.pitch, self.roll)
    }

    fn set_rotation(&mut self, rotation: Quat) {
        (self.yaw, self.pitch, self.roll) = rotation.normalize().to_euler(EulerRot::YXZ);
    }

    pub fn eye(&self) -> Vec3 {
        match self.through {
            Some(view) => view.frame.pos,
            None => self.target + self.rotation() * Vec3::Z * self.dist,
        }
    }

    /// Where the orbit view is, even while looking through a camera.
    pub fn free_frame(&self) -> Xf {
        let rot = self.free_rotation();
        Xf::new(rot, self.target + rot * Vec3::Z * self.dist)
    }

    /// Cameras in the scene are always perspective.
    pub fn is_ortho(&self) -> bool {
        self.ortho && self.through.is_none()
    }

    fn view_fov(&self) -> f32 {
        self.through.map_or(self.fov, |view| view.fov)
    }

    /// Direction from the scene toward the camera.
    pub fn to_camera(&self) -> Vec3 {
        self.rotation() * Vec3::Z
    }

    pub fn right(&self) -> Vec3 {
        self.rotation() * Vec3::X
    }

    pub fn up(&self) -> Vec3 {
        self.rotation() * Vec3::Y
    }

    pub fn view(&self) -> Mat4 {
        Mat4::from_rotation_translation(self.rotation(), self.eye()).inverse()
    }

    pub fn projection(&self, aspect: f32) -> Mat4 {
        if self.is_ortho() {
            let h = self.half_height_at_target();
            directx::orthographic(-h * aspect, h * aspect, -h, h, -2000.0, 6000.0)
        } else {
            let near = (self.dist * 0.01).max(0.01);
            directx::perspective(self.view_fov(), aspect, near, (self.dist * 200.0).max(8000.0))
        }
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        self.projection(aspect) * self.view()
    }

    fn half_height_at_target(&self) -> f32 {
        self.dist * (self.fov * 0.5).tan()
    }

    /// World units covered by one screen point at `point`'s depth.
    pub fn world_per_point(&self, point: Vec3, rect: Rect) -> f32 {
        self.point_scale(rect)(point)
    }

    /// `world_per_point` with what doesn't depend on the point worked out once, for
    /// sizing many bones in a frame.
    pub fn point_scale(&self, rect: Rect) -> impl Fn(Vec3) -> f32 + use<> {
        let height = rect.height().max(1.0);
        let ortho = self.is_ortho().then(|| 2.0 * self.half_height_at_target() / height);
        let (eye, forward, tan) = (self.eye(), -self.to_camera(), (self.view_fov() * 0.5).tan());
        move |point| ortho.unwrap_or_else(|| 2.0 * (point - eye).dot(forward).max(0.01) * tan / height)
    }

    pub fn world_to_screen(&self, p: Vec3, rect: Rect) -> Option<Pos2> {
        self.projector(rect)(p)
    }

    /// `world_to_screen` with the view worked out once, for placing many points in a frame.
    pub fn projector(&self, rect: Rect) -> impl Fn(Vec3) -> Option<Pos2> + use<> {
        let view_proj = self.view_proj(rect.aspect_ratio());
        move |p| {
            let clip = view_proj * p.extend(1.0);
            if clip.w <= 1e-5 {
                return None;
            }
            let ndc = clip.xyz() / clip.w;
            Some(pos2(
                rect.left() + (ndc.x * 0.5 + 0.5) * rect.width(),
                rect.top() + (0.5 - ndc.y * 0.5) * rect.height(),
            ))
        }
    }

    pub fn screen_ray(&self, pos: Pos2, rect: Rect) -> Ray {
        let nx = (pos.x - rect.left()) / rect.width() * 2.0 - 1.0;
        let ny = 1.0 - (pos.y - rect.top()) / rect.height() * 2.0;
        let h = self.half_height_at_target();
        let aspect = rect.aspect_ratio();
        if self.is_ortho() {
            let dir = -self.to_camera();
            let origin = self.target + self.right() * (nx * h * aspect) + self.up() * (ny * h)
                - dir * 4000.0;
            Ray { origin, dir }
        } else {
            let tan = (self.view_fov() * 0.5).tan();
            let dir = (self.rotation() * Vec3::new(nx * tan * aspect, ny * tan, -1.0)).normalize();
            Ray {
                origin: self.eye(),
                dir,
            }
        }
    }

    /// Turns Orthographic on or off because someone asked, so it stays that way.
    pub fn set_ortho(&mut self, on: bool) {
        self.ortho = on;
        self.borrowed_ortho = false;
    }

    /// Whether the view is Orthographic for as long as it stays put, and in perspective after.
    pub fn ortho_is_borrowed(&self) -> bool {
        self.borrowed_ortho
    }

    fn leave_preset(&mut self) {
        self.anim = None;
        self.preset = None;
        if std::mem::take(&mut self.borrowed_ortho) {
            self.ortho = false;
        }
    }

    pub fn orbit(&mut self, dx: f32, dy: f32) {
        // Pressing the button without moving isn't leaving the view.
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        self.leave_preset();
        let (dx, dy) = (dx * 0.008, dy * 0.008);
        if self.trackball {
            // About the screen's own axes, whichever way up the view is.
            self.set_rotation(self.free_rotation() * Quat::from_euler(EulerRot::YXZ, -dx, -dy, 0.0));
            return;
        }
        self.roll = 0.0;
        self.yaw -= dx;
        self.pitch = (self.pitch - dy).clamp(-FRAC_PI_2, FRAC_PI_2);
    }

    /// Flies the view, as Roblox Studio's camera does: `look` is how far the mouse moved, and
    /// `travel` how far to go right, up and back, in studs along the view's own sides.
    pub fn fly(&mut self, look: egui::Vec2, travel: Vec3) {
        if look == egui::Vec2::ZERO && travel == Vec3::ZERO {
            return;
        }
        self.leave_preset();
        // An orthographic view has nowhere to stand, so there'd be no flying forward in it.
        self.ortho = false;
        let eye = self.free_frame().pos;
        self.roll = 0.0;
        self.yaw -= look.x * 0.005;
        self.pitch = (self.pitch - look.y * 0.005).clamp(-FRAC_PI_2, FRAC_PI_2);
        let rotation = self.free_rotation();
        self.target = eye + rotation * (travel - Vec3::Z * self.dist);
    }

    /// Orbits while keeping `pivot` fixed on screen, rather than the view's center.
    pub fn orbit_about(&mut self, dx: f32, dy: f32, pivot: Vec3) {
        let before = self.rotation();
        self.orbit(dx, dy);
        let turn = self.rotation() * before.inverse();
        self.target = pivot + turn * (self.target - pivot);
    }

    /// Zooms toward what's under the mouse instead of the view's center.
    pub fn zoom_at(&mut self, factor: f32, mouse: Pos2, rect: Rect) {
        let ray = self.screen_ray(mouse, rect);
        let normal = self.to_camera();
        let denom = ray.dir.dot(normal);
        if denom.abs() > 1e-5 {
            let hit = ray.origin + ray.dir * ((self.target - ray.origin).dot(normal) / denom);
            self.target = hit + (self.target - hit) * factor;
        }
        self.zoom(factor);
    }

    pub fn pan(&mut self, dx: f32, dy: f32, rect: Rect) {
        let wpp = self.world_per_point(self.target, rect);
        self.target += (self.up() * dy - self.right() * dx) * wpp;
    }

    pub fn zoom(&mut self, factor: f32) {
        self.dist = (self.dist * factor).clamp(0.2, 20000.0);
    }

    pub fn frame_bounds(&mut self, min: Vec3, max: Vec3) {
        self.target = (min + max) * 0.5;
        let radius = (max - min).length() * 0.5;
        self.dist = (radius.max(0.5) / (self.fov * 0.5).sin() * 1.15).max(1.0);
    }

    pub fn set_preset(&mut self, preset: ViewPreset) {
        let (yaw, pitch) = preset.angles();
        // Travel the short way around.
        let delta = (yaw - self.yaw).rem_euclid(TAU);
        let yaw = if delta > PI { self.yaw + delta - TAU } else { self.yaw + delta };
        self.preset = Some(preset);
        if self.auto_ortho && !self.ortho {
            (self.ortho, self.borrowed_ortho) = (true, true);
        }
        if self.smooth_views {
            self.anim = Some((yaw, pitch));
        } else {
            (self.yaw, self.pitch, self.roll) = (yaw, pitch, 0.0);
            self.anim = None;
        }
    }

    /// Advances a view change. Returns true while still moving.
    pub fn tick(&mut self, dt: f32) -> bool {
        let Some((yaw, pitch)) = self.anim else {
            return false;
        };
        let k = 1.0 - (-dt * 18.0 * self.view_speed).exp();
        if self.roll == 0.0 {
            self.yaw += (yaw - self.yaw) * k;
            self.pitch += (pitch - self.pitch) * k;
        } else {
            // A leaning view goes straight there, where its angles one by one would swing around.
            let end = Quat::from_euler(EulerRot::YXZ, yaw, pitch, 0.0);
            self.set_rotation(self.free_rotation().slerp(end, k));
        }
        let left = self.free_rotation().angle_between(Quat::from_euler(EulerRot::YXZ, yaw, pitch, 0.0));
        if left < 0.001 {
            (self.yaw, self.pitch, self.roll) = (yaw, pitch, 0.0);
            self.anim = None;
            return false;
        }
        true
    }

    /// The view's name, when it's anything but the plain view people start in.
    pub fn label(&self) -> Option<&'static str> {
        match self.preset {
            Some(p) => Some(p.label()),
            None if self.ortho => Some("Orthographic"),
            None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trackball_orbit_goes_over_the_top() {
        let mut camera = OrbitCamera { trackball: true, smooth_views: false, ..Default::default() };
        camera.set_preset(ViewPreset::Front);
        let start = camera.rotation();
        // All the way around, in small steps, comes back to where it began.
        let steps = 400;
        for step in 1..=steps {
            camera.orbit(0.0, TAU / 0.008 / steps as f32);
            assert!(camera.rotation().is_normalized());
            if step == steps / 2 {
                assert!(camera.up().y < -0.99, "halfway it's upside down");
            }
        }
        assert!(camera.rotation().angle_between(start) < 1e-2);
        // The turntable stops overhead, and stands the view up again.
        camera.orbit(120.0, 300.0);
        camera.trackball = false;
        camera.orbit(0.0, 1.0);
        assert!(camera.right().y.abs() < 1e-5);
        camera.orbit(0.0, 10_000.0);
        assert_eq!(camera.pitch, -FRAC_PI_2);
    }

    #[test]
    fn a_side_view_is_orthographic_until_orbiting_away() {
        let mut camera = OrbitCamera::default();
        camera.set_preset(ViewPreset::Front);
        assert!(camera.ortho && camera.ortho_is_borrowed());
        camera.set_preset(ViewPreset::Top);
        // Pressing the middle button without moving isn't leaving.
        camera.orbit(0.0, 0.0);
        assert!(camera.ortho && camera.preset == Some(ViewPreset::Top));
        camera.orbit(5.0, 0.0);
        assert!(!camera.ortho && camera.preset.is_none());
        // Orthographic turned on by hand stays on.
        camera.set_ortho(true);
        camera.set_preset(ViewPreset::Left);
        camera.orbit(5.0, 0.0);
        assert!(camera.ortho);
        // Turned on by hand while looking from the side counts as well.
        camera.set_ortho(false);
        camera.set_preset(ViewPreset::Left);
        camera.set_ortho(true);
        camera.orbit(5.0, 0.0);
        assert!(camera.ortho);
        // And with the setting off, a side view leaves it alone.
        let mut camera = OrbitCamera { auto_ortho: false, ..Default::default() };
        camera.set_preset(ViewPreset::Front);
        assert!(!camera.ortho);
    }

    #[test]
    fn flying_looks_around_from_one_spot_and_goes_where_it_looks() {
        let mut camera = OrbitCamera { smooth_views: false, ..Default::default() };
        let eye = camera.eye();
        camera.fly(egui::vec2(200.0, -80.0), Vec3::ZERO);
        assert!(camera.eye().distance(eye) < 1e-3, "looking around doesn't move");
        let ahead = -camera.to_camera();
        camera.fly(egui::Vec2::ZERO, Vec3::NEG_Z * 10.0);
        assert!(camera.eye().distance(eye + ahead * 10.0) < 1e-3);
        camera.set_preset(ViewPreset::Front);
        camera.fly(egui::Vec2::ZERO, Vec3::X);
        assert!(!camera.ortho, "flying leaves an orthographic view");
        camera.set_ortho(true);
        camera.fly(egui::Vec2::ZERO, Vec3::X);
        assert!(!camera.ortho);
    }

    #[test]
    fn a_view_change_straightens_a_leaning_view() {
        let mut camera = OrbitCamera { trackball: true, ..Default::default() };
        camera.orbit(300.0, 500.0);
        camera.set_preset(ViewPreset::Right);
        for _ in 0..200 {
            camera.tick(1.0 / 60.0);
        }
        assert_eq!(camera.roll, 0.0);
        assert!(camera.to_camera().distance(Vec3::X) < 1e-3 && camera.up().distance(Vec3::Y) < 1e-3);
    }
}
