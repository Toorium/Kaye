//! The tools an AI app can call, and what each does to a plugin `Workspace`. The bridge
//! lists them from here and the window runs them, see `mcp`. Anything a tool is told that
//! doesn't fit, such as a bone the rig hasn't got, comes back as a plain message saying
//! what would fit, before anything has changed.

use std::path::{Path, PathBuf};

use glam::Vec3;
use serde_json::{Map, Value, json};

use crate::animation::{EaseDirection, EaseStyle, FrameNumber, LAST_FRAME};
use crate::camera::ViewPreset;
use crate::export::{self, Pack};
use crate::modifiers::ModifierKind;
use crate::plugins::{POSE_NAMES, Workspace, numbers_pose, pose_numbers};
use crate::posing;
use crate::project;
use crate::scene::{BoneId, RigId, Scene};

pub type Args = Map<String, Value>;

/// What a tool does, which decides how the window runs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Only looks.
    Look,
    /// Changes the work, as one undo step.
    Change,
    /// Writes a file. The owner is asked before one is replaced.
    Write,
}

pub struct Spec {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub kind: Kind,
    /// A JSON Schema for its arguments.
    pub schema: Value,
}

/// What's left for the window once a tool has run.
#[derive(Debug)]
pub enum Outcome {
    /// Done, and this is what to say.
    Done(String),
    /// Save the project here.
    Save(PathBuf),
    Export(Export),
    Picture(Picture),
}

#[derive(Debug)]
pub struct Export {
    pub rig: RigId,
    pub path: PathBuf,
    pub pack: Pack,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// Turned with the rig, so Front faces it whichever way it stands.
    Preset(ViewPreset),
    /// From in front and to the side, a little above, as Kaye starts out.
    ThreeQuarter,
    /// The owner's own view.
    Current,
}

#[derive(Debug)]
pub struct Picture {
    pub rig: RigId,
    pub frame: FrameNumber,
    pub view: View,
    /// The longer side, in pixels.
    pub size: u32,
}

pub const PICTURE_SIZE: u32 = 768;
const SMALLEST_PICTURE: f64 = 256.0;
const BIGGEST_PICTURE: f64 = 1536.0;

/// Shown to the AI app once, when it connects.
pub const INSTRUCTIONS: &str = "Kaye is an animation tool for Roblox rigs, made to work like Blender. These tools work in the Kaye window open on this computer, which its owner is watching. Each change is one undo step there, so the owner can take back anything with Ctrl+Z. Start with get_scene, then list_bones for the rig. A pose is measured from rest, in each joint's own axes: x, y and z move it in studs, and rx, ry and rz turn it in degrees, X first. list_bones says which way each axis points on the character. Look at your work with view_picture.";

const RIG: &str = "The rig's name, as get_scene lists it. Leave it out for the rig in focus in Kaye. Naming a rig puts it in focus.";
const BONES: &str = "Bone names, as list_bones gives them. A part's name, such as LeftUpperArm, stands for the joint that moves it.";
const FRAME: &str = "The frame, a whole number. Kaye goes there first, as clicking the timeline would. Leave it out for the frame showing.";
const KEY: &str = "Whether to key what changed on the frame. True unless set to false.";
const STYLES: [&str; 13] = ["Bezier", "Linear", "Constant", "Sine", "Quad", "Cubic", "Quart", "Quint", "Expo", "Circ", "Back", "Elastic", "Bounce"];

fn schema(properties: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": properties, "required": required })
}

