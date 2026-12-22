//! Spring: tails, capes and hats that lag behind and settle, on a tail of skinned bones and
//! on real rigs.

use std::path::Path;

use glam::{Quat, Vec3};
use kaye::animation::{Animation, EaseStyle, Easing};
use kaye::dynamics;
use kaye::export;
use kaye::import::{import_dom, import_file};
use kaye::math::Xf;
use kaye::modifiers::{self, ModifierKind, Spring};
use kaye::posing;
use kaye::scene::{BoneId, PartShape, Scene};
use kaye::spring::spring_bones;
use rbx_dom_weak::{InstanceBuilder, WeakDom};
use rbx_types::{CFrame, Matrix3, Vector3};

fn at(x: f32, y: f32, z: f32) -> CFrame {
    CFrame::new(Vector3::new(x, y, z), Matrix3::identity())
}

/// A body turning on one bone, with a tail of `links` bones hanging straight down from it.
fn tail(links: usize) -> Scene {
    let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
    let root = dom.root_ref();
    let model = dom.insert(root, InstanceBuilder::new("Model").with_name("Tail"));
    let mesh = InstanceBuilder::new("MeshPart").with_name("Mesh").with_property("CFrame", at(0.0, 10.0, 0.0)).with_property("Size", Vector3::new(1.0, 1.0, 1.0));
    let mesh = dom.insert(model, mesh);
    let mut parent = dom.insert(mesh, InstanceBuilder::new("Bone").with_name("Body"));
    for i in 0..links {
        parent = dom.insert(parent, InstanceBuilder::new("Bone").with_name(format!("Tail{i}")).with_property("CFrame", at(0.0, -1.0, 0.0)));
    }
    // A second branch, so the body isn't just the top of the tail.
    let body = dom.get_by_ref(mesh).unwrap().children()[0];
    dom.insert(body, InstanceBuilder::new("Bone").with_name("Ear").with_property("CFrame", at(0.0, 1.0, 0.0)));
    let mut scene = import_dom(&dom, "tail.rbxm").unwrap().scene;
    scene.evaluate();
    scene
}

fn sample(name: &str) -> Scene {
    let mut scene = import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(name)).unwrap().scene;
    scene.evaluate();
    scene
}

fn bone(scene: &Scene, name: &str) -> BoneId {
    scene.bones.iter().position(|b| b.name == name).unwrap_or_else(|| panic!("no bone {name}"))
}

fn tilt(degrees: f32) -> Xf {
    Xf::new(Quat::from_rotation_z(degrees.to_radians()), Vec3::ZERO)
}

fn linear() -> Easing {
    Easing { style: EaseStyle::Linear, ..Default::default() }
}

/// The body tips 60 degrees over a fifth of a second, then stays there.
fn tipping(scene: &Scene) -> Animation {
    let body = bone(scene, "Body");
    let mut a = Animation { looping: false, default_easing: linear(), ..Default::default() };
    a.set_key(body, 10, Xf::IDENTITY);
    a.set_key(body, 16, tilt(60.0));
    a
}

fn baked(scene: &mut Scene, animation: &Animation) {
    let physics = dynamics::bake(scene, animation);
    scene.dynamics.set_baked(physics);
}

fn set(scene: &mut Scene, change: impl Fn(&mut Spring)) {
    for modifier in &mut scene.modifiers {
        if let ModifierKind::Spring(spring) = &mut modifier.kind {
            change(spring);
        }
    }
}

/// How far a bone is turned from where its keys have it, in degrees, on each frame.
fn swings(scene: &mut Scene, animation: &Animation, bone: BoneId) -> Vec<f32> {
    baked(scene, animation);
    let mut still = scene.clone();
    still.modifiers.clear();
    (animation.start..=animation.end)
        .map(|frame| {
            animation.apply(scene, frame as f32);
            animation.apply(&mut still, frame as f32);
            let (shown, keyed) = (scene.bones[bone].tail() - scene.bones[bone].head(), still.bones[bone].tail() - still.bones[bone].head());
            let side = keyed.cross(shown).z.signum();
            side * keyed.angle_between(shown).to_degrees()
        })
        .collect()
}

