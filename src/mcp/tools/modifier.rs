//! Modifiers, as the Modifiers tab has them: adding one to a bone, setting everything its
//! card has, switching IK and FK, taking it off, and baking it into keys.

use glam::Vec3;
use serde_json::{Value, json};

use super::{Args, Kind, Outcome, Spec, bone_names, count, find_bone, find_bones, find_rig, flag, focus, frame, go, list, number, plain, pretty, round, schema, text, within};
use crate::modifiers::{self, Collides, Ik, IkEnd, MAX_LEAN, MAX_OBJECTS, Modifier, ModifierKind, RAGDOLL_KIND, SHAKE_KIND, SPRING_KIND};
use crate::camera_effects::{self, CameraEffect};
use crate::lighting::{self, Holds, LightSetting};
use crate::movers::{self, Does};
use crate::plugins::Workspace;
use crate::posing;
use crate::scene::{BoneId, BoneKind, BoneLink, RigId, Scene};

const KINDS: [(&str, u8); 20] = [
    ("ik", 0),
    ("unparent", 1),
    ("look_at", 2),
    ("copy_bone", 3),
    ("limit_rotation", 4),
    ("inherit_rotation", 5),
    ("ragdoll", RAGDOLL_KIND),
    ("spring", SPRING_KIND),
    ("shake", SHAKE_KIND),
    ("follow", movers::FOLLOW),
    ("orbit", movers::ORBIT),
    ("follow_path", movers::PATH),
    ("lag", movers::LAG),
    ("smart_bone", movers::SMART),
    ("dolly_zoom", movers::DOLLY_ZOOM),
    ("focus_on", movers::FOCUS_ON),
    ("limit_position", movers::LIMIT_POSITION),
    ("limit_distance", movers::LIMIT_DISTANCE),
    ("floor", movers::FLOOR),
    ("wave", movers::WAVE),
];

/// What each kind's card has, beyond enabled, which every one has.
fn takes(kind: u8) -> &'static [&'static str] {
    match kind {
        0 => &["influence", "mode", "chain", "end", "match_rotation", "pole", "twist", "lean", "bend_limit", "target_follows", "pole_follows", "snap_target", "top", "top_follows", "planted"],
        1 => &["influence", "mode", "position", "rotation", "follow", "hold_here"],
        2 => &["influence", "target_follows"],
        3 => &["source", "position", "rotation", "amount"],
        4 => &["x", "y", "z"],
        5 => &["influence"],
        RAGDOLL_KIND => &["influence", "gravity", "affects_body", "collides_with", "objects", "stiffness", "push", "push_direction", "push_lift"],
        SPRING_KIND => &["influence", "stiffness", "damping", "gravity"],
        movers::FOLLOW => &["influence", "target", "position", "rotation", "lag"],
        movers::ORBIT => &["influence", "target", "distance", "height", "start", "speed", "face"],
        movers::PATH => &["influence", "along", "points", "face", "closed"],
        movers::LAG => &["influence", "lag"],
        movers::SMART => &["influence", "target", "stiffness", "damping", "inertia", "gravity", "wind", "wind_direction", "gusts", "collides", "thickness", "hold"],
        movers::DOLLY_ZOOM => &["influence", "target", "width"],
        movers::FOCUS_ON => &["influence", "target"],
        movers::LIMIT_POSITION => &["influence", "x", "y", "z"],
        movers::LIMIT_DISTANCE => &["influence", "target", "min", "max"],
        movers::FLOOR => &["influence", "gap"],
        movers::WAVE => &["influence", "move_by", "turn_by", "speed", "start"],
        _ => &["influence", "move", "turn", "speed", "roughness", "seed"],
    }
}

const SETTINGS: [&str; 26] = [
    "enabled", "influence", "mode", "chain", "end", "match_rotation", "pole", "twist", "lean", "bend_limit", "target_follows", "pole_follows", "snap_target", "position", "rotation", "follow", "hold_here", "source", "amount", "x", "y", "z", "gravity", "affects_body", "objects", "stiffness",
];
const MORE_SETTINGS: [&str; 36] = ["inertia", "wind", "wind_direction", "gusts", "collides", "thickness", "hold", "target", "lag", "distance", "height", "start", "face", "along", "points", "closed", "width", "min", "max", "gap", "move_by", "turn_by", "influence", "damping", "top", "top_follows", "planted", "move", "turn", "speed", "roughness", "seed", "collides_with", "push", "push_direction", "push_lift"];

fn kind_names() -> String {
    list(KINDS.iter().map(|(name, _)| *name))
}

fn kind_of(name: &str) -> Result<u8, String> {
    let kind = match plain(name).as_str() {
        "ik" | "inversekinematics" => 0,
        "unparent" => 1,
        "lookat" => 2,
        "copybone" | "copy" => 3,
        "limitrotation" | "limit" => 4,
        "inheritrotation" | "inherit" => 5,
        "ragdoll" => RAGDOLL_KIND,
        "spring" => SPRING_KIND,
        "shake" => SHAKE_KIND,
        "follow" => movers::FOLLOW,
        "orbit" => movers::ORBIT,
        "followpath" | "path" => movers::PATH,
        "lag" => movers::LAG,
        "smartbone" | "hair" | "dampedtrack" => movers::SMART,
        "dollyzoom" => movers::DOLLY_ZOOM,
        "focuson" | "focus" => movers::FOCUS_ON,
        "limitposition" => movers::LIMIT_POSITION,
        "limitdistance" => movers::LIMIT_DISTANCE,
        "floor" => movers::FLOOR,
        "wave" => movers::WAVE,
        _ => return Err(format!("There's no modifier called \"{name}\". The kinds are: {}.", kind_names())),
    };
    Ok(kind)
}

fn kind_name(kind: u8) -> &'static str {
    KINDS.iter().find(|(_, k)| *k == kind).map_or("modifier", |(name, _)| name)
}

/// What Kaye calls a kind, as its card says.
fn label(kind: u8) -> &'static str {
    match kind {
        0 => "Inverse Kinematics",
        1 => "Unparent",
        2 => "Look At",
        3 => "Copy Bone",
        4 => "Limit Rotation",
        5 => "Inherit Rotation",
        RAGDOLL_KIND => "Ragdoll",
        SPRING_KIND => "Spring",
        SHAKE_KIND => "Shake",
        kind => movers::label(kind),
    }
}

fn with_smart(ws: &mut Workspace, index: usize, change: impl FnOnce(&mut movers::SmartBone)) {
    with(ws, index, |k| {
        if let ModifierKind::Mover(movers::Mover { does: Does::Smart(smart), .. }) = k {
            change(smart);
        }
    });
}

