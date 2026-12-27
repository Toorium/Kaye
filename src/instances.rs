//! Roblox's Attachments, lights and effects as objects in Kaye: what each one holds, what it's
//! in, and reading them from a model and writing them back. No interface code.
//!
//! Each is a bone with a `BoneKind::Instance`, so selecting, moving, keying and undo work on it
//! as on a camera. As in Roblox, a light or an effect straight inside a part or an Attachment has
//! no place of its own and goes where that goes. One with nothing holding it stands in a rig of
//! its own, as if in an Attachment, and can be moved and follow a limb.
//!
//! Its settings are in `Object::numbers` until one is given a control (see `props.rs`), which is
//! what lets it have keys. What can't have keys, such as a picture, is in the rest of `Object`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use glam::Vec3;
use rbx_dom_weak::{Instance, WeakDom};
use rbx_types::{Attributes, Color3, ColorSequence, ColorSequenceKeypoint, ContentId, Enum, NumberRange, NumberSequence, NumberSequenceKeypoint, Ref, Variant};
use serde::{Deserialize, Serialize};
use ustr::ustr;

use crate::animation::{Animation, EaseStyle, Easing, FrameNumber};
use crate::accustomed::{Beam as Shine, Light, Placed};
use crate::import::{bool_prop, cframe_prop, content_prop, enum_prop, float_prop, ref_prop};
use crate::math::Xf;
use crate::props::Prop;
use crate::scene::{BoneId, BoneKind, BoneLink, Face, PartId, RigId, RigKind, Scene, free_name};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Kind {
    Attachment,
    PointLight,
    SpotLight,
    SurfaceLight,
    Emitter,
    Beam,
    Trail,
}

impl Kind {
    pub const ALL: [Kind; 7] = [Kind::Attachment, Kind::PointLight, Kind::SpotLight, Kind::SurfaceLight, Kind::Emitter, Kind::Beam, Kind::Trail];

    /// The ones there are to add.
    pub fn offered() -> impl Iterator<Item = Kind> {
        Kind::ALL.into_iter().filter(|k| crate::LATER || !k.is_effect())
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Attachment => "Attachment",
            Kind::PointLight => "Point Light",
            Kind::SpotLight => "Spot Light",
            Kind::SurfaceLight => "Surface Light",
            Kind::Emitter => "Particle Emitter",
            Kind::Beam => "Beam",
            Kind::Trail => "Trail",
        }
    }

    pub fn class(self) -> &'static str {
        match self {
            Kind::Attachment => "Attachment",
            Kind::PointLight => "PointLight",
            Kind::SpotLight => "SpotLight",
            Kind::SurfaceLight => "SurfaceLight",
            Kind::Emitter => "ParticleEmitter",
            Kind::Beam => "Beam",
            Kind::Trail => "Trail",
        }
    }

    pub fn from_class(class: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.class() == class)
    }

    pub fn is_light(self) -> bool {
        matches!(self, Kind::PointLight | Kind::SpotLight | Kind::SurfaceLight)
    }

    pub fn is_effect(self) -> bool {
        matches!(self, Kind::Emitter | Kind::Beam | Kind::Trail)
    }

    /// Whether it goes between two Attachments.
    pub fn has_ends(self) -> bool {
        matches!(self, Kind::Beam | Kind::Trail)
    }

    /// Its settings, in the order Properties lists them.
    pub fn props(self) -> &'static [Prop] {
        use Prop::*;
        match self {
            Kind::Attachment => &[],
            Kind::PointLight => &[Enabled, Brightness, Color, Range, Shadows],
            Kind::SpotLight | Kind::SurfaceLight => &[Enabled, Brightness, Color, Range, Angle, Shadows],
            Kind::Emitter => &[
                Enabled, Emit, Rate, Lifetime, Speed, SpreadAngle, Acceleration, Drag, VelocityInheritance, TimeScale, Rotation, RotSpeed, Brightness, LightEmission, LightInfluence, ZOffset,
            ],
            Kind::Beam => &[Enabled, Width0, Width1, CurveSize0, CurveSize1, TextureLength, TextureSpeed, Brightness, LightEmission, LightInfluence, ZOffset],
            Kind::Trail => &[Enabled, TrailLifetime, MinLength, MaxLength, TextureLength, Brightness, LightEmission, LightInfluence],
        }
    }

    /// What Roblox starts a setting at, measured in Studio where its documentation is out of date.
    fn default_of(self, prop: Prop) -> Vec3 {
        let pair = |a: f32, b: f32| Vec3::new(a, b, 0.0);
        match prop {
            Prop::Enabled | Prop::Brightness | Prop::TimeScale | Prop::TextureLength | Prop::TextureSpeed | Prop::Width0 | Prop::Width1 => Vec3::X,
            Prop::Color => Vec3::ONE,
            Prop::Range => Vec3::X * if self == Kind::PointLight { 8.0 } else { 16.0 },
            Prop::Angle => Vec3::X * 90.0,
            Prop::Emit => Vec3::X * DEFAULT_BURST,
            Prop::Rate => Vec3::X * 20.0,
            Prop::Lifetime => pair(5.0, 10.0),
            Prop::Speed => pair(5.0, 5.0),
            Prop::TrailLifetime => Vec3::X * 2.0,
            Prop::MinLength => Vec3::X * 0.1,
            _ => Vec3::ZERO,
        }
    }
}

/// How many particles a burst has until it's said, as many as plugins for effects start with.
const DEFAULT_BURST: f32 = 20.0;

/// One point of a NumberSequence.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub time: f32,
    pub value: f32,
    /// How far either way of `value` each particle can be.
    #[serde(default)]
    pub envelope: f32,
}

fn flat(value: f32) -> Vec<Point> {
    [0.0, 1.0].map(|time| Point { time, value, envelope: 0.0 }).to_vec()
}

