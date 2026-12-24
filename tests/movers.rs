//! The modifiers that place something by something else, in any rig: Follow, Orbit, Follow Path,
//! Lag, Dolly Zoom, Focus On, the limits, Floor and Wave.

use std::path::Path;

use glam::{Quat, Vec3};
use kaye::animation::{Animation, EaseStyle, Easing};
use kaye::camera_effects::{self, CameraEffect};
use kaye::import::import_file;
use kaye::math::Xf;
use kaye::modifiers::{self, ModifierKind};
use kaye::movers::{self, Does, Mover};
use kaye::project::{self, View};
use kaye::scene::{BoneId, Scene};
use kaye::{dynamics, posing};

fn rig(file: &str) -> Scene {
    import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(file)).unwrap().scene
}

fn bone(s: &Scene, name: &str) -> BoneId {
    s.bones.iter().position(|b| b.name == name && !b.removed).unwrap()
}

fn mover(s: &mut Scene, bone: BoneId, kind: u8) -> &mut Mover {
    s.modifiers.iter_mut().filter(|m| m.bone == bone && m.kind.index() == kind).find_map(|m| if let ModifierKind::Mover(mover) = &mut m.kind { Some(mover) } else { None }).unwrap()
}

fn index(s: &Scene, bone: BoneId, kind: u8) -> usize {
    s.modifiers.iter().position(|m| m.bone == bone && m.kind.index() == kind).unwrap()
}

/// Adds one that goes by `target`.
fn add(s: &mut Scene, bone: BoneId, kind: u8, target: Option<BoneId>) -> BoneId {
    let control = movers::add(s, bone, kind);
    if target.is_some() {
        let at = index(s, bone, kind);
        movers::set_target(s, at, target);
    }
    control
}

fn plain(s: &Scene, frames: i32) -> Animation {
    let mut a = Animation { start: 0, end: frames, looping: false, default_easing: Easing { style: EaseStyle::Linear, ..Easing::default() }, ..Animation::default() };
    a.ensure_clips(s);
    for clip in &mut a.clips {
        clip.looping = false;
    }
    a
}

/// Where a bone is on each frame, with what trails behind worked out.
fn play(s: &Scene, a: &Animation, bone: BoneId) -> Vec<Xf> {
    let mut world = s.clone();
    world.dynamics.set_baked(dynamics::bake(&world, a));
    (a.start..=a.end)
        .map(|f| {
            a.apply(&mut world, f as f32);
            world.bones[bone].frame
        })
        .collect()
}

fn near(a: Vec3, b: Vec3) {
    assert!(a.distance(b) < 2e-3, "{a} should be {b}");
}

/// A rig with a camera ten studs in front of it, facing it.
fn filmed(file: &str) -> (Scene, BoneId) {
    let mut s = rig(file);
    let camera = s.add_camera(Xf::new(Quat::from_rotation_y(std::f32::consts::PI), Vec3::new(0.0, 4.0, -10.0)), 70.0);
    s.evaluate();
    (s, camera)
}

#[test]
fn adding_any_of_them_moves_nothing() {
    for file in ["R15Rig.rbxm", "R6Rig.rbxm"] {
        let (s, camera) = filmed(file);
        let limb = bone(&s, if file == "R6Rig.rbxm" { "Right Shoulder" } else { "RightElbow" });
        let head = bone(&s, "Neck");
        let was: Vec<Xf> = s.bones.iter().map(|b| b.frame).collect();
        for on in [camera, limb] {
            for kind in movers::KINDS.into_iter().filter(|k| movers::fits(*k, s.bones[on].kind)) {
                let mut s = s.clone();
                add(&mut s, on, kind, movers::needs_target(kind).then_some(head));
                // An Orbit faces what it circles, and a Wave starts in the middle.
                if kind == movers::ORBIT {
                    near(s.bones[on].frame.pos, was[on].pos);
                    continue;
                }
                for (id, was) in was.iter().enumerate() {
                    let apart = s.bones[id].frame.pos.distance(was.pos) + s.bones[id].frame.rot.angle_between(was.rot);
                    assert!(apart < 1e-3, "{} moved {} by {apart} in {file}", movers::label(kind), s.bones[id].name);
                }
            }
        }
    }
}