pub(super) fn specs() -> Vec<Spec> {
    let rig = json!({ "type": "string", "description": super::RIG });
    let bone = json!({ "type": "string", "description": "The bone the modifier is on, as list_bones gives it. A target stands for the bone it drives, except with shake and the kinds after it, which can go on a target, a camera or a shape too. For those two, name it as the rig and leave bone out. look_at, copy_bone and limit_rotation go on cameras and shapes as well." });
    let kind = json!({ "type": "string", "enum": KINDS.iter().map(|(name, _)| *name).collect::<Vec<_>>() });
    // Apart from the rest because the macro only takes so many at once.
    let shake = json!({
        "move": { "type": "number", "description": "shake: about how far it moves each way, in studs from 0 to 5." },
        "turn": { "type": "number", "description": "shake: about how far it turns each way, in degrees from 0 to 90." },
        "speed": { "type": "number", "description": "shake: how many times a second it changes its mind, from 0.1 to 30. orbit: degrees a second, from -360 to 360. wave: times a second, from 0 to 10." },
        "roughness": { "type": "number", "description": "shake: how much finer shaking there is on top, from 0 (smooth) to 1 (a rattle)." },
        "seed": { "type": "integer", "description": "shake: which shake it is, from 0 to 9999. Two with the same one shake the same." },
        "collides_with": { "type": "string", "enum": ["everything", "floor", "chosen"], "description": "ragdoll: what it lands on besides itself and the floor. everything is every rig and shape, and chosen is only its objects." },
        "push": { "type": "number", "description": "ragdoll: how fast it's sent flying as it's let loose, in studs per second from 0 to 200, for knockback." },
        "push_direction": { "type": "number", "description": "ragdoll: which way the push goes, in degrees from -180 to 180. 0 is the way the rig faces, 90 its right and 180 back." },
        "push_lift": { "type": "number", "description": "ragdoll: how far up from level the push goes, in degrees from -90 to 90." },
    });
    let movers = json!({
        "target": { "type": "string", "description": "follow, orbit, dolly_zoom, focus_on and limit_distance: what to go by. smart_bone: what its strands point at. A bone of the same rig, a camera's or shape's name, or \"Rig/Bone\" for another rig's, or \"none\"." },
        "lag": { "type": "number", "description": "follow and lag: how far behind it runs, in seconds from 0 to 1. lag smooths a camera's or shape's own movement." },
        "distance": { "type": "number", "description": "orbit: how far from the target, in studs." },
        "height": { "type": "number", "description": "orbit: how far up it looks down from, in degrees from -89 to 89." },
        "start": { "type": "number", "description": "orbit: where around it starts, in degrees. wave: how far into a wave it starts, from 0 to 1." },
        "face": { "type": "boolean", "description": "orbit: keeps looking at the target. follow_path: faces the way it's going." },
        "along": { "type": "number", "description": "follow_path: how far along the path it is on the frame, from 0 to 1. It's animated, and keyed unless key is false, so key 0 on one frame and 1 on a later one." },
        "points": { "type": "array", "items": { "type": "array", "items": { "type": "number" } }, "description": "follow_path: 2 to 16 spots in the world, each [x, y, z] in studs, for the curve to go through." },
        "closed": { "type": "boolean", "description": "follow_path: the path goes back round to its first point." },
        "width": { "type": "number", "description": "dolly_zoom: how much of the world stays in view at the target, from top to bottom in studs. Picking a target sets it from the view now." },
        "min": { "type": "number", "description": "limit_distance: the nearest it comes, in studs." },
        "max": { "type": "number", "description": "limit_distance: the furthest it goes, in studs." },
        "gap": { "type": "number", "description": "floor: how far above the ground it stops, in studs from 0 to 10." },
        "move_by": { "type": "array", "items": { "type": "number" }, "description": "wave: how far it moves each way as [x, y, z], in studs." },
        "turn_by": { "type": "array", "items": { "type": "number" }, "description": "wave: how far it turns each way as [x, y, z], in degrees." },
    });
    let smart = json!({
        "inertia": { "type": "number", "description": "smart_bone: how much of the body's movement it lags behind, from 0 (goes along with it) to 1." },
        "wind": { "type": "number", "description": "smart_bone: how hard wind blows on it, in studs per second squared from 0 to 200. 30 is a breeze on hair." },
        "wind_direction": { "type": "number", "description": "smart_bone: which way the wind blows, in degrees from -180 to 180. 0 is the way the rig faces, 90 its right and 180 back." },
        "gusts": { "type": "number", "description": "smart_bone: how much the wind comes and goes, from 0 (steady) to 1." },
        "collides": { "type": "boolean", "description": "smart_bone: keeps it out of the rest of the rig and the floor." },
        "thickness": { "type": "number", "description": "smart_bone: how far from those its middle stays, in studs from 0 to 1." },
        "hold": { "type": "boolean", "description": "smart_bone: the bone itself stays as it's posed and only what's below it swings. On from the start where several strands hang from it, as from a head." },
    });
    let settings = |rig: &Value, bone: &Value, kind: &Value| {
        let mut all = json!({
            "rig": rig,
            "bone": bone,
            "kind": kind,
            "enabled": { "type": "boolean", "description": "Any kind. Off hides its effect, as the eye on its card does, without taking it off." },
            "influence": { "type": "number", "description": "Every kind but copy_bone and limit_rotation: how strongly it acts, from 0 to 1. It's animated, and keyed unless key is false." },
            "mode": { "type": "string", "enum": ["ik", "fk", "unparent", "parent"], "description": "Switches a limb with nothing moving, keyed unless key is false: ik or fk for ik, unparent or parent for unparent." },
            "chain": { "type": "integer", "description": "ik: how many bones bend." },
            "end": { "type": "string", "enum": ["joint", "tip"], "description": "ik: which point of the bone goes to the target. tip is for one-bone limbs such as R6's." },
            "match_rotation": { "type": "boolean", "description": "ik: the bone takes the target's rotation, so a planted foot stays flat." },
            "pole": { "type": "boolean", "description": "ik: adds or takes away a pole, which the knee or elbow points toward." },
            "twist": { "type": "number", "description": "ik: turns the bend about the limb, in degrees from -180 to 180. With a pole, it's the pole angle." },
            "lean": { "type": "number", "description": "ik: how hard a one-bone limb leans as its end comes closer, from 0 to 2." },
            "bend_limit": { "description": "ik: the most a joint in the chain folds, in degrees from 10 to 180, or false for no limit." },
            "target_follows": { "type": "string", "description": "ik and look_at: a bone of the rig for the target to move with, or \"world\". It stays where it is now." },
            "pole_follows": { "type": "string", "description": "ik: a bone of the rig for the pole to move with, or \"world\"." },
            "top": { "type": "boolean", "description": "ik: adds or takes away the control at the hip or shoulder, named after the limb's first bone, such as \"LeftHip Top\". The limb hangs from it, so moving it takes the limb off the body, and turning it turns the knee." },
            "top_follows": { "type": "string", "description": "ik: a bone of the rig for the top control to move with, or \"world\"." },
            "planted": { "type": "boolean", "description": "ik: the foot stays on its target even out of reach, with the gap shared between hip, knee and ankle. A one-bone limb always does." },
            "snap_target": { "type": "boolean", "description": "ik: true moves the target onto the end of the limb, for switching to IK without a jump." },
            "position": { "type": "boolean", "description": "unparent: lets go of the parent's position. copy_bone: copies the source's position. follow: goes where the target goes." },
            "rotation": { "type": "boolean", "description": "unparent: lets go of the parent's rotation. copy_bone: copies the source's rotation. follow: turns as the target turns." },
            "follow": { "type": "string", "description": "unparent: a bone of the rig to follow in place of the parent, or \"world\" to stay still in the world." },
            "hold_here": { "type": "boolean", "description": "unparent: true holds the bone wherever it would be right now." },
            "source": { "type": "string", "description": "copy_bone: the bone to copy, or \"none\"." },
            "amount": { "type": "number", "description": "copy_bone: how strongly it copies, from 0 to 1." },
            "x": { "description": "limit_rotation: [min, max] in degrees for turns about X, or false to leave X free. limit_position: the same in studs." },
            "y": { "description": "limit_rotation: [min, max] in degrees for turns about Y, or false." },
            "z": { "description": "limit_rotation: [min, max] in degrees for turns about Z, or false." },
            "gravity": { "type": "number", "description": "ragdoll, spring and smart_bone: in studs per second squared, from 0 to 500. Roblox's is 196.2." },
            "affects_body": { "type": "boolean", "description": "ragdoll: the whole rig falls, and not only this limb." },
            "objects": { "type": "array", "items": { "type": "string" }, "description": "ragdoll: up to 8 rigs and shapes for it to land on, in place of the ones it had. Naming any sets collides_with to chosen." },
            "stiffness": { "type": "number", "description": "spring and smart_bone: how hard it's pulled back to its keys, from 0 (loose) to 1. ragdoll: how hard its joints hold on to what the keys say, from 0 (limp) to 1." },
            "damping": { "type": "number", "description": "spring and smart_bone: how soon it settles, from 0 (swings on) to 1." },
            "frame": { "type": "integer", "description": super::FRAME },
            "key": { "type": "boolean", "description": "Whether to key an influence or a switch of mode on the frame. True unless set to false." },
        });
        if let (Value::Object(all), Value::Object(shake)) = (&mut all, shake.clone()) {
            all.extend(shake);
        }
        if let (Value::Object(all), Value::Object(movers)) = (&mut all, movers.clone()) {
            all.extend(movers);
        }
        if let (Value::Object(all), Value::Object(smart)) = (&mut all, smart.clone()) {
            all.extend(smart);
        }
        all
    };
    vec![
        Spec {
            name: "add_modifier",
            title: "Add modifier",
            description: "Add a modifier to a bone, as the Modifiers tab does, and set anything it takes right away. ik has a foot or hand stay on a target named after it, such as \"LeftWrist IK\", while the body moves, and gives the hip or shoulder a control such as \"LeftShoulder Top\": pose and key either with set_pose. Any part of the limb will do for it. unparent frees a bone from its parent, look_at keeps it aimed at a target, copy_bone copies another bone, limit_rotation keeps turns in a range, inherit_rotation keeps a head looking the same way, ragdoll hands a limb or the body to gravity, spring has a bone and the chain below it swing behind, for hair and capes, smart_bone does that for everything below a bone, forks and all, so one on a head swings all its hair, with wind, something to point at, and the body to stay out of, and shake trembles a limb, an IK target, a camera or a shape, as strongly as its keyed influence says. For a camera, a shape or a limb: follow goes along with anything in the scene, orbit circles it, follow_path goes along a curve, limit_position, limit_distance and floor hold it back, and wave sways it. lag smooths out a camera or shape, dolly_zoom keeps a camera's subject the same size as it moves, and focus_on keeps its Depth of Field sharp on something.",
            kind: Kind::Change,
            schema: schema(settings(&rig, &bone, &kind), &["kind"]),
        },
        Spec {
            name: "set_modifier",
            title: "Set modifier",
            description: "Change a bone's modifier of a kind, as its card in the Modifiers tab does. Each setting says which kinds have it, and get_modifiers shows what they're set to.",
            kind: Kind::Change,
            schema: schema(settings(&rig, &bone, &kind), &["kind"]),
        },
        Spec {
            name: "set_camera_effect",
            title: "Set camera effect",
            description: "Add, change or take off one of a camera's effects, the same ones Roblox has. They show when looking through the camera and come with its export. Each setting is animated, and keyed unless key is false. get_object lists a camera's effects.",
            kind: Kind::Change,
            schema: schema(
                json!({
                    "camera": { "type": "string", "description": "The camera's name, as get_scene gives it." },
                    "effect": { "type": "string", "enum": CameraEffect::ALL.iter().map(|e| effect_name(e.label())).collect::<Vec<_>>() },
                    "settings": {
                        "type": "object",
                        "description": format!("What to set. {}", CameraEffect::ALL.iter().map(|e| format!("{} takes {}.", effect_name(e.label()), effect_settings(*e).iter().map(|(_, s)| format!("{} ({} to {})", effect_name(s.name), s.min, s.max)).collect::<Vec<_>>().join(", "))).collect::<Vec<_>>().join(" ")),
                        "additionalProperties": { "type": "number" }
                    },
                    "remove": { "type": "boolean", "description": "Takes the effect off." },
                    "frame": { "type": "integer", "description": super::FRAME },
                    "key": { "type": "boolean", "description": "Whether to key it on the frame. True unless set to false." },
                }),
                &["camera", "effect"],
            ),
        },
        Spec {
            name: "set_lighting",
            title: "Set lighting",
            description: "Change Lighting, the object with Roblox's own Lighting settings, and say what it's set to. With no settings it only says. They show in Accustomed shading, which set_view switches to. Each setting is animated on its own, and keyed only with key on.",
            kind: Kind::Change,
            schema: schema(
                json!({
                    "settings": { "type": "object", "description": format!("What to set: {}.", light_settings()) },
                    "frame": { "type": "integer", "description": super::FRAME },
                    "key": { "type": "boolean", "description": "Whether to key what's set on the frame. False unless set to true." },
                }),
                &[],
            ),
        },
        Spec {
            name: "get_modifiers",
            title: "Get modifiers",
            description: "Read the modifiers on a rig's bones, with everything each one is set to, such as an IK's target, chain and pole, and whether it's switched on. Leave bones out for the whole rig.",
            kind: Kind::Look,
            schema: schema(json!({ "rig": rig, "bones": { "type": "array", "items": { "type": "string" }, "description": super::BONES } }), &[]),
        },
        Spec {
            name: "remove_modifier",
            title: "Remove modifier",
            description: "Take a bone's modifier of a kind off, with its controls. The keys stay as they are.",
            kind: Kind::Change,
            schema: schema(json!({ "rig": rig, "bone": bone, "kind": kind }), &["bone", "kind"]),
        },
        Spec {
            name: "bake_modifiers",
            title: "Bake modifiers",
            description: "Turn what modifiers do into plain keys on every frame of the rig's animation, then take them off, as Bake to Keys does. Leave bones out for the whole rig, and kinds out for every kind.",
            kind: Kind::Change,
            schema: schema(
                json!({
                    "rig": rig,
                    "bones": { "type": "array", "items": { "type": "string" }, "description": "The bones the modifiers are on." },
                    "kinds": { "type": "array", "items": kind },
                }),
                &[],
            ),
        },
    ]
}

