//! Attachments, lights and effects as objects: coming in from models, going with what they're
//! in, keys, undo, copies, deleting and older projects.

// Particles are kept back for a later update, and most of this is about them.
#![cfg_attr(not(feature = "later"), allow(unused_imports, dead_code))]

use std::path::Path;

use glam::{Quat, Vec3};
use kaye::animation::Animation;
use kaye::export::{self, Item};
use kaye::import::{import_bytes, import_file};
use kaye::instances::{self, Flipbook, Holder, Kind, Object, Orientation};
use kaye::math::Xf;
use kaye::modifiers;
use kaye::props::Prop;
use kaye::scene::{BoneId, BoneKind, Drive, Face, RigKind, Scene};
use rbx_dom_weak::types::{Attributes, CFrame, Color3, ColorSequence, ColorSequenceKeypoint, ContentId, Enum, Matrix3, NumberRange, NumberSequence, NumberSequenceKeypoint, Variant, Vector2, Vector3};
use rbx_dom_weak::{Instance, InstanceBuilder, WeakDom};
use ustr::ustr;

fn bytes(items: Vec<InstanceBuilder>) -> Vec<u8> {
    let dom = WeakDom::new(InstanceBuilder::new("DataModel").with_children(items));
    let mut bytes = Vec::new();
    rbx_binary::to_writer(&mut bytes, &dom, dom.root().children()).unwrap();
    bytes
}

fn cframe(x: f32, y: f32, z: f32) -> CFrame {
    CFrame::new(Vector3::new(x, y, z), Matrix3::identity())
}

fn emitter() -> InstanceBuilder {
    let size = NumberSequence { keypoints: vec![NumberSequenceKeypoint::new(0.0, 0.5, 0.1), NumberSequenceKeypoint::new(1.0, 3.0, 0.0)] };
    let color = ColorSequence { keypoints: vec![ColorSequenceKeypoint::new(0.0, Color3::new(1.0, 0.5, 0.0)), ColorSequenceKeypoint::new(1.0, Color3::new(1.0, 0.0, 0.0))] };
    let own = Attributes::new().with("EmitCount", 35.0f64).with("EmitDelay", 0.25f64);
    InstanceBuilder::new("ParticleEmitter")
        .with_name("Fire")
        .with_property("Enabled", false)
        .with_property("Rate", 60.0f32)
        .with_property("Speed", NumberRange::new(2.0, 8.0))
        .with_property("SpreadAngle", Vector2::new(15.0, -30.0))
        .with_property("Acceleration", Vector3::new(0.0, 4.0, 0.0))
        .with_property("Size", size)
        .with_property("Color", color)
        .with_property("EmissionDirection", Variant::Enum(Enum::from_u32(5)))
        .with_property("Orientation", Variant::Enum(Enum::from_u32(2)))
        .with_property("FlipbookLayout", Variant::Enum(Enum::from_u32(2)))
        .with_property("Texture", ContentId::from("rbxassetid://123"))
        .with_property("Attributes", own)
}

fn part(name: &str) -> InstanceBuilder {
    InstanceBuilder::new("Part").with_name(name).with_property("Size", Vector3::new(4.0, 2.0, 6.0)).with_property("CFrame", cframe(0.0, 1.0, 0.0))
}

fn torch() -> Scene {
    let holds = InstanceBuilder::new("Attachment").with_name("Tip").with_property("CFrame", cframe(0.0, 2.0, 0.0)).with_child(emitter()).with_child(InstanceBuilder::new("PointLight").with_property("Range", 12.0f32));
    let bare = InstanceBuilder::new("Attachment").with_name("Grip");
    let model = InstanceBuilder::new("Model").with_name("Torch").with_child(part("Stick").with_child(holds).with_child(bare));
    import_bytes(&bytes(vec![model]), "torch").unwrap().scene
}

fn named(scene: &Scene, name: &str) -> BoneId {
    scene.bones.iter().position(|b| !b.removed && matches!(b.kind, BoneKind::Instance(_)) && b.name == name).unwrap_or_else(|| panic!("no {name}"))
}

fn r6() -> Scene {
    import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/R6Rig.rbxm")).unwrap().scene
}

