//! Animations and timing beyond posing: duplicating, deleting and copying animations,
//! moving keys along the timeline, putting frames in or taking them out, breakdowns,
//! clearing poses, markers and onion skins, as the timeline and the Animation tab do.

use std::collections::{BTreeSet, HashSet};

use glam::{Quat, Vec3};
use serde_json::{Value, json};

use super::{Args, BONES, FRAME, KEY, Kind, Outcome, RIG, Spec, bone_names, color, count, find_animation, find_bones, find_rig, flag, focus, frame, go, list, plain, schema, text, within};
use crate::animation::{FrameNumber, Key, KeyId, LAST_FRAME, MARKER_NAME};
use crate::autocorrect::{self, Fix};
use crate::breakdown;
use crate::math::Xf;
use crate::onion::{self, MAX_GHOSTS, MAX_STEP, OnionMode, OnionSkin};
use crate::plugins::Workspace;
use crate::posing;
use crate::retarget;
use crate::retime::{self, Shift};
use crate::scene::{BoneId, RigId};
use crate::simplify::{self, CleanUp};
use crate::walk;

/// How far a breakdown can go past the keys either side, as the slider lets it.
const PAST: f32 = 0.5;

pub(super) fn specs() -> Vec<Spec> {
    let rig = json!({ "type": "string", "description": RIG });
    let bones = json!({ "type": "array", "items": { "type": "string" }, "description": BONES });
    let animation = json!({ "type": "string", "description": "The animation's name. Leave it out for the one the rig plays." });
    vec![
        Spec {
            name: "duplicate_animation",
            title: "Duplicate animation",
            description: "Copy one of a rig's animations and go on working on the copy, as the Duplicate button does.",
            kind: Kind::Change,
            schema: schema(json!({ "rig": rig, "animation": animation }), &[]),
        },
        Spec {
            name: "delete_animation",
            title: "Delete animation",
            description: "Delete one of a rig's animations, with its keys. A rig keeps at least one.",
            kind: Kind::Change,
            schema: schema(json!({ "rig": rig, "animation": animation }), &["animation"]),
        },
        Spec {
            name: "copy_animation",
            title: "Copy animation",
            description: "Put an animation on another rig too, matching joints by name, and have that rig play it. Joints the other rig hasn't got are left out.",
            kind: Kind::Change,
            schema: schema(json!({ "rig": rig, "animation": animation, "to": { "type": "string", "description": "The rig to copy it to." } }), &["to"]),
        },
        Spec {
            name: "move_keys",
            title: "Move keys",
            description: "Move bones' keys along the timeline, or copy them with copy true, as dragging them does. Name the keys by frames, or by start and end for every key between. by moves them that many frames, or to puts the first of them on that frame. A key already where one lands is replaced. Leave bones out for every bone of the rig.",
            kind: Kind::Change,
            schema: schema(
                json!({
                    "rig": rig,
                    "bones": bones,
                    "frames": { "type": "array", "items": { "type": "integer" }, "description": "The frames whose keys move." },
                    "start": { "type": "integer", "description": "The first frame whose keys move, in place of frames." },
                    "end": { "type": "integer", "description": "The last frame whose keys move." },
                    "by": { "type": "integer", "description": "How many frames to move them: later if positive, earlier if negative." },
                    "to": { "type": "integer", "description": "Where the first of them goes, in place of by." },
                    "copy": { "type": "boolean", "description": "Leave the keys where they are and put copies there. False unless set." },
                }),
                &[],
            ),
        },
        Spec {
            name: "shift_frames",
            title: "Insert or remove frames",
            description: "Put frames in after a frame, or take them out, as Insert Frames and Remove Frames do: every key after it comes later or earlier, and the end of the animation moves with them. A positive count puts frames in, and a negative one takes out the frames after it, with their keys.",
            kind: Kind::Change,
            schema: schema(
                json!({
                    "rig": rig,
                    "after": { "type": "integer", "description": "The frame the change comes after. Leave it out for the frame showing." },
                    "count": { "type": "integer", "description": "How many frames to put in, or take out if negative." },
                }),
                &["count"],
            ),
        },
        Spec {
            name: "breakdown",
            title: "Breakdown",
            description: "Key bones on a frame between their keys, as Breakdown does: amount 0 is the key before, 1 the key after and 0.5 halfway, and it can go 0.5 past either. Leave bones out for every bone that has keys either side.",
            kind: Kind::Change,
            schema: schema(json!({ "rig": rig, "bones": bones, "frame": { "type": "integer", "description": FRAME }, "amount": { "type": "number" } }), &["amount"]),
        },
        Spec {
            name: "correct_animation",
            title: "Correct animation",
            description: "Find keys that are out of line with the ones around them, as Correct Animation does: a pose that jumps off the path of the motion, or keys that come too early or too late. It only says what it found, unless accept is true, which corrects all of it. First and last keys, holds, keys marked Extreme and standing feet are left alone. Look at what it found first, since something odd can be meant. Leave bones out for the whole rig, and start and end out for every key.",
            kind: Kind::Change,
            schema: schema(
                json!({
                    "rig": rig,
                    "bones": bones,
                    "start": { "type": "integer" },
                    "end": { "type": "integer" },
                    "strength": { "type": "number", "description": "0 to 1: how little it takes to be out of line, and how much of it is corrected. 0.5 when left out." },
                    "poses": { "type": "boolean", "description": "Look at where bones are. On when left out." },
                    "timing": { "type": "boolean", "description": "Look at when keys come. On when left out." },
                    "accept": { "type": "boolean" },
                }),
                &[],
            ),
        },
        Spec {
            name: "clean_up_keys",
            title: "Clean up keys",
            description: "Play the same motion from fewer keys, as Clean Up Keys does: good for baked, imported or captured animation with a key on every frame. Nothing strays further than tolerance, in studs. Leave bones out for the whole rig, and start and end out for every key.",
            kind: Kind::Change,
            schema: schema(
                json!({
                    "rig": rig,
                    "bones": bones,
                    "tolerance": { "type": "number", "description": "How far the end of a limb may be off, in studs. 0.02 unless set; more leaves fewer keys." },
                    "start": { "type": "integer", "description": "The first frame whose keys can go." },
                    "end": { "type": "integer", "description": "The last frame whose keys can go." },
                }),
                &[],
            ),
        },
        Spec {
            name: "mirror_cycle",
            title: "Mirror cycle",
            description: "Make the second step of a walk or run from the first, as Mirror Cycle does: the keys in the first half of the animation play again mirrored in the second half, replacing what's there, and it ends as it began so it loops.",
            kind: Kind::Change,
            schema: schema(json!({ "rig": rig }), &[]),
        },
        Spec {
            name: "get_walk_speed",
            title: "Walk speed",
            description: "The WalkSpeed at which a rig's feet stay where they're put down instead of sliding, worked out from the animation it plays. Roblox characters walk at 16 unless a game changes it. The Walk Speed preview in the 3D view shows the floor going by; change_settings turns it on with viewport.walk and viewport.walk_speed.",
            kind: Kind::Look,
            schema: schema(json!({ "rig": rig }), &[]),
        },
        Spec {
            name: "clear_pose",
            title: "Clear pose",
            description: "Put bones back at rest, as Clear Pose, Clear Position and Clear Rotation do, and key them unless key is false. Leave bones out for every joint of the rig.",
            kind: Kind::Change,
            schema: schema(
                json!({
                    "rig": rig,
                    "bones": bones,
                    "position": { "type": "boolean", "description": "Clear where they've moved to. True unless set to false." },
                    "rotation": { "type": "boolean", "description": "Clear how they've turned. True unless set to false." },
                    "frame": { "type": "integer", "description": FRAME },
                    "key": { "type": "boolean", "description": KEY },
                }),
                &[],
            ),
        },
        Spec {
            name: "add_marker",
            title: "Add marker",
            description: "Add a marker to the animation a rig plays, as M does on the timeline. It exports as a KeyframeMarker, which a script can listen for with GetMarkerReachedSignal, passing value along.",
            kind: Kind::Change,
            schema: schema(
                json!({
                    "rig": rig,
                    "frame": { "type": "integer", "description": "Leave it out for the frame showing." },
                    "name": { "type": "string" },
                    "value": { "type": "string", "description": "What the marker's signal passes along." },
                }),
                &[],
            ),
        },
        Spec {
            name: "delete_marker",
            title: "Delete marker",
            description: "Delete markers from the animation a rig plays: the ones with this name, or on this frame.",
            kind: Kind::Change,
            schema: schema(json!({ "rig": rig, "name": { "type": "string" }, "frame": { "type": "integer" } }), &[]),
        },
        Spec {
            name: "set_onion_skin",
            title: "Set onion skin",
            description: "Give a rig an onion skin, change it, or take it off with on false: see-through copies of the rig on the keys or frames either side of the one showing. Anything left out stays as it is.",
            kind: Kind::Change,
            schema: schema(
                json!({
                    "rig": rig,
                    "on": { "type": "boolean", "description": "False takes the onion skin off. True unless set." },
                    "shown": { "type": "boolean", "description": "Hides it without losing its settings, as its eye does." },
                    "mode": { "type": "string", "enum": ["keys", "frames"], "description": "keys shows the keys either side, for working pose to pose, and frames shows every step frames, for spacing." },
                    "before": { "type": "integer", "description": "How many copies before, from 0 to 8." },
                    "after": { "type": "integer", "description": "How many copies after, from 0 to 8." },
                    "step": { "type": "integer", "description": "Frames between copies in frames mode, from 1 to 60." },
                    "opacity": { "type": "number", "description": "How strongly the nearest copy shows, from 0 to 1." },
                    "before_color": { "description": "[r, g, b] from 0 to 255, or \"#rrggbb\"." },
                    "after_color": { "description": "[r, g, b] from 0 to 255, or \"#rrggbb\"." },
                }),
                &[],
            ),
        },
    ]
}

