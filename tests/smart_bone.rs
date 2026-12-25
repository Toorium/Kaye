//! Smart Bone: hair that forks, wind, something to point at, and staying out of the body.

use std::path::Path;
use std::time::Instant;

use glam::{Quat, Vec3};
use kaye::animation::{Animation, EaseStyle, Easing};
use kaye::import::{import_dom, import_file};
use kaye::math::Xf;
use kaye::modifiers::{self, ModifierKind};
use kaye::movers::{self, Does, Mover, SMART, SmartBone};
use kaye::scene::{BoneId, Scene};
use kaye::{dynamics, posing};
use rbx_dom_weak::{InstanceBuilder, WeakDom};
use rbx_types::{CFrame, Matrix3, Vector3};

fn at(x: f32, y: f32, z: f32) -> CFrame {
    CFrame::new(Vector3::new(x, y, z), Matrix3::identity())
}

/// A head on a body, with `strands` strands of three bones hanging from it. The first forks in
/// two at its end.
fn hair(strands: usize) -> Scene {
    let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
    let root = dom.root_ref();
    let model = dom.insert(root, InstanceBuilder::new("Model").with_name("Hair"));
    let mesh = InstanceBuilder::new("MeshPart").with_name("Mesh").with_property("CFrame", at(0.0, 10.0, 0.0)).with_property("Size", Vector3::new(1.0, 1.0, 1.0));
    let mesh = dom.insert(model, mesh);
    let body = dom.insert(mesh, InstanceBuilder::new("Bone").with_name("Body"));
    let head = dom.insert(body, InstanceBuilder::new("Bone").with_name("Head").with_property("CFrame", at(0.0, 1.0, 0.0)));
    for strand in 0..strands {
        let mut parent = head;
        for link in 0..3 {
            let place = if link == 0 { at(2.0 + strand as f32, 0.0, 0.0) } else { at(0.0, -1.0, 0.0) };
            parent = dom.insert(parent, InstanceBuilder::new("Bone").with_name(format!("S{strand}L{link}")).with_property("CFrame", place));
        }
        if strand == 0 {
            for side in ["Left", "Right"] {
                let place = at(if side == "Left" { -0.5 } else { 0.5 }, -1.0, 0.0);
                let fork = dom.insert(parent, InstanceBuilder::new("Bone").with_name(side).with_property("CFrame", place));
                dom.insert(fork, InstanceBuilder::new("Bone").with_name(format!("{side}Tip")).with_property("CFrame", at(0.0, -1.0, 0.0)));
            }
        }
    }
    let mut scene = import_dom(&dom, "hair.rbxm").unwrap().scene;
    scene.evaluate();
    scene
}

fn r15() -> Scene {
    let mut scene = import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join("R15Rig.rbxm")).unwrap().scene;
    scene.evaluate();
    scene
}

fn bone(scene: &Scene, name: &str) -> BoneId {
    scene.bones.iter().position(|b| b.name == name).unwrap_or_else(|| panic!("no bone {name}"))
}

fn set(scene: &mut Scene, change: impl Fn(&mut SmartBone)) {
    for modifier in &mut scene.modifiers {
        if let ModifierKind::Mover(Mover { does: Does::Smart(smart), .. }) = &mut modifier.kind {
            change(smart);
        }
    }
}

fn smart(scene: &Scene) -> SmartBone {
    scene.modifiers.iter().find_map(|m| if let ModifierKind::Mover(Mover { does: Does::Smart(s), .. }) = m.kind { Some(s) } else { None }).unwrap()
}

fn moved(x: f32, degrees: f32) -> Xf {
    Xf::new(Quat::from_rotation_z(degrees.to_radians()), Vec3::X * x)
}

/// Goes along and tips over in a fifth of a second, then stays there.
fn going(scene: &Scene) -> Animation {
    let mut a = still();
    let body = bone(scene, "Body");
    a.set_key(body, 10, Xf::IDENTITY);
    a.set_key(body, 16, moved(3.0, 50.0));
    a
}

fn still() -> Animation {
    Animation { looping: false, default_easing: Easing { style: EaseStyle::Linear, ..Default::default() }, ..Default::default() }
}

fn bake(scene: &mut Scene, animation: &Animation) {
    let physics = dynamics::bake(scene, animation);
    scene.dynamics.set_baked(physics);
}

fn show(scene: &mut Scene, animation: &Animation, frame: i32) {
    animation.apply(scene, frame as f32);
}

/// The turn on top of a bone's pose.
fn swing(scene: &Scene, bone: BoneId) -> Quat {
    let b = &scene.bones[bone];
    (b.pose.rot.inverse() * b.solved.rot).normalize()
}

/// How far a bone is turned from its keys on a frame, in degrees.
fn turned(scene: &mut Scene, animation: &Animation, bone: BoneId, frame: i32) -> f32 {
    show(scene, animation, frame);
    swing(scene, bone).angle_between(Quat::IDENTITY).to_degrees()
}

