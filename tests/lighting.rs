//! Lighting as an object: its settings, their keys, saving, and what a camera's export has of it.

use std::collections::HashSet;

use glam::{Quat, Vec3};
use kaye::accustomed::Lighting;
use kaye::animation::{Animation, EaseStyle, Easing};
use kaye::lighting::{self, Holds, LightSetting};
use kaye::math::Xf;
use kaye::scene::{BoneId, RigKind, Scene};
use kaye::{duplicate, export, modifiers, project};

fn plain(s: &Scene, frames: i32) -> Animation {
    let mut a = Animation { start: 0, end: frames, looping: false, default_easing: Easing { style: EaseStyle::Linear, ..Easing::default() }, ..Animation::default() };
    a.ensure_clips(s);
    a
}

fn lit() -> (Scene, Animation) {
    let mut s = Scene::default();
    lighting::add(&mut s);
    let a = plain(&s, 10);
    (s, a)
}

fn at(x: f32) -> Xf {
    Xf::new(Quat::IDENTITY, Vec3::X * x)
}

fn control(s: &Scene, setting: LightSetting) -> BoneId {
    lighting::find(s, setting).unwrap()
}

#[test]
fn it_starts_as_a_new_baseplate_and_theres_only_one() {
    let mut s = Scene::default();
    assert_eq!(lighting::of(&s), Lighting::default(), "before it's been opened as well");
    let object = lighting::add(&mut s);
    assert_eq!(lighting::add(&mut s), object);
    assert_eq!(s.rigs.iter().filter(|r| r.kind == RigKind::Lighting).count(), 1);
    assert_eq!(lighting::controls(&s).len(), LightSetting::ALL.len());
    assert_eq!(lighting::of(&s), Lighting::default());
}

#[test]
fn every_setting_reads_back_what_was_written() {
    let (mut s, mut a) = lit();
    let other = Lighting {
        clock_time: 6.25,
        latitude: 41.0,
        brightness: 1.5,
        exposure: -0.5,
        ambient: [1, 2, 3],
        outdoor_ambient: [4, 5, 6],
        color_shift_top: [7, 8, 9],
        color_shift_bottom: [10, 11, 12],
        environment_diffuse: 0.25,
        environment_specular: 0.5,
        global_shadows: false,
        shadow_softness: 0.75,
        atmosphere_density: 0.125,
        atmosphere_color: [200, 100, 50],
        sky: false,
        glow: false,
    };
    lighting::replace(&mut s, &mut a, &other);
    assert_eq!(lighting::of(&s), other);
    let names: HashSet<_> = LightSetting::ALL.iter().map(|s| s.label()).collect();
    assert_eq!(names.len(), LightSetting::ALL.len());
}

#[test]
fn each_setting_has_keys_of_its_own() {
    let (mut s, mut a) = lit();
    let (clock, ambient, shadows) = (control(&s, LightSetting::ClockTime), control(&s, LightSetting::Ambient), control(&s, LightSetting::GlobalShadows));
    a.set_key(clock, 0, at(6.0));
    a.set_key(clock, 10, at(18.0));
    a.set_key(ambient, 0, Xf::IDENTITY);
    a.set_key(ambient, 10, Xf::new(Quat::IDENTITY, Vec3::new(1.0, 0.5, 0.0)));
    a.set_key(shadows, 0, at(0.0));
    a.set_key(shadows, 10, at(1.0));
    a.apply(&mut s, 5.0);
    let now = lighting::of(&s);
    assert!((now.clock_time - 12.0).abs() < 1e-3);
    assert_eq!(now.ambient, [128, 64, 0]);
    assert_eq!(now.brightness, Lighting::default().brightness, "one that isn't keyed stays");
    a.apply(&mut s, 4.0);
    assert!(!lighting::of(&s).global_shadows, "a switch is on or off, and nothing between");
    a.apply(&mut s, 6.0);
    assert!(lighting::of(&s).global_shadows);
}

