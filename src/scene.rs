//! The in-memory rig document: parts, bones and how a pose moves them.
//!
//! Roblox joints follow `Part1 = Part0 * C0 * Transform * C1:Inverse()`, and
//! skinned bones follow `Bone = Parent * CFrame * Transform`. `Bone::pose` is
//! that `Transform`, the only thing an animation changes. It is what keyframes
//! store. Modifiers run on top of it, see `modifiers.rs`.
//!
//! Cameras, IK targets, spawned shapes, lights and effects are bones too, with no joint. Being bones
//! means selecting, moving, keying, undo and the Graph tab all work on them with no
//! extra code. Anything that means a real joint checks `BoneKind::is_joint`.

use std::sync::Arc;

use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::dynamics::Dynamics;
use crate::materials::Material;
use crate::math::Xf;
use crate::models::kept::{KeptMesh, KeptPicture};
use crate::models::send::Sent;
use crate::modifiers::{self, Modifier};
use crate::movers;
use crate::onion::OnionSkin;
use crate::strip::Clips;

pub type PartId = usize;
pub type BoneId = usize;
pub type RigId = usize;
pub type FolderId = usize;

/// How far along a bone it's drawn widest, as a share of its length from the joint.
pub const BONE_WAIST: f32 = 0.05;

/// A part wider than this is ground, like a baseplate, rather than something in the scene.
pub const GROUND_SIZE: f32 = 256.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PartShape {
    Block,
    Ball,
    Cylinder,
    Wedge,
    CornerWedge,
}

impl PartShape {
    pub const ALL: [PartShape; 5] = [PartShape::Block, PartShape::Ball, PartShape::Cylinder, PartShape::Wedge, PartShape::CornerWedge];

    pub fn label(self) -> &'static str {
        match self {
            PartShape::Block => "Block",
            PartShape::Ball => "Sphere",
            PartShape::Cylinder => "Cylinder",
            PartShape::Wedge => "Wedge",
            PartShape::CornerWedge => "Corner Wedge",
        }
    }

    /// The Roblox class a part of this shape would be.
    fn class(self) -> &'static str {
        match self {
            PartShape::Wedge => "WedgePart",
            PartShape::CornerWedge => "CornerWedgePart",
            _ => "Part",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Part {
    pub name: String,
    pub class: String,
    pub rig: RigId,
    pub size: Vec3,
    pub color: [f32; 3],
    pub transparency: f32,
    pub shape: PartShape,
    /// Asset references kept for when real meshes and textures are downloaded.
    pub mesh_asset: Option<String>,
    pub texture_asset: Option<String>,
    #[serde(default)]
    pub mesh_fit: MeshFit,
    pub file_cframe: Xf,
    #[serde(skip)]
    pub world: Xf,
    pub drive: Drive,
    pub visible: bool,
    /// Deleted on its own, for a welded part. Ids have to stay stable and undo can bring
    /// it back, so it stays in the list.
    #[serde(default)]
    pub removed: bool,
    #[serde(default)]
    pub material: Material,
    /// Can't be clicked in the 3D view, like a Locked part in Studio. Kaye's Baseplate
    /// starts locked, so clicking empty floor still clears the selection.
    #[serde(default)]
    pub locked: bool,
    /// Decals and Textures stuck on its faces.
    #[serde(default)]
    pub decals: Vec<Decal>,
    /// Lights inside it, in a project from before they were objects. See `instances.rs`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lights: Vec<crate::accustomed::Light>,
    /// Its texture is a SurfaceAppearance's, which Roblox shows instead of any shirt or pants.
    /// A plain texture on a body part has the clothes drawn over it.
    #[serde(default)]
    pub surface_appearance: bool,
    /// How see-through its controls have it on the frame showing, see `props.rs`.
    #[serde(skip)]
    pub(crate) faded: Option<f32>,
    /// What held it in the file, noted when its rig was first readied for rigging, so an
    /// export knows which of the file's joints a rigging change replaced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_parent: Option<PartId>,
}

/// A side of a part, as Roblox's `Enum.NormalId` numbers them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Face {
    Right,
    Top,
    Back,
    Left,
    Bottom,
    #[default]
    Front,
}

impl Face {
    pub fn from_roblox(value: u32) -> Face {
        [Face::Right, Face::Top, Face::Back, Face::Left, Face::Bottom, Face::Front].get(value as usize).copied().unwrap_or_default()
    }

    pub fn roblox_value(self) -> u32 {
        self as u32
    }

    pub const ALL: [Face; 6] = [Face::Front, Face::Back, Face::Left, Face::Right, Face::Top, Face::Bottom];

    pub fn label(self) -> &'static str {
        match self {
            Face::Front => "Front",
            Face::Back => "Back",
            Face::Left => "Left",
            Face::Right => "Right",
            Face::Top => "Top",
            Face::Bottom => "Bottom",
        }
    }

    /// The way out of this face, and which ways a picture's right and down run on it,
    /// matching how Roblox lays a Decal on each side.
    pub fn axes(self) -> (Vec3, Vec3, Vec3) {
        match self {
            Face::Front => (Vec3::NEG_Z, Vec3::NEG_X, Vec3::NEG_Y),
            Face::Back => (Vec3::Z, Vec3::X, Vec3::NEG_Y),
            Face::Right => (Vec3::X, Vec3::NEG_Z, Vec3::NEG_Y),
            Face::Left => (Vec3::NEG_X, Vec3::Z, Vec3::NEG_Y),
            Face::Top => (Vec3::Y, Vec3::X, Vec3::Z),
            Face::Bottom => (Vec3::NEG_Y, Vec3::X, Vec3::NEG_Z),
        }
    }
}

/// A Roblox Decal, or a Texture when it repeats.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Decal {
    /// Its picture, as the model names it.
    pub texture: String,
    pub face: Face,
    pub color: [f32; 3],
    pub transparency: f32,
    /// How a Texture repeats. A Decal stretches over the whole face instead.
    pub tiling: Option<Tiling>,
}

impl Decal {
    /// Whether it's the face every new character starts with, by either of its names.
    fn is_classic_smile(&self) -> bool {
        self.tiling.is_none() && (self.texture.to_ascii_lowercase().ends_with("textures/face.png") || crate::rbxmesh::asset_id(&self.texture) == Some(144080495))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tiling {
    pub studs_u: f32,
    pub studs_v: f32,
    pub offset_u: f32,
    pub offset_v: f32,
}

impl Part {
    /// The decals that are drawn. Making a character with a head of its own, such as a dynamic
    /// head, leaves Roblox's classic smile behind on it. Studio draws that over the head's own
    /// face, which nobody wants, so Kaye doesn't.
    pub fn shown_decals(&self) -> impl Iterator<Item = &Decal> {
        let own_face = self.name == "Head" && self.mesh_asset.is_some() && self.texture_asset.is_some();
        self.decals.iter().filter(move |d| !(own_face && d.is_classic_smile()))
    }

    /// Fully transparent parts such as HumanoidRootPart are helpers, not visuals.
    pub fn is_helper(&self) -> bool {
        self.transparency >= 0.999 && self.see_through() >= 0.999
    }

    /// How see-through it is on the frame that's showing.
    pub fn see_through(&self) -> f32 {
        self.faded.unwrap_or(self.transparency)
    }

    /// Whether its faces are flat sides of its box, which is where decals can go.
    pub fn is_box(&self) -> bool {
        self.shape == PartShape::Block
            && self.mesh_asset.is_none()
            && matches!(self.mesh_fit, MeshFit::Size | MeshFit::Built { shape: BuiltShape::Block, .. })
    }

    /// Where the middle of what's drawn sits in the part, and how big it is. A SpecialMesh's
    /// shape scales with the part, except that a classic head stays as round as it's tall,
    /// on the narrower side. That's why a head part 2 studs wide doesn't look it.
    pub fn drawn_box(&self) -> (Vec3, Vec3) {
        match self.mesh_fit {
            MeshFit::Built { shape: BuiltShape::Head, scale, offset } => {
                let round = self.size.x.min(self.size.z);
                (offset, Vec3::new(round, self.size.y, round) * scale)
            }
            MeshFit::Built { scale, offset, .. } => (offset, self.size * scale),
            _ => (Vec3::ZERO, self.size),
        }
    }
}

/// A shape Roblox draws itself, with no mesh file behind it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BuiltShape {
    Head,
    Block,
    Sphere,
    Cylinder,
    Wedge,
    CornerWedge,
}

/// How a mesh sits in its part.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum MeshFit {
    /// A MeshPart, whose Size stretches the mesh's own bounds to fit.
    #[default]
    Size,
    /// A SpecialMesh with a file, which ignores Size and has its own scale and offset.
    Scaled { scale: Vec3, offset: Vec3 },
    /// A SpecialMesh naming one of Roblox's own shapes.
    Built { shape: BuiltShape, scale: Vec3, offset: Vec3 },
}