#[test]
fn one_on_a_head_swings_every_strand_through_its_forks() {
    let mut s = hair(3);
    let head = bone(&s, "Head");
    movers::add(&mut s, head, SMART);
    assert!(smart(&s).hold, "a head carries its hair and stays as it's posed");
    let mut driven: Vec<String> = modifiers::driven_bones(&s, 0).iter().map(|b| s.bones[*b].name.clone()).collect();
    driven.sort();
    assert_eq!(driven.len(), 3 * 3 + 4, "{driven:?}");
    assert!(!driven.contains(&"Head".to_string()));
    let a = going(&s);
    bake(&mut s, &a);
    for name in ["S0L0", "S1L0", "S2L2", "LeftTip", "RightTip"] {
        let b = bone(&s, name);
        assert!(turned(&mut s, &a, b, 9) < 0.1, "{name} is still until the body goes");
        let most = (10..40).map(|f| turned(&mut s, &a, b, f)).fold(0.0, f32::max);
        assert!(most > 5.0, "{name} only swung {most}");
        assert!(turned(&mut s, &a, b, 120) < 1.0, "{name} settles");
    }
    assert!(turned(&mut s, &a, head, 16) < 1e-3);
    // A fork never comes off.
    for frame in 0..60 {
        show(&mut s, &a, frame);
        let apart = s.bones[bone(&s, "Left")].head().distance(s.bones[bone(&s, "S0L2")].head());
        assert!((apart - 1.25f32.sqrt()).abs() < 1e-3, "{apart} on frame {frame}");
    }
}

#[test]
fn without_inertia_it_goes_along_with_the_body() {
    let swung = |inertia: f32| {
        let mut s = hair(1);
        let root = bone(&s, "S0L0");
        movers::add(&mut s, root, SMART);
        set(&mut s, |b| b.inertia = inertia);
        let a = going(&s);
        bake(&mut s, &a);
        (10..60).map(|f| turned(&mut s, &a, root, f)).fold(0.0, f32::max)
    };
    let (none, half, all) = (swung(0.0), swung(0.5), swung(1.0));
    assert!(none < 0.5, "it still swung {none}");
    assert!(half > none + 3.0 && all > half + 3.0, "{none} {half} {all}");
}

#[test]
fn it_points_at_its_target_by_the_shortest_turn() {
    let mut s = hair(2);
    let (root, target) = (bone(&s, "S1L0"), bone(&s, "S0L0"));
    movers::add(&mut s, root, SMART);
    set(&mut s, |b| b.collides = false);
    movers::set_target(&mut s, 0, Some(target));
    let a = still();
    bake(&mut s, &a);
    show(&mut s, &a, 60);
    let (from, to) = (s.bones[root].head(), s.bones[target].head());
    let way = (s.bones[root].tail() - from).normalize();
    assert!(way.angle_between(to - from) < 0.02, "it points {way}");
    // It turned about the one axis that takes it there, with no roll.
    let axis = s.bones[root].frame.rot * swing(&s, root).to_scaled_axis();
    assert!(axis.dot(way).abs() < 0.02 * axis.length(), "{axis}");
}

#[test]
fn a_target_that_hangs_from_it_isnt_offered() {
    let s = hair(1);
    let targets = movers::targets_for(&s, bone(&s, "S0L0"));
    assert!(targets.contains(&bone(&s, "Head")) && !targets.contains(&bone(&s, "LeftTip")));
}

#[test]
fn wind_leans_it_and_gusts_loop_without_a_hitch() {
    let mut s = hair(2);
    let head = bone(&s, "Head");
    movers::add(&mut s, head, SMART);
    set(&mut s, |b| (b.wind, b.gusts) = (60.0, 0.0));
    let tip = bone(&s, "S1L2");
    let a = Animation { end: 45, ..still() };
    bake(&mut s, &a);
    let steady: Vec<Vec3> = (0..=45).map(|f| { show(&mut s, &a, f); s.bones[tip].tail() }).collect();
    let mut calm = hair(2);
    show(&mut calm, &a, 0);
    let leaned = steady[0] - calm.bones[tip].tail();
    assert!(leaned.length() > 0.2, "{leaned}");
    assert!(steady.iter().all(|p| p.distance(steady[0]) < 0.02), "a steady wind holds it still");

    set(&mut s, |b| b.gusts = 1.0);
    let a = Animation { looping: true, ..a };
    bake(&mut s, &a);
    let way: Vec<Vec3> = (0..=45).map(|f| { show(&mut s, &a, f); s.bones[tip].tail() }).collect();
    let far = way.iter().map(|p| p.distance(way[0])).fold(0.0, f32::max);
    assert!(far > 0.1, "gusts move it: {far}");
    assert!(way[45].distance(way[0]) < 0.01, "and it ends where it began: {}", way[45].distance(way[0]));
    let quickest = way.windows(2).map(|w| w[1].distance(w[0])).fold(0.0, f32::max);
    assert!(((way[45] - way[44]) - (way[1] - way[0])).length() < quickest * 0.6);
}

