//! Settings of things in the scene that can have keys: how see-through a part or a rig is, and
//! everything a light or an effect has. No interface code.
//!
//! Each is a control of its own that isn't drawn, as Lighting's settings are, with its numbers
//! in its position. That gives every one its own keys, curve and undo. One belonging to a part
//! names it in `Bone::on`, and one belonging to an object follows that object's bone.

use glam::Vec3;
use rbx_dom_weak::Instance;
use rbx_types::{Color3, NumberRange, Variant, Vector2, Vector3};
use serde::{Deserialize, Serialize};
use ustr::ustr;

use crate::math::Xf;
use crate::scene::{BoneId, BoneKind, BoneLink, PartId, RigId, Scene};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Prop {
    Transparency,
    // Lights and effects.
    Enabled,
    Brightness,
    Color,
    // Lights.
    Range,
    Angle,
    Shadows,
    // Effects.
    LightEmission,
    LightInfluence,
    ZOffset,
    TextureLength,
    TextureSpeed,
    TimeScale,
    // Particle emitters.
    /// How many particles come out at once, on the very frame its key is on.
    Emit,
    Rate,
    Lifetime,
    Speed,
    SpreadAngle,
    Acceleration,
    Drag,
    Rotation,
    RotSpeed,
    VelocityInheritance,
    // Beams.
    Width0,
    Width1,
    CurveSize0,
    CurveSize1,
    // Trails, where Lifetime is a single number.
    TrailLifetime,
    MinLength,
    MaxLength,
}

