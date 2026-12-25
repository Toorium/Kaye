//! Particles, Beams and Trails, against what the same ones do in Roblox Studio.

use glam::{Quat, Vec2, Vec3};
use kaye::animation::{Animation, EaseStyle, Easing};
use kaye::effects::{self, Batch, Corner, Eye, View};
use kaye::instances::{self, FlipbookMode, Holder, Kind, Object, Orientation, Point, Shape, ShapeStyle};
use kaye::math::Xf;
use kaye::props::Prop;
use kaye::scene::{BoneId, Face, Scene};

const EYE: Eye = Eye { pos: Vec3::new(0.0, 0.0, 20.0), right: Vec3::X, up: Vec3::Y, flat: false };

fn see(scene: &Scene, animation: &Animation, frame: f32, lapped: bool) -> Vec<Batch> {
    let recorded = effects::record(scene, animation);
    let mut scene = scene.clone();
    animation.apply(&mut scene, frame);
    effects::draw(&scene, recorded.as_deref(), &View { eye: EYE, lapped, light: &|_| Vec3::ONE, picture: &|_| Some([64, 64]) })
}

fn pieces(batches: &[Batch]) -> Vec<[Corner; 4]> {
    batches.iter().flat_map(|b| b.corners.chunks_exact(4).map(|c| c.try_into().unwrap())).collect()
}

fn center(piece: &[Corner; 4]) -> Vec3 {
    piece.iter().map(|c| Vec3::from(c.pos)).sum::<Vec3>() * 0.25
}

/// An emitter by itself at the origin, with one thing after another set.
fn emitter(numbers: &[(Prop, Vec3)], with: impl FnOnce(&mut Object)) -> (Scene, Animation, BoneId) {
    let mut scene = Scene::default();
    let mut object = Object::new(Kind::Emitter);
    object.numbers.extend([(Prop::LightInfluence, Vec3::ZERO), (Prop::Lifetime, Vec3::new(2.0, 2.0, 0.0)), (Prop::Rate, Vec3::X * 10.0)]);
    object.numbers.extend(numbers.iter().copied());
    with(&mut object);
    let bone = instances::add(&mut scene, Kind::Emitter, None, "Sparks", object, Xf::IDENTITY);
    let mut animation = Animation { fps: 30.0, looping: false, ..Animation::default() };
    animation.ensure_clips(&scene);
    animation.start = 0;
    animation.end = 120;
    scene.evaluate();
    (scene, animation, bone)
}

/// One that lets out a single particle on the first frame.
fn single(numbers: &[(Prop, Vec3)], with: impl FnOnce(&mut Object)) -> (Scene, Animation, BoneId) {
    let (mut scene, mut animation, bone) = emitter(numbers, with);
    instances::set_number(&mut scene, bone, Prop::Emit, Vec3::X);
    instances::burst(&mut scene, &mut animation, bone, 0);
    (scene, animation, bone)
}

fn close(a: Vec3, b: Vec3, by: f32) -> bool {
    a.distance(b) < by
}

#[test]
fn one_flies_and_slows_as_in_roblox() {
    let fly = |numbers: &[(Prop, Vec3)], frame: f32| {
        let (scene, animation, _) = single(numbers, |_| {});
        center(&pieces(&see(&scene, &animation, frame, false))[0])
    };
    let speed = (Prop::Speed, Vec3::new(10.0, 10.0, 0.0));
    assert!(close(fly(&[speed], 30.0), Vec3::Y * 10.0, 1e-3));
    assert!(close(fly(&[speed, (Prop::Acceleration, Vec3::new(4.0, -10.0, 0.0))], 30.0), Vec3::new(2.0, 5.0, 0.0), 1e-3));
    // A drag of 1 halves its speed every second.
    let k = std::f32::consts::LN_2;
    assert!(close(fly(&[speed, (Prop::Drag, Vec3::X)], 30.0), Vec3::Y * 5.0 / k, 1e-3));
    assert!(close(fly(&[speed, (Prop::TimeScale, Vec3::X * 0.5)], 30.0), Vec3::Y * 5.0, 1e-3));
}