/// Every tool, in the order an AI app lists them.
pub fn specs() -> Vec<Spec> {
    let rig = json!({ "type": "string", "description": RIG });
    let bones = json!({ "type": "array", "items": { "type": "string" }, "description": BONES });
    let frame = json!({ "type": "integer", "description": FRAME });
    let key = json!({ "type": "boolean", "description": KEY });
    let number = |description: &str| json!({ "type": "number", "description": description });
    vec![
        Spec {
            name: "get_scene",
            title: "Get scene",
            description: "See what's open in Kaye: each rig with its kind, joints and animations, which animation it plays and that one's range, plus the frame showing, the frame rate, the rig in focus and the project file. Start here.",
            kind: Kind::Look,
            schema: schema(json!({}), &[]),
        },
        Spec {
            name: "list_bones",
            title: "List bones",
            description: "List a rig's bones: each one's kind, parent, where it is now, the frames it has keys on, its modifiers, and which way its X, Y and Z axes point on the character at rest (right, left, up, down, forward or back, or numbers along those when slanted). Poses turn about these axes.",
            kind: Kind::Look,
            schema: schema(json!({ "rig": rig }), &[]),
        },
        Spec {
            name: "get_pose",
            title: "Get pose",
            description: "Read bones' poses, measured from rest in each joint's own axes: x, y and z are how far it has moved, in studs, and rx, ry and rz its turn in degrees about X, then Y, then Z. Also says whether each bone has a key on that frame. Reading another frame doesn't move Kaye's frame. Leave bones out for the whole rig.",
            kind: Kind::Look,
            schema: schema(json!({ "rig": rig, "bones": bones, "frame": { "type": "integer", "description": "The frame to read. Leave it out for the frame showing." } }), &[]),
        },
        Spec {
            name: "set_pose",
            title: "Set pose",
            description: "Pose bones, and key them unless key is false. Each pose names a bone and any of x, y and z (studs) and rx, ry and rz (degrees), measured from rest in the joint's own axes, as get_pose gives them. Anything left out stays as it is. A positive turn goes counterclockwise when the axis points at you. list_bones says which way each axis points.",
            kind: Kind::Change,
            schema: schema(
                json!({
                    "rig": rig,
                    "frame": frame,
                    "key": key,
                    "poses": {
                        "type": "array",
                        "description": "One pose for each bone, such as {\"bone\": \"LeftShoulder\", \"rx\": 60}.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "bone": { "type": "string", "description": BONES },
                                "x": number("Studs along the joint's X axis, from rest."),
                                "y": number("Studs along the joint's Y axis, from rest."),
                                "z": number("Studs along the joint's Z axis, from rest."),
                                "rx": number("Degrees about the joint's X axis, from rest."),
                                "ry": number("Degrees about the joint's Y axis, from rest."),
                                "rz": number("Degrees about the joint's Z axis, from rest."),
                            },
                            "required": ["bone"],
                        },
                    },
                }),
                &["poses"],
            ),
        },
        Spec {
            name: "insert_key",
            title: "Insert key",
            description: "Key bones as they're posed now, as Insert Keyframe does. Leave bones out to key every bone of the rig.",
            kind: Kind::Change,
            schema: schema(json!({ "rig": rig, "bones": bones, "frame": frame }), &[]),
        },
        Spec {
            name: "delete_key",
            title: "Delete key",
            description: "Take bones' keys off a frame. Leave bones out for every bone of the rig.",
            kind: Kind::Change,
            schema: schema(json!({ "rig": rig, "bones": bones, "frame": frame }), &[]),
        },
        Spec {
            name: "set_easing",
            title: "Set easing",
            description: "Change how keys move on to the next key. Bezier is Kaye's smooth default, Linear moves evenly and Constant holds until the next key. Sine, Quad, Cubic, Quart, Quint, Expo, Circ, Back, Elastic and Bounce also take a direction, as in Roblox. Leave frame out to change every key of the bones, and bones out for the whole rig.",
            kind: Kind::Change,
            schema: schema(
                json!({
                    "rig": rig,
                    "bones": bones,
                    "frame": { "type": "integer", "description": "Only the keys on this frame. Leave it out for all of the bones' keys." },
                    "style": { "type": "string", "enum": STYLES },
                    "direction": { "type": "string", "enum": ["In", "Out", "InOut"], "description": "Leave it out to keep each key's own." },
                }),
                &["style"],
            ),
        },
        Spec {
            name: "go_to_frame",
            title: "Go to frame",
            description: "Show a frame in Kaye, posing everything for it.",
            kind: Kind::Change,
            schema: schema(json!({ "frame": { "type": "integer", "description": "A whole number." } }), &["frame"]),
        },
        Spec {
            name: "set_range",
            title: "Set range",
            description: "Set the start and end frames of the animation a rig plays, the frame rate, and whether it loops. Anything left out stays as it is.",
            kind: Kind::Change,
            schema: schema(
                json!({
                    "rig": rig,
                    "start": { "type": "integer" },
                    "end": { "type": "integer" },
                    "fps": { "type": "number", "description": "Frames a second, from 1 to 240." },
                    "looping": { "type": "boolean" },
                }),
                &[],
            ),
        },
        Spec {
            name: "add_animation",
            title: "Add animation",
            description: "Add an empty animation to a rig and switch to it. A rig can have any number of animations, and all of them export.",
            kind: Kind::Change,
            schema: schema(json!({ "rig": rig, "name": { "type": "string" } }), &[]),
        },
        Spec {
            name: "rename_animation",
            title: "Rename animation",
            description: "Rename one of a rig's animations: the one it plays, unless animation names another.",
            kind: Kind::Change,
            schema: schema(json!({ "rig": rig, "animation": { "type": "string", "description": "Its name now." }, "name": { "type": "string", "description": "The new name." } }), &["name"]),
        },
        Spec {
            name: "switch_animation",
            title: "Switch animation",
            description: "Make one of a rig's animations the one it plays and the one showing.",
            kind: Kind::Change,
            schema: schema(json!({ "rig": rig, "animation": { "type": "string" } }), &["animation"]),
        },
        Spec {
            name: "mirror_pose",
            title: "Mirror pose",
            description: "Mirror bones' poses across the rig, as Mirror Pose does. Each named bone's pose lands on the bone on the other side, so naming one arm copies it across and naming both swaps them. Leave bones out to flip the whole pose. What changes is keyed unless key is false.",
            kind: Kind::Change,
            schema: schema(json!({ "rig": rig, "bones": bones, "frame": frame, "key": key }), &[]),
        },
        Spec {
            name: "add_ik",
            title: "Add IK",
            description: "Add IK to the limb ending at a bone, such as LeftWrist or RightAnkle, as the Modifiers tab does. This adds a target named after the bone, such as \"LeftWrist IK\": pose and key the target with set_pose to move the limb. list_bones says which way the target's axes point.",
            kind: Kind::Change,
            schema: schema(json!({ "rig": rig, "bone": { "type": "string", "description": BONES } }), &["bone"]),
        },
        Spec {
            name: "bake_ik",
            title: "Bake IK",
            description: "Turn IK into plain keys on every frame of the rig's animation, then take the IK off, as Bake to Keys does. Name the bones the IK ends at, or leave bones out for all of the rig's IK.",
            kind: Kind::Change,
            schema: schema(json!({ "rig": rig, "bones": bones }), &[]),
        },
        Spec {
            name: "save_project",
            title: "Save project",
            description: "Save the project to its file, or to path, a full path ending in .kaye. Saving to another path makes that the project's file, as Save As does. Kaye asks its owner before replacing a file that was already there, once for each file.",
            kind: Kind::Write,
            schema: schema(json!({ "path": { "type": "string" } }), &[]),
        },
        Spec {
            name: "export_rbxm",
            title: "Export .rbxm",
            description: "Export a rig for Roblox as a .rbxm file. what is \"rig\" for the rig's model with all its animations in its AnimSaves (the default), \"animations\" for a KeyframeSequence of each animation, or \"animation\" for the one it plays. Kaye asks its owner before replacing a file that was already there, once for each file.",
            kind: Kind::Write,
            schema: schema(
                json!({
                    "rig": rig,
                    "path": { "type": "string", "description": "A full path ending in .rbxm." },
                    "what": { "type": "string", "enum": ["rig", "animations", "animation"] },
                }),
                &["path"],
            ),
        },
        Spec {
            name: "view_picture",
            title: "View picture",
            description: "Take a picture of a rig in the 3D view, to see a pose. view is front, back, left, right, top, bottom or three_quarter (the default), all turned with the rig, or current for the owner's own view. Kaye's own view and frame don't move.",
            kind: Kind::Look,
            schema: schema(
                json!({
                    "rig": rig,
                    "frame": { "type": "integer", "description": "The frame to show. Leave it out for the frame showing." },
                    "view": { "type": "string", "enum": ["three_quarter", "front", "back", "left", "right", "top", "bottom", "current"] },
                    "size": { "type": "integer", "description": "The longer side in pixels, from 256 to 1536. 768 unless set." },
                }),
                &[],
            ),
        },
    ]
}

