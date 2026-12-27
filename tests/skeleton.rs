//! Bones and weights in the Rigging tab: making skeletons, attaching meshes to them, painting,
//! and what a Rig export then holds.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use glam::Vec3;
use kaye::animation::Animation;
use kaye::export;
use kaye::import::import_bytes;
use kaye::models::import_file;
use kaye::math::Xf;
use kaye::rbxmesh::RobloxMesh;
use kaye::scene::{BoneId, BoneKind, Scene};
use kaye::skeleton::{self, Ready};
use kaye::weights::{self, Brush, Dab, Skin, Stroke};
use kaye::{rigging, scale};

/// The sample figure with its own bones taken out.
fn bare() -> Scene {
    let mut scene = import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/models/man.glb")).unwrap().scene;
    scene.at_rest.0 = true;
    scene.evaluate();
    let bones = skeleton::bones(&scene, 0);
    skeleton::delete(&mut scene, &bones);
    assert!(skeleton::bones(&scene, 0).is_empty());
    scene
}

fn boned() -> Scene {
    let mut scene = import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/models/man.glb")).unwrap().scene;
    scene.at_rest.0 = true;
    scene.evaluate();
    scene
}

fn named(scene: &Scene, name: &str) -> BoneId {
    skeleton::bones(scene, 0).into_iter().find(|b| scene.bones[*b].name == name).unwrap_or_else(|| panic!("no bone {name}"))
}

fn near(a: Vec3, b: Vec3) {
    assert!(a.distance(b) < 0.01, "{a} isn't {b}");
}

fn full(mesh: &RobloxMesh) {
    assert_eq!(mesh.weights.len(), mesh.positions.len());
    assert!(mesh.weights.iter().all(|w| w.amounts.iter().map(|a| *a as u32).sum::<u32>() == 255));
}

/// A person made of boxes with arms hanging close to the hips, in one mesh. Facing -Z.
fn person() -> Scene {
    let mut scene = bare();
    let mut mesh = RobloxMesh::default();
    let mut add = |low: Vec3, high: Vec3| {
        let cuts = ((high - low) / 0.12).ceil().max(Vec3::ONE);
        for axis in 0..3 {
            for side in [0.0, 1.0] {
                let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                let start = mesh.positions.len() as u32;
                let (nu, nv) = (cuts[u] as u32, cuts[v] as u32);
                for i in 0..=nu {
                    for j in 0..=nv {
                        let mut t = Vec3::ZERO;
                        (t[axis], t[u], t[v]) = (side, i as f32 / nu as f32, j as f32 / nv as f32);
                        mesh.positions.push(low + (high - low) * t);
                        let mut normal = Vec3::ZERO;
                        normal[axis] = side * 2.0 - 1.0;
                        mesh.normals.push(normal);
                        mesh.uvs.push([0.0; 2]);
                    }
                }
                for i in 0..nu {
                    for j in 0..nv {
                        let at = start + i * (nv + 1) + j;
                        mesh.indices.extend([at, at + nv + 1, at + 1, at + 1, at + nv + 1, at + nv + 2]);
                    }
                }
            }
        }
    };
    add(Vec3::new(-1.0, 2.4, -0.4), Vec3::new(1.0, 4.4, 0.4));
    add(Vec3::new(-0.4, 4.3, -0.4), Vec3::new(0.4, 5.4, 0.4));
    for side in [-1.0f32, 1.0] {
        let pair = |a: f32, b: f32| (f32::min(a * side, b * side), f32::max(a * side, b * side));
        let (low, high) = pair(0.95, 1.7);
        add(Vec3::new(low, 3.8, -0.3), Vec3::new(high, 4.4, 0.3));
        let (low, high) = pair(1.2, 1.7);
        add(Vec3::new(low, 1.9, -0.3), Vec3::new(high, 4.0, 0.3));
        let (low, high) = pair(0.1, 0.8);
        add(Vec3::new(low, 0.0, -0.35), Vec3::new(high, 2.5, 0.35));
    }
    let part = weights::kept_parts(&scene, 0)[0];
    for other in weights::kept_parts(&scene, 0).into_iter().skip(1) {
        scene.parts[other].removed = true;
    }
    let (middle, size) = mesh.bounds();
    weights::keep(&mut scene, part, &mesh);
    scene.parts[part].size = size;
    rigging::set_part(&mut scene, part, Xf::new(glam::Quat::IDENTITY, middle));
    scene
}

