//! Animations saved as curves, which Studio's Curve Editor makes. The bytes are ones Studio
//! wrote, and the numbers next to them are what its `GetValueAtTime` gave back for them.

use std::path::Path;

use glam::{EulerRot, Mat3, Quat, Vec3};
use kaye::animation::{Animation, EaseStyle, Priority, Smoothing};
use kaye::export;
use kaye::import::import_dom;
use kaye::math::Xf;
use kaye::scene::{BoneId, BoneLink, Scene};
use kaye::sequences;
use rbx_dom_weak::{InstanceBuilder, WeakDom};
use rbx_types::{Enum, Ref, Variant};

const CONSTANT: u8 = 0;
const LINEAR: u8 = 1;
const CUBIC: u8 = 2;

/// (0, 1.5, Linear), (0.5, -2, Constant), (1, 3, Cubic, 0.25 in and -0.75 out), (2, 0, Cubic).
const X: &str = "0200000004000000 01000000c03f0000e0c00000e0c0 0000000000c00000000000000000 0203000040400000803e000040bf 0200000000000000000000000000 0100000004000000 00000000b004000060090000c0120000";
/// (0, 0.1, Cubic), (1, 0.5, Cubic).
const TURN_X: &str = "0200000002000000 0200cdcccc3d0000000000000000 02000000003f0000000000000000 0100000002000000 0000000060090000";
/// (0.25, -0.3, Linear).
const TURN_Y: &str = "0200000001000000 01009a9999be0000000000000000 0100000001000000 58020000";
/// (0, 0.7, Constant).
const TURN_Z: &str = "0200000001000000 00003333333f0000000000000000 0100000001000000 00000000";
/// (0, Angles(0.2, 0, 0), Linear), (1, Angles(0, 0.4, 0.1), Cubic).
const SWAY: &str = "0100000002000000 0d7575cc3d000000000000000098b87e3f0000000000000000 0ea0ae223ce42e4b3e4fa2483d60957a3f0000000000000000 0100000002000000 0000000060090000";
/// (0, Angles(0.1, 0, 0), Constant), (1, Angles(0, 0.2, 0), Cubic, 0.3 in),
/// (2, Angles(0, 0, 1.2), Cubic, 0.6 out), (3, Angles(0.5, 0.5, 0), Linear).
const MIXED: &str = "0100000004000000 0cf6b64c3d000000000000000019ae7f3f0000000000000000 0e000000007575cc3d0000000098b87e3f9a99993e00000000 0e0000000000000000698c103f3249533f000000009a99193f 0d4477753e4477753effb57a3da054703f0000000000000000 0100000004000000 0000000060090000c0120000201c0000";
/// (0, 1, Cubic, 0.5 in), (1, 2, Cubic, -0.25 out), (2, 0, Cubic).
const LIFT: &str = "0200000003000000 02010000803f0000000000000000 020200000040000080be000080be 0200000000000000000000000000 0100000003000000 0000000060090000c0120000";
/// "Left" at 0.5 and "Right" at 1.25.
const STEPS: &str = "0200000002000000 4c65667400 526967687400 0100000002000000 b0040000b80b0000";

fn hex(text: &str) -> Vec<u8> {
    let digits: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    digits.chunks(2).map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap()).collect()
}

/// A FloatCurve's bytes as Studio writes them, from each key's time, value, tangents in and
/// out, and how it gets to the next.
fn curve(keys: &[(f32, f32, f32, f32, u8)]) -> Vec<u8> {
    let count = (keys.len() as u32).to_le_bytes();
    let mut bytes = [2u32.to_le_bytes(), count].concat();
    for (_, value, left, right, mode) in keys {
        bytes.extend([*mode, 0]);
        bytes.extend([value, left, right].iter().flat_map(|v| v.to_le_bytes()));
    }
    bytes.extend([1u32.to_le_bytes(), count].concat());
    bytes.extend(keys.iter().flat_map(|k| ((k.0 * 2400.0).round() as u32).to_le_bytes()));
    bytes
}

fn add(dom: &mut WeakDom, parent: Ref, class: &str, name: &str) -> Ref {
    dom.insert(parent, InstanceBuilder::new(class).with_name(name))
}

