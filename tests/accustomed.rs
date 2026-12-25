//! Accustomed's lighting: Roblox's own settings, its sun, and the lights in parts.

use glam::Vec3;
use kaye::accustomed::{Beam, Light, Lighting, MOST_LIGHTS, Placed, nearest};
use kaye::import::import_bytes;
use kaye::scene::Face;
use rbx_dom_weak::types::{CFrame, Color3, Matrix3, Variant, Vector3};
use rbx_dom_weak::{InstanceBuilder, WeakDom};

#[test]
fn the_sun_rises_crosses_and_sets() {
    let at = |clock_time: f32| Lighting { clock_time, ..Default::default() };
    let height = |hour: f32| at(hour).sun().y;
    assert!(height(12.0) > 0.85 && height(0.0) < -0.85);
    assert!(height(6.0).abs() < 0.01 && height(18.0).abs() < 0.01);
    assert!(at(9.0).sun().x > 0.5 && at(15.0).sun().x < -0.5, "it comes up on one side and goes down on the other");
    // Something always lights the scene from above, the moon when it's night.
    for hour in 0..48 {
        let (way, light) = at(hour as f32 * 0.5).main_light();
        assert!(way.y > -1e-3 && way.is_normalized() && light.is_finite() && light.min_element() >= 0.0, "at {hour}");
    }
    assert!(at(12.0).main_light().1.length() > at(0.0).main_light().1.length() * 4.0);
}

#[test]
fn a_places_lighting_is_read_and_what_it_leaves_out_is_the_services_own() {
    let light = InstanceBuilder::new("Lighting")
        .with_property("TimeOfDay", "17:30:00")
        .with_property("Brightness", 2.0f32)
        .with_property("OutdoorAmbient", Color3::new(1.0, 0.0, 0.5))
        .with_child(InstanceBuilder::new("Atmosphere").with_property("Density", 0.5f32));
    let dom = WeakDom::new(InstanceBuilder::new("DataModel").with_child(light));
    let read = Lighting::from_place(&dom).unwrap();
    assert_eq!((read.clock_time, read.brightness, read.outdoor_ambient, read.atmosphere_density), (17.5, 2.0, [255, 0, 128], 0.5));
    assert!(!read.glow && read.global_shadows && read.environment_diffuse == 0.0);
    assert!(Lighting::from_place(&WeakDom::new(InstanceBuilder::new("DataModel"))).is_none());
}

#[test]
fn lights_in_parts_come_in_and_shine_the_way_they_face() {
    let part = InstanceBuilder::new("Part")
        .with_property("CFrame", CFrame::new(Vector3::new(0.0, 0.0, 0.0), Matrix3::identity()))
        .with_property("Size", Vector3::new(4.0, 2.0, 6.0))
        .with_child(InstanceBuilder::new("SurfaceLight").with_property("Range", 12.0f32).with_property("Face", Variant::Enum(rbx_dom_weak::types::Enum::from_u32(1))))
        .with_child(InstanceBuilder::new("PointLight").with_property("Enabled", false));
    let dom = WeakDom::new(InstanceBuilder::new("DataModel").with_child(InstanceBuilder::new("Model").with_child(part)));
    let mut bytes = Vec::new();
    rbx_binary::to_writer(&mut bytes, &dom, dom.root().children()).unwrap();
    let scene = import_bytes(&bytes, "lamp").unwrap().scene;
    let lights = kaye::instances::lights(&scene);
    assert_eq!(lights.len(), 1, "one that's switched off doesn't shine");
    assert_eq!((lights[0].pos, lights[0].dir, lights[0].spread), (Vec3::Y, Vec3::Y, 3.0));

    // A project from before lights were objects has them in the part.
    let mut old = scene.clone();
    old.bones.clear();
    (old.rigs[0].bones, old.free_order) = (Vec::new(), Vec::new());
    old.rigs[0].model = None;
    old.parts[0].lights = vec![Light { beam: Beam::Surface(Face::Top), color: [1.0; 3], brightness: 1.0, range: 12.0, angle: 90.0, at: None }];
    kaye::instances::upgrade_lights(&mut old);
    old.evaluate();
    assert!(old.parts[0].lights.is_empty());
    assert_eq!(kaye::instances::lights(&old), lights);
}

#[test]
fn only_the_nearest_lights_are_kept() {
    let light = |x: f32| Placed { pos: Vec3::X * x, range: 8.0, color: Vec3::ONE, dir: Vec3::Y, cone: -1.0, spread: 0.0 };
    let kept = nearest((0..40).rev().map(|i| light(i as f32)).collect(), Vec3::ZERO);
    assert_eq!(kept.len(), MOST_LIGHTS);
    assert!(kept.iter().all(|l| l.pos.x < MOST_LIGHTS as f32));
}
