//! IK on real R6 and R15 exports: its two controls, the knee, switching, and projects from
//! when Foot Lock was a modifier of its own.

use std::path::Path;

use glam::{EulerRot, Quat, Vec3};
use kaye::animation::{Animation, EaseStyle};
use kaye::import::import_file;
use kaye::math::Xf;
use kaye::modifiers::{self, Ik, ModifierKind};
use kaye::scene::{BoneId, BoneKind, Scene};
use kaye::{posing, project};

fn rig(file: &str) -> Scene {
    // Models from other programs are kept back for a later update, and still have to work.
    let open = if file.starts_with("models/") { kaye::models::import_file } else { import_file };
    open(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(file)).unwrap().scene
}

fn bone(s: &Scene, name: &str) -> BoneId {
    s.bones.iter().position(|b| b.name == name && !b.removed).unwrap_or_else(|| panic!("no bone {name}"))
}

/// Moves a bone in the world, whichever way its own axes point.
fn shift(s: &mut Scene, id: BoneId, turn: Quat, by: Vec3) {
    let frame = s.bones[id].frame;
    s.set_bone_frame(id, Xf::new((turn * frame.rot).normalize(), frame.pos + by));
}

/// A limb on either rig: its end, what it hangs from, its first bone, and its knee.
struct Limb {
    file: &'static str,
    end: &'static str,
    body: &'static str,
    upper: &'static str,
    middle: Option<&'static str>,
    /// The most its middle folds, and which way, in degrees.
    fold: f32,
}

const LEG: Limb = Limb { file: "R15Rig.rbxm", end: "RightAnkle", body: "Root", upper: "RightHip", middle: Some("RightKnee"), fold: -130.0 };
const ARM: Limb = Limb { file: "R15Rig.rbxm", end: "RightWrist", body: "Waist", upper: "RightShoulder", middle: Some("RightElbow"), fold: 130.0 };
const R6_LEG: Limb = Limb { file: "R6Rig.rbxm", end: "Right Hip", body: "RootJoint", upper: "Right Hip", middle: None, fold: 0.0 };
const R6_ARM: Limb = Limb { file: "R6Rig.rbxm", end: "Right Shoulder", body: "RootJoint", upper: "Right Shoulder", middle: None, fold: 0.0 };
const LIMBS: [Limb; 4] = [LEG, ARM, R6_LEG, R6_ARM];

fn ik_at(s: &Scene, index: usize) -> Ik {
    match s.modifiers[index].kind {
        ModifierKind::Ik(ik) => ik,
        _ => panic!("not IK"),
    }
}

fn change(s: &mut Scene, change: impl FnOnce(&mut Ik)) {
    if let ModifierKind::Ik(ik) = &mut s.modifiers[0].kind {
        change(ik);
    }
    s.evaluate();
}

/// The limb with IK on it, and what that has.
fn with_ik(limb: &Limb) -> (Scene, BoneId, Ik) {
    let mut s = rig(limb.file);
    let end = bone(&s, limb.end);
    modifiers::add_ik(&mut s, end);
    let ik = ik_at(&s, 0);
    (s, end, ik)
}

/// What stays on the target: an R15 foot's joint, or the sole of an R6 leg.
fn held(s: &Scene, limb: &Limb) -> Vec3 {
    let end = &s.bones[bone(s, limb.end)];
    if limb.middle.is_some() { end.head() } else { end.tail() }
}

fn frames(s: &Scene) -> Vec<(String, Xf)> {
    s.bones.iter().filter(|b| b.kind.is_joint()).map(|b| (b.name.clone(), b.frame)).collect()
}

fn assert_same(before: &[(String, Xf)], after: &[(String, Xf)], within: (f32, f32), when: &str) {
    for ((name, a), (_, b)) in before.iter().zip(after) {
        assert!(a.pos.distance(b.pos) < within.0, "{when}: {name} went from {} to {}, {} away", a.pos, b.pos, a.pos.distance(b.pos));
        let turned = 2.0 * (1.0 - a.rot.dot(b.rot).abs().min(1.0)).max(0.0).sqrt() * std::f32::consts::FRAC_1_SQRT_2 * 2.0;
        assert!(turned < within.1, "{when}: {name} turned by {turned}");
    }
}

/// What `Transform` on each joint alone would show, which is all Roblox plays back.
fn assert_plays_back(scene: &Scene, when: &str) {
    let mut plain = scene.clone();
    plain.modifiers.clear();
    for (i, b) in scene.bones.iter().enumerate() {
        plain.bones[i].pose = b.output();
    }
    plain.evaluate();
    for (a, b) in scene.parts.iter().zip(&plain.parts) {
        assert!(a.world.pos.distance(b.world.pos) < 1e-2 && a.world.rot.dot(b.world.rot).abs() > 0.9995, "{when}: {} plays back differently", a.name);
    }
}

/// The same numbers every run, from 0 to 1.
struct Numbers(u32);