fn add_curve(dom: &mut WeakDom, parent: Ref, class: &str, name: &str, bytes: Vec<u8>) -> Ref {
    dom.insert(parent, InstanceBuilder::new(class).with_name(name).with_property("ValuesAndTimes", Variant::BinaryString(bytes.into())))
}

/// The X, Y and Z curves under a Position or Rotation, leaving out any with no bytes.
fn add_axes(dom: &mut WeakDom, parent: Ref, class: &str, name: &str, axes: [Vec<u8>; 3]) -> Ref {
    let curves = add(dom, parent, class, name);
    for (axis, bytes) in ["X", "Y", "Z"].into_iter().zip(axes) {
        if !bytes.is_empty() {
            add_curve(dom, curves, "FloatCurve", axis, bytes);
        }
    }
    curves
}

struct Saved {
    dom: WeakDom,
    animation: Ref,
}

impl Saved {
    /// The R15 rig with one empty CurveAnimation saved in it.
    fn new() -> Self {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join("R15Rig.rbxm");
        let mut dom = rbx_binary::from_reader(&std::fs::read(path).unwrap()[..]).unwrap();
        let top = dom.root().children()[0];
        let saves = add(&mut dom, top, "ObjectValue", "AnimSaves");
        let animation = dom.insert(saves, InstanceBuilder::new("CurveAnimation").with_name("Smooth").with_property("Loop", Variant::Bool(false)).with_property("Priority", Variant::Enum(Enum::from_u32(3))));
        Self { dom, animation }
    }

    /// The Folder for a part, inside the ones for everything it hangs from.
    fn folder(&mut self, chain: &[&str]) -> Ref {
        let mut at = self.animation;
        for name in chain {
            let found = self.dom.get_by_ref(at).unwrap().children().iter().copied().find(|c| self.dom.get_by_ref(*c).unwrap().name == *name);
            at = found.unwrap_or_else(|| add(&mut self.dom, at, "Folder", name));
        }
        at
    }

    fn load(&self) -> (Scene, Animation, Vec<String>) {
        let imported = import_dom(&self.dom, "test.rbxm").unwrap();
        let (mut scene, mut animation) = (imported.scene, Animation::default());
        let mut warnings = imported.warnings;
        warnings.extend(sequences::load(&mut animation, &mut scene, imported.sequences, 0, None));
        animation.ensure_clips(&scene);
        (scene, animation, warnings)
    }
}

const ROOT: [&str; 2] = ["HumanoidRootPart", "LowerTorso"];
const WAIST: [&str; 3] = ["HumanoidRootPart", "LowerTorso", "UpperTorso"];

fn moving(scene: &Scene, part: &str) -> BoneId {
    let moves_it = |bone: &BoneId| matches!(scene.bones[*bone].link, BoneLink::Joint { part1, .. } if scene.parts[part1].name == part);
    scene.joints(0).into_iter().find(moves_it).unwrap_or_else(|| panic!("nothing moves {part}"))
}

fn pose_at(animation: &Animation, bone: BoneId, seconds: f32) -> Xf {
    let track = &animation.tracks[&bone];
    track.sample_onto(seconds * animation.fps, Smoothing::None, (Xf::IDENTITY, 1.0)).unwrap().0
}

/// A rotation from the nine numbers `CFrame:GetComponents` gives after the position, which
/// go along its rows.
fn rows(numbers: [f32; 9]) -> Quat {
    Quat::from_mat3(&Mat3::from_cols_array(&numbers).transpose())
}

fn close(name: &str, got: f32, wanted: f32, by: f32) {
    assert!((got - wanted).abs() <= by, "{name}: got {got}, not {wanted}");
}

/// `Quat::angle_between` can't tell a few hundredths of a degree from nothing.
fn turned(name: &str, got: Quat, wanted: Quat, degrees: f32) {
    let turn = got.conjugate() * wanted;
    let off = (2.0 * turn.xyz().length().atan2(turn.w.abs())).to_degrees();
    assert!(off <= degrees, "{name} is {off} degrees off");
}