#[test]
fn size_is_half_of_how_far_across_it_is() {
    let across = |with: fn(&mut Object)| {
        let (scene, animation, _) = single(&[], with);
        let piece = pieces(&see(&scene, &animation, 0.0, false))[0];
        let at = piece.map(|c| Vec3::from(c.pos));
        Vec2::new(at[0].distance(at[1]), at[1].distance(at[2]))
    };
    let flat = |value: f32| vec![Point { time: 0.0, value, envelope: 0.0 }, Point { time: 1.0, value, envelope: 0.0 }];
    assert!(across(|_| {}).distance(Vec2::splat(2.0)) < 1e-4);
    assert!(across(|_| {}).is_finite());
    let (scene, animation, _) = single(&[], |o| {
        let look = o.look.as_mut().unwrap();
        (look.size, look.squash) = (flat(2.0), flat(1.0));
    });
    let at = pieces(&see(&scene, &animation, 0.0, false))[0].map(|c| Vec3::from(c.pos));
    assert!((at[0].distance(at[1]) - 2.0).abs() < 1e-4 && (at[1].distance(at[2]) - 8.0).abs() < 1e-4, "stretched up and squeezed in");
}

#[test]
fn one_thats_always_on_is_going_before_the_start() {
    let (scene, mut animation, _) = emitter(&[], |_| {});
    for (looping, frame) in [(false, 0.0), (false, 60.0), (true, 0.0), (true, 90.0)] {
        animation.looping = looping;
        let count = pieces(&see(&scene, &animation, frame, false)).len();
        assert!((19..=21).contains(&count), "{count} with looping {looping} at {frame}");
    }
}

#[test]
fn one_played_from_a_key_starts_empty_and_stops() {
    let (mut scene, mut animation, bone) = emitter(&[], |_| {});
    animation.looping = true;
    instances::play(&mut scene, &mut animation, bone, 30, true);
    instances::play(&mut scene, &mut animation, bone, 90, false);
    let count = |frame: f32, lapped: bool| pieces(&see(&scene, &animation, frame, lapped)).len();
    assert_eq!(count(20.0, false), 0);
    assert_eq!(count(32.0, false), 0, "the first comes a tenth of a second in");
    assert_eq!(count(33.5, false), 1);
    assert_eq!(count(60.0, false), 10);
    assert_eq!(count(89.0, false), 19);
    assert!((9..=11).contains(&count(119.0, false)), "the last of them are still fading");
    assert_eq!(count(5.0, false), 0);
    assert!((7..=9).contains(&count(5.0, true)), "and still are once it's gone round");
}

#[test]
fn a_burst_comes_all_at_once_and_the_same_every_time() {
    let (mut scene, mut animation, bone) = emitter(&[(Prop::SpreadAngle, Vec3::new(180.0, 180.0, 0.0))], |_| {});
    instances::set_number(&mut scene, bone, Prop::Emit, Vec3::X * 200.0);
    instances::burst(&mut scene, &mut animation, bone, 10);
    assert!(see(&scene, &animation, 9.9, false).is_empty());
    let burst = see(&scene, &animation, 10.0, false);
    assert_eq!(pieces(&burst).len(), 200);
    let later = see(&scene, &animation, 40.0, false);
    assert_eq!(later, see(&scene, &animation, 40.0, false));
    // Evenly every way.
    let sum: Vec3 = pieces(&later).iter().map(|p| center(p) / 5.0).sum::<Vec3>() / 200.0;
    assert!(sum.length() < 0.15, "{sum}");
    let (mut up, mut side) = (0, 0);
    for p in pieces(&later) {
        up += usize::from(center(&p).y.abs() > 2.5);
        side += usize::from(center(&p).x.abs() > 2.5);
    }
    assert!((70..=130).contains(&up) && (70..=130).contains(&side), "half of each, as on a ball: {up} {side}");
}

