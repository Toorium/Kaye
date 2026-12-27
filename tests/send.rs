//! Sending meshes to Roblox, against a stand-in that makes the same kinds of files. Nothing
//! here goes on the internet.

#[path = "support/roblox.rs"]
mod roblox;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use glam::{Quat, Vec3};
use kaye::animation::Animation;
use kaye::assets::NoAsset;
use kaye::models::import_file;
use kaye::login::Login;
use kaye::math::Xf;
use kaye::models::send::{self, Sent};
use kaye::models::kept;
use kaye::publish::{Creator, Servers, Trouble};
use kaye::rbxmesh::{RobloxMesh, Weights};
use kaye::scene::Scene;
use kaye::skeleton::{self, Ready};
use kaye::{export, weights};
use rbx_dom_weak::types::{ContentId, Variant};
use rbx_dom_weak::{InstanceBuilder, WeakDom};
use roblox::{NEW_ID, Request, USER, good_day, serve};

fn open(name: &str) -> Scene {
    let mut scene = import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/models").join(name)).unwrap().scene;
    scene.evaluate();
    scene
}

/// Version 4 of Roblox's mesh file.
fn mesh_file(mesh: &RobloxMesh) -> Vec<u8> {
    let mut names = Vec::new();
    let starts: Vec<u32> = mesh.bones.iter().map(|b| {
        let at = names.len() as u32;
        names.extend(b.bytes());
        names.push(0);
        at
    }).collect();
    let mut out = b"version 4.00\n".to_vec();
    out.extend(24u16.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out.extend((mesh.positions.len() as u32).to_le_bytes());
    out.extend((mesh.indices.len() as u32 / 3).to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out.extend((mesh.bones.len() as u16).to_le_bytes());
    out.extend((names.len() as u32).to_le_bytes());
    out.extend(u16::from(!mesh.bones.is_empty()).to_le_bytes());
    out.extend([0, 0]);
    for i in 0..mesh.positions.len() {
        let numbers = mesh.positions[i].to_array().into_iter().chain(mesh.normals[i].to_array()).chain(mesh.uvs[i]);
        numbers.for_each(|f| out.extend(f.to_le_bytes()));
        out.extend([0; 8]);
    }
    if !mesh.bones.is_empty() {
        for w in &mesh.weights {
            out.extend(w.bones.map(|b| b as u8));
            out.extend(w.amounts);
        }
    }
    mesh.indices.iter().for_each(|i| out.extend(i.to_le_bytes()));
    for start in starts {
        out.extend(start.to_le_bytes());
        out.extend([0; 56]);
    }
    out.extend(names);
    if !mesh.bones.is_empty() {
        assert!(mesh.bones.len() <= 26);
        for number in [0, mesh.indices.len() as u32 / 3, 0, mesh.positions.len() as u32, mesh.bones.len() as u32] {
            out.extend(number.to_le_bytes());
        }
        (0..26u16).for_each(|b| out.extend(b.to_le_bytes()));
    }
    out
}

/// Roblox does this to every `.glb`, as seen on a real one.
fn half_turn(v: [f32; 3]) -> Vec3 {
    Vec3::new(-v[0], v[1], -v[2])
}

/// Reads a `.glb` that went up the way Roblox might, and makes the model and meshes it would.
/// `spoil` can change each mesh first.
fn roblox_makes(glb: &[u8], pictures: bool, spoil: &dyn Fn(&mut RobloxMesh)) -> HashMap<u64, Vec<u8>> {
    let (document, buffers, _) = gltf::import_slice(glb).unwrap();
    let mut files = HashMap::new();
    let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
    let root = dom.root_ref();
    let model = dom.insert(root, InstanceBuilder::new("Model").with_name("Uploaded"));
    for node in document.nodes().filter(|n| n.mesh().is_some()) {
        let made = node.mesh().unwrap().primitives().next().unwrap();
        let reader = made.reader(|b| Some(&buffers[b.index()]));
        let mut mesh = RobloxMesh {
            positions: reader.read_positions().unwrap().map(half_turn).collect(),
            normals: reader.read_normals().unwrap().map(half_turn).collect(),
            uvs: reader.read_tex_coords(0).unwrap().into_f32().collect(),
            indices: reader.read_indices().unwrap().into_u32().collect(),
            ..Default::default()
        };
        if let Some(skin) = node.skin() {
            mesh.bones = skin.joints().map(|j| j.name().unwrap().to_string()).collect();
            let amounts = reader.read_weights(0).unwrap().into_u8();
            mesh.weights = reader.read_joints(0).unwrap().into_u16().zip(amounts).map(|(bones, amounts)| Weights { bones, amounts }).collect();
            assert!(mesh.weights.iter().all(|w| w.amounts.iter().map(|a| u32::from(*a)).sum::<u32>() == 255));
        }
        spoil(&mut mesh);
        let id = 5000 + files.len() as u64;
        files.insert(id, mesh_file(&mesh));
        let mut part = InstanceBuilder::new("MeshPart").with_name(node.name().unwrap()).with_property("MeshId", ContentId::from(format!("rbxassetid://{id}")));
        if pictures && made.material().pbr_metallic_roughness().base_color_texture().is_some() {
            part = part.with_property("TextureID", ContentId::from("rbxassetid://7000"));
        }
        dom.insert(model, part);
    }
    let mut bytes = Vec::new();
    rbx_binary::to_writer(&mut bytes, &dom, &[model]).unwrap();
    files.insert(NEW_ID, bytes);
    files
}

fn send_it(scene: &Scene, pictures: bool, spoil: &dyn Fn(&mut RobloxMesh)) -> (Result<Sent, Trouble>, Vec<Request>) {
    let seen: Arc<Mutex<Vec<Request>>> = Arc::default();
    let url = serve(0, good_day(0, seen.clone()));
    let servers = Servers { cloud: url.clone(), groups: url, pause: Duration::from_millis(1) };
    let job = send::job(scene, 0).unwrap();
    let files: RefCell<HashMap<u64, Vec<u8>>> = RefCell::default();
    let slow = RefCell::new(2);
    let fetch = |id: u64| {
        if id == NEW_ID {
            // It isn't there right away.
            if *slow.borrow() > 0 {
                *slow.borrow_mut() -= 1;
                return Err(NoAsset::Private);
            }
            let glb = seen.lock().unwrap().iter().rev().find_map(|r| r.form().into_iter().find(|f| f.0.contains("model.glb")).map(|f| f.1)).unwrap();
            *files.borrow_mut() = roblox_makes(&glb, pictures, spoil);
        }
        files.borrow().get(&id).cloned().ok_or(NoAsset::Missing)
    };
    let sent = send::send(&servers, &Login::with_key("key"), USER, Creator::Me, "Man", &job, &fetch, &Mutex::default());
    let seen = seen.lock().unwrap().clone();
    (sent, seen)
}

fn mesh_parts(scene: &Scene) -> Vec<(String, String, String)> {
    let dom = rbx_binary::from_reader(export::model_file(scene, &Animation::default(), 0).unwrap().as_slice()).unwrap();
    let text = |i: &rbx_dom_weak::Instance, name: &str| match i.properties.get(&ustr::ustr(name)) {
        Some(Variant::ContentId(c)) => c.as_str().to_string(),
        Some(Variant::Content(c)) => c.as_uri().unwrap_or_default().to_string(),
        _ => String::new(),
    };
    let either = |i: &rbx_dom_weak::Instance, a: &str, b: &str| if text(i, a).is_empty() { text(i, b) } else { text(i, a) };
    dom.descendants().filter(|i| i.class == "MeshPart").map(|i| (i.name.clone(), either(i, "MeshId", "MeshContent"), either(i, "TextureID", "TextureContent"))).collect()
}

#[test]
fn the_file_opens_again_as_the_same_rig() {
    let scene = open("man.fbx");
    let path = std::env::temp_dir().join(format!("kaye-send-{}.glb", std::process::id()));
    std::fs::write(&path, send::model_file(&scene, 0).unwrap()).unwrap();
    let back = import_file(&path);
    std::fs::remove_file(&path).unwrap();
    let mut back = back.unwrap().scene;
    back.evaluate();
    for bone in skeleton::bones(&scene, 0) {
        let name = &scene.bones[bone].name;
        let other = back.bones.iter().find(|b| b.name == *name).unwrap_or_else(|| panic!("no {name}"));
        let (a, b) = (scene.bones[bone].frame.pos, other.frame.pos);
        assert!(a.distance(b) < 1e-3, "{name}: {a} and {b}");
    }
    let sizes = |s: &Scene| { let mut all: Vec<Vec3> = s.parts.iter().filter(|p| p.class == "MeshPart").map(|p| p.size).collect(); all.sort_by(|a, b| a.x.total_cmp(&b.x)); all };
    for (a, b) in sizes(&scene).into_iter().zip(sizes(&back)) {
        assert!(a.distance(b) < 1e-3, "{a} and {b}");
    }
}

#[test]
fn meshes_go_up_and_the_export_uses_them() {
    let mut scene = open("man.fbx");
    let count = send::unsent(&scene, 0).len();
    assert!(count >= 2 && mesh_parts(&scene).iter().all(|(_, m, _)| m.starts_with("kaye://")));
    let (sent, seen) = send_it(&scene, true, &|_| {});
    let up: Vec<_> = seen.iter().filter(|r| r.method == "POST").collect();
    assert_eq!(up.len(), 1, "one model, whose picture came with it");
    let form = up[0].form();
    assert!(String::from_utf8_lossy(&form[0].1).contains("\"assetType\":\"Model\"") && form[1].0.contains("model/gltf-binary"));
    scene.sent.take_in(sent.unwrap());
    assert!(send::unsent(&scene, 0).is_empty());
    assert!(send::job(&scene, 0).is_err());
    let parts = mesh_parts(&scene);
    assert_eq!(parts.len(), count);
    assert!(parts.iter().all(|(_, m, t)| m.starts_with("rbxassetid://500") && !t.starts_with("kaye://")), "{parts:?}");
    assert!(parts.iter().any(|(_, _, t)| t == "rbxassetid://7000"));

    // It's still there in the saved project, and wherever the rig stands.
    scene.rigs[0].placement = Xf::new(Quat::from_rotation_y(1.0), Vec3::new(30.0, 2.0, -7.0));
    scene.evaluate();
    assert!(send::unsent(&scene, 0).is_empty(), "moving the rig changes nothing about its mesh");
    let text = serde_json::to_string(&scene).unwrap();
    let mut again: Scene = serde_json::from_str(&text).unwrap();
    again.evaluate();
    assert!(send::unsent(&again, 0).is_empty());
}

#[test]
fn a_change_has_to_go_up_again() {
    let mut scene = open("man.fbx");
    scene.sent.take_in(send_it(&scene, true, &|_| {}).0.unwrap());
    let before = scene.clone();
    let parts = weights::kept_parts(&scene, 0);
    let bone = skeleton::bones(&scene, 0).into_iter().next_back().unwrap();
    // One painted mesh is the only one to go again.
    let skins = weights::skins(&scene, 0);
    let skin = skins.iter().find(|s| weights::kept_mesh(&scene, s.part).is_some_and(|m| (0..m.weights.len()).any(|v| weights::share(m, v, &scene.bones[bone].name) < 0.5))).unwrap();
    weights::give_piece(&mut scene, skin, 0, bone);
    assert_eq!(send::unsent(&scene, 0), [skin.part]);
    assert!(parts.len() > 1);
    // So does moving a bone, and moving it back needs nothing.
    let mut scene = before;
    let bone = scene.bones.iter().position(|b| b.name == "Spine").unwrap();
    let was = scene.bones[bone].frame;
    skeleton::set_frame(&mut scene, bone, Xf::new(was.rot, was.pos + Vec3::Y * 0.2));
    assert!(!send::unsent(&scene, 0).is_empty());
    skeleton::set_frame(&mut scene, bone, was);
    assert!(send::unsent(&scene, 0).is_empty());
}

#[test]
fn a_picture_that_is_left_out_goes_up_by_itself() {
    let mut scene = open("man.fbx");
    let (sent, seen) = send_it(&scene, false, &|_| {});
    let up: Vec<_> = seen.iter().filter(|r| r.method == "POST").collect();
    assert_eq!(up.len(), 2);
    assert!(String::from_utf8_lossy(&up[1].form()[0].1).contains("\"assetType\":\"Image\""));
    scene.sent.take_in(sent.unwrap());
    assert!(mesh_parts(&scene).iter().any(|(_, _, t)| *t == format!("rbxassetid://{NEW_ID}")));
}

#[test]
fn trying_again_leaves_no_second_copy() {
    let scene = open("man.fbx");
    let seen: Arc<Mutex<Vec<Request>>> = Arc::default();
    let url = serve(0, good_day(0, seen.clone()));
    let servers = Servers { cloud: url.clone(), groups: url, pause: Duration::ZERO };
    let already = Mutex::default();
    let up = || seen.lock().unwrap().iter().filter(|r| r.method == "POST").count();
    let try_it = |fetch: &dyn Fn(u64) -> Result<Vec<u8>, NoAsset>| send::send(&servers, &Login::with_key("key"), USER, Creator::Me, "Man", &send::job(&scene, 0).unwrap(), fetch, &already);
    // Moderation can take longer than Kaye waits.
    assert!(matches!(try_it(&|_| Err(NoAsset::Private)), Err(Trouble::Lost(_))));
    assert!(matches!(try_it(&|_| Err(NoAsset::Key)), Err(Trouble::Download)));
    assert_eq!(up(), 1);
    let glb = seen.lock().unwrap().iter().find_map(|r| r.form().into_iter().find(|f| f.0.contains("model.glb")).map(|f| f.1)).unwrap();
    let made = roblox_makes(&glb, true, &|_| {});
    try_it(&|id| made.get(&id).cloned().ok_or(NoAsset::Missing)).unwrap();
    assert_eq!(up(), 1, "the one that went up is used");
}

#[test]
fn a_bone_deleted_while_animating_leaves_a_mesh_that_can_go_up() {
    let mut scene = open("man.fbx");
    let bone = skeleton::bones(&scene, 0).into_iter().next_back().unwrap();
    kaye::modifiers::delete_bones(&mut scene, &[bone]);
    scene.evaluate();
    send_it(&scene, true, &|_| {}).0.unwrap();
}

#[test]
fn what_roblox_spoils_is_not_used() {
    let scene = open("man.fbx");
    let words = |spoil: &dyn Fn(&mut RobloxMesh)| send_it(&scene, true, spoil).0.unwrap_err().text();
    assert!(words(&|m| { m.bones.clear(); m.weights.clear(); }).contains("keep its bones"));
    assert!(words(&|m| m.bones.iter_mut().for_each(|b| *b = "Bone".to_string())).contains("keep its bones"));
    assert!(words(&|m| m.positions.iter_mut().for_each(|p| *p = Vec3::new(-p.z, p.x, p.y))).contains("shape"));
    assert!(words(&|m| m.weights.reverse()).contains("other places"));
    // Another size is no harm, since a MeshPart's Size decides that.
    assert!(send_it(&scene, true, &|m| m.positions.iter_mut().for_each(|p| *p *= 0.28)).0.is_ok());
}

#[test]
fn a_heavy_mesh_goes_up_in_pieces() {
    let mut scene = open("man.obj");
    skeleton::ready_made(&mut scene, 0, Ready::Biped, None).unwrap();
    let bone = scene.bones[skeleton::bones(&scene, 0)[0]].name.clone();
    let part = weights::kept_parts(&scene, 0)[0];
    let id = kept::mesh_id(scene.parts[part].mesh_asset.as_deref().unwrap()).unwrap();
    let mesh = scene.meshes.iter_mut().find(|m| m.id == id).unwrap();
    let mesh = Arc::make_mut(&mut mesh.mesh);
    // Every triangle as four, until there are too many.
    while mesh.indices.len() / 3 <= 45_000 {
        let old = std::mem::take(&mut mesh.indices);
        for t in old.chunks_exact(3) {
            let mut between = |a: u32, b: u32| {
                let (a, b) = (a as usize, b as usize);
                mesh.positions.push((mesh.positions[a] + mesh.positions[b]) * 0.5);
                mesh.normals.push(mesh.normals[a]);
                mesh.uvs.push(mesh.uvs[a]);
                mesh.positions.len() as u32 - 1
            };
            let (x, y, z) = (between(t[0], t[1]), between(t[1], t[2]), between(t[2], t[0]));
            mesh.indices.extend([t[0], x, z, x, t[1], y, z, y, t[2], x, y, z]);
        }
    }
    mesh.bones = vec![bone];
    mesh.weights = vec![Weights { bones: [0; 4], amounts: [255, 0, 0, 0] }; mesh.positions.len()];
    let triangles = mesh.indices.len() / 3;
    let (_, whole) = mesh.bounds();
    let (total, sizes) = (RefCell::new(0), RefCell::new(Vec::new()));
    let sent = send_it(&scene, true, &|m| {
        *total.borrow_mut() += m.indices.len() / 3;
        sizes.borrow_mut().push((m.indices.len() / 3, m.bounds().1));
    }).0.unwrap();
    let sizes = sizes.into_inner();
    let pieces: Vec<_> = sizes.iter().filter(|(_, s)| s.distance(whole) < 1e-2).collect();
    assert!(pieces.len() >= 3 && pieces.iter().all(|(n, _)| *n <= 20_000), "{sizes:?}");
    assert_eq!(pieces.iter().map(|(n, _)| n - 2).sum::<usize>(), triangles);
    let before = mesh_parts(&scene).len();
    scene.sent.take_in(sent);
    assert_eq!(mesh_parts(&scene).len(), before + pieces.len() - 1, "each piece is a MeshPart of its own");
}

#[test]
fn the_middle_of_the_file_is_the_middle_of_the_body() {
    // A stick person whose top bone lies between the feet, with names that say nothing.
    let at = |x: f32, y: f32| Vec3::new(x, y, 0.0);
    let ups = [None, Some(0), Some(1), Some(2), Some(3), Some(3), Some(3), Some(1), Some(1), Some(5), Some(9), Some(9)];
    let spots = [at(0.0, 0.0), at(0.0, 3.0), at(0.0, 4.0), at(0.0, 5.0), at(0.0, 6.0), at(1.0, 5.5), at(-1.0, 5.5), at(0.5, 3.0), at(-0.5, 3.0), at(2.0, 5.5), at(2.1, 5.5), at(2.1, 5.4)];
    let held = [0.0, 3.0, 3.0, 4.0, 2.0, 2.0, 2.0, 4.0, 4.0, 0.5, 0.01, 0.01];
    assert_eq!(skeleton::main_spot(&ups, &spots, &held), Some(at(0.0, 4.0)));
    // A chain has no torso, and with no mesh there's only the first bone to go by.
    assert_eq!(skeleton::main_spot(&[None, Some(0), Some(1)], &spots[..3], &[0.0, 1.0, 1.0]), Some(spots[1]));
    assert_eq!(skeleton::main_spot(&ups, &spots, &[0.0; 12]), Some(spots[0]));
    assert_eq!(skeleton::main_spot(&[], &[], &[]), None);

    let scene = open("man.fbx");
    let glb = send::model_file(&scene, 0).unwrap();
    let (document, buffers, _) = gltf::import_slice(&glb).unwrap();
    let (mut low, mut high) = (f32::INFINITY, f32::NEG_INFINITY);
    for mesh in document.meshes() {
        let spots = mesh.primitives().next().unwrap().reader(|b| Some(&buffers[b.index()])).read_positions().unwrap().map(|p| p[1]).collect::<Vec<_>>();
        low = spots.iter().copied().fold(low, f32::min);
        high = spots.iter().copied().fold(high, f32::max);
    }
    let up = -low / (high - low);
    assert!((0.4..0.8).contains(&up), "the middle is {up} of the way up");
}