fn arm(scene: &Scene) -> (BoneId, usize) {
    let bone = scene.bones.iter().position(|b| b.name == "Right Shoulder").unwrap();
    (bone, scene.parts.iter().position(|p| p.drive == Drive::Bone(bone)).unwrap())
}

#[cfg(feature = "later")]
#[test]
fn effects_come_in_with_everything_studio_set() {
    let scene = torch();
    let (tip, fire) = (named(&scene, "Tip"), named(&scene, "Fire"));
    assert_eq!(instances::holder(&scene, tip), Some(Holder::Part(0)));
    assert_eq!(instances::holder(&scene, fire), Some(Holder::Bone(tip)));
    assert_eq!(scene.bones[fire].frame.pos, Vec3::new(0.0, 3.0, 0.0), "where the Attachment is");
    assert_eq!(scene.attachments.len(), 1, "one with nothing in it stays a plain Attachment");
    let number = |p| instances::number(&scene, fire, p);
    assert_eq!(number(Prop::Enabled), Vec3::ZERO);
    assert_eq!(number(Prop::Rate).x, 60.0);
    assert_eq!(number(Prop::Speed), Vec3::new(2.0, 8.0, 0.0));
    assert_eq!(number(Prop::SpreadAngle), Vec3::new(15.0, -30.0, 0.0));
    assert_eq!(number(Prop::Acceleration), Vec3::Y * 4.0);
    assert_eq!(number(Prop::Emit).x, 35.0);
    assert_eq!(number(Prop::LightInfluence).x, 0.0, "a file says what it has when that's not a script's default");
    let object = scene.bones[fire].object.as_deref().unwrap();
    let look = object.look.as_ref().unwrap();
    assert_eq!((object.face, object.delay), (Face::Front, 0.25));
    assert_eq!((look.orientation, look.texture.as_deref()), (Orientation::Along, Some("rbxassetid://123")));
    assert_eq!((look.flipbook.columns, look.flipbook.rows), (4, 4));
    assert_eq!(look.flipbook.speed, Flipbook::default().speed);
    assert_eq!((look.size[0].envelope, look.size[1].value), (0.1, 3.0));
    assert_eq!(look.color[0].1, [1.0, 0.5, 0.0]);
    assert_eq!(instances::lights(&scene).len(), 1);
}

#[cfg(feature = "later")]
#[test]
fn effects_with_no_part_stand_by_themselves() {
    let alone = InstanceBuilder::new("Attachment").with_name("Boom").with_child(emitter()).with_child(emitter().with_name("Smoke"));
    let scene = import_bytes(&bytes(vec![alone]), "boom").unwrap().scene;
    assert_eq!((scene.rigs.len(), scene.rigs[0].kind), (1, RigKind::Object));
    let boom = named(&scene, "Boom");
    assert_eq!(instances::effects_in(&scene, boom).len(), 2);
    assert!(scene.bones[boom].frame.pos.y > 1.0, "off the floor");
    let only = import_bytes(&bytes(vec![emitter()]), "fire").unwrap().scene;
    assert_eq!(instances::holder(&only, named(&only, "Fire")), None);
}

#[test]
fn a_light_in_a_hand_goes_with_it() {
    let mut scene = r6();
    let (bone, hand) = arm(&scene);
    let light = instances::add(&mut scene, Kind::SpotLight, Some(Holder::Part(hand)), "Torch", Object::new(Kind::SpotLight), Xf::IDENTITY);
    let held = instances::add(&mut scene, Kind::Attachment, Some(Holder::Part(hand)), "Palm", Object::new(Kind::Attachment), Xf::new(Quat::IDENTITY, Vec3::NEG_Y));
    let inside = instances::add(&mut scene, Kind::Emitter, Some(Holder::Bone(held)), "Glow", Object::new(Kind::Emitter), Xf::IDENTITY);
    scene.set_bone_pose(bone, Xf::new(Quat::from_rotation_x(1.2), Vec3::ZERO));
    // A pose on something that has no place of its own does nothing, as Roblox has none.
    scene.set_bone_pose(light, Xf::new(Quat::IDENTITY, Vec3::ONE));
    let part = scene.parts[hand].world;
    assert!(scene.bones[light].frame.approx_eq(part));
    assert!(scene.bones[inside].frame.pos.distance(part.point(Vec3::NEG_Y)) < 1e-4);
    let placed = instances::lights(&scene);
    assert!(placed[0].dir.distance(part.rot * Vec3::NEG_Z) < 1e-4);
    instances::set_number(&mut scene, light, Prop::Enabled, Vec3::ZERO);
    assert!(instances::lights(&scene).is_empty());
}