pub fn spec(name: &str) -> Option<Spec> {
    specs().into_iter().find(|s| s.name == name)
}

/// Runs a tool on the workspace. Writing a file and taking a picture are left for the
/// window to finish, see `Outcome`. A Look or Write tool changes nothing here.
pub fn run(name: &str, args: &Args, ws: &mut Workspace, project: Option<&Path>) -> Result<Outcome, String> {
    let spec = spec(name).ok_or_else(|| format!("Kaye has no tool called {name}."))?;
    check_args(&spec, args)?;
    ws.animation.ensure_clips(&ws.scene);
    let done = |text: Result<String, String>| text.map(Outcome::Done);
    match name {
        "get_scene" => done(get_scene(ws, project)),
        "list_bones" => done(list_bones(ws, args)),
        "get_pose" => done(get_pose(ws, args)),
        "set_pose" => done(set_pose(ws, args)),
        "insert_key" => done(insert_key(ws, args)),
        "delete_key" => done(delete_key(ws, args)),
        "set_easing" => done(set_easing(ws, args)),
        "go_to_frame" => done(go_to_frame(ws, args)),
        "set_range" => done(set_range(ws, args)),
        "add_animation" => done(add_animation(ws, args)),
        "rename_animation" => done(rename_animation(ws, args)),
        "switch_animation" => done(switch_animation(ws, args)),
        "mirror_pose" => done(mirror_pose(ws, args)),
        "add_ik" => done(add_ik(ws, args)),
        "bake_ik" => done(bake_ik(ws, args)),
        "save_project" => save_project(args, project).map(Outcome::Save),
        "export_rbxm" => export_rbxm(ws, args).map(Outcome::Export),
        "view_picture" => view_picture(ws, args).map(Outcome::Picture),
        _ => Err(format!("Kaye has no tool called {name}.")),
    }
}

/// Says so when an argument isn't one the tool takes, or one it needs is missing, rather
/// than doing something other than what was meant.
fn check_args(spec: &Spec, args: &Args) -> Result<(), String> {
    let known = spec.schema["properties"].as_object();
    let takes = || known.map(|k| k.keys().map(String::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    for name in args.keys() {
        if !known.is_some_and(|k| k.contains_key(name)) {
            let takes = takes();
            return Err(if takes.is_empty() { format!("{} takes nothing, so not {name}.", spec.name) } else { format!("{} doesn't take {name}. It takes {takes}.", spec.name) });
        }
    }
    for needed in spec.schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        if args.get(needed).is_none_or(Value::is_null) {
            return Err(format!("{} needs {needed}.", spec.name));
        }
    }
    Ok(())
}

fn text(args: &Args, key: &str) -> Result<Option<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.trim().to_string())),
        Some(other) => Err(format!("{key} should be text, not {other}.")),
    }
}

