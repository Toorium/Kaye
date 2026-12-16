//! Copying an animation to another rig: between R15 rigs of different builds, and between
//! R6 and R15, on real exports.

use std::collections::BTreeMap;
use std::path::Path;

use glam::{Quat, Vec3};
use kaye::animation::{ALL_CHANNELS, Animation, EaseStyle, Easing, Handles, Key, Marker, Priority, Track};
use kaye::export;
use kaye::import::import_file;
use kaye::math::Xf;
use kaye::modifiers;
use kaye::retarget;
use kaye::scene::{BoneId, BoneLink, Drive, PartId, RigId, Scene};

fn sample(name: &str) -> Scene {
    import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(name)).unwrap().scene
}

/// Two rigs in one scene, with the first in focus.
fn pair(first: Scene, second: Scene) -> (Scene, Animation) {
    let mut scene = first;
    scene.append(second);
    scene.evaluate();
    let mut animation = Animation { start: 0, end: 40, ..Animation::default() };
    animation.ensure_clips(&scene);
    animation.show_clip(0);
    (scene, animation)
}

fn bone(scene: &Scene, rig: RigId, name: &str) -> BoneId {
    *scene.rigs[rig].bones.iter().find(|b| scene.bones[**b].name == name).unwrap_or_else(|| panic!("no joint {name}"))
}

fn part(scene: &Scene, rig: RigId, name: &str) -> PartId {
    *scene.rigs[rig].parts.iter().find(|p| scene.parts[**p].name == name).unwrap_or_else(|| panic!("no part {name}"))
}

/// Where a part is as seen from the one its rig stands on.
fn seen(scene: &Scene, rig: RigId, name: &str) -> Xf {
    let root = *scene.rigs[rig].parts.iter().find(|p| scene.parts[**p].drive == Drive::Root).unwrap();
    scene.parts[root].world.inverse() * scene.parts[part(scene, rig, name)].world
}

/// The middle of a part's bottom face, which is a limb's far end.
fn sole(scene: &Scene, rig: RigId, name: &str) -> Vec3 {
    let half = scene.parts[part(scene, rig, name)].size.y * 0.5;
    seen(scene, rig, name).point(Vec3::new(0.0, -half, 0.0))
}

fn turn(x: f32, y: f32, z: f32) -> Xf {
    Xf::new(Quat::from_rotation_x(x) * Quat::from_rotation_y(y) * Quat::from_rotation_z(z), Vec3::ZERO)
}

fn degrees(a: Quat, b: Quat) -> f32 {
    a.angle_between(b).to_degrees()
}

/// Longer legs and a wider, taller body, with the joints moved to match, as a Rthro rig has.
fn rebuilt(mut scene: Scene, legs: f32, body: f32) -> Scene {
    let grows = |name: &str| if name.contains("Leg") || name.contains("Foot") { legs } else { body };
    let names: Vec<String> = scene.parts.iter().map(|p| p.name.clone()).collect();
    for part in &mut scene.parts {
        part.size *= grows(&part.name.clone());
    }
    for bone in &mut scene.bones {
        if let BoneLink::Joint { part0, part1, c0, c1 } = &mut bone.link {
            c0.pos *= grows(&names[*part0]);
            c1.pos *= grows(&names[*part1]);
        }
    }
    scene.evaluate();
    scene.compute_tails();
    scene
}

fn copy(scene: &mut Scene, animation: &mut Animation) -> usize {
    let clip = animation.active_clip(0).unwrap();
    let unmatched = retarget::copy_to(scene, animation, clip, 1).expect("the rigs have joints in common");
    let added = animation.active_clip(1).unwrap();
    animation.show_clip(added);
    unmatched
}

fn at_frame(scene: &mut Scene, animation: &Animation, frame: f32) {
    animation.apply(scene, frame);
}