impl Numbers {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.0 >> 8) as f32 / 16777216.0
    }

    fn between(&mut self, low: f32, high: f32) -> f32 {
        low + self.next() * (high - low)
    }

    fn vec(&mut self, most: f32) -> Vec3 {
        Vec3::new(self.between(-most, most), self.between(-most, most), self.between(-most, most))
    }

    fn turn(&mut self, most: f32) -> Quat {
        Quat::from_scaled_axis(self.vec(most))
    }
}

/// Poses a limb at random, with its knee or elbow folding the way they do. Every third is
/// left straight, where which way it bends is hardest to tell.
fn pose_limb(s: &mut Scene, n: &mut Numbers, limb: &Limb, nth: usize) {
    let turn = [n.between(-60.0, 140.0), n.between(-30.0, 30.0), n.between(-30.0, 30.0)].map(f32::to_radians);
    let id = bone(s, limb.upper);
    s.bones[id].pose = Xf::new(Quat::from_euler(EulerRot::XYZ, turn[0], turn[1], turn[2]), Vec3::ZERO);
    if let Some(middle) = limb.middle {
        let (middle, tip) = (bone(s, middle), bone(s, limb.end));
        let fold = if nth % 3 == 0 { 0.0 } else { limb.fold * n.next() };
        s.bones[middle].pose = Xf::new(Quat::from_rotation_x(fold.to_radians()), Vec3::ZERO);
        s.bones[tip].pose = Xf::new(Quat::from_rotation_x(0.3), Vec3::new(0.0, 0.05, 0.0));
    }
    s.evaluate();
}

#[test]
fn projects_with_foot_locks_play_the_same_on_every_frame() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/foot_locks");
    // The frames were saved on Windows, and a Mac rounds sines and square roots a little
    // differently. An elbow came out 0.0003 studs away there.
    let (far, turned) = if cfg!(windows) { (1e-4, 0.999999) } else { (1e-2, 0.9995) };
    let mut checked = 0;
    for entry in std::fs::read_dir(&folder).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "kaye") {
            continue;
        }
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let mut p = project::load(&path).unwrap();
        assert!(p.scene.modifiers.iter().all(|m| m.label() != "Foot Lock"), "{name}");
        let saved: Vec<f32> = std::fs::read(path.with_extension("frames")).unwrap().chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
        let mut saved = saved.chunks_exact(7);
        for clip in p.animation.clips_of(0) {
            p.animation.switch_clip(&mut p.scene, clip);
            p.animation.show_clip(clip);
            for half in 0..=120 {
                p.animation.apply(&mut p.scene, half as f32 * 0.5);
                for b in p.scene.bones.iter().filter(|b| b.kind.is_joint()) {
                    let was = saved.next().unwrap();
                    let (pos, rot) = (Vec3::new(was[0], was[1], was[2]), Quat::from_xyzw(was[3], was[4], was[5], was[6]));
                    assert!(b.frame.pos.distance(pos) < far && b.frame.rot.dot(rot).abs() > turned, "{name}: {} on frame {} of animation {clip}: {} not {pos}", b.name, half as f32 * 0.5, b.frame.pos);
                }
                checked += 1;
            }
        }
        assert!(saved.next().is_none(), "{name} plays everything that was saved");
    }
    assert_eq!(checked, 14 * 121, "every project, with both animations of the ones that have two");
}

#[test]
fn a_posed_limb_stays_where_it_is_when_it_gets_ik() {
    let mut n = Numbers(7);
    for limb in &LIMBS {
        for nth in 0..60 {
            let mut s = rig(limb.file);
            let body = bone(&s, limb.body);
            shift(&mut s, body, n.turn(1.0), n.vec(1.0));
            pose_limb(&mut s, &mut n, limb, nth);
            let before = frames(&s);
            let end = bone(&s, limb.end);
            modifiers::add_ik(&mut s, end);
            assert_same(&before, &frames(&s), (2e-3, 6e-3), &format!("IK on {}, pose {nth}", limb.end));
            modifiers::add_pole(&mut s, 0);
            assert_same(&before, &frames(&s), (2e-3, 6e-3), &format!("a pole on {}, pose {nth}", limb.end));
        }
    }
}

#[test]
fn switching_moves_nothing_whatever_the_controls_are_doing() {
    let mut n = Numbers(11);
    for limb in &LIMBS {
        for nth in 0..60 {
            let (mut s, _, ik) = with_ik(limb);
            let (body, top) = (bone(&s, limb.body), ik.top.unwrap());
            if nth % 4 == 1 {
                modifiers::add_pole(&mut s, 0);
                let pole = ik_at(&s, 0).pole.unwrap();
                shift(&mut s, pole, Quat::IDENTITY, n.vec(0.6));
            }
            change(&mut s, |ik| {
                ik.twist = if nth % 3 == 0 { n.between(-60.0, 60.0) } else { 0.0 };
                ik.planted = nth % 2 == 0 && limb.middle.is_some();
            });
            shift(&mut s, body, n.turn(0.4), n.vec(0.6));
            shift(&mut s, ik.target, n.turn(0.8), n.vec(1.0));
            shift(&mut s, top, n.turn(0.8), n.vec(0.3));
            for on in [false, true, false, true] {
                let before = frames(&s);
                modifiers::switch_ik(&mut s, 0, on);
                assert_eq!(modifiers::is_on(&s, 0), on);
                assert_same(&before, &frames(&s), (3e-3, 1e-2), &format!("{} to {}, try {nth}", limb.end, if on { "IK" } else { "FK" }));
                if !on {
                    // Posed on its own for a while, then taken back.
                    pose_limb(&mut s, &mut n, limb, nth);
                }
            }
        }
    }
}

