//! Bones that meshes bend with, and which of them moves what, as the Rigging tab changes them.
//! It's all done to the rig as it stands at rest, and the pose is put back after.

use serde_json::json;

use super::{Args, Kind, Outcome, Spec, bone_names, find_bones, find_rig, plain, schema, text, vector};
use crate::math::Xf;
use crate::plugins::Workspace;
use crate::scene::{AtRest, BoneId, RigId};
use crate::skeleton::{self, Ready};
use crate::weights;

const ACTIONS: [&str; 8] = ["add", "move", "rename", "set_parent", "delete", "mirror", "ready_made", "attach"];
const READY: [&str; 4] = ["biped", "quadruped", "tail", "wings"];

pub(super) fn specs() -> Vec<Spec> {
    vec![Spec {
        name: "edit_bones",
        title: "Edit bones",
        description: "Build the skeleton a mesh bends with, as the Rigging tab does. add puts a bone at position, hanging from parent; move puts one at position and leaves what hangs from it; rename, set_parent and delete do as they say; mirror copies bones to the other side; ready_made fits a whole skeleton, or a tail or wings, to the mesh; attach works out which bones move each spot of the mesh, by how near they are through the body. Bones only move a mesh after attach, so finish with it. list_bones says where bones are.",
        kind: Kind::Change,
        schema: schema(
            json!({
                "rig": { "type": "string", "description": "The rig's name. Leave it out for the active rig." },
                "action": { "type": "string", "enum": ACTIONS },
                "bones": { "type": "array", "items": { "type": "string" }, "description": "The bones to change. move, rename and set_parent take one." },
                "name": { "type": "string", "description": "add and rename: what to call it." },
                "parent": { "type": "string", "description": "add, set_parent and ready_made: the bone to hang from, or \"\" for none." },
                "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "add and move: where the bone starts in the world at rest, in studs, as [x, y, z]." },
                "skeleton": { "type": "string", "enum": READY, "description": "ready_made: which one. biped and quadruped need a rig with no bones yet." },
            }),
            &["action"],
        ),
    }]
}

pub(super) fn run(name: &str, args: &Args, ws: &mut Workspace) -> Option<Result<Outcome, String>> {
    (name == "edit_bones").then(|| edit(ws, args).map(Outcome::Done))
}

fn edit(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    let was = std::mem::replace(&mut ws.scene.at_rest, AtRest(true, None));
    ws.scene.evaluate();
    let done = act(ws, rig, args);
    ws.scene.at_rest = was;
    ws.scene.evaluate();
    let said = done?;
    ws.show();
    Ok(said)
}

fn act(ws: &mut Workspace, rig: RigId, args: &Args) -> Result<String, String> {
    let action = text(args, "action")?.map(|a| plain(&a)).unwrap_or_default();
    let named = text(args, "name")?.unwrap_or_default();
    let position = vector(args, "position")?;
    let parent = match text(args, "parent")? {
        Some(name) if !name.is_empty() => Some(bone_called(ws, rig, &name)?),
        _ => None,
    };
    let bones = if args.contains_key("bones") { find_bones(ws, rig, args, Vec::new)? } else { Vec::new() };
    if let Some(other) = bones.iter().find(|b| !skeleton::is_bone(&ws.scene, **b)) {
        return Err(format!("{} is a joint between parts, not a bone in a mesh.", ws.scene.bones[*other].name));
    }
    let one = || match bones.as_slice() {
        [bone] => Ok(*bone),
        _ => Err(format!("{action} needs one bone in bones.")),
    };
    let some = || if bones.is_empty() { Err(format!("{action} needs bones.")) } else { Ok(()) };
    let place = || position.ok_or_else(|| format!("{action} needs position."));
    match action.as_str() {
        "add" => {
            let bone = skeleton::add(&mut ws.scene, rig, parent, place()?, &named)?;
            Ok(format!("Added {}.", ws.scene.bones[bone].name))
        }
        "move" => {
            let (bone, at) = (one()?, place()?);
            let turn = ws.scene.bones[bone].frame.rot;
            skeleton::set_frame(&mut ws.scene, bone, Xf::new(turn, at));
            Ok(format!("Moved {}.", ws.scene.bones[bone].name))
        }
        "rename" => {
            let bone = one()?;
            let old = ws.scene.bones[bone].name.clone();
            if named.is_empty() {
                return Err("rename needs name.".to_string());
            }
            if !skeleton::can_rename(&ws.scene, bone) {
                return Err(format!("{old} can't be renamed: its mesh is on Roblox, and goes by that name."));
            }
            skeleton::rename(&mut ws.scene, bone, &named);
            Ok(format!("{old} is now called {}.", ws.scene.bones[bone].name))
        }
        "setparent" => {
            let bone = one()?;
            if !args.contains_key("parent") {
                return Err("set_parent needs parent.".to_string());
            }
            skeleton::set_parent(&mut ws.scene, bone, parent)?;
            Ok(format!("{} hangs from {} now.", ws.scene.bones[bone].name, parent.map_or("nothing", |p| ws.scene.bones[p].name.as_str())))
        }
        "delete" => {
            some()?;
            let names = bone_names(ws, &bones);
            for gone in skeleton::delete(&mut ws.scene, &bones) {
                ws.animation.forget_gone(&ws.scene, gone);
            }
            ws.selected.retain(|b| !bones.contains(b));
            Ok(format!("Deleted {names}."))
        }
        "mirror" => {
            some()?;
            let made = skeleton::mirror(&mut ws.scene, &bones)?;
            Ok(format!("Mirrored to {}.", bone_names(ws, &made)))
        }
        "readymade" => {
            let wanted = text(args, "skeleton")?.ok_or("ready_made needs skeleton.")?;
            let which = Ready::ALL.into_iter().find(|r| plain(r.label()) == plain(&wanted)).ok_or_else(|| format!("There's no skeleton called {wanted}. There's {}.", READY.join(", ")))?;
            let from = parent.or_else(|| skeleton::bones(&ws.scene, rig).first().copied()).filter(|_| !which.is_whole());
            let made = skeleton::ready_made(&mut ws.scene, rig, which, from)?;
            Ok(format!("Added {}. They're placed by the mesh's shape, so check them before using attach.", bone_names(ws, &made)))
        }
        "attach" => {
            weights::attach(&mut ws.scene, rig)?;
            Ok("Attached the mesh to its bones.".to_string())
        }
        _ => Err(format!("edit_bones can't {action}. It can {}.", ACTIONS.join(", "))),
    }
}

fn bone_called(ws: &Workspace, rig: RigId, name: &str) -> Result<BoneId, String> {
    let wanted = plain(name);
    skeleton::bones(&ws.scene, rig).into_iter().find(|b| plain(&ws.scene.bones[*b].name) == wanted).ok_or_else(|| format!("There's no bone called {name} in that rig's mesh."))
}