#[test]
fn the_same_kind_of_rig_takes_the_keys_as_they_are() {
    let (mut scene, mut animation) = pair(sample("R15Rig.rbxm"), sample("R15Rig.rbxm"));
    let (arm, root) = (bone(&scene, 0, "LeftShoulder"), bone(&scene, 0, "Root"));
    animation.set_key(arm, 0, turn(0.2, 0.0, 0.0));
    animation.set_key(arm, 20, turn(1.2, 0.4, 0.0));
    // One channel only, with a handle pulled by hand.
    let track = animation.tracks.entry(root).or_default();
    track.set_key_channels(0, Xf::IDENTITY, 1.0, Easing::default(), 0b010);
    track.set_key_channels(15, Xf::new(Quat::IDENTITY, Vec3::new(0.0, -0.6, 0.0)), 1.0, Easing::default(), 0b010);
    track.keys[1].handles[1] = Some(Handles { left: [-6.0, 0.3], right: [4.0, 0.1], aligned: false });
    animation.looping = false;
    animation.set_priority(Priority::Movement);
    animation.add_marker(12, "Step");
    animation.clips[0].name = "Crouch".to_string();
    let wanted: Vec<Track> = [arm, root].iter().map(|b| animation.tracks[b].clone()).collect();

    assert_eq!(copy(&mut scene, &mut animation), 0);
    for (name, track) in ["LeftShoulder", "Root"].iter().zip(&wanted) {
        assert_eq!(&animation.tracks[&bone(&scene, 1, name)], track, "{name}");
    }
    let copied = &animation.clips[animation.active_clip(1).unwrap()];
    assert_eq!((copied.name.as_str(), copied.start, copied.end, copied.looping, copied.priority), ("Crouch", 0, 40, false, Priority::Movement));
    assert_eq!(copied.markers, vec![Marker { frame: 12, name: "Step".into(), value: String::new() }]);
    assert_eq!(animation.clips_of(1).len(), 1, "the empty animation it started with is gone");
    assert_eq!(animation.clips_of(0).len(), 1, "the first rig's is untouched");
    assert_eq!(animation.tracks.len(), 4);
}

#[test]
fn longer_legs_move_the_body_further() {
    let (mut scene, mut animation) = pair(sample("R15Rig.rbxm"), rebuilt(sample("R15Rig.rbxm"), 1.5, 1.1));
    let (root, knee) = (bone(&scene, 0, "Root"), bone(&scene, 0, "LeftKnee"));
    animation.set_key(root, 0, Xf::IDENTITY);
    animation.set_key(root, 20, Xf::new(Quat::from_rotation_y(0.3), Vec3::new(0.2, -0.8, 0.0)));
    animation.tracks.get_mut(&root).unwrap().keys[1].handles[1] = Some(Handles { left: [-5.0, 0.2], right: [5.0, -0.2], aligned: true });
    animation.set_key(knee, 20, turn(-0.9, 0.0, 0.0));
    let was = animation.tracks[&root].clone();
    copy(&mut scene, &mut animation);

    let key = animation.tracks[&bone(&scene, 1, "Root")].keys[1];
    let legs = 1.5;
    assert!(key.pose.pos.distance(Vec3::new(0.2, -0.8, 0.0) * legs) < 2e-3, "moved {}", key.pose.pos);
    assert_eq!(key.pose.rot, was.keys[1].pose.rot);
    let handle = key.handles[1].unwrap();
    assert_eq!((handle.left[0], handle.right[0]), (-5.0, 5.0), "a handle's time stays");
    assert!((handle.left[1] - 0.2 * legs).abs() < 1e-3 && (handle.right[1] + 0.2 * legs).abs() < 1e-3);
    assert_eq!(animation.tracks[&bone(&scene, 1, "LeftKnee")].keys.len(), 1);
}

#[test]
fn a_joint_with_other_axes_still_turns_the_same_way() {
    let mut other = sample("R15Rig.rbxm");
    // The same arm in the same place, with its joint facing another way.
    let spin = Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-1.1);
    for bone in &mut other.bones {
        if let BoneLink::Joint { c0, c1, .. } = &mut bone.link {
            if bone.name == "LeftShoulder" {
                c0.rot = (c0.rot * spin).normalize();
                c1.rot = (c1.rot * spin).normalize();
            }
        }
    }
    other.evaluate();
    other.compute_tails();
    let (mut scene, mut animation) = pair(sample("R15Rig.rbxm"), other);
    let arm = bone(&scene, 0, "LeftShoulder");
    animation.set_key(arm, 0, turn(0.0, 0.0, -0.2));
    animation.set_key(arm, 18, turn(1.4, 0.5, -0.6));
    animation.set_key(arm, 40, turn(-0.6, 0.0, -0.1));
    copy(&mut scene, &mut animation);
    for frame in 0..=40 {
        at_frame(&mut scene, &animation, frame as f32);
        for name in ["LeftUpperArm", "LeftHand"] {
            let (a, b) = (seen(&scene, 0, name), seen(&scene, 1, name));
            assert!(degrees(a.rot, b.rot) < 0.6, "{name} on {frame}: {}", degrees(a.rot, b.rot));
            assert!(a.pos.distance(b.pos) < 0.03, "{name} on {frame}: {}", a.pos.distance(b.pos));
        }
    }
    let keys = animation.tracks[&bone(&scene, 1, "LeftShoulder")].keys.len();
    assert!((3..=6).contains(&keys), "{keys} keys for three");
}

