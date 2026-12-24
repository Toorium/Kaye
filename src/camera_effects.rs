//! What Roblox can do to a camera's picture: Blur, Depth of Field, Color Correction, Bloom, Sun
//! Rays and Color Grading. No interface code, and `shader.wgsl` does the drawing.
//!
//! Each one is a control that sits on its camera and isn't drawn. Its settings are the numbers a
//! control has already, its position and its value, so they get keys, curves, undo, copying and
//! saving the way a bone does.

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::animation::VALUE_CHANNEL;
use crate::math::Xf;
use crate::movers;
use crate::scene::{Bone, BoneId, BoneKind, BoneLink, Scene};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CameraEffect {
    Blur,
    DepthOfField,
    ColorCorrection,
    /// Color Correction's TintColor. It's three more numbers than one control has.
    Tint,
    Bloom,
    SunRays,
    ColorGrading,
}

/// One setting of an effect.
#[derive(Clone, Copy, Debug)]
pub struct Setting {
    /// Which of a control's numbers holds it.
    pub channel: usize,
    pub name: &'static str,
    /// What Roblox calls it.
    pub property: &'static str,
    pub min: f32,
    pub max: f32,
    /// What it starts as. These are a little stronger than Roblox's own where those show nothing.
    pub start: f32,
}

const fn setting(channel: usize, name: &'static str, property: &'static str, min: f32, max: f32, start: f32) -> Setting {
    Setting { channel, name, property, min, max, start }
}

const BLUR: [Setting; 1] = [setting(0, "Size", "Size", 0.0, 56.0, 12.0)];
const DEPTH_OF_FIELD: [Setting; 4] = [
    setting(0, "Focus Distance", "FocusDistance", 0.0, 200.0, 10.0),
    setting(1, "In Focus", "InFocusRadius", 0.0, 50.0, 5.0),
    setting(2, "Far Blur", "FarIntensity", 0.0, 1.0, 0.75),
    setting(VALUE_CHANNEL, "Near Blur", "NearIntensity", 0.0, 1.0, 0.75),
];
const COLOR_CORRECTION: [Setting; 3] = [
    setting(0, "Brightness", "Brightness", -1.0, 1.0, 0.0),
    setting(1, "Contrast", "Contrast", -1.0, 1.0, 0.0),
    setting(2, "Saturation", "Saturation", -1.0, 1.0, 0.0),
];
const TINT: [Setting; 3] = [setting(0, "Red", "R", 0.0, 1.0, 1.0), setting(1, "Green", "G", 0.0, 1.0, 1.0), setting(2, "Blue", "B", 0.0, 1.0, 1.0)];
const BLOOM: [Setting; 3] = [
    setting(0, "Intensity", "Intensity", 0.0, 1.0, 1.0),
    setting(1, "Size", "Size", 0.0, 56.0, 24.0),
    setting(2, "Threshold", "Threshold", 0.0, 4.0, 1.0),
];
const SUN_RAYS: [Setting; 2] = [setting(0, "Intensity", "Intensity", 0.0, 1.0, 0.25), setting(1, "Spread", "Spread", 0.0, 1.0, 1.0)];
const COLOR_GRADING: [Setting; 1] = [setting(0, "Retro", "TonemapperPreset", 0.0, 1.0, 1.0)];

impl CameraEffect {
    /// The ones to pick from. A Tint comes with its Color Correction.
    pub const ALL: [CameraEffect; 6] =
        [CameraEffect::Blur, CameraEffect::DepthOfField, CameraEffect::ColorCorrection, CameraEffect::Bloom, CameraEffect::SunRays, CameraEffect::ColorGrading];

    pub fn label(self) -> &'static str {
        match self {
            CameraEffect::Blur => "Blur",
            CameraEffect::DepthOfField => "Depth of Field",
            CameraEffect::ColorCorrection => "Color Correction",
            CameraEffect::Tint => "Tint",
            CameraEffect::Bloom => "Bloom",
            CameraEffect::SunRays => "Sun Rays",
            CameraEffect::ColorGrading => "Color Grading",
        }
    }

    /// The Roblox class it's exported as.
    pub fn class(self) -> &'static str {
        match self {
            CameraEffect::Blur => "BlurEffect",
            CameraEffect::DepthOfField => "DepthOfFieldEffect",
            CameraEffect::ColorCorrection | CameraEffect::Tint => "ColorCorrectionEffect",
            CameraEffect::Bloom => "BloomEffect",
            CameraEffect::SunRays => "SunRaysEffect",
            CameraEffect::ColorGrading => "ColorGradingEffect",
        }
    }

    pub fn settings(self) -> &'static [Setting] {
        match self {
            CameraEffect::Blur => &BLUR,
            CameraEffect::DepthOfField => &DEPTH_OF_FIELD,
            CameraEffect::ColorCorrection => &COLOR_CORRECTION,
            CameraEffect::Tint => &TINT,
            CameraEffect::Bloom => &BLOOM,
            CameraEffect::SunRays => &SUN_RAYS,
            CameraEffect::ColorGrading => &COLOR_GRADING,
        }
    }

    /// One frame with this between two that differ is a jump, and not a blend.
    pub fn is_switch(self) -> bool {
        self == CameraEffect::ColorGrading
    }
}