#[cfg(feature = "later")]
#[test]
fn settings_have_keys_and_switches_hold_between_them() {
    let mut scene = torch();
    let mut animation = Animation::default();
    animation.ensure_clips(&scene);
    let (light, fire) = (named(&scene, "PointLight"), named(&scene, "Fire"));
    let range = instances::add_control(&mut scene, light, Prop::Range);
    assert_eq!(instances::number(&scene, light, Prop::Range).x, 12.0, "it starts as it was");
    animation.set_key(range, 0, Xf::new(Quat::IDENTITY, Vec3::X * 10.0));
    animation.set_key(range, 10, Xf::new(Quat::IDENTITY, Vec3::X * 20.0));
    instances::play(&mut scene, &mut animation, fire, 6, true);
    instances::play(&mut scene, &mut animation, fire, 12, false);
    let mut at = |frame: f32| {
        animation.apply(&mut scene, frame);
        ((instances::number(&scene, light, Prop::Range).x * 100.0).round() / 100.0, instances::number(&scene, fire, Prop::Enabled).x)
    };
    assert_eq!(at(5.0), (15.0, 0.0));
    assert_eq!(at(5.9).1, 0.0);
    assert_eq!(at(6.0).1, 1.0);
    assert_eq!(at(11.9).1, 1.0);
    assert_eq!(at(30.0), (20.0, 0.0));
}

#[cfg(feature = "later")]
#[test]
fn a_burst_waits_out_its_delay_and_quiets_a_new_emitter() {
    let mut scene = torch();
    let mut animation = Animation::default();
    animation.ensure_clips(&scene);
    let fire = named(&scene, "Fire");
    instances::burst(&mut scene, &mut animation, fire, 10);
    let emit = instances::control_of(&scene, fire, Prop::Emit).unwrap();
    let wait = (0.25 * animation.fps as f32).round() as i32;
    let keys: Vec<_> = animation.tracks[&emit].keys.iter().map(|k| (k.frame, k.pose.pos.x)).collect();
    assert_eq!(keys, [(10 + wait, 35.0)]);

    let new = instances::add(&mut scene, Kind::Emitter, None, "New", Object::new(Kind::Emitter), Xf::IDENTITY);
    assert_eq!(instances::number(&scene, new, Prop::Enabled).x, 1.0);
    instances::burst(&mut scene, &mut animation, new, 0);
    assert_eq!(instances::number(&scene, new, Prop::Enabled).x, 0.0, "only the burst comes out");
}

#[cfg(feature = "later")]
#[test]
fn what_is_in_something_goes_when_it_does() {
    let mut scene = torch();
    let tip = named(&scene, "Tip");
    let gone = modifiers::delete_bones(&mut scene, &[tip]);
    assert!(scene.bones.iter().all(|b| b.removed), "the fire, the light and every setting went too");
    assert_eq!(gone.len(), scene.bones.len());

    let mut scene = torch();
    let before = scene.rig_state();
    modifiers::delete_part(&mut scene, 0);
    assert!(scene.bones.iter().all(|b| b.removed));
    scene.restore_rig_state(&before);
    assert!(!scene.bones[named(&scene, "Fire")].removed);

    let mut scene = torch();
    let fire = named(&scene, "Fire");
    let row = instances::control_of(&scene, fire, Prop::Enabled).unwrap();
    modifiers::delete_bones(&mut scene, &[row]);
    assert!(scene.bones[fire].removed, "its row in the timeline stands for it");
}