#[test]
fn a_foot_stays_put_while_the_body_and_the_top_control_move() {
    let mut n = Numbers(3);
    for limb in &LIMBS {
        for planted in [false, true] {
            let (mut s, _, ik) = with_ik(limb);
            let (body, top) = (bone(&s, limb.body), ik.top.unwrap());
            if planted && limb.middle.is_some() {
                modifiers::set_planted(&mut s, 0, true);
            }
            let always = planted || limb.middle.is_none();
            // Out of reach only counts once it's planted.
            let far = if always { 1.5 } else { 0.35 };
            shift(&mut s, ik.target, Quat::IDENTITY, Vec3::Y * 0.6);
            let (place, home, hung) = (s.bones[ik.target].frame, s.bones[body].pose, s.bones[top].pose);
            let mut moved = 0.0f32;
            for step in 0..80 {
                s.bones[body].pose = home;
                s.bones[top].pose = hung;
                s.evaluate();
                shift(&mut s, body, n.turn(0.3), n.vec(far));
                shift(&mut s, top, n.turn(0.8), n.vec(far * 0.5));
                let when = format!("{} step {step}, planted: {planted}", limb.end);
                let reach = s.bones[top].head().distance(place.pos);
                assert!(!always || held(&s, limb).distance(place.pos) < 0.01, "{when}: {}", held(&s, limb).distance(place.pos));
                if !always && (0.7..1.5).contains(&reach) {
                    assert!(held(&s, limb).distance(place.pos) < 0.01, "{when}: {} with the hip {reach} away", held(&s, limb).distance(place.pos));
                    moved += 1.0;
                }
                assert_plays_back(&s, &when);
            }
            assert!(always || moved > 20.0, "enough of them were in reach: {moved}");
        }
    }
}

#[test]
fn the_top_control_follows_the_body_until_it_moves_on_its_own() {
    for limb in &LIMBS {
        let (mut s, _, ik) = with_ik(limb);
        let (top, body, upper) = (ik.top.unwrap(), bone(&s, limb.body), bone(&s, limb.upper));
        assert_eq!((s.bones[top].kind, s.bones[top].name.clone()), (BoneKind::IkTop, format!("{} Top", limb.upper)));
        let (hip, at) = (s.bones[upper].head(), s.bones[top].head());
        assert!(hip.distance(at) < 0.01, "{}: it starts at the hip", limb.end);
        shift(&mut s, ik.target, Quat::IDENTITY, Vec3::Y * 0.4);
        shift(&mut s, body, Quat::IDENTITY, Vec3::new(0.2, -0.1, 0.1));
        assert!(s.bones[top].head().distance(at + Vec3::new(0.2, -0.1, 0.1)) < 1e-3, "{}: it went with the body", limb.end);
        if limb.middle.is_none() {
            continue;
        }
        // Apart from the body, it takes the thigh with it, and the foot stays.
        let foot = held(&s, limb);
        shift(&mut s, top, Quat::IDENTITY, Vec3::new(0.3, 0.2, 0.0));
        assert!(s.bones[upper].head().distance(s.bones[top].head()) < 1e-3, "the thigh starts at the control");
        assert!(held(&s, limb).distance(foot) < 1e-3);
    }
}

fn side_of_knee(s: &Scene, limb: &Limb) -> Vec3 {
    let (hip, knee, foot) = (s.bones[bone(s, limb.upper)].head(), s.bones[bone(s, limb.middle.unwrap())].head(), held(s, limb));
    let line = (foot - hip).normalize();
    ((knee - hip) - line * (knee - hip).dot(line)).normalize()
}

#[test]
fn turning_the_top_control_turns_the_knee_by_as_much() {
    for limb in [LEG, ARM] {
        let (mut s, _, ik) = with_ik(&limb);
        shift(&mut s, ik.target, Quat::IDENTITY, Vec3::Y * 0.7);
        let before = side_of_knee(&s, &limb);
        let line = (held(&s, &limb) - s.bones[ik.top.unwrap()].head()).normalize();
        for degrees in [30.0f32, -75.0, 140.0] {
            let mut s = s.clone();
            shift(&mut s, ik.top.unwrap(), Quat::from_axis_angle(line, degrees.to_radians()), Vec3::ZERO);
            let wanted = Quat::from_axis_angle(line, degrees.to_radians()) * before;
            assert!(side_of_knee(&s, &limb).dot(wanted) > 0.999, "{} by {degrees}", limb.end);
            assert!(held(&s, &limb).distance(s.bones[ik.target].head()) < 1e-3);
        }
    }
    // One block turns on its own length instead, with its far end where it was.
    let (mut s, end, ik) = with_ik(&R6_LEG);
    let line = (held(&s, &R6_LEG) - s.bones[end].head()).normalize();
    let (rot, foot) = (s.bones[end].frame.rot, held(&s, &R6_LEG));
    shift(&mut s, ik.top.unwrap(), Quat::from_axis_angle(line, 0.7), Vec3::ZERO);
    assert!((s.bones[end].frame.rot.angle_between(rot) - 0.7).abs() < 0.02 && held(&s, &R6_LEG).distance(foot) < 1e-3);
}