/// A sequence's value at a time from 0 to 1. `pick`, from -1 to 1, is where in the envelope.
pub fn along(points: &[Point], time: f32, pick: f32) -> f32 {
    let Some(after) = points.iter().position(|p| p.time > time) else {
        return points.last().map_or(0.0, |p| p.value + p.envelope * pick);
    };
    let b = points[after];
    let Some(a) = after.checked_sub(1).map(|i| points[i]) else {
        return b.value + b.envelope * pick;
    };
    let t = (time - a.time) / (b.time - a.time);
    let (value, envelope) = (a.value + (b.value - a.value) * t, a.envelope + (b.envelope - a.envelope) * t);
    value + envelope * pick
}

pub fn color_along(points: &[(f32, [f32; 3])], time: f32) -> Vec3 {
    let Some(after) = points.iter().position(|p| p.0 > time) else {
        return points.last().map_or(Vec3::ONE, |p| Vec3::from(p.1));
    };
    let b = points[after];
    let Some(a) = after.checked_sub(1).map(|i| points[i]) else {
        return Vec3::from(b.1);
    };
    Vec3::from(a.1).lerp(Vec3::from(b.1), (time - a.0) / (b.0 - a.0))
}

/// A list of choices that Roblox numbers in this order.
macro_rules! choices {
    ($(#[$about:meta])* $name:ident { $($choice:ident $label:literal),+ $(,)? }) => {
        $(#[$about])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
        pub enum $name {
            #[default]
            $($choice),+
        }

        impl $name {
            pub const ALL: &[$name] = &[$($name::$choice),+];

            pub fn label(self) -> &'static str {
                match self {
                    $($name::$choice => $label),+
                }
            }

            fn from_roblox(value: u32) -> Self {
                Self::ALL.get(value as usize).copied().unwrap_or_default()
            }
        }
    };
}

choices!(Shape { Box "Box", Sphere "Sphere", Cylinder "Cylinder", Disc "Disc" });
choices!(ShapeStyle { Volume "Volume", Surface "Surface" });
choices!(InOut { Outward "Outward", Inward "Inward", Both "In and Out" });
choices!(Orientation { Camera "Facing Camera", CameraUpright "Facing Camera World Up", Along "Velocity Parallel", Across "Velocity Perpendicular" });
choices!(FlipbookMode { Loop "Loop", OneShot "One Shot", PingPong "Ping Pong", Random "Random" });
choices!(TextureMode { Stretch "Stretch", Wrap "Wrap", Static "Static" });

/// How an emitter plays a picture that's a sheet of smaller ones.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Flipbook {
    pub columns: u32,
    pub rows: u32,
    pub mode: FlipbookMode,
    /// The least and most pictures a second.
    pub speed: [f32; 2],
    pub random_start: bool,
    pub blend: bool,
}

impl Default for Flipbook {
    fn default() -> Self {
        Flipbook { columns: 1, rows: 1, mode: FlipbookMode::Loop, speed: [1.0; 2], random_start: false, blend: true }
    }
}

impl Flipbook {
    pub fn count(&self) -> u32 {
        self.columns.max(1) * self.rows.max(1)
    }
}

/// How an emitter, a Beam or a Trail looks. Each only uses some of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub texture: Option<String>,
    pub color: Vec<(f32, [f32; 3])>,
    pub transparency: Vec<Point>,
    /// A particle's size, or a Trail's WidthScale.
    pub size: Vec<Point>,
    pub squash: Vec<Point>,
    pub orientation: Orientation,
    pub locked_to_part: bool,
    pub shape: Shape,
    pub shape_style: ShapeStyle,
    pub shape_in_out: InOut,
    pub shape_partial: f32,
    pub flipbook: Flipbook,
    pub texture_mode: TextureMode,
    pub face_camera: bool,
    pub segments: u32,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            texture: None,
            color: vec![(0.0, [1.0; 3]), (1.0, [1.0; 3])],
            transparency: flat(0.0),
            size: flat(1.0),
            squash: flat(0.0),
            orientation: Orientation::Camera,
            locked_to_part: false,
            shape: Shape::Box,
            shape_style: ShapeStyle::Volume,
            shape_in_out: InOut::Outward,
            shape_partial: 1.0,
            flipbook: Flipbook::default(),
            texture_mode: TextureMode::Stretch,
            face_camera: false,
            segments: 10,
        }
    }
}

/// The picture a new ParticleEmitter has.
pub const SPARKLES: &str = "rbxasset://textures/particles/sparkles_main.dds";

/// Everything about one that isn't its place or a key.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Object {
    /// Its settings while they have no control.
    #[serde(default)]
    pub numbers: BTreeMap<Prop, Vec3>,
    /// The side a light shines from, or an emitter's particles set off toward.
    #[serde(default)]
    pub face: Face,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<Look>,
    /// The Attachments a Beam or a Trail goes between.
    #[serde(default, skip_serializing_if = "neither")]
    pub ends: [Option<BoneId>; 2],
    /// How long after everything else its burst comes, and how long it stays on for one, as the
    /// EmitDelay and EmitDuration attributes effect packs carry say.
    #[serde(default, skip_serializing_if = "is_nothing")]
    pub delay: f32,
    #[serde(default, skip_serializing_if = "is_nothing")]
    pub duration: f32,
}

fn neither(ends: &[Option<BoneId>; 2]) -> bool {
    ends.iter().all(Option::is_none)
}

fn is_nothing(seconds: &f32) -> bool {
    *seconds == 0.0
}

