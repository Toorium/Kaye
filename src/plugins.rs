//! Luau plugins, so other people can extend Kaye. Like the rig logic, this has no
//! interface code, and plugins call the same operations the interface does.
//!
//! A plugin is a `.luau` or `.lua` file in the plugins folder. Loading one runs it, and
//! it registers commands with `kaye.command`. The interface has no menu for them since the
//! redesign, so for now only the tests load any.
//! Luau has no file or network access, and the sandbox keeps plugins from changing the
//! language under each other. The time limit is there so a loop that never ends only
//! costs a message, and doesn't freeze someone's work.
//!
//! While a command runs, it owns the `Workspace`, which is the app's own scene and keys
//! handed over for the moment. The app makes the whole run one undo step. An AI app's
//! calls work on a `Workspace` the same way, see `mcp`, so both share its operations.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use glam::{EulerRot, Quat, Vec3};
use mlua::{Error, Function, Lua, RegistryKey, Table, VmState};

use crate::animation::{ALL_CHANNELS, Animation, EaseDirection, EaseStyle, FrameNumber, LAST_FRAME, angles_near};
use crate::math::Xf;
use crate::modifiers::{self, ModifierKind};
use crate::posing;
use crate::scene::{BoneId, RigId, Scene};

/// How long one command, or one file loading, gets.
const TIME_LIMIT: Duration = Duration::from_secs(5);

/// What a running command works on.
#[derive(Default)]
pub struct Workspace {
    pub scene: Scene,
    pub animation: Animation,
    pub selected: Vec<BoneId>,
    pub rig: Option<RigId>,
    pub frame: FrameNumber,
    /// Anything the command wanted to say.
    pub messages: Vec<String>,
    /// Where the floor is, which things spawned land on.
    pub floor: f32,
    /// Where the 3D view looks from, which a new camera starts at.
    pub camera: Xf,
}

/// A pose as six numbers: how far the joint has moved, in studs, then how it's turned, in
/// degrees about its own X, Y and Z axes, applied in that order.
pub fn pose_numbers(pose: Xf) -> [f32; 6] {
    let angles = angles_near(pose.rot, [0.0; 3]);
    [pose.pos.x, pose.pos.y, pose.pos.z, angles[0], angles[1], angles[2]]
}

/// Six numbers as a pose, see `pose_numbers`. Any left out stay as they are in `current`.
pub fn numbers_pose(numbers: [Option<f32>; 6], current: Xf) -> Xf {
    let kept = pose_numbers(current);
    let n: [f32; 6] = std::array::from_fn(|i| numbers[i].unwrap_or(kept[i]));
    let rot = Quat::from_euler(EulerRot::XYZ, n[3].to_radians(), n[4].to_radians(), n[5].to_radians()).normalize();
    Xf::new(rot, Vec3::new(n[0], n[1], n[2]))
}

impl Workspace {
    /// A bone that's still in the scene.
    pub fn live_bone(&self, id: BoneId) -> Result<BoneId, String> {
        match self.scene.bones.get(id) {
            Some(bone) if !bone.removed => Ok(id),
            _ => Err(format!("there's no bone {id}")),
        }
    }

    fn bone(&self, id: BoneId) -> Result<BoneId, Error> {
        self.live_bone(id).map_err(Error::runtime)
    }

    /// Poses everything for the frame the workspace is on.
    pub fn show(&mut self) {
        self.animation.apply(&mut self.scene, self.frame as f32);
    }

    pub fn set_pose(&mut self, bone: BoneId, pose: Xf) {
        self.scene.set_bone_pose(bone, pose);
    }

    /// Keys a bone as it's posed now, on the workspace's frame, as Insert Keyframe does.
    pub fn set_key(&mut self, bone: BoneId) {
        let b = &self.scene.bones[bone];
        let (rig, pose, value, frame) = (b.rig, b.pose, b.value, self.frame);
        self.animation.key_shown(bone, frame, pose, value);
        self.animation.close_loop(rig, bone, frame, ALL_CHANNELS);
    }

