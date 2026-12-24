//! Lighting as an object in the Workspace. No interface code, and `accustomed.rs` works out
//! what the settings look like.
//!
//! Every setting is a control of its own that isn't drawn, so each gets its own keys, curve and
//! undo, the way a camera's effects do. They're all in one rig of their own, behind a first
//! control that stands for the object itself. The rig is only made once someone opens Lighting,
//! so a project that never does stays one an older Kaye can open.

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::accustomed::Lighting;
use crate::animation::Animation;
use crate::math::Xf;
use crate::scene::{BoneId, BoneKind, RigId, RigKind, Scene};

pub const NAME: &str = "Lighting";

/// One of Lighting's settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LightSetting {
    ClockTime,
    Latitude,
    Brightness,
    Exposure,
    Ambient,
    OutdoorAmbient,
    ColorShiftTop,
    ColorShiftBottom,
    EnvironmentDiffuse,
    EnvironmentSpecular,
    GlobalShadows,
    ShadowSoftness,
    Sky,
    Glow,
    AtmosphereDensity,
    AtmosphereColor,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Holds {
    Number { min: f32, max: f32, suffix: &'static str },
    Color,
    Switch,
}

impl LightSetting {
    pub const ALL: [LightSetting; 16] = [
        LightSetting::ClockTime,
        LightSetting::Latitude,
        LightSetting::Brightness,
        LightSetting::Exposure,
        LightSetting::Ambient,
        LightSetting::OutdoorAmbient,
        LightSetting::ColorShiftTop,
        LightSetting::ColorShiftBottom,
        LightSetting::EnvironmentDiffuse,
        LightSetting::EnvironmentSpecular,
        LightSetting::GlobalShadows,
        LightSetting::ShadowSoftness,
        LightSetting::Sky,
        LightSetting::Glow,
        LightSetting::AtmosphereDensity,
        LightSetting::AtmosphereColor,
    ];

    pub fn label(self) -> &'static str {
        match self {
            LightSetting::ClockTime => "Clock Time",
            LightSetting::Latitude => "Latitude",
            LightSetting::Brightness => "Brightness",
            LightSetting::Exposure => "Exposure",
            LightSetting::Ambient => "Ambient",
            LightSetting::OutdoorAmbient => "Outdoor Ambient",
            LightSetting::ColorShiftTop => "Color Shift Top",
            LightSetting::ColorShiftBottom => "Color Shift Bottom",
            LightSetting::EnvironmentDiffuse => "Environment Diffuse",
            LightSetting::EnvironmentSpecular => "Environment Specular",
            LightSetting::GlobalShadows => "Global Shadows",
            LightSetting::ShadowSoftness => "Shadow Softness",
            LightSetting::Sky => "Show Sky",
            LightSetting::Glow => "Bloom",
            LightSetting::AtmosphereDensity => "Atmosphere Density",
            LightSetting::AtmosphereColor => "Atmosphere Color",
        }
    }

    /// The part of Properties it's listed in.
    pub fn section(self) -> &'static str {
        match self {
            LightSetting::ClockTime | LightSetting::Latitude => "Time",
            LightSetting::GlobalShadows | LightSetting::ShadowSoftness => "Shadows",
            LightSetting::Sky | LightSetting::Glow | LightSetting::AtmosphereDensity | LightSetting::AtmosphereColor => "Sky",
            _ => "Light",
        }
    }

    pub fn holds(self) -> Holds {
        let number = |min, max, suffix| Holds::Number { min, max, suffix };
        match self {
            LightSetting::ClockTime => number(0.0, 24.0, ""),
            LightSetting::Latitude => number(-90.0, 90.0, "\u{b0}"),
            LightSetting::Brightness => number(0.0, 10.0, ""),
            LightSetting::Exposure => number(-5.0, 5.0, ""),
            LightSetting::EnvironmentDiffuse | LightSetting::EnvironmentSpecular | LightSetting::ShadowSoftness | LightSetting::AtmosphereDensity => number(0.0, 1.0, ""),
            LightSetting::GlobalShadows | LightSetting::Sky | LightSetting::Glow => Holds::Switch,
            LightSetting::Ambient | LightSetting::OutdoorAmbient | LightSetting::ColorShiftTop | LightSetting::ColorShiftBottom | LightSetting::AtmosphereColor => Holds::Color,
        }
    }

    /// How many numbers it is.
    pub fn width(self) -> usize {
        if self.holds() == Holds::Color { 3 } else { 1 }
    }

    /// The Roblox class and property it sets in a game, if there's one.
    pub fn property(self) -> Option<(&'static str, &'static str)> {
        let name = match self {
            LightSetting::ClockTime => "ClockTime",
            LightSetting::Latitude => "GeographicLatitude",
            LightSetting::Brightness => "Brightness",
            LightSetting::Exposure => "ExposureCompensation",
            LightSetting::Ambient => "Ambient",
            LightSetting::OutdoorAmbient => "OutdoorAmbient",
            LightSetting::ColorShiftTop => "ColorShift_Top",
            LightSetting::ColorShiftBottom => "ColorShift_Bottom",
            LightSetting::EnvironmentDiffuse => "EnvironmentDiffuseScale",
            LightSetting::EnvironmentSpecular => "EnvironmentSpecularScale",
            LightSetting::GlobalShadows => "GlobalShadows",
            LightSetting::ShadowSoftness => "ShadowSoftness",
            LightSetting::AtmosphereDensity => return Some(("Atmosphere", "Density")),
            LightSetting::AtmosphereColor => return Some(("Atmosphere", "Color")),
            LightSetting::Sky | LightSetting::Glow => return None,
        };
        Some((NAME, name))
    }

    /// What it is in these settings, as its control holds it: a color as three numbers from 0
    /// to 1, and a switch as 0 or 1.
    pub fn read(self, from: &Lighting) -> Vec3 {
        let number = |v: f32| Vec3::X * v;
        let color = |c: [u8; 3]| Vec3::from(c.map(f32::from)) / 255.0;
        let switch = |on: bool| if on { Vec3::X } else { Vec3::ZERO };
        match self {
            LightSetting::ClockTime => number(from.clock_time),
            LightSetting::Latitude => number(from.latitude),
            LightSetting::Brightness => number(from.brightness),
            LightSetting::Exposure => number(from.exposure),
            LightSetting::Ambient => color(from.ambient),
            LightSetting::OutdoorAmbient => color(from.outdoor_ambient),
            LightSetting::ColorShiftTop => color(from.color_shift_top),
            LightSetting::ColorShiftBottom => color(from.color_shift_bottom),
            LightSetting::EnvironmentDiffuse => number(from.environment_diffuse),
            LightSetting::EnvironmentSpecular => number(from.environment_specular),
            LightSetting::GlobalShadows => switch(from.global_shadows),
            LightSetting::ShadowSoftness => number(from.shadow_softness),
            LightSetting::Sky => switch(from.sky),
            LightSetting::Glow => switch(from.glow),
            LightSetting::AtmosphereDensity => number(from.atmosphere_density),
            LightSetting::AtmosphereColor => color(from.atmosphere_color),
        }
    }

    pub fn write(self, into: &mut Lighting, numbers: Vec3) {
        let numbers = self.within(numbers);
        let color = numbers.to_array().map(|v| (v * 255.0).round() as u8);
        let (number, on) = (numbers.x, numbers.x > 0.5);
        match self {
            LightSetting::ClockTime => into.clock_time = number,
            LightSetting::Latitude => into.latitude = number,
            LightSetting::Brightness => into.brightness = number,
            LightSetting::Exposure => into.exposure = number,
            LightSetting::Ambient => into.ambient = color,
            LightSetting::OutdoorAmbient => into.outdoor_ambient = color,
            LightSetting::ColorShiftTop => into.color_shift_top = color,
            LightSetting::ColorShiftBottom => into.color_shift_bottom = color,
            LightSetting::EnvironmentDiffuse => into.environment_diffuse = number,
            LightSetting::EnvironmentSpecular => into.environment_specular = number,
            LightSetting::GlobalShadows => into.global_shadows = on,
            LightSetting::ShadowSoftness => into.shadow_softness = number,
            LightSetting::Sky => into.sky = on,
            LightSetting::Glow => into.glow = on,
            LightSetting::AtmosphereDensity => into.atmosphere_density = number,
            LightSetting::AtmosphereColor => into.atmosphere_color = color,
        }
    }

    /// Kept to what Roblox takes, since a curve can swing past its keys.
    pub fn within(self, numbers: Vec3) -> Vec3 {
        match self.holds() {
            Holds::Number { min, max, .. } => Vec3::X * numbers.x.clamp(min, max),
            Holds::Color => numbers.clamp(Vec3::ZERO, Vec3::ONE),
            Holds::Switch => Vec3::X * numbers.x.clamp(0.0, 1.0).round(),
        }
    }
}