#[test]
fn turned_r6_limbs_turn_whole_r15_ones() {
    let (mut scene, mut animation) = pair(sample("R6Rig.rbxm"), sample("R15Rig.rbxm"));
    let (arm, leg, neck, body) = (bone(&scene, 0, "Right Shoulder"), bone(&scene, 0, "Left Hip"), bone(&scene, 0, "Neck"), bone(&scene, 0, "RootJoint"));
    animation.set_key(arm, 0, Xf::IDENTITY);
    animation.set_key(arm, 20, turn(0.2, 0.0, 1.3));
    animation.set_key(leg, 0, turn(0.0, 0.0, 0.6));
    animation.set_key(leg, 20, turn(0.0, 0.0, -0.6));
    animation.set_key(neck, 10, turn(0.3, 0.0, 0.4));
    animation.set_key(body, 0, Xf::IDENTITY);
    animation.set_key(body, 30, turn(0.4, 0.0, 0.5));
    assert_eq!(copy(&mut scene, &mut animation), 0);

    for frame in 0..=40 {
        at_frame(&mut scene, &animation, frame as f32);
        for (six, fifteen) in [("Right Arm", ["RightUpperArm", "RightHand"]), ("Left Leg", ["LeftUpperLeg", "LeftFoot"]), ("Head", ["Head", "Head"]), ("Torso", ["LowerTorso", "UpperTorso"])] {
            for name in fifteen {
                let miss = degrees(seen(&scene, 0, six).rot, seen(&scene, 1, name).rot);
                assert!(miss < 1.2, "{name} on {frame} is {miss} degrees off");
            }
        }
    }
    // Nothing bent, so no elbow, knee, wrist or ankle has a key.
    for name in ["RightElbow", "RightWrist", "LeftKnee", "LeftAnkle", "Waist"] {
        assert!(!animation.tracks.contains_key(&bone(&scene, 1, name)), "{name}");
    }
    let shoulder = animation.tracks[&bone(&scene, 1, "RightShoulder")].keys.len();
    assert!(shoulder <= 6, "{shoulder} keys for two");
}

#[test]
fn an_r6_crouch_bends_r15_knees_and_keeps_the_feet_down() {
    let (mut scene, mut animation) = pair(sample("R6Rig.rbxm"), sample("R15Rig.rbxm"));
    let (body, left, right) = (bone(&scene, 0, "RootJoint"), bone(&scene, 0, "Left Hip"), bone(&scene, 0, "Right Hip"));
    // Down by 0.9 studs, with both legs slid up into the body as far. RootJoint's Z is up.
    animation.set_key(body, 0, Xf::IDENTITY);
    animation.set_key(body, 20, Xf::new(Quat::IDENTITY, Vec3::new(0.0, 0.0, -0.9)));
    for leg in [left, right] {
        animation.set_key(leg, 0, Xf::IDENTITY);
        animation.set_key(leg, 20, Xf::new(Quat::IDENTITY, Vec3::new(0.0, 0.9, 0.0)));
    }
    at_frame(&mut scene, &animation, 0.0);
    let (floor, stood) = (sole(&scene, 1, "LeftFoot"), seen(&scene, 1, "LowerTorso").pos);
    copy(&mut scene, &mut animation);

    for frame in 0..=20 {
        at_frame(&mut scene, &animation, frame as f32);
        let foot = sole(&scene, 1, "LeftFoot");
        assert!(foot.distance(floor) < 0.05, "the foot left the floor by {} on {frame}", foot.distance(floor));
        assert!(degrees(seen(&scene, 1, "LeftFoot").rot, Quat::IDENTITY) < 1.5, "the foot tipped on {frame}");
    }
    at_frame(&mut scene, &animation, 20.0);
    assert!((seen(&scene, 1, "LowerTorso").pos.y - stood.y + 0.9).abs() < 0.03, "the hips went down with the body");
    let knee = seen(&scene, 1, "LeftLowerLeg").pos;
    let hip = seen(&scene, 1, "LeftUpperLeg").pos;
    assert!(knee.z < floor.z - 0.2 || hip.z < floor.z - 0.2, "the knee sticks out in front, not behind: {knee} {hip}");
    let fold = scene.bones[bone(&scene, 1, "LeftKnee")].pose.rot;
    assert!(degrees(fold, Quat::IDENTITY) > 60.0);
}