/// The most any joint of a limb moves over one step of a path the target takes.
fn biggest_step(s: &mut Scene, limb: &Limb, target: BoneId, steps: usize, path: impl Fn(f32) -> Vec3) -> (f32, f32) {
    let (mut last, mut worst, mut went) = (None, 0.0f32, 0.0f32);
    for step in 0..=steps {
        let to = path(step as f32 / steps as f32);
        let rot = s.bones[target].frame.rot;
        s.set_bone_frame(target, Xf::new(rot, to));
        let knee = s.bones[bone(s, limb.middle.unwrap())].head();
        if let Some((k, t)) = last.replace((knee, to)) {
            worst = worst.max(knee.distance(k));
            went = went.max(to.distance(t));
        }
    }
    (worst, went)
}

#[test]
fn a_knee_never_jumps_and_eases_straight() {
    for limb in [LEG, ARM] {
        let (s, _, ik) = with_ik(&limb);
        let hip = s.bones[ik.top.unwrap()].head();
        // Straight out past full reach, and back in, at several slants.
        for slant in [Vec3::NEG_Y, Vec3::new(0.3, -1.0, -0.6), Vec3::new(-0.4, -0.8, 0.5), Vec3::NEG_Z] {
            let way = slant.normalize();
            let (worst, went) = biggest_step(&mut s.clone(), &limb, ik.target, 800, |t| hip + way * (0.9 + 1.4 * t));
            // Before this it went over 20 times as far as the foot did in the last of it.
            assert!(worst < went * 4.5, "{} toward {way}: the knee went {worst} while the foot went {went}", limb.end);
        }
        // Past the hip, closer than the leg can fold, on every side of it.
        for side in [0.05, 0.15, -0.05, -0.2] {
            for (from, to) in [(Vec3::new(side, -1.2, side), Vec3::new(side, -0.1, -1.2)), (Vec3::new(side, -0.6, 1.0), Vec3::new(side, -0.6, -1.0)), (Vec3::new(side, -0.25, 0.8), Vec3::new(side, -0.25, -0.8))] {
                let (worst, went) = biggest_step(&mut s.clone(), &limb, ik.target, 800, |t| hip + from.lerp(to, t));
                assert!(worst < went * 15.0, "{} from {from} to {to}: the knee went {worst} while the foot went {went}", limb.end);
            }
        }
    }
}

#[test]
fn the_knee_goes_with_the_foot_as_well_as_the_hip() {
    let (mut s, end, ik) = with_ik(&LEG);
    shift(&mut s, ik.target, Quat::IDENTITY, Vec3::Y * 0.7);
    let before = side_of_knee(&s, &LEG);
    let mut last = 0.0;
    for degrees in [10.0f32, 30.0, 60.0, 90.0] {
        let mut s = s.clone();
        shift(&mut s, ik.target, Quat::from_rotation_y(degrees.to_radians()), Vec3::ZERO);
        let turned = before.angle_between(side_of_knee(&s, &LEG)).to_degrees();
        assert!(turned > last && (degrees * 0.3..degrees * 0.7).contains(&turned), "a foot turned {degrees} turned the knee {turned}");
        last = turned;
    }
    // Pointing the toes leaves it alone.
    let mut toes = s.clone();
    let hinge = (before.cross(Vec3::NEG_Y)).normalize();
    shift(&mut toes, ik.target, Quat::from_axis_angle(hinge, 0.8), Vec3::ZERO);
    assert!(before.angle_between(side_of_knee(&toes, &LEG)) < 0.12, "{}", before.angle_between(side_of_knee(&toes, &LEG)));
    // Nor does a foot that isn't on its target's rotation say anything.
    change(&mut s, |ik| ik.match_rotation = false);
    shift(&mut s, ik.target, Quat::from_rotation_y(1.0), Vec3::ZERO);
    assert!(before.angle_between(side_of_knee(&s, &LEG)) < 0.01);
    assert!(s.bones[end].frame.pos.distance(s.bones[ik.target].head()) < 1e-3);
}

