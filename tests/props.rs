//! Settings that can have keys, on parts, rigs and objects.

use std::path::Path;

use glam::{Quat, Vec3};
use kaye::animation::Animation;
use kaye::import::import_file;
use kaye::math::Xf;
use kaye::project::{self, View};
use kaye::props::{self, Fades};
use kaye::scene::{BoneId, Drive, PartId, PartShape, Scene};

fn rig(file: &str) -> Scene {
    import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(file)).unwrap().scene
}

fn part(s: &Scene, name: &str) -> PartId {
    s.parts.iter().position(|p| p.name == name && !p.removed).unwrap_or_else(|| panic!("no part {name}"))
}

fn plain(s: &Scene, end: i32) -> Animation {
    let mut a = Animation { end, ..Animation::default() };
    a.ensure_clips(s);
    a
}

fn at(x: f32) -> Xf {
    Xf::new(Quat::IDENTITY, Vec3::X * x)
}

fn view() -> View {
    View { frame: 0.0, target: Vec3::ZERO, yaw: 0.0, pitch: 0.0, roll: 0.0, dist: 10.0, ortho: false, floor_y: 0.0, camera: None, preview: false, through: false, motion_paths: Vec::new(), references: Vec::new() }
}

/// An R6 rig whose left arm goes from solid to see-through over 20 frames.
fn fading() -> (Scene, Animation, PartId, BoneId) {
    let mut s = rig("R6Rig.rbxm");
    let arm = part(&s, "Left Arm");
    let control = props::add_fade(&mut s, Fades::Part(arm));
    let mut a = plain(&s, 20);
    a.set_key(control, 0, at(0.0));
    a.set_key(control, 20, at(1.0));
    (s, a, arm, control)
}

#[test]
fn a_part_fades_with_its_keys_and_goes_out_of_sight() {
    let (mut s, a, arm, _) = fading();
    a.apply(&mut s, 0.0);
    assert_eq!(s.parts[arm].see_through(), 0.0);
    a.apply(&mut s, 10.0);
    assert!((s.parts[arm].see_through() - 0.5).abs() < 0.01);
    assert!(s.part_is_visible(arm));
    a.apply(&mut s, 20.0);
    assert!(!s.part_is_visible(arm), "all the way see-through isn't drawn");
    assert!(!s.parts[arm].is_helper(), "but it's still part of the body");
    assert_eq!(s.parts[part(&s, "Right Arm")].see_through(), 0.0);
}

#[test]
fn a_rig_fades_over_what_its_parts_have() {
    let mut s = rig("R6Rig.rbxm");
    let (arm, leg) = (part(&s, "Left Arm"), part(&s, "Left Leg"));
    let rig = s.parts[arm].rig;
    props::set_fade(&mut s, Fades::Part(arm), 0.5);
    props::set_fade(&mut s, Fades::Rig(rig), 0.5);
    assert!((s.parts[arm].see_through() - 0.75).abs() < 1e-6);
    assert!((s.parts[leg].see_through() - 0.5).abs() < 1e-6);
    assert!(s.parts[part(&s, "HumanoidRootPart")].is_helper(), "what never shows still doesn't");
    assert!((props::fade(&s, Fades::Part(arm)) - 0.5).abs() < 1e-6);
}

#[test]
fn a_hidden_part_can_be_brought_out() {
    let mut s = rig("R6Rig.rbxm");
    let root = part(&s, "HumanoidRootPart");
    assert!(!s.part_is_visible(root));
    props::set_fade(&mut s, Fades::Part(root), 0.4);
    assert!(s.part_is_visible(root) && !s.parts[root].is_helper());
}

#[test]
fn giving_something_a_transparency_changes_nothing_by_itself() {
    let mut s = rig("R6Rig.rbxm");
    let shape = s.add_shape(PartShape::Block, Xf::IDENTITY, Vec3::ONE);
    let block = s.bones[shape].part.unwrap();
    s.parts[block].transparency = 0.3;
    for what in [Fades::Part(block), Fades::Part(part(&s, "Head")), Fades::Rig(0)] {
        let was: Vec<f32> = s.parts.iter().map(|p| p.see_through()).collect();
        let control = props::add_fade(&mut s, what);
        assert_eq!(props::add_fade(&mut s, what), control, "there's only ever one");
        assert_eq!(s.parts.iter().map(|p| p.see_through()).collect::<Vec<_>>(), was);
    }
}

#[test]
fn it_saves_copies_and_undoes() {
    let (mut s, a, arm, control) = fading();
    let dir = std::env::temp_dir().join(format!("kaye-test-props-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("fade.kaye");
    project::save(&path, &s, &a, &view()).unwrap();
    let mut opened = project::load(&path).unwrap();
    opened.animation.apply(&mut opened.scene, 10.0);
    assert!((opened.scene.parts[arm].see_through() - 0.5).abs() < 0.01);
    std::fs::remove_dir_all(&dir).unwrap();

    let mut b = a.clone();
    let copy = kaye::duplicate::copy(&s, &a, &[0]).paste(&mut s, &mut b, Vec3::X * 10.0, true)[0];
    let theirs = *s.rigs[copy].parts.iter().find(|p| s.parts[**p].name == "Left Arm").unwrap();
    let held = props::fade_of(&s, Fades::Part(theirs)).expect("the copy has its own");
    assert_ne!(held, control);

    let before = s.rig_state();
    let head = part(&s, "Head");
    props::set_fade(&mut s, Fades::Part(head), 0.8);
    s.restore_rig_state(&before);
    s.evaluate();
    assert_eq!(s.parts[head].see_through(), 0.0);
}

#[test]
fn scaling_leaves_it_alone_and_deleting_takes_it() {
    let (mut s, mut a, arm, control) = fading();
    s.bones[control].pose.pos.x = 0.5;
    kaye::scale::scale_rig(&mut s, &mut a, 0, 2.0);
    assert_eq!(s.bones[control].pose.pos.x, 0.5);
    a.apply(&mut s, 10.0);
    assert!((s.parts[arm].see_through() - 0.5).abs() < 0.01, "nor its keys");

    let shape = s.add_shape(PartShape::Ball, Xf::IDENTITY, Vec3::ONE);
    let ball = s.bones[shape].part.unwrap();
    assert!(matches!(s.parts[ball].drive, Drive::Bone(b) if b == shape));
    let held = props::add_fade(&mut s, Fades::Part(ball));
    let gone = kaye::modifiers::delete_bones(&mut s, &[shape]);
    assert!(gone.contains(&held));
}