#[test]
fn particles_come_from_all_over_a_part_the_way_its_shape_says() {
    let mut scene = kaye::import::import_file(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/R6Rig.rbxm")).unwrap().scene;
    let torso = scene.parts.iter().position(|p| p.name == "Torso").unwrap();
    let bone = instances::add(&mut scene, Kind::Emitter, Some(Holder::Part(torso)), "Aura", Object::new(Kind::Emitter), Xf::IDENTITY);
    let mut animation = Animation::default();
    animation.ensure_clips(&scene);
    instances::set_number(&mut scene, bone, Prop::Emit, Vec3::X * 300.0);
    instances::burst(&mut scene, &mut animation, bone, 0);
    let mut starts = |shape, style, partial: f32, face| {
        instances::change(&mut scene, bone, |o| {
            o.face = face;
            let look = o.look.as_mut().unwrap();
            (look.shape, look.shape_style, look.shape_partial) = (shape, style, partial);
        });
        let (part, half) = (scene.parts[torso].world, scene.parts[torso].size * 0.5);
        let at: Vec<Vec3> = pieces(&see(&scene, &animation, 0.0, false)).iter().map(|p| part.inverse().point(center(p)) / half).collect();
        assert_eq!(at.len(), 300);
        assert!(at.iter().all(|p| p.abs().max_element() < 1.001));
        at
    };
    assert!(starts(Shape::Box, ShapeStyle::Volume, 1.0, Face::Top).iter().any(|p| p.y < -0.5));
    assert!(starts(Shape::Box, ShapeStyle::Surface, 1.0, Face::Front).iter().all(|p| (p.z + 1.0).abs() < 1e-3));
    assert!(starts(Shape::Sphere, ShapeStyle::Surface, 0.5, Face::Top).iter().all(|p| (p.length() - 1.0).abs() < 1e-3 && p.y > -1e-3));
    assert!(starts(Shape::Cylinder, ShapeStyle::Surface, 0.0, Face::Top).iter().all(|p| (Vec2::new(p.y, p.z).length() - (1.0 - p.x) * 0.5).abs() < 1e-3), "a cone with its point on the right");
    assert!(starts(Shape::Disc, ShapeStyle::Surface, 0.5, Face::Top).iter().all(|p| (p.y - 1.0).abs() < 1e-3 && Vec2::new(p.x, p.z).length() > 0.499));
}

#[test]
fn locked_ones_go_with_their_emitter_and_the_rest_stay_behind() {
    let place = |locked: bool| {
        let (mut scene, mut animation, bone) = single(&[(Prop::Speed, Vec3::ZERO)], |o| o.look.as_mut().unwrap().locked_to_part = locked);
        animation.set_key(bone, 0, Xf::IDENTITY);
        animation.set_key(bone, 30, Xf::new(Quat::IDENTITY, Vec3::X * 8.0));
        scene.evaluate();
        center(&pieces(&see(&scene, &animation, 30.0, false))[0])
    };
    assert!(close(place(false), Vec3::ZERO, 1e-3));
    assert!(close(place(true), Vec3::X * 8.0, 1e-3));
}

#[test]
fn turning_goes_the_way_it_does_in_roblox() {
    let right = |orientation| {
        let (scene, animation, _) = single(&[(Prop::Rotation, Vec3::new(90.0, 90.0, 0.0))], |o| o.look.as_mut().unwrap().orientation = orientation);
        let p = pieces(&see(&scene, &animation, 0.0, false))[0].map(|c| Vec3::from(c.pos));
        (p[1] - p[0]).normalize()
    };
    // Facing the camera the texture's right side turns up. Along its way up, the texture's right
    // starts pointing down, and its up to the right, and goes clockwise.
    assert!(close(right(Orientation::Camera), Vec3::Y, 1e-3));
    assert!(close(right(Orientation::Along), Vec3::NEG_X, 1e-3), "{}", right(Orientation::Along));
    assert!(right(Orientation::Across).y.abs() < 1e-3, "flat to the way it goes");
}

#[test]
fn a_flipbook_goes_through_its_pictures() {
    let cell = |mode, age: f32| {
        let (scene, animation, _) = single(&[], |o| {
            let book = &mut o.look.as_mut().unwrap().flipbook;
            (book.columns, book.rows, book.mode, book.speed, book.blend) = (2, 2, mode, [10.0; 2], false);
        });
        let uv = pieces(&see(&scene, &animation, age * 30.0, false))[0][0].uv;
        (uv[0] * 2.0) as u32 + (uv[1] * 2.0) as u32 * 2
    };
    assert_eq!([0.0, 0.1, 0.2, 0.3, 0.4].map(|t| cell(FlipbookMode::Loop, t + 0.05)), [0, 1, 2, 3, 0]);
    assert_eq!([0.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6].map(|t| cell(FlipbookMode::PingPong, t + 0.05)), [0, 1, 2, 3, 2, 1, 0]);
    assert_eq!([0.25, 0.75, 1.25, 1.75].map(|t| cell(FlipbookMode::OneShot, t)), [0, 1, 2, 3], "once through its life");
}

fn between(kind: Kind, numbers: &[(Prop, Vec3)]) -> (Scene, Animation, [BoneId; 2], BoneId) {
    let mut scene = Scene::default();
    let ends = [Vec3::NEG_X, Vec3::X].map(|at| instances::add(&mut scene, Kind::Attachment, None, "End", Object::new(Kind::Attachment), Xf::new(Quat::IDENTITY, at * 5.0)));
    let mut object = Object { ends: ends.map(Some), ..Object::new(kind) };
    object.numbers.extend(numbers.iter().copied());
    let bone = instances::add(&mut scene, kind, Some(Holder::Bone(ends[0])), "Link", object, Xf::IDENTITY);
    let mut animation = Animation { fps: 30.0, looping: false, ..Animation::default() };
    animation.ensure_clips(&scene);
    (animation.start, animation.end) = (0, 60);
    scene.evaluate();
    (scene, animation, ends, bone)
}

#[test]
fn a_beam_goes_between_its_attachments() {
    let (scene, animation, ..) = between(Kind::Beam, &[(Prop::Width0, Vec3::X * 2.0), (Prop::Width1, Vec3::X * 4.0), (Prop::TextureSpeed, Vec3::ZERO)]);
    let beam = pieces(&see(&scene, &animation, 0.0, false));
    assert_eq!(beam.len(), 10);
    let side = |a: &Corner, b: &Corner| ((Vec3::from(a.pos) + Vec3::from(b.pos)) * 0.5, Vec3::from(a.pos).distance(Vec3::from(b.pos)));
    let (from, to) = (side(&beam[0][0], &beam[0][1]), side(&beam[9][2], &beam[9][3]));
    assert!(close(from.0, Vec3::NEG_X * 5.0, 1e-4) && close(to.0, Vec3::X * 5.0, 1e-4));
    assert!((from.1 - 2.0).abs() < 1e-4 && (to.1 - 4.0).abs() < 1e-4);
    assert!((beam[0][0].uv[1], beam[9][2].uv[1]) == (0.0, 1.0));
    let (mut scene, animation, _, bone) = between(Kind::Beam, &[]);
    instances::set_number(&mut scene, bone, Prop::Enabled, Vec3::ZERO);
    assert!(see(&scene, &animation, 0.0, false).is_empty());
}

#[test]
fn a_trail_follows_where_its_ends_have_been() {
    let (scene, mut animation, [a, b], _) = between(Kind::Trail, &[(Prop::TrailLifetime, Vec3::X * 0.5)]);
    assert!(see(&scene, &animation, 30.0, false).is_empty(), "nothing's moved");
    for (end, x) in [(a, -5.0), (b, 5.0)] {
        for (frame, y) in [(0, 0.0), (60, 20.0)] {
            let easing = Easing { style: EaseStyle::Linear, ..Easing::default() };
            animation.tracks.entry(end).or_default().set_key_full(frame, Xf::new(Quat::IDENTITY, Vec3::new(x, y, 0.0)), 1.0, easing);
        }
    }
    let trail = pieces(&see(&scene, &animation, 30.0, false));
    let heights: Vec<f32> = trail.iter().flatten().map(|c| c.pos[1]).collect();
    let (low, high) = (heights.iter().copied().fold(f32::MAX, f32::min), heights.iter().copied().fold(f32::MIN, f32::max));
    assert!((high - 10.0).abs() < 1e-3 && (low - 5.0).abs() < 1e-2, "half a second at ten a second: {low} to {high}");
}

#[test]
fn a_beam_that_faces_the_camera_is_square_to_the_line_between_its_ends() {
    let (mut scene, animation, _, bone) = between(Kind::Beam, &[(Prop::CurveSize0, Vec3::X * 4.0), (Prop::CurveSize1, Vec3::X * -4.0)]);
    instances::change(&mut scene, bone, |o| o.look.as_mut().unwrap().face_camera = true);
    for piece in pieces(&see(&scene, &animation, 0.0, false)) {
        assert!((piece[0].pos[0] - piece[1].pos[0]).abs() < 1e-4 && (piece[0].pos[1] - piece[1].pos[1]).abs() > 0.9);
    }
}

#[test]
fn midday_light_makes_a_white_one_as_bright_as_studios() {
    let light = kaye::accustomed::Lighting::default().on_effects(Vec3::ZERO, &[]);
    assert!((light.element_sum() / 3.0 - 1.31).abs() < 0.03, "{light}");
}
