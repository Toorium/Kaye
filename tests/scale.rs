//! Scaling rigs, parts and shapes, and what a Rig export makes of it.

use std::path::Path;

use glam::{Quat, Vec3};
use kaye::animation::Animation;
use kaye::export;
use kaye::import::{import_bytes, import_file};
use kaye::math::Xf;
use kaye::modifiers;
use kaye::project::{self, View};
use kaye::scale::{self, Scaled};
use kaye::scene::{BoneId, MeshFit, PartShape, Scene};
use rbx_dom_weak::types::{Ref, Variant};

fn sample(name: &str) -> Scene {
    let mut scene = import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(name)).unwrap().scene;
    scene.evaluate();
    scene
}

fn bone(scene: &Scene, name: &str) -> BoneId {
    scene.bones.iter().position(|b| b.name == name).unwrap_or_else(|| panic!("no bone {name}"))
}

fn lowest(scene: &Scene) -> f32 {
    scene.bounds(Some(0)).unwrap().0.y
}

/// A rig that has been placed and turned, with keys that move as well as turn, an IK leg and
/// a held head.
fn worked_on(file: &str, foot: &str, arm: &str, root: &str) -> (Scene, Animation) {
    let mut scene = sample(file);
    scene.set_rig_placement(0, Xf::new(Quat::from_rotation_y(0.7), Vec3::new(4.0, 1.0, -3.0)));
    let (foot, arm, root) = (bone(&scene, foot), bone(&scene, arm), bone(&scene, root));
    let target = modifiers::add_ik(&mut scene, foot);
    let neck = bone(&scene, "Neck");
    modifiers::add_unparent(&mut scene, neck);
    let mut animation = Animation::default();
    animation.ensure_clips(&scene);
    animation.set_key(root, 0, Xf::IDENTITY);
    animation.set_key(root, 20, Xf::new(Quat::from_rotation_x(0.2), Vec3::new(0.3, -0.4, 0.1)));
    animation.set_key(arm, 0, Xf::IDENTITY);
    animation.set_key(arm, 20, Xf::new(Quat::from_rotation_z(1.0), Vec3::ZERO));
    animation.set_key(target, 0, Xf::IDENTITY);
    animation.set_key(target, 20, Xf::new(Quat::IDENTITY, Vec3::new(0.0, 0.6, -0.5)));
    // One that isn't showing scales as well.
    let second = animation.add_clip(0);
    animation.switch_clip(&mut scene, second);
    animation.set_key(root, 5, Xf::new(Quat::IDENTITY, Vec3::new(0.0, 0.5, 0.0)));
    animation.switch_clip(&mut scene, 0);
    animation.apply(&mut scene, 0.0);
    (scene, animation)
}

/// Every part of `big` is where `small`'s is, only further from the feet.
fn assert_scaled(small: &Scene, big: &Scene, by: f32, middle: Vec3) {
    for (a, b) in small.parts.iter().zip(&big.parts) {
        let at = middle + (a.world.pos - middle) * by;
        assert!(b.world.pos.distance(at) < 2e-3 * by.max(1.0), "{}: {} and not {at}", a.name, b.world.pos);
        assert!(b.world.rot.angle_between(a.world.rot) < 2e-3, "{}", a.name);
        assert!(b.size.distance(a.size * by) < 1e-3 * by.max(1.0), "{}", a.name);
    }
}

/// Where the feet are in the world, on a rig that hasn't been posed.
fn feet(scene: &Scene) -> Vec3 {
    let rest = scene.at_rest();
    let root = rest.parts.iter().find(|p| p.drive == kaye::scene::Drive::Root).unwrap().world.pos;
    Vec3::new(root.x, lowest(&rest), root.z)
}