#[test]
fn nothing_moves_until_something_does() {
    let mut s = tail(3);
    let root = bone(&s, "Tail0");
    let mut a = Animation::default();
    a.set_key(bone(&s, "Body"), 0, tilt(30.0));
    a.apply(&mut s, 0.0);
    let before: Vec<Xf> = s.bones.iter().map(|b| b.frame).collect();
    modifiers::add_spring(&mut s, root);
    baked(&mut s, &a);
    for frame in [0, 7, 60, 120] {
        a.apply(&mut s, frame as f32);
        for (b, was) in s.bones.iter().zip(&before) {
            assert!(b.frame.pos.distance(was.pos) < 1e-3, "{} moved {} on frame {frame}", b.name, b.frame.pos.distance(was.pos));
        }
    }
}

#[test]
fn a_tail_lags_goes_past_and_settles() {
    let mut s = tail(3);
    let root = bone(&s, "Tail0");
    modifiers::add_spring(&mut s, root);
    let a = tipping(&s);
    let off = swings(&mut s, &a, root);
    assert!(off[..=10].iter().all(|d| d.abs() < 0.1), "still until the body moves: {:?}", &off[..=10]);
    let behind = off.iter().copied().fold(0.0, f32::min);
    let past = off.iter().copied().fold(0.0, f32::max);
    assert!(behind < -15.0, "it only fell {behind} degrees behind");
    assert!(past > 3.0, "it never went past: {past}");
    assert!(off[16] < -15.0, "it's behind just as the body stops: {}", off[16]);
    assert!(off[100..].iter().all(|d| d.abs() < 0.5), "it settles: {:?}", &off[100..]);
}

#[test]
fn a_whole_chain_whips_and_never_comes_apart() {
    let mut s = tail(4);
    let chain: Vec<BoneId> = (0..4).map(|i| bone(&s, &format!("Tail{i}"))).collect();
    modifiers::add_spring(&mut s, chain[0]);
    assert_eq!(spring_bones(&s, chain[0]), chain);
    let a = tipping(&s);
    baked(&mut s, &a);
    let mut tip_behind = 0.0_f32;
    for frame in 0..=120 {
        a.apply(&mut s, frame as f32);
        for pair in chain.windows(2) {
            let apart = s.bones[pair[0]].head().distance(s.bones[pair[1]].head());
            assert!((apart - 1.0).abs() < 1e-3, "the joints are {apart} apart on frame {frame}");
        }
        let turn = |b: BoneId| (s.bones[b].tail() - s.bones[b].head()).normalize();
        tip_behind = tip_behind.max(turn(chain[0]).angle_between(turn(chain[3])));
    }
    assert!(tip_behind > 0.3, "the tip trails the top of the tail: {tip_behind}");
}

#[test]
fn a_loop_comes_round_to_where_it_began() {
    let mut s = tail(3);
    let (body, root, tip) = (bone(&s, "Body"), bone(&s, "Tail0"), bone(&s, "Tail2"));
    modifiers::add_spring(&mut s, root);
    let mut a = Animation { end: 20, default_easing: linear(), ..Default::default() };
    for (frame, degrees) in [(0, 0.0), (5, 30.0), (15, -30.0), (20, 0.0)] {
        a.set_key(body, frame, tilt(degrees));
    }
    let off = swings(&mut s, &a, tip);
    assert!(off[0].abs() > 2.0, "it's already swinging on the first frame: {}", off[0]);
    assert!((off[0] - off[20]).abs() < 0.1, "{} then {}", off[0], off[20]);
    // And at the speed it left off with, or it would hitch every time round.
    let (leaving, starting) = (off[20] - off[19], off[1] - off[0]);
    assert!((leaving - starting).abs() < 0.35 * leaving.abs().max(1.0) + 1.0, "{leaving} a frame, then {starting}");

    a.looping = false;
    let off = swings(&mut s, &a, tip);
    assert!(off[0].abs() < 0.01, "one that plays once starts still: {}", off[0]);
}

#[test]
fn a_loop_that_jumps_back_doesnt_kick() {
    let mut s = tail(1);
    let (body, root) = (bone(&s, "Body"), bone(&s, "Tail0"));
    modifiers::add_spring(&mut s, root);
    let mut a = Animation { end: 60, default_easing: linear(), ..Default::default() };
    // Tips over early and stays there, so by the end the tail hangs still again.
    a.set_key(body, 0, Xf::IDENTITY);
    a.set_key(body, 3, tilt(90.0));
    let off = swings(&mut s, &a, root);
    assert!(off[0].abs() < 1.0, "the jump back to the first pose isn't a swing: {}", off[0]);
}

