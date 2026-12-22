//! Shake: smooth, the same every time, round with a loop, and never in anybody's keys unless
//! it's baked there.

use std::path::Path;

use glam::{Quat, Vec3};
use kaye::animation::Animation;
use kaye::export;
use kaye::import::import_file;
use kaye::math::Xf;
use kaye::modifiers::{self, ModifierKind, Shake};
use kaye::posing;
use kaye::project::{self, View};
use kaye::scene::{BoneId, Scene};

fn rig(file: &str) -> Scene {
    import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(file)).unwrap().scene
}

fn bone(s: &Scene, name: &str) -> BoneId {
    s.bones.iter().position(|b| b.name == name && !b.removed).unwrap()
}

fn shake_of(s: &mut Scene, bone: BoneId) -> &mut Shake {
    s.modifiers.iter_mut().find_map(|m| if let ModifierKind::Shake(shake) = &mut m.kind { (m.bone == bone).then_some(shake) } else { None }).unwrap()
}

fn plain(s: &Scene, frames: i32) -> Animation {
    let mut a = Animation { start: 0, end: frames, ..Animation::default() };
    a.ensure_clips(s);
    a
}

/// Every bone's frame, on every frame.
fn play(s: &Scene, a: &Animation) -> Vec<Vec<Xf>> {
    let mut world = s.clone();
    let frame = |f: i32| {
        a.apply(&mut world, f as f32);
        world.bones.iter().map(|b| b.frame).collect()
    };
    (a.start..=a.end).map(frame).collect()
}

fn apart(a: &Xf, b: &Xf) -> f32 {
    a.pos.distance(b.pos) + a.rot.angle_between(b.rot)
}

#[test]
fn an_arm_shakes_in_its_socket() {
    let mut s = rig("R15Rig.rbxm");
    let arm = bone(&s, "RightShoulder");
    let still = s.bones[arm].frame;
    modifiers::add_shake(&mut s, arm);
    let mut a = plain(&s, 120);
    a.looping = false;
    let frames = play(&s, &a);
    let turns: Vec<f32> = frames.iter().map(|f| f[arm].rot.angle_between(still.rot).to_degrees()).collect();
    assert!(frames.iter().all(|f| f[arm].pos.distance(still.pos) < 1e-6), "it only turns");
    let most = turns.iter().fold(0.0f32, |a, b| a.max(*b));
    assert!((4.0..=12.0).contains(&most), "5 degrees about each axis: {most}");
    // It's never still for long, and never jumps.
    assert!(turns.windows(15).all(|w| w.iter().fold(0.0f32, |a, b| a.max(*b)) > 0.5));
    let steps: Vec<f32> = frames.windows(2).map(|w| w[0][arm].rot.angle_between(w[1][arm].rot).to_degrees()).collect();
    assert!(steps.iter().all(|step| *step < 3.5), "{steps:?}");
    // Nothing that doesn't hang from it moves.
    let leg = bone(&s, "LeftHip");
    assert!(frames.iter().all(|f| f[leg] == frames[0][leg]));
}

#[test]
fn a_frame_shakes_the_same_however_its_reached() {
    let mut s = rig("R6Rig.rbxm");
    let (arm, leg) = (bone(&s, "Right Shoulder"), bone(&s, "Left Hip"));
    modifiers::add_shake(&mut s, arm);
    modifiers::add_shake(&mut s, leg);
    let a = plain(&s, 60);
    let forward = play(&s, &a);
    for f in (0..=60).rev().step_by(7) {
        a.apply(&mut s, f as f32);
        assert_eq!(s.bones[arm].frame, forward[f as usize][arm]);
    }
    // The two don't shake as one, until they have the same seed.
    let turn = |frames: &[Vec<Xf>], b: BoneId| frames.iter().map(|f| (frames[0][b].rot.inverse() * f[b].rot).to_scaled_axis()).fold(Vec3::ZERO, |a, b| a + b.abs());
    assert!(turn(&forward, arm).distance(turn(&forward, leg)) > 0.05);
    let seed = shake_of(&mut s, arm).seed;
    shake_of(&mut s, leg).seed = seed;
    a.apply(&mut s, 23.0);
    let jolt = |b: BoneId| s.bones[b].solved.rot;
    assert!(jolt(arm).angle_between(jolt(leg)) < 1e-4);
}

