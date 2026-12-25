//! What an animation does to a rig's lights, effects and transparency, sent along with its model.
//! Roblox's own animations can't hold any of it, so the model gets a script that plays it, see
//! `effect_player.luau`. No interface code.

use std::collections::HashMap;

use glam::Vec3;
use rbx_dom_weak::{InstanceBuilder, WeakDom};
use rbx_types::{Ref, Variant};
use ustr::ustr;

use crate::animation::{Animation, FrameNumber};
use crate::export::{SCRIPT_ROOM, luau_text, short};
use crate::instances::{self, Holder, Kind};
use crate::props::{Holds, Prop};
use crate::scene::{BoneId, BoneKind, PartId, RigId, Scene};

/// Something the script changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Target {
    Part(PartId),
    /// One of a part's decals, which a part's own transparency leaves alone in Roblox.
    Decal(PartId, usize),
    Object(BoneId),
}

#[derive(Clone, Debug)]
struct Column {
    target: Target,
    property: &'static str,
    /// What the script makes of the numbers.
    kind: &'static str,
    /// One row for each frame.
    rows: Vec<Vec<f32>>,
}

/// What the script's called.
pub(crate) const PLAYER: &str = "EffectPlayer";

struct Clip {
    name: String,
    looping: bool,
    columns: Vec<Column>,
    /// The emitter, how many frames in, and how many particles.
    bursts: Vec<(BoneId, FrameNumber, u32)>,
    count: usize,
}

pub(crate) struct Moves {
    /// Everything as the model has it with nothing playing, which is how the first animation
    /// starts, but with whatever that switches on still off.
    pub rest: Scene,
    clips: Vec<Clip>,
}

impl Moves {
    pub fn is_empty(&self) -> bool {
        self.clips.is_empty()
    }
}

fn kind_of(prop: Prop) -> &'static str {
    match prop.holds() {
        Holds::Switch => "Switch",
        Holds::Color => "Color",
        Holds::Vector => "Vector",
        Holds::Pair { .. } if prop == Prop::SpreadAngle => "Pair",
        Holds::Pair { .. } => "Range",
        Holds::Number { .. } | Holds::Count => "Number",
    }
}

/// How see-through a part's decal comes to, which goes with its part's in Kaye.
fn decal_fade(scene: &Scene, part: PartId, decal: usize) -> f32 {
    let p = &scene.parts[part];
    let left = if p.transparency < 0.999 { ((1.0 - p.see_through()) / (1.0 - p.transparency)).clamp(0.0, 1.0) } else { 1.0 };
    1.0 - (1.0 - p.decals[decal].transparency) * left
}

fn fades(scene: &Scene, rig: RigId) -> bool {
    scene.rigs[rig].bones.iter().any(|b| !scene.bones[*b].removed && scene.bones[*b].kind == BoneKind::Setting(Prop::Transparency))
}

/// Everything in a rig that a script would have to change, all of it unmoving so far.
fn columns(scene: &Scene, rig: RigId) -> Vec<Column> {
    let mut out = Vec::new();
    let mut add = |target, property, kind| out.push(Column { target, property, kind, rows: Vec::new() });
    if fades(scene, rig) {
        for part in scene.rigs[rig].parts.iter().copied().filter(|p| !scene.part_is_removed(*p)) {
            add(Target::Part(part), "Transparency", "Number");
            (0..scene.parts[part].decals.len()).for_each(|d| add(Target::Decal(part, d), "Transparency", "Number"));
        }
    }
    for bone in scene.rigs[rig].bones.iter().copied().filter(|b| !scene.bones[*b].removed) {
        match instances::kind_of(scene, bone) {
            Some(Kind::Attachment) if instances::holder(scene, bone).is_some() => add(Target::Object(bone), "CFrame", "Place"),
            Some(kind) if kind != Kind::Attachment => {
                for (_, prop) in instances::controls(scene, bone).filter(|(_, p)| *p != Prop::Emit) {
                    add(Target::Object(bone), prop.roblox(), kind_of(prop));
                }
            }
            _ => {}
        }
    }
    out
}

fn numbers(scene: &Scene, column: &Column) -> Vec<f32> {
    match column.target {
        Target::Part(part) => vec![scene.parts[part].see_through()],
        Target::Decal(part, decal) => vec![decal_fade(scene, part, decal)],
        Target::Object(bone) if column.property == "CFrame" => {
            let at = instances::local(scene, bone);
            at.pos.to_array().into_iter().chain(at.rot.to_array()).collect()
        }
        Target::Object(bone) => {
            let kind = instances::kind_of(scene, bone).map_or(&[][..], Kind::props);
            let prop = kind.iter().copied().find(|p| p.roblox() == column.property);
            prop.map_or(Vec::new(), |p| instances::number(scene, bone, p).to_array()[..p.width()].to_vec())
        }
    }
}