impl Object {
    /// One just as Roblox Studio's Insert Object makes it.
    pub fn new(kind: Kind) -> Object {
        let mut numbers: BTreeMap<Prop, Vec3> = kind.props().iter().map(|p| (*p, kind.default_of(*p))).collect();
        // Studio starts one it inserts with this on, though a script's starts without.
        numbers.entry(Prop::LightInfluence).and_modify(|n| *n = Vec3::X);
        let see_through = if kind.has_ends() { 0.5 } else { 0.0 };
        let look = kind.is_effect().then(|| Look { texture: (kind == Kind::Emitter).then(|| SPARKLES.to_string()), transparency: flat(see_through), ..Look::default() });
        Object { numbers, face: if kind == Kind::Emitter { Face::Top } else { Face::Front }, look, ..Object::default() }
    }

    /// Makes everything in studs this much bigger, for a rig that's scaled.
    pub(crate) fn grow(&mut self, by: f32) {
        for (_, number) in self.numbers.iter_mut().filter(|(p, _)| p.is_length()) {
            *number *= by;
        }
        // A Trail's is a share of how far apart its ends are.
        if let Some(look) = self.look.as_mut().filter(|_| self.ends == [None; 2]) {
            for point in &mut look.size {
                point.value *= by;
                point.envelope *= by;
            }
        }
    }

    fn read(kind: Kind, inst: &Instance) -> Object {
        let mut object = Object::new(kind);
        for prop in kind.props() {
            // What a file leaves out is what a script's own would have.
            object.numbers.insert(*prop, prop.read(inst).unwrap_or_else(|| kind.default_of(*prop)));
        }
        let face = if kind == Kind::Emitter { "EmissionDirection" } else { "Face" };
        if let Some(face) = enum_prop(inst, face) {
            object.face = Face::from_roblox(face);
        }
        if let Some(Variant::Attributes(own)) = inst.properties.get(&ustr("Attributes")) {
            let number = |name: &str| match own.get(name)? {
                Variant::Float64(v) => Some(*v as f32),
                Variant::Float32(v) => Some(*v),
                Variant::Int32(v) => Some(*v as f32),
                _ => None,
            };
            if let Some(count) = number("EmitCount").filter(|c| c.is_finite()) {
                object.numbers.insert(Prop::Emit, Prop::Emit.within(Vec3::X * count));
            }
            let seconds = |name: &str| number(name).filter(|s| s.is_finite()).map_or(0.0, |s| s.clamp(0.0, 600.0));
            (object.delay, object.duration) = (seconds("EmitDelay"), seconds("EmitDuration"));
        }
        if let Some(look) = &mut object.look {
            look.read(kind, inst);
        }
        object
    }

    /// Puts all of it on a Roblox instance but what's in `keep`.
    fn write(&self, inst: &mut Instance) {
        let Some(kind) = Kind::from_class(&inst.class) else {
            return;
        };
        let mut set = |name: &str, value: Variant| {
            inst.properties.insert(ustr(name), value);
        };
        for prop in kind.props().iter().filter(|p| **p != Prop::Emit) {
            set(prop.roblox(), prop.write(self.numbers.get(prop).copied().unwrap_or_else(|| kind.default_of(*prop))));
        }
        match kind {
            Kind::SpotLight | Kind::SurfaceLight => set("Face", Variant::Enum(Enum::from_u32(self.face.roblox_value()))),
            Kind::Emitter => set("EmissionDirection", Variant::Enum(Enum::from_u32(self.face.roblox_value()))),
            _ => {}
        }
        if let Some(look) = &self.look {
            look.write(kind, inst);
        }
        if kind == Kind::Emitter {
            let count = self.numbers.get(&Prop::Emit).map_or(DEFAULT_BURST, |n| n.x);
            let mut own = match inst.properties.remove(&ustr("Attributes")) {
                Some(Variant::Attributes(own)) => own,
                _ => Attributes::new(),
            };
            // Only said when it's more than the usual, or was said already.
            for (name, value, usual) in [("EmitCount", count, DEFAULT_BURST), ("EmitDelay", self.delay, 0.0), ("EmitDuration", self.duration, 0.0)] {
                if value != usual || own.get(name).is_some() {
                    own.insert(name.to_string(), Variant::Float64(f64::from(value)));
                }
            }
            if !own.is_empty() {
                inst.properties.insert(ustr("Attributes"), Variant::Attributes(own));
            }
        }
    }
}

fn sequence_prop(inst: &Instance, name: &str) -> Option<Vec<Point>> {
    let points: Vec<Point> = match inst.properties.get(&ustr(name))? {
        Variant::NumberSequence(s) => s.keypoints.iter().map(|k| Point { time: k.time, value: k.value, envelope: k.envelope }).collect(),
        // Files from before sizes could change have a single number.
        Variant::Float32(v) => flat(*v),
        _ => return None,
    };
    let usable = !points.is_empty() && points.iter().all(|p| p.time.is_finite() && p.value.is_finite() && p.envelope.is_finite()) && points.is_sorted_by(|a, b| a.time <= b.time);
    usable.then_some(points)
}

fn sequence(points: &[Point]) -> Variant {
    Variant::NumberSequence(NumberSequence { keypoints: points.iter().map(|p| NumberSequenceKeypoint::new(p.time, p.value, p.envelope)).collect() })
}

