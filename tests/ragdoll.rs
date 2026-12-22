//! Ragdoll on real rigs: joints that only bend the way they should, bodies that land on
//! things and on themselves, and everything lying still in the end.

use std::path::Path;

use glam::{Quat, Vec3};
use kaye::animation::Animation;
use kaye::dynamics;
use kaye::import::import_file;
use kaye::math::Xf;
use kaye::modifiers::{self, Collides, ModifierKind, Ragdoll};
use kaye::posing;
use kaye::scene::{BoneId, BoneLink, BuiltShape, Drive, MeshFit, PartShape, Scene};

const RIGS: [&str; 2] = ["R6Rig.rbxm", "R15Rig.rbxm"];

fn sample(name: &str) -> Scene {
    let mut scene = import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(name)).unwrap().scene;
    scene.evaluate();
    scene.dynamics.floor = scene.bounds(None).unwrap().0.y;
    scene
}

fn bone(scene: &Scene, name: &str) -> BoneId {
    scene.bones.iter().position(|b| b.name == name).unwrap_or_else(|| panic!("no bone {name}"))
}

/// The spot on the floor under the first rig, turned the way it faces: -Z is ahead of it.
fn under(scene: &Scene) -> Xf {
    let stands = scene.parts.iter().find(|p| p.drive == Drive::Root).unwrap().world;
    Xf::new(stands.rot, Vec3::new(stands.pos.x, scene.dynamics.floor, stands.pos.z))
}

/// How far a bone went, as the rig sees it: right, up and back.
fn went(from: &Scene, to: &Scene, bone: BoneId) -> Vec3 {
    under(from).rot.conjugate() * (to.bones[bone].head() - from.bones[bone].head())
}

/// Puts a Ragdoll on a bone, with its settings changed.
fn ragdoll(scene: &mut Scene, bone: BoneId, change: impl FnOnce(&mut Ragdoll)) {
    modifiers::add_ragdoll(scene, bone);
    let ModifierKind::Ragdoll(ragdoll) = &mut scene.modifiers.last_mut().unwrap().kind else { panic!() };
    change(ragdoll);
}

fn whole(scene: &mut Scene, change: impl FnOnce(&mut Ragdoll)) {
    let top = scene.joints(0)[0];
    ragdoll(scene, top, |r| {
        r.affects_body = true;
        change(r);
    });
}

fn seconds(count: i32) -> Animation {
    Animation { end: count * 30, fps: 30.0, ..Animation::default() }
}

/// The scene on every frame, physics and all.
fn play(scene: &Scene, animation: &Animation) -> Vec<Scene> {
    let mut world = scene.clone();
    let baked = dynamics::bake(&world, animation);
    world.dynamics.set_baked(baked);
    let frame = |f: i32| {
        animation.apply(&mut world, f as f32);
        world.clone()
    };
    (animation.start..=animation.end).map(frame).collect()
}

/// A bone's part, as a box and half its size. A classic head is round, so its box is the one
/// that fits in it.
fn limb(scene: &Scene, bone: BoneId) -> (Xf, Vec3) {
    let BoneLink::Joint { part1, .. } = scene.bones[bone].link else { panic!("{} has no part", scene.bones[bone].name) };
    let part = &scene.parts[part1];
    let (offset, size) = part.drawn_box();
    let round = matches!(part.mesh_fit, MeshFit::Built { shape: BuiltShape::Head, .. });
    (part.world * Xf::new(Quat::IDENTITY, offset), size * if round { Vec3::new(0.35, 0.4, 0.35) } else { Vec3::splat(0.5) })
}

/// The corners of the part a bone moves.
fn corners(scene: &Scene, bone: BoneId) -> [Vec3; 8] {
    let (at, half) = limb(scene, bone);
    std::array::from_fn(|i| {
        let side = |bit: usize| if i & (1 << bit) == 0 { -1.0 } else { 1.0 };
        at.point(half * Vec3::new(side(0), side(1), side(2)))
    })
}