#[test]
fn out_of_reach_a_planted_foot_shares_the_gap_between_its_joints() {
    let (mut s, end, ik) = with_ik(&LEG);
    let (hip, knee) = (bone(&s, "RightHip"), bone(&s, "RightKnee"));
    let away = Vec3::NEG_Y * 0.9;
    let mut loose = s.clone();
    shift(&mut loose, ik.target, Quat::IDENTITY, away);
    assert!(loose.bones[end].solved.pos.length() < 0.02, "it comes off its target, as before");
    modifiers::set_planted(&mut s, 0, true);
    shift(&mut s, ik.target, Quat::IDENTITY, away);
    let gaps = [hip, knee, end].map(|b| s.bones[b].frame.pos.distance(s.bones[b].joint_base.pos));
    assert!(gaps.iter().all(|g| (g - gaps[0]).abs() < 0.03 && *g > 0.25), "{gaps:?}");
    assert!(s.bones[end].head().distance(s.bones[ik.target].head()) < 1e-3);
    // An R6 leg is all one, so it's the top that gives way.
    let (mut s, end, ik) = with_ik(&R6_LEG);
    shift(&mut s, ik.target, Quat::IDENTITY, away);
    assert!(held(&s, &R6_LEG).distance(s.bones[ik.target].head()) < 1e-3);
    assert!((s.bones[end].head().distance(s.bones[ik.top.unwrap()].head()) - 0.9).abs() < 0.02);
}

#[test]
fn any_part_of_a_limb_stands_for_all_of_it() {
    let s = rig("R15Rig.rbxm");
    let tip = |name: &str| s.bones[modifiers::limb_tip(&s, bone(&s, name))].name.clone();
    for (part, end) in [("RightHip", "RightAnkle"), ("RightKnee", "RightAnkle"), ("RightAnkle", "RightAnkle"), ("LeftShoulder", "LeftWrist"), ("LeftElbow", "LeftWrist"), ("Neck", "Neck"), ("Waist", "Waist")] {
        assert_eq!(tip(part), end, "{part}");
    }
    let names = |s: &Scene| {
        let mut names: Vec<String> = modifiers::limb_tips(s, 0).iter().map(|b| s.bones[*b].name.clone()).collect();
        names.sort();
        names
    };
    assert_eq!(names(&s), ["LeftAnkle", "LeftWrist", "RightAnkle", "RightWrist"]);
    let mut s = rig("R6Rig.rbxm");
    assert_eq!(names(&s), ["Left Hip", "Left Shoulder", "Right Hip", "Right Shoulder"]);
    // With IK, grabbing the thigh takes its top control and the foot its target.
    let mut r15 = rig("R15Rig.rbxm");
    let [hip, knee, foot] = ["RightHip", "RightKnee", "RightAnkle"].map(|b| bone(&r15, b));
    let target = modifiers::add_ik(&mut r15, foot);
    let top = ik_at(&r15, 0).top.unwrap();
    assert_eq!([hip, knee, foot].map(|b| modifiers::control_of(&r15, b)), [top, knee, target]);
    assert_eq!([hip, knee, foot].map(|b| modifiers::locked_by_ik(&r15, b)), [false, true, false]);
    assert_eq!([target, top].map(|c| modifiers::owner_of(&r15, c)), [foot, foot]);
    assert_eq!([hip, knee, foot].map(|b| modifiers::ik_moving(&r15, b)), [Some(0); 3]);
    // Without its top control it's as it was: the hip stays on the body.
    let gone = modifiers::delete_bones(&mut r15, &[top]);
    assert_eq!((gone, ik_at(&r15, 0).top), (vec![top], None));
    assert!(modifiers::locked_by_ik(&r15, hip) && r15.modifiers.len() == 1);
    modifiers::add_top(&mut r15, 0);
    assert!(ik_at(&r15, 0).top.is_some_and(|t| t != top));
    // Deleting the target takes all of it.
    let leg = bone(&s, "Right Hip");
    let target = modifiers::add_ik(&mut s, leg);
    assert_eq!(modifiers::delete_bones(&mut s, &[target]).len(), 2);
    assert!(s.modifiers.is_empty() && s.bones.iter().filter(|b| b.kind.is_control()).all(|b| b.removed));
}

#[test]
fn a_switch_partway_through_an_animation_leaves_the_frames_before_alone() {
    for limb in [LEG, R6_LEG] {
        let mut s = rig(limb.file);
        let (body, upper, end) = (bone(&s, limb.body), bone(&s, limb.upper), bone(&s, limb.end));
        let mut a = Animation { start: 0, end: 60, ..Animation::default() };
        for frame in (0..=60).step_by(10) {
            let t = frame as f32 / 60.0;
            s.set_bone_pose(upper, Xf::new(Quat::from_rotation_x(0.6 * (t * 6.0).sin()), Vec3::ZERO));
            a.set_key(upper, frame, s.bones[upper].pose);
            a.set_key(body, frame, Xf::new(Quat::from_rotation_y(0.3 * t), Vec3::new(0.0, 0.0, 0.8 * t)));
        }
        a.ensure_clips(&s);
        a.apply(&mut s, 0.0);
        modifiers::add_ik(&mut s, end);
        modifiers::switch_ik(&mut s, 0, false);
        let play = |s: &Scene, a: &Animation| -> Vec<Vec<(String, Xf)>> {
            let mut s = s.clone();
            (0..=60).map(|f| { a.apply(&mut s, f as f32); frames(&s) }).collect()
        };
        let before = play(&s, &a);
        a.apply(&mut s, 20.0);
        posing::switch_ik(&mut s, &mut a, 0, true, Some(20));
        let with = play(&s, &a);
        for f in 0..=20 {
            assert_same(&before[f], &with[f], (3e-3, 1e-2), &format!("{} on frame {f}", limb.end));
        }
        // It holds the foot from there on.
        let place = with[20].iter().find(|(name, _)| name == limb.end).unwrap().1;
        let place = if limb.middle.is_some() { place.pos } else { place.point(s.bones[end].tail_local) };
        a.apply(&mut s, 40.0);
        let strayed = held(&s, &limb).distance(place);
        assert!(strayed < 0.25 && (limb.middle.is_some() || strayed < 0.01), "{}: {strayed}", limb.end);
        posing::switch_ik(&mut s, &mut a, 0, false, Some(40));
        let after = play(&s, &a);
        for f in 0..=40 {
            assert_same(&with[f], &after[f], (3e-3, 1e-2), &format!("{} on frame {f}, let go on 40", limb.end));
        }
        // Back on its own keys by the next one.
        for f in 50..=60 {
            assert_same(&before[f], &after[f], (3e-3, 1e-2), &format!("{} on frame {f}, back on its keys", limb.end));
        }
        // Baked, it plays the same with nothing solving it.
        let indices: Vec<usize> = (0..s.modifiers.len()).collect();
        posing::bake(&mut s, &mut a, &indices);
        assert!(s.modifiers.is_empty());
        for (f, now) in play(&s, &a).iter().enumerate() {
            assert_same(&after[f], now, (3e-3, 1e-2), &format!("{} baked, frame {f}", limb.end));
        }
    }
}