impl Look {
    fn read(&mut self, kind: Kind, inst: &Instance) {
        self.texture = content_prop(inst, &["TextureContent", "Texture"]).or_else(|| {
            let said = ["TextureContent", "Texture"].iter().any(|n| inst.properties.contains_key(&ustr(n)));
            (kind == Kind::Emitter && !said).then(|| SPARKLES.to_string())
        });
        match inst.properties.get(&ustr("Color")) {
            Some(Variant::ColorSequence(s)) if s.keypoints.len() > 1 => self.color = s.keypoints.iter().map(|k| (k.time, [k.color.r, k.color.g, k.color.b])).collect(),
            Some(Variant::Color3(c)) => self.color = [0.0, 1.0].map(|t| (t, [c.r, c.g, c.b])).to_vec(),
            _ => {}
        }
        let size = if kind == Kind::Trail { "WidthScale" } else { "Size" };
        for (name, to) in [("Transparency", &mut self.transparency), (size, &mut self.size), ("Squash", &mut self.squash)] {
            if let Some(points) = sequence_prop(inst, name) {
                *to = points;
            }
        }
        let choice = |name: &str| enum_prop(inst, name).unwrap_or(0);
        let on = |name: &str| bool_prop(inst, name);
        self.orientation = Orientation::from_roblox(choice("Orientation"));
        self.locked_to_part = on("LockedToPart").unwrap_or(false);
        self.shape = Shape::from_roblox(choice("Shape"));
        self.shape_style = ShapeStyle::from_roblox(choice("ShapeStyle"));
        self.shape_in_out = InOut::from_roblox(choice("ShapeInOut"));
        self.shape_partial = float_prop(inst, "ShapePartial").filter(|p| p.is_finite()).unwrap_or(1.0).clamp(0.0, 1.0);
        self.texture_mode = TextureMode::from_roblox(choice("TextureMode"));
        self.face_camera = on("FaceCamera").unwrap_or(false);
        let whole = |name: &str| match inst.properties.get(&ustr(name)) {
            Some(Variant::Int32(v)) => u32::try_from(*v).ok(),
            Some(Variant::Int64(v)) => u32::try_from(*v).ok(),
            _ => None,
        };
        self.segments = whole("Segments").unwrap_or(10).clamp(1, 1000);
        let (columns, rows) = match choice("FlipbookLayout") {
            0 => (1, 1),
            layout @ 1..=3 => (1 << layout, 1 << layout),
            _ => (whole("FlipbookSizeX").unwrap_or(1).clamp(1, 64), whole("FlipbookSizeY").unwrap_or(1).clamp(1, 64)),
        };
        let speed = match inst.properties.get(&ustr("FlipbookFramerate")) {
            Some(Variant::NumberRange(r)) if r.min.is_finite() && r.max.is_finite() => [r.min, r.max],
            _ => [1.0; 2],
        };
        self.flipbook = Flipbook {
            columns,
            rows,
            mode: FlipbookMode::from_roblox(choice("FlipbookMode")),
            speed,
            random_start: on("FlipbookStartRandom").unwrap_or(false),
            blend: on("FlipbookBlendFrames").unwrap_or(true),
        };
    }

    fn write(&self, kind: Kind, inst: &mut Instance) {
        let was = content_prop(inst, &["TextureContent", "Texture"]);
        let mut set = |name: &str, value: Variant| {
            inst.properties.insert(ustr(name), value);
        };
        let keypoints = self.color.iter().map(|(time, [r, g, b])| ColorSequenceKeypoint::new(*time, Color3::new(*r, *g, *b))).collect();
        set("Color", Variant::ColorSequence(ColorSequence { keypoints }));
        set("Transparency", sequence(&self.transparency));
        let choice = |value: u32| Variant::Enum(Enum::from_u32(value));
        match kind {
            Kind::Emitter => {
                set("Size", sequence(&self.size));
                set("Squash", sequence(&self.squash));
                set("Orientation", choice(self.orientation as u32));
                set("LockedToPart", Variant::Bool(self.locked_to_part));
                set("Shape", choice(self.shape as u32));
                set("ShapeStyle", choice(self.shape_style as u32));
                set("ShapeInOut", choice(self.shape_in_out as u32));
                set("ShapePartial", Variant::Float32(self.shape_partial));
                let book = self.flipbook;
                let layout = match (book.columns, book.rows) {
                    (1, 1) => 0,
                    (2, 2) => 1,
                    (4, 4) => 2,
                    (8, 8) => 3,
                    _ => 4,
                };
                set("FlipbookLayout", choice(layout));
                set("FlipbookSizeX", Variant::Int32(book.columns as i32));
                set("FlipbookSizeY", Variant::Int32(book.rows as i32));
                set("FlipbookMode", choice(book.mode as u32));
                set("FlipbookFramerate", Variant::NumberRange(NumberRange::new(book.speed[0].min(book.speed[1]), book.speed[1].max(book.speed[0]))));
                set("FlipbookStartRandom", Variant::Bool(book.random_start));
                set("FlipbookBlendFrames", Variant::Bool(book.blend));
            }
            Kind::Trail => {
                set("WidthScale", sequence(&self.size));
                set("TextureMode", choice(self.texture_mode as u32));
                set("FaceCamera", Variant::Bool(self.face_camera));
            }
            _ => {
                set("TextureMode", choice(self.texture_mode as u32));
                set("FaceCamera", Variant::Bool(self.face_camera));
                set("Segments", Variant::Int32(self.segments as i32));
            }
        }
        if was != self.texture {
            inst.properties.remove(&ustr("TextureContent"));
            inst.properties.insert(ustr("Texture"), Variant::ContentId(ContentId::from(self.texture.clone().unwrap_or_default())));
        }
    }
}

/// What a light, an effect or an Attachment is straight inside.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Holder {
    Part(PartId),
    /// An Attachment, or a Bone, which is one too.
    Bone(BoneId),
}

/// What this one is inside, or `None` for one standing by itself.
pub fn holder(scene: &Scene, bone: BoneId) -> Option<Holder> {
    let b = &scene.bones[bone];
    match (b.kind, b.on, b.link) {
        (BoneKind::Instance(_), Some(part), _) => Some(Holder::Part(part)),
        (BoneKind::Instance(_), None, BoneLink::Free { follow: Some(f), .. }) if scene.bones[f].rig == b.rig => Some(Holder::Bone(f)),
        _ => None,
    }
}

