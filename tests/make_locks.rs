//! Temporary: saves projects with Foot Locks as this version of Kaye makes and plays them.
use std::path::Path;
use glam::{Quat, Vec3};
use kaye::animation::{Animation, EaseStyle, Easing, Track};
use kaye::import::import_file;
use kaye::math::Xf;
use kaye::modifiers::{self, ModifierKind};
use kaye::posing;
use kaye::scene::{BoneId, Scene};

fn rig(file: &str) -> Scene {
    let mut s = import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(file)).unwrap().scene;
    s.rigs[0].model = None;
    s.evaluate();
    s
}
fn bone(s: &Scene, name: &str) -> BoneId { s.bones.iter().position(|b| b.name == name).unwrap() }
fn shift(s: &mut Scene, id: BoneId, turn: Quat, by: Vec3) {
    let f = s.bones[id].frame;
    s.set_bone_frame(id, Xf::new((turn * f.rot).normalize(), f.pos + by));
}
const RIGS: [(&str, &str, &str, &str, &str); 2] = [("R15Rig.rbxm", "RightAnkle", "Root", "RightHip", "LeftWrist"), ("R6Rig.rbxm", "Right Hip", "RootJoint", "Right Hip", "Left Shoulder")];

fn walk(which: usize) -> (Scene, Animation, BoneId, BoneId, BoneId) {
    let (file, foot, body, swings, hand) = RIGS[which];
    let mut s = rig(file);
    let mut a = Animation { start: 0, end: 60, ..Animation::default() };
    let [foot, body, swings, hand] = [foot, body, swings, hand].map(|n| bone(&s, n));
    let home = s.bones[body].frame;
    for frame in (0..=60).step_by(6) {
        let t = frame as f32 / 60.0;
        let turn = Quat::from_rotation_y(0.4 * (t * 5.0).sin()) * Quat::from_rotation_z(0.1 * (t * 9.0).sin());
        s.set_bone_frame(body, Xf::new((turn * home.rot).normalize(), home.pos + Vec3::new(0.1 * t, -0.35 * (t * 12.0).sin().abs(), -1.6 * t)));
        s.set_bone_pose(swings, Xf::new(Quat::from_rotation_x(0.5 * (t * 6.0).sin()), Vec3::ZERO));
        a.set_key(body, frame, s.bones[body].pose);
        a.set_key(swings, frame, s.bones[swings].pose);
    }
    a.ensure_clips(&s);
    a.apply(&mut s, 0.0);
    (s, a, foot, body, hand)
}
fn toggle(s: &mut Scene, a: &mut Animation, tip: BoneId, on: bool, frame: i32) {
    a.apply(s, frame as f32);
    posing::set_locks(s, a, &[tip], on, Some(frame));
    a.apply(s, frame as f32);
}
fn ik(s: &mut Scene, a: &mut Animation, foot: BoneId, pole: bool, twist: f32) -> BoneId {
    let target = modifiers::add_ik(s, foot);
    let index = s.modifiers.len() - 1;
    if pole {
        modifiers::add_pole(s, index);
        let ModifierKind::Ik(ik) = s.modifiers[index].kind else { unreachable!() };
        shift(s, ik.pole.unwrap(), Quat::IDENTITY, Vec3::new(1.2, 0.0, 0.3));
    }
    if let ModifierKind::Ik(ik) = &mut s.modifiers[index].kind { ik.twist = twist; }
    s.evaluate();
    let home = s.bones[target].pose;
    for (frame, by) in [(0, Vec3::ZERO), (20, Vec3::new(0.0, 0.4, -0.5)), (40, Vec3::new(0.0, 0.0, -0.9)), (60, Vec3::new(0.1, 0.2, -1.5))] {
        a.set_key_full(target, frame, Xf::new(home.rot, home.pos + by), 1.0);
    }
    target
}
fn write(name: &str, s: &mut Scene, a: &mut Animation) {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/foot_locks");
    let view = kaye::project::View { frame: 0.0, target: Vec3::ZERO, yaw: 0.0, pitch: 0.0, roll: 0.0, dist: 10.0, ortho: false, floor_y: 0.0, camera: None, preview: false, through: false, motion_paths: Vec::new(), references: Vec::new() };
    a.apply(s, 0.0);
    let path = folder.join(format!("{name}.kaye"));
    kaye::project::save(&path, s, a, &view).unwrap();
    // As the saved file plays, with every animation of the rig in turn.
    let mut p = kaye::project::load(&path).unwrap();
    let mut out: Vec<u8> = Vec::new();
    for clip in p.animation.clips_of(0) {
        p.animation.switch_clip(&mut p.scene, clip);
        p.animation.show_clip(clip);
        for half in 0..=120 {
            p.animation.apply(&mut p.scene, half as f32 * 0.5);
            for b in p.scene.bones.iter().filter(|b| b.kind.is_joint()) {
                for n in b.frame.pos.to_array().into_iter().chain(b.frame.rot.to_array()) { out.extend(n.to_le_bytes()); }
            }
        }
    }
    std::fs::write(folder.join(format!("{name}.frames")), out).unwrap();
}