#[test]
fn a_foot_keyed_on_every_frame_eases_back_once_its_let_go() {
    let mut s = rig("R15Rig.rbxm");
    let (body, hip, foot) = (bone(&s, "Root"), bone(&s, "RightHip"), bone(&s, "RightAnkle"));
    let mut a = Animation { start: 0, end: 60, ..Animation::default() };
    for frame in 0..=60 {
        let t = frame as f32 / 60.0;
        a.set_key(body, frame, Xf::new(Quat::IDENTITY, Vec3::new(0.0, 0.0, -1.2 * t)));
        a.set_key(hip, frame, Xf::new(Quat::from_rotation_x(0.4 * (t * 6.0).sin()), Vec3::ZERO));
    }
    a.ensure_clips(&s);
    a.apply(&mut s, 10.0);
    modifiers::add_ik(&mut s, foot);
    modifiers::switch_ik(&mut s, 0, false);
    posing::switch_ik(&mut s, &mut a, 0, true, Some(10));
    a.apply(&mut s, 30.0);
    posing::switch_ik(&mut s, &mut a, 0, false, Some(30));
    let mut last: Option<Vec3> = None;
    for f in 28..=60 {
        a.apply(&mut s, f as f32);
        let now = s.bones[foot].head();
        assert!(last.is_none_or(|l| l.distance(now) < 0.16), "frame {f}: it went {}", last.unwrap().distance(now));
        last = Some(now);
    }
}