#[test]
fn a_camera_follows_a_head_through_the_body_s_own_moves() {
    let (mut s, camera) = filmed("R15Rig.rbxm");
    let (head, waist) = (bone(&s, "Neck"), bone(&s, "Waist"));
    add(&mut s, camera, movers::FOLLOW, Some(head));
    let kept = s.bones[head].frame.inverse() * s.bones[camera].frame;
    s.set_bone_pose(waist, Xf::new(Quat::from_rotation_z(0.6), Vec3::ZERO));
    let now = s.bones[head].frame.inverse() * s.bones[camera].frame;
    assert!(now.approx_eq(kept), "{now:?} {kept:?}");
    // Its own keys still move it, from there.
    let before = s.bones[camera].frame;
    let pose = s.bones[camera].pose;
    s.set_bone_pose(camera, Xf::new(pose.rot, pose.pos + Vec3::X));
    assert!((s.bones[camera].frame.pos.distance(before.pos) - 1.0).abs() < 1e-3);
    // And something put somewhere by hand lands there.
    let goal = Xf::new(Quat::from_rotation_y(0.3), Vec3::new(3.0, 6.0, 9.0));
    let pose = s.pose_at(camera, goal);
    s.set_bone_pose(camera, pose);
    near(s.bones[camera].frame.pos, goal.pos);
}

#[test]
fn following_only_position_or_rotation() {
    let (mut s, camera) = filmed("R15Rig.rbxm");
    let (head, waist) = (bone(&s, "Neck"), bone(&s, "Waist"));
    add(&mut s, camera, movers::FOLLOW, Some(head));
    for position in [true, false] {
        let mut s = s.clone();
        if let Does::Follow { position: p, rotation: r, .. } = &mut mover(&mut s, camera, movers::FOLLOW).does {
            (*p, *r) = (position, !position);
        }
        let at = index(&s, camera, movers::FOLLOW);
        movers::set_target(&mut s, at, Some(head));
        let (was, head_was) = (s.bones[camera].frame, s.bones[head].frame);
        s.set_bone_pose(waist, Xf::new(Quat::from_rotation_z(0.6), Vec3::ZERO));
        let (now, head_now) = (s.bones[camera].frame, s.bones[head].frame);
        if position {
            near(now.pos - was.pos, head_now.pos - head_was.pos);
            assert!(now.rot.angle_between(was.rot) < 1e-3, "it keeps facing the way it was");
        } else {
            near(now.pos, was.pos);
            assert!((now.rot.angle_between(was.rot) - head_now.rot.angle_between(head_was.rot)).abs() < 1e-2, "it turns as far as the head does");
            let goal = Xf::new(Quat::from_rotation_y(0.3), Vec3::new(3.0, 6.0, 9.0));
            let pose = s.pose_at(camera, goal);
            s.set_bone_pose(camera, pose);
            near(s.bones[camera].frame.pos, goal.pos);
        }
    }
}

#[test]
fn a_follow_waits_for_ik() {
    // The hand goes where its IK target does, which is only known once that's solved.
    let (mut s, camera) = filmed("R15Rig.rbxm");
    let hand = bone(&s, "RightWrist");
    add(&mut s, camera, movers::FOLLOW, Some(hand));
    let kept = s.bones[hand].frame.inverse() * s.bones[camera].frame;
    let target = modifiers::add_ik(&mut s, hand);
    let pose = s.bones[target].pose;
    s.set_bone_pose(target, Xf::new(pose.rot, pose.pos + Vec3::new(0.2, 0.8, -0.6)));
    let now = s.bones[hand].frame.inverse() * s.bones[camera].frame;
    assert!(now.pos.distance(kept.pos) < 1e-2, "{} from {}", now.pos, kept.pos);
}