#[test]
fn make() {
    for (which, short) in [(0, "r15"), (1, "r6")] {
        // Several locks on a leg and one on a hand, over plain keys.
        let (mut s, mut a, foot, _, hand) = walk(which);
        for (tip, on, frame) in [(foot, true, 5), (foot, false, 20), (foot, true, 31), (foot, false, 48), (hand, true, 12), (hand, false, 40)] {
            toggle(&mut s, &mut a, tip, on, frame);
        }
        write(&format!("{short}-keys"), &mut s, &mut a);
        // Held all the way along with no keys of its own, with a pole and a twist on the lock.
        let (mut s, mut a, foot, _, hand) = walk(which);
        for tip in [foot, hand] { posing::set_locks(&mut s, &mut a, &[tip], true, None); }
        modifiers::add_pole(&mut s, 0);
        if let ModifierKind::Ik(ik) = &mut s.modifiers[1].kind { ik.twist = 25.0; ik.match_rotation = false; }
        write(&format!("{short}-whole"), &mut s, &mut a);
        // Over IK with its own keys, a pole and a twist.
        for (kind, pole, twist) in [("ik", false, 0.0), ("pole", true, -20.0)] {
            let (mut s, mut a, foot, _, _) = walk(which);
            ik(&mut s, &mut a, foot, pole, twist);
            for (on, frame) in [(true, 10), (false, 25), (true, 38), (false, 52)] { toggle(&mut s, &mut a, foot, on, frame); }
            write(&format!("{short}-{kind}"), &mut s, &mut a);
        }
        // Under a loop, over IK that's only partly on, with odd easings on the lock's keys.
        let (mut s, mut a, foot, body, _) = walk(which);
        a.show_clip(0);
        (a.looping, a.smooth_loop) = (true, true);
        a.set_key(body, 60, a.key_at(body, 0).unwrap().pose);
        let target = ik(&mut s, &mut a, foot, false, 0.0);
        for key in a.tracks.get_mut(&target).unwrap().keys.iter_mut() { key.value = 0.6; }
        for (on, frame) in [(true, 48), (false, 60), (true, 0), (false, 6), (true, 15), (false, 25)] { toggle(&mut s, &mut a, foot, on, frame); }
        let lock = modifiers::lock_target(&s, foot).unwrap();
        for (i, key) in a.tracks.get_mut(&lock).unwrap().keys.iter_mut().enumerate() {
            key.easing = Easing { style: [EaseStyle::Linear, EaseStyle::Bezier, EaseStyle::Cubic][i % 3], ..key.easing };
        }
        write(&format!("{short}-loop"), &mut s, &mut a);
        // Two animations of one rig, each with modifiers of its own.
        let (mut s, mut a, foot, _, hand) = walk(which);
        a.show_clip(0);
        a.set_separate(&mut s, true);
        for (on, frame) in [(true, 8), (false, 30)] { toggle(&mut s, &mut a, foot, on, frame); }
        let second = a.duplicate_clip(&s, a.active_clip(0).unwrap());
        a.switch_clip(&mut s, second);
        a.show_clip(second);
        for (on, frame) in [(true, 20), (false, 44)] { toggle(&mut s, &mut a, hand, on, frame); }
        let first = a.clips_of(0)[0];
        a.switch_clip(&mut s, first);
        a.show_clip(first);
        write(&format!("{short}-two"), &mut s, &mut a);
    }
    let _ = Track::default();
}