pub(super) fn run(name: &str, args: &Args, ws: &mut Workspace) -> Option<Result<Outcome, String>> {
    let text = match name {
        "duplicate_animation" => duplicate_animation(ws, args),
        "delete_animation" => delete_animation(ws, args),
        "copy_animation" => copy_animation(ws, args),
        "move_keys" => move_keys(ws, args),
        "shift_frames" => shift_frames(ws, args),
        "breakdown" => add_breakdown(ws, args),
        "clean_up_keys" => clean_up_keys(ws, args),
        "correct_animation" => correct_animation(ws, args),
        "mirror_cycle" => mirror_cycle(ws, args),
        "get_walk_speed" => walk_speed(ws, args),
        "clear_pose" => clear_pose(ws, args),
        "add_marker" => add_marker(ws, args),
        "delete_marker" => delete_marker(ws, args),
        "set_onion_skin" => set_onion_skin(ws, args),
        _ => return None,
    };
    Some(text.map(Outcome::Done))
}

/// The animation named, or the one the rig plays.
fn clip_of(ws: &Workspace, rig: RigId, args: &Args) -> Result<usize, String> {
    match text(args, "animation")? {
        Some(name) => find_animation(ws, rig, &name),
        None => ws.animation.active_clip(rig).ok_or_else(|| format!("{} has no animation.", ws.scene.rigs[rig].name)),
    }
}