#[test]
fn a_look_at_on_a_camera_stays_upright_and_follows_another_rig() {
    let (mut s, camera) = filmed("R15Rig.rbxm");
    let (head, waist) = (bone(&s, "Neck"), bone(&s, "Waist"));
    let target = modifiers::add_look_at(&mut s, camera);
    let onto = s.pose_at(target, Xf::new(Quat::IDENTITY, s.bones[head].head()));
    s.set_bone_pose(target, onto);
    modifiers::set_follow(&mut s, target, Some(head));
    s.set_bone_pose(waist, Xf::new(Quat::from_rotation_z(0.7), Vec3::ZERO));
    let frame = s.bones[camera].frame;
    let toward = (s.bones[head].head() - frame.pos).normalize();
    assert!((frame.rot * Vec3::NEG_Z).dot(toward) > 0.9999, "it faces the head");
    assert!((frame.rot * Vec3::X).y.abs() < 1e-3, "it doesn't lean over");
}

#[test]
fn an_orbit_goes_round_and_a_loop_ends_where_it_began() {
    let (mut s, camera) = filmed("R15Rig.rbxm");
    let head = bone(&s, "Neck");
    add(&mut s, camera, movers::ORBIT, Some(head));
    let a = plain(&s, 60);
    let around = s.bones[head].head();
    let frames = play(&s, &a, camera);
    let far = frames[0].pos.distance(around);
    for f in &frames {
        assert!((f.pos.distance(around) - far).abs() < 1e-2, "it stays as far away");
        assert!((f.rot * Vec3::NEG_Z).dot((around - f.pos).normalize()) > 0.9999, "it faces the head");
    }
    assert!(frames[0].pos.distance(frames[30].pos) > 1.0, "it goes round");
    let mut a = a;
    a.looping = true;
    a.clips.iter_mut().for_each(|c| c.looping = true);
    let frames = play(&s, &a, camera);
    near(frames[0].pos, frames[60].pos);
    assert!(frames[0].pos.distance(frames[30].pos) > far * 0.5, "it goes the whole way round");
}

#[test]
fn a_path_is_gone_along_at_an_even_speed() {
    let (mut s, camera) = filmed("R15Rig.rbxm");
    let dial = add(&mut s, camera, movers::PATH, None);
    let at = index(&s, camera, movers::PATH);
    let spots = [Vec3::new(0.0, 4.0, 0.0), Vec3::new(1.0, 4.0, 0.0), Vec3::new(9.0, 4.0, 4.0), Vec3::new(10.0, 8.0, 12.0), Vec3::new(0.0, 8.0, 12.0)];
    assert!(movers::set_points(&mut s, at, &spots).is_empty());
    let mut a = plain(&s, 100);
    a.set_key(dial, 0, Xf::IDENTITY);
    a.set_key(dial, 100, Xf::new(Quat::IDENTITY, Vec3::X));
    let frames = play(&s, &a, camera);
    near(frames[0].pos, spots[0]);
    near(frames[100].pos, spots[4]);
    let steps: Vec<f32> = frames.windows(2).map(|w| w[0].pos.distance(w[1].pos)).collect();
    let (least, most) = steps.iter().fold((f32::MAX, 0.0f32), |(l, m), s| (l.min(*s), m.max(*s)));
    // Straight steps across a bend come out a little short.
    assert!(most / least < 1.15, "{least} to {most}");
    for spot in spots {
        assert!(frames.iter().any(|f| f.pos.distance(spot) < most), "it goes through {spot}");
    }
    assert_eq!(movers::set_points(&mut s, at, &spots[..3]).len(), 2);
    assert_eq!(mover(&mut s, camera, movers::PATH).points().count(), 3);
}

#[test]
fn deleting_path_points_keeps_a_path_until_there_are_too_few() {
    let (mut s, camera) = filmed("R15Rig.rbxm");
    add(&mut s, camera, movers::PATH, None);
    for left in [3, 2] {
        let point = mover(&mut s, camera, movers::PATH).points().next().unwrap();
        modifiers::delete_bones(&mut s, &[point]);
        assert_eq!(mover(&mut s, camera, movers::PATH).points().count(), left);
        assert!(s.bones[point].removed);
    }
    let point = mover(&mut s, camera, movers::PATH).points().next().unwrap();
    modifiers::delete_bones(&mut s, &[point]);
    assert!(s.modifiers.is_empty(), "one point isn't a path");
    assert!(s.bones.iter().filter(|b| b.kind.is_control()).all(|b| b.removed), "nothing of it is left");
}

