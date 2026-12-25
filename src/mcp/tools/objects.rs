//! Objects in the Workspace: shapes, cameras, rigs and folders. Spawning, moving and
//! changing them works as the Objects tab, the Workspace and the Properties panel do. A
//! shape or camera is posed like a bone, so keying it on frame after frame animates it,
//! while a rig's placement is never keyed, as in Kaye.

use glam::Vec3;
use serde_json::{Value, json};

use super::{Args, Kind, Outcome, Spec, color, degrees, facing, flag, frame, go, list, not_for, plain, point, pretty, rgb, round, schema, text, turn, vector, within};
use crate::animation::FrameNumber;
use crate::materials::Material;
use crate::math::Xf;
use crate::modifiers;
use crate::plugins::Workspace;
use crate::scene::{BoneId, BoneKind, DEFAULT_FOV, FolderId, MAX_FOV, PartShape, RigId, RigKind, SHAPE_SIZE, Scene, free_name};
use crate::templates::Template;

const KINDS: [&str; 10] = ["block", "sphere", "cylinder", "wedge", "corner_wedge", "baseplate", "camera", "folder", "r6_rig", "r15_rig"];
const OBJECT: &str = "The name of a rig, shape, camera or folder, as get_scene lists them.";
const SMALLEST: f32 = 0.05;
const BIGGEST: f32 = 2048.0;
/// Fully see-through would make a shape a helper part, which can't be clicked.
const MOST_TRANSPARENT: f32 = 1.0;

pub(super) fn specs() -> Vec<Spec> {
    let vec3 = |description: &str| json!({ "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": description });
    let properties = || {
        json!({
            "name": { "type": "string", "description": "What to call it. A name something else has gets a number." },
            "folder": { "type": "string", "description": "The folder to list it in, or \"\" for the top of the Workspace." },
            "position": vec3("Where it goes in the world, in studs, as [x, y, z]: the middle of a shape, or a camera's lens. Y is up, and get_scene gives the floor's height. For a rig, where it stands: its root part, which the rest moves with."),
            "rotation": vec3("How it's turned, in degrees about X, then Y, then Z. A camera looks along its -Z, so [0, 0, 0] looks toward -Z, [0, 90, 0] toward -X and [-30, 0, 0] down a little."),
            "look_at": vec3("A point to turn its front, -Z, toward, in place of rotation. A camera then looks at it. A rig only turns about Y, so it stays upright."),
            "size": vec3("A shape's size in studs, from 0.05 to 2048 on each side."),
            "color": { "description": "A shape's color, as [r, g, b] from 0 to 255 or as \"#rrggbb\"." },
            "material": { "type": "string", "description": "A shape's Roblox material, such as Plastic, Wood, Metal, Neon or Glass." },
            "transparency": { "type": "number", "description": "How see-through a shape is, from 0 to 1." },
            "locked": { "type": "boolean", "description": "A locked shape can't be clicked in the 3D view, as in Studio." },
            "visible": { "type": "boolean", "description": "Shows or hides it, as its eye in the Workspace does. Hiding a folder hides what's in it." },
            "follows": { "type": "string", "description": "A bone for a shape or camera to move with, such as \"Head\", or \"Rig/Head\" when two rigs have one. \"world\" lets go of it. It stays where it is now." },
            "fov": { "type": "number", "description": "A camera's field of view in degrees, from 1 to 120. It can be keyed like its position." },
            "frame": { "type": "integer", "description": "The frame to make the change on. Kaye goes there first, as clicking the timeline would." },
            "key": { "type": "boolean", "description": "Whether to key a shape or camera where it ends up, on the frame. Keying it on frame after frame is how it's animated. Leave it out to key only what has keys already, since its keys would put it back otherwise." },
        })
    };
    let mut add = properties();
    add["kind"] = json!({ "type": "string", "enum": KINDS, "description": "What to add. A baseplate is Studio's, under everything. A camera starts where the 3D view is, unless placed. r6_rig and r15_rig are Roblox characters standing on the floor, ready to animate." });
    let mut set = properties();
    set["object"] = json!({ "type": "string", "description": OBJECT });
    vec![
        Spec {
            name: "add_object",
            title: "Add object",
            description: "Spawn a shape (block, sphere, cylinder, wedge or corner_wedge), a baseplate, a camera, a folder, or a rig (r6_rig or r15_rig), as Kaye's toolbar does, and select it. A shape or rig lands on the floor beside what's there unless placed. Anything else it takes is set right away, as set_object would. Shapes and cameras can be animated by keying them with set_object.",
            kind: Kind::Change,
            schema: schema(add, &["kind"]),
        },
        Spec {
            name: "set_object",
            title: "Set object",
            description: "Move, turn, rename or change a shape, camera, rig or folder, as dragging it or its Properties do. Animate a shape or camera by setting where it is on one frame with key true, then on another, and so on: Kaye moves it between its keys, eased as set_easing says. A rig only moves as a whole, and never keyed: pose its joints with set_pose instead. Anything left out stays as it is.",
            kind: Kind::Change,
            schema: schema(set, &["object"]),
        },
        Spec {
            name: "get_object",
            title: "Get object",
            description: "Read everything about a shape, camera, rig or folder: where it is and how it's turned in the world, a shape's size, color, material and transparency, a camera's field of view, its lights, effects and Attachments with their settings, what it follows, which folder it's in, and the frames it has keys on. Reading another frame shows where it is then, without moving Kaye's frame.",
            kind: Kind::Look,
            schema: schema(json!({ "object": { "type": "string", "description": OBJECT }, "frame": { "type": "integer", "description": "The frame to read. Leave it out for the frame showing." } }), &["object"]),
        },
        Spec {
            name: "delete_objects",
            title: "Delete objects",
            description: "Delete rigs, shapes, cameras and folders, with their keys, as Delete does in the Workspace. A folder goes with everything in it.",
            kind: Kind::Change,
            schema: schema(json!({ "objects": { "type": "array", "items": { "type": "string" }, "description": "Their names, as get_scene lists them." } }), &["objects"]),
        },
    ]
}