pub(super) fn run(name: &str, args: &Args, ws: &mut Workspace) -> Option<Result<Outcome, String>> {
    let text = match name {
        "add_modifier" => add_modifier(ws, args),
        "set_modifier" => set_modifier(ws, args),
        "set_camera_effect" => set_camera_effect(ws, args),
        "set_lighting" => set_lighting(ws, args),
        "get_modifiers" => get_modifiers(ws, args),
        "remove_modifier" => remove_modifier(ws, args),
        "bake_modifiers" => bake_modifiers(ws, args),
        _ => return None,
    };
    Some(text.map(Outcome::Done))
}

/// The bone and kind named. A control stands for the bone it drives, as clicking one shows
/// that bone's modifiers, and any part of a limb stands for its end when it's IK.
fn bone_and_kind(ws: &Workspace, args: &Args) -> Result<(RigId, BoneId, u8), String> {
    let rig = find_rig(ws, args)?;
    let kind = kind_of(&text(args, "kind")?.unwrap_or_default())?;
    let named = match (text(args, "bone")?, super::objects::single_bone(&ws.scene, rig)) {
        (None, Some(object)) => object,
        (None, None) => return Err(format!("Which bone of {}? list_bones gives their names.", ws.scene.rigs[rig].name)),
        (Some(name), _) => find_bone(ws, rig, &name)?,
    };
    if kind == SHAKE_KIND || kind >= movers::FOLLOW {
        let is_shake = ws.scene.bones[named].kind.is_hidden() || ws.scene.bones[named].kind == BoneKind::PathPoint;
        let bone = if is_shake { modifiers::owner_of(&ws.scene, named) } else { named };
        // A foot's goes on its IK target, as adding one in the window does.
        let has_one = index_of(&ws.scene, bone, kind).is_some();
        let bone = if has_one { bone } else { modifiers::control_of(&ws.scene, bone) };
        if kind != SHAKE_KIND && !movers::fits(kind, ws.scene.bones[bone].kind) {
            return Err(match kind {
                movers::LAG => "Lag goes on a camera, a shape or an IK target. For a limb, use spring.".to_string(),
                _ => format!("{} only goes on a camera.", label(kind)),
            });
        }
        return Ok((rig, bone, kind));
    }
    let bone = modifiers::owner_of(&ws.scene, named);
    let bone = match modifiers::ik_moving(&ws.scene, bone) {
        _ if kind != 0 => bone,
        Some(index) => ws.scene.modifiers[index].bone,
        None => modifiers::limb_tip(&ws.scene, bone),
    };
    let single = matches!(ws.scene.bones[bone].kind, BoneKind::Camera | BoneKind::Shape) && matches!(kind, 2..=4);
    if !ws.scene.bones[bone].kind.is_joint() && !single {
        return Err(format!("{} isn't a joint but a {}, and modifiers like that go on joints.", ws.scene.bones[bone].name, ws.scene.bones[bone].kind.label()));
    }
    Ok((rig, bone, kind))
}

fn index_of(scene: &Scene, bone: BoneId, kind: u8) -> Option<usize> {
    if kind == 0 { modifiers::ik_of(scene, bone) } else { scene.modifiers.iter().position(|m| m.bone == bone && m.kind.index() == kind) }
}

fn find_modifier(ws: &Workspace, bone: BoneId, kind: u8) -> Result<usize, String> {
    index_of(&ws.scene, bone, kind).ok_or_else(|| {
        let has: Vec<&str> = ws.scene.modifiers.iter().filter(|m| m.bone == bone).map(|m| label(m.kind.index())).collect();
        let name = &ws.scene.bones[bone].name;
        if has.is_empty() { format!("{name} has no modifiers.") } else { format!("{name} has no {}, only {}.", label(kind), list(has.into_iter())) }
    })
}

/// Says so when a setting isn't one this kind has.
fn check_settings(kind: u8, args: &Args) -> Result<(), String> {
    let has = takes(kind);
    for key in SETTINGS.iter().chain(MORE_SETTINGS.iter()) {
        if *key != "enabled" && args.get(*key).is_some_and(|v| !v.is_null()) && !has.contains(key) {
            return Err(format!("{} doesn't take {key}. It takes enabled, {}.", label(kind), has.join(", ")));
        }
    }
    Ok(())
}

fn has_settings(args: &Args) -> bool {
    SETTINGS.iter().chain(MORE_SETTINGS.iter()).any(|k| args.get(*k).is_some_and(|v| !v.is_null()))
}

