//! Tools that work on Kaye itself rather than the work: Preferences, the 3D view, what's
//! selected, undo and redo, and bringing in files. Each is checked here, and the window does
//! what it comes to, see `Window`, since only it has these. Preferences are read and changed
//! here too, on the window's own `Settings`, so that can be tested without a window.

use std::path::PathBuf;

use serde_json::{Map, Value, json};

use super::objects::{Object, find_object, single_bone};
use super::{Args, BONES, Kind, Outcome, RIG, Spec, find_bones, find_rig, flag, list, plain, pretty, schema, text};
use crate::animation::FrameNumber;
use crate::camera::ViewPreset;
use crate::plugins::Workspace;
use crate::scene::{BoneId, BoneKind, FolderId, RigId};
use crate::settings::{Settings, Shading};

/// What only the window can do, already checked.
#[derive(Debug)]
pub enum Window {
    /// Read Preferences, or one section of them.
    Settings(Option<String>),
    /// Change Preferences, see `change_settings`.
    ChangeSettings(Value),
    /// Select these, the first being the active one, or nothing at all.
    Select(Vec<Pick>),
    View(ViewChange),
    Undo { steps: usize, redo: bool },
    /// Bring in a file, as dropping it on the window does.
    Import(PathBuf),
    /// Put the rig in a file in the place of one that's here.
    Replace(RigId, PathBuf),
    /// Open Publish to Roblox on an animation, for the owner to send off.
    Publish { clip: usize, name: Option<String>, description: Option<String> },
    /// Make a video of the animation.
    Render(Render),
}

/// What `render_animation` asks for. Anything `None` is as Render Animation has it.
#[derive(Debug)]
pub struct Render {
    pub path: PathBuf,
    pub camera: Option<BoneId>,
    /// The short side, in pixels.
    pub side: Option<u32>,
    /// The width over the height.
    pub shape: Option<&'static str>,
    pub fps: Option<u32>,
    pub start: Option<FrameNumber>,
    pub end: Option<FrameNumber>,
    pub grid: Option<bool>,
}