/// How deep an arm is in the torso, going by its elbow and wrist.
fn into_torso(s: &Scene) -> f32 {
    let torso = s.parts.iter().find(|p| p.name == "UpperTorso").unwrap();
    ["LeftElbow", "LeftWrist"]
        .iter()
        .map(|name| {
            let p = torso.world.inverse().point(s.bones[bone(s, name)].head());
            (torso.size * 0.5 - p.abs()).min_element().max(0.0)
        })
        .fold(0.0, f32::max)
}

#[test]
fn it_stays_out_of_the_body() {
    let deepest = |collides: bool| {
        let mut s = r15();
        let arm = bone(&s, "LeftShoulder");
        movers::add(&mut s, arm, SMART);
        // Blown hard toward the body it hangs beside.
        set(&mut s, |b| (b.collides, b.wind, b.gusts, b.stiffness, b.wind_direction, b.thickness) = (collides, 150.0, 0.0, 0.2, 90.0, 0.2));
        let a = Animation { end: 60, ..still() };
        bake(&mut s, &a);
        (0..=60).map(|f| { show(&mut s, &a, f); into_torso(&s) }).fold(0.0, f32::max)
    };
    let (through, out) = (deepest(false), deepest(true));
    assert!(through > 0.2, "the wind blows it in: {through}");
    assert!(out < 0.03, "it went {out} in");
}

#[test]
fn it_lies_on_the_floor() {
    let lowest = |collides: bool| {
        let mut s = hair(2);
        let root = bone(&s, "S1L0");
        movers::add(&mut s, root, SMART);
        // Sticks out level in its keys, and falls until the floor stops it.
        set(&mut s, |b| (b.collides, b.gravity, b.stiffness, b.damping) = (collides, 200.0, 0.02, 1.0));
        let from = s.bones[root].head().y;
        s.dynamics.floor = from - 1.5;
        let mut a = still();
        a.set_key(root, 0, moved(0.0, 90.0));
        bake(&mut s, &a);
        show(&mut s, &a, 90);
        ["S1L1", "S1L2"].map(|n| s.bones[bone(&s, n)].tail().y - s.dynamics.floor).into_iter().fold(f32::MAX, f32::min)
    };
    let (through, on) = (lowest(false), lowest(true));
    assert!(through < -0.5, "it hangs past the floor: {through}");
    assert!(on > -0.03, "it went {on} under");
}

#[test]
fn hair_already_against_the_body_isnt_pushed_away() {
    let mut s = r15();
    let arm = bone(&s, "LeftShoulder");
    movers::add(&mut s, arm, SMART);
    set(&mut s, |b| b.thickness = 1.0);
    let a = still();
    bake(&mut s, &a);
    assert!(turned(&mut s, &a, arm, 30) < 0.1);
}

#[test]
fn baking_it_to_keys_looks_the_same() {
    let mut s = hair(2);
    let head = bone(&s, "Head");
    movers::add(&mut s, head, SMART);
    set(&mut s, |b| b.wind = 40.0);
    let mut a = Animation { end: 40, ..going(&s) };
    bake(&mut s, &a);
    let spots = |s: &mut Scene, a: &Animation| -> Vec<Vec3> {
        (0..=40).step_by(5).flat_map(|f| { show(s, a, f); ["S0L0", "LeftTip", "S1L2"].map(|n| s.bones[bone(s, n)].tail()) }).collect()
    };
    let before = spots(&mut s, &a);
    posing::bake(&mut s, &mut a, &[0]);
    assert!(s.modifiers.is_empty());
    s.dynamics.set_baked(None);
    for (was, now) in before.iter().zip(spots(&mut s, &a)) {
        assert!(was.distance(now) < 0.01, "{was} became {now}");
    }
}

#[test]
fn a_strand_with_a_spring_of_its_own_keeps_it() {
    let mut s = hair(2);
    let (head, own) = (bone(&s, "Head"), bone(&s, "S1L0"));
    modifiers::add_spring(&mut s, own);
    movers::add(&mut s, head, SMART);
    let driven = modifiers::driven_bones(&s, 1);
    assert!(driven.contains(&bone(&s, "S0L0")) && !driven.contains(&own));
}

#[test]
fn a_full_head_of_hair_is_worked_out_quickly() {
    let mut s = hair(24);
    let head = bone(&s, "Head");
    movers::add(&mut s, head, SMART);
    set(&mut s, |b| b.wind = 40.0);
    let a = Animation { end: 120, looping: true, ..going(&s) };
    let began = Instant::now();
    bake(&mut s, &a);
    println!("76 bones over 4 seconds took {:?}", began.elapsed());
}