    /// Takes a bone's key off the workspace's frame, and says whether it had one.
    pub fn delete_key(&mut self, bone: BoneId) -> bool {
        let had = self.animation.key_at(bone, self.frame).is_some();
        self.animation.remove_key(bone, self.frame);
        if had {
            self.show();
        }
        had
    }

    /// Goes to a frame, posing everything for it.
    pub fn set_frame(&mut self, frame: FrameNumber) {
        self.frame = frame;
        self.show();
    }

    /// Mirrors these bones' poses across the rig, as Mirror Pose does: each pose lands on
    /// the bone on the other side. Gives the bones that took a pose.
    pub fn mirror(&mut self, bones: &[BoneId]) -> Vec<BoneId> {
        let poses = posing::mirror_pose(&self.scene, bones);
        for (bone, pose) in &poses {
            self.scene.bones[*bone].pose = *pose;
        }
        self.scene.evaluate();
        poses.into_iter().map(|(bone, _)| bone).collect()
    }

    /// Changes how these keys move on to the next one. A direction only matters to the
    /// styles that have one, and leaving it out keeps each key's own.
    pub fn set_easing(&mut self, keys: &[(BoneId, FrameNumber)], style: EaseStyle, direction: Option<EaseDirection>) {
        for (bone, frame) in keys {
            if let Some(key) = self.animation.tracks.get_mut(bone).and_then(|t| t.keys.iter_mut().find(|k| k.frame == *frame)) {
                key.easing.style = style;
                if let Some(direction) = direction {
                    key.easing.direction = direction;
                }
            }
        }
        self.show();
    }

    /// Changes the range, frame rate and looping of the animation showing, the way the
    /// timeline's fields do. Anything left out stays as it is.
    pub fn set_range(&mut self, start: Option<FrameNumber>, end: Option<FrameNumber>, fps: Option<f32>, looping: Option<bool>) -> Result<(), String> {
        let (start, end) = (start.unwrap_or(self.animation.start), end.unwrap_or(self.animation.end));
        if start.abs() > LAST_FRAME || end.abs() > LAST_FRAME {
            return Err(format!("Frames go from {} to {LAST_FRAME}.", -LAST_FRAME));
        }
        if end <= start {
            return Err(format!("The end, {end}, has to come after the start, {start}."));
        }
        if let Some(fps) = fps.filter(|f| !(1.0..=240.0).contains(&f.round())) {
            return Err(format!("A frame rate of {fps} won't do. It goes from 1 to 240."));
        }
        self.animation.start = start;
        self.animation.end = end;
        if let Some(fps) = fps {
            self.animation.fps = fps.round();
        }
        if let Some(looping) = looping {
            self.animation.looping = looping;
        }
        self.animation.store_range();
        self.show();
        Ok(())
    }

    /// Adds an empty animation to a rig and goes on to it, as New Animation does. Gives
    /// where it went in `Animation::clips`.
    pub fn add_animation(&mut self, rig: RigId, name: Option<&str>) -> usize {
        self.animation.store_range();
        let clip = self.animation.add_clip(rig);
        if let Some(name) = name {
            self.animation.clips[clip].name = self.animation.unused_clip_name(rig, name, Some(clip));
        }
        self.switch_animation(clip);
        clip
    }

    /// Renames an animation. A name another of its rig's animations has gets a number, as
    /// Roblox goes by name. Gives the name it ended up with.
    pub fn rename_animation(&mut self, clip: usize, name: &str) -> String {
        let rig = self.animation.clips[clip].rig;
        let name = self.animation.unused_clip_name(rig, name, Some(clip));
        self.animation.clips[clip].name = name.clone();
        name
    }

    /// Makes this the animation its rig plays, and the one showing.
    pub fn switch_animation(&mut self, clip: usize) {
        let rig = self.animation.clips[clip].rig;
        if self.animation.active_clip(rig) != Some(clip) {
            self.animation.store_range();
            self.animation.switch_clip(&mut self.scene, clip);
            self.animation.rest_unkeyed(&mut self.scene, rig);
        }
        // A camera or shape doesn't take over the range, see `KayeApp::sync_animations`.
        if !self.scene.rigs[rig].kind.is_single() {
            self.animation.show_clip(clip);
        }
        self.show();
    }