fn character(ws: &Workspace, rig: RigId) -> Result<(), String> {
    if ws.scene.rigs[rig].kind.is_single() {
        return Err(format!("{} is a {}, which plays along with the rig in focus. Name a character's rig instead.", ws.scene.rigs[rig].name, ws.scene.rigs[rig].kind.label()));
    }
    Ok(())
}

fn duplicate_animation(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    let clip = clip_of(ws, rig, args)?;
    focus(ws, rig);
    ws.animation.store_range();
    let copy = ws.animation.duplicate_clip(&ws.scene, clip);
    ws.switch_animation(copy);
    let a = &ws.animation;
    Ok(format!("Copied \"{}\" as \"{}\", and switched to the copy.", a.clips[clip].name, a.clips[copy].name))
}

fn delete_animation(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    let clip = clip_of(ws, rig, args)?;
    let name = ws.animation.clips[clip].name.clone();
    focus(ws, rig);
    ws.animation.store_range();
    if !ws.animation.remove_clip(&mut ws.scene, clip) {
        return Err(format!("\"{name}\" is {}'s only animation, and a rig keeps one.", ws.scene.rigs[rig].name));
    }
    ws.animation.rest_unkeyed(&mut ws.scene, rig);
    if let Some(playing) = ws.animation.active_clip(rig) {
        ws.animation.show_clip(playing);
    }
    ws.show();
    let playing = ws.animation.active_clip(rig).map_or_else(String::new, |c| format!(" It plays \"{}\" now.", ws.animation.clips[c].name));
    Ok(format!("Deleted \"{name}\".{playing}"))
}

