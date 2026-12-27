//! Rigs from other 3D programs. The samples are one small figure, 1.8 m tall with a hat, made
//! and exported by Blender, which also said where its Bow animation ends.

use std::path::{Path, PathBuf};

use glam::Vec3;
use kaye::animation::Animation;
use kaye::import::Imported;
use kaye::models::import_file;
use kaye::math::Xf;
use kaye::models::kept;
use kaye::rbxmesh::{RobloxMesh, asset_id};
use kaye::scene::{BoneId, Scene};
use kaye::{project, sequences};

const STUDS: f32 = 1.0 / 0.28;

/// A folder that's gone again after the test.
struct Folder(PathBuf);

impl Folder {
    fn new(line: u32) -> Self {
        let folder = std::env::temp_dir().join(format!("kaye-models-{}-{line}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sample(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join("models").join(name)
}

fn open(name: &str) -> Imported {
    let mut imported = import_file(&sample(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    imported.scene.evaluate();
    imported
}

fn bone(scene: &Scene, name: &str) -> BoneId {
    scene.bones.iter().position(|b| b.name == name).unwrap_or_else(|| panic!("no bone {name}"))
}

fn mesh<'a>(scene: &'a Scene, part: &str) -> &'a RobloxMesh {
    let part = scene.parts.iter().find(|p| p.name == part).unwrap_or_else(|| panic!("no part {part}"));
    let id = part.mesh_asset.as_deref().and_then(asset_id).unwrap();
    assert!(kept::is_kept(id));
    &scene.meshes.iter().find(|m| m.id == id).unwrap().mesh
}

fn near(a: Vec3, b: Vec3, what: &str) {
    assert!(a.distance(b) < 0.01, "{what}: {a} isn't {b}");
}

/// Blender's Z up and facing -Y, as Roblox's Y up and facing -Z, in studs.
fn from_blender(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(-x, z, y) * STUDS
}

fn view() -> project::View {
    project::View {
        frame: 12.5,
        target: Vec3::new(1.0, 2.0, 3.0),
        yaw: 0.5,
        pitch: -0.25, roll: 0.0,
        dist: 9.0,
        ortho: true,
        floor_y: -3.0,
        camera: None,
        preview: false,
        through: false,
        motion_paths: Vec::new(),
        references: Vec::new(),
    }
}

const RIGGED: [&str; 3] = ["man.fbx", "man.glb", "man.gltf"];

#[test]
fn a_rig_comes_in_the_right_size_and_way_round() {
    for name in RIGGED {
        let scene = open(name).scene;
        assert_eq!(scene.rigs.len(), 1, "{name}");
        let mut bones: Vec<&str> = scene.bones.iter().map(|b| b.name.as_str()).collect();
        bones.sort();
        assert_eq!(bones, ["Arm.L", "Head", "Hips", "Spine"], "{name}");
        for (bone_name, at) in [("Hips", from_blender(0.0, 0.0, 0.9)), ("Spine", from_blender(0.0, 0.0, 1.1)), ("Head", from_blender(0.0, 0.0, 1.45)), ("Arm.L", from_blender(0.2, 0.0, 1.35))] {
            near(scene.bones[bone(&scene, bone_name)].frame.pos, at, &format!("{name} {bone_name}"));
        }
        assert_eq!(scene.bones[bone(&scene, "Head")].parent, Some(bone(&scene, "Spine")));
        let body = scene.parts.iter().find(|p| p.name == "Body").unwrap();
        near(body.world.pos, from_blender(0.0, 0.0, 0.9), name);
        near(body.size, Vec3::new(0.4, 1.8, 0.4) * STUDS, name);
        let hat = scene.parts.iter().find(|p| p.name == "Hat").unwrap();
        near(hat.world.pos, from_blender(0.0, -0.05, 1.95), name);
    }
}

#[test]
fn weights_go_with_the_bones_and_always_add_up() {
    for name in RIGGED {
        let scene = open(name).scene;
        let body = mesh(&scene, "Body");
        assert_eq!(body.weights.len(), body.positions.len());
        assert_eq!(body.uvs.len(), body.positions.len());
        for (at, weights) in body.positions.iter().zip(&body.weights) {
            assert_eq!(weights.amounts.iter().map(|a| *a as u32).sum::<u32>(), 255, "{name}");
            let height = at.y / STUDS;
            let strongest = &body.bones[weights.bones[0] as usize];
            let wanted = if height < 1.09 { "Hips" } else if height < 1.44 { "Spine" } else { "Head" };
            if (height - 1.1).abs() > 0.01 && (height - 1.45).abs() > 0.01 {
                assert_eq!(strongest, wanted, "{name} at {height}");
            }
        }
        // The hat hangs on a bone without any weights of its own.
        let hat = mesh(&scene, "Hat");
        assert_eq!(hat.bones, ["Head"]);
        assert!(hat.weights.iter().all(|w| w.amounts == [255, 0, 0, 0]));
    }
}

#[test]
fn colors_and_pictures_come_along() {
    for name in ["man.fbx", "man.glb", "man.gltf", "man.obj"] {
        let scene = open(name).scene;
        assert_eq!(scene.pictures.len(), 1, "{name}");
        assert!(scene.pictures[0].data.starts_with(b"\x89PNG"), "{name}");
        let of = |part: &str| scene.parts.iter().find(|p| p.name.starts_with(part)).unwrap();
        let picture = of("Body").texture_asset.as_deref().and_then(asset_id);
        assert_eq!(picture, Some(scene.pictures[0].id), "{name}");
        assert_eq!(of("Hat").texture_asset, None);
        let [r, g, b] = of("Hat").color;
        assert!(g > r && r > b, "{name}: {:?}", [r, g, b]);
        assert!((g - 0.797).abs() < 0.02, "{name}: {g}");
    }
}

#[test]
fn faces_look_outward() {
    for name in ["man.fbx", "man_other_axes.fbx", "man.glb", "man.obj"] {
        let scene = open(name).scene;
        for kept in &scene.meshes {
            let (middle, _) = kept.mesh.bounds();
            for t in kept.mesh.indices.chunks_exact(3) {
                let [a, b, c] = [t[0], t[1], t[2]].map(|i| kept.mesh.positions[i as usize]);
                let out = (b - a).cross(c - a);
                assert!(out.dot((a + b + c) / 3.0 - middle) > 0.0, "{name}");
                assert!(out.dot(kept.mesh.normals[t[0] as usize]) > 0.0, "{name}");
            }
        }
    }
}

#[test]
fn animations_end_where_blender_puts_them() {
    for name in RIGGED {
        let imported = open(name);
        let mut scene = imported.scene;
        let mut names: Vec<&str> = imported.sequences.iter().map(|s| s.sequence.name.as_str()).collect();
        names.sort();
        assert_eq!(names, ["Bow", "Nod"], "{name}");
        let bow: Vec<_> = imported.sequences.into_iter().filter(|s| s.sequence.name == "Bow").collect();
        let keys: usize = bow[0].sequence.keyframes.iter().map(|k| k.poses.len()).sum();
        assert!(keys < 21, "{name} kept {keys} keys");
        let mut animation = Animation::default();
        let warnings = sequences::load(&mut animation, &mut scene, bow, 0, None);
        assert!(warnings.is_empty(), "{name}: {warnings:?}");
        let head = bone(&scene, "Head");
        let rest = scene.bones[head].frame;
        let last = animation.fps * 20.0 / 30.0;
        animation.apply(&mut scene, last);
        scene.evaluate();
        near(scene.bones[head].frame.pos, from_blender(0.0, -0.3031, 1.2750), name);
        let hat = (scene.bones[head].frame * rest.inverse()).point(from_blender(0.0, -0.05, 1.95));
        near(hat, from_blender(0.0, -0.7611, 1.4817), name);
    }
}

#[test]
fn another_way_up_and_another_scale_make_no_difference() {
    let scene = open("man_other_axes.fbx").scene;
    let head = scene.bones[bone(&scene, "Head")].frame.pos;
    near(head, from_blender(0.0, 0.0, 1.45), "Head");
    let arm = scene.bones[bone(&scene, "Arm.L")].frame.pos;
    assert!((arm.y - 1.35 * STUDS).abs() < 0.01);
    assert!((Vec3::new(arm.x, 0.0, arm.z).length() - 0.2 * STUDS).abs() < 0.01);
}

#[test]
fn an_obj_comes_in_as_studs_and_says_so() {
    let imported = open("man.obj");
    assert!(imported.warnings.iter().any(|w| w.contains("Scale")));
    let (low, high) = imported.scene.meshes.iter().fold((f32::MAX, f32::MIN), |(low, high), m| {
        let (at, size) = m.mesh.bounds();
        (low.min(at.y - size.y * 0.5), high.max(at.y + size.y * 0.5))
    });
    assert!(low.abs() < 0.001 && (high - 2.1).abs() < 0.001, "{low} to {high}");
}

#[test]
fn a_project_keeps_the_meshes_and_undo_puts_weights_back() {
    let mut scene = open("man.glb").scene;
    let folder = Folder::new(line!());
    let path = folder.0.join("man.kaye");
    project::save(&path, &scene, &Animation::default(), &view()).unwrap();
    let back = project::load(&path).unwrap().scene;
    assert_eq!(back.meshes, scene.meshes);
    assert_eq!(back.pictures, scene.pictures);

    let (before, was) = (scene.rig_state(), scene.meshes[0].mesh.clone());
    std::sync::Arc::make_mut(&mut scene.meshes[0].mesh).weights[0].bones = [1, 0, 0, 0];
    assert_ne!(scene.rig_state(), before);
    scene.restore_rig_state(&before);
    assert_eq!(scene.meshes[0].mesh, was);
}

#[test]
fn two_rigs_in_one_project_keep_their_own_meshes() {
    let mut scene = open("man.glb").scene;
    scene.append(open("man.fbx").scene);
    assert_eq!(scene.meshes.len(), 4);
    let mut ids: Vec<u64> = scene.meshes.iter().map(|m| m.id).chain(scene.pictures.iter().map(|p| p.id)).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 6);
}

#[test]
fn a_damaged_file_says_so_and_nothing_worse() {
    let folder = Folder::new(line!());
    for name in ["man.fbx", "man.glb", "man.obj", "man.gltf"] {
        let bytes = std::fs::read(sample(name)).unwrap();
        let path = folder.0.join(name);
        std::fs::copy(sample("man.bin"), folder.0.join("man.bin")).unwrap();
        for step in 0..60 {
            let mut broken = bytes.clone();
            if step % 2 == 0 {
                broken.truncate(bytes.len() * step / 60);
            } else {
                for i in 0..8 {
                    let at = (step * 7919 + i * 104_729) % broken.len();
                    broken[at] = broken[at].wrapping_mul(31).wrapping_add(step as u8);
                }
            }
            std::fs::write(&path, &broken).unwrap();
            if let Ok(mut imported) = import_file(&path) {
                imported.scene.evaluate();
                assert!(imported.scene.bones.iter().all(|b| b.frame.pos.is_finite()), "{name} {step}");
            }
        }
    }
    std::fs::write(folder.0.join("no.fbx"), b"").unwrap();
    assert!(import_file(&folder.0.join("no.fbx")).is_err());
}

#[test]
fn every_bone_starts_at_rest() {
    let scene = open("man.fbx").scene;
    assert!(scene.bones.iter().all(|b| b.pose == Xf::IDENTITY));
}