#[test]
fn a_loop_thats_hardly_damped_still_runs_into_its_start() {
    let mut s = tail(2);
    let (body, root, tip) = (bone(&s, "Body"), bone(&s, "Tail0"), bone(&s, "Tail1"));
    modifiers::add_spring(&mut s, root);
    set(&mut s, |spring| spring.damping = 0.0);
    let mut a = Animation { end: 13, default_easing: linear(), ..Default::default() };
    for (frame, degrees) in [(0, 0.0), (4, 12.0), (9, -12.0), (13, 0.0)] {
        a.set_key(body, frame, tilt(degrees));
    }
    let off = swings(&mut s, &a, tip);
    assert!((off[0] - off[13]).abs() < 0.1, "{} then {}", off[0], off[13]);
    let biggest = off.windows(2).map(|pair| (pair[1] - pair[0]).abs()).fold(0.0, f32::max);
    assert!(((off[13] - off[12]) - (off[1] - off[0])).abs() < biggest * 0.6, "{off:?}");
}

#[test]
fn one_that_plays_once_starts_out_hanging_still() {
    let mut s = tail(3);
    let (body, root) = (bone(&s, "Body"), bone(&s, "Tail0"));
    modifiers::add_spring(&mut s, root);
    set(&mut s, |spring| spring.gravity = 100.0);
    let mut a = Animation { looping: false, end: 40, ..Default::default() };
    a.set_key(body, 0, tilt(50.0));
    let off = swings(&mut s, &a, root);
    assert!(off[0] < -5.0, "gravity pulls it down from the first frame: {}", off[0]);
    assert!(off.iter().all(|d| (d - off[0]).abs() < 0.2), "and it's done falling by then: {off:?}");
}

#[test]
fn a_tail_swings_as_quickly_however_many_bones_its_made_of() {
    for links in [1, 2, 5, 12] {
        let mut s = tail(links);
        let (body, root) = (bone(&s, "Body"), bone(&s, "Tail0"));
        modifiers::add_spring(&mut s, root);
        set(&mut s, |spring| spring.damping = 0.05);
        let mut a = Animation { looping: false, fps: 60.0, end: 240, default_easing: linear(), ..Default::default() };
        a.set_key(body, 0, Xf::IDENTITY);
        a.set_key(body, 1, tilt(2.0));
        let tip = bone(&s, &format!("Tail{}", links - 1));
        let off = swings(&mut s, &a, tip);
        // Half Stiffness is two swings a second, and each goes through the middle twice.
        let through: Vec<usize> = (60..240).filter(|f| off[*f].signum() != off[f + 1].signum()).collect();
        let swing = (through[through.len() - 1] - through[0]) as f32 / (through.len() - 1) as f32 * 2.0 / 60.0;
        assert!((swing - 0.5).abs() < 0.03, "{links} bones take {swing} seconds");
    }
}

#[test]
fn skin_isnt_wrung_when_the_body_spins_round() {
    let mut s = tail(3);
    let (body, root) = (bone(&s, "Body"), bone(&s, "Tail0"));
    modifiers::add_spring(&mut s, root);
    let mut a = Animation { looping: false, default_easing: linear(), ..Default::default() };
    let spun = |degrees: f32| Xf::new(Quat::from_rotation_y(degrees.to_radians()), Vec3::ZERO);
    for (frame, degrees) in [(0, 0.0), (4, 80.0), (8, 160.0)] {
        a.set_key(body, frame, spun(degrees));
    }
    baked(&mut s, &a);
    for frame in 0..=30 {
        a.apply(&mut s, frame as f32);
        let b = &s.bones[root];
        let turned = (b.base.rot.inverse() * b.frame.rot).to_scaled_axis();
        assert!(turned.length() < 0.05, "it turned {turned} on frame {frame}");
    }
}