#[test]
fn a_scaled_rig_does_everything_the_same_only_bigger() {
    for (file, foot, arm, root) in [("R15Rig.rbxm", "LeftAnkle", "RightShoulder", "Root"), ("R6Rig.rbxm", "Left Hip", "Right Shoulder", "RootJoint")] {
        for by in [2.5, 0.3] {
            let (mut small, mut keys) = worked_on(file, foot, arm, root);
            let (mut big, mut big_keys) = (small.clone(), keys.clone());
            let middle = feet(&small);
            scale::scale(&mut big, &mut big_keys, Scaled::Rig(0), Vec3::splat(by));
            assert!((lowest(&big.at_rest()) - middle.y).abs() < 1e-3, "it still stands on the floor");
            for clip in 0..2 {
                keys.switch_clip(&mut small, clip);
                big_keys.switch_clip(&mut big, clip);
                for frame in [0.0, 5.0, 11.5, 20.0] {
                    keys.apply(&mut small, frame);
                    big_keys.apply(&mut big, frame);
                    assert_scaled(&small, &big, by, middle);
                }
            }
        }
    }
}

#[test]
fn scaling_up_and_back_down_changes_nothing() {
    let (mut scene, mut animation) = worked_on("R15Rig.rbxm", "LeftAnkle", "RightShoulder", "Root");
    let (before, state, keys) = (scene.clone(), scene.rig_state(), animation.clone());
    scale::scale_rig(&mut scene, &mut animation, 0, 4.0);
    let there = scene.rig_state();
    scale::scale_rig(&mut scene, &mut animation, 0, 0.25);
    assert!((scene.rigs[0].scale - 1.0).abs() < 1e-6);
    assert_scaled(&before, &scene, 1.0, Vec3::ZERO);
    // Undo puts back exactly what was there, and redo what it was made into.
    scene.restore_rig_state(&there);
    assert_eq!(scene.rigs[0].scale, 4.0);
    scene.restore_rig_state(&state);
    keys.apply(&mut scene, 0.0);
    assert!(scene.parts.iter().zip(&before.parts).all(|(a, b)| a.size == b.size && a.world.approx_eq(b.world)));
}

#[test]
fn a_scaled_rig_exports_at_its_real_size() {
    for file in ["R15Rig.rbxm", "R6Rig.rbxm", "R6WithAccessories.rbxm"] {
        let mut scene = sample(file);
        scene.set_rig_placement(0, Xf::new(Quat::from_rotation_y(0.7), Vec3::new(4.0, 1.0, -3.0)));
        let mut animation = Animation::default();
        animation.ensure_clips(&scene);
        let was = rbx_binary::from_reader(export::model_file(&scene, &animation, 0).unwrap().as_slice()).unwrap();
        scale::scale_rig(&mut scene, &mut animation, 0, 1.5);
        let bytes = export::model_file(&scene, &animation, 0).unwrap();
        let back = import_bytes(&bytes, file).unwrap().scene;
        let mut back = back;
        back.evaluate();
        let rest = scene.at_rest();
        assert_eq!(back.parts.len(), rest.parts.len());
        for (a, b) in rest.parts.iter().zip(&back.parts) {
            assert_eq!(a.name, b.name);
            assert!(b.size.distance(a.size) < 1e-3, "{file} {}: {} and not {}", a.name, b.size, a.size);
            assert!(b.world.pos.distance(a.world.pos) < 2e-3, "{file} {}: {} and not {}", a.name, b.world.pos, a.world.pos);
            match (a.mesh_fit, b.mesh_fit) {
                (MeshFit::Scaled { scale: x, offset: p }, MeshFit::Scaled { scale: y, offset: q }) => assert!(x.distance(y) < 1e-4 && p.distance(q) < 1e-4, "{file} {}", a.name),
                (x, y) => assert_eq!(std::mem::discriminant(&x), std::mem::discriminant(&y)),
            }
        }
        // What Kaye has no use for is in proportion too, such as each weld's offsets.
        let now = rbx_binary::from_reader(bytes.as_slice()).unwrap();
        let find = |dom: &rbx_dom_weak::WeakDom| dom.descendants().map(|i| i.referent()).collect::<Vec<Ref>>();
        for (a, b) in find(&was).into_iter().zip(find(&now)) {
            let (a, b) = (was.get_by_ref(a).unwrap(), now.get_by_ref(b).unwrap());
            assert_eq!(a.name, b.name);
            for name in ["C0", "C1", "HipHeight"] {
                match (a.properties.get(&ustr::ustr(name)), b.properties.get(&ustr::ustr(name))) {
                    (Some(Variant::CFrame(x)), Some(Variant::CFrame(y))) => {
                        let (x, y) = (Vec3::new(x.position.x, x.position.y, x.position.z), Vec3::new(y.position.x, y.position.y, y.position.z));
                        assert!((x * 1.5).distance(y) < 2e-3, "{file} {} {name}: {x} became {y}", a.name);
                    }
                    (Some(Variant::Float32(x)), Some(Variant::Float32(y))) => assert!((x * 1.5 - y).abs() < 1e-3, "{file} {name}"),
                    _ => {}
                }
            }
        }
    }
}

