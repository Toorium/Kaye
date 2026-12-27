//! What's kept back for a later update isn't offered, and nothing is lost by it.
#![cfg(not(feature = "later"))]

use std::path::Path;

use kaye::animation::Animation;
use kaye::import::{EXTENSIONS, import_bytes, import_file};
use kaye::instances::Kind;
use kaye::scene::BoneKind;
use kaye::export;
use rbx_dom_weak::types::{CFrame, Matrix3, Variant, Vector3};
use rbx_dom_weak::{InstanceBuilder, WeakDom};

#[test]
fn models_from_other_programs_say_what_to_do() {
    for name in ["man.fbx", "man.glb", "man.obj"] {
        let why = import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/models").join(name)).err().unwrap();
        assert!(why.contains("Studio"), "{why}");
        assert!(!EXTENSIONS.contains(&name.rsplit('.').next().unwrap()));
    }
}

fn piece(name: &str) -> InstanceBuilder {
    InstanceBuilder::new("Part").with_name(name).with_property("CFrame", CFrame::new(Vector3::new(0.0, 1.0, 0.0), Matrix3::identity())).with_property("Size", Vector3::new(1.0, 1.0, 1.0))
}

#[test]
fn effects_stay_in_a_model_without_becoming_objects() {
    let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
    let root = dom.root_ref();
    let model = dom.insert(root, InstanceBuilder::new("Model").with_name("Torch"));
    let part = dom.insert(model, piece("Handle"));
    let head = dom.insert(model, piece("Head"));
    dom.insert(part, InstanceBuilder::new("Motor6D").with_property("Part0", Variant::Ref(part)).with_property("Part1", Variant::Ref(head)));
    dom.insert(part, InstanceBuilder::new("ParticleEmitter").with_name("Fire"));
    dom.insert(part, InstanceBuilder::new("PointLight").with_name("Glow"));
    let mut bytes = Vec::new();
    rbx_binary::to_writer(&mut bytes, &dom, &[model]).unwrap();
    let scene = import_bytes(&bytes, "torch.rbxm").unwrap().scene;
    let made: Vec<Kind> = scene.bones.iter().filter_map(|b| if let BoneKind::Instance(kind) = b.kind { Some(kind) } else { None }).collect();
    assert_eq!(made, [Kind::PointLight]);
    let back = rbx_binary::from_reader(&export::model_file(&scene, &Animation::default(), 0).unwrap()[..]).unwrap();
    let count = |class: &str| back.descendants().filter(|i| i.class == class).count();
    assert_eq!((count("ParticleEmitter"), count("PointLight")), (1, 1));
}

#[test]
fn only_whats_here_is_offered() {
    assert_eq!(Kind::offered().collect::<Vec<_>>(), [Kind::Attachment, Kind::PointLight, Kind::SpotLight, Kind::SurfaceLight]);
    use kaye::settings::Action;
    assert!(!Action::AddBone.is_offered() && !Action::PaintWeights.is_offered() && Action::JoinParts.is_offered());
}

/// Roblox lets only 10 people sign in until it has reviewed Kaye.
#[test]
fn signing_in_waits_for_roblox() {
    if std::env::var_os("KAYE_ROBLOX_APP").is_none() {
        assert!(!kaye::login::available());
    }
}
