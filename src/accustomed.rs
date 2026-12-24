//! Accustomed, the shading that looks as a rig does in Roblox: its Lighting settings, where its
//! sun is, and the lights inside parts. No interface code, and `shader.wgsl` does the drawing.
//!
//! Roblox doesn't publish how it shades, so the numbers here and in the shader come from
//! measuring what Studio draws: balls of known colors, with one part of the light on at a time.

use std::f32::consts::{PI, TAU};

use glam::{Quat, Vec3};
use rbx_dom_weak::types::Variant;
use rbx_dom_weak::{Instance, WeakDom};
use serde::{Deserialize, Serialize};

use crate::import::{bool_prop, enum_prop, float_prop};
use crate::math::Xf;
use crate::scene::Face;

/// What Roblox's Lighting service holds, by the same names. Starts as a new Baseplate has it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lighting {
    pub clock_time: f32,
    pub latitude: f32,
    pub brightness: f32,
    pub exposure: f32,
    pub ambient: [u8; 3],
    pub outdoor_ambient: [u8; 3],
    pub color_shift_top: [u8; 3],
    pub color_shift_bottom: [u8; 3],
    pub environment_diffuse: f32,
    pub environment_specular: f32,
    pub global_shadows: bool,
    pub shadow_softness: f32,
    pub atmosphere_density: f32,
    pub atmosphere_color: [u8; 3],
    pub sky: bool,
    /// Neon glows, as Bloom has it.
    pub glow: bool,
}

impl Default for Lighting {
    fn default() -> Self {
        Self {
            clock_time: 14.5,
            latitude: 0.0,
            brightness: 3.0,
            exposure: 0.0,
            ambient: [70, 70, 70],
            outdoor_ambient: [70, 70, 70],
            color_shift_top: [0, 0, 0],
            color_shift_bottom: [0, 0, 0],
            environment_diffuse: 1.0,
            environment_specular: 1.0,
            global_shadows: true,
            shadow_softness: 0.2,
            atmosphere_density: 0.3,
            atmosphere_color: [199, 199, 199],
            sky: true,
            glow: true,
        }
    }
}

/// How much light one Brightness is, from the sun on something white that faces it.
pub const SUNLIGHT: f32 = 1.0 / 3.0;
/// How much of Ambient a surface shows.
pub const AMBIENT: f32 = 0.7;
/// How far under the horizon the sun is when the moon starts to light things instead.
const MOON_TAKES_OVER: f32 = -0.25;

/// How high above the horizon each color of `Daylight::sky` is, from -1 straight down to 1
/// straight up. The shader has the same ones.
const SKY_HEIGHTS: [f32; SKY_COLORS] = [-0.342, -0.174, -0.052, 0.0, 0.052, 0.174, 0.342, 0.574, 0.819];
pub const SKY_COLORS: usize = 9;

/// The light there is when the sun is at one height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Daylight {
    /// The sun or the moon's own, next to the midday sun.
    pub light: Vec3,
    /// What the sky puts on something white that faces down, sideways and up.
    pub around: [Vec3; 3],
    /// The sky's colors from the ground up.
    pub sky: [Vec3; SKY_COLORS],
}

struct Moment {
    height: f32,
    light: [f32; 3],
    around: [[f32; 3]; 3],
    sky: [[f32; 3]; SKY_COLORS],
}

