//! Each limb turns around its own point.

use std::path::Path;

use egui::{Rect, pos2};
use glam::Vec3;
use kaye::camera::OrbitCamera;
use kaye::gizmo::{OpKind, Session, own_pivot};
use kaye::import::import_file;
use kaye::scene::{BoneId, Scene};

fn rig() -> Scene {
    let mut scene = import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/R6Rig.rbxm")).unwrap().scene;
    scene.evaluate();
    scene
}

fn bone(scene: &Scene, name: &str) -> BoneId {
    scene.bones.iter().position(|b| b.name == name).unwrap()
}

/// Turns the bones by dragging the mouse around the first one's point.
fn turn(scene: &mut Scene, bones: &[BoneId]) {
    let (camera, rect) = (OrbitCamera::default(), Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(800.0, 600.0)));
    let middle = camera.world_to_screen(own_pivot(scene, bones[0]), rect).unwrap();
    let mut session = Session::new(scene, bones[0], OpKind::Rotate, None, true, middle + egui::vec2(100.0, 0.0)).with_extras(scene, bones).turning_about_own(scene, bones[0]);
    for step in 0..=10 {
        let angle = step as f32 * 0.1;
        session.update(scene, &camera, rect, middle + egui::vec2(angle.cos(), -angle.sin()) * 100.0);
    }
    scene.evaluate();
}

#[test]
fn limbs_turned_together_each_keep_their_own_point_still() {
    let mut scene = rig();
    let (arm, leg, other) = (bone(&scene, "Right Shoulder"), bone(&scene, "Left Hip"), bone(&scene, "Left Shoulder"));
    scene.bones[arm].pivot = Some(Vec3::new(0.3, -1.0, 0.2));
    scene.bones[leg].pivot = Some(Vec3::new(-0.5, 0.7, 0.0));
    let bones = [arm, leg, other];
    let (points, before) = (bones.map(|b| own_pivot(&scene, b)), bones.map(|b| scene.bones[b].frame));
    assert_eq!(points[2], before[2].pos, "one that was given none has its joint");
    turn(&mut scene, &bones);
    for (i, b) in bones.into_iter().enumerate() {
        assert!(own_pivot(&scene, b).distance(points[i]) < 1e-3, "{} left its point", scene.bones[b].name);
        assert!((scene.bones[b].frame.rot.angle_between(before[i].rot) - 1.0).abs() < 1e-2);
    }
    assert!(scene.bones[arm].frame.pos.distance(before[0].pos) > 0.3);
}

#[test]
fn a_point_goes_along_with_its_limb_and_undo_knows_it() {
    let mut scene = rig();
    let arm = bone(&scene, "Right Shoulder");
    let without = scene.rig_state();
    scene.bones[arm].pivot = Some(Vec3::new(0.0, -1.0, 0.0));
    let with = scene.rig_state();
    assert!(with != without);
    let root = bone(&scene, "RootJoint");
    let before = own_pivot(&scene, arm);
    scene.bones[root].pose.pos += Vec3::new(0.0, 0.0, 2.0);
    scene.evaluate();
    assert!((own_pivot(&scene, arm).distance(before) - 2.0).abs() < 1e-3);
    let saved: Scene = serde_json::from_value(serde_json::to_value(&scene).unwrap()).unwrap();
    assert_eq!(saved.bones[arm].pivot, scene.bones[arm].pivot);
    scene.restore_rig_state(&without);
    assert_eq!(scene.bones[arm].pivot, None);
    scene.restore_rig_state(&with);
    assert!(scene.bones[arm].pivot.is_some());
}