#[test]
fn lag_trails_a_steady_move_by_as_long_as_it_says() {
    let (mut s, camera) = filmed("R15Rig.rbxm");
    let mut a = plain(&s, 120);
    let pose = s.bones[camera].pose;
    a.set_key_full(camera, 0, pose, 70.0);
    a.set_key_full(camera, 120, Xf::new(pose.rot, pose.pos + Vec3::X * 12.0), 70.0);
    let ahead = play(&s, &a, camera);
    add(&mut s, camera, movers::LAG, None);
    let behind = play(&s, &a, camera);
    near(behind[0].pos, ahead[0].pos);
    let speed = ahead[1].pos.distance(ahead[0].pos) * a.fps;
    let gap = ahead[119].pos.distance(behind[119].pos) / speed;
    assert!((0.17..=0.21).contains(&gap), "0.2 seconds behind: {gap}");
}

#[test]
fn a_lagging_follow_loops_without_a_jump() {
    let (mut s, camera) = filmed("R15Rig.rbxm");
    let (head, waist) = (bone(&s, "Neck"), bone(&s, "Waist"));
    add(&mut s, camera, movers::FOLLOW, Some(head));
    if let Does::Follow { lag, .. } = &mut mover(&mut s, camera, movers::FOLLOW).does {
        *lag = 0.3;
    }
    let mut a = plain(&s, 60);
    a.looping = true;
    a.clips.iter_mut().for_each(|c| c.looping = true);
    a.set_key(waist, 0, Xf::IDENTITY);
    a.set_key(waist, 30, Xf::new(Quat::from_rotation_z(0.8), Vec3::ZERO));
    a.set_key(waist, 60, Xf::IDENTITY);
    let frames = play(&s, &a, camera);
    let (first, last) = (frames[0], frames[60]);
    assert!(first.pos.distance(last.pos) < 0.03, "{} and {}", first.pos, last.pos);
    assert!(frames[0].pos.distance(frames[30].pos) > 0.3, "it does follow");
}

#[test]
fn limits_hold_a_camera_in() {
    let (mut s, camera) = filmed("R15Rig.rbxm");
    let head = bone(&s, "Neck");
    add(&mut s, camera, movers::LIMIT_DISTANCE, Some(head));
    if let Does::LimitDistance { min, max } = &mut mover(&mut s, camera, movers::LIMIT_DISTANCE).does {
        (*min, *max) = (5.0, 8.0);
    }
    for z in [-1.0f32, 0.0, 30.0] {
        let pose = s.pose_at(camera, Xf::new(Quat::IDENTITY, Vec3::new(0.0, 4.0, z)));
        s.set_bone_pose(camera, pose);
        let far = s.bones[camera].head().distance(s.bones[head].head());
        assert!((4.99..=8.01).contains(&far), "{far}");
    }
    let (mut s, camera) = filmed("R15Rig.rbxm");
    add(&mut s, camera, movers::LIMIT_POSITION, None);
    let at = s.bones[camera].solved.pos;
    if let Does::LimitPosition { axes, .. } = &mut mover(&mut s, camera, movers::LIMIT_POSITION).does {
        axes[0] = true;
    }
    s.set_bone_pose(camera, Xf::new(Quat::IDENTITY, at + Vec3::splat(5.0)));
    near(s.bones[camera].solved.pos, at + Vec3::new(1.0, 5.0, 5.0));
}

#[test]
fn a_floor_keeps_feet_out_of_the_ground() {
    let mut s = rig("R15Rig.rbxm");
    let foot = bone(&s, "RightAnkle");
    let target = modifiers::add_ik(&mut s, foot);
    add(&mut s, target, movers::FLOOR, None);
    let pose = s.bones[target].pose;
    let was = s.bones[foot].head();
    s.set_bone_pose(target, Xf::new(pose.rot, pose.pos - Vec3::Y * 1.5));
    let lowest = s.rigs[0]
        .parts
        .iter()
        .filter(|p| s.part_owner(**p) == Some(foot))
        .map(|p| {
            let part = &s.parts[*p];
            (0..8).map(|c| part.world.point(Vec3::from_array(std::array::from_fn(|i| if c >> i & 1 == 1 { 0.5 } else { -0.5 })) * part.size).y).fold(f32::MAX, f32::min)
        })
        .fold(f32::MAX, f32::min);
    assert!((lowest - s.dynamics.floor).abs() < 0.03, "the sole is at {lowest}, on the floor at {}", s.dynamics.floor);
    assert!(s.bones[foot].head().distance(was) < 0.3, "it only stopped going down");
}

