//! A camera's effects: their numbers, their keys, and how a camera goes out to Roblox with them.

use glam::{Quat, Vec3};
use kaye::animation::{Animation, EaseStyle, Easing, VALUE_CHANNEL};
use kaye::camera_effects::{self, CameraEffect, Look};
use kaye::math::Xf;
use kaye::modifiers;
use kaye::scene::{BoneId, Scene};
use kaye::export;
use rbx_dom_weak::{Instance, WeakDom};
use rbx_types::Variant;
use ustr::ustr;

fn filmed() -> (Scene, BoneId) {
    let mut s = Scene::default();
    let camera = s.add_camera(Xf::new(Quat::IDENTITY, Vec3::new(0.0, 5.0, 10.0)), 70.0);
    (s, camera)
}

fn plain(s: &Scene, frames: i32) -> Animation {
    let mut a = Animation { start: 0, end: frames, looping: false, default_easing: Easing { style: EaseStyle::Linear, ..Easing::default() }, ..Animation::default() };
    a.ensure_clips(s);
    a
}

#[test]
fn a_camera_with_none_leaves_the_picture_alone() {
    let (mut s, camera) = filmed();
    assert!(camera_effects::look(&s, camera).is_plain());
    let correction = camera_effects::add(&mut s, camera, CameraEffect::ColorCorrection);
    assert!(camera_effects::look(&s, camera).is_plain(), "it starts out changing nothing, as Roblox's does");
    assert_eq!(camera_effects::effects_of(&s, camera).count(), 2, "with a tint of its own");
    assert_eq!(camera_effects::remove(&mut s, correction).len(), 2);
    assert_eq!(camera_effects::effects_of(&s, camera).count(), 0);
}

#[test]
fn every_setting_has_a_number_of_its_own() {
    let (mut s, camera) = filmed();
    for effect in CameraEffect::ALL.into_iter().chain([CameraEffect::Tint]) {
        let mut taken: Vec<usize> = effect.settings().iter().map(|s| s.channel).collect();
        taken.dedup();
        assert_eq!(taken.len(), effect.settings().len());
        assert!(taken.iter().all(|c| *c < 3 || *c == VALUE_CHANNEL));
        let control = camera_effects::add(&mut s, camera, effect);
        assert_eq!(camera_effects::add(&mut s, camera, effect), control, "never two of one");
        for setting in effect.settings() {
            assert!((setting.min..=setting.max).contains(&setting.start));
            camera_effects::set_number(&mut s.bones[control], setting.channel, 1e9);
        }
        let shown = camera_effects::shown(&s, control, effect);
        assert!(shown.iter().zip(effect.settings()).all(|(n, s)| *n == s.max), "never past what Roblox takes");
    }
}

#[test]
fn effects_are_keyed_like_anything_else() {
    let (mut s, camera) = filmed();
    let blur = camera_effects::add(&mut s, camera, CameraEffect::Blur);
    let mut a = plain(&s, 10);
    a.set_key(blur, 0, Xf::IDENTITY);
    a.set_key(blur, 10, Xf::new(Quat::IDENTITY, Vec3::X * 20.0));
    a.apply(&mut s, 5.0);
    assert_eq!(camera_effects::look(&s, camera), Look { blur: 10.0, ..Look::default() });
}

#[test]
fn deleting_a_camera_takes_its_effects() {
    let (mut s, camera) = filmed();
    let blur = camera_effects::add(&mut s, camera, CameraEffect::Blur);
    let gone = modifiers::delete_bones(&mut s, &[camera]);
    assert!(gone.contains(&blur) && s.bones[blur].removed);
}

fn child<'a>(dom: &'a WeakDom, of: &Instance, name: &str) -> Option<&'a Instance> {
    of.children().iter().filter_map(|c| dom.get_by_ref(*c)).find(|i| i.name == name)
}

fn source(i: &Instance) -> String {
    match i.properties.get(&ustr("Source")) {
        Some(Variant::String(s)) => s.clone(),
        other => panic!("no source: {other:?}"),
    }
}

/// A camera's model as Studio would read it.
fn sent(s: &Scene, a: &Animation, camera: BoneId) -> WeakDom {
    rbx_binary::from_reader(export::model_file(s, a, s.bones[camera].rig).unwrap().as_slice()).unwrap()
}

