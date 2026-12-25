//! Settings of things in the scene that can have keys: how see-through a part or a rig is, and
//! everything a light or an effect has. No interface code.
//!
//! Each is a control of its own that isn't drawn, as Lighting's settings are, with its numbers
//! in its position. That gives every one its own keys, curve and undo. One belonging to a part
//! names it in `Bone::on`, and one belonging to an object follows that object's bone.

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::math::Xf;
use crate::scene::{BoneId, BoneKind, BoneLink, PartId, RigId, Scene};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Prop {
    Transparency,
}

/// What a setting's numbers are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Holds {
    Number { min: f32, max: f32, suffix: &'static str },
}

impl Prop {
    pub fn label(self) -> &'static str {
        match self {
            Prop::Transparency => "Transparency",
        }
    }

    pub fn holds(self) -> Holds {
        match self {
            Prop::Transparency => Holds::Number { min: 0.0, max: 1.0, suffix: "" },
        }
    }

    /// How many numbers it is.
    pub fn width(self) -> usize {
        match self.holds() {
            Holds::Number { .. } => 1,
        }
    }

    pub fn channel_name(self, channel: usize) -> &'static str {
        match self.holds() {
            Holds::Number { .. } if channel == 0 => self.label(),
            Holds::Number { .. } => "",
        }
    }

    /// Whether it's in studs, so it grows with what it's on.
    pub fn is_length(self) -> bool {
        match self {
            Prop::Transparency => false,
        }
    }

    /// Kept to what Roblox takes, since a curve can swing past its keys.
    pub fn within(self, numbers: Vec3) -> Vec3 {
        match self.holds() {
            Holds::Number { min, max, .. } => Vec3::X * numbers.x.clamp(min, max),
        }
    }
}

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