fn lowest(scene: &Scene, bones: &[BoneId]) -> f32 {
    bones.iter().flat_map(|b| corners(scene, *b)).map(|p| p.y).fold(f32::INFINITY, f32::min)
}

fn highest(scene: &Scene, bones: &[BoneId]) -> f32 {
    bones.iter().flat_map(|b| corners(scene, *b)).map(|p| p.y).fold(f32::NEG_INFINITY, f32::max)
}

/// How deep two limbs' boxes are in each other, or below nothing when they're apart.
fn into(scene: &Scene, a: BoneId, b: BoneId) -> f32 {
    boxes_into(limb(scene, a), limb(scene, b))
}

fn boxes_into((a, half_a): (Xf, Vec3), (b, half_b): (Xf, Vec3)) -> f32 {
    let axes = |x: Xf| [x.rot * Vec3::X, x.rot * Vec3::Y, x.rot * Vec3::Z];
    let (one, two) = (axes(a), axes(b));
    let crossed = one.iter().flat_map(|x| two.iter().map(|y| x.cross(*y))).filter_map(|v| (v.length() > 1e-3).then(|| v.normalize()));
    let reach = |x: Xf, half: Vec3, way: Vec3| (x.rot.conjugate() * way).abs().dot(half);
    let overlap = |way: Vec3| reach(a, half_a, way) + reach(b, half_b, way) - (a.pos - b.pos).dot(way).abs();
    one.iter().chain(&two).copied().chain(crossed).map(overlap).fold(f32::INFINITY, f32::min)
}

fn fastest(one: &Scene, two: &Scene, bones: &[BoneId]) -> f32 {
    bones.iter().flat_map(|b| corners(one, *b).into_iter().zip(corners(two, *b))).map(|(a, b)| a.distance(b)).fold(0.0, f32::max)
}

/// How far a knee or an elbow is folded, and how much it's turned any other way, in degrees.
/// A knee takes the shin back and an elbow brings the forearm forward.
fn fold(scene: &Scene, name: &str) -> (f32, f32) {
    let turn = scene.bones[bone(scene, name)].solved.rot;
    let (scaled, angle) = turn.to_axis_angle();
    let angle = if angle > std::f32::consts::PI { angle - std::f32::consts::TAU } else { angle };
    let way = scaled * angle;
    let folded = if name.contains("Knee") { -way.x } else { way.x };
    (folded.to_degrees(), Vec3::new(0.0, way.y, way.z).length().to_degrees())
}

/// What has to hold however a body falls.
fn assert_sound(file: &str, frames: &[Scene], what: &str) {
    let first = &frames[0];
    let joints = first.joints(0);
    let floor = first.dynamics.floor;
    for (number, scene) in frames.iter().enumerate() {
        let low = lowest(scene, &joints);
        assert!(low > floor - 0.12, "{file}, {what}: {:.3} into the floor on frame {number}", floor - low);
        for b in &joints {
            if scene.bones[*b].parent.is_some() {
                let off = scene.bones[*b].head().distance(scene.bones[*b].joint_base.pos);
                assert!(off < 1e-3, "{file}, {what}: {} came {off} off its joint on frame {number}", scene.bones[*b].name);
            }
        }
        if file.starts_with("R15") {
            for name in ["LeftKnee", "RightKnee", "LeftElbow", "RightElbow"] {
                let (folded, aside) = fold(scene, name);
                assert!(folded > -6.0 && folded < 152.0, "{file}, {what}: {name} folded {folded} on frame {number}");
                assert!(aside < 6.0, "{file}, {what}: {name} went {aside} sideways on frame {number}");
            }
        }
    }
}

fn assert_rests(file: &str, frames: &[Scene], by: usize, what: &str) {
    let joints = frames[0].joints(0);
    let last = frames.last().unwrap();
    for (number, scene) in frames.iter().enumerate().skip(by) {
        let moved = fastest(scene, last, &joints);
        assert!(moved < 0.05, "{file}, {what}: still {moved} from where it ends on frame {number}");
    }
}