#[test]
fn a_camera_goes_out_with_its_effects_and_a_script_that_plays_them() {
    let (mut s, camera) = filmed();
    let blur = camera_effects::add(&mut s, camera, CameraEffect::Blur);
    camera_effects::add(&mut s, camera, CameraEffect::ColorCorrection);
    camera_effects::add(&mut s, camera, CameraEffect::ColorGrading);
    let mut a = plain(&s, 30);
    a.set_key(blur, 0, Xf::IDENTITY);
    a.set_key(blur, 30, Xf::new(Quat::IDENTITY, Vec3::X * 24.0));
    let name = "Say \"hi\" \\ there";
    let clip = a.clips_of(s.bones[camera].rig)[0];
    a.clips[clip].name = name.to_string();
    // Nothing moves but the blur, which is still an animation.
    let dom = sent(&s, &a, camera);
    let model = dom.get_by_ref(dom.root().children()[0]).unwrap();
    let effects = child(&dom, model, "Effects").expect("a folder of effects");
    let classes: Vec<&str> = effects.children().iter().map(|c| dom.get_by_ref(*c).unwrap().class.as_str()).collect();
    assert_eq!(classes, ["BlurEffect", "ColorCorrectionEffect", "ColorGradingEffect"]);
    let player = child(&dom, model, "CameraPlayer").expect("a script");

    // Real Luau reads it, with every number where the script looks for it.
    let lua = mlua::Lua::new();
    lua.load(source(player)).into_function().expect("the script has no mistakes");
    let text = source(player);
    let table = &text[text.find("local clips: { Clip } = ").unwrap() + 24..text.find("local CameraPlayer = {}").unwrap()];
    let clips: mlua::Table = lua.load(format!("return {table}")).eval().unwrap();
    let clip: mlua::Table = clips.get(1).unwrap();
    assert_eq!(clip.get::<String>("Name").unwrap(), name);
    assert_eq!(clip.get::<usize>("Count").unwrap(), 31);
    let columns: mlua::Table = clip.get("Columns").unwrap();
    assert_eq!(columns.len().unwrap(), 1, "only what changes is on every frame");
    assert_eq!(columns.get::<mlua::Table>(1).unwrap().get::<String>("Property").unwrap(), "Size");
    let data = child(&dom, player, "Data1_1").expect("its numbers");
    let numbers: Vec<f32> = lua.load(source(data)).eval().unwrap();
    assert_eq!(numbers.len(), 31 * 8);
    assert!((numbers[15 * 8 + 7] - 12.0).abs() < 1e-3 && (numbers[30 * 8 + 7] - 24.0).abs() < 1e-3);
}

#[test]
fn cuts_are_marked_and_long_shots_are_shared_out() {
    let (mut s, camera) = filmed();
    let blur = camera_effects::add(&mut s, camera, CameraEffect::Blur);
    let mut a = plain(&s, 6000);
    let steady = Easing { style: EaseStyle::Constant, ..Easing::default() };
    let pose = s.bones[camera].pose;
    a.set_key_full(camera, 0, pose, 70.0);
    a.tracks.get_mut(&camera).unwrap().set_key_full(99, Xf::new(pose.rot, pose.pos + Vec3::X), 70.0, steady);
    a.set_key_full(camera, 200, Xf::new(Quat::from_rotation_y(2.0), Vec3::new(-20.0, 3.0, 4.0)), 40.0);
    a.set_key_full(camera, 6000, Xf::new(Quat::from_rotation_y(2.5), Vec3::new(-26.123, 3.456, 4.789)), 60.0);
    a.set_key(blur, 0, Xf::IDENTITY);
    a.set_key(blur, 6000, Xf::new(Quat::IDENTITY, Vec3::X * 24.0));
    let dom = sent(&s, &a, camera);
    let model = dom.get_by_ref(dom.root().children()[0]).unwrap();
    let player = child(&dom, model, "CameraPlayer").unwrap();
    assert!(source(player).contains("Cuts = {[199] = true}"), "only the jump to frame 200 is a cut: {}", source(player).lines().find(|l| l.contains("Cuts = ")).unwrap());
    assert!(player.children().len() > 1, "a script only holds so much");
    let lua = mlua::Lua::new();
    let mut count = 0;
    for part in player.children() {
        let text = source(dom.get_by_ref(*part).unwrap());
        assert!(text.len() < 200_000);
        count += lua.load(text).eval::<mlua::Table>().unwrap().raw_len();
    }
    assert_eq!(count, 6001 * 9);
}

#[test]
fn a_camera_without_effects_has_no_folder_for_them() {
    let (s, camera) = filmed();
    let dom = sent(&s, &plain(&s, 10), camera);
    let model = dom.get_by_ref(dom.root().children()[0]).unwrap();
    assert!(child(&dom, model, "Effects").is_none() && child(&dom, model, "CameraPlayer").is_none());
}

#[test]
fn the_shader_has_no_mistakes() {
    // Kaye only finds one as it opens, and then it can't open.
    let source = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/render/shader.wgsl")).unwrap();
    let module = eframe::wgpu::naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    let mut validator = eframe::wgpu::naga::valid::Validator::new(eframe::wgpu::naga::valid::ValidationFlags::all(), eframe::wgpu::naga::valid::Capabilities::default());
    validator.validate(&module).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
}