#[test]
fn a_curve_past_the_ends_stays_within_what_roblox_takes() {
    let (mut s, _) = lit();
    for (bone, setting) in lighting::controls(&s) {
        for wild in [1e6, -1e6] {
            s.bones[bone].pose.pos = Vec3::splat(wild);
            let shown = setting.within(s.bones[bone].pose.pos);
            match setting.holds() {
                Holds::Number { min, max, .. } => assert!((min..=max).contains(&shown.x)),
                _ => assert!(shown.min_element() >= 0.0 && shown.max_element() <= 1.0),
            }
        }
    }
}

#[test]
fn it_cant_be_deleted_or_copied() {
    let (mut s, a) = lit();
    let everything: Vec<BoneId> = (0..s.bones.len()).collect();
    assert!(modifiers::delete_bones(&mut s, &everything).is_empty());
    assert_eq!(lighting::controls(&s).len(), LightSetting::ALL.len());
    assert!(duplicate::copy(&s, &a, &[lighting::rig_of(&s).unwrap()]).is_empty());
}

#[test]
fn its_saved_and_only_then_needs_a_new_kaye() {
    let view = project::View { frame: 0.0, target: Vec3::ZERO, yaw: 0.0, pitch: 0.0, roll: 0.0, dist: 10.0, ortho: false, floor_y: 0.0, camera: None, preview: false, through: false, motion_paths: Vec::new(), references: Vec::new() };
    let folder = std::env::temp_dir().join(format!("kaye-lighting-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("lit.kaye");
    let version = |path: &std::path::Path| serde_json::from_slice::<serde_json::Value>(&std::fs::read(path).unwrap()).unwrap()["kaye_project"].as_u64();
    let s = Scene::default();
    project::save(&path, &s, &plain(&s, 10), &view).unwrap();
    assert_eq!(version(&path), Some(2));
    let (mut s, mut a) = lit();
    let clock = control(&s, LightSetting::ClockTime);
    a.set_key(clock, 0, at(3.0));
    a.apply(&mut s, 0.0);
    project::save(&path, &s, &a, &view).unwrap();
    assert_eq!(version(&path), Some(4));
    let mut back = project::load(&path).unwrap();
    back.animation.apply(&mut back.scene, 0.0);
    assert_eq!(lighting::of(&back.scene).clock_time, 3.0);
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn another_animation_leaves_the_settings_alone() {
    let (mut s, mut a) = lit();
    let (rig, brightness) = (lighting::rig_of(&s).unwrap(), control(&s, LightSetting::Brightness));
    s.bones[brightness].pose.pos.x = 7.0;
    a.rest_unkeyed(&mut s, rig);
    assert_eq!(lighting::of(&s).brightness, 7.0);
    lighting::replace(&mut s, &mut a, &Lighting::default());
    assert_eq!(lighting::of(&s).brightness, 3.0);
}

#[test]
fn a_camera_goes_out_with_the_light_thats_keyed() {
    let (mut s, _) = lit();
    let camera = s.add_camera(Xf::IDENTITY, 70.0);
    s.evaluate();
    let mut a = plain(&s, 10);
    let (clock, air) = (control(&s, LightSetting::ClockTime), control(&s, LightSetting::AtmosphereDensity));
    a.set_key(clock, 0, at(6.0));
    a.set_key(clock, 10, at(18.0));
    a.set_key(air, 0, at(0.5));
    let bytes = export::model_file(&s, &a, s.bones[camera].rig).unwrap();
    let dom = rbx_binary::from_reader(bytes.as_slice()).unwrap();
    let player = dom.descendants().find(|i| i.name == "CameraPlayer").expect("the light moves, even if the camera doesn't");
    let Some(rbx_types::Variant::String(source)) = player.properties.get(&ustr::ustr("Source")) else { panic!("no source") };
    assert!(source.contains(r#"{Class = "Lighting", Property = "ClockTime", Width = 1}"#));
    assert!(source.contains(r#"{Column = {Class = "Atmosphere", Property = "Density", Width = 1}, Values = {0.5}}"#));
    assert!(!source.contains(r#"Property = "ExposureCompensation""#), "a game keeps its own for the rest");
    mlua::Lua::new().load(source.replace("--!strict", "")).into_function().unwrap();
}