fn copy_animation(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let from = find_rig(ws, args)?;
    let clip = clip_of(ws, from, args)?;
    let to = find_rig(ws, &args_with_rig(text(args, "to")?.unwrap_or_default()))?;
    if to == from {
        return Err("to is the rig it's on already. Use duplicate_animation for a copy on the same rig.".to_string());
    }
    character(ws, to)?;
    let name = ws.animation.clips[clip].name.clone();
    let (from_name, to_name) = (ws.scene.rigs[from].name.clone(), ws.scene.rigs[to].name.clone());
    let left_out = retarget::copy_to(&mut ws.scene, &mut ws.animation, clip, to).ok_or_else(|| format!("{from_name} and {to_name} have no joints in common."))?;
    focus(ws, to);
    ws.show();
    let missing = if left_out > 0 { format!(" {to_name} has nothing like {} it moves, which were left out.", count(left_out, "joint")) } else { String::new() };
    Ok(format!("Copied \"{name}\" from {from_name} to {to_name}, which plays it now.{missing}"))
}

fn args_with_rig(rig: String) -> Args {
    let mut args = Args::new();
    args.insert("rig".to_string(), Value::String(rig));
    args
}

fn frames_list(args: &Args) -> Result<Option<Vec<FrameNumber>>, String> {
    match args.get("frames") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            let mut frames = Vec::new();
            for item in items {
                let mut one = Args::new();
                one.insert("frame".to_string(), item.clone());
                frames.push(frame(&one, "frame")?.ok_or("frames should be whole numbers.")?);
            }
            Ok(Some(frames))
        }
        Some(_) => Err("frames should be a list of whole numbers.".to_string()),
    }
}

fn move_keys(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    let bones = find_bones(ws, rig, args, || ws.scene.live_bones(rig))?;
    let picked: Box<dyn Fn(FrameNumber) -> bool> = match (frames_list(args)?, frame(args, "start")?, frame(args, "end")?) {
        (Some(_), Some(_), _) | (Some(_), _, Some(_)) => return Err("Give frames, or start and end, not both.".to_string()),
        (Some(frames), None, None) => {
            let frames: BTreeSet<FrameNumber> = frames.into_iter().collect();
            Box::new(move |f| frames.contains(&f))
        }
        (None, start, end) if start.is_some() || end.is_some() => {
            let (start, end) = (start.unwrap_or(-LAST_FRAME), end.unwrap_or(LAST_FRAME));
            Box::new(move |f| (start..=end).contains(&f))
        }
        _ => return Err("move_keys needs frames, or start and end, to say which keys.".to_string()),
    };
    let keys: Vec<(BoneId, Key)> = bones.iter().filter_map(|b| ws.animation.tracks.get(b).map(|t| (b, t))).flat_map(|(b, t)| t.keys.iter().filter(|k| picked(k.frame)).map(move |k| (*b, *k))).collect();
    let Some(first) = keys.iter().map(|(_, k)| k.frame).min() else {
        return Err("Those bones have no keys on those frames.".to_string());
    };
    let by = match (super::real(args, "by")?, frame(args, "to")?) {
        (Some(_), Some(_)) => return Err("Give by or to, not both.".to_string()),
        (Some(by), None) if by.fract() == 0.0 => by as FrameNumber,
        (Some(by), None) => return Err(format!("by {by} isn't a whole number of frames.")),
        (None, Some(to)) => to - first,
        (None, None) => return Err("move_keys needs by or to, to say where they go.".to_string()),
    };
    if keys.iter().any(|(_, k)| (k.frame + by).abs() > LAST_FRAME) {
        return Err(format!("That would put keys past the last frame there can be, {LAST_FRAME}."));
    }
    let copy = flag(args, "copy")?.unwrap_or(false);
    focus(ws, rig);
    if !copy {
        for (bone, key) in &keys {
            if let Some(track) = ws.animation.tracks.get_mut(bone) {
                track.remove(key.frame);
            }
        }
    }
    for (bone, key) in &keys {
        ws.animation.tracks.entry(*bone).or_default().insert(Key { frame: key.frame + by, ..*key });
    }
    ws.animation.tracks.retain(|_, track| !track.keys.is_empty());
    ws.show();
    let moved: Vec<BoneId> = keys.iter().map(|(b, _)| *b).collect::<BTreeSet<_>>().into_iter().collect();
    let verb = if copy { "Copied" } else { "Moved" };
    let way = if by >= 0 { "later" } else { "earlier" };
    Ok(format!("{verb} {} of {} {} {way}.", count(keys.len(), "key"), bone_names(ws, &moved), count(by.unsigned_abs() as usize, "frame")))
}