#[test]
fn stiffness_and_damping_do_what_they_say() {
    let spread = |stiffness: f32, damping: f32| {
        let mut s = tail(1);
        let root = bone(&s, "Tail0");
        modifiers::add_spring(&mut s, root);
        set(&mut s, |spring| (spring.stiffness, spring.damping) = (stiffness, damping));
        let a = tipping(&s);
        let off = swings(&mut s, &a, root);
        (off.iter().copied().fold(0.0, f32::min), off.iter().copied().fold(0.0, f32::max))
    };
    let (soft, stiff) = (spread(0.4, 0.3), spread(0.9, 0.3));
    assert!(stiff.0.abs() < soft.0.abs() * 0.5, "stiffer lags less: {} against {}", stiff.0, soft.0);
    let (loose, damped) = (spread(0.5, 0.05), spread(0.5, 1.0));
    assert!(damped.1 < 1.0, "fully damped it hardly goes past: {}", damped.1);
    assert!(loose.1 > 15.0, "hardly damped it goes well past: {}", loose.1);
}

#[test]
fn gravity_hangs_a_loose_tail_straight_down() {
    let mut s = tail(3);
    let (body, root, tip) = (bone(&s, "Body"), bone(&s, "Tail0"), bone(&s, "Tail2"));
    modifiers::add_spring(&mut s, root);
    set(&mut s, |spring| *spring = Spring { stiffness: 0.0, damping: 0.3, gravity: 196.2 });
    let mut a = Animation { looping: false, end: 240, ..Default::default() };
    a.set_key(body, 0, tilt(70.0));
    baked(&mut s, &a);
    a.apply(&mut s, 240.0);
    for b in [root, tip] {
        let way = (s.bones[b].tail() - s.bones[b].head()).normalize();
        assert!(way.angle_between(Vec3::NEG_Y) < 0.02, "{} points {way}", s.bones[b].name);
    }
}

#[test]
fn it_swings_the_same_at_any_frame_rate() {
    let at_rate = |fps: f32| {
        let mut s = tail(2);
        let (body, root, end) = (bone(&s, "Body"), bone(&s, "Tail0"), bone(&s, "Tail1"));
        modifiers::add_spring(&mut s, root);
        let frames = |seconds: f32| (seconds * fps).round() as i32;
        let mut a = Animation { looping: false, fps, end: frames(2.0), default_easing: linear(), ..Default::default() };
        a.set_key(body, 0, Xf::IDENTITY);
        a.set_key(body, frames(0.5), tilt(60.0));
        let off = swings(&mut s, &a, end);
        [0.25, 0.5, 0.75, 1.0, 1.5].map(|t| off[frames(t) as usize])
    };
    let (slow, fast) = (at_rate(24.0), at_rate(120.0));
    for (a, b) in slow.iter().zip(&fast) {
        assert!((a - b).abs() < 1.0, "{slow:?} at 24 against {fast:?} at 120");
    }
}

#[test]
fn influence_fades_it_and_hiding_it_turns_it_off() {
    let mut s = tail(2);
    let root = bone(&s, "Tail0");
    modifiers::add_spring(&mut s, root);
    let a = tipping(&s);
    let full = swings(&mut s, &a, root)[16];
    s.bones[root].value = 0.5;
    let half = swings(&mut s, &a, root)[16];
    assert!((half - full * 0.5).abs() < 0.5, "{half} is half of {full}");
    s.bones[root].value = 1.0;
    s.modifiers[0].enabled = false;
    assert!(swings(&mut s, &a, root)[16].abs() < 1e-2);
}

#[test]
fn a_bone_with_its_own_spring_keeps_its_own_settings() {
    let mut s = tail(4);
    let chain: Vec<BoneId> = (0..4).map(|i| bone(&s, &format!("Tail{i}"))).collect();
    modifiers::add_spring(&mut s, chain[0]);
    modifiers::add_spring(&mut s, chain[2]);
    assert_eq!(spring_bones(&s, chain[0]), chain[..2]);
    assert_eq!(spring_bones(&s, chain[2]), chain[2..]);
    let stiffen = |s: &mut Scene, owner: BoneId| {
        for m in s.modifiers.iter_mut().filter(|m| m.bone == owner) {
            m.kind = ModifierKind::Spring(Spring { stiffness: 1.0, damping: 1.0, gravity: 0.0 });
        }
    };
    let a = tipping(&s);
    let loose = swings(&mut s, &a, chain[3]).into_iter().map(f32::abs).fold(0.0, f32::max);
    stiffen(&mut s, chain[2]);
    baked(&mut s, &a);
    let mut bent = 0.0_f32;
    for frame in 0..=120 {
        a.apply(&mut s, frame as f32);
        let way = |b: BoneId| (s.bones[b].tail() - s.bones[b].head()).normalize();
        bent = bent.max(way(chain[1]).angle_between(way(chain[3])).to_degrees());
    }
    assert!(loose > 20.0 && bent < loose * 0.6, "the stiff end follows the loose top: bent {bent}, loose {loose}");
}