/// One of a control's numbers.
pub fn number(bone: &Bone, channel: usize) -> f32 {
    if channel == VALUE_CHANNEL { bone.value } else { bone.pose.pos[channel.min(2)] }
}

pub fn set_number(bone: &mut Bone, channel: usize, to: f32) {
    if channel == VALUE_CHANNEL {
        bone.value = to;
    } else {
        bone.pose.pos[channel.min(2)] = to;
    }
}

pub fn camera_of(scene: &Scene, effect: BoneId) -> Option<BoneId> {
    scene.rigs[scene.bones[effect].rig].bones.iter().copied().find(|b| scene.bones[*b].kind == BoneKind::Camera)
}

/// A camera's effects, in the order they were added.
pub fn effects_of(scene: &Scene, camera: BoneId) -> impl Iterator<Item = (BoneId, CameraEffect)> + '_ {
    scene.rigs[scene.bones[camera].rig].bones.iter().filter_map(|b| match scene.bones[*b] {
        Bone { kind: BoneKind::Effect(effect), removed: false, .. } => Some((*b, effect)),
        _ => None,
    })
}

pub fn find(scene: &Scene, camera: BoneId, effect: CameraEffect) -> Option<BoneId> {
    effects_of(scene, camera).find(|(_, e)| *e == effect).map(|(b, _)| b)
}

/// Puts an effect on a camera, or does nothing when it has it. Returns its control.
pub fn add(scene: &mut Scene, camera: BoneId, effect: CameraEffect) -> BoneId {
    if let Some(there) = find(scene, camera, effect) {
        return there;
    }
    let id = scene.add_control(effect.label().to_string(), BoneKind::Effect(effect), scene.bones[camera].rig, Xf::IDENTITY, 0.0);
    scene.bones[id].link = BoneLink::Free { rest: Xf::IDENTITY, follow: Some(camera) };
    for setting in effect.settings() {
        set_number(&mut scene.bones[id], setting.channel, setting.start);
    }
    if effect == CameraEffect::ColorCorrection {
        add(scene, camera, CameraEffect::Tint);
    }
    scene.evaluate();
    id
}

/// Takes an effect off, and says which controls went, so their keys can go too.
pub fn remove(scene: &mut Scene, effect: BoneId) -> Vec<BoneId> {
    let mut gone = vec![effect];
    if let Some(camera) = camera_of(scene, effect).filter(|_| scene.bones[effect].kind == BoneKind::Effect(CameraEffect::ColorCorrection)) {
        gone.extend(find(scene, camera, CameraEffect::Tint));
    }
    for bone in &gone {
        scene.bones[*bone].removed = true;
    }
    scene.evaluate();
    gone
}

/// Everything a camera's effects come to right now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub blur: f32,
    /// How far away is sharp, how far either side of that stays so, and how blurred nearer and
    /// further than that gets.
    pub focus: Option<[f32; 4]>,
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub tint: Vec3,
    /// Intensity, size and threshold.
    pub bloom: Option<Vec3>,
    /// Intensity and spread.
    pub rays: Option<[f32; 2]>,
    pub retro: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self { blur: 0.0, focus: None, brightness: 0.0, contrast: 0.0, saturation: 0.0, tint: Vec3::ONE, bloom: None, rays: None, retro: false }
    }
}

impl Look {
    /// Whether it leaves the picture as it is.
    pub fn is_plain(&self) -> bool {
        *self == Look::default()
    }
}

/// An effect's numbers as they show, in the order of its settings: within what Roblox takes,
/// and with a Focus On acting.
pub fn shown(scene: &Scene, control: BoneId, effect: CameraEffect) -> Vec<f32> {
    let bone = &scene.bones[control];
    let mut numbers: Vec<f32> = effect.settings().iter().map(|s| number(bone, s.channel).clamp(s.min, s.max)).collect();
    if effect == CameraEffect::DepthOfField {
        if let Some((far, amount)) = camera_of(scene, control).and_then(|camera| movers::focus(scene, camera)) {
            numbers[0] = (numbers[0] + (far - numbers[0]) * amount).clamp(0.0, 500.0);
        }
    }
    if effect.is_switch() {
        numbers[0] = numbers[0].round();
    }
    numbers
}

pub fn look(scene: &Scene, camera: BoneId) -> Look {
    let mut out = Look::default();
    for (control, effect) in effects_of(scene, camera) {
        let n = shown(scene, control, effect);
        match effect {
            CameraEffect::Blur => out.blur = n[0],
            CameraEffect::DepthOfField => out.focus = Some([n[0], n[1], n[3], n[2]]),
            CameraEffect::ColorCorrection => (out.brightness, out.contrast, out.saturation) = (n[0], n[1], n[2]),
            CameraEffect::Tint => out.tint = Vec3::new(n[0], n[1], n[2]),
            CameraEffect::Bloom => out.bloom = Some(Vec3::new(n[0], n[1], n[2])),
            CameraEffect::SunRays => out.rays = Some([n[0], n[1]]),
            CameraEffect::ColorGrading => out.retro = n[0] > 0.5,
        }
    }
    out
}