fn shift_frames(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    character(ws, rig)?;
    let after = frame(args, "after")?.unwrap_or(ws.frame);
    let count_given = super::real(args, "count")?.unwrap_or(0.0);
    if count_given.fract() != 0.0 || count_given == 0.0 {
        return Err("count should be a whole number of frames, and not 0.".to_string());
    }
    let shift = count_given as FrameNumber;
    focus(ws, rig);
    let room = retime::room_for_frames(&ws.scene, &ws.animation, rig);
    if shift > room {
        return Err(format!("There's only room for {} before keys would land past the last frame there can be.", count(room as usize, "frame")));
    }
    retime::shift_frames(&ws.scene, &mut ws.animation, rig, Shift { after, count: shift });
    ws.animation.store_range();
    ws.show();
    let (start, end) = (ws.animation.start, ws.animation.end);
    let what = if shift > 0 { format!("Put {} in after frame {after}", count(shift as usize, "frame")) } else { format!("Took out the {} after frame {after}", count(shift.unsigned_abs() as usize, "frame")) };
    Ok(format!("{what}. The animation runs from {start} to {end} now."))
}

fn add_breakdown(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    let amount = within(args, "amount", -PAST, 1.0 + PAST)?.unwrap_or(0.5);
    let at = frame(args, "frame")?;
    focus(ws, rig);
    go(ws, at);
    let frame = ws.frame;
    let all = super::names(args, "bones")?.is_none();
    let bones = find_bones(ws, rig, args, || ws.scene.live_bones(rig))?;
    let mixable: Vec<BoneId> = bones.iter().copied().filter(|b| breakdown::has_both_sides(&ws.animation, &ws.scene, *b, frame)).collect();
    if mixable.is_empty() {
        return Err(format!("{} no keys either side of frame {frame} to mix.", if all { "The rig has" } else { "Those bones have" }));
    }
    breakdown::add(&mut ws.animation, &ws.scene, &mixable, frame, amount);
    ws.show();
    Ok(format!("Keyed a breakdown {}% of the way along on frame {frame}, for {}.", (amount * 100.0).round(), bone_names(ws, &mixable)))
}

fn clean_up_keys(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    let allowed = within(args, "tolerance", 0.0001, 10.0)?.unwrap_or(simplify::ALLOWED);
    let (start, end) = (frame(args, "start")?.unwrap_or(FrameNumber::MIN), frame(args, "end")?.unwrap_or(FrameNumber::MAX));
    focus(ws, rig);
    let bones = find_bones(ws, rig, args, || ws.scene.live_bones(rig))?;
    let tracks = bones.iter().filter_map(|b| Some((*b, ws.animation.tracks.get(b)?)));
    let keys: Vec<KeyId> = tracks.flat_map(|(b, t)| t.keys.iter().map(move |k| (b, k.frame))).filter(|(_, f)| (start..=end).contains(f)).collect();
    let Some(clean) = CleanUp::new(&ws.scene, &ws.animation, &keys) else {
        return Err("There are no keys there that could go.".to_string());
    };
    let left = clean.apply(&mut ws.animation, allowed);
    ws.show();
    Ok(format!("Cleaned up {} to {left}, with nothing more than {allowed} studs off.", count(clean.keys, "key")))
}