#[test]
fn a_loop_ends_where_it_began() {
    let mut s = rig("R6Rig.rbxm");
    let arm = bone(&s, "Right Shoulder");
    modifiers::add_shake(&mut s, arm);
    (shake_of(&mut s, arm).movement, shake_of(&mut s, arm).roughness) = (0.4, 0.8);
    for (length, speed) in [(17, 4.0), (48, 9.0), (3, 0.5), (240, 1.0)] {
        shake_of(&mut s, arm).speed = speed;
        let mut a = plain(&s, length);
        a.looping = true;
        let at = |frame: f32| {
            let mut world = s.clone();
            a.apply(&mut world, frame);
            world.bones[arm].frame
        };
        let length = length as f32;
        assert!(apart(&at(0.0), &at(length)) < 1e-3, "{length} frames");
        // Going the same way as well, so there's no corner there.
        let step = length * 1e-4;
        let (out, back) = ((at(length).pos - at(length - step).pos) / step, (at(step).pos - at(0.0).pos) / step);
        assert!(out.distance(back) < 0.05 * (1.0 + out.length()), "{length} frames: {out} then {back}");
        let moved = (0..length as i32).map(|f| at(f as f32).pos).fold(0.0f32, |most, p| most.max(p.distance(at(0.0).pos)));
        assert!(moved > 0.05, "it still shakes");
    }
}

#[test]
fn a_camera_shakes_as_strongly_as_its_own_influence_says() {
    let mut s = rig("R6Rig.rbxm");
    let camera = s.add_camera(Xf::new(Quat::from_rotation_y(0.5), Vec3::new(3.0, 5.0, 9.0)), 55.0);
    let control = modifiers::add_shake(&mut s, camera);
    let mut a = plain(&s, 60);
    a.ensure_clips(&s);
    // Fades out over the first second.
    a.set_key_full(control, 0, Xf::IDENTITY, 1.0);
    a.set_key_full(control, 30, Xf::IDENTITY, 0.0);
    let still = s.bones[camera].base * s.bones[camera].pose;
    let frames = play(&s, &a);
    let away: Vec<f32> = frames.iter().map(|f| apart(&f[camera], &still)).collect();
    assert!(away[..10].iter().fold(0.0f32, |a, b| a.max(*b)) > 0.05, "{away:?}");
    assert!(away[30..].iter().all(|d| *d < 1e-5), "{away:?}");
    a.apply(&mut s, 5.0);
    assert_eq!(s.bones[camera].value, 55.0, "its field of view is its own");
    // Hiding the effect puts it right back.
    s.modifiers.last_mut().unwrap().enabled = false;
    s.evaluate();
    assert!(apart(&s.bones[camera].frame, &still) < 1e-6);
}

#[test]
fn feet_stay_planted_under_a_shaking_body() {
    let mut s = rig("R15Rig.rbxm");
    let (foot, thigh, root) = (bone(&s, "RightAnkle"), bone(&s, "RightHip"), bone(&s, "Root"));
    let target = modifiers::add_ik(&mut s, foot);
    // Down a little, since a straight leg has nothing to spare when the body goes up.
    s.set_bone_pose(root, Xf::new(Quat::IDENTITY, Vec3::new(0.0, -0.4, 0.0)));
    let planted = s.bones[foot].frame;
    modifiers::add_shake(&mut s, root);
    (shake_of(&mut s, root).movement, shake_of(&mut s, root).turn) = (0.1, 3.0);
    let a = plain(&s, 60);
    let frames = play(&s, &a);
    assert!(frames.iter().any(|f| apart(&f[root], &frames[0][root]) > 0.05), "the body shakes");
    assert!(frames.iter().all(|f| f[foot].pos.distance(planted.pos) < 0.02));
    // A shake on the target takes the foot along.
    modifiers::remove(&mut s, 1);
    modifiers::add_shake(&mut s, target);
    let frames = play(&s, &a);
    assert!(frames.iter().any(|f| f[foot].pos.distance(planted.pos) > 0.05));
    assert!(frames.iter().all(|f| f[foot].pos.distance(f[target].pos) < 0.03), "and the foot stays on it");
    // One on a bone the IK moves goes on top of what it says.
    modifiers::remove(&mut s, 1);
    let before = play(&s, &a);
    modifiers::add_shake(&mut s, thigh);
    let frames = play(&s, &a);
    let turned = |f: usize| before[f][thigh].rot.angle_between(frames[f][thigh].rot).to_degrees();
    assert!((0..=60).map(turned).fold(0.0f32, f32::max) > 3.0);
}