fn add_modifier(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let (rig, bone, kind) = bone_and_kind(ws, args)?;
    check_settings(kind, args)?;
    let name = ws.scene.bones[bone].name.clone();
    if index_of(&ws.scene, bone, kind).is_some() {
        return Err(format!("{name} has {} already. Change it with set_modifier.", label(kind)));
    }
    focus(ws, rig);
    go(ws, frame(args, "frame")?);
    let scene = &mut ws.scene;
    match kind {
        0 => {
            modifiers::add_ik(scene, bone);
        }
        1 => modifiers::add_unparent(scene, bone),
        2 => {
            modifiers::add_look_at(scene, bone);
        }
        3 => modifiers::add_copy(scene, bone),
        4 => modifiers::add_limit(scene, bone),
        5 => modifiers::add_inherit(scene, bone),
        RAGDOLL_KIND => modifiers::add_ragdoll(scene, bone),
        SPRING_KIND => modifiers::add_spring(scene, bone),
        SHAKE_KIND => {
            modifiers::add_shake(scene, bone);
        }
        kind => {
            movers::add(scene, bone, kind);
        }
    }
    let index = find_modifier(ws, bone, kind)?;
    let label = ws.scene.modifiers[index].label();
    let mut text = format!("Added {label} to {name}");
    let said = if has_settings(args) { apply(ws, index, args)? } else { Vec::new() };
    if !said.is_empty() {
        text.push_str(&format!(", {}", said.join(", ")));
    }
    text.push('.');
    match ws.scene.modifiers[index].kind {
        ModifierKind::Ik(ik) => {
            text.push_str(&format!(" Pose and key \"{}\" to move the limb.", ws.scene.bones[ik.target].name));
            if let Some(top) = ik.top {
                text.push_str(&format!(" \"{}\" moves the top of it.", ws.scene.bones[top].name));
            }
        }
        ModifierKind::LookAt(look) => text.push_str(&format!(" Move and key \"{}\" to aim it.", ws.scene.bones[look.target].name)),
        ModifierKind::Mover(mover) if movers::needs_target(kind) && mover.target.is_none() => text.push_str(" It does nothing until it's given a target with set_modifier."),
        ModifierKind::Copy(copy) if copy.source.is_none() => text.push_str(" Give it a source with set_modifier."),
        _ => {}
    }
    Ok(text)
}

fn set_modifier(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let (rig, bone, kind) = bone_and_kind(ws, args)?;
    let index = find_modifier(ws, bone, kind)?;
    check_settings(kind, args)?;
    if !has_settings(args) {
        return Err(format!("set_modifier needs something to change. {} takes enabled, {}.", label(kind), takes(kind).join(", ")));
    }
    focus(ws, rig);
    go(ws, frame(args, "frame")?);
    let said = apply(ws, index, args)?;
    Ok(format!("{}'s {}: {}.", ws.scene.bones[bone].name, ws.scene.modifiers[index].label(), said.join(", ")))
}

/// A bone of the modifier's rig to follow, or `None` for the world. Anything that hangs from
/// `from` would chase its own tail, so it can't be one.
fn follow_bone(ws: &Workspace, args: &Args, key: &str, from: BoneId) -> Result<Option<Option<BoneId>>, String> {
    let Some(name) = text(args, key)? else {
        return Ok(None);
    };
    if name.is_empty() || ["world", "none", "nothing"].iter().any(|w| name.eq_ignore_ascii_case(w)) {
        return Ok(Some(None));
    }
    let scene = &ws.scene;
    if !scene.bones[from].kind.is_joint() {
        return target(ws, args, key, from);
    }
    let rig = scene.bones[from].rig;
    let bone = find_bone(ws, rig, &name)?;
    if !scene.bones[bone].kind.is_joint() {
        return Err(format!("{key} has to be a joint, and {} is an {}.", scene.bones[bone].name, scene.bones[bone].kind.label()));
    }
    if hangs_from(scene, bone, from) {
        return Err(format!("{} moves with {}, so following it would chase its own tail. Pick a bone it hangs from, or \"world\".", scene.bones[bone].name, scene.bones[from].name));
    }
    Ok(Some(Some(bone)))
}

/// Anything in the scene for something on `on` to go by, or `None` for nothing.
fn target(ws: &Workspace, args: &Args, key: &str, on: BoneId) -> Result<Option<Option<BoneId>>, String> {
    let Some(name) = text(args, key)? else {
        return Ok(None);
    };
    if name.is_empty() || ["world", "none", "nothing"].iter().any(|w| name.eq_ignore_ascii_case(w)) {
        return Ok(Some(None));
    }
    let scene = &ws.scene;
    let live = super::objects::live_objects(scene);
    let called = |name: &str| live.iter().copied().find(|r| scene.rigs[*r].name.eq_ignore_ascii_case(name.trim()));
    let bone = match name.rsplit_once('/') {
        Some((rig, bone)) => {
            let rig = called(rig).ok_or_else(|| format!("There's no rig called \"{rig}\"."))?;
            find_bone(ws, rig, bone)?
        }
        None => match called(&name).and_then(|r| super::objects::single_bone(scene, r)) {
            Some(object) => object,
            None if called(&name).is_some() => return Err(format!("{name} is a whole rig, so say which bone of it, as \"{name}/Head\".")),
            None => find_bone(ws, scene.bones[on].rig, &name)?,
        },
    };
    if movers::leads_back(scene, bone, on) {
        return Err(format!("{} moves with {}, so going by it would chase its own tail.", scene.bones[bone].name, scene.bones[on].name));
    }
    Ok(Some(Some(bone)))
}

fn effect_name(label: &str) -> String {
    label.to_lowercase().replace(' ', "_")
}

/// An effect's settings, with which control each is on, as a tint has one of its own.
fn effect_settings(effect: CameraEffect) -> Vec<(CameraEffect, camera_effects::Setting)> {
    let tint = if effect == CameraEffect::ColorCorrection { CameraEffect::Tint.settings() } else { &[] };
    effect.settings().iter().map(|s| (effect, *s)).chain(tint.iter().map(|s| (CameraEffect::Tint, *s))).collect()
}

fn set_camera_effect(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let name = text(args, "camera")?.unwrap_or_default();
    let rig = super::objects::live_objects(&ws.scene).into_iter().find(|r| ws.scene.rigs[*r].name.eq_ignore_ascii_case(name.trim()));
    let camera = rig.and_then(|r| super::objects::single_bone(&ws.scene, r)).filter(|b| ws.scene.bones[*b].kind == BoneKind::Camera).ok_or_else(|| format!("There's no camera called \"{name}\"."))?;
    let wanted = text(args, "effect")?.unwrap_or_default();
    let effect = CameraEffect::ALL.into_iter().find(|e| plain(e.label()) == plain(&wanted)).ok_or_else(|| format!("There's no effect called \"{wanted}\"."))?;
    let known = effect_settings(effect);
    // Everything's looked at first, so a mistake changes nothing.
    let mut sets = Vec::new();
    match args.get("settings") {
        None | Some(Value::Null) => {}
        Some(Value::Object(settings)) => {
            for (key, value) in settings {
                let (on, setting) = known.iter().find(|(_, s)| plain(s.name) == plain(key)).ok_or_else(|| format!("{} doesn't take {key}. It takes {}.", effect.label(), known.iter().map(|(_, s)| effect_name(s.name)).collect::<Vec<_>>().join(", ")))?;
                let value = value.as_f64().map(|v| v as f32).filter(|v| (setting.min..=setting.max).contains(v)).ok_or_else(|| format!("{key} should be a number from {} to {}.", setting.min, setting.max))?;
                sets.push((*on, *setting, value));
            }
        }
        Some(_) => return Err("settings should be an object of names and numbers.".to_string()),
    }
    let camera_name = ws.scene.bones[camera].name.clone();
    if flag(args, "remove")? == Some(true) {
        let control = camera_effects::find(&ws.scene, camera, effect).ok_or_else(|| format!("{camera_name} has no {}.", effect.label()))?;
        for gone in camera_effects::remove(&mut ws.scene, control) {
            ws.animation.forget_gone(&ws.scene, gone);
        }
        ws.show();
        return Ok(format!("Took {} off {camera_name}.", effect.label()));
    }
    go(ws, frame(args, "frame")?);
    let had = camera_effects::find(&ws.scene, camera, effect).is_some();
    camera_effects::add(&mut ws.scene, camera, effect);
    let mut touched = Vec::new();
    for (on, setting, value) in &sets {
        let control = camera_effects::find(&ws.scene, camera, *on).ok_or("That effect is missing its tint. Take it off and add it again.")?;
        camera_effects::set_number(&mut ws.scene.bones[control], setting.channel, *value);
        if !touched.contains(&control) {
            touched.push(control);
        }
    }
    ws.scene.evaluate();
    if flag(args, "key")?.unwrap_or(true) {
        for control in touched {
            ws.set_key(control);
        }
    }
    let said: Vec<String> = sets.iter().map(|(_, s, v)| format!("{} {}", s.name.to_lowercase(), round(*v))).collect();
    let what = if had { "Set" } else { "Added" };
    let ending = if said.is_empty() { String::new() } else { format!(": {}", said.join(", ")) };
    Ok(format!("{what} {} on {camera_name}{ending}.", effect.label()))
}