fn correct_animation(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    let usual = autocorrect::Settings::default();
    let settings = autocorrect::Settings {
        strength: within(args, "strength", 0.0, 1.0)?.unwrap_or(usual.strength),
        poses: flag(args, "poses")?.unwrap_or(true),
        timing: flag(args, "timing")?.unwrap_or(true),
    };
    let (start, end) = (frame(args, "start")?.unwrap_or(FrameNumber::MIN), frame(args, "end")?.unwrap_or(FrameNumber::MAX));
    focus(ws, rig);
    let bones = find_bones(ws, rig, args, || ws.scene.live_bones(rig))?;
    let tracks = bones.iter().filter_map(|b| Some((*b, ws.animation.tracks.get(b)?)));
    let keys: HashSet<KeyId> = tracks.flat_map(|(b, t)| t.keys.iter().map(move |k| (b, k.frame))).filter(|(_, f)| (start..=end).contains(f)).collect();
    let leave = HashSet::new();
    let found = autocorrect::look(&ws.scene, &ws.animation, Some(&keys), settings, &leave);
    if found.is_empty() {
        return Ok("Nothing looks out of line.".to_string());
    }
    if flag(args, "accept")?.unwrap_or(false) {
        let done = autocorrect::accept_all(&ws.scene, &mut ws.animation, Some(&keys), settings, &leave);
        ws.show();
        return Ok(format!("Corrected {}.", count(done.len(), "thing")));
    }
    let lines = found.iter().take(60).map(|fix| match fix {
        Fix::Pose { bone, frame, from, to } => {
            let (turn, along) = (from.rot.angle_between(to.rot).to_degrees(), from.pos.distance(to.pos));
            format!("{} on frame {frame} is off by {turn:.1} degrees and {along:.2} studs", ws.scene.bones[*bone].name)
        }
        Fix::Timing { bones, frame, to } => format!("{} on frame {frame} would fit better on frame {to}", bone_names(ws, bones)),
    });
    Ok(format!("Found {}, and changed nothing yet:\n{}", count(found.len(), "thing"), lines.collect::<Vec<_>>().join("\n")))
}

fn mirror_cycle(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    character(ws, rig)?;
    focus(ws, rig);
    if !posing::mirror_cycle(&ws.scene, &mut ws.animation, rig) {
        return Err("The first half of the animation has no keys to mirror.".to_string());
    }
    ws.animation.store_range();
    ws.show();
    let (start, end) = ws.animation.range_of(rig);
    Ok(format!("The first step plays again mirrored from frame {}, and frame {end} is the same pose as frame {start}, so it loops.", start + (end - start + 1) / 2))
}

fn walk_speed(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    character(ws, rig)?;
    Ok(match walk::matching_speed(&ws.scene, &ws.animation, rig) {
        Some(speed) => format!("The feet match a WalkSpeed of {speed:.1}."),
        None => "The feet don't match any WalkSpeed: whatever is on the ground isn't going back.".to_string(),
    })
}

fn clear_pose(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    let (position, rotation) = (flag(args, "position")?.unwrap_or(true), flag(args, "rotation")?.unwrap_or(true));
    if !position && !rotation {
        return Err("With position and rotation both false, there's nothing to clear.".to_string());
    }
    let key = flag(args, "key")?.unwrap_or(true);
    let at = frame(args, "frame")?;
    let bones = find_bones(ws, rig, args, || ws.scene.joints(rig))?;
    focus(ws, rig);
    go(ws, at);
    for bone in &bones {
        let pose = ws.scene.bones[*bone].pose;
        let cleared = Xf::new(if rotation { Quat::IDENTITY } else { pose.rot }, if position { Vec3::ZERO } else { pose.pos });
        ws.set_pose(*bone, cleared);
        if key {
            ws.set_key(*bone);
        }
    }
    let what = match (position, rotation) {
        (true, true) => "pose",
        (true, false) => "position",
        _ => "rotation",
    };
    let keyed = if key { format!(", keyed on frame {}", ws.frame) } else { String::new() };
    Ok(format!("Cleared the {what} of {}{keyed}.", bone_names(ws, &bones)))
}