#[test]
fn a_wave_goes_on_top_and_can_be_posed_through() {
    let (mut s, camera) = filmed("R15Rig.rbxm");
    add(&mut s, camera, movers::WAVE, None);
    let a = plain(&s, 120);
    let frames = play(&s, &a, camera);
    let most = frames.iter().map(|f| (f.pos.y - 4.0).abs()).fold(0.0, f32::max);
    assert!((0.24..=0.26).contains(&most), "a quarter stud each way: {most}");
    // Halfway up a wave, a pose put somewhere still shows there.
    a.apply(&mut s, 30.0);
    let goal = Xf::new(Quat::IDENTITY, Vec3::new(1.0, 5.0, 2.0));
    let pose = s.pose_at(camera, goal);
    s.set_bone_pose(camera, pose);
    near(s.bones[camera].frame.pos, goal.pos);
}

#[test]
fn a_dolly_zoom_keeps_its_subject_the_same_size() {
    let (mut s, camera) = filmed("R15Rig.rbxm");
    let head = bone(&s, "Neck");
    add(&mut s, camera, movers::DOLLY_ZOOM, Some(head));
    assert!((movers::fov(&s, camera) - 70.0).abs() < 0.01, "it starts from the view there was");
    let size = |s: &Scene| s.bones[camera].head().distance(s.bones[head].head()) * (movers::fov(s, camera).to_radians() * 0.5).tan();
    let was = size(&s);
    for z in [-6.0, -14.0, -20.0] {
        let pose = s.pose_at(camera, Xf::new(s.bones[camera].frame.rot, Vec3::new(0.0, 4.0, z)));
        s.set_bone_pose(camera, pose);
        assert!((size(&s) - was).abs() < 0.01, "at {z}");
    }
    let shape = bone(&s, "Waist");
    assert!(!movers::fits(movers::DOLLY_ZOOM, s.bones[shape].kind));
}

#[test]
fn focus_stays_on_something_and_brings_the_effect() {
    let (mut s, camera) = filmed("R15Rig.rbxm");
    let head = bone(&s, "Neck");
    add(&mut s, camera, movers::FOCUS_ON, Some(head));
    let effect = camera_effects::find(&s, camera, CameraEffect::DepthOfField).expect("it needs one");
    let far = |s: &Scene| s.bones[camera].head().distance(s.bones[head].head());
    assert!((camera_effects::shown(&s, effect, CameraEffect::DepthOfField)[0] - far(&s)).abs() < 1e-3);
    let mut a = plain(&s, 20);
    let pose = s.bones[camera].pose;
    a.set_key_full(camera, 0, pose, 70.0);
    a.set_key_full(camera, 20, Xf::new(pose.rot, pose.pos * 2.0), 70.0);
    let at = index(&s, camera, movers::FOCUS_ON);
    posing::bake(&mut s, &mut a, &[at]);
    assert!(s.modifiers.is_empty());
    for f in [0.0, 7.0, 20.0] {
        a.apply(&mut s, f);
        let sharp = camera_effects::shown(&s, effect, CameraEffect::DepthOfField)[0];
        assert!((sharp - far(&s)).abs() < 1e-2, "baked, it's still sharp there on {f}: {sharp}");
    }
}