/// The name of the bone that moves a vertex most.
fn main_bone(mesh: &RobloxMesh, vertex: usize) -> &str {
    let w = mesh.weights[vertex];
    let most = (0..4).max_by_key(|i| (w.amounts[*i], 4 - i)).unwrap();
    &mesh.bones[w.bones[most] as usize]
}

#[test]
fn deleting_every_bone_leaves_a_mesh_nothing_moves() {
    let scene = bare();
    let skins = weights::skins(&scene, 0);
    let spots: usize = skins.iter().map(|s| s.spots.len()).sum();
    assert_eq!(weights::check(&scene, 0, &skins).unmoved, spots);
}

#[test]
fn bones_go_where_they_are_put_and_point_at_the_next() {
    let mut scene = bare();
    let spots = [Vec3::new(0.0, 3.0, 0.0), Vec3::new(0.0, 4.0, 0.5), Vec3::new(1.0, 5.0, 0.5)];
    let a = skeleton::add(&mut scene, 0, None, spots[0], "Hip").unwrap();
    let b = skeleton::add(&mut scene, 0, Some(a), spots[1], "Hip").unwrap();
    let c = skeleton::add(&mut scene, 0, Some(b), spots[2], "").unwrap();
    for (bone, at) in [a, b, c].into_iter().zip(spots) {
        near(scene.bones[bone].frame.pos, at);
    }
    assert_eq!((scene.bones[b].name.as_str(), scene.bones[c].name.as_str()), ("Hip 2", "Bone"));
    near(scene.bones[a].frame.rot * Vec3::Y, (spots[1] - spots[0]).normalize());
    near(scene.bones[b].frame.rot * Vec3::Y, (spots[2] - spots[1]).normalize());
    near(scene.bones[a].tail(), spots[1]);

    // The ones below stay put, and none of them move the rest of the rig.
    rigging::set_pivot(&mut scene, b, Xf::new(glam::Quat::from_rotation_x(1.0), Vec3::new(0.3, 4.2, 0.1)));
    near(scene.bones[c].frame.pos, spots[2]);
    near(scene.bones[b].frame.pos, Vec3::new(0.3, 4.2, 0.1));

    // Between a bone and its branch there's no way round to a loop.
    assert!(skeleton::set_parent(&mut scene, a, Some(c)).is_err());
    skeleton::set_parent(&mut scene, c, Some(a)).unwrap();
    near(scene.bones[c].frame.pos, spots[2]);
    assert_eq!(skeleton::children(&scene, a), [b, c]);

    // Deleting the one in the middle hands its children up.
    let gone = skeleton::delete(&mut scene, &[a]);
    assert_eq!(gone, [a]);
    near(scene.bones[b].frame.pos, Vec3::new(0.3, 4.2, 0.1));
    assert_eq!(skeleton::parent(&scene, b), None);
}

#[test]
fn a_deleted_bone_gives_its_mesh_to_its_parent() {
    let mut scene = boned();
    let head = named(&scene, "Head");
    skeleton::delete(&mut scene, &[head]);
    for part in weights::kept_parts(&scene, 0) {
        let mesh = weights::kept_mesh(&scene, part).unwrap();
        full(mesh);
        assert!(!mesh.bones.contains(&"Head".to_string()));
    }
    let hat = weights::kept_parts(&scene, 0).into_iter().find(|p| scene.parts[*p].name == "Hat").unwrap();
    assert_eq!(main_bone(weights::kept_mesh(&scene, hat).unwrap(), 0), "Spine");
    assert!(weights::check(&scene, 0, &weights::skins(&scene, 0)).is_empty());
}

#[test]
fn a_new_name_goes_into_the_mesh() {
    let mut scene = boned();
    let (head, spine) = (named(&scene, "Head"), named(&scene, "Spine"));
    skeleton::rename(&mut scene, head, "Skull");
    skeleton::rename(&mut scene, spine, "Skull");
    assert_eq!((scene.bones[head].name.as_str(), scene.bones[spine].name.as_str()), ("Skull", "Skull 2"));
    assert!(weights::check(&scene, 0, &weights::skins(&scene, 0)).is_empty());
}