pub fn kind_of(scene: &Scene, bone: BoneId) -> Option<Kind> {
    match scene.bones[bone].kind {
        BoneKind::Instance(kind) => Some(kind),
        _ => None,
    }
}

/// Whether it goes wherever what it's in goes, with no place of its own to change.
pub fn is_fixed(scene: &Scene, bone: BoneId) -> bool {
    kind_of(scene, bone).is_some_and(|k| k != Kind::Attachment) && holder(scene, bone).is_some()
}

/// Everything straight inside a part or an Attachment, in the order it was put there.
pub fn inside(scene: &Scene, of: Holder) -> Vec<BoneId> {
    let rig = match of {
        Holder::Part(part) => scene.parts[part].rig,
        Holder::Bone(bone) => scene.bones[bone].rig,
    };
    scene.rigs[rig].bones.iter().copied().filter(|b| !scene.bones[*b].removed && holder(scene, *b) == Some(of)).collect()
}

/// The control that holds a setting, once it's been given one.
pub fn control_of(scene: &Scene, bone: BoneId, prop: Prop) -> Option<BoneId> {
    let is_it = |id: &BoneId| {
        let b = &scene.bones[*id];
        b.kind == BoneKind::Setting(prop) && !b.removed && b.on.is_none() && matches!(b.link, BoneLink::Free { follow: Some(f), .. } if f == bone)
    };
    scene.rigs[scene.bones[bone].rig].bones.iter().copied().find(is_it)
}

/// Every control its settings have.
pub fn controls(scene: &Scene, bone: BoneId) -> impl Iterator<Item = (BoneId, Prop)> + '_ {
    scene.rigs[scene.bones[bone].rig].bones.iter().filter_map(move |id| {
        let b = &scene.bones[*id];
        match (b.kind, b.link) {
            (BoneKind::Setting(prop), BoneLink::Free { follow: Some(f), .. }) if f == bone && !b.removed => Some((*id, prop)),
            _ => None,
        }
    })
}

/// The object a setting's control belongs to.
pub fn owner(scene: &Scene, control: BoneId) -> Option<BoneId> {
    match (scene.bones[control].kind, scene.bones[control].link) {
        (BoneKind::Setting(_), BoneLink::Free { follow: Some(f), .. }) => kind_of(scene, f).map(|_| f),
        _ => None,
    }
}

/// A setting without looking for a control.
pub(crate) fn resting(scene: &Scene, bone: BoneId, prop: Prop) -> Vec3 {
    let own = scene.bones[bone].object.as_ref().and_then(|o| o.numbers.get(&prop).copied());
    own.unwrap_or_else(|| kind_of(scene, bone).map_or(Vec3::ZERO, |k| k.default_of(prop)))
}

/// A setting as it is on the frame that's showing.
pub fn number(scene: &Scene, bone: BoneId, prop: Prop) -> Vec3 {
    prop.within(control_of(scene, bone, prop).map_or_else(|| resting(scene, bone, prop), |c| scene.bones[c].pose.pos))
}

/// Gives a setting a control, which starts as it already is.
pub fn add_control(scene: &mut Scene, bone: BoneId, prop: Prop) -> BoneId {
    if let Some(there) = control_of(scene, bone, prop) {
        return there;
    }
    let start = resting(scene, bone, prop);
    let name = setting_name(&scene.bones[bone].name, prop);
    let id = scene.add_control(name, BoneKind::Setting(prop), scene.bones[bone].rig, Xf::IDENTITY, 0.0);
    let control = &mut scene.bones[id];
    control.link = BoneLink::Free { rest: Xf::IDENTITY, follow: Some(bone) };
    control.pose.pos = start;
    id
}

/// An effect's switch is the row the timeline has for the effect, so it goes by its name alone.
fn setting_name(object: &str, prop: Prop) -> String {
    if prop == Prop::Enabled { object.to_string() } else { format!("{object} {}", prop.label()) }
}

/// Changes a setting wherever it's kept, leaving any keys alone.
pub fn set_number(scene: &mut Scene, bone: BoneId, prop: Prop, to: Vec3) {
    let to = prop.within(to);
    if let Some(control) = control_of(scene, bone, prop) {
        scene.bones[control].pose.pos = to;
    } else if let Some(object) = &mut scene.bones[bone].object {
        Arc::make_mut(object).numbers.insert(prop, to);
    }
}

/// Changes what can't have keys.
pub fn change(scene: &mut Scene, bone: BoneId, with: impl FnOnce(&mut Object)) {
    if let Some(object) = &mut scene.bones[bone].object {
        with(Arc::make_mut(object));
    }
}

/// Puts a new one in what's given, or in a rig of its own standing at `at`. An Attachment in
/// something stands at `at` from it.
pub fn add(scene: &mut Scene, kind: Kind, into: Option<Holder>, name: &str, object: Object, at: Xf) -> BoneId {
    let rig = match into {
        Some(Holder::Part(part)) => scene.parts[part].rig,
        Some(Holder::Bone(bone)) => scene.bones[bone].rig,
        None => scene.add_single(name.to_string(), RigKind::Object),
    };
    let id = scene.add_control(name.to_string(), BoneKind::Instance(kind), rig, Xf::IDENTITY, 1.0);
    let bone = &mut scene.bones[id];
    let follow = match into {
        Some(Holder::Bone(bone)) => Some(bone),
        _ => None,
    };
    bone.link = BoneLink::Free { rest: Xf::IDENTITY, follow };
    bone.on = match into {
        Some(Holder::Part(part)) => Some(part),
        _ => None,
    };
    bone.object = Some(Arc::new(object));
    if into.is_none() || kind == Kind::Attachment {
        bone.pose = at;
    }
    // An effect is on the timeline from the start, ready to be told when to play.
    if kind.is_effect() {
        add_control(scene, id, Prop::Enabled);
    }
    if kind == Kind::Emitter {
        add_control(scene, id, Prop::Emit);
    }
    id
}