pub(super) fn run(name: &str, args: &Args, ws: &mut Workspace) -> Option<Result<Outcome, String>> {
    let text = match name {
        "add_object" => add_object(ws, args),
        "set_object" => set_object(ws, args),
        "get_object" => get_object(ws, args),
        "delete_objects" => delete_objects(ws, args),
        _ => return None,
    };
    Some(text.map(Outcome::Done))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Object {
    Rig(RigId),
    Folder(FolderId),
}

/// Rigs, shapes and cameras still in the Workspace. Lighting has a tool of its own. A deleted shape can leave its rig behind
/// in older projects, which doesn't count.
pub(super) fn live_objects(scene: &Scene) -> Vec<RigId> {
    (0..scene.rigs.len()).filter(|r| !scene.rigs[*r].removed && scene.rigs[*r].kind != RigKind::Lighting && !(scene.rigs[*r].kind.is_single() && scene.live_bones(*r).is_empty())).collect()
}

fn live_folders(scene: &Scene) -> Vec<FolderId> {
    (0..scene.folders.len()).filter(|f| scene.folder_is_live(*f)).collect()
}

fn what_there_is(scene: &Scene) -> String {
    let names: Vec<&str> = live_objects(scene).into_iter().map(|r| scene.rigs[r].name.as_str()).chain(live_folders(scene).into_iter().map(|f| scene.folders[f].name.as_str())).collect();
    if names.is_empty() { "The Workspace is empty.".to_string() } else { format!("It has: {}.", list(names.into_iter())) }
}

pub(super) fn find_object(ws: &Workspace, name: &str) -> Result<Object, String> {
    let scene = &ws.scene;
    let name = name.trim();
    let (rigs, folders) = (live_objects(scene), live_folders(scene));
    let rig = |same: &dyn Fn(&str) -> bool| rigs.iter().copied().find(|r| same(&scene.rigs[*r].name)).map(Object::Rig);
    let folder = |same: &dyn Fn(&str) -> bool| folders.iter().copied().find(|f| same(&scene.folders[*f].name)).map(Object::Folder);
    rig(&|n| n == name)
        .or_else(|| folder(&|n| n == name))
        .or_else(|| rig(&|n| n.eq_ignore_ascii_case(name)))
        .or_else(|| folder(&|n| n.eq_ignore_ascii_case(name)))
        .ok_or_else(|| format!("There's nothing called \"{name}\" in the Workspace. {}", what_there_is(scene)))
}

/// The folder named, or `None` for the top of the Workspace.
fn find_folder(ws: &Workspace, name: &str) -> Result<Option<FolderId>, String> {
    let name = name.trim();
    if name.is_empty() || name.eq_ignore_ascii_case("workspace") {
        return Ok(None);
    }
    match find_object(ws, name)? {
        Object::Folder(folder) => Ok(Some(folder)),
        Object::Rig(rig) => Err(format!("{name} is a {}, not a folder.", ws.scene.rigs[rig].kind.label())),
    }
}

/// The bone a shape, camera or an effect standing by itself is, which posing it moves.
pub(super) fn single_bone(scene: &Scene, rig: RigId) -> Option<BoneId> {
    let alone = scene.rigs[rig].kind == RigKind::Object;
    scene.live_bones(rig).into_iter().find(|b| match scene.bones[*b].kind {
        BoneKind::Shape | BoneKind::Camera => true,
        // A shape or a camera can have these in it, but isn't one.
        BoneKind::Instance(_) => alone,
        _ => false,
    })
}

/// The lights, effects and Attachments in a rig or a shape, or the one it is, with their settings.
fn instances_in(scene: &Scene, rig: RigId) -> Vec<Value> {
    let found = scene.live_bones(rig).into_iter().filter_map(|b| Some((b, crate::instances::kind_of(scene, b)?)));
    found
        .map(|(bone, kind)| {
            let inside = crate::instances::holder(scene, bone).map(|h| match h {
                crate::instances::Holder::Part(part) => scene.parts[part].name.clone(),
                crate::instances::Holder::Bone(of) => scene.bones[of].name.clone(),
            });
            let settings: serde_json::Map<String, Value> = kind
                .props()
                .iter()
                .map(|p| {
                    let numbers = crate::instances::number(scene, bone, *p).to_array();
                    let value = match p.holds() {
                        crate::props::Holds::Switch => json!(numbers[0] > 0.5),
                        _ if p.width() == 1 => json!(round(numbers[0])),
                        _ => json!(numbers[..p.width()].iter().map(|n| round(*n)).collect::<Vec<_>>()),
                    };
                    (p.label().to_lowercase().replace(' ', "_"), value)
                })
                .collect();
            json!({ "name": scene.bones[bone].name, "kind": kind.label(), "in": inside, "settings": settings })
        })
        .collect()
}

/// A bone anywhere, as "Head" when only one rig has one, or as "Rig/Head".
fn find_any_bone(ws: &Workspace, name: &str) -> Result<BoneId, String> {
    let scene = &ws.scene;
    let (rig_name, bone_name) = match name.rsplit_once('/') {
        Some((rig, bone)) => (Some(rig.trim()), bone.trim()),
        None => (None, name.trim()),
    };
    let found: Vec<BoneId> = live_objects(scene)
        .into_iter()
        .filter(|r| !scene.rigs[*r].kind.is_single() && rig_name.is_none_or(|n| scene.rigs[*r].name.eq_ignore_ascii_case(n)))
        .flat_map(|r| scene.joints(r))
        .filter(|b| scene.bones[*b].name.eq_ignore_ascii_case(bone_name))
        .collect();
    match found.as_slice() {
        [bone] => Ok(*bone),
        [] => Err(format!("No rig has a joint called \"{name}\". list_bones gives a rig's joints.")),
        _ => Err(format!("More than one rig has a joint called \"{bone_name}\", so name the rig too, such as \"{}/{bone_name}\".", scene.rigs[scene.bones[found[0]].rig].name)),
    }
}

/// A name nothing else in the Workspace has, so each can be told apart by name.
fn free_object_name(scene: &Scene, wanted: &str, except: Option<Object>) -> String {
    let rigs = live_objects(scene);
    let folders = live_folders(scene);
    free_name(wanted, |name| {
        rigs.iter().any(|r| Some(Object::Rig(*r)) != except && scene.rigs[*r].name == name) || folders.iter().any(|f| Some(Object::Folder(*f)) != except && scene.folders[*f].name == name)
    })
}

fn material(name: &str) -> Result<Material, String> {
    Material::ALL.iter().copied().find(|m| plain(m.label()) == plain(name) || plain(&format!("{m:?}")) == plain(name)).ok_or_else(|| {
        let names = Material::ALL.iter().map(|m| m.label());
        format!("There's no material called \"{name}\". The materials are: {}.", list(names))
    })
}

/// Everything `set_object` and `add_object` can be told, checked.
struct Changes {
    name: Option<String>,
    folder: Option<Option<FolderId>>,
    position: Option<Vec3>,
    rotation: Option<Vec3>,
    look_at: Option<Vec3>,
    size: Option<Vec3>,
    color: Option<[f32; 3]>,
    material: Option<Material>,
    transparency: Option<f32>,
    locked: Option<bool>,
    visible: Option<bool>,
    follows: Option<Option<BoneId>>,
    fov: Option<f32>,
    frame: Option<FrameNumber>,
    key: Option<bool>,
}

const SHAPE_ONLY: [&str; 5] = ["size", "color", "material", "transparency", "locked"];
const POSED_ONLY: [&str; 4] = ["follows", "frame", "key", "fov"];

fn changes(ws: &Workspace, args: &Args) -> Result<Changes, String> {
    let size = vector(args, "size")?;
    if let Some(size) = size.filter(|s| s.min_element() < SMALLEST || s.max_element() > BIGGEST) {
        return Err(format!("A size of {size} is out of range. Each side goes from {SMALLEST} to {BIGGEST} studs."));
    }
    let (rotation, look_at) = (vector(args, "rotation")?, vector(args, "look_at")?);
    if rotation.is_some() && look_at.is_some() {
        return Err("Give rotation or look_at, not both.".to_string());
    }
    let follows = match text(args, "follows")? {
        None => None,
        Some(name) if name.is_empty() || name.eq_ignore_ascii_case("world") || name.eq_ignore_ascii_case("none") => Some(None),
        Some(name) => Some(Some(find_any_bone(ws, &name)?)),
    };
    Ok(Changes {
        name: text(args, "name")?.filter(|n| !n.is_empty()),
        folder: text(args, "folder")?.map(|f| find_folder(ws, &f)).transpose()?,
        position: vector(args, "position")?,
        rotation,
        look_at,
        size,
        color: color(args, "color")?,
        material: text(args, "material")?.map(|m| material(&m)).transpose()?,
        transparency: within(args, "transparency", 0.0, MOST_TRANSPARENT)?,
        locked: flag(args, "locked")?,
        visible: flag(args, "visible")?,
        follows,
        fov: within(args, "fov", 1.0, MAX_FOV)?,
        frame: frame(args, "frame")?,
        key: flag(args, "key")?,
    })
}

fn add_object(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let kind = plain(&text(args, "kind")?.unwrap_or_default());
    let c = changes(ws, args)?;
    let shape = match kind.as_str() {
        "block" | "part" | "cube" | "box" => Some(PartShape::Block),
        "sphere" | "ball" => Some(PartShape::Ball),
        "cylinder" => Some(PartShape::Cylinder),
        "wedge" => Some(PartShape::Wedge),
        "cornerwedge" => Some(PartShape::CornerWedge),
        "baseplate" | "camera" | "folder" => None,
        "r6rig" | "r6" => return add_rig(ws, args, Template::R6, &c),
        "r15rig" | "r15" => return add_rig(ws, args, Template::R15, &c),
        _ => return Err(format!("kind is one of {}.", KINDS.join(", "))),
    };
    if kind == "folder" {
        let what = "A folder";
        not_for(args, &["position", "rotation", "look_at", "frame", "key", "follows", "fov"], what)?;
        not_for(args, &SHAPE_ONLY, what)?;
        let parent = c.folder.flatten();
        let folder = ws.scene.add_folder(parent);
        let name = free_object_name(&ws.scene, c.name.as_deref().unwrap_or(&ws.scene.folders[folder].name.clone()), Some(Object::Folder(folder)));
        ws.scene.folders[folder].name = name.clone();
        if c.visible == Some(false) {
            change_visible(&mut ws.scene, Object::Folder(folder), false);
        }
        let inside = parent.map_or_else(String::new, |p| format!(" in {}", ws.scene.folders[p].name));
        return Ok(format!("Added the folder \"{name}\"{inside}."));
    }
    if kind == "camera" {
        not_for(args, &SHAPE_ONLY, "A camera")?;
    } else {
        not_for(args, &["fov"], "A shape")?;
    }
    go(ws, c.frame);
    let bone = match shape {
        Some(shape) => {
            let size = c.size.unwrap_or(Vec3::splat(SHAPE_SIZE));
            let at = c.position.unwrap_or_else(|| beside_everything(ws, size));
            ws.scene.add_shape(shape, Xf::new(glam::Quat::IDENTITY, at), size)
        }
        None if kind == "camera" => ws.scene.add_camera(ws.camera, DEFAULT_FOV),
        None => ws.scene.add_baseplate(ws.floor),
    };
    let rig = ws.scene.bones[bone].rig;
    // A name another object already has gets a number, so each can be told apart.
    let wanted = c.name.clone().unwrap_or_else(|| ws.scene.rigs[rig].name.clone());
    let named = Changes { name: Some(wanted), key: Some(c.key.unwrap_or(false)), ..c };
    let said = change(ws, Object::Rig(rig), &named)?;
    ws.selected = vec![bone];
    let name = &ws.scene.rigs[rig].name;
    let kind = if kind == "camera" { "camera" } else { "shape" };
    let at = point(ws.scene.bones[bone].frame.pos);
    let keyed = if said.iter().any(|s| s.starts_with("keyed")) { format!(", keyed on frame {}", ws.frame) } else { String::new() };
    Ok(format!("Added the {kind} \"{name}\" at {at}{keyed}, and selected it."))
}

fn add_rig(ws: &mut Workspace, args: &Args, template: Template, c: &Changes) -> Result<String, String> {
    not_for(args, &POSED_ONLY, "A rig")?;
    not_for(args, &SHAPE_ONLY, "A rig")?;
    let rig = template.open();
    let middle = beside_everything(ws, rig.size);
    let id = rig.add_to(&mut ws.scene, Vec3::new(middle.x, ws.floor, middle.z));
    ws.animation.ensure_clips(&ws.scene);
    change(ws, Object::Rig(id), c)?;
    ws.selected = ws.scene.live_bones(id).first().copied().into_iter().collect();
    let at = point(ws.scene.rig_frame(id).pos);
    Ok(format!("Added the {} rig \"{}\", standing at {at}. list_bones lists its bones.", template.name(), ws.scene.rigs[id].name))
}

/// Where something `size` big lands when it isn't placed: on the floor beside everything
/// there, so it doesn't land inside a rig.
fn beside_everything(ws: &Workspace, size: Vec3) -> Vec3 {
    let y = ws.floor + size.y * 0.5;
    match ws.scene.bounds(None) {
        Some((min, max)) => Vec3::new(max.x + size.x * 0.5 + SHAPE_SIZE * 0.5, y, (min.z + max.z) * 0.5),
        None => Vec3::new(0.0, y, 0.0),
    }
}

fn set_object(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let object = find_object(ws, &text(args, "object")?.unwrap_or_default())?;
    let c = changes(ws, args)?;
    let name = |ws: &Workspace| match object {
        Object::Rig(rig) => ws.scene.rigs[rig].name.clone(),
        Object::Folder(folder) => ws.scene.folders[folder].name.clone(),
    };
    let before = name(ws);
    match object {
        Object::Folder(_) => {
            let what = format!("{before} is a folder, which");
            not_for(args, &["position", "rotation", "look_at"], &what)?;
            not_for(args, &SHAPE_ONLY, &what)?;
            not_for(args, &POSED_ONLY, &what)?;
        }
        Object::Rig(rig) if !ws.scene.rigs[rig].kind.is_single() => {
            let what = format!("{before} is a rig, which moves as a whole and is never keyed. It");
            not_for(args, &SHAPE_ONLY, &what)?;
            not_for(args, &POSED_ONLY, &what)?;
        }
        Object::Rig(rig) if ws.scene.rigs[rig].kind == RigKind::Camera => not_for(args, &SHAPE_ONLY, &format!("{before} is a camera, which"))?,
        Object::Rig(rig) if ws.scene.rigs[rig].kind == RigKind::Object => {
            let what = format!("{before} isn't a shape or a camera. It");
            not_for(args, &SHAPE_ONLY, &what)?;
            not_for(args, &["fov"], &what)?;
        }
        Object::Rig(_) => not_for(args, &["fov"], &format!("{before} is a shape, which"))?,
    }
    let said = change(ws, object, &c)?;
    if said.is_empty() {
        return Err("set_object needs something to change, such as position, rotation or name.".to_string());
    }
    let now = name(ws);
    let mut text = format!("{before}: {}.", said.join(", "));
    if let Object::Rig(rig) = object {
        let has_keys = single_bone(&ws.scene, rig).is_some_and(|b| ws.animation.tracks.contains_key(&b));
        let moved = c.position.is_some() || c.rotation.is_some() || c.look_at.is_some() || c.fov.is_some();
        if moved && has_keys && c.key == Some(false) {
            text.push_str(" It has keys, so this only lasts until the frame changes. Key it to keep it.");
        }
    }
    if now != before {
        text = text.replacen(&format!("{before}:"), &format!("{now}, called {before} before:"), 1);
    }
    Ok(text)
}

/// Makes the changes, in an order where each leaves the next where it should be, and says
/// what changed.
fn change(ws: &mut Workspace, object: Object, c: &Changes) -> Result<Vec<String>, String> {
    let mut said = Vec::new();
    if let Some(folder) = c.folder {
        let moved = match object {
            Object::Rig(rig) => {
                ws.scene.rigs[rig].folder = folder;
                true
            }
            Object::Folder(f) => ws.scene.move_folder(f, folder),
        };
        if !moved {
            return Err("A folder can't go inside itself.".to_string());
        }
        said.push(folder.map_or_else(|| "moved to the top of the Workspace".to_string(), |f| format!("moved into {}", ws.scene.folders[f].name)));
    }
    if let Some(wanted) = &c.name {
        let name = free_object_name(&ws.scene, wanted, Some(object));
        rename(&mut ws.scene, object, &name);
        if &name != wanted {
            said.push(format!("called \"{name}\", since something else is called \"{wanted}\""));
        } else {
            said.push(format!("called \"{name}\""));
        }
    }
    if let Some(visible) = c.visible {
        change_visible(&mut ws.scene, object, visible);
        said.push(if visible { "shown" } else { "hidden" }.to_string());
    }
    let Object::Rig(rig) = object else {
        return Ok(said);
    };
    let Some(bone) = single_bone(&ws.scene, rig) else {
        if c.position.is_some() || c.rotation.is_some() || c.look_at.is_some() {
            place_rig(&mut ws.scene, rig, c);
            said.push(format!("standing at {}, turned {}", point(ws.scene.rig_frame(rig).pos), degrees(ws.scene.rigs[rig].placement.rot)));
        }
        return Ok(said);
    };
    if let Some(part) = ws.scene.bones[bone].part {
        let mut fade = None;
        let p = &mut ws.scene.parts[part];
        if let Some(size) = c.size {
            p.size = size;
            said.push(format!("sized {}", point(size)));
        }
        if let Some(color) = c.color {
            p.color = color;
            said.push(format!("colored {}", rgb(color)));
        }
        if let Some(material) = c.material {
            p.material = material;
            said.push(format!("made of {}", material.label()));
        }
        if let Some(transparency) = c.transparency {
            fade = Some(transparency);
            said.push(format!("{} see-through", round(transparency)));
        }
        if let Some(locked) = c.locked {
            p.locked = locked;
            said.push(if locked { "locked" } else { "unlocked" }.to_string());
        }
        if let Some(fade) = fade {
            crate::props::set_fade(&mut ws.scene, crate::props::Fades::Part(part), fade);
        }
    }
    if let Some(follow) = c.follows {
        if follow.is_some_and(|b| ws.scene.bones[b].rig == rig) {
            return Err("Nothing can follow itself.".to_string());
        }
        modifiers::set_follow(&mut ws.scene, bone, follow);
        said.push(follow.map_or_else(|| "following nothing".to_string(), |b| format!("following {}", ws.scene.bones[b].name)));
    }
    let had_keys = ws.animation.tracks.contains_key(&bone);
    go(ws, c.frame);
    let moves = c.position.is_some() || c.rotation.is_some() || c.look_at.is_some();
    if moves {
        let now = ws.scene.bones[bone].frame;
        let pos = c.position.unwrap_or(now.pos);
        let rot = match (c.rotation, c.look_at) {
            (Some(rotation), _) => turn(rotation),
            (_, Some(target)) => facing(pos, target)?,
            _ => now.rot,
        };
        // The pose is relative to what it hangs from, which is the world unless it follows a bone.
        let pose = ws.scene.bones[bone].base.inverse() * Xf::new(rot, pos);
        ws.set_pose(bone, pose);
        let frame = ws.scene.bones[bone].frame;
        said.push(format!("at {}, turned {}", point(frame.pos), degrees(frame.rot)));
    }
    if let Some(fov) = c.fov {
        ws.scene.bones[bone].value = fov;
        ws.scene.evaluate();
        said.push(format!("seeing {}\u{b0}", round(fov)));
    }
    if c.key.unwrap_or(had_keys) && (moves || c.fov.is_some() || c.key == Some(true)) {
        ws.set_key(bone);
        said.push(format!("keyed on frame {}", ws.frame));
    } else {
        ws.scene.evaluate();
    }
    Ok(said)
}

fn rename(scene: &mut Scene, object: Object, name: &str) {
    match object {
        Object::Folder(folder) => scene.folders[folder].name = name.to_string(),
        Object::Rig(rig) => {
            scene.rigs[rig].name = name.to_string();
            // A shape or camera is one row, which shows its bone's name, and a shape's part.
            if let Some(bone) = single_bone(scene, rig) {
                scene.bones[bone].name = name.to_string();
                if let Some(part) = scene.bones[bone].part {
                    scene.parts[part].name = name.to_string();
                }
            }
        }
    }
}

fn change_visible(scene: &mut Scene, object: Object, visible: bool) {
    let rigs = match object {
        Object::Rig(rig) => vec![rig],
        Object::Folder(folder) => scene.rigs_in_folder(folder),
    };
    for rig in rigs {
        scene.rigs[rig].visible = visible;
    }
}

/// Moves a whole rig as its Placement does: turning it swings it about the part it stands
/// on, the same as dragging the handles, and a position given is where it ends up.
fn place_rig(scene: &mut Scene, rig: RigId, c: &Changes) {
    let placement = scene.rigs[rig].placement;
    let pivot = scene.rig_frame(rig).pos;
    let rot = match (c.rotation, c.look_at) {
        (Some(rotation), _) => Some(turn(rotation)),
        // Upright, turned about Y to face it. Characters face -Z.
        (_, Some(target)) => {
            let toward = target - pivot;
            (toward.x.abs() + toward.z.abs() > 1e-4).then(|| glam::Quat::from_rotation_y((-toward.x).atan2(-toward.z)))
        }
        _ => None,
    };
    let mut moved = placement;
    if let Some(rot) = rot {
        moved.rot = rot;
        moved.pos = pivot + (rot * placement.rot.inverse()) * (placement.pos - pivot);
    }
    // Where it stands is its root part's place, which turning about it leaves alone.
    if let Some(position) = c.position {
        moved.pos += position - pivot;
    }
    scene.set_rig_placement(rig, moved);
}

fn keys_of(ws: &Workspace, bone: BoneId) -> Value {
    let frames: Vec<FrameNumber> = ws.animation.tracks.get(&bone).map(|t| t.keys.iter().map(|k| k.frame).collect()).unwrap_or_default();
    match frames.as_slice() {
        [first, .., last] if frames.len() > 40 => json!(format!("{} keys, from frame {first} to {last}", frames.len())),
        _ => json!(frames),
    }
}

fn get_object(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let object = find_object(ws, &text(args, "object")?.unwrap_or_default())?;
    let at = frame(args, "frame")?.unwrap_or(ws.frame);
    // Another frame is read from a copy, so Kaye stays on its own.
    let copy = (at != ws.frame).then(|| {
        let mut scene = ws.scene.clone();
        ws.animation.apply(&mut scene, at as f32);
        scene
    });
    let scene = copy.as_ref().unwrap_or(&ws.scene);
    let folder_of = |folder: Option<FolderId>| folder.filter(|f| scene.folder_is_live(*f)).map(|f| scene.folders[f].name.clone());
    let answer = match object {
        Object::Folder(folder) => {
            let rigs = live_objects(scene).into_iter().filter(|r| scene.rig_folder(*r) == Some(folder)).map(|r| scene.rigs[r].name.clone());
            let folders = live_folders(scene).into_iter().filter(|f| scene.folders[*f].parent == Some(folder)).map(|f| scene.folders[f].name.clone());
            json!({
                "name": scene.folders[folder].name,
                "kind": "Folder",
                "folder": folder_of(scene.folders[folder].parent),
                "contents": rigs.chain(folders).collect::<Vec<_>>(),
            })
        }
        Object::Rig(rig) => {
            let details = &scene.rigs[rig];
            let mut entry = json!({ "name": details.name, "kind": details.kind.label(), "folder": folder_of(details.folder), "visible": details.visible, "frame": at });
            match single_bone(scene, rig) {
                Some(bone) => {
                    let b = &scene.bones[bone];
                    entry["position"] = point(b.frame.pos);
                    entry["rotation"] = degrees(b.frame.rot);
                    if let crate::scene::BoneLink::Free { follow: Some(follow), .. } = b.link {
                        entry["follows"] = json!(format!("{}/{}", scene.rigs[scene.bones[follow].rig].name, scene.bones[follow].name));
                    }
                    if b.kind == BoneKind::Camera {
                        entry["fov"] = json!(round(b.value));
                        let effects: serde_json::Map<String, Value> = crate::camera_effects::effects_of(scene, bone)
                            .map(|(control, effect)| {
                                let numbers = crate::camera_effects::shown(scene, control, effect);
                                let settings: serde_json::Map<String, Value> = effect.settings().iter().zip(numbers).map(|(s, n)| (s.name.to_lowercase().replace(' ', "_"), json!(round(n)))).collect();
                                (effect.label().to_lowercase().replace(' ', "_"), Value::Object(settings))
                            })
                            .collect();
                        entry["effects"] = Value::Object(effects);
                    }
                    if let Some(part) = b.part {
                        let p = &scene.parts[part];
                        entry["shape"] = json!(p.shape.label());
                        entry["size"] = point(p.size);
                        entry["color"] = rgb(p.color);
                        entry["material"] = json!(p.material.label());
                        entry["transparency"] = json!(round(p.see_through()));
                        entry["locked"] = json!(p.locked);
                    }
                    entry["keys"] = keys_of(ws, bone);
                }
                None => {
                    entry["position"] = point(scene.rig_frame(rig).pos);
                    entry["rotation"] = degrees(details.placement.rot);
                    entry["joints"] = json!(scene.joints(rig).len());
                    entry["parts"] = json!(details.parts.iter().filter(|p| !scene.part_is_removed(**p)).count());
                    if let Some((min, max)) = scene.bounds(Some(rig)) {
                        entry["bounds"] = json!({ "min": point(min), "max": point(max) });
                    }
                }
            }
            let instances = instances_in(scene, rig);
            if !instances.is_empty() {
                entry["lights_and_effects"] = Value::Array(instances);
            }
            entry
        }
    };
    pretty(&answer)
}

fn delete_objects(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let Some(names) = super::names(args, "objects")? else {
        return Err("delete_objects needs objects.".to_string());
    };
    if names.is_empty() {
        return Err("objects is empty, so there's nothing to delete.".to_string());
    }
    let objects = names.iter().map(|n| find_object(ws, n)).collect::<Result<Vec<_>, _>>()?;
    let mut gone = Vec::new();
    for object in &objects {
        gone.extend(match *object {
            Object::Rig(rig) if !ws.scene.rigs[rig].removed => modifiers::delete_rig(&mut ws.scene, rig),
            Object::Folder(folder) if ws.scene.folder_is_live(folder) => modifiers::delete_folder(&mut ws.scene, folder),
            _ => Vec::new(),
        });
    }
    for bone in gone {
        ws.animation.forget_gone(&ws.scene, bone);
    }
    if ws.rig.is_some_and(|r| ws.scene.rigs[r].removed) {
        ws.rig = None;
    }
    ws.show();
    Ok(format!("Deleted {}.", list(names.iter().map(String::as_str))))
}