/// Roblox's default sky, measured in Studio with a white ball from midnight to midday. Past
/// the last one the day no longer changes.
const MOMENTS: [Moment; 7] = [
    Moment {
        height: -0.917,
        light: [0.195, 0.195, 0.195],
        around: [[0.0041, 0.005, 0.0057], [0.0057, 0.0078, 0.0103], [0.0041, 0.0071, 0.0137]],
        sky: [
            [0.0043, 0.0043, 0.0043],
            [0.0066, 0.0066, 0.0066],
            [0.0059, 0.0066, 0.0073],
            [0.0043, 0.0059, 0.0073],
            [0.0043, 0.0059, 0.0073],
            [0.0034, 0.0059, 0.0086],
            [0.0024, 0.0051, 0.0098],
            [0.0013, 0.0043, 0.0111],
            [0.0, 0.0034, 0.0098],
        ],
    },
    Moment {
        height: -0.459,
        light: [0.079, 0.079, 0.081],
        around: [[0.0118, 0.0075, 0.0155], [0.0092, 0.0082, 0.0193], [0.0052, 0.0055, 0.0112]],
        sky: [
            [0.0238, 0.0118, 0.0246],
            [0.0425, 0.0206, 0.0445],
            [0.035, 0.0206, 0.0486],
            [0.0271, 0.0183, 0.0486],
            [0.0206, 0.0168, 0.0465],
            [0.0118, 0.0125, 0.0416],
            [0.0059, 0.0086, 0.0323],
            [0.0013, 0.0043, 0.0183],
            [0.0, 0.0024, 0.0092],
        ],
    },
    Moment {
        height: -0.143,
        light: [0.05, 0.05, 0.05],
        around: [[0.0118, 0.0075, 0.0147], [0.0092, 0.0075, 0.0177], [0.0044, 0.0047, 0.0098]],
        sky: [
            [0.0238, 0.0118, 0.0246],
            [0.0425, 0.0206, 0.0445],
            [0.035, 0.0206, 0.0486],
            [0.0271, 0.0183, 0.0486],
            [0.0206, 0.016, 0.0455],
            [0.0111, 0.0125, 0.0397],
            [0.0059, 0.0079, 0.0305],
            [0.0013, 0.0034, 0.016],
            [0.0, 0.0013, 0.0073],
        ],
    },
    Moment {
        height: -0.048,
        light: [0.05, 0.027, 0.027],
        around: [[0.0159, 0.0099, 0.0115], [0.0152, 0.0112, 0.015], [0.0077, 0.008, 0.0095]],
        sky: [
            [0.0305, 0.016, 0.0183],
            [0.0549, 0.0288, 0.0332],
            [0.0455, 0.0288, 0.0368],
            [0.0341, 0.0262, 0.0368],
            [0.0262, 0.0229, 0.035],
            [0.016, 0.0175, 0.0314],
            [0.0086, 0.0118, 0.0246],
            [0.0034, 0.0059, 0.0146],
            [0.0013, 0.0034, 0.0079],
        ],
    },
    Moment {
        height: 0.000,
        light: [0.058, 0.021, 0.021],
        around: [[0.0259, 0.0159, 0.0086], [0.032, 0.0213, 0.0119], [0.0171, 0.0152, 0.0106]],
        sky: [
            [0.0416, 0.0246, 0.0118],
            [0.0773, 0.0445, 0.0198],
            [0.0639, 0.0445, 0.0221],
            [0.0475, 0.0406, 0.0214],
            [0.0378, 0.0368, 0.0214],
            [0.0238, 0.0296, 0.0206],
            [0.0132, 0.0198, 0.0183],
            [0.0059, 0.0111, 0.0132],
            [0.0034, 0.0073, 0.0086],
        ],
    },
    Moment {
        height: 0.072,
        light: [0.265, 0.27, 0.235],
        around: [[0.0848, 0.0911, 0.1], [0.0964, 0.1218, 0.1653], [0.0472, 0.0839, 0.1677]],
        sky: [
            [0.1588, 0.1462, 0.129],
            [0.3009, 0.2789, 0.2444],
            [0.2444, 0.2789, 0.2707],
            [0.1797, 0.2516, 0.2667],
            [0.1383, 0.2244, 0.2667],
            [0.0838, 0.1772, 0.2667],
            [0.0416, 0.1151, 0.2552],
            [0.0125, 0.056, 0.2006],
            [0.0066, 0.0332, 0.1254],
        ],
    },
    Moment {
        height: 0.167,
        light: [1.0, 1.0, 1.0],
        around: [[0.1465, 0.1793, 0.2324], [0.1621, 0.2447, 0.3861], [0.0758, 0.1667, 0.3989]],
        sky: [
            [0.2875, 0.2964, 0.2919],
            [0.5279, 0.5486, 0.5381],
            [0.428, 0.5486, 0.595],
            [0.3222, 0.4904, 0.5827],
            [0.2516, 0.4422, 0.5827],
            [0.1442, 0.356, 0.595],
            [0.0686, 0.2308, 0.571],
            [0.0198, 0.1102, 0.4652],
            [0.0092, 0.0639, 0.305],
        ],
    },
];

/// How far the earth leans, which Roblox's sun goes by.
const EARTH_TILT: f32 = 23.5;

impl Lighting {
    /// The way to the sun, whether or not it's up. Roblox's sun came from the G3D engine, which
    /// works it out from the hour, then leans it for the latitude and the time of year.
    pub fn sun(&self) -> Vec3 {
        let hour = self.clock_time.rem_euclid(24.0) / 24.0 * TAU;
        let flat = Vec3::new(hour.sin(), -hour.cos(), 0.0);
        let lean = (EARTH_TILT - self.latitude).to_radians();
        let axis = Vec3::Z.cross(flat).normalize_or(Vec3::Y);
        (Quat::from_axis_angle(axis, lean) * flat).normalize()
    }