#[test]
fn a_curve_animation_plays_as_studio_plays_it() {
    let mut saved = Saved::new();
    let root = saved.folder(&ROOT);
    add_axes(&mut saved.dom, root, "Vector3Curve", "Position", [hex(X), Vec::new(), Vec::new()]);
    add_axes(&mut saved.dom, root, "EulerRotationCurve", "Rotation", [hex(TURN_X), hex(TURN_Y), hex(TURN_Z)]);
    let waist = saved.folder(&WAIST);
    add_curve(&mut saved.dom, waist, "RotationCurve", "Rotation", hex(SWAY));
    let steps = saved.animation;
    add_curve(&mut saved.dom, steps, "MarkerCurve", "Footsteps", hex(STEPS));

    let (scene, animation, warnings) = saved.load();
    assert_eq!(warnings, [] as [String; 0]);
    assert_eq!(animation.fps, 24.0, "a quarter of a second isn't a whole frame at 30");
    let clip = &animation.clips[animation.active_clip(0).unwrap()];
    assert_eq!((clip.name.as_str(), clip.looping, clip.priority, clip.end), ("Smooth", false, Priority::Action2, 48));
    let markers: Vec<(i32, &str, &str)> = clip.markers.iter().map(|m| (m.frame, m.name.as_str(), m.value.as_str())).collect();
    assert_eq!(markers, [(12, "Footsteps", "Left"), (30, "Footsteps", "Right")]);

    let root = moving(&scene, "LowerTorso");
    for (time, x) in [(0.0, 1.5), (0.25, -0.25), (0.5, -2.0), (0.75, -2.0), (1.0, 3.0), (1.5, 1.40625), (2.0, 0.0)] {
        close(&format!("X at {time}"), pose_at(&animation, root, time).pos.x, x, 1e-4);
    }
    let halfway = [0.7306817, -0.6154447, -0.2955202, 0.5486493, 0.7869427, -0.2823212, 0.4063106, 0.04415, 0.9126679];
    turned("the root", pose_at(&animation, root, 0.5).rot, rows(halfway), 0.005);
    let waist = moving(&scene, "UpperTorso");
    let swayed = [0.97885, -0.037928, 0.201033, 0.059984, 0.992685, -0.104781, -0.195589, 0.114623, 0.973964];
    turned("the waist", pose_at(&animation, waist, 0.5).rot, rows(swayed), 0.005);
}

/// What Studio gave for `MIXED`, at each time.
const MIXED_ROWS: [(f32, [f32; 9]); 5] = [
    (0.5, [1.0, 0.0, 0.0, 0.0, 0.9950042, -0.0998334, 0.0, 0.0998334, 0.9950042]),
    (1.25, [0.9677082, -0.1859796, 0.1701538, 0.1859796, 0.982422, 0.0160822, -0.1701538, 0.0160822, 0.9852863]),
    (1.5, [0.8194677, -0.5643718, 0.0997856, 0.5643718, 0.8249402, 0.030952, -0.0997856, 0.030952, 0.9945275]),
    (1.75, [0.5287791, -0.8482643, 0.0289841, 0.8482643, 0.5293286, 0.0160822, -0.0289841, 0.0160822, 0.9994505]),
    (2.5, [0.7899423, -0.5012255, 0.3532199, 0.5843338, 0.7899423, -0.1858637, -0.1858637, 0.3532199, 0.9169167]),
];

#[test]
fn whole_turns_keep_their_own_keys_and_easing() {
    let mut saved = Saved::new();
    let waist = saved.folder(&WAIST);
    add_curve(&mut saved.dom, waist, "RotationCurve", "Rotation", hex(MIXED));
    let (scene, animation, _) = saved.load();
    let waist = moving(&scene, "UpperTorso");
    for (time, numbers) in MIXED_ROWS {
        turned(&format!("the turn at {time}"), pose_at(&animation, waist, time).rot, rows(numbers), 0.002);
    }
    let keys = &animation.tracks[&waist].keys;
    let styles: Vec<(i32, EaseStyle)> = keys.iter().map(|k| (k.frame, k.easing.style)).collect();
    assert_eq!(styles, [(0, EaseStyle::Constant), (30, EaseStyle::Custom), (60, EaseStyle::Custom), (90, EaseStyle::Linear)]);
    assert!(keys.iter().all(|k| !k.sets(0) && k.sets(3) && k.sets(5)), "nothing keyed its position");
}