fn light_settings() -> String {
    let what = |s: LightSetting| match s.holds() {
        Holds::Number { min, max, .. } => format!("{} ({min} to {max})", effect_name(s.label())),
        Holds::Color => format!("{} (a color)", effect_name(s.label())),
        Holds::Switch => format!("{} (true or false)", effect_name(s.label())),
    };
    LightSetting::ALL.map(what).join(", ")
}

fn set_lighting(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let mut sets = Vec::new();
    match args.get("settings") {
        None | Some(Value::Null) => {}
        Some(Value::Object(settings)) => {
            for (key, value) in settings {
                let setting = LightSetting::ALL.into_iter().find(|s| plain(s.label()) == plain(key)).ok_or_else(|| format!("Lighting doesn't have {key}. It has {}.", light_settings()))?;
                let numbers = match setting.holds() {
                    Holds::Number { min, max, .. } => {
                        let number = value.as_f64().map(|v| v as f32).filter(|v| (min..=max).contains(v)).ok_or_else(|| format!("{key} should be a number from {min} to {max}."))?;
                        Vec3::X * number
                    }
                    Holds::Color => super::color(settings, key)?.map(Vec3::from).ok_or_else(|| format!("{key} should be a color."))?,
                    Holds::Switch => Vec3::X * f32::from(u8::from(value.as_bool().ok_or_else(|| format!("{key} should be true or false."))?)),
                };
                sets.push((setting, numbers));
            }
        }
        Some(_) => return Err("settings should be an object of names and values.".to_string()),
    }
    go(ws, frame(args, "frame")?);
    if !sets.is_empty() {
        lighting::add(&mut ws.scene);
        let key = flag(args, "key")?.unwrap_or(false);
        for (setting, numbers) in &sets {
            let control = lighting::find(&ws.scene, *setting).ok_or("Lighting is missing that setting.")?;
            ws.scene.bones[control].pose.pos = *numbers;
            // One with keys already would go back to them.
            if key || ws.animation.tracks.contains_key(&control) {
                ws.set_key(control);
            }
        }
        ws.scene.evaluate();
    }
    let now = lighting::of(&ws.scene);
    let said = LightSetting::ALL.map(|s| {
        let numbers = s.read(&now);
        let value = match s.holds() {
            Holds::Number { .. } => round(numbers.x).to_string(),
            Holds::Color => super::rgb(numbers.to_array()).to_string(),
            Holds::Switch => (numbers.x > 0.5).to_string(),
        };
        format!("{} {value}", s.label().to_lowercase())
    });
    Ok(format!("{} {}.", if sets.is_empty() { "Lighting is" } else { "Set Lighting. It's now" }, said.join(", ")))
}

fn hangs_from(scene: &Scene, mut at: BoneId, bone: BoneId) -> bool {
    for _ in 0..=scene.bones.len() {
        if at == bone {
            return true;
        }
        match scene.bones[at].parent {
            Some(parent) => at = parent,
            None => return false,
        }
    }
    false
}

fn with<T>(ws: &mut Workspace, index: usize, change: impl FnOnce(&mut ModifierKind) -> T) -> T {
    change(&mut ws.scene.modifiers[index].kind)
}

/// A limit for one axis: [min, max], or false for none.
fn axis_limit(args: &Args, key: &str, most: f32, unit: &str) -> Result<Option<Option<(f32, f32)>>, String> {
    let wrong = || format!("{key} should be [min, max] in {unit}, from -{most} to {most}, or false.");
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(false)) => Ok(Some(None)),
        Some(Value::Array(pair)) if pair.len() == 2 => {
            let (low, high) = (pair[0].as_f64().ok_or_else(wrong)? as f32, pair[1].as_f64().ok_or_else(wrong)? as f32);
            if !(-most..=most).contains(&low) || !(-most..=most).contains(&high) {
                return Err(wrong());
            }
            if low > high {
                return Err(format!("{key}'s min, {low}, is past its max, {high}."));
            }
            Ok(Some(Some((low, high))))
        }
        Some(_) => Err(wrong()),
    }
}

/// Takes the keys of controls that have gone, and says where the modifier is in the list now,
/// since a Shake on one of them went too.
fn forget(ws: &mut Workspace, modifier: Modifier, gone: Vec<BoneId>) -> usize {
    for bone in gone {
        ws.animation.forget_gone(&ws.scene, bone);
    }
    let same = |m: &Modifier| (m.bone, m.kind.index(), m.influence_bone()) == (modifier.bone, modifier.kind.index(), modifier.influence_bone());
    ws.scene.modifiers.iter().position(same).expect("only what was on its controls went")
}