#[test]
fn mirroring_makes_the_other_side_once() {
    let mut scene = person();
    let body = skeleton::add(&mut scene, 0, None, Vec3::new(0.0, 3.0, 0.0), "Body").unwrap();
    let arm = skeleton::add(&mut scene, 0, Some(body), Vec3::new(1.3, 4.0, 0.1), "Arm").unwrap();
    let hand = skeleton::add(&mut scene, 0, Some(arm), Vec3::new(1.4, 2.0, -0.2), "Hand").unwrap();
    let made = skeleton::mirror(&mut scene, &[body, arm, hand]).unwrap();
    assert_eq!(made.len(), 2);
    assert_eq!((scene.bones[arm].name.as_str(), scene.bones[made[0]].name.as_str()), ("Arm.R", "Arm.L"));
    near(scene.bones[made[0]].frame.pos, Vec3::new(-1.3, 4.0, 0.1));
    near(scene.bones[made[1]].frame.pos, Vec3::new(-1.4, 2.0, -0.2));
    assert_eq!(skeleton::parent(&scene, made[1]), Some(made[0]));
    assert_eq!(skeleton::parent(&scene, made[0]), Some(body));
    let (right, left) = (scene.bones[arm].frame.rot * Vec3::Y, scene.bones[made[0]].frame.rot * Vec3::Y);
    near(left, right * Vec3::new(-1.0, 1.0, 1.0));

    // Again after a change moves the one that's there.
    skeleton::set_frame(&mut scene, hand, Xf::new(glam::Quat::IDENTITY, Vec3::new(1.5, 2.2, 0.0)));
    assert_eq!(skeleton::mirror(&mut scene, &[hand]).unwrap(), [made[1]]);
    near(scene.bones[made[1]].frame.pos, Vec3::new(-1.5, 2.2, 0.0));
    assert!(skeleton::mirror(&mut scene, &[body]).is_err());
}

#[test]
fn a_biped_fits_the_body_it_is_put_in() {
    let mut scene = person();
    let made = skeleton::ready_made(&mut scene, 0, Ready::Biped, None).unwrap();
    assert_eq!(made.len(), 15);
    assert!(skeleton::ready_made(&mut scene, 0, Ready::Biped, None).is_err());
    let at = |name: &str| scene.bones[named(&scene, name)].frame.pos;
    let inside = |p: Vec3, low: [f32; 3], high: [f32; 3]| assert!(p.cmpge(Vec3::from(low)).all() && p.cmple(Vec3::from(high)).all(), "{p}");
    inside(at("LowerTorso"), [-0.2, 2.4, -0.2], [0.2, 3.4, 0.2]);
    inside(at("Head"), [-0.2, 4.2, -0.2], [0.2, 4.8, 0.2]);
    inside(at("RightHand"), [1.2, 1.9, -0.3], [1.7, 2.7, 0.3]);
    inside(at("RightLowerArm"), [1.0, 2.7, -0.3], [1.7, 3.7, 0.3]);
    inside(at("RightLowerLeg"), [0.1, 1.0, -0.35], [0.8, 1.9, 0.35]);
    near(at("LeftHand"), at("RightHand") * Vec3::new(-1.0, 1.0, 1.0));
}

#[test]
fn attaching_goes_through_the_body_and_not_across_gaps() {
    let mut scene = person();
    skeleton::ready_made(&mut scene, 0, Ready::Biped, None).unwrap();
    weights::attach(&mut scene, 0).unwrap();
    let part = weights::kept_parts(&scene, 0)[0];
    let mesh = weights::kept_mesh(&scene, part).unwrap().clone();
    full(&mesh);
    let skin = Skin::of(&scene, part).unwrap();
    assert!(weights::check(&scene, 0, &[skin.clone()]).is_empty());
    for (vertex, spot) in skin.spot_of.iter().enumerate() {
        let at = skin.spots[*spot as usize];
        let main = main_bone(&mesh, vertex);
        // The hand is beside the hip, with a gap of 0.2 to the body and 0.4 to the leg.
        if at.x > 1.15 && at.y < 3.0 {
            assert!(main.starts_with("Right") && (main.ends_with("Arm") || main.ends_with("Hand")), "{at} went to {main}");
        }
        if at.x > 0.05 && at.x < 0.85 && at.y < 1.8 {
            assert!(main.starts_with("Right") && (main.ends_with("Leg") || main.ends_with("Foot")), "{at} went to {main}");
            assert_eq!(weights::share(&mesh, vertex, "RightHand"), 0.0, "{at}");
        }
        if at.y > 4.95 {
            assert_eq!(main, "Head", "{at}");
        }
    }
    // The same on both sides.
    let by_place: HashMap<[i32; 3], usize> = skin.spot_of.iter().enumerate().map(|(v, s)| ((skin.spots[*s as usize] * 1000.0).round().as_ivec3().to_array(), v)).collect();
    for ([x, y, z], v) in &by_place {
        let Some(other) = by_place.get(&[-x, *y, *z]) else { panic!("nothing opposite") };
        let (here, there) = (weights::share(&mesh, *v, "RightUpperArm"), weights::share(&mesh, *other, "LeftUpperArm"));
        assert!((here - there).abs() < 0.3, "{x} {y} {z}: {here} and {there}");
    }
}