#[test]
fn posing_by_hand_leaves_the_shake_out() {
    let mut s = rig("R15Rig.rbxm");
    let arm = bone(&s, "LeftShoulder");
    modifiers::add_shake(&mut s, arm);
    shake_of(&mut s, arm).movement = 0.3;
    let a = plain(&s, 60);
    a.apply(&mut s, 13.0);
    let shown = s.bones[arm].frame;
    s.set_bone_frame(arm, shown);
    assert!(s.bones[arm].pose.approx_eq(Xf::IDENTITY), "{:?}", s.bones[arm].pose);
    let wanted = Xf::new(Quat::from_rotation_x(0.7) * shown.rot, shown.pos + Vec3::X);
    s.set_bone_frame(arm, wanted);
    assert!(apart(&s.bones[arm].frame, &wanted) < 1e-4, "it goes where it's put");
}

#[test]
fn putting_ik_on_a_shaking_leg_doesnt_move_it() {
    let mut s = rig("R15Rig.rbxm");
    let foot = bone(&s, "LeftAnkle");
    let knee = bone(&s, "LeftKnee");
    s.set_bone_pose(knee, Xf::new(Quat::from_rotation_x(-0.6), Vec3::ZERO));
    let root = bone(&s, "Root");
    modifiers::add_shake(&mut s, root);
    let a = plain(&s, 60);
    a.apply(&mut s, 21.0);
    s.steady = true;
    s.evaluate();
    let before: Vec<Xf> = s.bones.iter().map(|b| b.frame).collect();
    s.steady = false;
    s.evaluate();
    modifiers::add_ik(&mut s, foot);
    let same = |s: &mut Scene, what: &str| {
        s.steady = true;
        s.evaluate();
        for (i, was) in before.iter().enumerate() {
            assert!(apart(&s.bones[i].frame, was) < 5e-3, "{what}: {} by {}", s.bones[i].name, apart(&s.bones[i].frame, was));
        }
        s.steady = false;
        s.evaluate();
    };
    same(&mut s, "adding it");
    modifiers::switch_ik(&mut s, 1, false);
    same(&mut s, "to FK");
    modifiers::switch_ik(&mut s, 1, true);
    same(&mut s, "and back");
}

#[test]
fn baking_plays_the_same_with_no_shake_left() {
    let mut s = rig("R15Rig.rbxm");
    let (foot, thigh, arm) = (bone(&s, "RightAnkle"), bone(&s, "RightHip"), bone(&s, "LeftShoulder"));
    let target = modifiers::add_ik(&mut s, foot);
    let camera = s.add_camera(Xf::new(Quat::IDENTITY, Vec3::new(0.0, 4.0, 12.0)), 70.0);
    for b in [target, thigh, arm, camera] {
        modifiers::add_shake(&mut s, b);
        (shake_of(&mut s, b).movement, shake_of(&mut s, b).roughness) = (0.1, 0.6);
    }
    let mut a = plain(&s, 40);
    a.set_key(arm, 0, Xf::IDENTITY);
    a.set_key(arm, 40, Xf::new(Quat::from_rotation_x(1.0), Vec3::ZERO));
    let before = play(&s, &a);
    let joints = [foot, thigh, bone(&s, "RightKnee"), arm, camera];
    let same = |s: &Scene, a: &Animation, what: &str| {
        for (f, (was, now)) in before.iter().zip(play(s, a)).enumerate() {
            for b in joints {
                assert!(apart(&was[b], &now[b]) < 2e-3, "{what}, frame {f}: {} by {}", s.bones[b].name, apart(&was[b], &now[b]));
            }
        }
    };
    let index = |s: &Scene, b: BoneId| s.modifiers.iter().position(|m| m.bone == b && matches!(m.kind, ModifierKind::Shake(_))).unwrap();
    // The arm's and the camera's go into their own keys.
    for b in [arm, camera] {
        let at = index(&s, b);
        posing::bake(&mut s, &mut a, &[at]);
        same(&s, &a, "one alone");
    }
    assert_eq!(s.bones[camera].value, 70.0);
    // The IK goes with the thigh's, and takes its target with the shake on that.
    let at = index(&s, thigh);
    posing::bake(&mut s, &mut a, &[at]);
    same(&s, &a, "under IK");
    assert!(s.modifiers.is_empty(), "{:?}", s.modifiers);
    assert!(s.bones[target].removed && !a.tracks.contains_key(&target));
}

