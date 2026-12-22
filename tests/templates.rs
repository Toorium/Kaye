//! The rigs Kaye comes with: where they land, what they're called, and that they save, undo
//! and export like any other.

use glam::{Quat, Vec3};
use kaye::animation::Animation;
use kaye::history::History;
use kaye::math::Xf;
use kaye::scene::{RigId, RigKind, Scene};
use kaye::templates::Template;

fn add(scene: &mut Scene, template: Template, spot: Vec3) -> RigId {
    template.open().add_to(scene, spot)
}

/// Which way the rig's root part faces, and the lowest point of the rig.
fn stands(scene: &Scene, rig: RigId) -> (Vec3, f32) {
    let root = scene.rigs[rig].parts.iter().find(|p| scene.parts[**p].name == "HumanoidRootPart").unwrap();
    (scene.parts[*root].world.rot * Vec3::NEG_Z, scene.bounds(Some(rig)).unwrap().0.y)
}

#[test]
fn each_is_a_whole_rig() {
    for (template, kind, bones) in [(Template::R6, RigKind::R6, 6), (Template::R15, RigKind::R15, 15)] {
        let mut scene = Scene::default();
        let rig = add(&mut scene, template, Vec3::ZERO);
        assert_eq!((scene.rigs[rig].kind, scene.rigs[rig].bones.len()), (kind, bones));
        assert_eq!(scene.rigs[rig].name, template.name());
    }
}

#[test]
fn it_stands_on_the_spot_and_faces_the_front() {
    for template in Template::ALL {
        let mut scene = Scene::default();
        let spot = Vec3::new(3.0, 1.5, -8.0);
        let rig = add(&mut scene, template, spot);
        let (front, feet) = stands(&scene, rig);
        assert!(front.distance(Vec3::NEG_Z) < 1e-3, "{template:?} faces {front}");
        assert!((feet - spot.y).abs() < 1e-3, "{template:?} stands at {feet}");
        let root = scene.rig_frame(rig).pos;
        assert!((root.x - spot.x).abs() < 1e-3 && (root.z - spot.z).abs() < 1e-3, "{template:?} is at {root}");
    }
}

#[test]
fn the_next_one_faces_the_same_way_with_a_name_of_its_own() {
    let mut scene = Scene::default();
    let first = add(&mut scene, Template::R6, Vec3::ZERO);
    let turned = Xf::new(Quat::from_rotation_y(0.7), Vec3::ZERO) * scene.rigs[first].placement;
    scene.set_rig_placement(first, turned);
    let second = add(&mut scene, Template::R15, Vec3::X * 6.0);
    let third = add(&mut scene, Template::R6, Vec3::X * 12.0);
    let ways = [first, second, third].map(|r| stands(&scene, r).0);
    assert!(ways[0].distance(ways[1]) < 1e-3 && ways[0].distance(ways[2]) < 1e-3, "{ways:?}");
    let names: Vec<&str> = scene.rigs.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["R6", "R15", "R6 2"]);
    // The first one didn't move for them.
    assert_eq!(scene.rigs[first].placement, turned);
}

#[test]
fn adding_one_is_undone_whole() {
    let mut scene = Scene::default();
    let mut animation = Animation::default();
    let mut history = History::default();
    add(&mut scene, Template::R6, Vec3::ZERO);
    animation.ensure_clips(&scene);
    let before = (scene.rig_state(), animation.clone());
    let second = add(&mut scene, Template::R15, Vec3::X * 6.0);
    animation.ensure_clips(&scene);
    let (parts, bounds) = (scene.live_parts(), scene.bounds(None));
    history.push_rig("Add rig", before.clone(), (scene.rig_state(), animation.clone()));

    history.undo(&mut scene, &mut animation);
    scene.evaluate();
    assert!(scene.rigs[second].removed && scene.live_bones(second).is_empty());
    assert_eq!(scene.live_parts(), 7);
    assert_eq!(scene.clone().rigs.iter().filter(|r| !r.removed).count(), 1);
    history.redo(&mut scene, &mut animation);
    scene.evaluate();
    assert!(!scene.rigs[second].removed);
    assert_eq!((scene.live_parts(), scene.bounds(None)), (parts, bounds));
}

#[test]
fn it_saves_and_exports() {
    let mut scene = Scene::default();
    let rig = add(&mut scene, Template::R15, Vec3::new(4.0, 0.0, 2.0));
    let mut animation = Animation::default();
    animation.ensure_clips(&scene);
    let bone = scene.rigs[rig].bones[3];
    animation.key_shown(bone, 0, Xf::IDENTITY, 1.0);
    animation.key_shown(bone, 10, Xf::new(Quat::from_rotation_x(0.5), Vec3::ZERO), 1.0);
    let exported = kaye::export::keyframe_sequence(&scene, &animation, rig).unwrap();
    assert!(exported.descendants().any(|i| i.class == "Keyframe"));
    let text = serde_json::to_string(&scene).unwrap();
    let mut back: Scene = serde_json::from_str(&text).unwrap();
    back.evaluate();
    assert_eq!(back.bounds(Some(rig)), scene.bounds(Some(rig)));
}