/// What a setting's numbers are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Holds {
    /// One number. Without a top it's typed or dragged, as a slider needs one.
    Number { min: f32, max: f32, suffix: &'static str },
    /// The least and the most of a Roblox NumberRange, or the two of a Vector2.
    Pair { min: f32, max: f32, suffix: &'static str },
    Vector,
    Color,
    Switch,
    /// A whole number of things.
    Count,
}

const NO_END: f32 = f32::INFINITY;

impl Prop {
    pub fn label(self) -> &'static str {
        match self {
            Prop::Transparency => "Transparency",
            Prop::Enabled => "Enabled",
            Prop::Brightness => "Brightness",
            Prop::Color => "Color",
            Prop::Range => "Range",
            Prop::Angle => "Angle",
            Prop::Shadows => "Shadows",
            Prop::LightEmission => "Light Emission",
            Prop::LightInfluence => "Light Influence",
            Prop::ZOffset => "Z Offset",
            Prop::TextureLength => "Texture Length",
            Prop::TextureSpeed => "Texture Speed",
            Prop::TimeScale => "Time Scale",
            Prop::Emit => "Burst",
            Prop::Rate => "Rate",
            Prop::Lifetime | Prop::TrailLifetime => "Lifetime",
            Prop::Speed => "Speed",
            Prop::SpreadAngle => "Spread Angle",
            Prop::Acceleration => "Acceleration",
            Prop::Drag => "Drag",
            Prop::Rotation => "Rotation",
            Prop::RotSpeed => "Rotation Speed",
            Prop::VelocityInheritance => "Inherit Velocity",
            Prop::Width0 => "Width 0",
            Prop::Width1 => "Width 1",
            Prop::CurveSize0 => "Curve Size 0",
            Prop::CurveSize1 => "Curve Size 1",
            Prop::MinLength => "Min Length",
            Prop::MaxLength => "Max Length",
        }
    }

    /// What Roblox calls it.
    pub fn roblox(self) -> &'static str {
        match self {
            Prop::LightEmission => "LightEmission",
            Prop::LightInfluence => "LightInfluence",
            Prop::ZOffset => "ZOffset",
            Prop::TextureLength => "TextureLength",
            Prop::TextureSpeed => "TextureSpeed",
            Prop::TimeScale => "TimeScale",
            Prop::Emit => "EmitCount",
            Prop::SpreadAngle => "SpreadAngle",
            Prop::RotSpeed => "RotSpeed",
            Prop::VelocityInheritance => "VelocityInheritance",
            Prop::Width0 => "Width0",
            Prop::Width1 => "Width1",
            Prop::CurveSize0 => "CurveSize0",
            Prop::CurveSize1 => "CurveSize1",
            Prop::MinLength => "MinLength",
            Prop::MaxLength => "MaxLength",
            _ => self.label(),
        }
    }

    pub fn holds(self) -> Holds {
        let from = |min, max, suffix| Holds::Number { min, max, suffix };
        match self {
            Prop::Transparency | Prop::LightInfluence | Prop::LightEmission => from(0.0, 1.0, ""),
            Prop::TimeScale | Prop::VelocityInheritance => from(0.0, 1.0, ""),
            Prop::Angle => from(0.0, 180.0, "\u{b0}"),
            Prop::Range => from(0.0, crate::accustomed::MOST_RANGE, ""),
            Prop::Brightness | Prop::Rate | Prop::TextureLength | Prop::Width0 | Prop::Width1 | Prop::MinLength | Prop::MaxLength => from(0.0, NO_END, ""),
            Prop::TrailLifetime => from(0.01, 20.0, " s"),
            Prop::ZOffset | Prop::TextureSpeed | Prop::Drag | Prop::CurveSize0 | Prop::CurveSize1 => from(-NO_END, NO_END, ""),
            Prop::Lifetime => Holds::Pair { min: 0.0, max: 20.0, suffix: " s" },
            Prop::Speed => Holds::Pair { min: -NO_END, max: NO_END, suffix: "" },
            Prop::Rotation | Prop::RotSpeed => Holds::Pair { min: -NO_END, max: NO_END, suffix: "\u{b0}" },
            Prop::SpreadAngle => Holds::Pair { min: -180.0, max: 180.0, suffix: "\u{b0}" },
            Prop::Acceleration => Holds::Vector,
            Prop::Color => Holds::Color,
            Prop::Enabled | Prop::Shadows => Holds::Switch,
            Prop::Emit => Holds::Count,
        }
    }

    /// How many numbers it is.
    pub fn width(self) -> usize {
        match self.holds() {
            Holds::Number { .. } | Holds::Switch | Holds::Count => 1,
            Holds::Pair { .. } => 2,
            Holds::Vector | Holds::Color => 3,
        }
    }

    pub fn channel_name(self, channel: usize) -> &'static str {
        let names: &[&'static str] = match self.holds() {
            Holds::Number { .. } | Holds::Switch | Holds::Count => return if channel == 0 { self.label() } else { "" },
            Holds::Pair { .. } if self == Prop::SpreadAngle => &["X", "Y"],
            Holds::Pair { .. } => &["Min", "Max"],
            Holds::Vector => &["X", "Y", "Z"],
            Holds::Color => &["Red", "Green", "Blue"],
        };
        names.get(channel).copied().unwrap_or("")
    }

    /// Whether it's in studs, so it grows with what it's on.
    pub fn is_length(self) -> bool {
        use Prop::*;
        matches!(self, Range | Speed | Acceleration | Width0 | Width1 | CurveSize0 | CurveSize1 | MinLength | MaxLength | ZOffset)
    }

    /// Whether it holds from each key to the next, since there's nothing between on and off.
    pub fn steps(self) -> bool {
        matches!(self.holds(), Holds::Switch | Holds::Count)
    }

    /// Kept to what Roblox takes, since a curve can swing past its keys.
    pub fn within(self, numbers: Vec3) -> Vec3 {
        match self.holds() {
            Holds::Number { min, max, .. } => Vec3::X * numbers.x.clamp(min, max),
            Holds::Pair { min, max, .. } => Vec3::new(numbers.x.clamp(min, max), numbers.y.clamp(min, max), 0.0),
            Holds::Vector => numbers,
            Holds::Color => numbers.clamp(Vec3::ZERO, Vec3::ONE),
            Holds::Switch => Vec3::X * if numbers.x > 0.5 { 1.0 } else { 0.0 },
            Holds::Count => Vec3::X * numbers.x.round().clamp(0.0, MOST_AT_ONCE),
        }
    }

    /// Reads it off a Roblox instance.
    pub fn read(self, inst: &Instance) -> Option<Vec3> {
        let numbers = match inst.properties.get(&ustr(self.roblox()))? {
            Variant::Float32(v) => Vec3::X * *v,
            Variant::Float64(v) => Vec3::X * *v as f32,
            Variant::Bool(on) => Vec3::X * if *on { 1.0 } else { 0.0 },
            Variant::NumberRange(r) => Vec3::new(r.min, r.max, 0.0),
            Variant::Vector2(v) => Vec3::new(v.x, v.y, 0.0),
            Variant::Vector3(v) => Vec3::new(v.x, v.y, v.z),
            Variant::Color3(c) => Vec3::new(c.r, c.g, c.b),
            Variant::Color3uint8(c) => Vec3::new(c.r as f32, c.g as f32, c.b as f32) / 255.0,
            _ => return None,
        };
        numbers.is_finite().then(|| self.within(numbers))
    }

    /// The Roblox value for these numbers.
    pub fn write(self, numbers: Vec3) -> Variant {
        let n = self.within(numbers);
        match self.holds() {
            Holds::Number { .. } => Variant::Float32(n.x),
            Holds::Pair { .. } if self == Prop::SpreadAngle => Variant::Vector2(Vector2::new(n.x, n.y)),
            Holds::Pair { .. } => Variant::NumberRange(NumberRange::new(n.x.min(n.y), n.x.max(n.y))),
            Holds::Vector => Variant::Vector3(Vector3::new(n.x, n.y, n.z)),
            Holds::Color => Variant::Color3(Color3::new(n.x, n.y, n.z)),
            Holds::Switch => Variant::Bool(n.x > 0.5),
            Holds::Count => Variant::Float64(f64::from(n.x)),
        }
    }
}