fn brush(skins: &[Skin], at: Vec3, kind: Brush) -> Dab {
    let face = |f: &[u32; 3]| f.iter().map(|s| skins[0].spots[*s as usize]).sum::<Vec3>() / 3.0;
    let face = (0..skins[0].faces.len()).min_by(|a, b| face(&skins[0].faces[*a]).distance(at).total_cmp(&face(&skins[0].faces[*b]).distance(at))).unwrap();
    Dab { skin: 0, face, at, radius: 0.4, strength: 0.5, brush: kind }
}

#[test]
fn painting_adds_takes_away_and_smooths_on_both_sides() {
    let mut scene = person();
    skeleton::ready_made(&mut scene, 0, Ready::Biped, None).unwrap();
    weights::attach(&mut scene, 0).unwrap();
    let skins = weights::skins(&scene, 0);
    let part = skins[0].part;
    let mirror = Some((scene.rigs[0].placement, skeleton::middle(&scene, 0)));
    let spot = |at: Vec3| (0..skins[0].spot_of.len()).min_by(|a, b| skins[0].spots[skins[0].spot_of[*a] as usize].distance(at).total_cmp(&skins[0].spots[skins[0].spot_of[*b] as usize].distance(at))).unwrap();
    let (right, left) = (Vec3::new(0.45, 1.0, -0.35), Vec3::new(-0.45, 1.0, -0.35));
    let hand = named(&scene, "RightHand");
    let shares = |scene: &Scene, at: Vec3, bone: &str| weights::share(weights::kept_mesh(scene, part).unwrap(), spot(at), bone);

    let mut stroke = Stroke::new(&skins);
    for _ in 0..12 {
        stroke.dab(&mut scene, &skins, hand, brush(&skins, right, Brush::Add), mirror);
    }
    assert!(shares(&scene, right, "RightHand") > 0.95);
    assert!(shares(&scene, left, "LeftHand") > 0.95);
    assert_eq!(shares(&scene, left, "RightHand"), 0.0);
    // Never through to the arm beside it, or the back of the leg past the brush.
    assert_eq!(shares(&scene, Vec3::new(0.45, 1.0, 0.35), "RightHand"), 0.0);
    full(weights::kept_mesh(&scene, part).unwrap());

    let mut stroke = Stroke::new(&skins);
    for _ in 0..12 {
        stroke.dab(&mut scene, &skins, hand, brush(&skins, right, Brush::Remove), mirror);
    }
    assert!(shares(&scene, right, "RightHand") < 0.05);
    full(weights::kept_mesh(&scene, part).unwrap());

    // A light touch still gets there in the end.
    let mut stroke = Stroke::new(&skins);
    for _ in 0..600 {
        stroke.dab(&mut scene, &skins, hand, Dab { strength: 0.01, ..brush(&skins, right, Brush::Add) }, None);
    }
    assert!(shares(&scene, right, "RightHand") > 0.9);
    let mut stroke = Stroke::new(&skins);
    for _ in 0..10 {
        stroke.dab(&mut scene, &skins, hand, brush(&skins, right, Brush::Smooth), None);
    }
    assert!(shares(&scene, right, "RightHand") < 0.9);
    full(weights::kept_mesh(&scene, part).unwrap());
}

#[test]
fn one_click_gives_a_piece_to_one_bone() {
    let mut scene = person();
    skeleton::ready_made(&mut scene, 0, Ready::Biped, None).unwrap();
    weights::attach(&mut scene, 0).unwrap();
    let skin = weights::skins(&scene, 0).remove(0);
    // The two boxes of each arm touch, so they're one.
    assert_eq!(skin.pieces, 6);
    let head = named(&scene, "Head");
    let top = (0..skin.spots.len()).max_by(|a, b| skin.spots[*a].y.total_cmp(&skin.spots[*b].y)).unwrap();
    weights::give_piece(&mut scene, &skin, top as u32, head);
    let mesh = weights::kept_mesh(&scene, skin.part).unwrap();
    for (v, s) in skin.spot_of.iter().enumerate() {
        if skin.piece[*s as usize] == skin.piece[top] {
            assert_eq!(weights::share(mesh, v, "Head"), 1.0);
        }
    }
}