#[test]
fn baking_ik_leaves_a_shake_out_of_the_keys() {
    let mut s = rig("R15Rig.rbxm");
    let (foot, thigh) = (bone(&s, "RightAnkle"), bone(&s, "RightHip"));
    let target = modifiers::add_ik(&mut s, foot);
    modifiers::add_shake(&mut s, thigh);
    let mut a = plain(&s, 30);
    a.set_key(target, 0, Xf::IDENTITY);
    a.set_key(target, 30, Xf::new(Quat::IDENTITY, Vec3::new(0.0, 0.8, -0.5)));
    let before = play(&s, &a);
    posing::bake(&mut s, &mut a, &[0]);
    assert_eq!(s.modifiers.len(), 1);
    for (f, (was, now)) in before.iter().zip(play(&s, &a)).enumerate() {
        for b in [thigh, foot] {
            assert!(apart(&was[b], &now[b]) < 2e-3, "frame {f}");
        }
    }
}

#[test]
fn it_goes_out_in_an_export() {
    let mut s = rig("R6Rig.rbxm");
    let arm = bone(&s, "Right Shoulder");
    modifiers::add_shake(&mut s, arm);
    let camera = s.add_camera(Xf::IDENTITY, 70.0);
    modifiers::add_shake(&mut s, camera);
    let a = plain(&s, 20);
    let poses = |dom: &rbx_dom_weak::WeakDom, name: &str| -> usize {
        let all: Vec<String> = dom.descendants().filter(|i| i.class == "Pose" && i.name == name).map(|i| format!("{:?}", i.properties)).collect();
        let distinct: std::collections::HashSet<&String> = all.iter().collect();
        distinct.len()
    };
    let arms = export::keyframe_sequence(&s, &a, s.bones[arm].rig).unwrap();
    assert!(poses(&arms, "Right Arm") > 15);
    let view = export::keyframe_sequence(&s, &a, s.bones[camera].rig).unwrap();
    assert!(view.descendants().filter(|i| i.class == "Pose").count() > 15);
}

#[test]
fn what_goes_takes_its_shake_along() {
    let mut s = rig("R15Rig.rbxm");
    let foot = bone(&s, "RightAnkle");
    let target = modifiers::add_ik(&mut s, foot);
    let ModifierKind::Ik(ik) = s.modifiers[0].kind else { panic!() };
    let on_target = modifiers::add_shake(&mut s, target);
    let on_top = modifiers::add_shake(&mut s, ik.top.unwrap());
    assert_eq!(modifiers::owner_of(&s, on_target), foot, "a shake's control stands for the limb");
    // Taking the top control off takes the shake on it.
    let gone = modifiers::remove_top(&mut s, 0);
    assert!(gone.contains(&ik.top.unwrap()) && gone.contains(&on_top));
    assert_eq!(s.modifiers.len(), 2);
    let gone = modifiers::remove(&mut s, 0);
    assert!(gone.contains(&target) && gone.contains(&on_target) && s.modifiers.is_empty());
    // Deleting its row in the timeline is taking the shake off, and a camera takes its own.
    let shaking = modifiers::add_shake(&mut s, foot);
    modifiers::delete_bones(&mut s, &[shaking]);
    assert!(s.modifiers.is_empty() && !s.bones[foot].removed);
    let camera = s.add_camera(Xf::IDENTITY, 70.0);
    let control = modifiers::add_shake(&mut s, camera);
    let rig = s.bones[camera].rig;
    let gone = modifiers::delete_bones(&mut s, &[camera]);
    assert!(gone.contains(&control) && s.modifiers.is_empty() && s.rigs[rig].removed);
}

#[test]
fn a_project_keeps_it_and_an_older_kaye_wont_open_it() {
    let folder = std::env::temp_dir().join(format!("kaye-shake-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("shaking.kaye");
    let view = View { frame: 0.0, target: Vec3::ZERO, yaw: 0.0, pitch: 0.0, roll: 0.0, dist: 10.0, ortho: false, floor_y: 0.0, camera: None, preview: false, through: false, motion_paths: Vec::new(), references: Vec::new() };
    let version = || serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap()["kaye_project"].as_u64().unwrap();
    let mut s = rig("R6Rig.rbxm");
    let a = plain(&s, 30);
    project::save(&path, &s, &a, &view).unwrap();
    let before = version();
    let arm = bone(&s, "Right Shoulder");
    modifiers::add_shake(&mut s, arm);
    project::save(&path, &s, &a, &view).unwrap();
    assert_eq!(version(), before + 1);
    let again = project::load(&path).unwrap();
    assert_eq!(again.scene.modifiers, s.modifiers);
    let (one, two) = (play(&s, &a), play(&again.scene, &again.animation));
    assert!(one.iter().flatten().zip(two.iter().flatten()).all(|(a, b)| apart(a, b) < 2e-3));
    std::fs::remove_dir_all(&folder).unwrap();
}