fn differs(a: &[f32], b: &[f32]) -> bool {
    a.iter().zip(b).any(|(a, b)| (a - b).abs() > 1e-5)
}

/// Plays each of a rig's animations through for what it does to all of that. `None` when there's
/// nothing in the rig it could be done to.
pub(crate) fn moves(scene: &Scene, animation: &Animation, rig: RigId) -> Option<Moves> {
    let blank = columns(scene, rig);
    let objects = scene.rigs[rig].bones.iter().any(|b| matches!(scene.bones[*b].kind, BoneKind::Instance(_)));
    if blank.is_empty() && !objects {
        return None;
    }
    let mut animation = animation.clone();
    animation.ensure_clips(scene);
    let current = animation.active_clip(rig);
    let mut rest: Option<Scene> = None;
    let mut clips = Vec::new();
    for index in animation.clips_of(rig) {
        let mut world = scene.clone();
        let playing = animation.playing_clip(&mut world, index);
        if Some(index) != current {
            playing.rest_unkeyed(&mut world, rig);
        }
        let (start, end) = (playing.start, playing.end.max(playing.start));
        let mut columns = blank.clone();
        for frame in start..=end {
            playing.apply(&mut world, frame as f32);
            if rest.is_none() {
                rest = Some(world.clone());
            }
            for column in &mut columns {
                let row = numbers(&world, column);
                column.rows.push(row);
            }
        }
        let mut bursts = Vec::new();
        for bone in scene.rigs[rig].bones.iter().copied().filter(|b| !scene.bones[*b].removed && instances::kind_of(scene, *b) == Some(Kind::Emitter)) {
            let keys = instances::control_of(scene, bone, Prop::Emit).and_then(|c| playing.tracks.get(&c));
            for key in keys.iter().flat_map(|t| t.keys.iter()).filter(|k| (start..=end).contains(&k.frame)) {
                let count = Prop::Emit.within(key.pose.pos).x as u32;
                if count > 0 {
                    bursts.push((bone, key.frame - start, count));
                }
            }
        }
        let clip = &animation.clips[index];
        clips.push(Clip { name: clip.name.clone(), looping: playing.looping, columns, bursts, count: (end - start) as usize + 1 });
    }
    let mut rest = rest.unwrap_or_else(|| scene.clone());
    // Anything an animation turns on would be going all the time before it's played.
    for column in clips.iter().flat_map(|c| &c.columns).filter(|c| c.property == "Enabled" && c.rows.iter().any(|r| *r != c.rows[0])) {
        if let Target::Object(bone) = column.target {
            instances::set_number(&mut rest, bone, Prop::Enabled, Vec3::ZERO);
        }
    }
    for clip in &mut clips {
        clip.columns.retain(|c| {
            let resting = numbers(&rest, c);
            c.rows.iter().any(|r| differs(r, &resting))
        });
    }
    clips.retain(|c| !c.columns.is_empty() || !c.bursts.is_empty());
    Some(Moves { rest, clips })
}

/// Has a model's parts as see-through as they are with nothing playing.
pub(crate) fn fade_model(dom: &mut WeakDom, moves: &Moves, rig: RigId, part_ref: &HashMap<PartId, Ref>) {
    if !fades(&moves.rest, rig) {
        return;
    }
    for (&part, &r) in part_ref {
        let mut set = |r: Ref, to: f32| {
            if let Some(inst) = dom.get_by_ref_mut(r) {
                inst.properties.insert(ustr("Transparency"), Variant::Float32(to));
            }
        };
        set(r, moves.rest.parts[part].see_through());
        for (i, decal) in decals_in(dom, r).into_iter().enumerate().take(moves.rest.parts[part].decals.len()) {
            if let Some(inst) = dom.get_by_ref_mut(decal) {
                inst.properties.insert(ustr("Transparency"), Variant::Float32(decal_fade(&moves.rest, part, i)));
            }
        }
    }
}

/// A part's decals, in the order Kaye took them in.
fn decals_in(dom: &WeakDom, part: Ref) -> Vec<Ref> {
    let children = dom.get_by_ref(part).map_or(&[][..], |i| i.children());
    children.iter().copied().filter(|r| dom.get_by_ref(*r).is_some_and(crate::import::is_shown_decal)).collect()
}