pub fn rig_of(scene: &Scene) -> Option<RigId> {
    scene.rigs.iter().position(|r| r.kind == RigKind::Lighting && !r.removed)
}

/// The control that stands for Lighting itself, once it's been opened.
pub fn object(scene: &Scene) -> Option<BoneId> {
    scene.rigs[rig_of(scene)?].bones.first().copied()
}

/// Every setting's control, in the order of `LightSetting::ALL`.
pub fn controls(scene: &Scene) -> Vec<(BoneId, LightSetting)> {
    let bones = rig_of(scene).map_or(&[][..], |rig| &scene.rigs[rig].bones);
    bones.iter().filter_map(|b| if let BoneKind::LightSetting(setting) = scene.bones[*b].kind { Some((*b, setting)) } else { None }).collect()
}

pub fn find(scene: &Scene, setting: LightSetting) -> Option<BoneId> {
    controls(scene).into_iter().find(|(_, s)| *s == setting).map(|(b, _)| b)
}

/// Puts Lighting in the scene, as a new Baseplate has it, or does nothing when it's there.
pub fn add(scene: &mut Scene) -> BoneId {
    if let Some(there) = object(scene) {
        return there;
    }
    let rig = scene.add_single(NAME.to_string(), RigKind::Lighting);
    let head = scene.add_control(NAME.to_string(), BoneKind::Lighting, rig, Xf::IDENTITY, 0.0);
    let start = Lighting::default();
    for setting in LightSetting::ALL {
        let control = scene.add_control(setting.label().to_string(), BoneKind::LightSetting(setting), rig, Xf::IDENTITY, 0.0);
        scene.bones[control].pose.pos = setting.read(&start);
    }
    scene.evaluate();
    head
}

/// The settings on the frame that's showing.
pub fn of(scene: &Scene) -> Lighting {
    let mut out = Lighting::default();
    for (control, setting) in controls(scene) {
        setting.write(&mut out, scene.bones[control].pose.pos);
    }
    out
}

/// Sets everything at once. A setting with keys has to give them up, or they'd put it back.
pub fn replace(scene: &mut Scene, animation: &mut Animation, with: &Lighting) {
    add(scene);
    for (control, setting) in controls(scene) {
        animation.forget_bone(control);
        scene.bones[control].pose.pos = setting.read(with);
    }
    scene.evaluate();
}