    /// Adds IK ending at this bone, as the Modifiers tab does. Gives the target that leads
    /// it now, or nothing if the bone has IK already.
    pub fn add_ik(&mut self, bone: BoneId) -> Option<BoneId> {
        if self.scene.modifiers.iter().any(|m| m.bone == bone && matches!(m.kind, ModifierKind::Ik(_))) {
            return None;
        }
        let target = modifiers::add_ik(&mut self.scene, bone);
        self.show();
        Some(target)
    }

    /// Turns what these modifiers do into keys on every frame, and takes them off, as
    /// Bake to Keys does.
    pub fn bake(&mut self, modifiers: &[usize]) {
        posing::bake(&mut self.scene, &mut self.animation, modifiers);
        self.show();
    }
}

struct Command {
    name: String,
    function: RegistryKey,
}

pub struct Plugins {
    lua: Lua,
    workspace: Rc<RefCell<Workspace>>,
    commands: Rc<RefCell<Vec<Command>>>,
    deadline: Rc<Cell<Instant>>,
}

/// The names of `pose_numbers`, as plugins and AI apps see them.
pub const POSE_NAMES: [&str; 6] = ["x", "y", "z", "rx", "ry", "rz"];

fn pose_table(lua: &Lua, pose: Xf) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    for (name, number) in POSE_NAMES.iter().zip(pose_numbers(pose)) {
        table.set(*name, number)?;
    }
    Ok(table)
}

/// A table of numbers as a pose. Anything left out stays as it is in `current`.
fn table_pose(table: &Table, current: Xf) -> mlua::Result<Xf> {
    let mut numbers = [None; 6];
    for (number, name) in numbers.iter_mut().zip(POSE_NAMES) {
        *number = table.get::<Option<f32>>(name)?;
    }
    Ok(numbers_pose(numbers, current))
}

impl Plugins {
    pub fn new() -> mlua::Result<Self> {
        let lua = Lua::new();
        let workspace = Rc::new(RefCell::new(Workspace::default()));
        let commands = Rc::new(RefCell::new(Vec::new()));
        let deadline = Rc::new(Cell::new(Instant::now()));
        let plugins = Self { lua, workspace, commands, deadline };
        plugins.install()?;
        Ok(plugins)
    }