#[test]
fn a_project_says_how_new_a_kaye_it_takes() {
    let folder = std::env::temp_dir().join(format!("kaye-ik-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("ik.kaye");
    let view = project::View { frame: 0.0, target: Vec3::ZERO, yaw: 0.0, pitch: 0.0, roll: 0.0, dist: 10.0, ortho: false, floor_y: 0.0, camera: None, preview: false, through: false, motion_paths: Vec::new(), references: Vec::new() };
    let version = |path: &Path| serde_json::from_slice::<serde_json::Value>(&std::fs::read(path).unwrap()).unwrap()["kaye_project"].as_u64().unwrap();
    // One with nothing new in it still opens in the last version.
    let old = project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/foot_locks/r15-ik.kaye")).unwrap();
    project::save(&path, &old.scene, &old.animation, &view).unwrap();
    assert_eq!(version(&path), 2);
    let (mut s, _, _) = with_ik(&LEG);
    let mut a = Animation::default();
    a.ensure_clips(&s);
    modifiers::set_planted(&mut s, 0, true);
    project::save(&path, &s, &a, &view).unwrap();
    assert_eq!(version(&path), 3);
    let again = project::load(&path).unwrap();
    assert_eq!(again.scene.modifiers, s.modifiers);
    assert_same(&frames(&s), &frames(&again.scene), (1e-6, 1e-3), "reopened");
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_foot_lock_becomes_ik_that_can_be_changed_like_any_other() {
    let mut p = project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/foot_locks/r15-keys.kaye")).unwrap();
    let index = modifiers::ik_of(&p.scene, bone(&p.scene, "RightAnkle")).unwrap();
    let ik = ik_at(&p.scene, index);
    assert!(ik.lock && ik.stays_planted() && ik.top.is_none());
    assert!(p.animation.tracks[&ik.target].keys.iter().all(|k| k.easing.style == EaseStyle::Constant));
    // A top control moves nothing, on or off.
    for frame in [2.0, 10.0, 35.0] {
        p.animation.apply(&mut p.scene, frame);
        let mut s = p.scene.clone();
        let before = frames(&s);
        modifiers::add_top(&mut s, index);
        assert_same(&before, &frames(&s), (2e-3, 6e-3), &format!("a top control on frame {frame}"));
        for on in [false, true, false] {
            modifiers::switch_ik(&mut s, index, on);
            assert_same(&before, &frames(&s), (2e-3, 6e-3), &format!("switched to {on} on frame {frame}"));
        }
    }
    modifiers::set_planted(&mut p.scene, index, false);
    let ik = ik_at(&p.scene, index);
    assert!(!ik.lock && !ik.stays_planted() && ik.smooth);
}

/// How far a limb has turned on its own length since `rest`, in degrees, with the side that
/// bends going away from the other limb as more than 0. Legs bend forward, and arms back.
fn opened(rest: &Scene, now: &Scene, name: &str) -> f32 {
    let body = rest.parts.iter().find(|p| p.name == "HumanoidRootPart").unwrap().world.rot;
    let bends = body * if name.contains("Hip") { Vec3::NEG_Z } else { Vec3::Z };
    let out = body * if name.contains("Left") { Vec3::NEG_X } else { Vec3::X };
    let rot = |s: &Scene| s.bones[bone(s, name)].frame.rot;
    let faces = rot(now) * rot(rest).inverse() * bends;
    faces.dot(out).atan2(faces.dot(bends)).to_degrees()
}

const R6_LIMBS: [&str; 4] = ["Right Hip", "Left Hip", "Right Shoulder", "Left Shoulder"];

/// An R6 rig with IK on one limb.
fn r6_with_ik(name: &str) -> (Scene, BoneId, BoneId) {
    let mut s = rig("R6Rig.rbxm");
    let limb = bone(&s, name);
    let target = modifiers::add_ik(&mut s, limb);
    (s, limb, target)
}

#[test]
fn r6_limbs_open_outward_as_the_body_comes_down() {
    for name in R6_LIMBS {
        let (rest, limb, target) = r6_with_ik(name);
        let sole = rest.bones[target].head();
        let lowered = |lean: Option<f32>, down: f32| {
            let mut s = rest.clone();
            if let Some(lean) = lean {
                change(&mut s, |ik| ik.lean = lean);
            }
            let body = bone(&s, "RootJoint");
            shift(&mut s, body, Quat::IDENTITY, Vec3::NEG_Y * down);
            assert!(s.bones[limb].tail().distance(sole) < 1e-3, "{name}, {down} down: its end left its place");
            assert_plays_back(&s, name);
            s
        };
        let mut last = 0.0;
        for down in 1..=15 {
            let now = opened(&rest, &lowered(None, down as f32 * 0.1), name);
            assert!(now >= last && now - last < 3.0, "{name}: {last} to {now} at {down}");
            last = now;
        }
        assert!((8.0..15.0).contains(&last), "{name} opened by {last}");
        // One that doesn't lean has no reason to turn, and a pole says which way it faces.
        assert!(opened(&rest, &lowered(Some(0.0), 1.0), name).abs() < 0.1, "{name} turned with no lean");
        let mut s = rest.clone();
        modifiers::add_pole(&mut s, 0);
        let body = bone(&s, "RootJoint");
        shift(&mut s, body, Quat::IDENTITY, Vec3::NEG_Y);
        assert!(opened(&rest, &s, name).abs() < 1.0, "{name} turned off its pole");
    }
}

#[test]
fn stepping_forward_or_back_doesnt_turn_an_r6_leg() {
    for name in ["Right Hip", "Left Hip"] {
        for by in [-1.2, -0.6, 0.6, 1.2] {
            let (rest, limb, target) = r6_with_ik(name);
            let mut s = rest.clone();
            // As far from the hip as it was, so there's no lean in it.
            let (hip, sole) = (s.bones[limb].head(), s.bones[target].head());
            let swung = Quat::from_rotation_x(by * 0.5) * (sole - hip);
            shift(&mut s, target, Quat::IDENTITY, hip + swung - sole);
            assert!(s.bones[limb].tail().distance(hip + swung) < 1e-3);
            assert!(opened(&rest, &s, name).abs() < 0.1, "{name}, {by}: turned by {}", opened(&rest, &s, name));
        }
    }
}

/// Everywhere an end can go, including behind the body and overhead. Pointing exactly opposite
/// to how it hangs is left out, since a limb can have got there any way round.
#[test]
fn an_r6_limb_never_jumps_wherever_its_end_goes() {
    for name in R6_LIMBS {
        let (rest, limb, target) = r6_with_ik(name);
        let joint = rest.bones[limb].head();
        let reach = rest.bones[target].head() - joint;
        for (turns, far) in [(Vec3::X, 1.0), (Vec3::X, 0.6), (Vec3::Z, 1.0), (Vec3::Z, 0.6), (Vec3::new(1.0, 0.0, 0.4), 0.8), (Vec3::new(1.0, 0.3, -0.4), 1.1)] {
            let mut s = rest.clone();
            let mut last: Option<Quat> = None;
            for step in 0..=720 {
                let to = joint + Quat::from_axis_angle(turns.normalize(), (step as f32 * 0.5).to_radians()) * reach * far;
                let from = s.bones[target].head();
                shift(&mut s, target, Quat::IDENTITY, to - from);
                let rot = s.bones[limb].frame.rot;
                let opposite = (to - joint).normalize().dot(reach.normalize()) < -0.98;
                let by = last.map_or(0.0, |last| rot.angle_between(last).to_degrees());
                assert!(opposite || by < 3.0, "{name} round {turns}, {far} out: turned {by} at step {step}");
                last = (!opposite).then_some(rot);
            }
        }
    }
}

/// The knees and elbows of a rig from another program, each with IK that has pulled its end
/// part of the way to its top. Says how far each went toward `forward`.
fn folds(s: &Scene, forward: Vec3) -> Vec<(String, f32)> {
    let mut out = Vec::new();
    for tip in modifiers::limb_tips(s, 0) {
        let mut s = s.clone();
        let target = modifiers::add_ik(&mut s, tip);
        let chain = modifiers::chain_of(&s, tip, &ik_at(&s, 0));
        assert_eq!(chain.len(), 2, "{} bends more than its two long bones", s.bones[tip].name);
        let top = s.bones[chain[0]].head();
        let end = s.bones[tip].head();
        s.set_bone_frame(target, Xf::new(s.bones[target].frame.rot, end.lerp(top, 0.35)));
        let middle = top.lerp(s.bones[tip].head(), 0.5);
        out.push((s.bones[tip].name.clone(), (s.bones[chain[1]].head() - middle).dot(forward)));
    }
    out
}

/// A person from another program, whose limbs are built nearly straight.
fn soldier() -> Scene {
    use kaye::scene::{Bone, BoneLink};
    let mut s = rig("models/man.glb");
    s.at_rest.0 = true;
    for id in kaye::skeleton::bones(&s, 0) {
        s.bones[id].removed = true;
        s.rigs[0].bones.retain(|b| *b != id);
        s.skinned_order.retain(|b| *b != id);
    }
    let mut made: Vec<(String, BoneId, Vec3)> = Vec::new();
    let mut add = |s: &mut Scene, name: &str, parent: Option<&str>, at: Vec3| {
        let above = parent.map(|p| made.iter().find(|m| m.0 == p).unwrap().clone());
        let local = Xf::new(Quat::IDENTITY, at - above.as_ref().map_or(Vec3::ZERO, |a| a.2));
        let parent = above.map(|a| a.1);
        let id = s.bones.len();
        let mut bone = Bone::new(name.to_string(), BoneKind::Skinned, BoneLink::Skinned { parent_part: None, parent_bone: parent, local }, parent);
        bone.rig = 0;
        s.bones.push(bone);
        s.rigs[0].bones.push(id);
        s.skinned_order.push(id);
        if let Some(parent) = parent {
            s.bones[parent].children.push(id);
        }
        made.push((name.to_string(), id, at));
    };
    // The hips are a hair over the middle, which is how people are.
    let (low, high) = s.bounds(Some(0)).unwrap();
    let up = |share: f32| low.y + (high.y - low.y) * share;
    add(&mut s, "Hips", None, Vec3::new(0.0, up(0.53), 0.0));
    add(&mut s, "Spine", Some("Hips"), Vec3::new(0.0, up(0.7), 0.0));
    for (side, x) in [("Left", -1.0), ("Right", 1.0)] {
        for (name, parent, at) in [
            ("Shoulder", "Spine", Vec3::new(0.1, up(0.8), 0.0)),
            ("Arm", "Shoulder", Vec3::new(0.5, up(0.8), 0.0)),
            ("ForeArm", "Arm", Vec3::new(0.8, up(0.66), 0.0)),
            ("Hand", "ForeArm", Vec3::new(1.1, up(0.52), 0.0)),
            ("UpLeg", "Hips", Vec3::new(0.3, up(0.51), 0.0)),
            ("LegTwist", "UpLeg", Vec3::new(0.3, up(0.4), 0.0)),
            ("Leg", "UpLeg", Vec3::new(0.3, up(0.27), 0.0)),
            ("Foot", "Leg", Vec3::new(0.3, up(0.05), 0.0)),
        ] {
            let parent = if ["Spine", "Hips"].contains(&parent) { parent.to_string() } else { format!("{side}{parent}") };
            add(&mut s, &format!("{side}{name}"), Some(&parent), at * Vec3::new(x, 1.0, 1.0));
        }
    }
    s.evaluate();
    s
}

#[test]
fn knees_go_forward_and_elbows_back_on_rigs_from_other_programs() {
    let mut s = soldier();
    let check = |s: &Scene, forward: Vec3| {
        let folds = folds(s, forward);
        assert_eq!(folds.len(), 4);
        for (name, went) in folds {
            assert!(if name.contains("Foot") { went > 0.2 } else { went < -0.1 }, "{name} went {went}");
        }
    };
    check(&s, Vec3::NEG_Z);
    // Built facing the other way, its left is where its right was.
    let names: Vec<Option<String>> = s.bones.iter().map(|b| posing::mirrored_name(&b.name)).collect();
    s.bones.iter_mut().zip(names).filter_map(|(b, n)| Some((b, n?))).for_each(|(b, n)| b.name = n);
    check(&s, Vec3::Z);
}