/// A name for a new one that nothing else like it has.
pub fn new_name(scene: &Scene, kind: Kind) -> String {
    free_name(kind.label(), |name| scene.bones.iter().any(|b| !b.removed && matches!(b.kind, BoneKind::Instance(_)) && b.name == name))
}

/// Takes out whatever was in something that's gone, and the settings of what's gone.
pub(crate) fn sweep(scene: &mut Scene, gone: &mut Vec<BoneId>) {
    loop {
        let lost = |id: &BoneId| {
            let b = &scene.bones[*id];
            if b.removed || !matches!(b.kind, BoneKind::Instance(_) | BoneKind::Setting(_)) {
                return false;
            }
            if b.on.is_some_and(|part| scene.part_is_removed(part)) {
                return true;
            }
            matches!(b.link, BoneLink::Free { follow: Some(f), .. } if scene.bones[f].rig == b.rig && scene.bones[f].removed)
        };
        let found: Vec<BoneId> = (0..scene.bones.len()).filter(lost).collect();
        if found.is_empty() {
            break;
        }
        for id in found {
            scene.bones[id].removed = true;
            gone.push(id);
        }
    }
    for bone in &mut scene.bones {
        let Some(object) = bone.object.as_ref().filter(|o| o.ends.iter().flatten().any(|e| gone.contains(e))) else {
            continue;
        };
        let ends = object.ends.map(|e| e.filter(|e| !gone.contains(e)));
        Arc::make_mut(bone.object.as_mut().expect("it was just there")).ends = ends;
    }
}

/// How big what it's straight inside is, for an effect that comes from all over a part.
pub fn part_size(scene: &Scene, bone: BoneId) -> Option<Vec3> {
    scene.bones[bone].on.map(|part| scene.parts[part].size)
}

/// Whether it's still there and its rig is showing.
pub fn shows(scene: &Scene, bone: BoneId) -> bool {
    scene.bone_is_visible(bone) && scene.bones[bone].on.is_none_or(|part| !scene.part_is_removed(part))
}

/// Every light that's on, as it stands on the frame that's showing.
pub fn lights(scene: &Scene) -> Vec<Placed> {
    let mut out = Vec::new();
    for (id, bone) in scene.bones.iter().enumerate() {
        let BoneKind::Instance(kind) = bone.kind else { continue };
        if !kind.is_light() || !shows(scene, id) || number(scene, id, Prop::Enabled).x < 0.5 {
            continue;
        }
        let face = bone.object.as_ref().map_or(Face::Front, |o| o.face);
        let beam = match kind {
            Kind::SpotLight => Shine::Spot(face),
            Kind::SurfaceLight => Shine::Surface(face),
            _ => Shine::Point,
        };
        let light = Light { beam, color: number(scene, id, Prop::Color).into(), brightness: number(scene, id, Prop::Brightness).x, range: number(scene, id, Prop::Range).x, angle: number(scene, id, Prop::Angle).x, at: None };
        out.push(light.placed(bone.frame, part_size(scene, id).unwrap_or(Vec3::ZERO)));
    }
    out
}

/// Which instances in a model turn into objects: every light and effect, and the Attachments
/// that hold one or that a Beam or Trail ends at. The rest, which are for accessories and
/// constraints, stay the Rigging tab's. Effects stay in the model as they are until they're offered.
fn wanted(dom: &WeakDom, order: &[Ref]) -> HashSet<Ref> {
    let mut out = HashSet::new();
    for r in order {
        let Some(inst) = dom.get_by_ref(*r) else { continue };
        let Some(kind) = Kind::from_class(&inst.class).filter(|k| *k != Kind::Attachment && (crate::LATER || !k.is_effect())) else {
            continue;
        };
        out.insert(*r);
        let ends = if kind.has_ends() { [ref_prop(inst, "Attachment0"), ref_prop(inst, "Attachment1")] } else { [None; 2] };
        for held in [Some(inst.parent())].into_iter().chain(ends).flatten() {
            if dom.get_by_ref(held).is_some_and(|i| i.class == "Attachment") {
                out.insert(held);
            }
        }
    }
    out
}

/// Turns the lights, the effects and the Attachments with them in a rig's model into objects.
/// `order` is everything in the model, a parent before what's in it, and `into` says what in the
/// scene a part or a Bone in it became.
pub(crate) fn adopt(scene: &mut Scene, rig: RigId, dom: &WeakDom, order: &[Ref], into: impl Fn(Ref) -> Option<Holder>) {
    let wanted = wanted(dom, order);
    if wanted.is_empty() {
        return;
    }
    let mut made: HashMap<Ref, BoneId> = HashMap::new();
    for (index, r) in order.iter().enumerate().filter(|(_, r)| wanted.contains(r)) {
        let Some(inst) = dom.get_by_ref(*r) else { continue };
        let Some(kind) = Kind::from_class(&inst.class) else { continue };
        // Roblox shows nothing for one that isn't in a part or an Attachment, except a Beam or
        // a Trail, which can be anywhere since it goes by its two Attachments.
        let held = into(inst.parent()).or_else(|| made.get(&inst.parent()).map(|b| Holder::Bone(*b)));
        let held = match held {
            None if kind.has_ends() => scene.rigs[rig].parts.first().map(|p| Holder::Part(*p)),
            held => held,
        };
        let Some(held) = held else { continue };
        let at = if kind == Kind::Attachment { cframe_prop(inst, "CFrame").unwrap_or(Xf::IDENTITY) } else { Xf::IDENTITY };
        let id = add(scene, kind, Some(held), &inst.name, Object::read(kind, inst), at);
        scene.bones[id].source = Some(index);
        made.insert(*r, id);
    }
    join_ends(scene, dom, &made);
    let taken: HashSet<usize> = made.values().filter_map(|b| scene.bones[*b].source).collect();
    let parts = &scene.parts;
    scene.attachments.retain(|a| parts[a.part].rig != rig || a.source.is_none_or(|s| !taken.contains(&s)));
}