fn names(args: &Args, key: &str) -> Result<Option<Vec<String>>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(name)) => Ok(Some(vec![name.clone()])),
        Some(Value::Array(items)) => items.iter().map(|item| item.as_str().map(str::to_string).ok_or_else(|| format!("{key} should be a list of names, and {item} isn't one."))).collect::<Result<_, _>>().map(Some),
        Some(other) => Err(format!("{key} should be a list of names, not {other}.")),
    }
}

fn flag(args: &Args, key: &str) -> Result<Option<bool>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(on)) => Ok(Some(*on)),
        Some(other) => Err(format!("{key} should be true or false, not {other}.")),
    }
}

fn real(args: &Args, key: &str) -> Result<Option<f64>, String> {
    let value = match args.get(key) {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::String(text)) => text.trim().parse().ok(),
        Some(_) => None,
    };
    value.filter(|v| v.is_finite()).map(Some).ok_or_else(|| format!("{key} should be a number, not {}.", args[key]))
}

fn number(args: &Args, key: &str) -> Result<Option<f32>, String> {
    Ok(real(args, key)?.map(|v| v as f32))
}

fn frame(args: &Args, key: &str) -> Result<Option<FrameNumber>, String> {
    let Some(value) = real(args, key)? else {
        return Ok(None);
    };
    if value.fract() != 0.0 {
        return Err(format!("{key} {value} isn't a whole number, and frames are."));
    }
    if value.abs() > f64::from(LAST_FRAME) {
        return Err(format!("Frame {value} is out of reach. Frames go from {} to {LAST_FRAME}.", -LAST_FRAME));
    }
    Ok(Some(value as FrameNumber))
}

/// Lowercase, without spaces, dashes or underscores, for matching a word however it's typed.
fn plain(text: &str) -> String {
    text.chars().filter(|c| !matches!(c, ' ' | '-' | '_')).flat_map(char::to_lowercase).collect()
}

fn list<'a>(names: impl Iterator<Item = &'a str>) -> String {
    names.collect::<Vec<_>>().join(", ")
}

fn round(value: f32) -> f64 {
    (f64::from(value) * 1000.0).round() / 1000.0 + 0.0
}

fn point(v: Vec3) -> Value {
    json!([round(v.x), round(v.y), round(v.z)])
}

fn pretty(value: &Value) -> Result<String, String> {
    serde_json::to_string_pretty(value).map_err(|e| e.to_string())
}

fn nothing_open() -> String {
    "Nothing is open in Kaye yet. Its owner can bring in a rig with File > Import, or by dropping a file on the window.".to_string()
}

fn live_rigs(scene: &Scene) -> Vec<RigId> {
    (0..scene.rigs.len()).filter(|r| !scene.rigs[*r].removed).collect()
}

/// The rig named in `rig`, or else the one in focus, or the first with joints.
fn find_rig(ws: &Workspace, args: &Args) -> Result<RigId, String> {
    let scene = &ws.scene;
    let rigs = live_rigs(scene);
    let Some(&first) = rigs.first() else {
        return Err(nothing_open());
    };
    let Some(name) = text(args, "rig")? else {
        let with_joints = || rigs.iter().copied().find(|r| !scene.joints(*r).is_empty());
        return Ok(ws.rig.filter(|r| rigs.contains(r)).or_else(with_joints).unwrap_or(first));
    };
    let named = |same: &dyn Fn(&str) -> bool| rigs.iter().copied().find(|r| same(&scene.rigs[*r].name));
    named(&|n| n == name)
        .or_else(|| named(&|n| n.eq_ignore_ascii_case(&name)))
        .ok_or_else(|| format!("There's no rig called \"{name}\". The rigs are: {}.", list(rigs.iter().map(|r| scene.rigs[*r].name.as_str()))))
}

fn find_bone(ws: &Workspace, rig: RigId, name: &str) -> Result<BoneId, String> {
    let scene = &ws.scene;
    let name = name.trim();
    let bones = scene.live_bones(rig);
    let named = |same: &dyn Fn(&str) -> bool| bones.iter().copied().find(|b| same(&scene.bones[*b].name));
    if let Some(bone) = named(&|n| n == name).or_else(|| named(&|n| n.eq_ignore_ascii_case(name))) {
        return Ok(bone);
    }
    // A part's name, such as LeftUpperArm, stands for the joint that moves it.
    let part = scene.rigs[rig].parts.iter().copied().find(|p| !scene.part_is_removed(*p) && scene.parts[*p].name.eq_ignore_ascii_case(name));
    if let Some(bone) = part.and_then(|p| scene.part_owner(p)).filter(|b| bones.contains(b)) {
        return Ok(bone);
    }
    Err(format!("{} has no bone called \"{name}\". Its bones are: {}.", scene.rigs[rig].name, list(bones.iter().map(|b| scene.bones[*b].name.as_str()))))
}