#[test]
fn a_beam_lets_go_of_an_attachment_that_is_deleted() {
    let mut scene = torch();
    let tip = named(&scene, "Tip");
    let other = instances::add(&mut scene, Kind::Attachment, Some(Holder::Part(0)), "Other", Object::new(Kind::Attachment), Xf::IDENTITY);
    let beam = instances::add(&mut scene, Kind::Beam, Some(Holder::Part(0)), "Beam", Object { ends: [Some(tip), Some(other)], ..Object::new(Kind::Beam) }, Xf::IDENTITY);
    modifiers::delete_bones(&mut scene, &[other]);
    assert_eq!(scene.bones[beam].object.as_ref().unwrap().ends, [Some(tip), None]);
}

#[cfg(feature = "later")]
#[test]
fn separate_modifiers_leave_effects_alone() {
    let mut scene = torch();
    let mut animation = Animation::default();
    animation.ensure_clips(&scene);
    animation.separate = true;
    let first = animation.active_clip(0).unwrap();
    let second = animation.add_clip(0);
    animation.switch_clip(&mut scene, first);
    animation.switch_clip(&mut scene, second);
    let fire = named(&scene, "Fire");
    assert!(instances::control_of(&scene, fire, Prop::Enabled).is_some());
    assert!(instances::control_of(&scene, fire, Prop::Emit).is_some());
}

#[cfg(feature = "later")]
#[test]
fn copies_have_their_own_and_grow_with_the_rig() {
    let mut scene = torch();
    let mut animation = Animation::default();
    animation.ensure_clips(&scene);
    let tip = named(&scene, "Tip");
    let beam = Object { ends: [Some(tip), Some(tip)], ..Object::new(Kind::Beam) };
    instances::add(&mut scene, Kind::Beam, Some(Holder::Bone(tip)), "Beam", beam, Xf::IDENTITY);
    let copied = kaye::duplicate::copy(&scene, &animation, &[0]);
    let new = copied.paste(&mut scene, &mut animation, Vec3::ZERO, true)[0];
    let find = |scene: &Scene, name: &str| scene.rigs[new].bones.iter().copied().find(|b| scene.bones[*b].name == name && matches!(scene.bones[*b].kind, BoneKind::Instance(_))).unwrap();
    let (new_tip, new_beam, new_fire) = (find(&scene, "Tip"), find(&scene, "Beam"), find(&scene, "Fire"));
    assert_ne!(new_tip, tip);
    assert_eq!(scene.bones[new_beam].object.as_ref().unwrap().ends, [Some(new_tip); 2]);
    assert_eq!(instances::holder(&scene, new_fire), Some(Holder::Bone(new_tip)));

    kaye::scale::scale_rig(&mut scene, &mut animation, new, 2.0);
    assert_eq!(scene.bones[new_tip].pose.pos, Vec3::Y * 4.0);
    assert_eq!(instances::number(&scene, new_fire, Prop::Speed), Vec3::new(4.0, 16.0, 0.0));
    assert_eq!(scene.bones[new_fire].object.as_ref().unwrap().look.as_ref().unwrap().size[1].value, 6.0);
    assert_eq!(instances::number(&scene, named(&scene, "Fire"), Prop::Speed).x, 2.0, "the first one stays as it was");
}

#[cfg(feature = "later")]
#[test]
fn a_second_model_keeps_its_effects_to_itself() {
    let mut scene = r6();
    scene.append(torch());
    scene.evaluate();
    let (tip, fire) = (named(&scene, "Tip"), named(&scene, "Fire"));
    assert_eq!(instances::holder(&scene, fire), Some(Holder::Bone(tip)));
    assert_eq!(scene.bones[fire].frame.pos, Vec3::new(0.0, 3.0, 0.0));
    let saved: Scene = serde_json::from_value(serde_json::to_value(&scene).unwrap()).unwrap();
    assert_eq!(saved.bones[fire].object, scene.bones[fire].object);
}

fn sent(scene: &Scene, animation: &Animation) -> WeakDom {
    let items: Vec<Item> = (0..scene.rigs.len()).map(Item::Rig).collect();
    let (bytes, left_out) = export::items_file(scene, animation, &items).unwrap();
    assert!(left_out.is_empty(), "{left_out:?}");
    rbx_binary::from_reader(bytes.as_slice()).unwrap()
}