/// Puts the script that plays it all into the model, pointed at what it changes.
pub(crate) fn add_player(dom: &mut WeakDom, model: Ref, moves: &Moves, fps: f32, written: &instances::Written, part_ref: &HashMap<PartId, Ref>) {
    if moves.is_empty() {
        return;
    }
    let mut targets: Vec<(Target, Ref)> = Vec::new();
    let mut number_of = |dom: &WeakDom, target: Target| -> Option<usize> {
        if let Some(i) = targets.iter().position(|t| t.0 == target) {
            return Some(i + 1);
        }
        let r = match target {
            Target::Part(part) => *part_ref.get(&part)?,
            Target::Decal(part, i) => *decals_in(dom, *part_ref.get(&part)?).get(i)?,
            Target::Object(bone) => *written.get(&bone)?,
        };
        targets.push((target, r));
        Some(targets.len())
    };
    let mut data = Vec::new();
    let mut clips = String::from("{");
    for (index, clip) in moves.clips.iter().enumerate() {
        let found: Vec<(usize, &Column)> = clip.columns.iter().filter_map(|c| Some((number_of(dom, c.target)?, c))).collect();
        let (moving, still): (Vec<_>, Vec<_>) = found.into_iter().partition(|(_, c)| c.rows.iter().any(|r| differs(r, &c.rows[0])));
        let mut parts = vec![String::new()];
        for frame in 0..if moving.is_empty() { 0 } else { clip.count } {
            let mut line: String = moving.iter().flat_map(|(_, c)| c.rows[frame].iter().map(|n| short(*n, if c.kind == "Place" { 6 } else { 4 }) + ",")).collect();
            line.push('\n');
            if parts.last().is_some_and(|p| p.len() + line.len() > SCRIPT_ROOM) {
                parts.push(String::new());
            }
            parts.last_mut().expect("there's always one").push_str(&line);
        }
        let names: Vec<String> = (1..=parts.len()).map(|n| format!("Data{}_{n}", index + 1)).collect();
        data.extend(names.iter().cloned().zip(parts));
        let column = |(target, c): &(usize, &Column)| format!("{{Target = {target}, Property = \"{}\", Kind = \"{}\", Width = {}}}", c.property, c.kind, c.rows[0].len());
        let fixed = |c: &(usize, &Column)| format!("{{Column = {}, Values = {{{}}}}}", column(c), c.1.rows[0].iter().map(|n| short(*n, 6)).collect::<Vec<_>>().join(", "));
        let bursts: Vec<String> = clip.bursts.iter().filter_map(|(bone, frame, count)| Some(format!("{{Target = {}, Frame = {frame}, Count = {count}}}", number_of(dom, Target::Object(*bone))?))).collect();
        clips.push_str(&format!(
            "\n\t{{\n\t\tName = {},\n\t\tLooping = {},\n\t\tFps = {},\n\t\tCount = {},\n\t\tColumns = {{{}}},\n\t\tFixed = {{{}}},\n\t\tBursts = {{{}}},\n\t\tData = {{{}}},\n\t}},",
            luau_text(&clip.name),
            clip.looping,
            short(fps, 4),
            clip.count,
            moving.iter().map(column).collect::<Vec<_>>().join(", "),
            still.iter().map(fixed).collect::<Vec<_>>().join(", "),
            bursts.join(", "),
            names.iter().map(|n| format!("\"{n}\"")).collect::<Vec<_>>().join(", "),
        ));
    }
    clips.push_str("\n}");
    let script = |name: &str, source: String| InstanceBuilder::new("ModuleScript").with_name(name).with_property("Source", Variant::String(source));
    let player = dom.insert(model, script(PLAYER, include_str!("effect_player.luau").replace("\r\n", "\n").replace("--[[CLIPS]]", &clips)));
    for (name, rows) in data {
        dom.insert(player, script(&name, format!("return {{\n{rows}}}\n")));
    }
    for (i, (_, r)) in targets.iter().enumerate() {
        dom.insert(player, InstanceBuilder::new("ObjectValue").with_name(format!("Target{}", i + 1)).with_property("Value", Variant::Ref(*r)));
    }
}

/// Where the parts and Bones a model's objects can be in are.
pub(crate) fn place_of(part_ref: &HashMap<PartId, Ref>, bone_ref: &HashMap<BoneId, Ref>, holder: Holder) -> Option<Ref> {
    match holder {
        Holder::Part(part) => part_ref.get(&part).copied(),
        Holder::Bone(bone) => bone_ref.get(&bone).copied(),
    }
}