/// The bones named in `bones`, or `all` when it's left out.
fn find_bones(ws: &Workspace, rig: RigId, args: &Args, all: impl FnOnce() -> Vec<BoneId>) -> Result<Vec<BoneId>, String> {
    let Some(names) = names(args, "bones")? else {
        return Ok(all());
    };
    let mut bones = Vec::new();
    for name in names {
        let bone = find_bone(ws, rig, &name)?;
        if !bones.contains(&bone) {
            bones.push(bone);
        }
    }
    if bones.is_empty() {
        return Err("bones is empty. Name some, or leave bones out for all of them.".to_string());
    }
    Ok(bones)
}

fn find_animation(ws: &Workspace, rig: RigId, name: &str) -> Result<usize, String> {
    let animation = &ws.animation;
    let clips = animation.clips_of(rig);
    let named = |same: &dyn Fn(&str) -> bool| clips.iter().copied().find(|c| same(&animation.clips[*c].name));
    named(&|n| n == name).or_else(|| named(&|n| n.eq_ignore_ascii_case(name))).ok_or_else(|| {
        let names = list(clips.iter().map(|c| animation.clips[*c].name.as_str()));
        format!("{} has no animation called \"{name}\". Its animations are: {names}.", ws.scene.rigs[rig].name)
    })
}

fn bone_names(ws: &Workspace, bones: &[BoneId]) -> String {
    if bones.len() > 6 {
        return format!("{} bones", bones.len());
    }
    list(bones.iter().map(|b| ws.scene.bones[*b].name.as_str()))
}