/// What positions a part each time the pose is evaluated.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Drive {
    /// Not attached to anything earlier in the rig; stays at its file position.
    Root,
    /// Part1 of this bone's joint.
    Bone(BoneId),
    /// Rigidly attached through a Weld, WeldConstraint and so on.
    Rigid { parent: PartId, offset: Xf },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BoneKind {
    Motor6D,
    LegacyMotor,
    AnimationConstraint,
    Skinned,
    Camera,
    IkTarget,
    IkPole,
    IkTop,
    LookTarget,
    /// Holds how strongly a Shake acts, since a camera's own number is its field of view. It
    /// sits on what shakes and isn't drawn.
    Shake,
    /// Holds how strongly a `Mover` acts. Like a
    /// Shake's, it isn't drawn. Trials of 2.1.0 had paths, whose points are read as this.
    #[serde(alias = "PathPoint")]
    Dial,
    /// One of a camera's effects, whose settings are its numbers. See `camera_effects.rs`.
    Effect(crate::camera_effects::CameraEffect),
    /// Stands for Lighting itself, and holds nothing. See `lighting.rs`.
    Lighting,
    /// One of Lighting's settings, in its position.
    LightSetting(crate::lighting::LightSetting),
    /// One setting of a part, a rig or an object, in its position. See `props.rs`.
    Setting(crate::props::Prop),
    /// A shape spawned in Kaye. The bone moves it, and `Bone::part` is what it moves.
    Shape,
    /// A Roblox Attachment, light or effect, with the rest of it in `Bone::object`.
    Instance(crate::instances::Kind),
}