/// Limbs that aren't joined stay out of each other.
fn assert_apart(file: &str, scene: &Scene, what: &str) {
    let joints = scene.joints(0);
    for (i, a) in joints.iter().enumerate() {
        for b in &joints[i + 1..] {
            if scene.bones[*a].parent != Some(*b) && scene.bones[*b].parent != Some(*a) {
                let deep = into(scene, *a, *b);
                assert!(deep < 0.2, "{file}, {what}: {} is {deep} into {}", scene.bones[*a].name, scene.bones[*b].name);
            }
        }
    }
}

#[test]
fn a_standing_body_collapses_and_lies_still() {
    for file in RIGS {
        let mut s = sample(file);
        let tall = highest(&s, &s.joints(0)) - s.dynamics.floor;
        whole(&mut s, |_| {});
        let frames = play(&s, &seconds(6));
        assert_sound(file, &frames, "standing");
        let end = frames.last().unwrap();
        let left = highest(end, &end.joints(0)) - end.dynamics.floor;
        assert!(left < tall * 0.62, "{file} is still {left} of {tall} tall");
        assert_apart(file, end, "standing");
        assert_rests(file, &frames, 100, "standing");
    }
}

/// A run at 16 studs a second that's hit on frame 20.
fn running(s: &mut Scene, file: &str) -> Animation {
    let mut a = seconds(6);
    let root = s.joints(0)[0];
    let legs = if file.starts_with("R15") { ["LeftHip", "RightHip"] } else { ["Left Hip", "Right Hip"] };
    // An R6 hip is turned a quarter round, so which axis is forward goes by the joint.
    let (right, forward) = (under(s).rot * Vec3::X, under(s).rot * Vec3::NEG_Z);
    let there = |s: &Scene, bone: BoneId, by: Vec3| s.bones[bone].base.rot.conjugate() * by;
    for (frame, way) in [(0, 0.7), (7, -0.7), (14, 0.7), (20, -0.4)] {
        for (leg, side) in legs.iter().zip([1.0, -1.0]) {
            let leg = bone(s, leg);
            let axis = there(s, leg, right);
            a.set_key(leg, frame, Xf::new(Quat::from_axis_angle(axis, way * side), Vec3::ZERO));
        }
    }
    let ahead = there(s, root, forward * 16.0 * 20.0 / 30.0);
    a.default_easing.style = kaye::animation::EaseStyle::Linear;
    a.set_key_full(root, 0, Xf::IDENTITY, 0.0);
    a.set_key_full(root, 19, Xf::new(Quat::IDENTITY, ahead * 0.95), 0.0);
    a.set_key_full(root, 20, Xf::new(Quat::IDENTITY, ahead), 1.0);
    a
}

#[test]
fn a_running_body_keeps_going_as_it_falls() {
    for file in RIGS {
        let mut s = sample(file);
        whole(&mut s, |_| {});
        let a = running(&mut s, file);
        let frames = play(&s, &a);
        let root = s.joints(0)[0];
        let ran = went(&frames[0], &frames[20], root);
        assert!((ran.z + 16.0 * 20.0 / 30.0).abs() < 0.1, "it ran there first: {ran}");
        let slid = went(&frames[20], &frames[180], root);
        assert!(slid.z < -1.0, "{file} stopped dead: {slid}");
        assert_sound(file, &frames[20..], "running");
        assert_apart(file, &frames[180], "running");
        assert_rests(file, &frames, 130, "running");
    }
}

#[test]
fn a_push_sends_it_flying_the_way_it_says() {
    for file in RIGS {
        let land = |direction: f32, lift: f32| {
            let mut s = sample(file);
            whole(&mut s, |r| (r.push, r.push_direction, r.push_lift) = (60.0, direction, lift));
            let frames = play(&s, &seconds(6));
            assert_sound(file, &frames, "pushed");
            assert_rests(file, &frames, 140, "pushed");
            let root = s.joints(0)[0];
            let peak = frames.iter().map(|s| s.bones[root].head().y).fold(f32::NEG_INFINITY, f32::max);
            (went(&frames[0], frames.last().unwrap(), root), peak - frames[0].bones[root].head().y)
        };
        let (back, _) = land(180.0, 20.0);
        assert!(back.z > 4.0 && back.z > back.x.abs() * 2.0, "{file} went {back} for backward");
        let (right, _) = land(90.0, 20.0);
        assert!(right.x > 4.0 && right.x > right.z.abs() * 2.0, "{file} went {right} for right");
        let (_, peak) = land(0.0, 80.0);
        assert!(peak > 3.0, "{file} only went up {peak}");
    }
}