fn only<'a>(dom: &'a WeakDom, class: &str) -> &'a Instance {
    let found: Vec<&Instance> = dom.descendants().filter(|i| i.class == class).collect();
    assert_eq!(found.len(), 1, "one {class}");
    found[0]
}

fn source(inst: &Instance) -> &str {
    match inst.properties.get(&ustr("Source")) {
        Some(Variant::String(text)) => text,
        _ => panic!("no source"),
    }
}

fn parent<'a>(dom: &'a WeakDom, inst: &Instance) -> &'a Instance {
    dom.get_by_ref(inst.parent()).unwrap()
}

#[cfg(feature = "later")]
#[test]
fn effects_go_back_to_roblox_as_they_came() {
    let (scene, animation) = (torch(), Animation::default());
    let dom = sent(&scene, &animation);
    let was = WeakDom::new(emitter());
    let (was, now) = (was.root(), only(&dom, "ParticleEmitter"));
    for (name, value) in &was.properties {
        // Files keep a texture under its newer name.
        let newer = ustr(&format!("{name}Content"));
        let now = now.properties.get(name).or(now.properties.get(&newer)).unwrap_or_else(|| panic!("{name} is gone"));
        let same = match (value, now) {
            (Variant::ColorSequence(a), Variant::ColorSequence(b)) => a.keypoints.iter().zip(&b.keypoints).all(|(a, b)| (a.color.g - b.color.g).abs() < 0.01),
            (Variant::ContentId(a), Variant::Content(b)) => b.as_uri() == Some(a.as_str()),
            (a, b) => a == b,
        };
        assert!(same, "{name}: {value:?} became {now:?}");
    }
    assert_eq!(parent(&dom, now).name, "Tip");
    assert_eq!(dom.descendants().filter(|i| i.class == "Attachment").count(), 2);
    assert!(!dom.descendants().any(|i| i.class == "ModuleScript"), "nothing's animated");
    // And back in again just the same.
    let again = import_bytes(&{
        let mut out = Vec::new();
        rbx_binary::to_writer(&mut out, &dom, dom.root().children()).unwrap();
        out
    }, "again").unwrap().scene;
    assert_eq!(again.bones[named(&again, "Fire")].object.as_ref().unwrap().look, scene.bones[named(&scene, "Fire")].object.as_ref().unwrap().look);
}

#[test]
fn what_kaye_adds_or_deletes_is_added_and_deleted_there() {
    let (mut scene, animation) = (torch(), Animation::default());
    let (tip, light) = (named(&scene, "Tip"), named(&scene, "PointLight"));
    modifiers::delete_bones(&mut scene, &[light]);
    let far = instances::add(&mut scene, Kind::Attachment, Some(Holder::Part(0)), "Far", Object::new(Kind::Attachment), Xf::new(Quat::IDENTITY, Vec3::X * 3.0));
    instances::add(&mut scene, Kind::Beam, Some(Holder::Bone(tip)), "Link", Object { ends: [Some(tip), Some(far)], ..Object::new(Kind::Beam) }, Xf::IDENTITY);
    let boom = instances::add(&mut scene, Kind::Emitter, None, "Boom", Object::new(Kind::Emitter), Xf::new(Quat::IDENTITY, Vec3::Y * 7.0));
    let there = instances::add(&mut scene, Kind::Attachment, None, "There", Object::new(Kind::Attachment), Xf::new(Quat::IDENTITY, Vec3::Y * 9.0));
    instances::add(&mut scene, Kind::Beam, Some(Holder::Bone(tip)), "Across", Object { ends: [Some(tip), Some(there)], ..Object::new(Kind::Beam) }, Xf::IDENTITY);
    scene.evaluate();
    let dom = sent(&scene, &animation);
    let find = |name: &str, class: &str| dom.descendants().find(|i| i.name == name && i.class == class).unwrap_or_else(|| panic!("no {name}"));
    assert!(!dom.descendants().any(|i| i.class == "PointLight"));
    for (beam, to) in [("Link", "Far"), ("Across", "There")] {
        let end = |name: &str| match find(beam, "Beam").properties.get(&ustr(name)) {
            Some(Variant::Ref(r)) => dom.get_by_ref(*r).unwrap().name.as_str(),
            other => panic!("{other:?}"),
        };
        assert_eq!((end("Attachment0"), end("Attachment1")), ("Tip", to));
    }
    let part = parent(&dom, parent(&dom, find("Boom", "ParticleEmitter")));
    assert_eq!(part.class, "Part");
    match (&part.properties[&ustr("CFrame")], &part.properties[&ustr("Transparency")]) {
        (Variant::CFrame(at), Variant::Float32(clear)) => assert_eq!((at.position.y, *clear), (scene.bones[boom].frame.pos.y, 1.0)),
        other => panic!("{other:?}"),
    }
}