/// The position here eases its own way, so one key can't do both, and the turns become
/// curves of angles.
#[test]
fn turns_and_positions_that_ease_differently_both_play_right() {
    let mut saved = Saved::new();
    let waist = saved.folder(&WAIST);
    add_axes(&mut saved.dom, waist, "Vector3Curve", "Position", [Vec::new(), hex(LIFT), Vec::new()]);
    add_curve(&mut saved.dom, waist, "RotationCurve", "Rotation", hex(MIXED));
    let (scene, animation, _) = saved.load();
    let waist = moving(&scene, "UpperTorso");
    for (time, y) in [(0.5, 1.53125), (1.0, 2.0), (1.5, 0.96875), (2.0, 0.0)] {
        close(&format!("Y at {time}"), pose_at(&animation, waist, time).pos.y, y, 1e-4);
    }
    for (time, numbers) in MIXED_ROWS {
        turned(&format!("the turn at {time}"), pose_at(&animation, waist, time).rot, rows(numbers), 0.1);
    }
    let count = animation.tracks[&waist].keys.len();
    assert!(count < 12, "{count} keys is too many to work with");
}

/// Roblox measured a tangent's effect over a second, however long the span is.
#[test]
fn a_tangent_bends_as_much_on_a_long_span() {
    let mut saved = Saved::new();
    let root = saved.folder(&ROOT);
    add_axes(&mut saved.dom, root, "Vector3Curve", "Position", [curve(&[(0.0, 0.0, 0.0, 1.0, CUBIC), (2.0, 0.0, 0.0, 0.0, CUBIC)]), Vec::new(), Vec::new()]);
    let (scene, animation, _) = saved.load();
    close("X", pose_at(&animation, moving(&scene, "LowerTorso"), 1.0).pos.x, 0.25, 1e-4);
}

/// Every mix of easings on one key, each axis checked against its own formula.
#[test]
fn axes_that_ease_differently_on_one_key_each_go_their_own_way() {
    let mut saved = Saved::new();
    let root = saved.folder(&ROOT);
    let held = curve(&[(0.0, 1.0, 0.0, 0.0, CONSTANT), (1.0, 3.0, 0.0, 0.0, CONSTANT), (2.0, -1.0, 0.0, 0.0, LINEAR)]);
    let even = curve(&[(0.0, 0.0, 0.0, 0.0, LINEAR), (2.0, 4.0, 0.0, 0.0, LINEAR)]);
    let bent = curve(&[(0.0, 2.0, 0.0, -3.0, CUBIC), (1.0, 0.0, 1.0, 0.0, CONSTANT)]);
    add_axes(&mut saved.dom, root, "Vector3Curve", "Position", [held.clone(), even.clone(), bent.clone()]);
    add_axes(&mut saved.dom, root, "EulerRotationCurve", "Rotation", [even, held, bent]);
    let (scene, animation, _) = saved.load();
    let bone = moving(&scene, "LowerTorso");
    for frame in 0..=60 {
        let time = frame as f32 / 30.0;
        let held = if time < 1.0 { 1.0 } else if time < 2.0 { 3.0 } else { -1.0 };
        let even = time * 2.0;
        let t = time.min(1.0);
        let bent = (2.0 * t.powi(3) - 3.0 * t * t + 1.0) * 2.0 + (t.powi(3) - 2.0 * t * t + t) * -3.0 + (t.powi(3) - t * t);
        let pose = pose_at(&animation, bone, time);
        close(&format!("X at {time}"), pose.pos.x, held, 1e-4);
        close(&format!("Y at {time}"), pose.pos.y, even, 1e-4);
        close(&format!("Z at {time}"), pose.pos.z, bent, 1e-4);
        turned(&format!("the turn at {time}"), pose.rot, Quat::from_euler(EulerRot::XYZ, even, held, bent), 0.1);
    }
}