/// How deep any of a rig's limbs is in a block, at the end.
fn deepest(scene: &Scene, block: BoneId) -> f32 {
    let part = &scene.parts[scene.bones[block].part.unwrap()];
    scene
        .joints(0)
        .iter()
        .map(|b| boxes_into(limb(scene, *b), (part.world, part.size * 0.5)))
        .fold(f32::NEG_INFINITY, f32::max)
}

#[test]
fn it_lands_on_what_its_told_to() {
    for file in RIGS {
        let drop = |collides: Collides, listed: bool| {
            let mut s = sample(file);
            // Knocked over backward onto a box.
            let at = under(&s) * Xf::new(Quat::IDENTITY, Vec3::new(0.0, 0.75, 4.0));
            let block = s.add_shape(PartShape::Block, at, Vec3::new(8.0, 1.5, 4.0));
            let rig = s.bones[block].rig;
            whole(&mut s, |r| (r.collides, r.push, r.push_lift) = (collides, 30.0, 10.0));
            if listed {
                modifiers::add_object(&mut s, 0, rig);
            }
            let frames = play(&s, &seconds(6));
            assert_sound(file, &frames, collides.label());
            let deep = frames.iter().map(|s| deepest(s, block)).fold(f32::NEG_INFINITY, f32::max);
            (deep, frames)
        };
        for (collides, listed) in [(Collides::Everything, false), (Collides::Chosen, true)] {
            let (deep, frames) = drop(collides, listed);
            assert!(deep < 0.25, "{file} went {deep} into the block with {collides:?}");
            assert!(highest(frames.last().unwrap(), &frames[0].joints(0)) > frames[0].dynamics.floor + 1.6, "{file} is lying on it");
            assert_rests(file, &frames, 140, "on a block");
        }
        for (collides, listed) in [(Collides::Floor, true), (Collides::Chosen, false)] {
            assert!(drop(collides, listed).0 > 0.5, "{file} falls right through with {collides:?}");
        }
    }
}

#[test]
fn one_arm_hangs_by_the_body_without_going_into_it() {
    for (file, name) in [("R6Rig.rbxm", "Right Shoulder"), ("R15Rig.rbxm", "RightShoulder")] {
        let mut s = sample(file);
        let arm = bone(&s, name);
        let mut a = seconds(4);
        // Held out in front and across.
        let raise = s.bones[arm].base.rot.conjugate() * under(&s).rot * Vec3::X;
        a.set_key(arm, 0, Xf::new(Quat::from_axis_angle(raise, 1.5), Vec3::ZERO));
        ragdoll(&mut s, arm, |_| {});
        let frames = play(&s, &a);
        let limb = dynamics::ragdoll_bones(&s, arm, false);
        let others: Vec<BoneId> = s.joints(0).into_iter().filter(|b| !limb.contains(b)).collect();
        for (number, scene) in frames.iter().enumerate() {
            assert!(others.iter().all(|b| scene.bones[*b].frame.approx_eq(frames[0].bones[*b].frame)), "the rest stays put");
            for b in &limb {
                for other in others.iter().filter(|o| s.bones[*b].parent != Some(**o)) {
                    let deep = into(scene, *b, *other);
                    assert!(deep < 0.2, "{file}: {} is {deep} into {} on frame {number}", s.bones[*b].name, s.bones[*other].name);
                }
            }
        }
        let hangs = frames.last().unwrap();
        let hand = *limb.last().unwrap();
        assert!(corners(&frames[0], hand)[0].y - corners(hangs, hand)[0].y > 1.0, "{file}: it swung down");
        assert!(fastest(&frames[100], hangs, &limb) < 0.05, "{file}: it's still by 3 seconds");
    }
}