fn join_ends(scene: &mut Scene, dom: &WeakDom, made: &HashMap<Ref, BoneId>) {
    for (r, bone) in made {
        let Some(inst) = dom.get_by_ref(*r).filter(|_| kind_of(scene, *bone).is_some_and(Kind::has_ends)) else {
            continue;
        };
        let ends = ["Attachment0", "Attachment1"].map(|name| ref_prop(inst, name).and_then(|r| made.get(&r).copied()));
        change(scene, *bone, |o| o.ends = ends);
    }
}

/// How high above the floor something with no parts in its file stands, about chest height.
const STANDS_AT: Vec3 = Vec3::new(0.0, 3.0, 0.0);

/// Lights and effects in a file with no part to be in, which is how effects are often shared:
/// each top one stands by itself. Returns whether there were any.
pub(crate) fn adopt_loose(scene: &mut Scene, dom: &WeakDom, order: &[Ref]) -> bool {
    let wanted = wanted(dom, order);
    let mut made: HashMap<Ref, BoneId> = HashMap::new();
    for r in order.iter().filter(|r| wanted.contains(r)) {
        let Some(inst) = dom.get_by_ref(*r) else { continue };
        let Some(kind) = Kind::from_class(&inst.class) else { continue };
        let held = made.get(&inst.parent()).map(|b| Holder::Bone(*b));
        let at = if kind == Kind::Attachment { cframe_prop(inst, "CFrame").unwrap_or(Xf::IDENTITY) } else { Xf::IDENTITY };
        // One in an Attachment is where that is.
        let at = if held.is_none() { Xf::new(at.rot, at.pos + STANDS_AT) } else { at };
        let id = add(scene, kind, held, &inst.name, Object::read(kind, inst), at);
        made.insert(*r, id);
    }
    join_ends(scene, dom, &made);
    !made.is_empty()
}

/// Gives an older project's lights, which were part of the part they're in, objects of their own.
/// The model says the rest about them, along with any effects that weren't read then.
pub fn upgrade_lights(scene: &mut Scene) {
    for rig in 0..scene.rigs.len() {
        if !scene.rigs[rig].parts.iter().any(|p| !scene.parts[*p].lights.is_empty()) {
            continue;
        }
        let Some(dom) = scene.rigs[rig].model.clone().and_then(|m| rbx_binary::from_reader(m.as_slice()).ok()) else {
            continue;
        };
        let order = crate::rigging::model_order(&dom);
        let parts = crate::rigging::model_parts(&dom, &order);
        let ours = scene.rigs[rig].parts.clone();
        if parts.len() != ours.len() {
            continue;
        }
        let mut places: HashMap<Ref, Holder> = parts.into_iter().zip(&ours).map(|(r, p)| (r, Holder::Part(*p))).collect();
        for bone in &scene.rigs[rig].bones {
            let b = &scene.bones[*bone];
            if let Some(r) = b.source.filter(|_| b.kind == BoneKind::Skinned).and_then(|i| order.get(i)) {
                places.insert(*r, Holder::Bone(*bone));
            }
        }
        adopt(scene, rig, &dom, &order, |r| places.get(&r).copied());
        ours.iter().for_each(|p| scene.parts[*p].lights.clear());
    }
    for part in 0..scene.parts.len() {
        for light in std::mem::take(&mut scene.parts[part].lights) {
            let (kind, face) = match light.beam {
                Shine::Point => (Kind::PointLight, Face::Front),
                Shine::Spot(face) => (Kind::SpotLight, face),
                Shine::Surface(face) => (Kind::SurfaceLight, face),
            };
            let mut into = Holder::Part(part);
            if let Some(at) = light.at {
                let name = new_name(scene, Kind::Attachment);
                into = Holder::Bone(add(scene, Kind::Attachment, Some(into), &name, Object::new(Kind::Attachment), at));
            }
            let mut object = Object { face, ..Object::new(kind) };
            for (prop, value) in [(Prop::Color, Vec3::from(light.color)), (Prop::Brightness, Vec3::X * light.brightness), (Prop::Range, Vec3::X * light.range), (Prop::Angle, Vec3::X * light.angle)] {
                object.numbers.insert(prop, value);
            }
            let name = new_name(scene, kind);
            add(scene, kind, Some(into), &name, object, Xf::IDENTITY);
        }
    }
}

/// From one end of a box to the other along its longest side, up it when it's no longer that way.
pub fn longest_way(size: Vec3) -> Vec3 {
    if size.y >= size.x.max(size.z) {
        Vec3::Y * size.y
    } else if size.x >= size.z {
        Vec3::X * size.x
    } else {
        Vec3::Z * size.z
    }
}

/// Where one in something is, from what it's in.
pub(crate) fn local(scene: &Scene, bone: BoneId) -> Xf {
    let into = match holder(scene, bone) {
        Some(Holder::Part(part)) => scene.parts[part].world,
        Some(Holder::Bone(of)) => scene.bones[of].frame,
        None => return Xf::IDENTITY,
    };
    into.inverse() * scene.bones[bone].frame
}

/// Where each object ended up in a model being written, so their keys can be played on them.
pub type Written = HashMap<BoneId, Ref>;

/// Puts one on an instance of its own class, with everything it holds while nothing's keyed.
fn put(scene: &Scene, bone: BoneId, inst: &mut Instance) {
    let b = &scene.bones[bone];
    inst.name = b.name.clone();
    if b.kind == BoneKind::Instance(Kind::Attachment) {
        inst.properties.insert(ustr("CFrame"), Variant::CFrame(crate::export::cframe(local(scene, bone))));
        return;
    }
    let mut now = b.object.as_deref().cloned().unwrap_or_default();
    for (control, prop) in controls(scene, bone) {
        now.numbers.insert(prop, scene.bones[control].pose.pos);
    }
    now.write(inst);
}

