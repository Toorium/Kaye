//! The R6 and R15 rigs Kaye comes with, so there's something to animate without exporting a
//! rig from Studio first. Once added, one is a rig like any other. No interface code.

use glam::{Quat, Vec3};

use crate::import;
use crate::math::Xf;
use crate::scene::{Drive, RigId, RigKind, Scene, free_name};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Template {
    R6,
    R15,
}

impl Template {
    pub const ALL: [Template; 2] = [Template::R6, Template::R15];

    /// What the first one added is called.
    pub fn name(self) -> &'static str {
        match self {
            Template::R6 => "R6",
            Template::R15 => "R15",
        }
    }

    /// The kinds of rig with the same bones.
    pub fn kinds(self) -> &'static [RigKind] {
        match self {
            Template::R6 => &[RigKind::R6],
            Template::R15 => &[RigKind::R15, RigKind::Rthro],
        }
    }

    /// The whole rig from the front, as a .png with nothing behind it.
    pub fn picture(self) -> &'static [u8] {
        match self {
            Template::R6 => include_bytes!("../assets/rigs/R6.png"),
            Template::R15 => include_bytes!("../assets/rigs/R15.png"),
        }
    }

    fn file(self) -> &'static [u8] {
        match self {
            Template::R6 => include_bytes!("../assets/rigs/R6.rbxm"),
            Template::R15 => include_bytes!("../assets/rigs/R15.rbxm"),
        }
    }

    /// Just the rig, as importing its file would give it.
    pub fn scene(self) -> Scene {
        let mut scene = import::import_bytes(self.file(), self.name()).expect("the rigs built into Kaye open").scene;
        scene.evaluate();
        scene
    }

    pub fn open(self) -> Standing {
        let scene = self.scene();
        let (min, max) = scene.bounds(None).expect("they have parts");
        let root = root_frame(&scene, 0).expect("they stand on a part");
        Standing { template: self, base: Vec3::new(root.pos.x, min.y, root.pos.z), facing: facing(root).unwrap_or(0.0), size: max - min, scene }
    }
}

/// A template rig on its own, ready to be put somewhere.
pub struct Standing {
    template: Template,
    scene: Scene,
    /// The spot it stands on in its file, and the way it faces there.
    base: Vec3,
    facing: f32,
    pub size: Vec3,
}

impl Standing {
    /// Adds the rig with its feet on `spot`, facing the way the rigs already there do.
    pub fn add_to(self, scene: &mut Scene, spot: Vec3) -> RigId {
        let id = scene.rigs.len();
        let others = (0..id).filter(|r| !scene.rigs[*r].removed && !scene.rigs[*r].kind.is_single());
        let way = others.filter_map(|r| facing(root_frame(scene, r)?)).next_back().unwrap_or(0.0);
        let name = free_name(self.template.name(), |name| scene.rigs.iter().any(|r| !r.removed && r.name == name));
        scene.append(self.scene);
        let turn = Quat::from_rotation_y(way - self.facing);
        scene.rigs[id].name = name;
        scene.rigs[id].placement = Xf::new(turn, spot - turn * self.base);
        scene.evaluate();
        id
    }
}

/// Where the part a rig stands on is.
fn root_frame(scene: &Scene, rig: RigId) -> Option<Xf> {
    scene.rigs[rig].parts.iter().find(|p| scene.parts[**p].drive == Drive::Root).map(|p| scene.parts[*p].world)
}

/// How far something is turned around from facing -Z, as a Roblox character's front does.
/// Something lying flat faces no way at all.
fn facing(at: Xf) -> Option<f32> {
    let front = at.rot * Vec3::NEG_Z;
    (front.x.hypot(front.z) > 0.1).then(|| (-front.x).atan2(-front.z))
}