const SHAPES: [&str; 5] = ["16:9", "4:3", "21:9", "1:1", "9:16"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Bone(BoneId),
    Rig(RigId),
    Folder(FolderId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Framing {
    All,
    Selection,
}

/// What `set_view` changes. Anything `None` stays as it is.
#[derive(Debug, Default)]
pub struct ViewChange {
    pub preset: Option<ViewPreset>,
    pub framing: Option<Framing>,
    pub orthographic: Option<bool>,
    pub shading: Option<Shading>,
    pub show_parts: Option<bool>,
    pub show_bones: Option<bool>,
    pub show_grid: Option<bool>,
    /// The camera to look through or preview.
    pub camera: Option<BoneId>,
    pub camera_view: Option<bool>,
    pub camera_preview: Option<bool>,
}

const MOST_STEPS: f64 = 100.0;

pub(super) fn specs() -> Vec<Spec> {
    let rig = json!({ "type": "string", "description": RIG });
    let steps = json!({ "type": "integer", "description": "How many steps, from 1 to 100. 1 unless set." });
    vec![
        Spec {
            name: "select",
            title: "Select",
            description: "Select bones or objects in Kaye, as clicking them does, so the owner sees them picked and Kaye's own tools work on them. Leave everything out to select nothing.",
            kind: Kind::Window,
            schema: schema(
                json!({
                    "rig": rig,
                    "bones": { "type": "array", "items": { "type": "string" }, "description": BONES },
                    "objects": { "type": "array", "items": { "type": "string" }, "description": "Rigs, shapes, cameras and folders, by the names get_scene gives." },
                }),
                &[],
            ),
        },
        Spec {
            name: "set_view",
            title: "Set view",
            description: "Change the 3D view the owner sees, as the View tab and its shortcuts do: turn it to a side, frame everything or what's selected, switch orthographic, Studio or Shaded look, show or hide parts, bones and the grid, and look through a camera or preview it in a corner. Anything left out stays as it is.",
            kind: Kind::Window,
            schema: schema(
                json!({
                    "view": { "type": "string", "enum": ["front", "back", "left", "right", "top", "bottom"] },
                    "frame": { "type": "string", "enum": ["all", "selection"], "description": "Fits everything, or what's selected, in the view." },
                    "orthographic": { "type": "boolean" },
                    "shading": { "type": "string", "enum": ["studio", "shaded", "accustomed"], "description": "Studio is flat, Shaded has the sun and shadows, and Accustomed is lit as Roblox lights a game." },
                    "show_parts": { "type": "boolean" },
                    "show_bones": { "type": "boolean" },
                    "show_grid": { "type": "boolean" },
                    "camera": { "type": "string", "description": "The camera that camera_view and camera_preview show. Leave it out for the one last used." },
                    "camera_view": { "type": "boolean", "description": "Look through the camera, as Camera View does." },
                    "camera_preview": { "type": "boolean", "description": "Show what the camera sees in a corner of the view." },
                }),
                &[],
            ),
        },
        Spec {
            name: "undo",
            title: "Undo",
            description: "Take back the last changes to the work, as Ctrl+Z does, whoever made them. Says what each step was.",
            kind: Kind::Window,
            schema: schema(json!({ "steps": steps }), &[]),
        },
        Spec {
            name: "redo",
            title: "Redo",
            description: "Put back changes undo took back, as Ctrl+Shift+Z does.",
            kind: Kind::Window,
            schema: schema(json!({ "steps": steps }), &[]),
        },
        Spec {
            name: "get_settings",
            title: "Get settings",
            description: "Read Kaye's Preferences: interface, theme, viewport, lighting, animation, navigation, system and keys, as change_settings takes them. Leave section out for all of them.",
            kind: Kind::Look,
            schema: schema(json!({ "section": { "type": "string", "enum": SECTIONS } }), &[]),
        },
        Spec {
            name: "change_settings",
            title: "Change settings",
            description: "Change Kaye's Preferences, as the Preferences window does. Give only what changes, shaped as get_settings gives it, such as {\"viewport\": {\"show_grid\": false}, \"lighting\": {\"sun_elevation\": 30}, \"animation\": {\"auto_key\": false}}. Colors are [r, g, b] from 0 to 255. They aren't undo steps, and they're kept for next time, as the owner's own changes are.",
            kind: Kind::Window,
            schema: schema(json!({ "changes": { "type": "object", "description": "The settings to change, by section." } }), &["changes"]),
        },
        Spec {
            name: "import_file",
            title: "Import file",
            description: if crate::LATER {
                "Bring a file into Kaye, as dropping it on the window does: a Roblox model (.rbxm or .rbxmx) or a 3D model (.fbx, .gltf, .glb or .obj, with its bones and animations) comes in as a rig or model, a picture or video as a reference, and a sound onto the timeline. A .kaye project opens in place of what's open, and Kaye asks its owner first if that isn't saved. With replace, the rig in the file takes the place of one that's here and keeps its animations, IK and other modifiers, as Replace in its Properties does. That needs the same bones, by name. It takes a moment, so call get_scene after."
            } else {
                "Bring a file into Kaye, as dropping it on the window does: a Roblox model (.rbxm or .rbxmx) comes in as a rig or model, a picture or video as a reference, and a sound onto the timeline. A .kaye project opens in place of what's open, and Kaye asks its owner first if that isn't saved. With replace, the rig in the file takes the place of one that's here and keeps its animations, IK and other modifiers, as Replace in its Properties does. That needs the same bones, by name. It takes a moment, so call get_scene after."
            },
            kind: Kind::Window,
            schema: schema(
                json!({
                    "path": { "type": "string", "description": "A full path to the file." },
                    "replace": { "type": "string", "description": "The rig it takes the place of, by the name get_scene gives." },
                }),
                &["path"],
            ),
        },
        Spec {
            name: "publish_animation",
            title: "Publish animation",
            description: "Open Publish to Roblox in Kaye with an animation picked and its name and description filled in. Nothing goes up until the owner clicks Publish there, and they choose which account or group it goes to. Once it's up, get_scene gives its ID in published.",
            kind: Kind::Window,
            schema: schema(
                json!({
                    "rig": rig,
                    "animation": { "type": "string", "description": "Which of the rig's animations. The one playing unless set." },
                    "name": { "type": "string", "description": "What to call it on Roblox, up to 50 letters. Its own name unless set." },
                    "description": { "type": "string", "description": "Up to 1000 letters." },
                }),
                &[],
            ),
        },
        Spec {
            name: "render_animation",
            title: "Render animation",
            description: "Make an MP4 video of the animation, as Render Animation in Kaye's File menu does: only what's in the scene, through a camera with its effects, with the timeline's sounds. It goes on in the background, with a card in Kaye's corner that shows how far it is, so the file isn't there straight away.",
            kind: Kind::Window,
            schema: schema(
                json!({
                    "path": { "type": "string", "description": "A full path ending in .mp4. A file that's there is replaced." },
                    "camera": { "type": "string", "description": "The camera to look through. The one the owner uses, or their view if there's none, unless set." },
                    "size": { "type": "integer", "enum": [720, 1080, 1440, 2160], "description": "The short side, in pixels. 2160 is 4K." },
                    "shape": { "type": "string", "enum": SHAPES },
                    "fps": { "type": "integer", "enum": [24, 30, 60] },
                    "start": { "type": "integer", "description": "The first frame. The animation's own unless set." },
                    "end": { "type": "integer", "description": "The last frame." },
                    "grid": { "type": "boolean", "description": "Show the floor grid. Off unless set." },
                }),
                &["path"],
            ),
        },
    ]
}

pub(super) fn run(name: &str, args: &Args, ws: &mut Workspace) -> Option<Result<Outcome, String>> {
    let window = match name {
        "select" => select(ws, args).map(Window::Select),
        "set_view" => set_view(ws, args).map(Window::View),
        "undo" | "redo" => steps(args).map(|steps| Window::Undo { steps, redo: name == "redo" }),
        "get_settings" => section(args).map(Window::Settings),
        "change_settings" => match args.get("changes") {
            Some(changes @ Value::Object(_)) => Ok(Window::ChangeSettings(changes.clone())),
            _ => Err("changes should be an object such as {\"viewport\": {\"show_grid\": false}}.".to_string()),
        },
        "import_file" => import(ws, args),
        "publish_animation" => publish(ws, args),
        "render_animation" => render(ws, args).map(Window::Render),
        _ => return None,
    };
    Some(window.map(Outcome::Window))
}

fn publish(ws: &Workspace, args: &Args) -> Result<Window, String> {
    let rig = find_rig(ws, args)?;
    if ws.scene.live_bones(rig).is_empty() {
        return Err(format!("{} has nothing to publish.", ws.scene.rigs[rig].name));
    }
    let clip = match text(args, "animation")? {
        Some(name) => super::find_animation(ws, rig, &name)?,
        None => ws.animation.active_clip(rig).ok_or_else(|| format!("{} has no animation.", ws.scene.rigs[rig].name))?,
    };
    Ok(Window::Publish { clip, name: text(args, "name")?, description: text(args, "description")? })
}

fn render(ws: &Workspace, args: &Args) -> Result<Render, String> {
    if !crate::video::MAKES_VIDEOS {
        return Err("Kaye only makes videos on Windows.".to_string());
    }
    if ws.scene.is_empty() {
        return Err("There's nothing in the scene to render.".to_string());
    }
    let path = super::full_path(&text(args, "path")?.unwrap_or_default(), "mp4")?;
    let path = if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4")) { path } else { path.with_added_extension("mp4") };
    let one_of = |name: &str, allowed: &[u32]| match super::real(args, name)? {
        None => Ok(None),
        Some(v) => allowed.iter().find(|a| f64::from(**a) == v).map(|a| Some(*a)).ok_or_else(|| format!("{name} is one of {allowed:?}.")),
    };
    let frame = |name: &str| match super::real(args, name)? {
        None => Ok(None),
        Some(v) if v.fract() == 0.0 && v.abs() < 1e7 => Ok(Some(v as FrameNumber)),
        Some(v) => Err(format!("{name} {v} isn't a whole frame.")),
    };
    let shape = match text(args, "shape")? {
        None => None,
        Some(shape) => Some(*SHAPES.iter().find(|s| **s == shape.trim()).ok_or_else(|| format!("shape is one of {}.", SHAPES.join(", ")))?),
    };
    let (start, end) = (frame("start")?, frame("end")?);
    let (own_start, own_end) = ws.animation.played_range();
    if start.unwrap_or(own_start) > end.unwrap_or(own_end) {
        return Err("The last frame comes before the first.".to_string());
    }
    let camera = text(args, "camera")?.map(|name| find_camera(ws, &name)).transpose()?;
    Ok(Render { path, camera, side: one_of("size", &[720, 1080, 1440, 2160])?, shape, fps: one_of("fps", &[24, 30, 60])?, start, end, grid: flag(args, "grid")? })
}

fn steps(args: &Args) -> Result<usize, String> {
    match super::real(args, "steps")? {
        None => Ok(1),
        Some(steps) if steps.fract() == 0.0 && (1.0..=MOST_STEPS).contains(&steps) => Ok(steps as usize),
        Some(steps) => Err(format!("steps {steps} won't do. It's a whole number from 1 to {MOST_STEPS}.")),
    }
}

fn select(ws: &Workspace, args: &Args) -> Result<Vec<Pick>, String> {
    let mut picks = Vec::new();
    if super::names(args, "bones")?.is_some() {
        let rig = find_rig(ws, args)?;
        picks.extend(find_bones(ws, rig, args, Vec::new)?.into_iter().map(Pick::Bone));
    } else if text(args, "rig")?.is_some() {
        picks.push(Pick::Rig(find_rig(ws, args)?));
    }
    for name in super::names(args, "objects")?.unwrap_or_default() {
        let pick = match find_object(ws, &name)? {
            Object::Folder(folder) => Pick::Folder(folder),
            // A shape or camera is picked as itself, as clicking it in the 3D view does.
            Object::Rig(rig) => single_bone(&ws.scene, rig).map_or(Pick::Rig(rig), Pick::Bone),
        };
        if !picks.contains(&pick) {
            picks.push(pick);
        }
    }
    Ok(picks)
}

fn set_view(ws: &Workspace, args: &Args) -> Result<ViewChange, String> {
    let preset = match text(args, "view")?.map(|v| plain(&v)).as_deref() {
        None => None,
        Some("front") => Some(ViewPreset::Front),
        Some("back") => Some(ViewPreset::Back),
        Some("left") => Some(ViewPreset::Left),
        Some("right") => Some(ViewPreset::Right),
        Some("top") => Some(ViewPreset::Top),
        Some("bottom") => Some(ViewPreset::Bottom),
        Some(_) => return Err("view is front, back, left, right, top or bottom.".to_string()),
    };
    let framing = match text(args, "frame")?.map(|v| plain(&v)).as_deref() {
        None => None,
        Some("all" | "everything") => Some(Framing::All),
        Some("selection" | "selected") => Some(Framing::Selection),
        Some(_) => return Err("frame is all or selection.".to_string()),
    };
    let shading = match text(args, "shading")?.map(|v| plain(&v)).as_deref() {
        None => None,
        Some("studio") => Some(Shading::Studio),
        Some("shaded") => Some(Shading::Shaded),
        Some("accustomed") => Some(Shading::Accustomed),
        Some(_) => return Err("shading is studio, shaded or accustomed.".to_string()),
    };
    let camera = text(args, "camera")?.map(|name| find_camera(ws, &name)).transpose()?;
    let change = ViewChange {
        preset,
        framing,
        orthographic: flag(args, "orthographic")?,
        shading,
        show_parts: flag(args, "show_parts")?,
        show_bones: flag(args, "show_bones")?,
        show_grid: flag(args, "show_grid")?,
        camera,
        camera_view: flag(args, "camera_view")?,
        camera_preview: flag(args, "camera_preview")?,
    };
    if args.values().all(Value::is_null) {
        return Err("set_view needs something to change, such as view or frame.".to_string());
    }
    Ok(change)
}

/// The camera named.
pub(super) fn find_camera(ws: &Workspace, name: &str) -> Result<BoneId, String> {
    match find_object(ws, name)? {
        Object::Rig(rig) => single_bone(&ws.scene, rig).filter(|b| ws.scene.bones[*b].kind == BoneKind::Camera).ok_or_else(|| format!("{name} isn't a camera.")),
        Object::Folder(_) => Err(format!("{name} is a folder, not a camera.")),
    }
}

fn import(ws: &Workspace, args: &Args) -> Result<Window, String> {
    let text = self::text(args, "path")?.unwrap_or_default();
    let path = PathBuf::from(&text);
    if !path.is_absolute() {
        return Err(format!("\"{text}\" isn't a full path. Give its drive and folders too."));
    }
    if !path.is_file() {
        return Err(format!("There's no file {text}."));
    }
    let Some(name) = self::text(args, "replace")? else {
        return Ok(Window::Import(path));
    };
    match find_object(ws, &name)? {
        Object::Rig(rig) if !ws.scene.rigs[rig].kind.is_single() => Ok(Window::Replace(rig, path)),
        _ => Err(format!("{name} isn't a rig, so a rig can't take its place.")),
    }
}

const SECTIONS: [&str; 8] = ["interface", "theme", "viewport", "lighting", "animation", "navigation", "system", "keys"];

/// Preferences an AI app neither reads nor changes: the Open Cloud key is a secret, and the
/// AI apps switch and port are how it's connected at all.
const HIDDEN: [&str; 5] = ["look", "sign_in_offered", "system.roblox_api_key", "system.ai_apps", "system.ai_port"];

/// The ranges Preferences' own sliders and fields keep to, so nothing set here can make
/// Kaye unusable.
const LIMITS: [(&str, f64, f64); 32] = [
    ("interface.ui_scale", 0.75, 2.0),
    ("theme.image_opacity", 0.0, 1.0),
    ("theme.panel_opacity", 0.2, 1.0),
    ("viewport.grid_opacity", 0.0, 1.0),
    ("viewport.part_edges", 0.0, 1.0),
    ("viewport.bone_width", 2.0, 16.0),
    ("viewport.joint_size", 1.0, 10.0),
    ("viewport.field_of_view", 10.0, 90.0),
    ("viewport.gizmo_size", 0.5, 2.0),
    ("viewport.walk_speed", 0.0, 500.0),
    ("viewport.move_step", 0.001, 1000.0),
    ("viewport.rotate_step", 0.01, 180.0),
    ("lighting.sun_azimuth", -180.0, 180.0),
    ("lighting.sun_elevation", 5.0, 90.0),
    ("lighting.sun_strength", 0.0, 2.0),
    ("lighting.shadow_softness", 0.0, 8.0),
    ("lighting.shadow_strength", 0.0, 1.0),
    ("animation.tick_spacing", 24.0, 120.0),
    ("animation.key_size", 3.0, 9.0),
    ("animation.playback_speed", 0.1, 2.0),
    ("animation.default_fps", 12.0, 120.0),
    ("animation.default_end", 1.0, 100000.0),
    ("animation.grab_weight", 0.0, crate::gizmo::MAX_WEIGHT as f64),
    ("animation.rotate_weight", 0.0, crate::gizmo::MAX_WEIGHT as f64),
    ("animation.free_rotate_weight", 0.0, crate::gizmo::MAX_WEIGHT as f64),
    ("navigation.orbit_speed", 0.1, 3.0),
    ("navigation.pan_speed", 0.1, 3.0),
    ("navigation.zoom_speed", 0.1, 3.0),
    ("navigation.view_speed", 0.25, 3.0),
    ("system.render_scale", 0.25, 2.0),
    ("system.playback_fps_limit", 0.0, 240.0),
    ("system.undo_steps", 8.0, 4096.0),
];

/// Maps of their own, where anything named can go in, rather than fixed fields.
const MAPS: [&str; 2] = ["theme.colors", "keys"];

fn section(args: &Args) -> Result<Option<String>, String> {
    let Some(section) = text(args, "section")? else {
        return Ok(None);
    };
    let wanted = plain(&section);
    SECTIONS.iter().find(|s| plain(s) == wanted).map(|s| Some(s.to_string())).ok_or_else(|| format!("There's no section called \"{section}\". The sections are: {}.", SECTIONS.join(", ")))
}

fn shown(settings: &Settings) -> Result<Value, String> {
    let mut value = serde_json::to_value(settings).map_err(|e| e.to_string())?;
    for path in HIDDEN {
        let mut at = &mut value;
        let mut parts = path.split('.').peekable();
        while let Some(part) = parts.next() {
            let Some(object) = at.as_object_mut() else { break };
            if parts.peek().is_none() {
                object.remove(part);
                break;
            }
            match object.get_mut(part) {
                Some(next) => at = next,
                None => break,
            }
        }
    }
    Ok(value)
}

/// Preferences as JSON, or one section of them, leaving out the ones in `HIDDEN`.
pub fn read_settings(settings: &Settings, section: Option<&str>) -> Result<String, String> {
    let value = shown(settings)?;
    match section {
        Some(section) => pretty(&json!({ section: value.get(section).cloned().unwrap_or(Value::Null) })),
        None => pretty(&value),
    }
}

/// Changes Preferences as `changes` says, checking first that each is one there is, of the
/// right kind and within its range. Nothing changes unless all of it fits. Says what changed.
pub fn change_settings(settings: &mut Settings, changes: &Value) -> Result<String, String> {
    let Value::Object(changes) = changes else {
        return Err("changes should be an object such as {\"viewport\": {\"show_grid\": false}}.".to_string());
    };
    if changes.is_empty() {
        return Err("changes is empty, so there's nothing to change.".to_string());
    }
    let mut value = shown(settings)?;
    let mut changed = Vec::new();
    merge(&mut value, changes, "", &mut changed)?;
    // What was hidden goes back as it was.
    let full = serde_json::to_value(&*settings).map_err(|e| e.to_string())?;
    for path in HIDDEN {
        let pointer = format!("/{}", path.replace('.', "/"));
        if let (Some(kept), Some(slot)) = (full.pointer(&pointer).cloned(), parent_of(&mut value, path)) {
            slot.insert(path.rsplit('.').next().unwrap_or(path).to_string(), kept);
        }
    }
    let new: Settings = serde_json::from_value(value).map_err(|e| format!("That doesn't fit Preferences: {e}."))?;
    let check = serde_json::to_value(&new).map_err(|e| e.to_string())?;
    if let Some(unknown) = changed.iter().filter_map(|c| c.strip_prefix("keys.")).find(|k| check["keys"].get(k).is_none() && !changes["keys"][*k].is_null()) {
        return Err(format!("keys can't take {unknown}. A shortcut is one get_settings lists, such as {{\"InsertKey\": \"Shift+K\"}}."));
    }
    for (path, low, high) in LIMITS {
        let pointer = format!("/{}", path.replace('.', "/"));
        if let Some(number) = check.pointer(&pointer).and_then(Value::as_f64) {
            if changed.iter().any(|c| c == path) && !(low..=high).contains(&number) {
                return Err(format!("{path} {number} is out of range. It goes from {low} to {high}."));
            }
        }
    }
    if changed.iter().any(|c| c == "system.shadow_resolution") && ![1024, 2048, 4096].contains(&new.system.shadow_resolution) {
        return Err("system.shadow_resolution is 1024, 2048 or 4096.".to_string());
    }
    *settings = new;
    Ok(format!("Changed {}.", list(changed.iter().map(String::as_str))))
}

fn parent_of<'a>(value: &'a mut Value, path: &str) -> Option<&'a mut Map<String, Value>> {
    let mut at = value;
    let parts: Vec<&str> = path.split('.').collect();
    for part in &parts[..parts.len() - 1] {
        at = at.as_object_mut()?.get_mut(*part)?;
    }
    at.as_object_mut()
}