#[test]
fn a_hat_hardly_tips_and_a_cape_flies() {
    // Two blocks the same size on a body that slides sideways: one held by its middle, as a
    // hat is, and one by its top edge, as a cape is.
    let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
    let root = dom.root_ref();
    let model = dom.insert(root, InstanceBuilder::new("Model").with_name("Rig"));
    let part = |name: &str, position: CFrame, size: Vector3| InstanceBuilder::new("Part").with_name(name).with_property("CFrame", position).with_property("Size", size);
    let base = dom.insert(model, part("HumanoidRootPart", at(0.0, 10.0, 0.0), Vector3::new(2.0, 2.0, 1.0)));
    let body = dom.insert(model, part("Torso", at(0.0, 10.0, 0.0), Vector3::new(2.0, 2.0, 1.0)));
    let hat = dom.insert(model, part("Hat", at(0.0, 12.0, 0.0), Vector3::new(1.0, 1.0, 1.0)));
    let cape = dom.insert(model, part("Cape", at(0.0, 9.5, 1.0), Vector3::new(2.0, 3.0, 0.2)));
    for (name, from, to, c0, c1) in [
        ("Root", base, body, at(0.0, 0.0, 0.0), at(0.0, 0.0, 0.0)),
        ("HatJoint", body, hat, at(0.0, 2.0, 0.0), at(0.0, 0.0, 0.0)),
        ("CapeJoint", body, cape, at(0.0, 1.0, 1.0), at(0.0, 1.5, 0.0)),
    ] {
        let joint = InstanceBuilder::new("Motor6D").with_name(name).with_property("C0", c0).with_property("C1", c1);
        let joint = joint.with_property("Part0", from).with_property("Part1", to);
        dom.insert(from, joint);
    }
    let mut s = import_dom(&dom, "rig.rbxm").unwrap().scene;
    s.evaluate();
    let (torso, hat, cape) = (bone(&s, "Root"), bone(&s, "HatJoint"), bone(&s, "CapeJoint"));
    modifiers::add_spring(&mut s, hat);
    modifiers::add_spring(&mut s, cape);
    let mut a = Animation { looping: false, default_easing: linear(), ..Default::default() };
    a.set_key(torso, 10, Xf::IDENTITY);
    a.set_key(torso, 16, Xf::new(Quat::IDENTITY, Vec3::new(3.0, 0.0, 0.0)));
    let most = |s: &mut Scene, b: BoneId| swings(s, &a, b).into_iter().map(f32::abs).fold(0.0, f32::max);
    let (hat, cape) = (most(&mut s, hat), most(&mut s, cape));
    assert!(hat < 12.0 && cape > 30.0, "the hat tips {hat} degrees and the cape {cape}");
}

#[test]
fn posing_a_swinging_bone_by_hand_lands_where_its_put() {
    let mut s = tail(2);
    let root = bone(&s, "Tail0");
    modifiers::add_spring(&mut s, root);
    let a = tipping(&s);
    baked(&mut s, &a);
    a.apply(&mut s, 16.0);
    let shown = s.bones[root].frame;
    assert!(shown.rot.angle_between(s.bones[root].base.rot) > 0.2, "it's mid-swing");
    s.set_bone_frame(root, shown);
    assert!(s.bones[root].frame.rot.angle_between(shown.rot) < 1e-3, "putting it where it is doesn't move it");
    assert!(s.bones[root].pose.rot.angle_between(Quat::IDENTITY) < 1e-3, "or leave the swing in its pose");
    let wanted = Xf::new(Quat::from_rotation_x(0.4) * shown.rot, shown.pos);
    s.set_bone_frame(root, wanted);
    assert!(s.bones[root].frame.rot.angle_between(wanted.rot) < 1e-3);
}