#[test]
fn an_arm_hangs_straight_down_from_any_pose() {
    for (file, names) in [("R6Rig.rbxm", ["Right Shoulder", "Left Shoulder"]), ("R15Rig.rbxm", ["RightShoulder", "LeftShoulder"])] {
        for (name, out) in names.into_iter().zip([1.0, -1.0]) {
            let ahead = Quat::from_rotation_x(1.5);
            let turns = [ahead, Quat::from_rotation_x(3.0), Quat::from_rotation_x(-0.9), Quat::from_rotation_z(1.5 * out), Quat::from_rotation_z(2.6 * out), Quat::from_rotation_y(0.7 * out) * ahead, Quat::from_rotation_y(-0.8 * out) * ahead];
            for (number, turn) in turns.into_iter().enumerate() {
                let mut s = sample(file);
                let arm = bone(&s, name);
                let mut a = seconds(4);
                let base = under(&s).rot.conjugate() * s.bones[arm].base.rot;
                a.set_key(arm, 0, Xf::new(base.conjugate() * turn * base, Vec3::ZERO));
                ragdoll(&mut s, arm, |_| {});
                let end = play(&s, &a).pop().unwrap();
                let lean = (limb(&end, arm).0.rot * Vec3::Y).angle_between(Vec3::Y).to_degrees();
                assert!(lean < 6.0, "{file}: {name} hangs {lean} off straight after pose {number}");
            }
        }
    }
}

#[test]
fn stiffness_goes_from_limp_to_holding_its_keys() {
    for (file, name) in [("R6Rig.rbxm", "Right Shoulder"), ("R15Rig.rbxm", "RightShoulder")] {
        let sag = |stiffness: f32| {
            let mut s = sample(file);
            let arm = bone(&s, name);
            let raise = s.bones[arm].base.rot.conjugate() * under(&s).rot * Vec3::X;
            let mut a = seconds(3);
            a.set_key(arm, 0, Xf::new(Quat::from_axis_angle(raise, 1.5), Vec3::ZERO));
            a.set_key(arm, 60, Xf::new(Quat::from_axis_angle(raise, 0.9), Vec3::ZERO));
            ragdoll(&mut s, arm, |r| r.stiffness = stiffness);
            let frames = play(&s, &a);
            let end = frames.last().unwrap();
            let limb = dynamics::ragdoll_bones(&s, arm, false);
            let mut keyed = s.clone();
            keyed.modifiers.clear();
            a.apply(&mut keyed, 90.0);
            fastest(end, &keyed, &limb)
        };
        let (limp, half, stiff) = (sag(0.0), sag(0.5), sag(1.0));
        assert!(stiff < 0.12, "{file}: full stiffness follows its keys, {stiff} off");
        assert!(limp > 0.8 && limp > half + 0.2 && half > stiff + 0.02, "{file}: {limp}, {half}, {stiff}");
    }
}

#[test]
fn bodies_end_up_lying_down() {
    for (file, most) in [("R6Rig.rbxm", 1.7), ("R15Rig.rbxm", 1.5)] {
        let mut heights = Vec::new();
        for case in 0..12 {
            let mut s = sample(file);
            let (mut a, joints) = (seconds(4), s.joints(0));
            // Pushed every which way, then let go in poses that have nothing to do with each other.
            whole(&mut s, |r| (r.push, r.push_direction) = if case < 6 { (case as f32 * 8.0, case as f32 * 60.0) } else { (0.0, 0.0) });
            for (i, joint) in joints.iter().enumerate().skip(1).filter(|(_, j)| case >= 6 && (s.bones[**j].name.contains("Hip") || s.bones[**j].name.contains("Shoulder"))) {
                let t = (case * 7 + i * 13) as f32;
                a.set_key(*joint, 0, Xf::new(Quat::from_scaled_axis(Vec3::new(t.sin(), (t * 1.7).sin() * 0.2, (t * 2.3).sin()) * 0.5), Vec3::ZERO));
            }
            let end = play(&s, &a).pop().unwrap();
            let torso = if file.starts_with("R15") { bone(&s, "Waist") } else { joints[0] };
            heights.push(highest(&end, &[torso]) - end.dynamics.floor);
        }
        let average = heights.iter().sum::<f32>() / heights.len() as f32;
        assert!(average < most && heights.iter().all(|h| *h < 2.3), "{file}: {average} from {heights:?}");
    }
}