/// Writes a rig's lights, effects and Attachments into its model. `order` is everything that was
/// in it, and `into` says where a part or a Bone is. `scene` is on the frame the model rests at.
/// One standing by itself goes at `stands`, which is an Attachment.
pub(crate) fn write_into(dom: &mut WeakDom, scene: &Scene, rig: RigId, order: &[Ref], stands: Option<Ref>, into: impl Fn(Holder) -> Option<Ref>) -> Written {
    use rbx_dom_weak::InstanceBuilder;

    let mut written = Written::new();
    let mut doomed = Vec::new();
    for &bone in &scene.rigs[rig].bones {
        let b = &scene.bones[bone];
        let BoneKind::Instance(kind) = b.kind else { continue };
        let there = b.source.and_then(|i| order.get(i).copied()).filter(|r| dom.get_by_ref(*r).is_some_and(|i| i.class == kind.class()));
        if b.removed || b.on.is_some_and(|p| scene.part_is_removed(p)) {
            doomed.extend(there);
            continue;
        }
        let held = holder(scene, bone).and_then(|h| match h {
            Holder::Bone(b) => written.get(&b).copied().or_else(|| into(h)),
            Holder::Part(_) => into(h),
        });
        let held = held.filter(|r| dom.get_by_ref(*r).is_some());
        let at = match (there, held) {
            (Some(r), _) => r,
            (None, Some(held)) => dom.insert(held, InstanceBuilder::new(kind.class())),
            (None, None) => match stands {
                Some(r) if kind == Kind::Attachment => r,
                Some(r) => dom.insert(r, InstanceBuilder::new(kind.class())),
                None => continue,
            },
        };
        if let Some(inst) = dom.get_by_ref_mut(at) {
            put(scene, bone, inst);
        }
        written.insert(bone, at);
    }
    write_ends(dom, scene, &written);
    for r in doomed {
        if dom.get_by_ref(r).is_some() {
            dom.destroy(r);
        }
    }
    written
}

/// Points every Beam and Trail at its Attachments, which can be in another rig that's in the same
/// file.
pub(crate) fn write_ends(dom: &mut WeakDom, scene: &Scene, written: &Written) {
    for (&bone, &r) in written.iter().filter(|(b, _)| kind_of(scene, **b).is_some_and(Kind::has_ends)) {
        let ends = scene.bones[bone].object.as_ref().map_or([None; 2], |o| o.ends);
        let Some(inst) = dom.get_by_ref_mut(r) else { continue };
        for (name, end) in ["Attachment0", "Attachment1"].into_iter().zip(ends) {
            let end = end.and_then(|e| written.get(&e).copied()).unwrap_or(Ref::none());
            inst.properties.insert(ustr(name), Variant::Ref(end));
        }
    }
}

/// Every effect in something, itself included.
pub fn effects_in(scene: &Scene, bone: BoneId) -> Vec<BoneId> {
    match kind_of(scene, bone) {
        Some(Kind::Attachment) => inside(scene, Holder::Bone(bone)).into_iter().flat_map(|b| effects_in(scene, b)).collect(),
        Some(kind) if kind.is_effect() => vec![bone],
        _ => Vec::new(),
    }
}

fn key(scene: &mut Scene, animation: &mut Animation, bone: BoneId, prop: Prop, frame: FrameNumber, to: f32) {
    let control = add_control(scene, bone, prop);
    let easing = Easing { style: EaseStyle::Constant, ..Easing::default() };
    let pose = Xf::new(glam::Quat::IDENTITY, Vec3::X * to);
    animation.tracks.entry(control).or_default().set_key_full(frame, pose, 1.0, easing);
}

/// Starts or stops an effect on a frame. Before its first key it does the opposite.
pub fn play(scene: &mut Scene, animation: &mut Animation, effect: BoneId, frame: FrameNumber, on: bool) {
    let control = add_control(scene, effect, Prop::Enabled);
    let start = animation.range_of(scene.bones[effect].rig).0;
    let (now, before) = if on { (1.0, 0.0) } else { (0.0, 1.0) };
    if !animation.tracks.contains_key(&control) && frame > start {
        key(scene, animation, effect, Prop::Enabled, start, before);
    }
    key(scene, animation, effect, Prop::Enabled, frame, now);
}

/// Lets out a burst on a frame, after its delay. One that says how long it lasts is switched on
/// for that long as well, as scripts that play effect packs do.
pub fn burst(scene: &mut Scene, animation: &mut Animation, effect: BoneId, frame: FrameNumber) {
    let Some((delay, duration)) = scene.bones[effect].object.as_ref().map(|o| (o.delay, o.duration)) else {
        return;
    };
    let frames = |seconds: f32| (seconds * animation.fps as f32).round() as FrameNumber;
    let (from, lasts) = (frame + frames(delay), frames(duration));
    if duration > 0.0 {
        play(scene, animation, effect, from, true);
        play(scene, animation, effect, from + lasts.max(1), false);
    }
    if kind_of(scene, effect) == Some(Kind::Emitter) {
        // An emitter that's switched on from the start would go on letting them out all along.
        let quiet = add_control(scene, effect, Prop::Enabled);
        if duration == 0.0 && !animation.tracks.contains_key(&quiet) {
            scene.bones[quiet].pose.pos.x = 0.0;
        }
        let count = number(scene, effect, Prop::Emit).x;
        let count = if count >= 1.0 { count } else { DEFAULT_BURST };
        key(scene, animation, effect, Prop::Emit, from, count);
    }
}