impl BoneKind {
    pub fn label(self) -> &'static str {
        match self {
            BoneKind::Motor6D => "Motor6D",
            BoneKind::LegacyMotor => "Motor",
            BoneKind::AnimationConstraint => "AnimationConstraint",
            BoneKind::Skinned => "Bone",
            BoneKind::Camera => "Camera",
            BoneKind::IkTarget => "IK Target",
            BoneKind::IkPole => "IK Pole",
            BoneKind::IkTop => "IK Top",
            BoneKind::LookTarget => "Look At Target",
            BoneKind::Shake => "Shake",
            BoneKind::Dial => "Modifier",
            BoneKind::Effect(_) => "Camera Effect",
            BoneKind::Lighting | BoneKind::LightSetting(_) => "Lighting",
            BoneKind::Setting(prop) => prop.label(),
            BoneKind::Shape => "Shape",
            BoneKind::Instance(kind) => kind.label(),
        }
    }

    /// A real joint in the rig, as opposed to something Kaye added around it.
    pub fn is_joint(self) -> bool {
        !self.is_control() && !matches!(self, BoneKind::Camera | BoneKind::Shape | BoneKind::Instance(_))
    }

    pub fn is_control(self) -> bool {
        matches!(self, BoneKind::IkTarget | BoneKind::IkPole | BoneKind::IkTop | BoneKind::LookTarget) || self.is_hidden()
    }

    /// Whether each animation has its own of it with Separate Modifiers on. Settings of things
    /// belong to the thing, so those stay whichever animation is playing.
    pub fn comes_with_a_modifier(self) -> bool {
        self.is_control() && !matches!(self, BoneKind::Setting(_) | BoneKind::Effect(_)) && !self.is_lighting()
    }

    pub fn is_lighting(self) -> bool {
        matches!(self, BoneKind::Lighting | BoneKind::LightSetting(_))
    }

    /// A control that's only there for its numbers, so there's nothing of it to see or move.
    pub fn is_hidden(self) -> bool {
        matches!(self, BoneKind::Shake | BoneKind::Dial | BoneKind::Effect(_) | BoneKind::Setting(_)) || self.is_lighting()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum BoneLink {
    Joint {
        part0: PartId,
        part1: PartId,
        c0: Xf,
        c1: Xf,
    },
    Skinned {
        parent_part: Option<PartId>,
        parent_bone: Option<BoneId>,
        local: Xf,
    },
    /// Cameras, IK controls and shapes, which hang from nothing unless told to follow
    /// a bone. `rest` is relative to that bone when there is one.
    Free { rest: Xf, follow: Option<BoneId> },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Bone {
    pub name: String,
    pub kind: BoneKind,
    pub rig: RigId,
    pub link: BoneLink,
    pub parent: Option<BoneId>,
    pub children: Vec<BoneId>,
    /// The animated Transform, relative to `base`.
    pub pose: Xf,
    /// `pose` after IK. This is what actually places the bone.
    #[serde(skip)]
    pub solved: Xf,
    /// One extra animated number: a camera's field of view, an IK target's
    /// influence, or an Unparent modifier's influence.
    pub value: f32,
    /// World frame with no pose applied. Depends only on the bone's ancestors,
    /// and on an Unparent modifier if it has one.
    #[serde(skip)]
    pub base: Xf,
    /// Where the joint itself would put `base`, ignoring Unparent.
    #[serde(skip)]
    pub joint_base: Xf,
    /// World frame with the pose applied. Its origin is the pivot.
    #[serde(skip)]
    pub frame: Xf,
    /// Where the drawn bone ends, in `frame` space.
    pub tail_local: Vec3,
    /// The drawn line to the parent attaches at its tail, not its head. Decided
    /// once at rest, so posing can't make the line jump between the two.
    pub link_to_parent_tail: bool,
    /// Taken out of the scene. Ids have to stay stable and undo can bring it back,
    /// so it stays in the list.
    pub removed: bool,
    /// The turn a Spring has added to `solved`, so posing the bone by hand can leave it out.
    #[serde(skip)]
    pub(crate) swing: Quat,
    /// What a Shake has added to `solved`, under what a Spring has.
    #[serde(skip)]
    pub(crate) shake: Xf,
    /// Has an Unparent, Inherit Rotation or Follow modifier. Set by `evaluate`, so placing a bone
    /// without one doesn't have to look through every modifier.
    #[serde(skip)]
    pub(crate) rebased: bool,
    /// The part this bone carries around, for a spawned shape.
    #[serde(default)]
    pub part: Option<PartId>,
    /// The part a setting is of, or that a light, an effect or an Attachment is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<PartId>,
    /// The joint instance it came from, as its place among everything in the rig's model in
    /// order. None for a joint made in Kaye. See `rigging.rs`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<usize>,
    /// Where it was given to turn around instead of its joint, in `frame` space so it goes
    /// along with the limb. Only drags use it, so it changes no key or export.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pivot: Option<Vec3>,
    /// What a light, an effect or an Attachment holds. Shared, so copying a scene doesn't copy it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<Arc<crate::instances::Object>>,
}

impl Bone {
    pub fn new(name: String, kind: BoneKind, link: BoneLink, parent: Option<BoneId>) -> Self {
        Self {
            name,
            kind,
            rig: 0,
            link,
            parent,
            children: Vec::new(),
            pose: Xf::IDENTITY,
            solved: Xf::IDENTITY,
            value: 1.0,
            base: Xf::IDENTITY,
            joint_base: Xf::IDENTITY,
            frame: Xf::IDENTITY,
            tail_local: Vec3::Y,
            link_to_parent_tail: true,
            removed: false,
            swing: Quat::IDENTITY,
            shake: Xf::IDENTITY,
            rebased: false,
            part: None,
            on: None,
            source: None,
            pivot: None,
            object: None,
        }
    }

    pub fn head(&self) -> Vec3 {
        self.frame.pos
    }

    pub fn tail(&self) -> Vec3 {
        self.frame.point(self.tail_local)
    }

    /// The biggest part of the bone as it's drawn, just past its joint.
    pub fn widest(&self) -> Vec3 {
        self.frame.point(self.tail_local * BONE_WAIST)
    }

    /// The pose that would show as this one, which goes without what a Spring and a Shake add
    /// on top.
    pub(crate) fn posed(&self, shown: Xf) -> Xf {
        self.without(shown, true, true)
    }

    /// `shown` without what a Spring adds, or a Shake, or either.
    pub(crate) fn without(&self, shown: Xf, swing: bool, shake: bool) -> Xf {
        let mut out = shown;
        if swing {
            out.rot *= self.swing.inverse();
        }
        if shake {
            out = Xf::new(out.rot * self.shake.rot.inverse(), out.pos - self.shake.pos);
        }
        Xf::new(out.rot.normalize(), out.pos)
    }

    /// The Transform Roblox needs on the real joint to put the bone where modifiers
    /// did. An export has to write this, not `pose`.
    pub fn output(&self) -> Xf {
        self.joint_base.inverse() * self.frame
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RigKind {
    R6,
    R15,
    Rthro,
    Skinned,
    Custom,
    Static,
    /// Holds one camera, which the outliner shows as a single row.
    Camera,
    /// Holds one spawned shape, also a single row.
    Shape,
    /// Holds Lighting's settings. There's one at most, and it can't be deleted or copied.
    Lighting,
    /// Holds one light, effect or Attachment that's in nothing else, with whatever is in that.
    Object,
}

impl RigKind {
    pub fn label(self) -> &'static str {
        match self {
            RigKind::R6 => "R6",
            RigKind::R15 => "R15",
            RigKind::Rthro => "Rthro",
            RigKind::Skinned => "Skinned",
            RigKind::Custom => "Custom rig",
            RigKind::Static => "Static model",
            RigKind::Camera => "Camera",
            RigKind::Shape => "Shape",
            RigKind::Lighting => "Lighting",
            RigKind::Object => "Object",
        }
    }

    /// One object, not a rig with bones in it.
    pub fn is_single(self) -> bool {
        matches!(self, RigKind::Camera | RigKind::Shape | RigKind::Lighting | RigKind::Object)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Rig {
    pub name: String,
    pub kind: RigKind,
    pub source_file: String,
    pub parts: Vec<PartId>,
    pub bones: Vec<BoneId>,
    pub visible: bool,
    /// The templates of the character's Shirt and Pants.
    #[serde(default)]
    pub shirt: Option<String>,
    #[serde(default)]
    pub pants: Option<String>,
    /// Where the whole rig has been moved to. It's never keyed and never exported in an
    /// animation, since a pose only ever says how a joint turns.
    #[serde(default)]
    pub placement: Xf,
    #[serde(default)]
    pub removed: bool,
    /// The rig as it came, as a `.rbxm`, which a model export writes back out. Projects
    /// saved before Kaye kept this have none.
    #[serde(default, with = "model_bytes", skip_serializing_if = "Option::is_none")]
    pub model: Option<Arc<Vec<u8>>>,
    /// The Workspace folder it's listed in. Folders only sort the list, so nothing moves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<FolderId>,
    /// See-through copies of the rig on the frames around the one showing, see `onion.rs`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub onion: Option<OnionSkin>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sets: Vec<SelectionSet>,
    /// Its attachments and joints have been matched up with the model. See `rigging::prepare`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prepared: bool,
    /// Changed in the Rigging tab, so a Rig export writes its joints, pivots, attachments and
    /// part positions into the model.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rigged: bool,
    /// Its body is drawn with square edges, in place of Roblox's beveled ones. Only how it
    /// looks in Kaye, so it's never exported.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sharp: bool,
    /// How many times as big it's been made since it came in, see `scale.rs`. Everything in it
    /// has its real size already, so this only says what an export has to scale besides.
    #[serde(default = "same_size", skip_serializing_if = "is_same_size")]
    pub scale: f32,
}

fn same_size() -> f32 {
    1.0
}

fn is_same_size(scale: &f32) -> bool {
    *scale == 1.0
}

impl Rig {
    /// Whether it has a body whose edges Sharpen can square off.
    pub fn can_sharpen(&self) -> bool {
        matches!(self.kind, RigKind::R6 | RigKind::R15)
    }
}

/// Some of a rig's bones under a name, so they can all be picked again at once.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SelectionSet {
    pub name: String,
    pub bones: Vec<BoneId>,
}

/// A folder in the Workspace, for keeping rigs, cameras and shapes in order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Folder {
    pub name: String,
    /// The folder this one sits in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<FolderId>,
    /// Deleted. Ids have to stay stable and undo can bring it back, so it stays in the list.
    #[serde(default)]
    pub removed: bool,
}

/// A rig's original model as text, which is far smaller in a project file than a list of
/// numbers. Shared, so copying a scene doesn't copy the model.
mod model_bytes {
    use std::sync::Arc;

    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(model: &Option<Arc<Vec<u8>>>, out: S) -> Result<S::Ok, S::Error> {
        match model {
            Some(bytes) => out.serialize_str(&STANDARD.encode(bytes.as_slice())),
            None => out.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(input: D) -> Result<Option<Arc<Vec<u8>>>, D::Error> {
        let text = Option::<String>::deserialize(input)?;
        text.map(|text| STANDARD.decode(text).map(Arc::new).map_err(serde::de::Error::custom)).transpose()
    }
}

/// The whole scene with no pose applied.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RestPose {
    pub bones: Vec<Xf>,
    pub parts: Vec<Xf>,
}

/// Everything undo has to put back that isn't a pose or a key.
#[derive(Clone, Debug, PartialEq)]
pub struct RigState {
    modifiers: Vec<Modifier>,
    values: Vec<f32>,
    removed: Vec<bool>,
    links: Vec<BoneLink>,
    /// What can be changed about each spawned shape.
    shapes: Vec<(PartId, Vec3, [f32; 3], f32, Material, bool, String)>,
    rig_names: Vec<String>,
    parts_removed: Vec<bool>,
    rigs_removed: Vec<bool>,
    placements: Vec<Xf>,
    folders: Vec<Folder>,
    rig_folders: Vec<Option<FolderId>>,
    onions: Vec<Option<OnionSkin>>,
    sharp: Vec<bool>,
    scales: Vec<f32>,
    /// What scaling changes about a part: its size, its mesh and its pictures.
    builds: Vec<(Vec3, MeshFit, Vec<Decal>, Option<String>)>,
    sets: Vec<Vec<SelectionSet>>,
    /// What rigging changes: what holds each part and where it sits in the file,
    drives: Vec<(Drive, Xf, Option<PartId>)>,
    /// each bone's place in the tree, name and drawn length,
    bone_tree: Vec<(Option<BoneId>, Vec<BoneId>, String, Vec3, bool)>,
    part_order: Vec<PartId>,
    /// each rig's lists and kind,
    rig_lists: Vec<(Vec<PartId>, Vec<BoneId>, RigKind, bool, bool)>,
    /// And what replacing a rig with another changes besides: which kind of joint each bone
    /// is and where it is in the model,
    bone_kinds: Vec<(BoneKind, Option<usize>)>,
    bone_pivots: Vec<Option<Vec3>>,
    /// what a light or an effect is, and the part it's in,
    objects: Vec<(Option<Arc<crate::instances::Object>>, Option<PartId>)>,
    skinned_order: Vec<BoneId>,
    /// each rig's file, its model and its clothes,
    rig_files: Vec<(String, Option<Arc<Vec<u8>>>, Option<String>, Option<String>)>,
    attachments: Vec<Attachment>,
    /// The meshes Kaye keeps, whose weights can be painted.
    meshes: Vec<KeptMesh>,
}

/// The order to place some of a scene in. Parents always come before children.
#[derive(Clone, Debug, Default)]
pub(crate) struct Placement {
    free: Vec<BoneId>,
    parts: Vec<PartId>,
    skinned: Vec<BoneId>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Scene {
    pub parts: Vec<Part>,
    pub bones: Vec<Bone>,
    pub rigs: Vec<Rig>,
    /// Parents always come before children.
    pub part_order: Vec<PartId>,
    pub skinned_order: Vec<BoneId>,
    /// Cameras and IK targets, placed first because nothing moves them.
    pub free_order: Vec<BoneId>,
    pub modifiers: Vec<Modifier>,
    /// The Workspace's folders. Rigs say which one they're in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<Folder>,
    /// Pictures and videos playing along in their own windows, see `reference.rs`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<crate::reference::Reference>,
    /// Sounds playing along on the timeline, see `sound.rs`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sounds: Vec<crate::sound::Sound>,
    /// Roblox Attachments on parts, from the file or added in the Rigging tab.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    /// Meshes and pictures that aren't on Roblox yet, see `models`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub meshes: Vec<KeptMesh>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<KeptPicture>,
    /// Which of those have gone up since.
    #[serde(default, skip_serializing_if = "Sent::is_empty")]
    pub sent: Sent,
    /// Every pose held at rest and modifiers left out, as the Rigging tab shows a rig.
    #[serde(skip)]
    pub at_rest: AtRest,
    /// Nothing shakes, for working out where something should go or how it moves.
    #[serde(skip)]
    pub steady: bool,
    /// Something has a Follow, so placing takes another round.
    #[serde(skip)]
    pub(crate) follows: bool,
    /// What Ragdoll and Spring came to on every frame, see `dynamics.rs`.
    #[serde(skip)]
    pub dynamics: Dynamics,
}

/// Whether a scene shows at rest. A copy never does, so a copy made to export, play or replay
/// the animation can't come out unposed because the Rigging tab was open.
#[derive(Debug, Default)]
pub struct AtRest(
    pub bool,
    /// A bone turned to show what it bends, while its weights are painted.
    pub Option<(BoneId, Quat)>,
);

impl Clone for AtRest {
    fn clone(&self) -> Self {
        AtRest(false, None)
    }
}

/// A Roblox Attachment: a named spot on a part, which accessories and constraints use.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Attachment {
    pub name: String,
    pub part: PartId,
    /// Its CFrame, relative to its part, as Roblox stores it.
    pub local: Xf,
    #[serde(default)]
    pub removed: bool,
    /// Where it is in the rig's model, as for `Bone::source`. None for one made in Kaye.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<usize>,
}

impl Scene {
    /// Runs every frame, so it stops at the first thing it finds instead of counting.
    pub fn is_empty(&self) -> bool {
        !(0..self.parts.len()).any(|p| !self.part_is_removed(p)) && !self.bones.iter().any(|b| b.kind.is_joint() && !b.removed)
    }

    /// Recomputes every world transform from the current poses, then runs modifiers.
    pub fn evaluate(&mut self) {
        // At rest every joint takes no pose, while cameras, shapes and controls stay where
        // their poses put them, since those poses are where they stand.
        let at_rest = self.at_rest.0;
        for bone in &mut self.bones {
            bone.solved = if at_rest && !matches!(bone.link, BoneLink::Free { .. }) { Xf::IDENTITY } else { bone.pose };
            bone.swing = Quat::IDENTITY;
            bone.shake = Xf::IDENTITY;
            bone.rebased = false;
        }
        if at_rest {
            if let Some((bone, turn)) = self.at_rest.1 {
                self.bones[bone].solved.rot = turn;
            }
            self.place_all();
            return;
        }
        for modifier in &self.modifiers {
            if modifiers::rebases(modifier) {
                self.bones[modifier.bone].rebased = true;
            }
        }
        self.follows = self.modifiers.iter().any(|m| m.enabled && movers::follows(m).is_some());
        self.place_all();
        // An Unparent anchor can sit later in the order than the bone that uses it.
        if modifiers::has_anchors(self) {
            self.place_all();
        }
        modifiers::solve(self);
        crate::props::fade_parts(self);
    }

    /// Works out every world transform from `Bone::solved`.
    pub(crate) fn place_all(&mut self) {
        let order = Placement {
            free: std::mem::take(&mut self.free_order),
            parts: std::mem::take(&mut self.part_order),
            skinned: std::mem::take(&mut self.skinned_order),
        };
        self.place(&order);
        // What something follows can be placed after it.
        if self.follows {
            self.place(&order);
        }
        self.free_order = order.free;
        self.part_order = order.parts;
        self.skinned_order = order.skinned;
    }

    /// Each rig's own placing order. Placing just one rig only gives the right answer
    /// when nothing in another rig hangs from it, see `modifiers::crosses_rigs`.
    pub(crate) fn rig_placements(&self) -> Vec<Placement> {
        let mut rigs = vec![Placement::default(); self.rigs.len()];
        for id in &self.free_order {
            rigs[self.bones[*id].rig].free.push(*id);
        }
        for id in &self.part_order {
            rigs[self.parts[*id].rig].parts.push(*id);
        }
        for id in &self.skinned_order {
            rigs[self.bones[*id].rig].skinned.push(*id);
        }
        rigs
    }

    pub(crate) fn place(&mut self, order: &Placement) {
        for &id in &order.free {
            if let BoneLink::Free { rest, follow: None } = self.bones[id].link {
                self.place_bone(id, self.rigs[self.bones[id].rig].placement * rest);
            }
        }
        for &id in &order.parts {
            match self.parts[id].drive {
                Drive::Root => self.parts[id].world = self.rigs[self.parts[id].rig].placement * self.parts[id].file_cframe,
                Drive::Rigid { parent, offset } => {
                    self.parts[id].world = self.parts[parent].world * offset;
                }
                Drive::Bone(b) => {
                    let BoneLink::Joint { part0, c0, c1, .. } = self.bones[b].link else {
                        continue;
                    };
                    self.place_bone(b, self.parts[part0].world * c0);
                    self.parts[id].world = self.bones[b].frame * c1.inverse();
                }
            }
        }
        for &id in &order.skinned {
            let BoneLink::Skinned {
                parent_part,
                parent_bone,
                local,
            } = self.bones[id].link
            else {
                continue;
            };
            let parent = match (parent_bone, parent_part) {
                (Some(b), _) => self.bones[b].frame,
                (None, Some(p)) => self.parts[p].world,
                (None, None) => self.rigs[self.bones[id].rig].placement,
            };
            self.place_bone(id, parent * local);
        }
        // Controls that follow a bone need it placed first, and so does what's in a part.
        for &id in &order.free {
            let b = &mut self.bones[id];
            // Roblox gives a light or an effect that's in something no place of its own.
            if matches!(b.kind, BoneKind::Instance(kind) if kind != crate::instances::Kind::Attachment && self.rigs[b.rig].bones.first() != Some(&id)) {
                b.solved = Xf::IDENTITY;
            }
            match (b.link, b.on) {
                (BoneLink::Free { rest, follow: Some(bone) }, _) => self.place_bone(id, self.bones[bone].frame * rest),
                // What's in a part goes with it.
                (BoneLink::Free { rest, follow: None }, Some(part)) if matches!(b.kind, BoneKind::Instance(_)) => self.place_bone(id, self.parts[part].world * rest),
                _ => {}
            }
        }
        if self.follows {
            for &id in order.free.iter().filter(|id| self.bones[**id].rebased).collect::<Vec<_>>() {
                let joint_base = self.bones[id].joint_base;
                self.place_bone(id, joint_base);
            }
        }
    }

    fn place_bone(&mut self, id: BoneId, joint_base: Xf) {
        let base = modifiers::held_base(self, id, joint_base);
        let bone = &mut self.bones[id];
        bone.joint_base = joint_base;
        bone.base = base;
        bone.frame = base * bone.solved;
        if let Some(part) = bone.part {
            self.parts[part].world = self.bones[id].frame;
        }
    }

    /// Every reference and sound as it lies on the timeline.
    pub fn clips(&self) -> Clips {
        Clips { references: self.references.clone(), sounds: self.sounds.clone() }
    }

    pub fn set_clips(&mut self, clips: Clips) {
        (self.references, self.sounds) = (clips.references, clips.sounds);
    }

    /// The pose that puts a bone at `frame`, given where what it hangs from is now.
    pub fn pose_at(&self, bone: BoneId, frame: Xf) -> Xf {
        self.bones[bone].posed(self.hanging(bone, frame))
    }

    /// `frame` from what a bone hangs from.
    pub(crate) fn hanging(&self, bone: BoneId, frame: Xf) -> Xf {
        let b = &self.bones[bone];
        let mut out = b.base.inverse() * frame;
        if b.rebased && movers::only_turns(self, bone) {
            // What it hangs from turns about it, wherever it is.
            out.pos = b.joint_base.inverse().point(frame.pos);
        }
        out
    }

    /// Moves a bone so its world frame becomes `frame`, then re-evaluates.
    pub fn set_bone_frame(&mut self, bone: BoneId, frame: Xf) {
        let pose = self.pose_at(bone, frame);
        self.set_bone_pose(bone, pose);
    }

    pub fn set_bone_pose(&mut self, bone: BoneId, pose: Xf) {
        self.bones[bone].pose = pose;
        self.evaluate();
    }

    /// Moves a whole rig. Keys and poses don't change, so none of it reaches the animation.
    pub fn set_rig_placement(&mut self, rig: RigId, placement: Xf) {
        self.rigs[rig].placement = placement;
        self.evaluate();
    }

    /// Where a rig's handles go: on the part it stands on, turned the way the rig is.
    pub fn rig_frame(&self, rig: RigId) -> Xf {
        let placement = self.rigs[rig].placement;
        // A camera's rig is its root, which stands where its placement is.
        if self.rigs[rig].kind == RigKind::Camera {
            return placement;
        }
        let standing_on = self.rigs[rig].parts.iter().find(|p| self.parts[**p].drive == Drive::Root);
        let middle = || self.bounds(Some(rig)).map(|(min, max)| (min + max) * 0.5);
        let pos = standing_on.map(|p| self.parts[*p].world.pos).or_else(middle).unwrap_or(placement.pos);
        Xf::new(placement.rot, pos)
    }
    /// The bone a part follows, walking up through rigid attachments.
    pub fn part_owner(&self, mut part: PartId) -> Option<BoneId> {
        for _ in 0..self.parts.len() + 1 {
            match self.parts[part].drive {
                Drive::Root => return None,
                Drive::Bone(b) => return Some(b),
                Drive::Rigid { parent, .. } => part = parent,
            }
        }
        None
    }

    pub fn bone_is_visible(&self, bone: BoneId) -> bool {
        !self.bones[bone].removed && self.rigs[self.bones[bone].rig].visible
    }

    /// The bones of a rig that haven't been taken out.
    pub fn live_bones(&self, rig: RigId) -> Vec<BoneId> {
        self.rigs[rig].bones.iter().copied().filter(|b| !self.bones[*b].removed).collect()
    }

    /// The rig's real joints, leaving out the targets Kaye added.
    pub fn joints(&self, rig: RigId) -> Vec<BoneId> {
        self.live_bones(rig).into_iter().filter(|b| self.bones[*b].kind.is_joint()).collect()
    }

    /// Every camera still in the scene.
    pub fn cameras(&self) -> impl Iterator<Item = BoneId> + '_ {
        (0..self.bones.len()).filter(|b| self.bones[*b].kind == BoneKind::Camera && !self.bones[*b].removed)
    }

    /// Adds something with no joint to a rig. `rest` is where it sits with no pose.
    pub fn add_control(&mut self, name: String, kind: BoneKind, rig: RigId, rest: Xf, value: f32) -> BoneId {
        let id = self.bones.len();
        let rest = self.rigs[rig].placement.inverse() * rest;
        let mut bone = Bone::new(name, kind, BoneLink::Free { rest, follow: None }, None);
        bone.rig = rig;
        bone.value = value;
        bone.tail_local = Vec3::ZERO;
        self.bones.push(bone);
        self.rigs[rig].bones.push(id);
        self.free_order.push(id);
        id
    }

    /// A rig for one object, with nothing in it yet.
    pub(crate) fn add_single(&mut self, name: String, kind: RigKind) -> RigId {
        self.rigs.push(Rig {
            name,
            kind,
            source_file: String::new(),
            parts: Vec::new(),
            bones: Vec::new(),
            visible: true,
            shirt: None,
            pants: None,
            placement: Xf::IDENTITY,
            removed: false,
            model: None,
            folder: None,
            onion: None,
            sets: Vec::new(),
            prepared: false,
            rigged: false,
            sharp: false,
            scale: 1.0,
        });
        self.rigs.len() - 1
    }

    /// Adds a camera at `at`. Its pose is its world position, which is what someone
    /// typing in numbers expects.
    pub fn add_camera(&mut self, at: Xf, fov: f32) -> BoneId {
        let number = self.bones.iter().filter(|b| b.kind == BoneKind::Camera).count() + 1;
        let name = if number == 1 { "Camera".to_string() } else { format!("Camera {number}") };
        let rig = self.add_single(name.clone(), RigKind::Camera);
        let id = self.add_control(name, BoneKind::Camera, rig, Xf::IDENTITY, fov);
        self.bones[id].pose = at;
        // Picks up along the view line, not just at the lens.
        self.bones[id].tail_local = Vec3::new(0.0, 0.0, -1.4);
        id
    }

    /// Spawns a shape in a rig of its own, the way a camera has one. Its pose is its
    /// world position, which is what someone typing in numbers expects.
    pub fn add_shape(&mut self, shape: PartShape, at: Xf, size: Vec3) -> BoneId {
        let same = self.bones.iter().filter(|b| !b.removed).filter_map(|b| b.part).filter(|p| self.parts[*p].shape == shape).count();
        let name = if same == 0 { shape.label().to_string() } else { format!("{} {}", shape.label(), same + 1) };
        let part = self.parts.len();
        let rig = self.add_single(name.clone(), RigKind::Shape);
        self.rigs[rig].parts.push(part);
        let id = self.add_control(name.clone(), BoneKind::Shape, rig, Xf::IDENTITY, 1.0);
        self.bones[id].pose = at;
        self.bones[id].part = Some(part);
        self.parts.push(Part {
            name,
            class: shape.class().to_string(),
            rig,
            size,
            color: DEFAULT_PART_COLOR,
            transparency: 0.0,
            shape,
            mesh_asset: None,
            texture_asset: None,
            mesh_fit: MeshFit::Size,
            file_cframe: Xf::IDENTITY,
            world: at,
            drive: Drive::Bone(id),
            visible: true,
            removed: false,
            material: Material::Plastic,
            locked: false,
            decals: Vec::new(),
            lights: Vec::new(),
            surface_appearance: false,
            file_parent: None,
            faded: None,
        });
        id
    }

    /// Adds Studio's Baseplate, as a shape: the size, color and grid of Studio's Baseplate
    /// template, with its top on the floor, as in a new Studio place. It starts locked, so
    /// clicks pass through it to clear the selection.
    pub fn add_baseplate(&mut self, floor: f32) -> BoneId {
        let size = Vec3::new(2048.0, 16.0, 2048.0);
        let at = Xf::new(Quat::IDENTITY, Vec3::new(0.0, floor - size.y * 0.5, 0.0));
        let grid = Decal {
            texture: crate::materials::BASEPLATE_TEXTURE.to_string(),
            face: Face::Top,
            color: [0.0; 3],
            transparency: 0.8,
            tiling: Some(Tiling { studs_u: 8.0, studs_v: 8.0, offset_u: 0.0, offset_v: 0.0 }),
        };
        let bone = self.add_shape(PartShape::Block, at, size);
        let rig = self.bones[bone].rig;
        let part = self.bones[bone].part.expect("a shape has a part");
        self.rigs[rig].name = "Baseplate".to_string();
        self.bones[bone].name = "Baseplate".to_string();
        let p = &mut self.parts[part];
        (p.name, p.color, p.locked) = ("Baseplate".to_string(), [91.0 / 255.0; 3], true);
        p.decals = vec![grid];
        bone
    }

    /// Adds a folder to the Workspace, inside `parent` when there is one, named so it doesn't
    /// clash with another beside it.
    pub fn add_folder(&mut self, parent: Option<FolderId>) -> FolderId {
        let name = free_name("Folder", |name| self.folders.iter().any(|f| !f.removed && f.parent == parent && f.name == name));
        self.folders.push(Folder { name, parent, removed: false });
        self.folders.len() - 1
    }

    /// Keeps some of a rig's bones as a selection set, and returns its place in the rig's list.
    pub fn add_set(&mut self, rig: RigId, bones: Vec<BoneId>) -> usize {
        let sets = &mut self.rigs[rig].sets;
        let name = free_name("Set", |name| sets.iter().any(|s| s.name == name));
        sets.push(SelectionSet { name, bones });
        sets.len() - 1
    }

    /// The bones a selection set picks, which leaves out any deleted since.
    pub fn set_bones(&self, rig: RigId, set: usize) -> Vec<BoneId> {
        let bones = self.rigs[rig].sets.get(set).map_or(&[][..], |s| &s.bones);
        bones.iter().copied().filter(|b| !self.bones[*b].removed).collect()
    }

    /// Whether a folder is still in the Workspace, which takes every folder it sits in too.
    pub fn folder_is_live(&self, folder: FolderId) -> bool {
        let mut at = Some(folder);
        for _ in 0..=self.folders.len() {
            match at.map(|id| self.folders.get(id)) {
                None => return true,
                Some(Some(f)) if !f.removed => at = f.parent,
                Some(_) => return false,
            }
        }
        false
    }

    /// The folder a rig is listed in, if that folder's still there.
    pub fn rig_folder(&self, rig: RigId) -> Option<FolderId> {
        self.rigs[rig].folder.filter(|f| self.folder_is_live(*f))
    }

    /// Whether `folder` is `within`, or anywhere inside it.
    pub fn folder_is_within(&self, folder: FolderId, within: FolderId) -> bool {
        let mut at = Some(folder);
        for _ in 0..=self.folders.len() {
            match at {
                Some(id) if id == within => return true,
                Some(id) => at = self.folders.get(id).and_then(|f| f.parent),
                None => return false,
            }
        }
        false
    }

    /// Every rig, camera and shape anywhere inside a folder, through the folders in it.
    pub fn rigs_in_folder(&self, folder: FolderId) -> Vec<RigId> {
        (0..self.rigs.len()).filter(|r| !self.rigs[*r].removed && self.rig_folder(*r).is_some_and(|f| self.folder_is_within(f, folder))).collect()
    }

    /// Puts a folder inside another, or at the top with `None`. Returns false for a folder
    /// going inside itself, which would take it out of the Workspace.
    pub fn move_folder(&mut self, folder: FolderId, into: Option<FolderId>) -> bool {
        if into.is_some_and(|parent| self.folder_is_within(parent, folder)) {
            return false;
        }
        self.folders[folder].parent = into;
        true
    }

    pub fn rig_state(&self) -> RigState {
        RigState {
            modifiers: self.modifiers.clone(),
            values: self.bones.iter().map(|b| b.value).collect(),
            removed: self.bones.iter().map(|b| b.removed).collect(),
            links: self.bones.iter().map(|b| b.link).collect(),
            shapes: self
                .bones
                .iter()
                .filter_map(|b| b.part)
                .map(|id| {
                    let part = &self.parts[id];
                    (id, part.size, part.color, part.transparency, part.material, part.locked, part.name.clone())
                })
                .collect(),
            rig_names: self.rigs.iter().map(|r| r.name.clone()).collect(),
            parts_removed: self.parts.iter().map(|p| p.removed).collect(),
            rigs_removed: self.rigs.iter().map(|r| r.removed).collect(),
            placements: self.rigs.iter().map(|r| r.placement).collect(),
            folders: self.folders.clone(),
            rig_folders: self.rigs.iter().map(|r| r.folder).collect(),
            onions: self.rigs.iter().map(|r| r.onion).collect(),
            sharp: self.rigs.iter().map(|r| r.sharp).collect(),
            scales: self.rigs.iter().map(|r| r.scale).collect(),
            builds: self.parts.iter().map(|p| (p.size, p.mesh_fit, p.decals.clone(), p.mesh_asset.clone())).collect(),
            sets: self.rigs.iter().map(|r| r.sets.clone()).collect(),
            drives: self.parts.iter().map(|p| (p.drive, p.file_cframe, p.file_parent)).collect(),
            bone_tree: self.bones.iter().map(|b| (b.parent, b.children.clone(), b.name.clone(), b.tail_local, b.link_to_parent_tail)).collect(),
            part_order: self.part_order.clone(),
            rig_lists: self.rigs.iter().map(|r| (r.parts.clone(), r.bones.clone(), r.kind, r.prepared, r.rigged)).collect(),
            bone_kinds: self.bones.iter().map(|b| (b.kind, b.source)).collect(),
            bone_pivots: self.bones.iter().map(|b| b.pivot).collect(),
            objects: self.bones.iter().map(|b| (b.object.clone(), b.on)).collect(),
            skinned_order: self.skinned_order.clone(),
            rig_files: self.rigs.iter().map(|r| (r.source_file.clone(), r.model.clone(), r.shirt.clone(), r.pants.clone())).collect(),
            attachments: self.attachments.clone(),
            meshes: self.meshes.clone(),
        }
    }

    /// Bones added after this state was taken didn't exist yet, so they go away.
    pub fn restore_rig_state(&mut self, state: &RigState) {
        self.modifiers = state.modifiers.clone();
        for (id, bone) in self.bones.iter_mut().enumerate() {
            bone.removed = state.removed.get(id).copied().unwrap_or(true);
            if let Some(value) = state.values.get(id) {
                bone.value = *value;
            }
            if let Some(link) = state.links.get(id) {
                bone.link = *link;
            }
        }
        for (id, size, color, transparency, material, locked, name) in &state.shapes {
            let part = &mut self.parts[*id];
            part.size = *size;
            part.color = *color;
            part.transparency = *transparency;
            part.material = *material;
            part.locked = *locked;
            part.name.clone_from(name);
        }
        for (id, part) in self.parts.iter_mut().enumerate() {
            part.removed = state.parts_removed.get(id).copied().unwrap_or(true);
        }
        self.folders = state.folders.clone();
        for (id, rig) in self.rigs.iter_mut().enumerate() {
            rig.removed = state.rigs_removed.get(id).copied().unwrap_or(true);
            if let Some(name) = state.rig_names.get(id) {
                rig.name.clone_from(name);
            }
            if let Some(placement) = state.placements.get(id) {
                rig.placement = *placement;
            }
            rig.folder = state.rig_folders.get(id).copied().flatten();
            rig.onion = state.onions.get(id).copied().flatten();
            rig.sharp = state.sharp.get(id).copied().unwrap_or_default();
            rig.scale = state.scales.get(id).copied().unwrap_or(1.0);
            rig.sets = state.sets.get(id).cloned().unwrap_or_default();
        }
        for (part, (size, fit, decals, mesh)) in self.parts.iter_mut().zip(&state.builds) {
            (part.size, part.mesh_fit) = (*size, *fit);
            part.decals.clone_from(decals);
            part.mesh_asset.clone_from(mesh);
        }
        for (part, (drive, file_cframe, file_parent)) in self.parts.iter_mut().zip(&state.drives) {
            (part.drive, part.file_cframe, part.file_parent) = (*drive, *file_cframe, *file_parent);
        }
        for (bone, (parent, children, name, tail, to_tail)) in self.bones.iter_mut().zip(&state.bone_tree) {
            (bone.parent, bone.children, bone.name, bone.tail_local, bone.link_to_parent_tail) = (*parent, children.clone(), name.clone(), *tail, *to_tail);
        }
        // A bone made since, by a Join for one, is gone now, and must let go of bones that
        // have gone back to their old parents, or the tree no longer adds up.
        for bone in self.bones.iter_mut().skip(state.bone_tree.len()) {
            bone.parent = None;
            bone.children.clear();
        }
        for (rig, (parts, bones, kind, prepared, rigged)) in self.rigs.iter_mut().zip(&state.rig_lists) {
            (rig.parts, rig.bones, rig.kind, rig.prepared, rig.rigged) = (parts.clone(), bones.clone(), *kind, *prepared, *rigged);
        }
        for (id, bone) in self.bones.iter_mut().enumerate() {
            bone.pivot = state.bone_pivots.get(id).copied().flatten();
        }
        for (bone, (object, on)) in self.bones.iter_mut().zip(&state.objects) {
            (bone.object, bone.on) = (object.clone(), *on);
        }
        for (bone, (kind, source)) in self.bones.iter_mut().zip(&state.bone_kinds) {
            (bone.kind, bone.source) = (*kind, *source);
        }
        for (rig, (file, model, shirt, pants)) in self.rigs.iter_mut().zip(&state.rig_files) {
            rig.source_file.clone_from(file);
            (rig.model, rig.shirt, rig.pants) = (model.clone(), shirt.clone(), pants.clone());
        }
        // What's come in since keeps its place after the rest, each still after its holder.
        let since = |then: &[usize], now: &[usize]| {
            let known: std::collections::HashSet<usize> = then.iter().copied().collect();
            then.iter().copied().chain(now.iter().copied().filter(|id| !known.contains(id))).collect::<Vec<usize>>()
        };
        self.part_order = since(&state.part_order, &self.part_order);
        self.skinned_order = since(&state.skinned_order, &self.skinned_order);
        self.attachments = state.attachments.clone();
        // One brought in since stays, for a redo.
        for was in &state.meshes {
            if let Some(kept) = self.meshes.iter_mut().find(|k| k.id == was.id) {
                kept.mesh = was.mesh.clone();
            }
        }
    }

    /// Whether a part has gone, on its own or with the bone or rig that carries it.
    pub fn part_is_removed(&self, mut part: PartId) -> bool {
        for _ in 0..self.parts.len() + 1 {
            let p = &self.parts[part];
            if p.removed || self.rigs[p.rig].removed {
                return true;
            }
            match p.drive {
                Drive::Root => return false,
                Drive::Bone(b) => return self.bones[b].removed,
                Drive::Rigid { parent, .. } => part = parent,
            }
        }
        false
    }

    pub fn part_is_visible(&self, part: PartId) -> bool {
        let p = &self.parts[part];
        p.visible && self.rigs[p.rig].visible && !p.is_helper() && p.see_through() < 0.999 && !self.part_is_removed(part)
    }

    /// How many parts are still in the scene. A deleted part stays in the list.
    pub fn live_parts(&self) -> usize {
        (0..self.parts.len()).filter(|p| !self.part_is_removed(*p)).count()
    }

    /// Bounds of what is drawn, optionally limited to one rig.
    pub fn bounds(&self, rig: Option<RigId>) -> Option<(Vec3, Vec3)> {
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        let mut any = false;
        for (id, p) in self.parts.iter().enumerate() {
            // Ground the size of a baseplate would leave everything else a speck, and
            // stretch shadows over a thousand studs.
            let ground = rig.is_none() && (p.locked || p.size.max_element() > GROUND_SIZE);
            if rig.is_some_and(|r| r != p.rig) || !self.part_is_visible(id) || ground {
                continue;
            }
            for corner in BOX_CORNERS {
                let c = p.world.point(corner * p.size * 0.5);
                min = min.min(c);
                max = max.max(c);
            }
            any = true;
        }
        for b in &self.bones {
            if rig.is_some_and(|r| r != b.rig) || !self.rigs[b.rig].visible || !b.kind.is_joint() || b.removed {
                continue;
            }
            for c in [b.head(), b.tail()] {
                min = min.min(c);
                max = max.max(c);
            }
            any = true;
        }
        any.then_some((min, max))
    }

    /// A copy with no pose at all and nothing solving it.
    pub fn at_rest(&self) -> Scene {
        let mut rest = self.clone();
        rest.modifiers.clear();
        rest.bones.iter_mut().for_each(|b| b.pose = Xf::IDENTITY);
        rest.evaluate();
        rest
    }

    /// Where every bone and part sits with no pose at all, which a skinned mesh is
    /// bound to. Costs a whole evaluation, so anyone calling it often should keep it.
    pub fn rest_pose(&self) -> RestPose {
        let rest = self.at_rest();
        RestPose { bones: rest.bones.iter().map(|b| b.frame).collect(), parts: rest.parts.iter().map(|p| p.world).collect() }
    }

    /// Adds another imported scene, shifting its ids to fit after the current ones.
    pub fn append(&mut self, mut other: Scene) {
        let (po, bo, ro) = (self.parts.len(), self.bones.len(), self.rigs.len());
        for p in &mut other.parts {
            p.rig += ro;
            match &mut p.drive {
                Drive::Root => {}
                Drive::Bone(b) => *b += bo,
                Drive::Rigid { parent, .. } => *parent += po,
            }
        }
        for b in &mut other.bones {
            b.rig += ro;
            b.parent = b.parent.map(|x| x + bo);
            b.children.iter_mut().for_each(|c| *c += bo);
            b.on = b.on.map(|x| x + po);
            b.part = b.part.map(|x| x + po);
            if let Some(object) = b.object.as_mut().filter(|o| o.ends.iter().any(Option::is_some)) {
                let object = Arc::make_mut(object);
                object.ends = object.ends.map(|e| e.map(|x| x + bo));
            }
            match &mut b.link {
                BoneLink::Joint { part0, part1, .. } => {
                    *part0 += po;
                    *part1 += po;
                }
                BoneLink::Skinned {
                    parent_part,
                    parent_bone,
                    ..
                } => {
                    *parent_part = parent_part.map(|x| x + po);
                    *parent_bone = parent_bone.map(|x| x + bo);
                }
                BoneLink::Free { follow, .. } => *follow = follow.map(|x| x + bo),
            }
        }
        let fo = self.folders.len();
        for r in &mut other.rigs {
            r.parts.iter_mut().for_each(|x| *x += po);
            r.bones.iter_mut().for_each(|x| *x += bo);
            r.sets.iter_mut().flat_map(|s| &mut s.bones).for_each(|x| *x += bo);
            r.folder = r.folder.map(|x| x + fo);
        }
        for f in &mut other.folders {
            f.parent = f.parent.map(|x| x + fo);
        }
        for p in &mut other.parts {
            p.file_parent = p.file_parent.map(|x| x + po);
        }
        for a in &mut other.attachments {
            a.part += po;
        }
        self.attachments.append(&mut other.attachments);
        self.meshes.append(&mut other.meshes);
        self.pictures.append(&mut other.pictures);
        self.folders.append(&mut other.folders);
        self.parts.append(&mut other.parts);
        self.bones.append(&mut other.bones);
        self.rigs.append(&mut other.rigs);
        self.part_order
            .extend(other.part_order.into_iter().map(|x| x + po));
        self.skinned_order
            .extend(other.skinned_order.into_iter().map(|x| x + bo));
        self.free_order.extend(other.free_order.into_iter().map(|x| x + bo));
    }

    /// Works out where each drawn bone ends. Runs once, on the rest pose.
    pub fn compute_tails(&mut self) {
        let all: Vec<BoneId> = (0..self.bones.len()).collect();
        self.compute_tails_of(&all);
    }

    /// The same, for only some bones. The scene has to be at rest.
    pub(crate) fn compute_tails_of(&mut self, ids: &[BoneId]) {
        for &id in ids {
            let tail = self.rest_tail_world(id);
            let bone = &mut self.bones[id];
            let mut local = bone.frame.inverse().point(tail);
            if local.length() < MIN_BONE_LENGTH {
                local = local.try_normalize().unwrap_or(Vec3::Y) * MIN_BONE_LENGTH;
            }
            bone.tail_local = local;
        }
        for &id in ids {
            if let Some(parent) = self.bones[id].parent {
                let head = self.bones[id].head();
                let (p_head, p_tail) = (self.bones[parent].head(), self.bones[parent].tail());
                // R6 shoulders are exactly as far from the torso bone's head as its tail,
                // so ties have to go one way on purpose, not by rounding noise.
                self.bones[id].link_to_parent_tail = p_tail.distance_squared(head) <= p_head.distance_squared(head) + 1e-3;
            }
        }
    }

    fn rest_tail_world(&self, id: BoneId) -> Vec3 {
        let bone = &self.bones[id];
        let head = bone.head();
        let part = match bone.link {
            BoneLink::Joint { part1, .. } => Some(part1),
            BoneLink::Skinned { .. } | BoneLink::Free { .. } => None,
        };
        let part_extent = part.map_or(0.6, |p| self.parts[p].size.max_element());

        let below: Vec<Vec3> = bone.children.iter().filter(|c| !self.bones[**c].removed).map(|c| self.bones[*c].head()).collect();
        if !below.is_empty() {
            let mean = below.iter().sum::<Vec3>() / below.len() as f32;
            // A hub like a torso has children pulling in opposite directions, so
            // their average lands on the head and tells us nothing.
            if head.distance(mean) > part_extent * 0.25 {
                return mean;
            }
        }
        match part {
            Some(p) => part_far_end(&self.parts[p], head),
            None => {
                let dir = bone
                    .parent
                    .map(|p| self.bones[p].head())
                    .and_then(|p| (head - p).try_normalize())
                    .unwrap_or(Vec3::Y);
                head + dir * 0.4
            }
        }
    }
}

/// `base`, or `base` with the lowest number from 2 up that isn't taken.
pub(crate) fn free_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    let names = std::iter::once(base.to_string()).chain((2..).map(|n| format!("{base} {n}")));
    names.into_iter().find(|name| !taken(name)).unwrap_or_default()
}

pub const MIN_BONE_LENGTH: f32 = 0.2;
/// How big a shape spawned from the Objects tab is on each side, in studs.
pub const SHAPE_SIZE: f32 = 2.0;
/// A new camera's field of view, in degrees, as Studio's.
pub const DEFAULT_FOV: f32 = 70.0;
pub const MAX_FOV: f32 = 120.0;
/// Roblox's Medium stone grey.
const DEFAULT_PART_COLOR: [f32; 3] = [0.64, 0.64, 0.65];

pub(crate) const BOX_CORNERS: [Vec3; 8] = [
    Vec3::new(-1.0, -1.0, -1.0),
    Vec3::new(1.0, -1.0, -1.0),
    Vec3::new(-1.0, 1.0, -1.0),
    Vec3::new(1.0, 1.0, -1.0),
    Vec3::new(-1.0, -1.0, 1.0),
    Vec3::new(1.0, -1.0, 1.0),
    Vec3::new(-1.0, 1.0, 1.0),
    Vec3::new(1.0, 1.0, 1.0),
];

/// The center of the part's face opposite the joint, so a leaf bone runs down a
/// limb instead of cutting out through its side. The axis is whichever the joint
/// sits furthest along, favoring Y because R6 shoulders are offset on X and Y
/// equally and limbs hang vertically. A centered joint points up.
fn part_far_end(part: &Part, head: Vec3) -> Vec3 {
    let local = part.world.inverse().point(head);
    let reach = Vec3::new(local.x.abs(), local.y.abs() * 1.25, local.z.abs());
    let axis = if reach.y >= reach.x && reach.y >= reach.z {
        1
    } else if reach.x >= reach.z {
        0
    } else {
        2
    };
    let sign = if local[axis] > 0.01 { -1.0 } else { 1.0 };
    let mut end = Vec3::ZERO;
    end[axis] = part.size[axis] * 0.5 * sign;
    part.world.point(end)
}