#[test]
fn check_finds_what_nothing_moves_and_fix_mends_it() {
    let mut scene = boned();
    let skins = weights::skins(&scene, 0);
    let id = scene.parts[skins[0].part].mesh_asset.clone().unwrap();
    let id = kaye::models::kept::mesh_id(&id).unwrap();
    let mesh = Arc::make_mut(&mut scene.meshes.iter_mut().find(|m| m.id == id).unwrap().mesh);
    for (weights, spot) in mesh.weights.iter_mut().zip(&skins[0].spot_of) {
        if *spot < 10 {
            *weights = Default::default();
        }
    }
    mesh.bones[1] = "Elsewhere".to_string();
    let found = weights::check(&scene, 0, &skins);
    assert_eq!(found.unmoved, 10);
    assert!(found.lost > 0);
    weights::fix(&mut scene, 0, &skins);
    assert!(weights::check(&scene, 0, &skins).is_empty());
    let mut empty = bare();
    let skins = weights::skins(&empty, 0);
    skeleton::add(&mut empty, 0, None, Vec3::new(0.0, 3.0, 0.0), "All").unwrap();
    weights::fix(&mut empty, 0, &skins);
    assert!(weights::check(&empty, 0, &skins).is_empty());
}

#[test]
fn undo_puts_bones_and_weights_back() {
    let mut scene = person();
    let before = scene.rig_state();
    skeleton::ready_made(&mut scene, 0, Ready::Biped, None).unwrap();
    let boned = scene.rig_state();
    weights::attach(&mut scene, 0).unwrap();
    let after = scene.rig_state();
    scene.restore_rig_state(&boned);
    assert!(!weights::check(&scene, 0, &weights::skins(&scene, 0)).is_empty());
    scene.restore_rig_state(&before);
    assert!(skeleton::bones(&scene, 0).is_empty());
    scene.restore_rig_state(&after);
    scene.evaluate();
    assert_eq!(skeleton::bones(&scene, 0).len(), 15);
    assert!(weights::check(&scene, 0, &weights::skins(&scene, 0)).is_empty());
}

/// Exports the rig and reads it back.
fn exported(scene: &Scene) -> Scene {
    let mut out = scene.clone();
    out.evaluate();
    let bytes = export::model_file(&out, &Animation::default(), 0).unwrap();
    let mut back = import_bytes(&bytes, "back.rbxm").unwrap().scene;
    back.evaluate();
    back
}

fn same_bones(a: &Scene, b: &Scene) {
    let list = |s: &Scene| {
        let mut list: Vec<(String, Option<String>)> = skeleton::bones(s, 0).into_iter().map(|x| (s.bones[x].name.clone(), skeleton::parent(s, x).map(|p| s.bones[p].name.clone()))).collect();
        list.sort();
        list
    };
    assert_eq!(list(a), list(b));
    for (name, _) in list(a) {
        near(a.bones[named(a, &name)].frame.pos, b.bones[named(b, &name)].frame.pos);
    }
}

#[test]
fn an_export_holds_the_skeleton_as_changed() {
    let mut scene = boned();
    let hips = named(&scene, "Hips");
    skeleton::ready_made(&mut scene, 0, Ready::Tail, Some(hips)).unwrap();
    let (spine, head) = (named(&scene, "Spine"), named(&scene, "Head"));
    skeleton::rename(&mut scene, head, "Skull");
    skeleton::set_frame(&mut scene, head, Xf::new(glam::Quat::from_rotation_z(0.4), Vec3::new(0.2, 5.5, 0.1)));
    skeleton::delete(&mut scene, &[spine]);
    same_bones(&scene, &exported(&scene));
    assert_eq!(skeleton::bones(&scene, 0).len(), 8);

    // One laid out from nothing, and then made bigger.
    let mut scene = person();
    skeleton::ready_made(&mut scene, 0, Ready::Biped, None).unwrap();
    same_bones(&scene, &exported(&scene));
    scale::scale_rig(&mut scene, &mut Animation::default(), 0, 2.0);
    scene.evaluate();
    same_bones(&scene, &exported(&scene));
}

#[test]
fn bones_made_here_are_ordinary_bones() {
    let mut scene = person();
    skeleton::ready_made(&mut scene, 0, Ready::Biped, None).unwrap();
    weights::attach(&mut scene, 0).unwrap();
    scene.at_rest.0 = false;
    let arm = named(&scene, "RightUpperArm");
    assert_eq!(scene.bones[arm].kind, BoneKind::Skinned);
    let hand = scene.bones[named(&scene, "RightHand")].frame.pos;
    scene.set_bone_pose(arm, Xf::new(glam::Quat::from_rotation_z(1.0), Vec3::ZERO));
    scene.evaluate();
    assert!(scene.bones[named(&scene, "RightHand")].frame.pos.distance(hand) > 0.5);
}