#[test]
fn a_joint_let_loose_from_past_its_limit_isnt_yanked_back() {
    let mut s = sample("R15Rig.rbxm");
    let (knee, arm) = (bone(&s, "LeftKnee"), bone(&s, "RightShoulder"));
    let mut a = seconds(3);
    a.set_key(knee, 0, Xf::new(Quat::from_rotation_x(0.8), Vec3::ZERO));
    a.set_key(arm, 0, Xf::new(Quat::from_rotation_z(-1.2), Vec3::ZERO));
    whole(&mut s, |r| r.gravity = 0.0);
    let frames = play(&s, &a);
    assert!((fold(&frames[0], "LeftKnee").0 + 45.8).abs() < 1.0, "it starts as it's keyed");
    let joints = s.joints(0);
    let jump = fastest(&frames[0], &frames[1], &joints);
    // The arm starts in the body, and is eased out of there.
    assert!(jump < 0.15, "nothing sets it off: {jump}");
    // And falling, it only ever comes back toward where a knee can be.
    let ModifierKind::Ragdoll(r) = &mut s.modifiers[0].kind else { panic!() };
    r.gravity = 196.2;
    let mut worst = 46.5f32;
    for scene in play(&s, &a) {
        let back = -fold(&scene, "LeftKnee").0;
        assert!(back < worst.max(0.0) + 4.0, "it went {back} back after {worst}");
        worst = worst.min(back);
    }
}

#[test]
fn a_limb_let_loose_inside_another_comes_out_gently() {
    let mut s = sample("R6Rig.rbxm");
    let (left, right) = (bone(&s, "Left Shoulder"), bone(&s, "Right Shoulder"));
    let mut a = seconds(4);
    // Both arms straight ahead and turned in, through each other.
    for (arm, side) in [(left, 1.0), (right, -1.0)] {
        let base = under(&s).rot.conjugate() * s.bones[arm].base.rot;
        let turn = Quat::from_rotation_y(-0.9 * side) * Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
        a.set_key(arm, 0, Xf::new(base.conjugate() * turn * base, Vec3::ZERO));
    }
    whole(&mut s, |_| {});
    let frames = play(&s, &a);
    assert!(into(&frames[0], left, right) > 0.25, "they start crossed: {}", into(&frames[0], left, right));
    let top = highest(&frames[0], &s.joints(0));
    for scene in &frames {
        assert!(highest(scene, &s.joints(0)) < top + 0.6, "nothing shoots up");
    }
    assert!(into(frames.last().unwrap(), left, right) < 0.2);
}

#[test]
fn a_body_starting_in_the_floor_doesnt_shoot_up() {
    for file in RIGS {
        let mut s = sample(file);
        s.dynamics.floor += 1.0;
        whole(&mut s, |_| {});
        let joints = s.joints(0);
        let top = highest(&s, &joints);
        let frames = play(&s, &seconds(5));
        for (number, scene) in frames.iter().enumerate() {
            assert!(highest(scene, &joints) < top + 1.15, "{file} shot up to {} on frame {number}", highest(scene, &joints) - top);
        }
        assert!(lowest(frames.last().unwrap(), &joints) > s.dynamics.floor - 0.12, "{file} got out of the floor");
    }
}