#[test]
fn bake_to_keys_plays_the_same_with_no_spring() {
    let mut s = tail(3);
    let root = bone(&s, "Tail0");
    modifiers::add_spring(&mut s, root);
    let mut a = tipping(&s);
    a.end = 60;
    baked(&mut s, &a);
    let frames = |s: &mut Scene, a: &Animation| -> Vec<Vec<Xf>> {
        (0..=60)
            .map(|f| {
                a.apply(s, f as f32);
                s.bones.iter().map(|b| b.frame).collect()
            })
            .collect()
    };
    let before = frames(&mut s, &a);
    posing::bake(&mut s, &mut a, &[0]);
    assert!(s.modifiers.is_empty());
    let after = frames(&mut s, &a);
    for (frame, (b, n)) in before.iter().zip(&after).enumerate() {
        for (x, y) in b.iter().zip(n) {
            assert!(x.pos.distance(y.pos) < 1e-3 && x.rot.angle_between(y.rot) < 2e-3, "frame {frame} changed");
        }
    }
}

#[test]
fn an_export_carries_the_swing() {
    let mut s = sample("R15Rig.rbxm");
    let (waist, elbow) = (bone(&s, "Waist"), bone(&s, "RightElbow"));
    modifiers::add_spring(&mut s, elbow);
    let mut a = Animation { end: 30, looping: false, default_easing: linear(), ..Default::default() };
    a.set_key(waist, 0, Xf::IDENTITY);
    a.set_key(waist, 6, Xf::new(Quat::from_rotation_x(1.0), Vec3::ZERO));
    let dom = export::keyframe_sequence(&s, &a, s.bones[elbow].rig).unwrap();
    let poses: Vec<CFrame> = dom
        .descendants()
        .filter(|i| i.class == "Pose" && i.name == "RightLowerArm")
        .map(|i| match i.properties.iter().find(|(name, _)| name.as_str() == "CFrame") {
            Some((_, rbx_types::Variant::CFrame(cf))) => *cf,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(poses.len(), 31);
    let turned = |cf: &CFrame| Xf::from_cframe(cf).rot.angle_between(Quat::IDENTITY);
    assert!(poses.iter().map(turned).fold(0.0, f32::max) > 0.1, "the elbow swings in the file too");
    assert!(turned(&poses[0]) < 1e-3);
}

#[test]
fn a_spring_survives_a_save() {
    let mut s = tail(2);
    let root = bone(&s, "Tail0");
    modifiers::add_spring(&mut s, root);
    set(&mut s, |spring| *spring = Spring { stiffness: 0.8, damping: 0.1, gravity: 12.0 });
    let a = tipping(&s);
    let view = kaye::project::View { frame: 0.0, target: Vec3::ZERO, yaw: 0.0, pitch: 0.0, roll: 0.0, dist: 10.0, ortho: false, floor_y: 0.0, camera: None, preview: false, through: false, motion_paths: Vec::new(), references: Vec::new() };
    let path = std::env::temp_dir().join(format!("kaye-springs-{}.kaye", std::process::id()));
    kaye::project::save(&path, &s, &a, &view).unwrap();
    let mut opened = kaye::project::load(&path).unwrap();
    std::fs::remove_file(&path).ok();
    assert_eq!(opened.scene.modifiers, s.modifiers);
    assert_eq!(swings(&mut opened.scene, &opened.animation, root), swings(&mut s, &a, root));
}

#[test]
fn what_hangs_from_something_falling_swings_too() {
    let mut s = tail(2);
    let (body, root) = (bone(&s, "Body"), bone(&s, "Tail0"));
    modifiers::add_ragdoll(&mut s, body);
    if let ModifierKind::Ragdoll(ragdoll) = &mut s.modifiers[0].kind {
        ragdoll.affects_body = true;
    }
    modifiers::add_spring(&mut s, root);
    let far = s.add_shape(PartShape::Block, Xf::new(Quat::IDENTITY, Vec3::new(0.0, -50.0, 0.0)), Vec3::ONE);
    assert_ne!(s.bones[far].rig, s.bones[root].rig);
    s.dynamics.floor = 0.0;
    let mut a = Animation { looping: false, ..Default::default() };
    a.set_key(body, 0, tilt(80.0));
    baked(&mut s, &a);
    let mut most = 0.0_f32;
    for frame in 0..=60 {
        a.apply(&mut s, frame as f32);
        let b = &s.bones[root];
        most = most.max((b.base * b.pose).rot.angle_between(b.frame.rot));
    }
    assert!(most > 0.1, "only {most}");
}