fn count(n: usize, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

/// Puts a rig in focus, with its animation's range showing, as clicking it in Kaye does.
fn focus(ws: &mut Workspace, rig: RigId) {
    ws.rig = Some(rig);
    if !ws.scene.rigs[rig].kind.is_single() {
        if let Some(clip) = ws.animation.active_clip(rig) {
            ws.animation.show_clip(clip);
        }
    }
}

/// Goes to the frame given, if any, as clicking the timeline would.
fn go(ws: &mut Workspace, frame: Option<FrameNumber>) {
    if let Some(frame) = frame.filter(|f| *f != ws.frame) {
        ws.set_frame(frame);
    }
}

fn get_scene(ws: &Workspace, project: Option<&Path>) -> Result<String, String> {
    let (scene, animation) = (&ws.scene, &ws.animation);
    let rigs: Vec<Value> = live_rigs(scene)
        .into_iter()
        .map(|rig| {
            let (start, end) = animation.range_of(rig);
            json!({
                "name": scene.rigs[rig].name,
                "kind": scene.rigs[rig].kind.label(),
                "joints": scene.joints(rig).len(),
                "animations": animation.clips_of(rig).into_iter().map(|c| animation.clips[c].name.clone()).collect::<Vec<_>>(),
                "playing": animation.active_clip(rig).map(|c| animation.clips[c].name.clone()),
                "start": start,
                "end": end,
                "looping": animation.loops(rig),
            })
        })
        .collect();
    let focus = ws.rig.filter(|r| scene.rigs.get(*r).is_some_and(|d| !d.removed)).map(|r| scene.rigs[r].name.clone());
    let mut answer = json!({
        "project": project.map(|p| p.display().to_string()),
        "frame": ws.frame,
        "fps": animation.fps,
        "focus": focus,
        "rigs": rigs,
    });
    if live_rigs(scene).is_empty() {
        answer["note"] = json!(nothing_open());
    }
    pretty(&answer)
}

/// Which way an axis points on the character: right, left, up, down, forward or back, or
/// as numbers along right, up and back when it's slanted.
fn direction(axis: Vec3) -> Value {
    const NAMED: [(Vec3, &str); 6] = [(Vec3::X, "right"), (Vec3::NEG_X, "left"), (Vec3::Y, "up"), (Vec3::NEG_Y, "down"), (Vec3::NEG_Z, "forward"), (Vec3::Z, "back")];
    match NAMED.iter().find(|(named, _)| named.dot(axis) > 0.95) {
        Some((_, name)) => json!(name),
        None => point(axis),
    }
}

fn list_bones(ws: &Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    let scene = &ws.scene;
    let rest = scene.rest_pose();
    // Characters face -Z, so on one standing as it came, +X is its right.
    let space = posing::rig_space(scene, rig).rot.inverse();
    let bones: Vec<Value> = scene
        .live_bones(rig)
        .into_iter()
        .map(|b| {
            let bone = &scene.bones[b];
            let turn = space * rest.bones[b].rot;
            let frames: Vec<FrameNumber> = ws.animation.tracks.get(&b).map(|t| t.keys.iter().map(|k| k.frame).collect()).unwrap_or_default();
            let keys = match frames.as_slice() {
                [first, .., last] if frames.len() > 40 => json!(format!("{} keys, from frame {first} to {last}", frames.len())),
                _ => json!(frames),
            };
            let mut entry = json!({
                "name": bone.name,
                "kind": bone.kind.label(),
                "parent": bone.parent.map(|p| scene.bones[p].name.clone()),
                "axes": { "x": direction(turn * Vec3::X), "y": direction(turn * Vec3::Y), "z": direction(turn * Vec3::Z) },
                "position": point(bone.head()),
                "keys": keys,
            });
            let modifiers: Vec<&str> = scene.modifiers.iter().filter(|m| m.bone == b).map(|m| m.label()).collect();
            if !modifiers.is_empty() {
                entry["modifiers"] = json!(modifiers);
            }
            entry
        })
        .collect();
    pretty(&json!({ "rig": scene.rigs[rig].name, "bones": bones }))
}

fn get_pose(ws: &Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    let at = frame(args, "frame")?.unwrap_or(ws.frame);
    let bones = find_bones(ws, rig, args, || ws.scene.live_bones(rig))?;
    // Another frame is posed on a copy, so Kaye stays on its own.
    let copy = (at != ws.frame).then(|| {
        let mut scene = ws.scene.clone();
        ws.animation.apply(&mut scene, at as f32);
        scene
    });
    let scene = copy.as_ref().unwrap_or(&ws.scene);
    let poses: Vec<Value> = bones
        .iter()
        .map(|b| {
            let mut pose = Map::new();
            pose.insert("bone".to_string(), json!(scene.bones[*b].name));
            for (name, number) in POSE_NAMES.iter().zip(pose_numbers(scene.bones[*b].pose)) {
                pose.insert((*name).to_string(), json!(round(number)));
            }
            pose.insert("keyed".to_string(), json!(ws.animation.key_at(*b, at).is_some()));
            Value::Object(pose)
        })
        .collect();
    pretty(&json!({ "rig": scene.rigs[rig].name, "frame": at, "poses": poses }))
}

fn set_pose(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    let at = frame(args, "frame")?;
    let key = flag(args, "key")?.unwrap_or(true);
    let Some(Value::Array(poses)) = args.get("poses") else {
        return Err("poses should be a list such as [{\"bone\": \"LeftShoulder\", \"rx\": 60}].".to_string());
    };
    if poses.is_empty() {
        return Err("poses is empty, so there's nothing to pose.".to_string());
    }
    // Everything is checked before anything moves.
    let mut wanted: Vec<(BoneId, [Option<f32>; 6])> = Vec::new();
    for pose in poses {
        let Value::Object(pose) = pose else {
            return Err(format!("Each pose should be an object such as {{\"bone\": \"Neck\", \"ry\": 30}}, not {pose}."));
        };
        if let Some(other) = pose.keys().find(|k| *k != "bone" && !POSE_NAMES.contains(&k.as_str())) {
            return Err(format!("A pose doesn't take {other}. It takes bone, {}.", POSE_NAMES.join(", ")));
        }
        let name = text(pose, "bone")?.ok_or("Each pose needs a bone.")?;
        let bone = find_bone(ws, rig, &name)?;
        let mut numbers = [None; 6];
        for (number, name) in numbers.iter_mut().zip(POSE_NAMES) {
            *number = self::number(pose, name)?;
        }
        match wanted.iter_mut().find(|(b, _)| *b == bone) {
            Some((_, kept)) => kept.iter_mut().zip(numbers).for_each(|(kept, new)| *kept = new.or(*kept)),
            None => wanted.push((bone, numbers)),
        }
    }
    focus(ws, rig);
    go(ws, at);
    for (bone, numbers) in &wanted {
        let pose = numbers_pose(*numbers, ws.scene.bones[*bone].pose);
        ws.set_pose(*bone, pose);
    }
    let bones: Vec<BoneId> = wanted.iter().map(|(b, _)| *b).collect();
    if key {
        for bone in &bones {
            ws.set_key(*bone);
        }
    }
    let keyed = match (key, bones.len()) {
        (false, _) => " without keying",
        (true, 1) => " and keyed it",
        (true, _) => " and keyed them",
    };
    Ok(format!("Posed {} on frame {}{keyed}.", bone_names(ws, &bones), ws.frame))
}

fn insert_key(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    let at = frame(args, "frame")?;
    let bones = find_bones(ws, rig, args, || ws.scene.live_bones(rig))?;
    focus(ws, rig);
    go(ws, at);
    for bone in &bones {
        ws.set_key(*bone);
    }
    Ok(format!("Keyed {} on frame {}.", bone_names(ws, &bones), ws.frame))
}

fn delete_key(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    let at = frame(args, "frame")?;
    let bones = find_bones(ws, rig, args, || ws.scene.live_bones(rig))?;
    focus(ws, rig);
    go(ws, at);
    let gone = bones.iter().filter(|b| ws.delete_key(**b)).count();
    if gone == 0 {
        return Ok(format!("There were no keys on frame {} to take off.", ws.frame));
    }
    Ok(format!("Took {} off frame {}.", count(gone, "key"), ws.frame))
}

fn ease_style(name: &str) -> Result<EaseStyle, String> {
    let style = match plain(name).as_str() {
        "bezier" => EaseStyle::Bezier,
        "linear" => EaseStyle::Linear,
        "constant" => EaseStyle::Constant,
        "sine" => EaseStyle::Sine,
        "quad" => EaseStyle::Quad,
        "cubic" => EaseStyle::Cubic,
        "quart" => EaseStyle::Quart,
        "quint" => EaseStyle::Quint,
        "expo" | "exponential" => EaseStyle::Expo,
        "circ" | "circular" => EaseStyle::Circ,
        "back" => EaseStyle::Back,
        "elastic" => EaseStyle::Elastic,
        "bounce" => EaseStyle::Bounce,
        "custom" | "customcurve" => return Err("A Custom Curve is drawn by hand on the Graph tab, so pick another style.".to_string()),
        _ => return Err(format!("There's no easing style called \"{name}\". The styles are: {}.", STYLES.join(", "))),
    };
    Ok(style)
}

fn ease_direction(name: &str) -> Result<EaseDirection, String> {
    match plain(name).as_str() {
        "in" => Ok(EaseDirection::In),
        "out" => Ok(EaseDirection::Out),
        "inout" => Ok(EaseDirection::InOut),
        _ => Err(format!("There's no easing direction called \"{name}\". The directions are: In, Out, InOut.")),
    }
}

fn set_easing(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    let style = ease_style(&text(args, "style")?.unwrap_or_default())?;
    let direction = text(args, "direction")?.map(|d| ease_direction(&d)).transpose()?;
    let at = frame(args, "frame")?;
    let bones = find_bones(ws, rig, args, || ws.scene.live_bones(rig))?;
    let keys: Vec<(BoneId, FrameNumber)> = bones
        .iter()
        .filter_map(|b| ws.animation.tracks.get(b).map(|t| (b, t)))
        .flat_map(|(b, t)| t.keys.iter().map(move |k| (*b, k.frame)))
        .filter(|(_, f)| at.is_none_or(|at| *f == at))
        .collect();
    if keys.is_empty() {
        return Err(match at {
            Some(at) => format!("There are no keys on frame {at} to change."),
            None => "Those bones have no keys to change.".to_string(),
        });
    }
    focus(ws, rig);
    ws.set_easing(&keys, style, direction);
    let what = match direction.filter(|_| style.has_direction()) {
        Some(direction) => format!("{} {}", style.label(), direction.label()),
        None => style.label().to_string(),
    };
    Ok(format!("Set {} to {what}.", count(keys.len(), "key")))
}

fn go_to_frame(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let at = frame(args, "frame")?.unwrap_or(ws.frame);
    ws.set_frame(at);
    let (start, end) = (ws.animation.start, ws.animation.end);
    let outside = if at < start || at > end { format!(", outside the animation, which runs from {start} to {end}") } else { String::new() };
    Ok(format!("On frame {at}{outside}."))
}

fn set_range(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    let (start, end, fps, looping) = (frame(args, "start")?, frame(args, "end")?, number(args, "fps")?, flag(args, "looping")?);
    if start.is_none() && end.is_none() && fps.is_none() && looping.is_none() {
        return Err("set_range needs at least one of start, end, fps and looping.".to_string());
    }
    if ws.scene.rigs[rig].kind.is_single() {
        return Err(format!("{} plays along with the range of the rig in focus. Name a character's rig instead.", ws.scene.rigs[rig].name));
    }
    focus(ws, rig);
    ws.set_range(start, end, fps, looping)?;
    let a = &ws.animation;
    let name = a.active_clip(rig).map_or_else(String::new, |c| format!(" \"{}\"", a.clips[c].name));
    let plays = if a.looping { "looping" } else { "playing once" };
    Ok(format!("{}'s animation{name} runs from frame {} to {} at {} fps, {plays}.", ws.scene.rigs[rig].name, a.start, a.end, a.fps))
}

fn add_animation(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    let name = text(args, "name")?;
    focus(ws, rig);
    let clip = ws.add_animation(rig, name.as_deref());
    Ok(format!("Added \"{}\" to {} and switched to it.", ws.animation.clips[clip].name, ws.scene.rigs[rig].name))
}

fn rename_animation(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    let name = text(args, "name")?.filter(|n| !n.is_empty()).ok_or("rename_animation needs the new name.")?;
    let clip = match text(args, "animation")? {
        Some(old) => find_animation(ws, rig, &old)?,
        None => ws.animation.active_clip(rig).ok_or_else(|| format!("{} has no animation.", ws.scene.rigs[rig].name))?,
    };
    focus(ws, rig);
    let old = ws.animation.clips[clip].name.clone();
    let new = ws.rename_animation(clip, &name);
    let taken = if new != name { format!(", since another of {}'s animations is called \"{name}\"", ws.scene.rigs[rig].name) } else { String::new() };
    Ok(format!("Renamed \"{old}\" to \"{new}\"{taken}."))
}

fn switch_animation(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    let clip = find_animation(ws, rig, &text(args, "animation")?.unwrap_or_default())?;
    focus(ws, rig);
    ws.switch_animation(clip);
    Ok(format!("{} plays \"{}\" now.", ws.scene.rigs[rig].name, ws.animation.clips[clip].name))
}

fn mirror_pose(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    let at = frame(args, "frame")?;
    let key = flag(args, "key")?.unwrap_or(true);
    let bones = find_bones(ws, rig, args, || ws.scene.joints(rig))?;
    focus(ws, rig);
    go(ws, at);
    let changed = ws.mirror(&bones);
    if changed.is_empty() {
        return Err("Those bones have nothing to mirror onto.".to_string());
    }
    if key {
        for bone in &changed {
            ws.set_key(*bone);
        }
    }
    let keyed = if key { format!(", keyed on frame {}", ws.frame) } else { String::new() };
    Ok(format!("Mirrored onto {}{keyed}.", bone_names(ws, &changed)))
}

fn add_ik(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    let bone = find_bone(ws, rig, &text(args, "bone")?.unwrap_or_default())?;
    let kind = ws.scene.bones[bone].kind;
    if !kind.is_joint() {
        return Err(format!("{} is an {}, not a joint.", ws.scene.bones[bone].name, kind.label()));
    }
    focus(ws, rig);
    let name = ws.scene.bones[bone].name.clone();
    let target = ws.add_ik(bone).ok_or_else(|| format!("{name} has IK already."))?;
    Ok(format!("Added IK ending at {name}. Pose and key \"{}\" to move the limb.", ws.scene.bones[target].name))
}

fn bake_ik(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    let named = match names(args, "bones")? {
        Some(names) => Some(names.iter().map(|n| find_bone(ws, rig, n)).collect::<Result<Vec<_>, _>>()?),
        None => None,
    };
    let scene = &ws.scene;
    let indices: Vec<usize> = (0..scene.modifiers.len())
        .filter(|i| {
            let m = &scene.modifiers[*i];
            matches!(m.kind, ModifierKind::Ik(_)) && scene.bones[m.bone].rig == rig && named.as_ref().is_none_or(|n| n.contains(&m.bone))
        })
        .collect();
    if indices.is_empty() {
        return Err(match named {
            Some(_) => "Those bones have no IK to bake.".to_string(),
            None => format!("{} has no IK to bake.", scene.rigs[rig].name),
        });
    }
    let ends: Vec<BoneId> = indices.iter().map(|i| scene.modifiers[*i].bone).collect();
    let ends = bone_names(ws, &ends);
    focus(ws, rig);
    ws.bake(&indices);
    let (start, end) = ws.animation.range_of(rig);
    Ok(format!("Baked the IK ending at {ends} into keys on every frame from {start} to {end}, and took the IK off."))
}

/// A full path whose folder is there.
fn full_path(text: &str, extension: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(text);
    if !path.is_absolute() {
        return Err(format!("\"{text}\" isn't a full path. Give its drive and folders too, ending in .{extension}."));
    }
    if path.is_dir() {
        return Err(format!("{text} is a folder. Give a file in it, ending in .{extension}."));
    }
    match path.parent() {
        Some(folder) if folder.is_dir() => Ok(path),
        Some(folder) => Err(format!("There's no folder {}.", folder.display())),
        None => Err(format!("\"{text}\" isn't a file.")),
    }
}

fn save_project(args: &Args, project: Option<&Path>) -> Result<PathBuf, String> {
    match text(args, "path")? {
        Some(path) => full_path(&path, project::EXTENSION).map(project::with_extension),
        None => project.map(Path::to_path_buf).ok_or_else(|| "This work has no project file yet, so give path: a full path ending in .kaye.".to_string()),
    }
}

fn export_rbxm(ws: &Workspace, args: &Args) -> Result<Export, String> {
    let rig = find_rig(ws, args)?;
    let path = full_path(&text(args, "path")?.unwrap_or_default(), export::EXTENSION).map(export::with_extension)?;
    let pack = match text(args, "what")?.map(|w| plain(&w)).as_deref() {
        None | Some("rig" | "model") => Pack::Rig,
        Some("animations") => Pack::Keyframe,
        Some("animation") => Pack::CurrentKeyframe,
        Some(_) => return Err("what is rig, animations or animation.".to_string()),
    };
    if ws.scene.live_bones(rig).is_empty() {
        return Err(format!("{} has nothing to export.", ws.scene.rigs[rig].name));
    }
    Ok(Export { rig, path, pack })
}

fn view_picture(ws: &Workspace, args: &Args) -> Result<Picture, String> {
    let rig = find_rig(ws, args)?;
    let at = frame(args, "frame")?.unwrap_or(ws.frame);
    let view = match text(args, "view")?.map(|v| plain(&v)).as_deref() {
        None | Some("threequarter" | "3/4") => View::ThreeQuarter,
        Some("front") => View::Preset(ViewPreset::Front),
        Some("back") => View::Preset(ViewPreset::Back),
        Some("left") => View::Preset(ViewPreset::Left),
        Some("right") => View::Preset(ViewPreset::Right),
        Some("top") => View::Preset(ViewPreset::Top),
        Some("bottom") => View::Preset(ViewPreset::Bottom),
        Some("current") => View::Current,
        Some(_) => return Err("view is front, back, left, right, top, bottom, three_quarter or current.".to_string()),
    };
    let size = real(args, "size")?.map_or(PICTURE_SIZE, |s| s.round().clamp(SMALLEST_PICTURE, BIGGEST_PICTURE) as u32);
    Ok(Picture { rig, frame: at, view, size })
}