#[test]
fn a_part_scales_along_its_own_sides_and_nothing_else_moves() {
    let mut scene = sample("R6WithAccessories.rbxm");
    let mut animation = Animation::default();
    animation.ensure_clips(&scene);
    let before = scene.clone();
    let arm = scene.parts.iter().position(|p| p.name == "Right Arm").unwrap();
    let hat = scene.parts.iter().position(|p| matches!(p.mesh_fit, MeshFit::Scaled { .. })).unwrap();
    scale::scale(&mut scene, &mut animation, Scaled::Part(arm), Vec3::new(1.0, 2.0, 1.0));
    scale::scale(&mut scene, &mut animation, Scaled::Part(hat), Vec3::splat(3.0));
    assert_eq!(scene.parts[arm].size, before.parts[arm].size * Vec3::new(1.0, 2.0, 1.0));
    assert!(scene.parts.iter().zip(&before.parts).all(|(a, b)| a.world.approx_eq(b.world)));
    let back = import_bytes(&export::model_file(&scene, &animation, 0).unwrap(), "rig").unwrap().scene;
    assert!(back.parts[arm].size.distance(scene.parts[arm].size) < 1e-4);
    let mesh = |scene: &Scene| if let MeshFit::Scaled { scale, .. } = scene.parts[hat].mesh_fit { scale } else { panic!() };
    assert!(mesh(&back).distance(mesh(&before) * 3.0) < 1e-3, "{} from {}", mesh(&back), mesh(&before));
}

#[test]
fn a_shape_scales_and_saves_and_sizes_stay_ones_roblox_has() {
    let mut scene = Scene::default();
    let block = scene.add_shape(PartShape::Block, Xf::IDENTITY, Vec3::splat(2.0));
    let part = scene.bones[block].part.unwrap();
    let mut animation = Animation::default();
    animation.ensure_clips(&scene);
    scale::scale(&mut scene, &mut animation, Scaled::Part(part), Vec3::new(0.5, 1.0, 1.0));
    assert_eq!(scene.parts[part].size, Vec3::new(1.0, 2.0, 2.0));
    for _ in 0..5 {
        scale::scale(&mut scene, &mut animation, Scaled::Part(part), Vec3::new(100.0, 0.01, 1.0));
    }
    assert_eq!(scene.parts[part].size, Vec3::new(2048.0, 0.05, 2.0));
}

#[test]
fn a_scaled_rig_is_saved_and_asks_for_a_kaye_that_knows_it() {
    let (mut scene, mut animation) = worked_on("R15Rig.rbxm", "LeftAnkle", "RightShoulder", "Root");
    let path = std::env::temp_dir().join(format!("kaye-scale-{}.kaye", std::process::id()));
    let view = View { frame: 0.0, target: Vec3::ZERO, yaw: 0.0, pitch: 0.0, roll: 0.0, dist: 10.0, ortho: false, floor_y: 0.0, camera: None, preview: false, through: false, motion_paths: Vec::new(), references: Vec::new() };
    let version = || serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap()["kaye_project"].as_u64().unwrap();
    project::save(&path, &scene, &animation, &view).unwrap();
    let plain = version();
    scale::scale_rig(&mut scene, &mut animation, 0, 1.25);
    project::save(&path, &scene, &animation, &view).unwrap();
    assert!(version() > plain);
    let back = project::load(&path);
    let _ = std::fs::remove_file(&path);
    let back = back.unwrap().scene;
    assert_eq!(back.rigs[0].scale, 1.25);
    assert_scaled(&scene, &back, 1.0, Vec3::ZERO);
}