#[cfg(feature = "later")]
#[test]
fn whats_keyed_comes_with_a_script_that_plays_it() {
    let mut scene = torch();
    let mut animation = Animation::default();
    animation.ensure_clips(&scene);
    let (fire, light) = (named(&scene, "Fire"), named(&scene, "PointLight"));
    instances::play(&mut scene, &mut animation, fire, 0, true);
    instances::play(&mut scene, &mut animation, fire, 20, false);
    instances::burst(&mut scene, &mut animation, fire, 30);
    let range = instances::add_control(&mut scene, light, Prop::Range);
    animation.set_key(range, 0, Xf::new(Quat::IDENTITY, Vec3::X * 10.0));
    animation.set_key(range, 10, Xf::new(Quat::IDENTITY, Vec3::X * 20.0));
    let fade = kaye::props::add_fade(&mut scene, kaye::props::Fades::Part(0));
    animation.set_key(fade, 0, Xf::IDENTITY);
    animation.set_key(fade, 10, Xf::new(Quat::IDENTITY, Vec3::X));
    // It's a model with no joints, so this script is all there is.
    let path = std::env::temp_dir().join(format!("kaye-effects-{}.rbxm", std::process::id()));
    export::write_model(&path, &scene, &animation, 0).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).ok();
    let dom = rbx_binary::from_reader(bytes.as_slice()).unwrap();
    assert_eq!(only(&dom, "ParticleEmitter").properties[&ustr("Enabled")], Variant::Bool(false), "it isn't going before it's played");
    let player = dom.descendants().find(|i| i.name == "EffectPlayer").unwrap();
    let text = source(player);
    let wait = (0.25 * animation.fps).round() as i32;
    for said in ["Property = \"Enabled\", Kind = \"Switch\"", "Property = \"Range\", Kind = \"Number\"", "Property = \"Transparency\"", &format!("Frame = {}, Count = 35", 30 + wait)] {
        assert!(text.contains(said), "{said} in {text}");
    }
    let targets: Vec<&str> = player.children().iter().filter_map(|c| dom.get_by_ref(*c)).filter(|i| i.class == "ObjectValue").map(|i| match i.properties[&ustr("Value")] {
        Variant::Ref(r) => dom.get_by_ref(r).unwrap().class.as_str(),
        _ => panic!(),
    }).collect();
    assert_eq!({ let mut t = targets.clone(); t.sort_unstable(); t }, ["Part", "ParticleEmitter", "PointLight"]);
    if let Ok(to) = std::env::var("KAYE_PLAYER_TO") {
        let data = dom.descendants().find(|i| i.name == "Data1_1").unwrap();
        std::fs::write(to, format!("{targets:?}\n====\n{text}\n====\n{}", source(data))).unwrap();
    }
    // Sent out again after it's been back in, there's still only one.
    let again = import_bytes(&bytes, "again").unwrap();
    let mut animation = Animation::default();
    animation.ensure_clips(&again.scene);
    let dom = sent(&again.scene, &animation);
    assert!(!dom.descendants().any(|i| i.name == "EffectPlayer"));
}

#[test]
fn a_new_trail_goes_the_long_way_of_its_part() {
    assert_eq!(instances::longest_way(Vec3::new(1.0, 2.0, 1.0)), Vec3::Y * 2.0);
    assert_eq!(instances::longest_way(Vec3::new(0.2, 0.4, 5.0)), Vec3::Z * 5.0);
    assert_eq!(instances::longest_way(Vec3::ONE), Vec3::Y);
}