/// The most particles one burst can have, as many as an emitter ever shows.
const MOST_AT_ONCE: f32 = 1000.0;

/// What a transparency is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fades {
    Part(PartId),
    /// Everything in a rig, on top of what each part has of its own.
    Rig(RigId),
}

impl Fades {
    fn is_of(self, scene: &Scene, control: BoneId) -> bool {
        let bone = &scene.bones[control];
        match self {
            Fades::Part(part) => bone.on == Some(part),
            Fades::Rig(rig) => bone.on.is_none() && bone.rig == rig,
        }
    }
}

/// The control that holds how see-through this is, if it's been given one.
pub fn fade_of(scene: &Scene, what: Fades) -> Option<BoneId> {
    let rig = match what {
        Fades::Part(part) => scene.parts[part].rig,
        Fades::Rig(rig) => rig,
    };
    let is_fade = |b: &BoneId| scene.bones[*b].kind == BoneKind::Setting(Prop::Transparency) && !scene.bones[*b].removed;
    scene.rigs[rig].bones.iter().copied().filter(is_fade).find(|b| what.is_of(scene, *b))
}

/// How see-through this is on the frame that's showing, leaving out what its rig adds.
pub fn fade(scene: &Scene, what: Fades) -> f32 {
    let held = fade_of(scene, what).map(|b| Prop::Transparency.within(scene.bones[b].pose.pos).x);
    held.unwrap_or(match what {
        Fades::Part(part) => scene.parts[part].transparency,
        Fades::Rig(_) => 0.0,
    })
}

/// Gives this a control for how see-through it is, which starts as it already looks.
pub fn add_fade(scene: &mut Scene, what: Fades) -> BoneId {
    if let Some(there) = fade_of(scene, what) {
        return there;
    }
    let start = fade(scene, what);
    let (rig, on, name) = match what {
        Fades::Part(part) => (scene.parts[part].rig, Some(part), format!("{} Transparency", scene.parts[part].name)),
        Fades::Rig(rig) => (rig, None, "Transparency".to_string()),
    };
    let id = scene.add_control(name, BoneKind::Setting(Prop::Transparency), rig, Xf::IDENTITY, 0.0);
    let bone = &mut scene.bones[id];
    bone.link = BoneLink::Free { rest: Xf::IDENTITY, follow: None };
    bone.on = on;
    bone.pose.pos.x = start;
    scene.evaluate();
    id
}

pub fn set_fade(scene: &mut Scene, what: Fades, to: f32) {
    let control = add_fade(scene, what);
    scene.bones[control].pose.pos = Prop::Transparency.within(Vec3::X * to);
    scene.evaluate();
}

/// Works out how see-through every part comes to, for `Scene::evaluate`.
pub(crate) fn fade_parts(scene: &mut Scene) {
    let mut whole = Vec::new();
    for part in &mut scene.parts {
        part.faded = None;
    }
    for bone in scene.bones.iter().filter(|b| b.kind == BoneKind::Setting(Prop::Transparency) && !b.removed) {
        let amount = Prop::Transparency.within(bone.pose.pos).x;
        match bone.on {
            Some(part) => scene.parts[part].faded = Some(amount),
            None => whole.push((bone.rig, amount)),
        }
    }
    for (rig, amount) in whole.into_iter().filter(|(_, amount)| *amount > 0.0) {
        for part in &scene.rigs[rig].parts {
            let part = &mut scene.parts[*part];
            part.faded = Some(1.0 - (1.0 - part.see_through()) * (1.0 - amount));
        }
    }
}