#[test]
fn a_bent_r15_leg_slides_an_r6_one_up() {
    let (mut scene, mut animation) = pair(sample("R15Rig.rbxm"), sample("R6Rig.rbxm"));
    let (hip, knee, ankle) = (bone(&scene, 0, "RightHip"), bone(&scene, 0, "RightKnee"), bone(&scene, 0, "RightAnkle"));
    for (joint, bend) in [(hip, 0.9), (knee, -1.7), (ankle, 0.8)] {
        animation.set_key(joint, 0, Xf::IDENTITY);
        animation.set_key(joint, 20, turn(bend, 0.0, 0.0));
    }
    assert_eq!(copy(&mut scene, &mut animation), 0, "the ankle counts, since R6 has no foot to turn");

    let root = scene.parts[part(&scene, 0, "HumanoidRootPart")].world;
    let ankle_at = |scene: &Scene| root.inverse().point(scene.bones[ankle].frame.pos);
    at_frame(&mut scene, &animation, 0.0);
    let (rest_ankle, rest_leg) = (ankle_at(&scene), seen(&scene, 1, "Right Leg"));
    // As far down the R6 leg as the ankle is down the R15 one.
    let on_leg = Vec3::new(0.0, rest_leg.inverse().point(rest_ankle).y, 0.0);
    for frame in 0..=20 {
        at_frame(&mut scene, &animation, frame as f32);
        let moved = ankle_at(&scene) - rest_ankle;
        let followed = seen(&scene, 1, "Right Leg").point(on_leg) - rest_leg.point(on_leg);
        assert!(moved.distance(followed) < 0.06, "on {frame} the ankle moved {moved} and the leg's {followed}");
    }
    let slid = scene.bones[bone(&scene, 1, "Right Hip")].pose.pos.length();
    assert!(slid > 0.3, "it slid up by {slid}");
}

#[test]
fn r6_to_r15_and_back_ends_where_it_started() {
    let (mut scene, mut animation) = pair(sample("R6Rig.rbxm"), sample("R15Rig.rbxm"));
    let names = ["RootJoint", "Left Hip", "Right Hip", "Left Shoulder", "Right Shoulder", "Neck"];
    let mut poses = BTreeMap::new();
    for (i, name) in names.iter().enumerate() {
        let joint = bone(&scene, 0, name);
        let side = i as f32;
        animation.set_key(joint, 0, Xf::IDENTITY);
        let mut pose = turn(0.1 * side, 0.05 * side, 0.5 - 0.15 * side);
        // Limbs slide along themselves, which is the one way of moving both rigs show.
        if name.contains("Hip") || name.contains("Shoulder") {
            pose.pos = pose.rot * Vec3::new(0.0, 0.35, 0.0);
        }
        if *name == "RootJoint" {
            pose.pos = Vec3::new(0.2, -0.1, -0.5);
        }
        animation.set_key(joint, 20, pose);
        poses.insert(joint, pose);
    }
    copy(&mut scene, &mut animation);
    let there = animation.active_clip(1).unwrap();
    let back = retarget::copy_to(&mut scene, &mut animation, there, 0).unwrap();
    assert_eq!(back, 0);
    at_frame(&mut scene, &animation, 20.0);
    for (joint, pose) in poses {
        let now = scene.bones[joint].pose;
        let name = &scene.bones[joint].name;
        assert!(degrees(now.rot, pose.rot) < 2.0, "{name} is {} degrees off", degrees(now.rot, pose.rot));
        assert!(now.pos.distance(pose.pos) < 0.06, "{name} is {} studs off", now.pos.distance(pose.pos));
    }
}