    /// The way to whichever of the sun and moon lights things, and its light, before exposure.
    pub fn main_light(&self) -> (Vec3, Vec3) {
        let sun = self.sun();
        // The moon crosses the same side of the sky as the sun. The sun's last light still comes from the horizon when it's a little under it.
        let way = if sun.y < MOON_TAKES_OVER { Vec3::new(-sun.x, -sun.y, sun.z) } else { sun.with_y(sun.y.max(0.0)).normalize() };
        (way, (self.moment().light + self.shift(self.color_shift_top)) * self.brightness * SUNLIGHT)
    }

    fn shift(&self, color: [u8; 3]) -> Vec3 {
        crate::render::linear_rgb(color)
    }

    /// The light from the sky with the sun where it is now, tinted by the Atmosphere.
    pub fn daylight(&self) -> Daylight {
        let mut now = self.moment();
        let usual = Lighting::default();
        let tint = crate::render::linear_rgb(self.atmosphere_color) / crate::render::linear_rgb(usual.atmosphere_color);
        let thick = (self.atmosphere_density / usual.atmosphere_density).min(1.0);
        for (color, height) in now.sky.iter_mut().zip(SKY_HEIGHTS) {
            *color *= Vec3::ONE.lerp(tint, thick * (-4.0 * height.abs()).exp());
        }
        now
    }

    /// How far a shadow's edge fades each way, in studs. How high up what casts it is makes no
    /// difference, and neither does LightingStyle.
    pub fn shadow_edge(&self) -> f32 {
        0.15 + 0.6 * self.shadow_softness
    }

    fn moment(&self) -> Daylight {
        let height = self.sun().y;
        let after = MOMENTS.iter().position(|m| m.height > height).unwrap_or(MOMENTS.len() - 1).max(1);
        let (a, b) = (&MOMENTS[after - 1], &MOMENTS[after]);
        let t = ((height - a.height) / (b.height - a.height)).clamp(0.0, 1.0);
        let mix = |a: [f32; 3], b: [f32; 3]| Vec3::from(a).lerp(Vec3::from(b), t);
        Daylight {
            light: mix(a.light, b.light),
            around: std::array::from_fn(|i| mix(a.around[i], b.around[i])),
            sky: std::array::from_fn(|i| mix(a.sky[i], b.sky[i])),
        }
    }

    /// Reads the Lighting service out of a place file, or `None` if it has none.
    pub fn from_place(dom: &WeakDom) -> Option<Lighting> {
        let service = dom.descendants().find(|i| i.class == "Lighting")?;
        let color = |inst: &Instance, name: &str| match inst.properties.get(&ustr::ustr(name))? {
            Variant::Color3(c) => Some([c.r, c.g, c.b].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)),
            Variant::Color3uint8(c) => Some([c.r, c.g, c.b]),
            _ => None,
        };
        let number = |name: &str, or: f32| float_prop(service, name).filter(|v| v.is_finite()).unwrap_or(or);
        // What a file leaves out is what the service itself starts with, not a new Baseplate.
        let mut light = Lighting {
            clock_time: number("ClockTime", hours(service).unwrap_or(14.0)).rem_euclid(24.0),
            latitude: number("GeographicLatitude", 41.733),
            brightness: number("Brightness", 1.0).clamp(0.0, 10.0),
            exposure: number("ExposureCompensation", 0.0).clamp(-5.0, 5.0),
            ambient: color(service, "Ambient").unwrap_or([0; 3]),
            outdoor_ambient: color(service, "OutdoorAmbient").unwrap_or([128; 3]),
            color_shift_top: color(service, "ColorShift_Top").unwrap_or([0; 3]),
            color_shift_bottom: color(service, "ColorShift_Bottom").unwrap_or([0; 3]),
            environment_diffuse: number("EnvironmentDiffuseScale", 0.0).clamp(0.0, 1.0),
            environment_specular: number("EnvironmentSpecularScale", 0.0).clamp(0.0, 1.0),
            global_shadows: bool_prop(service, "GlobalShadows").unwrap_or(true),
            shadow_softness: number("ShadowSoftness", 0.2).clamp(0.0, 1.0),
            atmosphere_density: 0.0,
            glow: false,
            ..Default::default()
        };
        for child in service.children().iter().filter_map(|c| dom.get_by_ref(*c)) {
            match child.class.as_str() {
                "Atmosphere" => {
                    light.atmosphere_density = float_prop(child, "Density").unwrap_or(0.395).clamp(0.0, 1.0);
                    light.atmosphere_color = color(child, "Color").unwrap_or([199, 170, 107]);
                }
                "BloomEffect" => light.glow = bool_prop(child, "Enabled").unwrap_or(true),
                _ => {}
            }
        }
        Some(light)
    }
}