/// Makes every setting given, in an order where each leaves the next where it should be,
/// and says what changed.
fn apply(ws: &mut Workspace, mut index: usize, args: &Args) -> Result<Vec<String>, String> {
    let modifier = ws.scene.modifiers[index];
    let bone = modifier.bone;
    let key = flag(args, "key")?.unwrap_or(true);
    let mut said = Vec::new();
    if let Some(enabled) = flag(args, "enabled")? {
        ws.scene.modifiers[index].enabled = enabled;
        said.push(if enabled { "shown".to_string() } else { "hidden".to_string() });
    }
    match modifier.kind {
        ModifierKind::Ik(ik) => {
            if let Some(end) = text(args, "end")? {
                let end = match plain(&end).as_str() {
                    "joint" => IkEnd::Joint,
                    "tip" => IkEnd::Tip,
                    _ => return Err("end is joint or tip.".to_string()),
                };
                modifiers::set_limb(&mut ws.scene, index, ik.chain, end);
                modifiers::snap_target(&mut ws.scene, index);
                said.push(format!("ending at its {}", end.label().to_lowercase()));
            }
            if let Some(chain) = number(args, "chain")? {
                let end = if let ModifierKind::Ik(ik) = ws.scene.modifiers[index].kind { ik.end } else { ik.end };
                let longest = modifiers::longest_chain(&ws.scene, bone, end);
                if chain.fract() != 0.0 || chain < 1.0 || chain as usize > longest {
                    return Err(format!("chain goes from 1 to {longest} bones here."));
                }
                modifiers::set_limb(&mut ws.scene, index, chain as usize, end);
                said.push(format!("bending {}", count(chain as usize, "bone")));
            }
            if let Some(matched) = flag(args, "match_rotation")? {
                with(ws, index, |k| {
                    if let ModifierKind::Ik(ik) = k {
                        ik.match_rotation = matched;
                    }
                });
                said.push(if matched { "matching the target's rotation" } else { "keeping its own rotation" }.to_string());
            }
            if let Some(pole) = flag(args, "pole")? {
                let has = matches!(ws.scene.modifiers[index].kind, ModifierKind::Ik(ik) if ik.pole.is_some());
                if pole && !has {
                    modifiers::add_pole(&mut ws.scene, index);
                } else if !pole && has {
                    let gone = modifiers::remove_pole(&mut ws.scene, index);
                    index = forget(ws, modifier, gone);
                }
                said.push(match ws.scene.modifiers[index].kind {
                    ModifierKind::Ik(ik) if ik.pole.is_some() => format!("with the pole \"{}\"", ws.scene.bones[ik.pole.unwrap_or(bone)].name),
                    _ => "with no pole".to_string(),
                });
            }
            if let Some(top) = flag(args, "top")? {
                if top {
                    modifiers::add_top(&mut ws.scene, index);
                } else {
                    let gone = modifiers::remove_top(&mut ws.scene, index);
                    index = forget(ws, modifier, gone);
                }
                said.push(match ws.scene.modifiers[index].kind {
                    ModifierKind::Ik(Ik { top: Some(top), .. }) => format!("with the top control \"{}\"", ws.scene.bones[top].name),
                    _ => "with no top control".to_string(),
                });
            }
            if let Some(planted) = flag(args, "planted")? {
                let one_bone = matches!(ws.scene.modifiers[index].kind, ModifierKind::Ik(ik) if ik.is_one_bone());
                if one_bone && !planted {
                    return Err("A limb of one bone always stays planted, since its top is what gives way.".to_string());
                }
                if !one_bone {
                    modifiers::set_planted(&mut ws.scene, index, planted);
                }
                said.push(if planted { "kept planted" } else { "let off its target when it's out of reach" }.to_string());
            }
            if let Some(twist) = within(args, "twist", -180.0, 180.0)? {
                with(ws, index, |k| {
                    if let ModifierKind::Ik(ik) = k {
                        ik.twist = twist;
                    }
                });
                said.push(format!("twisted {}\u{b0}", round(twist)));
            }
            if let Some(lean) = within(args, "lean", 0.0, MAX_LEAN)? {
                with(ws, index, |k| {
                    if let ModifierKind::Ik(ik) = k {
                        ik.lean = lean;
                    }
                });
                said.push(format!("leaning {}", round(lean)));
            }
            let limit = match args.get("bend_limit") {
                None | Some(Value::Null) => None,
                Some(Value::Bool(on)) => Some(on.then_some(150.0)),
                Some(_) => Some(Some(within(args, "bend_limit", 10.0, 180.0)?.unwrap_or(150.0))),
            };
            if let Some(limit) = limit {
                with(ws, index, |k| {
                    if let ModifierKind::Ik(ik) = k {
                        ik.limit = limit;
                    }
                });
                said.push(limit.map_or_else(|| "with no bend limit".to_string(), |l| format!("folding at most {}\u{b0}", round(l))));
            }
            let ModifierKind::Ik(now) = ws.scene.modifiers[index].kind else { unreachable!("it's still IK") };
            let root = modifiers::chain_of(&ws.scene, bone, &now).first().copied().unwrap_or(bone);
            if let Some(follow) = follow_bone(ws, args, "target_follows", root)? {
                modifiers::set_follow(&mut ws.scene, now.target, follow);
                said.push(format!("its target following {}", follow.map_or("the world".to_string(), |b| ws.scene.bones[b].name.clone())));
            }
            if let Some(follow) = follow_bone(ws, args, "pole_follows", root)? {
                let pole = now.pole.ok_or("It has no pole to follow anything. Give it one with pole: true.")?;
                modifiers::set_follow(&mut ws.scene, pole, follow);
                said.push(format!("its pole following {}", follow.map_or("the world".to_string(), |b| ws.scene.bones[b].name.clone())));
            }
            if let Some(follow) = follow_bone(ws, args, "top_follows", root)? {
                let top = now.top.ok_or("It has no top control to follow anything. Give it one with top: true.")?;
                modifiers::set_follow(&mut ws.scene, top, follow);
                said.push(format!("its top control following {}", follow.map_or("the world".to_string(), |b| ws.scene.bones[b].name.clone())));
            }
            if flag(args, "snap_target")? == Some(true) {
                modifiers::snap_target(&mut ws.scene, index);
                said.push("its target snapped to the bone".to_string());
            }
            if let Some(mode) = text(args, "mode")? {
                let on = match plain(&mode).as_str() {
                    "ik" => true,
                    "fk" => false,
                    _ => return Err("An ik's mode is ik or fk.".to_string()),
                };
                if modifiers::is_on(&ws.scene, index) != on {
                    posing::switch_ik(&mut ws.scene, &mut ws.animation, index, on, key.then_some(ws.frame));
                }
                said.push(format!("switched to {}", if on { "IK" } else { "FK" }));
            }
        }
        ModifierKind::Unparent(_) => {
            for (key, name) in [("position", "position"), ("rotation", "rotation")] {
                if let Some(on) = flag(args, key)? {
                    with(ws, index, |k| {
                        if let ModifierKind::Unparent(u) = k {
                            if key == "position" { u.position = on } else { u.rotation = on }
                        }
                    });
                    said.push(format!("{} its parent's {name}", if on { "letting go of" } else { "keeping" }));
                }
            }
            if let Some(anchor) = follow_bone(ws, args, "follow", bone)? {
                modifiers::set_anchor(&mut ws.scene, index, anchor);
                said.push(format!("following {}", anchor.map_or("the world".to_string(), |b| ws.scene.bones[b].name.clone())));
            }
            if flag(args, "hold_here")? == Some(true) {
                modifiers::hold_here(&mut ws.scene, index);
                said.push("held where it is".to_string());
            }
            if let Some(mode) = text(args, "mode")? {
                let on = match plain(&mode).as_str() {
                    "unparent" | "unparented" => true,
                    "parent" | "parented" => false,
                    _ => return Err("An unparent's mode is unparent or parent.".to_string()),
                };
                if modifiers::is_on(&ws.scene, index) != on {
                    posing::switch_unparent(&mut ws.scene, &mut ws.animation, index, on, key.then_some(ws.frame));
                }
                said.push(if on { "unparented" } else { "parented" }.to_string());
            }
        }
        ModifierKind::LookAt(look) => {
            if let Some(follow) = follow_bone(ws, args, "target_follows", bone)? {
                if follow.is_some_and(|f| crate::movers::leads_back(&ws.scene, f, look.target)) {
                    return Err("Its target can't follow itself, or something that follows it.".to_string());
                }
                modifiers::set_follow(&mut ws.scene, look.target, follow);
                said.push(format!("its target following {}", follow.map_or("the world".to_string(), |b| ws.scene.bones[b].name.clone())));
            }
        }
        ModifierKind::Copy(_) => {
            if let Some(source) = follow_bone(ws, args, "source", bone)? {
                modifiers::set_copy_source(&mut ws.scene, index, source);
                said.push(format!("copying {}", source.map_or("nothing".to_string(), |b| ws.scene.bones[b].name.clone())));
            }
            for key in ["position", "rotation"] {
                if let Some(on) = flag(args, key)? {
                    with(ws, index, |k| {
                        if let ModifierKind::Copy(c) = k {
                            if key == "position" { c.position = on } else { c.rotation = on }
                        }
                    });
                    said.push(format!("{} {key}", if on { "copying" } else { "not copying" }));
                }
            }
            if let Some(amount) = within(args, "amount", 0.0, 1.0)? {
                with(ws, index, |k| {
                    if let ModifierKind::Copy(c) = k {
                        c.amount = amount;
                    }
                });
                said.push(format!("copying {}%", (amount * 100.0).round()));
            }
        }
        ModifierKind::Limit(_) => {
            for (axis, key) in ["x", "y", "z"].into_iter().enumerate() {
                if let Some(limit) = axis_limit(args, key, 360.0, "degrees")? {
                    with(ws, index, |k| {
                        if let ModifierKind::Limit(l) = k {
                            l.axes[axis] = limit.is_some();
                            if let Some((low, high)) = limit {
                                (l.min[axis], l.max[axis]) = (low, high);
                            }
                        }
                    });
                    said.push(limit.map_or_else(|| format!("{} free", key.to_uppercase()), |(low, high)| format!("{} from {}\u{b0} to {}\u{b0}", key.to_uppercase(), round(low), round(high))));
                }
            }
        }
        ModifierKind::Inherit(_) => {}
        ModifierKind::Ragdoll(_) => {
            for (key, least, most) in [("gravity", 0.0, 500.0), ("stiffness", 0.0, 1.0), ("push", 0.0, 200.0), ("push_direction", -180.0, 180.0), ("push_lift", -90.0, 90.0)] {
                if let Some(value) = within(args, key, least, most)? {
                    with(ws, index, |k| {
                        if let ModifierKind::Ragdoll(r) = k {
                            match key {
                                "gravity" => r.gravity = value,
                                "stiffness" => r.stiffness = value,
                                "push" => r.push = value,
                                "push_direction" => r.push_direction = value,
                                _ => r.push_lift = value,
                            }
                        }
                    });
                    said.push(format!("{} {}", key.replace('_', " "), round(value)));
                }
            }
            if let Some(whole) = flag(args, "affects_body")? {
                with(ws, index, |k| {
                    if let ModifierKind::Ragdoll(r) = k {
                        r.affects_body = whole;
                    }
                });
                said.push(if whole { "the whole body falling" } else { "only this limb falling" }.to_string());
            }
            if let Some(names) = super::names(args, "objects")? {
                let own = ws.scene.bones[bone].rig;
                let live = super::objects::live_objects(&ws.scene);
                let mut rigs = Vec::new();
                for name in &names {
                    let rig = live.iter().copied().find(|r| ws.scene.rigs[*r].name.eq_ignore_ascii_case(name.trim())).ok_or_else(|| format!("There's no rig or shape called \"{name}\"."))?;
                    if rig == own {
                        return Err("A ragdoll can't land on its own rig.".to_string());
                    }
                    if !rigs.contains(&rig) {
                        rigs.push(rig);
                    }
                }
                if rigs.len() > MAX_OBJECTS {
                    return Err(format!("A ragdoll lands on at most {MAX_OBJECTS} objects."));
                }
                with(ws, index, |k| {
                    if let ModifierKind::Ragdoll(r) = k {
                        r.objects = std::array::from_fn(|i| rigs.get(i).copied());
                        if !rigs.is_empty() {
                            r.collides = Collides::Chosen;
                        }
                    }
                });
                said.push(if names.is_empty() { "with no objects chosen".to_string() } else { format!("landing on {}", list(names.iter().map(String::as_str))) });
            }
            if let Some(what) = text(args, "collides_with")? {
                let collides = Collides::ALL.into_iter().find(|c| c.label().eq_ignore_ascii_case(what.trim())).ok_or("collides_with is everything, floor or chosen.")?;
                with(ws, index, |k| {
                    if let ModifierKind::Ragdoll(r) = k {
                        r.collides = collides;
                    }
                });
                said.push(format!("colliding with {}", collides.label().to_lowercase()));
            }
        }
        ModifierKind::Spring(_) => {
            for (key, most) in [("stiffness", 1.0), ("damping", 1.0), ("gravity", 500.0)] {
                if let Some(value) = within(args, key, 0.0, most)? {
                    with(ws, index, |k| {
                        if let ModifierKind::Spring(s) = k {
                            match key {
                                "stiffness" => s.stiffness = value,
                                "damping" => s.damping = value,
                                _ => s.gravity = value,
                            }
                        }
                    });
                    said.push(format!("{key} {}", round(value)));
                }
            }
        }
        ModifierKind::Shake(_) => {
            for (key, least, most) in [("move", 0.0, 5.0), ("turn", 0.0, 90.0), ("speed", 0.1, 30.0), ("roughness", 0.0, 1.0), ("seed", 0.0, 9999.0)] {
                if let Some(value) = within(args, key, least, most)? {
                    with(ws, index, |k| {
                        if let ModifierKind::Shake(s) = k {
                            match key {
                                "move" => s.movement = value,
                                "turn" => s.turn = value,
                                "speed" => s.speed = value,
                                "roughness" => s.roughness = value,
                                _ => s.seed = value as u32,
                            }
                        }
                    });
                    said.push(format!("{key} {}", round(value)));
                }
            }
        }
        ModifierKind::Mover(mover) => {
            if let Some(target) = target(ws, args, "target", bone)? {
                movers::set_target(&mut ws.scene, index, target);
                said.push(format!("going by {}", target.map_or("nothing".to_string(), |b| ws.scene.bones[b].name.clone())));
            }
            let speed = if matches!(mover.does, Does::Wave { .. }) { (0.0, 10.0) } else { (-360.0, 360.0) };
            let start = if matches!(mover.does, Does::Wave { .. }) { (0.0, 1.0) } else { (-360.0, 360.0) };
            for (key, least, most) in [("lag", 0.0, 1.0), ("distance", 0.0, 2048.0), ("height", -89.0, 89.0), ("start", start.0, start.1), ("speed", speed.0, speed.1), ("width", 0.1, 2048.0), ("min", 0.0, 2048.0), ("max", 0.0, 2048.0), ("gap", 0.0, 10.0)] {
                if let Some(value) = within(args, key, least, most)? {
                    with(ws, index, |k| {
                        let ModifierKind::Mover(mover) = k else { return };
                        match (&mut mover.does, key) {
                            (Does::Follow { lag, .. }, "lag") => *lag = value,
                            (Does::Lag { seconds }, "lag") => *seconds = value,
                            (Does::Orbit { distance, .. }, "distance") => *distance = value,
                            (Does::Orbit { height, .. }, "height") => *height = value,
                            (Does::Orbit { start, .. } | Does::Wave { start, .. }, "start") => *start = value,
                            (Does::Orbit { speed, .. } | Does::Wave { speed, .. }, "speed") => *speed = value,
                            (Does::DollyZoom { width }, "width") => *width = value,
                            (Does::LimitDistance { min, .. }, "min") => *min = value,
                            (Does::LimitDistance { max, .. }, "max") => *max = value,
                            (Does::Floor { gap }, "gap") => *gap = value,
                            _ => {}
                        }
                    });
                    said.push(format!("{key} {}", round(value)));
                }
            }
            let (position, rotation) = (flag(args, "position")?, flag(args, "rotation")?);
            if position.is_some() || rotation.is_some() {
                let mut target = None;
                with(ws, index, |k| {
                    if let ModifierKind::Mover(mover) = k {
                        target = mover.target;
                        if let Does::Follow { position: p, rotation: r, .. } = &mut mover.does {
                            (*p, *r) = (position.unwrap_or(*p), rotation.unwrap_or(*r));
                        }
                    }
                });
                movers::set_target(&mut ws.scene, index, target);
                said.push(format!("{} its position and {} its rotation", if position != Some(false) { "following" } else { "leaving" }, if rotation != Some(false) { "following" } else { "leaving" }));
            }
            for (key, least, most) in [("stiffness", 0.0, 1.0), ("damping", 0.0, 1.0), ("inertia", 0.0, 1.0), ("gravity", 0.0, 500.0), ("wind", 0.0, 200.0), ("wind_direction", -180.0, 180.0), ("gusts", 0.0, 1.0), ("thickness", 0.0, 1.0)] {
                if let Some(value) = within(args, key, least, most)? {
                    with_smart(ws, index, |s| {
                        *match key {
                            "stiffness" => &mut s.stiffness,
                            "damping" => &mut s.damping,
                            "inertia" => &mut s.inertia,
                            "gravity" => &mut s.gravity,
                            "wind" => &mut s.wind,
                            "wind_direction" => &mut s.wind_direction,
                            "gusts" => &mut s.gusts,
                            _ => &mut s.thickness,
                        } = value;
                    });
                    said.push(format!("{key} {}", round(value)));
                }
            }
            for (key, on) in [("collides", flag(args, "collides")?), ("hold", flag(args, "hold")?)] {
                if let Some(on) = on {
                    with_smart(ws, index, |s| if key == "hold" { s.hold = on } else { s.collides = on });
                    said.push(format!("{key} {}", if on { "on" } else { "off" }));
                }
            }
            for (key, on) in [("face", flag(args, "face")?), ("closed", flag(args, "closed")?)] {
                if let Some(on) = on {
                    with(ws, index, |k| {
                        let ModifierKind::Mover(mover) = k else { return };
                        match (&mut mover.does, key) {
                            (Does::Orbit { face, .. } | Does::Path { face, .. }, "face") => *face = on,
                            (Does::Path { closed, .. }, "closed") => *closed = on,
                            _ => {}
                        }
                    });
                    said.push(format!("{key} {}", if on { "on" } else { "off" }));
                }
            }
            for key in ["move_by", "turn_by"] {
                if let Some(by) = super::vector(args, key)? {
                    with(ws, index, |k| {
                        if let ModifierKind::Mover(movers::Mover { does: Does::Wave { movement, turn, .. }, .. }) = k {
                            if key == "move_by" { *movement = by } else { *turn = by }
                        }
                    });
                    said.push(format!("{} by {}, {}, {}", if key == "move_by" { "moving" } else { "turning" }, round(by.x), round(by.y), round(by.z)));
                }
            }
            if matches!(mover.does, Does::LimitPosition { .. }) {
                for (axis, key) in ["x", "y", "z"].into_iter().enumerate() {
                    if let Some(limit) = axis_limit(args, key, 2048.0, "studs")? {
                        with(ws, index, |k| {
                            if let ModifierKind::Mover(movers::Mover { does: Does::LimitPosition { axes, min, max }, .. }) = k {
                                axes[axis] = limit.is_some();
                                if let Some((low, high)) = limit {
                                    (min[axis], max[axis]) = (low, high);
                                }
                            }
                        });
                        said.push(limit.map_or_else(|| format!("{} free", key.to_uppercase()), |(low, high)| format!("{} from {} to {}", key.to_uppercase(), round(low), round(high))));
                    }
                }
            }
            if let Some(Value::Array(spots)) = args.get("points") {
                let wrong = "points should be 2 to 16 spots, each [x, y, z].";
                let spot = |v: &Value| -> Option<glam::Vec3> {
                    let [x, y, z] = v.as_array()?.as_slice() else { return None };
                    Some(glam::Vec3::new(x.as_f64()? as f32, y.as_f64()? as f32, z.as_f64()? as f32)).filter(|v| v.is_finite())
                };
                let spots: Vec<glam::Vec3> = spots.iter().map(spot).collect::<Option<_>>().filter(|s: &Vec<_>| (2..=movers::MAX_POINTS).contains(&s.len())).ok_or(wrong)?;
                let gone = movers::set_points(&mut ws.scene, index, &spots);
                index = forget(ws, modifier, gone);
                said.push(format!("through {} points", spots.len()));
            }
            if let Some(along) = within(args, "along", 0.0, 1.0)? {
                ws.scene.bones[mover.control].pose.pos.x = along;
                ws.scene.evaluate();
                if key {
                    ws.set_key(mover.control);
                }
                said.push(format!("{}% along{}", (along * 100.0).round(), if key { format!(", keyed on frame {}", ws.frame) } else { String::new() }));
            }
        }
    }
    if let Some(influence) = within(args, "influence", 0.0, 1.0)? {
        let carrier = ws.scene.modifiers[index].influence_bone().ok_or("It has no influence.")?;
        ws.scene.bones[carrier].value = influence;
        ws.scene.evaluate();
        if key {
            ws.set_key(carrier);
        }
        let keyed = if key { format!(", keyed on frame {}", ws.frame) } else { String::new() };
        said.push(format!("influence {}{keyed}", round(influence)));
    }
    ws.scene.evaluate();
    Ok(said)
}