fn add_marker(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    character(ws, rig)?;
    let at = frame(args, "frame")?.unwrap_or(ws.frame);
    let name = text(args, "name")?.filter(|n| !n.is_empty()).unwrap_or_else(|| MARKER_NAME.to_string());
    let value = text(args, "value")?.unwrap_or_default();
    focus(ws, rig);
    let index = ws.animation.add_marker(at, &name).ok_or("There's no animation showing to put a marker on.")?;
    if let Some(markers) = ws.animation.markers_mut() {
        markers[index].value = value;
    }
    Ok(format!("Added the marker \"{name}\" on frame {at}."))
}

fn delete_marker(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    character(ws, rig)?;
    let (name, at) = (text(args, "name")?, frame(args, "frame")?);
    if name.is_none() && at.is_none() {
        return Err("delete_marker needs a name or a frame.".to_string());
    }
    focus(ws, rig);
    let names: Vec<String> = ws.animation.markers().iter().map(|m| format!("\"{}\" on frame {}", m.name, m.frame)).collect();
    let markers = ws.animation.markers_mut().ok_or("There's no animation showing.")?;
    let before = markers.len();
    markers.retain(|m| !(name.as_ref().is_none_or(|n| m.name.eq_ignore_ascii_case(n)) && at.is_none_or(|f| m.frame == f)));
    let gone = before - markers.len();
    if gone == 0 {
        return Err(if names.is_empty() { "The animation has no markers.".to_string() } else { format!("No marker is like that. The markers are: {}.", list(names.iter().map(String::as_str))) });
    }
    Ok(format!("Deleted {}.", count(gone, "marker")))
}

fn set_onion_skin(ws: &mut Workspace, args: &Args) -> Result<String, String> {
    let rig = find_rig(ws, args)?;
    if !onion::can_have(&ws.scene, rig) {
        return Err(format!("{} can't have an onion skin, since a camera has no parts to copy.", ws.scene.rigs[rig].name));
    }
    let name = ws.scene.rigs[rig].name.clone();
    if flag(args, "on")? == Some(false) {
        if ws.scene.rigs[rig].onion.take().is_none() {
            return Err(format!("{name} has no onion skin to take off."));
        }
        return Ok(format!("Took {name}'s onion skin off."));
    }
    let mut skin = ws.scene.rigs[rig].onion.unwrap_or_default();
    if let Some(shown) = flag(args, "shown")? {
        skin.shown = shown;
    }
    if let Some(mode) = text(args, "mode")? {
        skin.mode = match plain(&mode).as_str() {
            "keys" => OnionMode::Keys,
            "frames" => OnionMode::Frames,
            _ => return Err("mode is keys or frames.".to_string()),
        };
    }
    if let Some(before) = within(args, "before", 0.0, f32::from(MAX_GHOSTS))? {
        skin.before = before.round() as u8;
    }
    if let Some(after) = within(args, "after", 0.0, f32::from(MAX_GHOSTS))? {
        skin.after = after.round() as u8;
    }
    if let Some(step) = within(args, "step", 1.0, f32::from(MAX_STEP))? {
        skin.step = step.round() as u16;
    }
    if let Some(opacity) = within(args, "opacity", 0.0, 1.0)? {
        skin.opacity = opacity;
    }
    let to_bytes = |c: [f32; 3]| c.map(|v| (v * 255.0).round() as u8);
    if let Some(c) = color(args, "before_color")? {
        skin.before_color = to_bytes(c);
    }
    if let Some(c) = color(args, "after_color")? {
        skin.after_color = to_bytes(c);
    }
    let skin: OnionSkin = skin.clamped();
    ws.scene.rigs[rig].onion = Some(skin);
    let mode = match skin.mode {
        OnionMode::Keys => "keys".to_string(),
        OnionMode::Frames => format!("every {}", count(usize::from(skin.step), "frame")),
    };
    Ok(format!("{name} has an onion skin of {} before and {} after, on {mode}{}.", skin.before, skin.after, if skin.shown { "" } else { ", hidden" }))
}