/// The hour in a `TimeOfDay`, which files keep in place of `ClockTime`.
fn hours(service: &Instance) -> Option<f32> {
    let Variant::String(text) = service.properties.get(&ustr::ustr("TimeOfDay"))? else {
        return None;
    };
    let mut parts = text.split(':').map(|p| p.trim().parse::<f32>().ok());
    let hour = parts.next()??;
    let (minute, second) = (parts.next().flatten().unwrap_or(0.0), parts.next().flatten().unwrap_or(0.0));
    Some(hour + minute / 60.0 + second / 3600.0)
}

/// Which way a light in a part shines.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Beam {
    /// A PointLight, every way.
    Point,
    /// A SpotLight, from the middle of the part.
    Spot(Face),
    /// A SurfaceLight, from all over one face.
    Surface(Face),
}

/// A PointLight, SpotLight or SurfaceLight in a part.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Light {
    pub beam: Beam,
    pub color: [f32; 3],
    pub brightness: f32,
    pub range: f32,
    /// How wide it opens, in degrees.
    pub angle: f32,
    /// Where in its part it is, when it's in an Attachment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Xf>,
}

/// A light as it stands in the world, ready to draw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub pos: Vec3,
    pub range: f32,
    /// Linear, with the brightness in it.
    pub color: Vec3,
    pub dir: Vec3,
    /// The cosine of half its angle, or -1 to shine every way.
    pub cone: f32,
    /// How far the face it shines from reaches from its middle.
    pub spread: f32,
}

impl Light {
    /// The lights straight inside a part, or in its Attachments, that are switched on.
    pub fn of_part(dom: &WeakDom, part: &Instance) -> Vec<Light> {
        let mut found = Vec::new();
        for child in part.children().iter().filter_map(|c| dom.get_by_ref(*c)) {
            if child.class == "Attachment" {
                let at = crate::import::cframe_prop(child, "CFrame").unwrap_or(Xf::IDENTITY);
                let inside = child.children().iter().filter_map(|c| dom.get_by_ref(*c));
                found.extend(inside.filter_map(Light::read).map(|light| Light { at: Some(at), ..light }));
            } else {
                found.extend(Light::read(child));
            }
        }
        found
    }

    fn read(inst: &Instance) -> Option<Light> {
        let face = || Face::from_roblox(enum_prop(inst, "Face").unwrap_or(5));
        let beam = match inst.class.as_str() {
            "PointLight" => Beam::Point,
            "SpotLight" => Beam::Spot(face()),
            "SurfaceLight" => Beam::Surface(face()),
            _ => return None,
        };
        if bool_prop(inst, "Enabled") == Some(false) {
            return None;
        }
        let number = |name: &str, or: f32| float_prop(inst, name).filter(|v| v.is_finite()).unwrap_or(or);
        let color = match inst.properties.get(&ustr::ustr("Color")) {
            Some(Variant::Color3(c)) => [c.r, c.g, c.b],
            Some(Variant::Color3uint8(c)) => [c.r, c.g, c.b].map(|v| v as f32 / 255.0),
            _ => [1.0; 3],
        };
        let range = number("Range", if beam == Beam::Point { 8.0 } else { 16.0 }).clamp(0.0, 60.0);
        Some(Light { beam, color, brightness: number("Brightness", 1.0).max(0.0), range, angle: number("Angle", 90.0).clamp(0.0, 180.0), at: None })
    }

    pub fn placed(&self, world: Xf, size: Vec3) -> Placed {
        let world = world * self.at.unwrap_or(Xf::IDENTITY);
        let (pos, dir, spread) = match self.beam {
            Beam::Point => (Vec3::ZERO, Vec3::Y, 0.0),
            Beam::Spot(face) => (Vec3::ZERO, face.axes().0, 0.0),
            Beam::Surface(face) => {
                let (out, right, down) = face.axes();
                (out * size.dot(out.abs()) * 0.5, out, size.dot(right.abs()).max(size.dot(down.abs())) * 0.5)
            }
        };
        let cone = if self.beam == Beam::Point { -1.0 } else { (self.angle.to_radians() * 0.5).min(PI * 0.5).cos() };
        let color = crate::render::linear_color(self.color, 1.0).truncate() * self.brightness;
        Placed { pos: world.point(pos), range: self.range, color, dir: world.rot * dir, cone, spread }
    }
}

/// The most lights drawn at once, since the shader has to look at every one.
pub const MOST_LIGHTS: usize = 16;

/// The ones that matter most near a point, when there are more than can be drawn.
pub fn nearest(mut lights: Vec<Placed>, near: Vec3) -> Vec<Placed> {
    if lights.len() > MOST_LIGHTS {
        let away = |l: &Placed| l.pos.distance(near) - l.range;
        lights.sort_by(|a, b| away(a).total_cmp(&away(b)));
        lights.truncate(MOST_LIGHTS);
    }
    lights
}