#[test]
fn a_spin_goes_all_the_way_round() {
    let mut saved = Saved::new();
    let root = saved.folder(&ROOT);
    let turns = std::f32::consts::TAU * 2.0;
    add_axes(&mut saved.dom, root, "EulerRotationCurve", "Rotation", [Vec::new(), curve(&[(0.0, 0.0, 0.0, 0.0, LINEAR), (2.0, turns, 0.0, 0.0, LINEAR)]), Vec::new()]);
    let (scene, animation, _) = saved.load();
    let bone = moving(&scene, "LowerTorso");
    for half_frame in 0..=120 {
        let time = half_frame as f32 / 60.0;
        turned(&format!("the spin at {time}"), pose_at(&animation, bone, time).rot, Quat::from_rotation_y(turns * time / 2.0), 0.1);
    }
}

/// Studio can turn its angles in any of six orders, and Kaye only has one.
#[test]
fn angles_in_another_order_turn_the_same() {
    for (number, order, axes) in [(1, EulerRot::XZY, [0, 2, 1]), (3, EulerRot::YXZ, [1, 0, 2]), (5, EulerRot::ZYX, [2, 1, 0])] {
        let mut saved = Saved::new();
        let root = saved.folder(&ROOT);
        let curves = [0.8, -1.1, 1.3].map(|angle| curve(&[(0.0, 0.0, 0.0, 0.0, LINEAR), (1.0, angle, 0.0, 0.0, LINEAR)]));
        let rotation = add_axes(&mut saved.dom, root, "EulerRotationCurve", "Rotation", curves);
        saved.dom.get_by_ref_mut(rotation).unwrap().properties.insert(ustr::ustr("RotationOrder"), Variant::Enum(Enum::from_u32(number)));
        let (scene, animation, _) = saved.load();
        let bone = moving(&scene, "LowerTorso");
        for frame in 0..=30 {
            let t = frame as f32 / 30.0;
            let angles = [0.8 * t, -1.1 * t, 1.3 * t];
            turned(&format!("{order:?} at {t}"), pose_at(&animation, bone, t).rot, Quat::from_euler(order, angles[axes[0]], angles[axes[1]], angles[axes[2]]), 0.1);
        }
        assert!(animation.tracks[&bone].keys.len() < 10, "{order:?} takes too many keys");
    }
}

#[test]
fn a_curve_saved_in_a_newer_way_is_a_warning_and_the_rest_still_loads() {
    let mut saved = Saved::new();
    let root = saved.folder(&ROOT);
    let mut newer = hex(X);
    newer[0] = 9;
    add_axes(&mut saved.dom, root, "Vector3Curve", "Position", [newer, hex(LIFT), Vec::new()]);
    let (scene, animation, warnings) = saved.load();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("Smooth"));
    close("Y", pose_at(&animation, moving(&scene, "LowerTorso"), 0.5).pos.y, 1.53125, 1e-4);
}

#[test]
fn a_rig_export_holds_kayes_copy_and_not_the_curves_it_came_from() {
    let mut saved = Saved::new();
    let root = saved.folder(&ROOT);
    add_axes(&mut saved.dom, root, "Vector3Curve", "Position", [hex(LIFT), Vec::new(), Vec::new()]);
    let (scene, mut animation, _) = saved.load();
    let clip = animation.active_clip(0).unwrap();
    animation.clips[clip].name = "Renamed".into();
    let dom = export::model_with_animations(&scene, &animation, 0).unwrap();
    let saved: Vec<(&str, &str)> = dom.descendants().filter(|i| matches!(i.class.as_str(), "CurveAnimation" | "KeyframeSequence")).map(|i| (i.class.as_str(), i.name.as_str())).collect();
    assert_eq!(saved, [("KeyframeSequence", "Renamed")]);
}

/// A part's position is where it's been moved to, which a curve with only one axis leaves
/// at the joint on the others.
#[test]
fn an_axis_with_no_curve_stays_at_the_joint() {
    let mut saved = Saved::new();
    let root = saved.folder(&ROOT);
    add_axes(&mut saved.dom, root, "Vector3Curve", "Position", [hex(LIFT), Vec::new(), Vec::new()]);
    let (scene, animation, _) = saved.load();
    let pose = pose_at(&animation, moving(&scene, "LowerTorso"), 0.5);
    assert_eq!(Vec3::new(0.0, pose.pos.y, pose.pos.z), Vec3::ZERO);
    assert_eq!(pose.rot, Quat::IDENTITY);
}