fn merge(into: &mut Value, changes: &Map<String, Value>, path: &str, changed: &mut Vec<String>) -> Result<(), String> {
    let is_map = MAPS.contains(&path);
    let Some(object) = into.as_object_mut() else {
        return Err(format!("{path} isn't a section, so it has nothing inside to change."));
    };
    for (key, new) in changes {
        let full = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
        if HIDDEN.contains(&full.as_str()) {
            return Err(format!("{full} is the owner's to change, in Preferences."));
        }
        match object.get_mut(key) {
            Some(old) if old.is_object() && new.is_object() => {
                let Value::Object(inner) = new else { unreachable!("checked") };
                merge(old, inner, &full, changed)?;
            }
            Some(old) if old.is_object() => {
                return Err(format!("{full} is a section. Give what changes inside it, such as {{\"{key}\": {{...}}}}."));
            }
            Some(old) => {
                *old = new.clone();
                changed.push(full);
            }
            None if is_map => {
                object.insert(key.clone(), new.clone());
                changed.push(full);
            }
            None if path.is_empty() => return Err(format!("Preferences have no section called {key}. The sections are: {}.", SECTIONS.join(", "))),
            None => {
                let has: Vec<&str> = object.keys().map(String::as_str).collect();
                return Err(format!("{path} has no {key}. It has: {}.", has.join(", ")));
            }
        }
    }
    Ok(())
}