fn follows(scene: &Scene, control: BoneId) -> Value {
    match scene.bones[control].link {
        BoneLink::Free { follow: Some(follow), .. } => json!(scene.bones[follow].name),
        _ => json!("world"),
    }
}

fn describe(scene: &Scene, index: usize) -> Value {
    let modifier: Modifier = scene.modifiers[index];
    let name = |b: BoneId| json!(scene.bones[b].name);
    let mut entry = json!({
        "bone": scene.bones[modifier.bone].name,
        "kind": kind_name(modifier.kind.index()),
        "enabled": modifier.enabled,
    });
    if let Some(carrier) = modifier.influence_bone() {
        entry["influence"] = json!(round(scene.bones[carrier].value));
    }
    let on = modifiers::is_on(scene, index);
    let fields = match modifier.kind {
        ModifierKind::Ik(ik) => {
            let mut fields = json!({
                "mode": if on { "ik" } else { "fk" },
                "target": name(ik.target),
                "target_follows": follows(scene, ik.target),
                "match_rotation": ik.match_rotation,
                "twist": round(ik.twist),
                "lean": round(ik.lean),
                "planted": ik.stays_planted(),
                "chain": ik.chain,
                "longest_chain": modifiers::longest_chain(scene, modifier.bone, ik.end),
                "end": ik.end.label().to_lowercase(),
                "bend_limit": ik.limit.map_or(json!(false), |l| json!(round(l))),
            });
            if let Some(top) = ik.top {
                fields["top"] = name(top);
                fields["top_follows"] = follows(scene, top);
            }
            if let Some(pole) = ik.pole {
                fields["pole"] = name(pole);
                fields["pole_follows"] = follows(scene, pole);
            }
            fields
        }
        ModifierKind::Unparent(u) => json!({
            "mode": if on { "unparent" } else { "parent" },
            "position": u.position,
            "rotation": u.rotation,
            "follow": u.anchor.map_or(json!("world"), name),
        }),
        ModifierKind::LookAt(look) => json!({ "target": name(look.target), "target_follows": follows(scene, look.target) }),
        ModifierKind::Copy(copy) => json!({
            "source": copy.source.map_or(json!("none"), name),
            "position": copy.position,
            "rotation": copy.rotation,
            "amount": round(copy.amount),
        }),
        ModifierKind::Limit(limit) => {
            let axis = |i: usize| if limit.axes[i] { json!([round(limit.min[i]), round(limit.max[i])]) } else { json!(false) };
            json!({ "x": axis(0), "y": axis(1), "z": axis(2) })
        }
        ModifierKind::Inherit(_) => json!({}),
        ModifierKind::Ragdoll(r) => json!({
            "gravity": round(r.gravity),
            "affects_body": r.affects_body,
            "stiffness": round(r.stiffness),
            "push": round(r.push),
            "push_direction": round(r.push_direction),
            "push_lift": round(r.push_lift),
            "collides_with": r.collides.label().to_lowercase(),
            "objects": r.objects.iter().flatten().map(|o| scene.rigs[*o].name.clone()).collect::<Vec<_>>(),
        }),
        ModifierKind::Spring(s) => json!({ "stiffness": round(s.stiffness), "damping": round(s.damping), "gravity": round(s.gravity) }),
        ModifierKind::Shake(s) => json!({ "move": round(s.movement), "turn": round(s.turn), "speed": round(s.speed), "roughness": round(s.roughness), "seed": s.seed, "keyed_on": name(s.control) }),
        ModifierKind::Mover(mover) => {
            let mut fields = match mover.does {
                Does::Follow { position, rotation, lag, .. } => json!({ "position": position, "rotation": rotation, "lag": round(lag) }),
                Does::Orbit { distance, height, start, speed, face } => json!({ "distance": round(distance), "height": round(height), "start": round(start), "speed": round(speed), "face": face }),
                Does::DollyZoom { width } => json!({ "width": round(width) }),
                Does::FocusOn => json!({}),
                Does::Path { face, closed, .. } => json!({
                    "along": round(scene.bones[mover.control].pose.pos.x),
                    "points": mover.points().map(|p| super::point(scene.bones[p].head())).collect::<Vec<_>>(),
                    "face": face,
                    "closed": closed,
                }),
                Does::LimitPosition { axes, min, max } => {
                    let axis = |i: usize| if axes[i] { json!([round(min[i]), round(max[i])]) } else { json!(false) };
                    json!({ "x": axis(0), "y": axis(1), "z": axis(2) })
                }
                Does::LimitDistance { min, max } => json!({ "min": round(min), "max": round(max) }),
                Does::Floor { gap } => json!({ "gap": round(gap) }),
                Does::Lag { seconds } => json!({ "lag": round(seconds) }),
                Does::Smart(s) => json!({ "stiffness": round(s.stiffness), "damping": round(s.damping), "inertia": round(s.inertia), "gravity": round(s.gravity), "wind": round(s.wind), "wind_direction": round(s.wind_direction), "gusts": round(s.gusts), "collides": s.collides, "thickness": round(s.thickness), "hold": s.hold }),
                Does::Wave { movement, turn, speed, start } => json!({ "move_by": super::point(movement), "turn_by": super::point(turn), "speed": round(speed), "start": round(start) }),
            };
            if movers::needs_target(mover.does.index()) {
                fields["target"] = mover.target.map_or(json!("none"), |t| json!(format!("{}/{}", scene.rigs[scene.bones[t].rig].name, scene.bones[t].name)));
            }
            fields["keyed_on"] = name(mover.control);
            fields
        }
    };
    if let (Value::Object(entry), Value::Object(fields)) = (&mut entry, fields) {
        entry.extend(fields);
    }
    entry
}