    fn install(&self) -> mlua::Result<()> {
        let lua = &self.lua;
        let kaye = lua.create_table()?;
        let commands = self.commands.clone();
        kaye.set(
            "command",
            lua.create_function(move |lua, (name, function): (String, Function)| {
                let function = lua.create_registry_value(function)?;
                commands.borrow_mut().push(Command { name, function });
                Ok(())
            })?,
        )?;
        let ws = self.workspace.clone();
        kaye.set("selected", lua.create_function(move |_, ()| Ok(ws.borrow().selected.clone()))?)?;
        let ws = self.workspace.clone();
        kaye.set(
            "bones",
            lua.create_function(move |_, ()| {
                let ws = ws.borrow();
                Ok(ws.rig.map_or_else(Vec::new, |rig| ws.scene.joints(rig)))
            })?,
        )?;
        let ws = self.workspace.clone();
        kaye.set(
            "findBone",
            lua.create_function(move |_, name: String| {
                let ws = ws.borrow();
                let Some(rig) = ws.rig else {
                    return Ok(None);
                };
                Ok(ws.scene.live_bones(rig).into_iter().find(|b| ws.scene.bones[*b].name == name))
            })?,
        )?;
        let ws = self.workspace.clone();
        kaye.set(
            "boneName",
            lua.create_function(move |_, bone: BoneId| {
                let ws = ws.borrow();
                Ok(ws.scene.bones[ws.bone(bone)?].name.clone())
            })?,
        )?;
        let ws = self.workspace.clone();
        kaye.set(
            "getPose",
            lua.create_function(move |lua, bone: BoneId| {
                let ws = ws.borrow();
                pose_table(lua, ws.scene.bones[ws.bone(bone)?].pose)
            })?,
        )?;
        let ws = self.workspace.clone();
        kaye.set(
            "setPose",
            lua.create_function(move |_, (bone, pose): (BoneId, Table)| {
                let mut ws = ws.borrow_mut();
                let bone = ws.bone(bone)?;
                let pose = table_pose(&pose, ws.scene.bones[bone].pose)?;
                ws.set_pose(bone, pose);
                Ok(())
            })?,
        )?;
        let ws = self.workspace.clone();
        kaye.set(
            "setKey",
            lua.create_function(move |_, bone: BoneId| {
                let mut ws = ws.borrow_mut();
                let bone = ws.bone(bone)?;
                ws.set_key(bone);
                Ok(())
            })?,
        )?;
        let ws = self.workspace.clone();
        kaye.set("getFrame", lua.create_function(move |_, ()| Ok(ws.borrow().frame))?)?;
        let ws = self.workspace.clone();
        kaye.set(
            "setFrame",
            lua.create_function(move |_, frame: FrameNumber| {
                ws.borrow_mut().set_frame(frame);
                Ok(())
            })?,
        )?;
        let ws = self.workspace.clone();
        kaye.set(
            "getRange",
            lua.create_function(move |_, ()| {
                let ws = ws.borrow();
                Ok((ws.animation.start, ws.animation.end))
            })?,
        )?;
        let ws = self.workspace.clone();
        kaye.set(
            "mirror",
            lua.create_function(move |_, bones: Vec<BoneId>| {
                let mut ws = ws.borrow_mut();
                for bone in &bones {
                    ws.bone(*bone)?;
                }
                ws.mirror(&bones);
                Ok(())
            })?,
        )?;
        let ws = self.workspace.clone();
        kaye.set(
            "message",
            lua.create_function(move |_, text: String| {
                ws.borrow_mut().messages.push(text);
                Ok(())
            })?,
        )?;
        lua.globals().set("kaye", kaye)?;
        let deadline = self.deadline.clone();
        lua.set_interrupt(move |_| {
            if Instant::now() > deadline.get() {
                return Err(Error::runtime("it took too long and was stopped"));
            }
            Ok(VmState::Continue)
        });
        // mlua always adds a require that reads files, which a plugin must not have.
        lua.globals().raw_remove("require")?;
        lua.sandbox(true)
    }

    /// Runs one plugin file, which is how its commands get registered.
    pub fn load_source(&mut self, name: &str, source: &str) -> Result<(), String> {
        self.deadline.set(Instant::now() + TIME_LIMIT);
        self.lua.load(source).set_name(format!("@{name}")).exec().map_err(|e| format!("{name}: {e}"))
    }

    /// Loads every plugin in a folder, in name order. A plugin that fails doesn't stop
    /// the others, and each failure comes back to be shown.
    pub fn load_folder(&mut self, folder: &Path) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(folder) else {
            return Vec::new();
        };
        let mut files: Vec<_> = entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("luau") || e.eq_ignore_ascii_case("lua"))).collect();
        files.sort();
        let mut failures = Vec::new();
        for file in files {
            let name = file.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let loaded = std::fs::read_to_string(&file).map_err(|e| format!("{name}: {e}")).and_then(|source| self.load_source(&name, &source));
            failures.extend(loaded.err());
        }
        failures
    }

    pub fn command_names(&self) -> Vec<String> {
        self.commands.borrow().iter().map(|c| c.name.clone()).collect()
    }

    /// Hands the workspace to a command, and gets it back with what it did and any
    /// error. Whatever it finished before an error stays in the workspace, so the caller
    /// decides whether to keep it.
    pub fn run(&mut self, command: usize, workspace: Workspace) -> (Workspace, Result<(), String>) {
        *self.workspace.borrow_mut() = workspace;
        self.deadline.set(Instant::now() + TIME_LIMIT);
        let commands = self.commands.borrow();
        let result = match commands.get(command) {
            Some(command) => self.lua.registry_value::<Function>(&command.function).and_then(|f| f.call::<()>(())).map_err(|e| format!("{}: {e}", command.name)),
            None => Err("That command is gone.".to_string()),
        };
        drop(commands);
        (self.workspace.take(), result)
    }
}