#[test]
fn motion_from_ik_comes_as_keys() {
    let (mut scene, mut animation) = pair(sample("R15Rig.rbxm"), sample("R15Rig.rbxm"));
    let ankle = bone(&scene, 0, "LeftAnkle");
    let target = modifiers::add_ik(&mut scene, ankle);
    scene.evaluate();
    let start = scene.bones[target].pose;
    animation.set_key(target, 0, start);
    animation.set_key(target, 20, Xf::new(start.rot, start.pos + Vec3::new(0.0, 0.8, -0.7)));
    animation.set_key(target, 40, start);
    copy(&mut scene, &mut animation);
    for frame in 0..=40 {
        at_frame(&mut scene, &animation, frame as f32);
        for name in ["LeftUpperLeg", "LeftLowerLeg", "LeftFoot"] {
            let miss = seen(&scene, 0, name).pos.distance(seen(&scene, 1, name).pos);
            assert!(miss < 0.04, "{name} is {miss} studs off on {frame}");
        }
    }
    let keys = animation.tracks[&bone(&scene, 1, "LeftHip")].keys.len();
    assert!(keys < 30, "{keys} keys, which is close to one a frame");
    assert!(export::keyframe_sequence(&scene, &animation, 1).is_ok());
}

#[test]
fn a_smooth_loop_stays_smooth() {
    let (mut scene, mut animation) = pair(sample("R6Rig.rbxm"), sample("R15Rig.rbxm"));
    let arm = bone(&scene, 0, "Left Shoulder");
    (animation.looping, animation.smooth_loop) = (true, true);
    animation.set_key(arm, 0, turn(0.0, 0.0, 0.2));
    animation.set_key(arm, 12, turn(0.0, 0.0, 1.1));
    animation.set_key(arm, 30, turn(0.0, 0.0, -0.7));
    copy(&mut scene, &mut animation);
    assert!(animation.smooth_loop);
    for frame in 0..=40 {
        at_frame(&mut scene, &animation, frame as f32);
        let miss = degrees(seen(&scene, 0, "Left Arm").rot, seen(&scene, 1, "LeftUpperArm").rot);
        assert!(miss < 0.7, "{miss} degrees off on {frame}");
    }
}

#[test]
fn joints_the_other_rig_lacks_are_counted() {
    let mut other = sample("R15Rig.rbxm");
    let (hand, root) = (bone(&other, 0, "LeftWrist"), bone(&other, 0, "Root"));
    modifiers::delete_bones(&mut other, &[hand]);
    let (mut scene, mut animation) = pair(sample("R15Rig.rbxm"), other);
    animation.set_key(hand, 0, turn(0.3, 0.0, 0.0));
    animation.set_key(root, 0, turn(0.0, 0.3, 0.0));
    assert_eq!(copy(&mut scene, &mut animation), 1);
    assert!(animation.tracks.contains_key(&bone(&scene, 1, "Root")));

    // Two rigs with nothing in common don't copy at all.
    let mut renamed = sample("R6Rig.rbxm");
    for part in &mut renamed.parts {
        part.name = format!("Thing {}", part.size.y);
    }
    let (mut scene, mut animation) = pair(sample("R15Rig.rbxm"), renamed);
    let root = bone(&scene, 0, "Root");
    animation.set_key(root, 0, turn(0.0, 0.3, 0.0));
    let before = animation.clone();
    assert!(retarget::copy_to(&mut scene, &mut animation, 0, 1).is_none());
    assert_eq!(animation, before);
}

#[test]
fn held_and_eased_keys_stay_that_way() {
    let (mut scene, mut animation) = pair(sample("R6Rig.rbxm"), sample("R15Rig.rbxm"));
    let arm = bone(&scene, 0, "Left Shoulder");
    let key = |frame, z, style| Key { frame, pose: turn(0.0, 0.0, z), value: 1.0, easing: Easing { style, ..Easing::default() }, handles: Default::default(), channels: ALL_CHANNELS, kind: Default::default() };
    animation.tracks.insert(arm, Track { keys: vec![key(0, 0.0, EaseStyle::Constant), key(10, 1.0, EaseStyle::Linear), key(20, -0.5, EaseStyle::Elastic), key(40, 0.4, EaseStyle::Linear)].into() });
    copy(&mut scene, &mut animation);
    let track = &animation.tracks[&bone(&scene, 1, "LeftShoulder")];
    let easings: Vec<(i32, EaseStyle)> = track.keys.iter().map(|k| (k.frame, k.easing.style)).collect();
    assert_eq!(easings, vec![(0, EaseStyle::Constant), (10, EaseStyle::Linear), (20, EaseStyle::Elastic), (40, EaseStyle::Linear)]);
}