fn get_modifiers(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    let bones = find_bones(ws, rig, args, || ws.scene.live_bones(rig))?;
    let bones: Vec<BoneId> = bones.into_iter().flat_map(|b| [b, modifiers::owner_of(&ws.scene, b)]).collect();
    let scene = &ws.scene;
    let found: Vec<Value> = (0..scene.modifiers.len()).filter(|i| bones.contains(&scene.modifiers[*i].bone) && !scene.bones[scene.modifiers[*i].bone].removed).map(|i| describe(scene, i)).collect();
    pretty(&json!({ "rig": scene.rigs[rig].name, "modifiers": found }))
}

fn remove_modifier(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let (rig, bone, kind) = bone_and_kind(ws, args)?;
    let index = find_modifier(ws, bone, kind)?;
    focus(ws, rig);
    let label = ws.scene.modifiers[index].label();
    for gone in modifiers::remove(&mut ws.scene, index) {
        ws.animation.forget_gone(&ws.scene, gone);
    }
    ws.show();
    Ok(format!("Took {label} off {}.", ws.scene.bones[bone].name))
}

fn bake_modifiers(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    let named = match super::names(args, "bones")? {
        Some(names) => {
            let bones = names.iter().map(|n| find_bone(ws, rig, n)).collect::<Result<Vec<_>, _>>()?;
            Some(bones.into_iter().flat_map(|b| [b, modifiers::owner_of(&ws.scene, b)]).collect::<Vec<_>>())
        }
        None => None,
    };
    let kinds = match super::names(args, "kinds")? {
        Some(names) => Some(names.iter().map(|n| kind_of(n)).collect::<Result<Vec<_>, _>>()?),
        None => None,
    };
    let scene = &ws.scene;
    let indices: Vec<usize> = (0..scene.modifiers.len())
        .filter(|i| {
            let m = &scene.modifiers[*i];
            scene.bones[m.bone].rig == rig && !scene.bones[m.bone].removed && named.as_ref().is_none_or(|n| n.contains(&m.bone)) && kinds.as_ref().is_none_or(|k| k.contains(&m.kind.index()))
        })
        .collect();
    if indices.is_empty() {
        return Err(format!("{} has no modifiers like that to bake.", scene.rigs[rig].name));
    }
    let ends: Vec<BoneId> = indices.iter().map(|i| scene.modifiers[*i].bone).collect();
    let what = format!("{} on {}", count(indices.len(), "modifier"), bone_names(ws, &ends));
    focus(ws, rig);
    ws.bake(&indices);
    let (start, end) = ws.animation.range_of(rig);
    Ok(format!("Baked {what} into keys on every frame from {start} to {end}, and took them off."))
}
