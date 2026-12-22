//! Selection sets: some of a rig's bones under a name.

use std::path::Path;

use kaye::animation::Animation;
use kaye::import::import_file;
use kaye::project::{self, View};
use kaye::scene::{BoneId, Scene};

fn rig() -> Scene {
    import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/R15Rig.rbxm")).unwrap().scene
}

fn bones(scene: &Scene, rig: usize, names: &[&str]) -> Vec<BoneId> {
    names.iter().map(|name| *scene.rigs[rig].bones.iter().find(|b| scene.bones[**b].name == *name).unwrap()).collect()
}

fn names(scene: &Scene, rig: usize) -> Vec<&str> {
    scene.rigs[rig].sets.iter().map(|s| s.name.as_str()).collect()
}

#[test]
fn a_new_set_gets_a_name_of_its_own() {
    let mut scene = rig();
    let legs = bones(&scene, 0, &["LeftHip", "RightHip"]);
    assert_eq!((scene.add_set(0, legs.clone()), scene.add_set(0, legs.clone())), (0, 1));
    assert_eq!(names(&scene, 0), ["Set", "Set 2"]);
    scene.rigs[0].sets[0].name = "Legs".to_string();
    scene.add_set(0, legs.clone());
    assert_eq!(names(&scene, 0), ["Legs", "Set 2", "Set"]);
    assert_eq!(scene.set_bones(0, 0), legs);
    assert!(scene.set_bones(0, 7).is_empty());
}

#[test]
fn a_deleted_bone_leaves_its_sets_and_comes_back_with_undo() {
    let mut scene = rig();
    let arm = bones(&scene, 0, &["LeftShoulder", "LeftElbow", "LeftWrist"]);
    scene.add_set(0, arm.clone());
    let before = scene.rig_state();
    scene.bones[arm[2]].removed = true;
    assert_eq!(scene.set_bones(0, 0), arm[..2]);
    scene.rigs[0].sets.clear();
    scene.restore_rig_state(&before);
    assert_eq!(scene.set_bones(0, 0), arm);
    assert_ne!(scene.rig_state(), { scene.rigs[0].sets[0].name.push('!'); scene.rig_state() }, "a new name is a change to undo");
}

#[test]
fn sets_follow_their_bones_into_a_bigger_scene() {
    let mut other = rig();
    let legs = bones(&other, 0, &["LeftHip", "RightHip"]);
    other.add_set(0, legs);
    let mut scene = rig();
    scene.append(other);
    assert!(scene.rigs[0].sets.is_empty());
    assert_eq!(scene.set_bones(1, 0), bones(&scene, 1, &["LeftHip", "RightHip"]));
}

#[test]
fn sets_are_saved_with_the_project() {
    let mut scene = rig();
    let view = View { frame: 0.0, target: glam::Vec3::ZERO, yaw: 0.0, pitch: 0.0, roll: 0.0, dist: 10.0, ortho: false, floor_y: 0.0, camera: None, preview: false, through: false, motion_paths: Vec::new(), references: Vec::new() };
    let folder = std::env::temp_dir().join(format!("kaye-sets-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("sets.kaye");
    let saved = |scene: &Scene| {
        project::save(&path, scene, &Animation::default(), &view)?;
        Ok::<_, String>((std::fs::read_to_string(&path).unwrap(), project::load(&path)?.scene))
    };
    assert!(!saved(&scene).unwrap().0.contains("\"sets\""), "a rig with none doesn't write them");
    let legs = bones(&scene, 0, &["LeftHip", "RightHip"]);
    scene.add_set(0, legs.clone());
    let loaded = saved(&scene).unwrap().1;
    assert_eq!((names(&loaded, 0), loaded.set_bones(0, 0)), (vec!["Set"], legs));
    // One that names a bone that isn't there is caught before the old file is touched.
    scene.rigs[0].sets[0].bones.push(9999);
    assert!(saved(&scene).unwrap_err().contains("no bone 9999"));
    assert_eq!(project::load(&path).unwrap().scene.rigs[0].sets, loaded.rigs[0].sets);
    std::fs::remove_dir_all(&folder).unwrap();
}