#[test]
fn baking_shows_just_what_they_did() {
    for kind in movers::KINDS.into_iter().filter(|k| *k != movers::FOCUS_ON) {
        let (mut s, camera) = filmed("R15Rig.rbxm");
        let (head, waist) = (bone(&s, "Neck"), bone(&s, "Waist"));
        let dial = add(&mut s, camera, kind, movers::needs_target(kind).then_some(head));
        let mut a = plain(&s, 24);
        a.set_key(waist, 0, Xf::IDENTITY);
        a.set_key(waist, 24, Xf::new(Quat::from_rotation_z(0.8), Vec3::ZERO));
        let pose = s.bones[camera].pose;
        a.set_key_full(camera, 0, pose, 70.0);
        a.set_key_full(camera, 24, Xf::new(pose.rot, pose.pos + Vec3::new(2.0, -5.0, 1.0)), 60.0);
        if kind == movers::PATH {
            a.set_key(dial, 0, Xf::IDENTITY);
            a.set_key(dial, 24, Xf::new(Quat::IDENTITY, Vec3::X));
        }
        let see = |s: &Scene, a: &Animation| -> Vec<(Xf, f32)> {
            let mut world = s.clone();
            world.dynamics.set_baked(dynamics::bake(&world, a));
            (0..=24)
                .map(|f| {
                    a.apply(&mut world, f as f32);
                    (world.bones[camera].frame, movers::fov(&world, camera))
                })
                .collect()
        };
        let was = see(&s, &a);
        s.dynamics.set_baked(dynamics::bake(&s, &a));
        let at = index(&s, camera, kind);
        posing::bake(&mut s, &mut a, &[at]);
        assert!(s.modifiers.is_empty(), "{}", movers::label(kind));
        for (f, (now, was)) in see(&s, &a).iter().zip(&was).enumerate() {
            let apart = now.0.pos.distance(was.0.pos) + now.0.rot.angle_between(was.0.rot);
            assert!(apart < 5e-3 && (now.1 - was.1).abs() < 0.05, "{} on frame {f}: {apart}, {} for {}", movers::label(kind), now.1, was.1);
        }
    }
}

#[test]
fn nothing_can_go_by_what_goes_by_it() {
    let (mut s, camera) = filmed("R15Rig.rbxm");
    let (head, waist, hips) = (bone(&s, "Neck"), bone(&s, "Waist"), bone(&s, "Root"));
    add(&mut s, camera, movers::FOLLOW, Some(head));
    assert!(movers::leads_back(&s, camera, waist), "the camera goes where the waist does");
    let choices = movers::targets_for(&s, waist);
    assert!(!choices.contains(&camera) && !choices.contains(&head) && choices.contains(&hips));
}

#[test]
fn another_animation_keeps_what_was_only_set() {
    let (mut s, camera) = filmed("R15Rig.rbxm");
    let blur = camera_effects::add(&mut s, camera, CameraEffect::Blur);
    let dial = add(&mut s, camera, movers::PATH, None);
    let point = mover(&mut s, camera, movers::PATH).points().last().unwrap();
    let a = plain(&s, 10);
    let was = [blur, dial, point].map(|b| s.bones[b].pose);
    s.bones[dial].value = 0.5;
    let rig = s.bones[camera].rig;
    a.rest_unkeyed(&mut s, rig);
    assert_eq!([blur, dial, point].map(|b| s.bones[b].pose), was);
    assert_eq!(s.bones[dial].value, 0.5);
}

#[test]
fn they_save_and_an_older_kaye_is_told() {
    let dir = std::env::temp_dir().join("kaye-test-movers");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("movers.kaye");
    let (mut s, camera) = filmed("R15Rig.rbxm");
    let view = View { frame: 0.0, target: Vec3::ZERO, yaw: 0.0, pitch: 0.0, roll: 0.0, dist: 10.0, ortho: false, floor_y: 0.0, camera: None, preview: false, through: false, motion_paths: Vec::new(), references: Vec::new() };
    project::save(&path, &s, &plain(&s, 10), &view).unwrap();
    let version = |path: &Path| serde_json::from_slice::<serde_json::Value>(&std::fs::read(path).unwrap()).unwrap()["kaye_project"].as_u64().unwrap();
    assert_eq!(version(&path), 2);
    let head = bone(&s, "Neck");
    for kind in movers::KINDS {
        add(&mut s, camera, kind, movers::needs_target(kind).then_some(head));
    }
    for effect in CameraEffect::ALL {
        camera_effects::add(&mut s, camera, effect);
    }
    project::save(&path, &s, &plain(&s, 10), &view).unwrap();
    assert_eq!(version(&path), 4);
    let mut again = project::load(&path).unwrap().scene;
    again.evaluate();
    s.evaluate();
    assert_eq!(again.modifiers, s.modifiers);
    assert_eq!(camera_effects::look(&again, camera), camera_effects::look(&s, camera));
    std::fs::remove_dir_all(&dir).unwrap();
}