#[test]
fn something_moving_shoves_a_body_out_of_the_way() {
    let mut s = sample("R6Rig.rbxm");
    let from = under(&s) * Xf::new(Quat::IDENTITY, Vec3::new(-14.0, 1.0, 0.0));
    let block = s.add_shape(PartShape::Block, from, Vec3::new(1.0, 2.0, 12.0));
    whole(&mut s, |_| {});
    let mut a = seconds(8);
    a.ensure_clips(&s);
    a.default_easing.style = kaye::animation::EaseStyle::Linear;
    let at = s.bones[block].pose;
    a.set_key(block, 100, at);
    a.set_key(block, 180, Xf::new(at.rot, at.pos + under(&s).rot * Vec3::X * 20.0));
    let frames = play(&s, &a);
    let root = s.joints(0)[0];
    let shoved = went(&frames[99], &frames[240], root);
    assert!(shoved.x > 4.0, "it lay there and was pushed along: {shoved}");
    assert_sound("R6Rig.rbxm", &frames, "shoved");
    assert!(frames.iter().map(|s| deepest(s, block)).fold(0.0, f32::max) < 0.3, "it's never inside it");
}

#[test]
fn two_bodies_land_on_each_other() {
    let mut s = sample("R6Rig.rbxm");
    let count = s.bones.len();
    let mut other = sample("R6Rig.rbxm");
    other.rigs[0].placement = Xf::new(Quat::from_rotation_z(1.57), Vec3::new(1.5, 7.0, 0.0));
    s.append(other);
    s.evaluate();
    let first = s.joints(0);
    let second = s.joints(1);
    for top in [first[0], second[0]] {
        assert!(top == first[0] || top >= count);
        ragdoll(&mut s, top, |r| r.affects_body = true);
    }
    let frames = play(&s, &seconds(6));
    let end = frames.last().unwrap();
    for a in &first {
        for b in &second {
            assert!(into(end, *a, *b) < 0.2, "{} into {}", into(end, *a, *b), end.bones[*b].name);
        }
    }
    assert!(highest(end, &second) > end.dynamics.floor + 1.2, "one ends up on top of the other, or beside it");
    assert!(fastest(&frames[150], end, &second) < 0.05, "both lie still");
}

#[test]
fn it_plays_the_same_every_time_and_bakes_to_keys() {
    for file in RIGS {
        let mut s = sample(file);
        whole(&mut s, |r| (r.push, r.stiffness) = (40.0, 0.2));
        let mut a = running(&mut s, file);
        a.end = 90;
        let frames = play(&s, &a);
        let again = play(&s, &a);
        let joints = s.joints(0);
        assert!(frames.iter().zip(&again).all(|(a, b)| joints.iter().all(|j| a.bones[*j].frame == b.bones[*j].frame)), "{file}");
        posing::bake(&mut s, &mut a, &[0]);
        assert!(s.modifiers.is_empty());
        for (number, scene) in play(&s, &a).iter().enumerate() {
            let off = fastest(scene, &frames[number], &joints);
            assert!(off < 0.02, "{file} is {off} off on frame {number}");
        }
    }
}

#[test]
fn rigs_with_other_names_and_shapes_fall_too() {
    for file in ["R6WithAccessories.rbxm", "StudioAnimSaves.rbxm"] {
        let mut s = sample(file);
        // One file has the same dummy twice in one spot.
        (1..s.rigs.len()).for_each(|other| s.rigs[other].removed = true);
        whole(&mut s, |_| {});
        let frames = play(&s, &seconds(5));
        assert!(frames.iter().all(|s| s.bones.iter().all(|b| b.frame.pos.is_finite() && b.frame.pos.length() < 200.0)), "{file}");
        assert_rests(file, &frames, 120, "standing");
    }
}

#[test]
fn a_ragdoll_from_before_the_choice_keeps_to_its_list() {
    let old = r#"{"gravity":100.0,"affects_body":true,"objects":[3,null,null,null,null,null,null,null]}"#;
    let ragdoll: Ragdoll = serde_json::from_str(old).unwrap();
    assert_eq!((ragdoll.collides, ragdoll.push, ragdoll.stiffness), (Collides::Chosen, 0.0, 0.0));
    let new = serde_json::to_string(&Ragdoll::default()).unwrap();
    assert_eq!(serde_json::from_str::<Ragdoll>(&new).unwrap(), Ragdoll::default());
}
