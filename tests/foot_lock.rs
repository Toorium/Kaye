//! Foot Lock: an end of a limb that stays put while the limb follows the body, over plain
//! keys and over IK, on real R6 and R15 exports.

use std::path::Path;

use glam::{EulerRot, Quat, Vec3};
use kaye::animation::{Animation, EaseStyle, HandleType, VALUE_CHANNEL};
use kaye::import::import_file;
use kaye::math::Xf;
use kaye::modifiers::{self, LOCK_KIND, ModifierKind};
use kaye::posing;
use kaye::retime::scaled;
use kaye::scene::{BoneId, Scene};

fn rig(file: &str) -> Scene {
    import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(file)).unwrap().scene
}

fn bone(s: &Scene, name: &str) -> BoneId {
    s.bones.iter().position(|b| b.name == name).unwrap_or_else(|| panic!("no bone {name}"))
}

/// Both kinds of rig, with a leg to lock and the body it hangs from.
const RIGS: [(&str, &str, &str); 2] = [("R15Rig.rbxm", "RightAnkle", "Root"), ("R6Rig.rbxm", "Right Hip", "RootJoint")];

/// Moves a bone in the world, whichever way its own axes point.
fn shift(s: &mut Scene, id: BoneId, turn: Quat, by: Vec3) {
    let frame = s.bones[id].frame;
    s.set_bone_frame(id, Xf::new((turn * frame.rot).normalize(), frame.pos + by));
}

/// What a lock holds: the sole of an R6 leg, which is one solid part, or all of an R15 foot.
fn held(s: &Scene, foot: BoneId) -> Vec3 {
    s.bones[foot].tail()
}

fn lock(s: &mut Scene, foot: BoneId) -> usize {
    modifiers::add_lock(s, foot);
    s.modifiers.len() - 1
}

fn frames(s: &Scene) -> Vec<Xf> {
    s.bones.iter().filter(|b| b.kind.is_joint()).map(|b| b.frame).collect()
}

fn assert_unmoved(before: &[Xf], s: &Scene, when: &str) {
    for (id, (a, b)) in before.iter().zip(frames(s)).enumerate() {
        let name = &s.bones[id].name;
        assert!(a.pos.distance(b.pos) < 2e-3, "{when}: {name} went from {} to {}", a.pos, b.pos);
        assert!(a.rot.angle_between(b.rot) < 6e-3, "{when}: {name} turned by {} rad", a.rot.angle_between(b.rot));
    }
}

/// What `Transform` on each joint alone would show, which is all Roblox plays back.
fn assert_plays_back(scene: &Scene) {
    let mut plain = scene.clone();
    plain.modifiers.clear();
    for (i, b) in scene.bones.iter().enumerate() {
        plain.bones[i].pose = b.output();
    }
    plain.evaluate();
    for (a, b) in scene.parts.iter().zip(&plain.parts) {
        assert!(a.world.pos.distance(b.world.pos) < 1e-2 && a.world.rot.dot(b.world.rot).abs() > 0.9995, "{} plays back differently", a.name);
    }
}

/// The same numbers every run, from 0 to 1.
struct Numbers(u32);

impl Numbers {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.0 >> 8) as f32 / 16777216.0
    }

    fn between(&mut self, low: f32, high: f32) -> f32 {
        low + self.next() * (high - low)
    }
}

/// Poses a limb at random, with its knee or elbow folding the way they do.
fn pose_limb(s: &mut Scene, n: &mut Numbers, upper: &str, middle: Option<&str>, tip: &str, fold: f32) {
    let turn = [n.between(-60.0, 140.0), n.between(-30.0, 30.0), n.between(-30.0, 30.0)].map(f32::to_radians);
    let id = bone(s, upper);
    s.bones[id].pose = Xf::new(Quat::from_euler(EulerRot::XYZ, turn[0], turn[1], turn[2]), Vec3::ZERO);
    if let Some(middle) = middle {
        let (middle, tip) = (bone(s, middle), bone(s, tip));
        s.bones[middle].pose = Xf::new(Quat::from_rotation_x((fold * n.next()).to_radians()), Vec3::ZERO);
        s.bones[tip].pose = Xf::new(Quat::from_rotation_x(0.3), Vec3::new(0.0, 0.05, 0.0));
    }
    s.evaluate();
}

const LIMBS: [(&str, &str, Option<&str>, &str, f32); 4] = [
    ("R15Rig.rbxm", "RightHip", Some("RightKnee"), "RightAnkle", -130.0),
    ("R15Rig.rbxm", "RightShoulder", Some("RightElbow"), "RightWrist", 130.0),
    ("R6Rig.rbxm", "Right Hip", None, "Right Hip", 0.0),
    ("R6Rig.rbxm", "Right Shoulder", None, "Right Shoulder", 0.0),
];

#[test]
fn a_posed_limb_stays_where_it_is_when_it_gets_ik_or_a_lock() {
    let mut n = Numbers(7);
    for (file, upper, middle, tip, fold) in LIMBS {
        for _ in 0..40 {
            let mut posed = rig(file);
            pose_limb(&mut posed, &mut n, upper, middle, tip, fold);
            let before = frames(&posed);
            let tip = bone(&posed, tip);
            for (what, add) in [("IK", modifiers::add_ik as fn(&mut Scene, BoneId) -> BoneId), ("a lock", modifiers::add_lock)] {
                let mut s = posed.clone();
                add(&mut s, tip);
                s.evaluate();
                assert_unmoved(&before, &s, what);
                let index = s.modifiers.len() - 1;
                modifiers::add_pole(&mut s, index);
                assert_unmoved(&before, &s, &format!("{what} with a pole"));
            }
        }
    }
}

#[test]
fn a_locked_foot_stays_put_wherever_the_body_goes() {
    let mut n = Numbers(3);
    for (file, foot, body) in RIGS {
        let mut s = rig(file);
        let (foot, body) = (bone(&s, foot), bone(&s, body));
        lock(&mut s, foot);
        let (place, turn, home) = (held(&s, foot), s.bones[foot].frame.rot, s.bones[body].pose);
        for _ in 0..60 {
            s.set_bone_pose(body, home);
            let by = Vec3::new(n.between(-1.0, 1.0), n.between(-1.2, 1.0), n.between(-1.0, 1.0));
            shift(&mut s, body, Quat::from_euler(EulerRot::YXZ, n.between(-0.8, 0.8), n.between(-0.4, 0.4), n.between(-0.3, 0.3)), by);
            assert!(held(&s, foot).distance(place) < 1e-3, "{file}: slipped {} with the body moved {by}", held(&s, foot).distance(place));
            if file.starts_with("R15") {
                assert!(s.bones[foot].frame.rot.angle_between(turn) < 2e-3, "{file}: the foot turned");
            }
            assert_plays_back(&s);
        }
        s.set_bone_pose(body, home);
        assert!(s.bones[foot].frame.rot.angle_between(turn) < 2e-3, "{file}: back where it started");
    }
}

#[test]
fn the_leg_reaches_for_a_locked_foot_and_the_knee_bends() {
    let mut s = rig("R15Rig.rbxm");
    let (foot, body, knee) = (bone(&s, "RightAnkle"), bone(&s, "Root"), bone(&s, "RightKnee"));
    lock(&mut s, foot);
    let straight = s.bones[knee].solved.rot;
    shift(&mut s, body, Quat::IDENTITY, Vec3::new(0.0, -0.8, -0.2));
    let gap = s.bones[foot].joint_base.pos.distance(s.bones[foot].head());
    assert!(gap < 2e-3, "the foot came off the shin by {gap}");
    assert!(s.bones[knee].solved.rot.angle_between(straight) > 0.5, "the knee has to bend for the body to come down");
    assert!(s.bones[knee].head().z < s.bones[foot].head().z - 0.2, "and forward, which is -Z");
}

#[test]
fn out_of_reach_a_locked_foot_comes_off_its_leg_sooner_than_slip() {
    for (file, foot, body) in RIGS {
        let mut s = rig(file);
        let (foot, body) = (bone(&s, foot), bone(&s, body));
        lock(&mut s, foot);
        let place = held(&s, foot);
        shift(&mut s, body, Quat::IDENTITY, Vec3::new(0.0, 1.5, 0.0));
        assert!(held(&s, foot).distance(place) < 1e-3, "{file}: slipped");
        assert!(s.bones[foot].joint_base.pos.distance(s.bones[foot].head()) > 1.0, "{file}: the leg can't be that long");
        assert_plays_back(&s);
    }
}

#[test]
fn an_r6_foot_keeps_pointing_the_same_way_as_the_body_turns() {
    let toes = |s: &Scene, foot: BoneId| s.bones[foot].frame.rot;
    let mut s = rig("R6Rig.rbxm");
    let (foot, body) = (bone(&s, "Right Hip"), bone(&s, "RootJoint"));
    let index = lock(&mut s, foot);
    let before = toes(&s, foot);
    // Turning on the hip itself, so the leg has nowhere to tip.
    let hip = s.bones[foot].head();
    let frame = s.bones[body].frame;
    let turn = Quat::from_rotation_y(0.6);
    s.set_bone_frame(body, Xf::new((turn * frame.rot).normalize(), hip + turn * (frame.pos - hip)));
    assert!(toes(&s, foot).angle_between(before) < 1e-2, "turned by {}", toes(&s, foot).angle_between(before));

    // With Rotation off it turns along with a body going round it, still on its spot.
    let mut s = rig("R6Rig.rbxm");
    let index = lock(&mut s, foot).min(index);
    let place = held(&s, foot);
    let frame = s.bones[body].frame;
    s.set_bone_frame(body, Xf::new((turn * frame.rot).normalize(), place + turn * (frame.pos - place)));
    assert!(toes(&s, foot).angle_between(before) < 0.2, "tipped toward its hip, but still facing the same way");
    if let ModifierKind::Ik(ik) = &mut s.modifiers[index].kind {
        ik.match_rotation = false;
    }
    s.evaluate();
    assert!((toes(&s, foot).angle_between(before) - 0.6).abs() < 1e-2);
    assert!(held(&s, foot).distance(place) < 1e-3);
}

#[test]
fn letting_go_moves_nothing_and_the_foot_follows_the_body_again() {
    for (file, foot, body) in RIGS {
        for out_of_reach in [false, true] {
            let mut s = rig(file);
            let (foot, body) = (bone(&s, foot), bone(&s, body));
            let index = lock(&mut s, foot);
            let by = if out_of_reach { Vec3::new(0.3, 0.9, 0.2) } else { Vec3::new(0.3, -0.7, 0.2) };
            shift(&mut s, body, Quat::from_rotation_y(0.4), by);
            let shown = frames(&s);
            modifiers::switch_lock(&mut s, index, false);
            assert_unmoved(&shown, &s, &format!("{file} let go"));
            let place = held(&s, foot);
            shift(&mut s, body, Quat::IDENTITY, Vec3::new(0.0, 0.5, 0.0));
            assert!((held(&s, foot) - place).distance(Vec3::new(0.0, 0.5, 0.0)) < 1e-3, "{file}: should go with the body now");

            let shown = frames(&s);
            modifiers::switch_lock(&mut s, index, true);
            assert_unmoved(&shown, &s, &format!("{file} locked again"));
            let place = held(&s, foot);
            shift(&mut s, body, Quat::IDENTITY, Vec3::new(0.4, -0.2, 0.0));
            assert!(held(&s, foot).distance(place) < 1e-3, "{file}: locked again but slipped");
        }
    }
}

#[test]
fn a_lock_wins_over_ik_and_hands_the_limb_back_to_it() {
    for (file, foot, body) in RIGS {
        // The lock is added first here, so it isn't winning just by coming later.
        let mut s = rig(file);
        let (foot, body) = (bone(&s, foot), bone(&s, body));
        let lock_index = lock(&mut s, foot);
        let lock_target = s.modifiers[lock_index].influence_bone().unwrap();
        let target = modifiers::add_ik(&mut s, foot);
        let place = held(&s, foot);
        assert_eq!(modifiers::control_of(&s, foot), lock_target, "{file}: grabbing it moves the lock");
        assert!(modifiers::control_is_idle(&s, target), "{file}: IK has nothing to do while it's locked");

        shift(&mut s, target, Quat::IDENTITY, Vec3::new(0.2, 0.6, -0.4));
        assert!(held(&s, foot).distance(place) < 1e-3, "{file}: IK moved a locked foot");

        shift(&mut s, body, Quat::IDENTITY, Vec3::new(0.0, -0.4, 0.0));
        let shown = frames(&s);
        let keyed: Vec<Xf> = s.bones.iter().filter(|b| b.kind.is_joint()).map(|b| b.pose).collect();
        modifiers::switch_lock(&mut s, lock_index, false);
        assert_unmoved(&shown, &s, &format!("{file}: back to IK"));
        assert_eq!(modifiers::control_of(&s, foot), target);
        assert!(!modifiers::control_is_idle(&s, target));
        let now: Vec<Xf> = s.bones.iter().filter(|b| b.kind.is_joint()).map(|b| b.pose).collect();
        assert_eq!(keyed, now, "{file}: IK has the limb, so its own poses aren't touched");
    }
}

#[test]
fn ik_and_unparent_on_one_foot_work_together() {
    for (file, foot, body) in RIGS {
        for unparent_first in [true, false] {
            let mut s = rig(file);
            let (foot, body) = (bone(&s, foot), bone(&s, body));
            if unparent_first {
                modifiers::add_unparent(&mut s, foot);
            }
            let target = modifiers::add_ik(&mut s, foot);
            if !unparent_first {
                modifiers::add_unparent(&mut s, foot);
            }
            let mut plain = rig(file);
            modifiers::add_ik(&mut plain, foot);
            let place = held(&s, foot);
            // In reach, the leg goes just where IK alone takes it. An R6 leg is all foot, so
            // unparented, it doesn't turn with the body.
            let turn = if file.starts_with("R15") { 0.3 } else { 0.0 };
            for rig in [&mut s, &mut plain] {
                shift(rig, body, Quat::from_rotation_y(turn), Vec3::new(0.1, -0.7, -0.1));
            }
            assert!(held(&s, foot).distance(place) < 1e-3, "{file}: slipped");
            assert_unmoved(&frames(&plain), &s, &format!("{file}: unlike IK alone"));
            // Out of reach, the foot stays on its target, which IK alone can't do.
            for rig in [&mut s, &mut plain] {
                shift(rig, body, Quat::IDENTITY, Vec3::new(0.0, 1.6, 0.0));
            }
            assert!(held(&s, foot).distance(place) < 1e-3 && held(&plain, foot).distance(place) > 0.3, "{file}: slipped out of reach");
            // Grabbing the foot moves the target, and the foot has to go with it.
            shift(&mut s, target, Quat::IDENTITY, Vec3::new(0.0, 0.3, 0.0));
            assert!(held(&s, foot).distance(place + Vec3::new(0.0, 0.3, 0.0)) < 1e-3, "{file}: the foot didn't go with its target");
            assert_plays_back(&s);
        }
    }
}

#[test]
fn only_the_end_of_a_limb_can_be_locked() {
    let r15 = rig("R15Rig.rbxm");
    for (name, can) in [("LeftAnkle", true), ("RightWrist", true), ("LeftKnee", true), ("Neck", true), ("Root", false), ("Waist", false)] {
        assert_eq!(modifiers::can_lock(&r15, bone(&r15, name)), can, "{name}");
    }
    let r6 = rig("R6Rig.rbxm");
    for (name, can) in [("Left Hip", true), ("Right Shoulder", true), ("RootJoint", false)] {
        assert_eq!(modifiers::can_lock(&r6, bone(&r6, name)), can, "{name}");
    }
}

// How a lock is keyed.

/// A body walking forward with its leg swinging, keyed every `every` frames up to 60.
fn walk(file: &str, foot: &str, body: &str, every: usize) -> (Scene, Animation, BoneId) {
    let mut s = rig(file);
    let mut a = Animation { start: 0, end: 60, ..Animation::default() };
    let (foot, body) = (bone(&s, foot), bone(&s, body));
    let swings = if file.starts_with("R15") { bone(&s, "RightHip") } else { foot };
    let home = s.bones[body].frame;
    for frame in (0..=60).step_by(every) {
        let t = frame as f32 / 60.0;
        s.set_bone_frame(body, Xf::new(home.rot, home.pos + Vec3::new(0.0, -0.3 * (t * 12.0).sin().abs(), -1.6 * t)));
        s.set_bone_pose(swings, Xf::new(Quat::from_rotation_x(0.5 * (t * 6.0).sin()), Vec3::ZERO));
        a.set_key(body, frame as i32, s.bones[body].pose);
        a.set_key(swings, frame as i32, s.bones[swings].pose);
    }
    a.ensure_clips(&s);
    a.apply(&mut s, 0.0);
    (s, a, foot)
}

/// Where a foot is on every frame.
fn path(s: &mut Scene, a: &Animation, foot: BoneId) -> Vec<Vec3> {
    (0..=60)
        .map(|frame| {
            a.apply(s, frame as f32);
            held(s, foot)
        })
        .collect()
}

fn toggle(s: &mut Scene, a: &mut Animation, foot: BoneId, on: bool, frame: i32) {
    a.apply(s, frame as f32);
    posing::set_locks(s, a, &[foot], on, Some(frame));
    a.apply(s, frame as f32);
}

#[test]
fn a_lock_lasts_from_where_it_closes_to_where_it_opens() {
    for (file, foot, body) in RIGS {
        for handles in HandleType::ALL {
            let (mut s, mut a, foot) = walk(file, foot, body, 12);
            a.default_easing.handle_type = handles;
            let free = path(&mut s, &a, foot);
            toggle(&mut s, &mut a, foot, true, 18);
            toggle(&mut s, &mut a, foot, false, 30);
            let locked = path(&mut s, &a, foot);
            for frame in 0..=60 {
                let (was, now) = (free[frame], locked[frame]);
                match frame {
                    18..=30 => assert!(now.distance(free[18]) < 2e-3, "{file} slid {} by frame {frame}", now.distance(free[18])),
                    36 | 48.. => assert!(now.distance(was) < 2e-3, "{file} changed on frame {frame}: {was} to {now}"),
                    // Automatic handles lean a little toward a new neighbor.
                    0..18 => assert!(now.distance(was) < 1e-2, "{file} changed on frame {frame}: {was} to {now}"),
                    37..48 => assert!(now.distance(was) < 0.15, "{file} changed on frame {frame}: {was} to {now}"),
                    _ => {}
                }
            }
            for frame in 30..60 {
                assert!(locked[frame].distance(locked[frame + 1]) < 0.5, "{file} jumps after frame {frame}");
            }
        }
    }
}

#[test]
fn a_foot_keyed_on_every_frame_eases_back_once_its_let_go() {
    for (file, foot, body) in RIGS {
        let (mut s, mut a, foot) = walk(file, foot, body, 1);
        let free = path(&mut s, &a, foot);
        toggle(&mut s, &mut a, foot, true, 12);
        toggle(&mut s, &mut a, foot, false, 38);
        let locked = path(&mut s, &a, foot);
        let slid = free[38].distance(free[12]);
        assert!(slid > 0.5, "{file}: there's nothing to ease back over, only {slid}");
        assert!((12..=38).all(|f| locked[f].distance(free[12]) < 2e-3), "{file} slid while locked");
        let pace = (1..=60).map(|f| free[f].distance(free[f - 1])).fold(0.0, f32::max);
        for frame in 39..=60 {
            let step = locked[frame].distance(locked[frame - 1]);
            assert!(step < pace + slid * 0.35, "{file} jumps {step} onto frame {frame}, with {slid} to cover");
        }
        assert!((0..12).chain(38 + (a.fps * 0.2) as usize..=60).all(|f| locked[f].distance(free[f]) < 2e-3), "{file} never got back to its keys");
    }
}

#[test]
fn a_lock_reaches_back_to_where_the_foot_came_to_rest() {
    let mut s = rig("R15Rig.rbxm");
    let mut a = Animation { start: 0, end: 60, ..Animation::default() };
    let (foot, hip, body) = (bone(&s, "RightAnkle"), bone(&s, "RightHip"), bone(&s, "Root"));
    // A step that lands on frame 10, then nothing until 40.
    a.set_key(hip, 0, Xf::new(Quat::from_rotation_x(-0.8), Vec3::ZERO));
    a.set_key(hip, 10, Xf::IDENTITY);
    a.set_key(body, 0, Xf::IDENTITY);
    a.ensure_clips(&s);
    a.apply(&mut s, 40.0);
    let place = held(&s, foot);
    posing::set_locks(&mut s, &mut a, &[foot], true, Some(40));
    // The body is keyed on 40 afterward, which moves it on every frame since 0.
    a.set_key(body, 40, Xf::new(Quat::IDENTITY, Vec3::new(0.0, -0.9, 0.0)));
    for frame in 10..=60 {
        a.apply(&mut s, frame as f32);
        assert!(held(&s, foot).distance(place) < 2e-3, "moved on frame {frame}");
    }
    a.apply(&mut s, 5.0);
    assert!(held(&s, foot).distance(place) > 0.2, "still stepping before it lands");
}

#[test]
fn a_foot_let_go_stays_free_until_its_locked_again() {
    for (file, foot, body) in RIGS {
        let mut s = rig(file);
        let mut a = Animation { start: 0, end: 60, ..Animation::default() };
        let (foot, body) = (bone(&s, foot), bone(&s, body));
        a.ensure_clips(&s);
        // All three before anything's posed, so the foot hasn't moved by the time it's locked.
        toggle(&mut s, &mut a, foot, true, 5);
        toggle(&mut s, &mut a, foot, false, 20);
        toggle(&mut s, &mut a, foot, true, 40);
        let closed = |s: &mut Scene, a: &Animation, frame: i32| {
            a.apply(s, frame as f32);
            modifiers::is_locked(s, foot)
        };
        for frame in 0..=60 {
            assert_eq!(closed(&mut s, &a, frame), !(20..40).contains(&frame), "{file}: frame {frame}");
        }
        a.apply(&mut s, 30.0);
        shift(&mut s, body, Quat::IDENTITY, Vec3::new(0.0, 0.0, -0.7));
        a.set_key(body, 30, s.bones[body].pose);
        let there = path(&mut s, &a, foot);
        assert!(there[30].distance(there[0]) > 0.5, "{file}: it goes along with the body while it's free");
        // Letting go and locking again on one frame is as if nothing happened.
        toggle(&mut s, &mut a, foot, false, 50);
        toggle(&mut s, &mut a, foot, true, 50);
        for (frame, was) in there.iter().enumerate().skip(40) {
            assert!(closed(&mut s, &a, frame as i32), "{file}: frame {frame} after changing their mind");
            assert!(held(&s, foot).distance(*was) < 2e-3, "{file}: frame {frame} moved after changing their mind");
        }
        if file.starts_with("R15") {
            // An R6 leg has tipped by then, so it's planted afresh from how it stands.
            let target = (0..s.bones.len()).find(|b| modifiers::is_lock_target(&s, *b)).unwrap();
            assert_eq!(a.tracks[&target].keys.iter().map(|k| k.frame).collect::<Vec<_>>(), [0, 20, 40], "no keys left over");
        }
    }
}

#[test]
fn a_lock_with_nothing_before_it_holds_all_the_way_along() {
    for (file, foot, body) in RIGS {
        let mut s = rig(file);
        let mut a = Animation { start: 0, end: 60, ..Animation::default() };
        let (foot, body) = (bone(&s, foot), bone(&s, body));
        a.ensure_clips(&s);
        let target_count = a.tracks.len();
        posing::set_locks(&mut s, &mut a, &[foot], true, Some(20));
        assert_eq!(a.tracks.len(), target_count, "{file}: nothing to key");
        let place = held(&s, foot);
        shift(&mut s, body, Quat::IDENTITY, Vec3::new(0.0, -0.5, 0.0));
        a.set_key(body, 0, Xf::IDENTITY);
        a.set_key(body, 20, s.bones[body].pose);
        assert!(path(&mut s, &a, foot).iter().all(|p| p.distance(place) < 2e-3), "{file}");
    }
}

#[test]
fn a_foot_can_be_locked_in_many_places() {
    let (mut s, mut a, foot) = walk("R15Rig.rbxm", "RightAnkle", "Root", 12);
    let free = path(&mut s, &a, foot);
    // Out of order, with the last one closing ahead of two already there.
    for (from, to) in [(20, 28), (45, 52), (4, 12)] {
        toggle(&mut s, &mut a, foot, true, from);
        toggle(&mut s, &mut a, foot, false, to);
    }
    let locked = path(&mut s, &a, foot);
    for (from, to) in [(4usize, 12usize), (20, 28), (45, 52)] {
        for frame in from..=to {
            assert!(locked[frame].distance(locked[from]) < 2e-3, "slid on frame {frame} of {from} to {to}");
        }
    }
    assert!(locked[45].distance(locked[20]) > 0.2 && locked[20].distance(locked[4]) > 0.2, "each in its own place");
    assert!((36..45).all(|f| locked[f].distance(free[f]) < 0.15), "free in between");
    assert_eq!(s.modifiers.iter().filter(|m| m.kind.index() == LOCK_KIND).count(), 1, "one Foot Lock does them all");
}

#[test]
fn locking_ahead_of_a_later_lock_holds_instead_of_sliding_to_it() {
    let (mut s, mut a, foot) = walk("R15Rig.rbxm", "RightAnkle", "Root", 12);
    toggle(&mut s, &mut a, foot, true, 30);
    a.apply(&mut s, 8.0);
    let place = held(&s, foot);
    toggle(&mut s, &mut a, foot, true, 8);
    let locked = path(&mut s, &a, foot);
    assert!((8..30).all(|f| locked[f].distance(place) < 2e-3), "slid toward the next lock");
    assert!(locked[30].distance(place) > 0.2, "which starts where it did before");
}

#[test]
fn a_lock_over_ik_leaves_the_targets_keys_alone() {
    for (file, foot, body) in RIGS {
        let mut s = rig(file);
        let mut a = Animation { start: 0, end: 60, ..Animation::default() };
        let (foot, body) = (bone(&s, foot), bone(&s, body));
        let target = modifiers::add_ik(&mut s, foot);
        let home = s.bones[target].pose;
        for (frame, by) in [(0, Vec3::ZERO), (20, Vec3::new(0.0, 0.4, -0.5)), (40, Vec3::new(0.0, 0.0, -0.9)), (60, Vec3::ZERO)] {
            a.set_key_full(target, frame, Xf::new(home.rot, home.pos + by), 1.0);
        }
        a.set_key(body, 0, s.bones[body].pose);
        a.ensure_clips(&s);
        let free = path(&mut s, &a, foot);
        toggle(&mut s, &mut a, foot, true, 10);
        toggle(&mut s, &mut a, foot, false, 25);
        let locked = path(&mut s, &a, foot);
        assert!((10..=25).all(|f| locked[f].distance(free[10]) < 3e-3), "{file}: slid");
        for frame in [0, 20, 40, 60] {
            assert_eq!(a.key_at(target, frame).unwrap().value, 1.0, "{file}");
        }
        assert!((40..=60).all(|f| locked[f].distance(free[f]) < 1e-2) && (0..9).all(|f| locked[f].distance(free[f]) < 1e-2), "{file}");
        assert!(!a.tracks.contains_key(&foot), "{file}: IK took it back, so the limb's own poses have no keys");
    }
}

#[test]
fn baking_a_lock_plays_the_same_with_nothing_solving_it() {
    for (file, foot, body) in RIGS {
        for over_ik in [false, true] {
            let (mut s, mut a, foot) = walk(file, foot, body, 12);
            if over_ik {
                modifiers::add_ik(&mut s, foot);
            }
            toggle(&mut s, &mut a, foot, true, 14);
            toggle(&mut s, &mut a, foot, false, 33);
            let before = path(&mut s, &a, foot);
            let index = modifiers::lock_of(&s, foot).unwrap();
            posing::bake(&mut s, &mut a, &[index]);
            assert!(s.modifiers.is_empty(), "{file}: IK under a lock would take the limb back, so it's baked too");
            let after = path(&mut s, &a, foot);
            for (frame, (was, now)) in before.iter().zip(&after).enumerate() {
                assert!(was.distance(*now) < 5e-3, "{file} frame {frame}: {was} became {now}");
            }
        }
    }
}

#[test]
fn locking_both_feet_is_one_call() {
    let mut s = rig("R15Rig.rbxm");
    let mut a = Animation { start: 0, end: 60, ..Animation::default() };
    let (left, right, body) = (bone(&s, "LeftAnkle"), bone(&s, "RightAnkle"), bone(&s, "Root"));
    a.ensure_clips(&s);
    posing::set_locks(&mut s, &mut a, &[left, right], true, Some(0));
    let places = [held(&s, left), held(&s, right)];
    shift(&mut s, body, Quat::from_rotation_y(0.3), Vec3::new(0.2, -0.6, 0.1));
    assert!(held(&s, left).distance(places[0]) < 1e-3 && held(&s, right).distance(places[1]) < 1e-3);
    let shown = frames(&s);
    posing::set_locks(&mut s, &mut a, &[left, right], false, None);
    assert_unmoved(&shown, &s, "both let go");
    assert!(a.tracks.is_empty(), "nothing is keyed with Auto Key off");
}

#[test]
fn switching_to_ik_between_two_keys_leaves_the_frames_before_alone() {
    let mut s = rig("R15Rig.rbxm");
    let mut a = Animation { start: 0, end: 60, ..Animation::default() };
    let foot = bone(&s, "RightAnkle");
    let target = modifiers::add_ik(&mut s, foot);
    for frame in [0, 40] {
        a.set_key_full(target, frame, s.bones[target].pose, 0.0);
    }
    a.ensure_clips(&s);
    a.apply(&mut s, 20.0);
    posing::switch_ik(&mut s, &mut a, 0, true, Some(20));
    let influence = |f: f32| a.tracks[&target].sample_full(f, a.smoothing).unwrap().1;
    assert!((0..20).all(|f| influence(f as f32).abs() < 1e-4), "IK came in early, {} on frame 19", influence(19.0));
    assert!((20..=40).all(|f| (influence(f as f32) - 1.0).abs() < 1e-4));
}

// What's under a lock, and what's done to one afterward.

/// IK on the foot with its knee or leg turned every way IK can turn it.
fn with_ik(s: &mut Scene, foot: BoneId, pole: bool, twist: f32) -> BoneId {
    let target = modifiers::add_ik(s, foot);
    let index = s.modifiers.len() - 1;
    if pole {
        modifiers::add_pole(s, index);
        let ModifierKind::Ik(ik) = s.modifiers[index].kind else { unreachable!() };
        shift(s, ik.pole.unwrap(), Quat::IDENTITY, Vec3::new(1.5, 0.0, 0.3));
    }
    if let ModifierKind::Ik(ik) = &mut s.modifiers[index].kind {
        ik.twist = twist;
    }
    s.evaluate();
    target
}

#[test]
fn locking_a_limb_that_ik_has_bent_moves_nothing_and_neither_does_letting_go() {
    for (file, foot, body) in RIGS {
        for (pole, twist) in [(false, 0.0), (false, 35.0), (true, 0.0), (true, -20.0)] {
            let mut s = rig(file);
            let (foot, body) = (bone(&s, foot), bone(&s, body));
            let target = with_ik(&mut s, foot, pole, twist);
            let what = format!("{file} pole {pole} twist {twist}");
            // Low, so an R15 knee is bent and an R6 leg leans and slides into the body.
            shift(&mut s, body, Quat::from_rotation_y(0.2), Vec3::new(0.1, -0.7, 0.0));
            shift(&mut s, target, Quat::IDENTITY, Vec3::new(0.0, 0.2, -0.5));
            let shown = frames(&s);
            let index = lock(&mut s, foot);
            assert_unmoved(&shown, &s, &format!("{what}: locked"));

            let place = held(&s, foot);
            shift(&mut s, target, Quat::IDENTITY, Vec3::new(0.0, 0.5, -0.5));
            assert_unmoved(&shown, &s, &format!("{what}: IK's own target went on"));
            for (turn, by) in [(0.0, Vec3::new(0.1, 0.3, 0.1)), (0.7, Vec3::new(-0.2, -0.2, 0.0)), (-0.3, Vec3::new(0.0, 1.4, 0.0))] {
                shift(&mut s, body, Quat::from_rotation_y(turn), by);
                assert!(held(&s, foot).distance(place) < 1e-3, "{what}: slipped with the body turned {turn} and moved {by}");
                let mut freed = s.clone();
                let shown = frames(&s);
                modifiers::switch_lock(&mut freed, index, false);
                assert_unmoved(&shown, &freed, &format!("{what}: let go with the body turned {turn} and moved {by}"));
                assert_eq!(modifiers::control_of(&freed, foot), target, "{what}: IK has it again");
            }
        }
    }
}

#[test]
fn switching_between_ik_and_fk_under_a_lock_moves_nothing() {
    for (file, foot, body) in RIGS {
        let mut s = rig(file);
        let (foot, body) = (bone(&s, foot), bone(&s, body));
        with_ik(&mut s, foot, false, 0.0);
        let ik = s.modifiers.len() - 1;
        shift(&mut s, body, Quat::from_rotation_y(0.2), Vec3::new(0.1, -0.6, 0.0));
        let index = lock(&mut s, foot);
        shift(&mut s, body, Quat::from_rotation_y(0.3), Vec3::new(0.1, 0.2, -0.1));
        for on in [false, true, false] {
            let shown = frames(&s);
            modifiers::switch_ik(&mut s, ik, on);
            assert_unmoved(&shown, &s, &format!("{file}: IK {on} while it's locked"));
        }
        let shown = frames(&s);
        modifiers::switch_lock(&mut s, index, false);
        assert_unmoved(&shown, &s, &format!("{file}: let go onto FK"));
    }
}

#[test]
fn a_lock_takes_a_limb_thats_only_partly_under_ik() {
    for (file, foot, body) in RIGS {
        let mut s = rig(file);
        let (foot, body) = (bone(&s, foot), bone(&s, body));
        let target = with_ik(&mut s, foot, false, 0.0);
        shift(&mut s, target, Quat::IDENTITY, Vec3::new(0.2, 0.6, -0.5));
        s.bones[target].value = 0.4;
        s.evaluate();
        let shown = frames(&s);
        let index = lock(&mut s, foot);
        assert_unmoved(&shown, &s, &format!("{file}: locked"));
        let place = held(&s, foot);
        shift(&mut s, body, Quat::from_rotation_y(0.3), Vec3::new(0.1, -0.4, 0.0));
        assert!(held(&s, foot).distance(place) < 1e-3, "{file}: slipped");
        let shown = frames(&s);
        modifiers::switch_lock(&mut s, index, false);
        assert_unmoved(&shown, &s, &format!("{file}: let go"));
        assert_eq!(s.bones[target].value, 0.4, "{file}: still partly under IK");
    }
}

#[test]
fn ik_can_be_added_to_a_locked_limb() {
    let mut n = Numbers(19);
    for (file, upper, middle, tip, fold) in LIMBS {
        for _ in 0..20 {
            let mut s = rig(file);
            pose_limb(&mut s, &mut n, upper, middle, tip, fold);
            let tip = bone(&s, tip);
            let index = lock(&mut s, tip);
            let body = s.bones.iter().position(|b| b.name == "Root" || b.name == "RootJoint").unwrap();
            shift(&mut s, body, Quat::from_rotation_y(n.between(-0.5, 0.5)), Vec3::new(0.0, n.between(-0.5, 0.0), 0.0));
            let (shown, place) = (frames(&s), held(&s, tip));
            modifiers::add_ik(&mut s, tip);
            // An R6 limb leans the way its body faces under IK, and the way it's planted
            // without, so only its end is sure to stay.
            assert!(held(&s, tip).distance(place) < 1e-3, "{file} {upper}: IK moved a locked end");
            if middle.is_some() {
                assert_unmoved(&shown, &s, &format!("{file} {upper}: IK on a locked limb"));
            }
            let shown = frames(&s);
            modifiers::switch_lock(&mut s, index, false);
            assert_unmoved(&shown, &s, &format!("{file} {upper}: let go onto that IK"));
        }
    }
}

#[test]
fn a_knee_goes_the_way_the_body_faces_when_its_locked() {
    for add in [modifiers::add_lock, modifiers::add_ik] {
        for turn in [0.0f32, 1.0, 2.0, 3.0, -1.5] {
            let mut s = rig("R15Rig.rbxm");
            let [body, hip, knee, foot] = ["Root", "RightHip", "RightKnee", "RightAnkle"].map(|name| bone(&s, name));
            let turn = Quat::from_rotation_y(turn);
            shift(&mut s, body, turn, Vec3::ZERO);
            add(&mut s, foot);
            shift(&mut s, body, Quat::IDENTITY, Vec3::new(0.0, -0.8, 0.0));
            let ankle = s.bones[foot].head();
            let halfway = s.bones[hip].head().lerp(ankle, 0.5);
            let goes = (s.bones[knee].head() - halfway).with_y(0.0).normalize();
            assert!(goes.dot(turn * Vec3::NEG_Z) > 0.95, "the knee goes {goes} with the body facing {}", turn * Vec3::NEG_Z);
        }
    }
}

#[test]
fn making_one_lock_leaves_the_knee_alone_in_another() {
    let mut s = rig("R15Rig.rbxm");
    let mut a = Animation { start: 0, end: 60, ..Animation::default() };
    let [body, hip, knee, foot] = ["Root", "RightHip", "RightKnee", "RightAnkle"].map(|name| bone(&s, name));
    // The knee points one way at the start and the other by the end.
    for (frame, way) in [(0, 0.6f32), (25, 0.6), (35, -0.7), (60, -0.7)] {
        a.set_key(hip, frame, Xf::new(Quat::from_rotation_y(way) * Quat::from_rotation_x(0.6), Vec3::ZERO));
        a.set_key(knee, frame, Xf::new(Quat::from_rotation_x(-1.1), Vec3::ZERO));
        a.set_key(body, frame, Xf::new(Quat::IDENTITY, Vec3::new(0.0, -0.1 - frame as f32 * 0.005, 0.0)));
    }
    a.ensure_clips(&s);
    toggle(&mut s, &mut a, foot, true, 5);
    toggle(&mut s, &mut a, foot, false, 20);
    let shown: Vec<Vec<Xf>> = (5..=20).map(|f| (a.apply(&mut s, f as f32), frames(&s)).1).collect();
    toggle(&mut s, &mut a, foot, true, 40);
    toggle(&mut s, &mut a, foot, false, 55);
    for (frame, was) in (5..=20).zip(&shown) {
        a.apply(&mut s, frame as f32);
        assert_unmoved(was, &s, &format!("frame {frame} of the first lock"));
    }
}

#[test]
fn a_lock_holds_whatever_easing_its_keys_are_given() {
    let (mut s, mut a, foot) = walk("R15Rig.rbxm", "RightAnkle", "Root", 12);
    toggle(&mut s, &mut a, foot, true, 14);
    toggle(&mut s, &mut a, foot, false, 33);
    let before = path(&mut s, &a, foot);
    let target = s.modifiers[modifiers::lock_of(&s, foot).unwrap()].influence_bone().unwrap();
    for style in [EaseStyle::Linear, EaseStyle::Bezier, EaseStyle::Sine] {
        a.tracks.get_mut(&target).unwrap().keys.iter_mut().for_each(|k| k.easing.style = style);
        for (frame, (was, now)) in before.iter().zip(path(&mut s, &a, foot)).enumerate() {
            assert!(was.distance(now) < 1e-4, "{style:?} moved it on frame {frame}");
        }
        let shown = a.curves_of(&s, target, &a.tracks[&target]).at(20.0).unwrap();
        assert_eq!(shown[VALUE_CHANNEL], 1.0, "{style:?}: the graph shows what plays");
    }
}

#[test]
fn a_lock_switched_without_auto_key_is_keyed_when_its_asked_for() {
    for (file, foot, body) in RIGS {
        let (mut s, mut a, foot) = walk(file, foot, body, 12);
        let rig = s.bones[foot].rig;
        posing::set_locks(&mut s, &mut a, &[foot], true, None);
        let target = modifiers::lock_target(&s, foot).unwrap();
        assert_eq!(modifiers::lock_target(&s, target), Some(target));
        assert!(!a.tracks.contains_key(&target), "{file}: nothing's keyed without Auto Key");
        let shown = |s: &Scene| (s.bones[target].pose, s.bones[target].value);
        let keys = |a: &Animation| a.tracks[&target].keys.iter().map(|k| k.frame).collect::<Vec<_>>();
        let closed = |s: &mut Scene, a: &Animation| {
            (0..=60).filter(|frame| {
                a.apply(s, *frame as f32);
                modifiers::is_locked(s, foot)
            }).collect::<Vec<i32>>()
        };
        // It was closed all the way along, so its first key leaves it that way.
        a.key_lock_shown(rig, target, 24, shown(&s));
        assert_eq!(keys(&a), [0], "{file}");
        assert_eq!(closed(&mut s, &a), (0..=60).collect::<Vec<_>>(), "{file}");
        a.apply(&mut s, 36.0);
        posing::set_locks(&mut s, &mut a, &[foot], false, None);
        a.key_lock_shown(rig, target, 36, shown(&s));
        assert_eq!(closed(&mut s, &a), (0..36).collect::<Vec<_>>(), "{file}: let go at 36");
        // Keying it as it already is adds nothing.
        for frame in [20, 36, 50] {
            a.apply(&mut s, frame as f32);
            a.key_lock_shown(rig, target, frame, shown(&s));
            assert_eq!(keys(&a), [0, 36], "{file}: frame {frame}");
        }
    }
}

#[test]
fn moving_a_locked_foot_moves_it_for_the_whole_lock() {
    let (mut s, mut a, foot) = walk("R15Rig.rbxm", "RightAnkle", "Root", 12);
    for (from, to) in [(10, 20), (30, 45)] {
        toggle(&mut s, &mut a, foot, true, from);
        toggle(&mut s, &mut a, foot, false, to);
    }
    let before = path(&mut s, &a, foot);
    let target = s.modifiers[modifiers::lock_of(&s, foot).unwrap()].influence_bone().unwrap();
    a.apply(&mut s, 38.0);
    let by = Vec3::new(0.3, 0.0, -0.2);
    shift(&mut s, target, Quat::IDENTITY, by);
    let keys = a.tracks[&target].keys.len();
    a.move_lock(s.bones[foot].rig, target, 38, s.bones[target].pose);
    assert_eq!(a.tracks[&target].keys.len(), keys, "it's still one key that holds it");
    let after = path(&mut s, &a, foot);
    for frame in 0..=60 {
        let wanted = if (30..45).contains(&frame) { before[frame] + by } else { before[frame] };
        assert!(after[frame].distance(wanted) < 2e-3, "frame {frame}");
    }
}

#[test]
fn a_lock_turned_round_still_covers_the_same_frames() {
    let (mut s, mut a, foot) = walk("R6Rig.rbxm", "Right Hip", "RootJoint", 12);
    let free = path(&mut s, &a, foot);
    toggle(&mut s, &mut a, foot, true, 20);
    toggle(&mut s, &mut a, foot, false, 34);
    let target = s.modifiers[modifiers::lock_of(&s, foot).unwrap()].influence_bone().unwrap();
    let all = a.tracks.iter().flat_map(|(bone, t)| t.keys.iter().map(|k| (*bone, k.frame))).collect();
    let (back, _) = scaled(&s, &a, &all, 30, -1.0);
    let closed = |a: &Animation, f: f32| a.curves_of(&s, target, &a.tracks[&target]).at(f).unwrap()[VALUE_CHANNEL] > 0.5;
    for frame in 0..60 {
        let middle = frame as f32 + 0.5;
        assert_eq!(closed(&back, 60.0 - middle), closed(&a, middle), "frame {middle}");
    }
    assert!(path(&mut s, &back, foot)[30..40].iter().all(|p| p.distance(free[20]) < 2e-3));
}

#[test]
fn a_lock_goes_round_a_loop() {
    for smooth in [false, true] {
        let (mut s, mut a, foot) = walk("R15Rig.rbxm", "RightAnkle", "Root", 12);
        a.show_clip(0);
        (a.looping, a.smooth_loop) = (true, smooth);
        let rig = s.bones[foot].rig;
        let body = bone(&s, "Root");
        a.set_key(body, 60, a.key_at(body, 0).unwrap().pose);
        assert_eq!(a.wrap_of(rig).is_some(), smooth);
        for (from, to) in [(15, 25), (48, 60), (0, 6)] {
            a.apply(&mut s, from as f32);
            let place = held(&s, foot);
            toggle(&mut s, &mut a, foot, true, from);
            assert!(modifiers::is_locked(&s, foot), "smooth {smooth}: it has to lock on frame {from}");
            toggle(&mut s, &mut a, foot, false, to);
            assert!(!modifiers::is_locked(&s, foot), "smooth {smooth}: it has to open on frame {to}");
            for frame in from..to {
                a.apply(&mut s, frame as f32);
                assert!(held(&s, foot).distance(place) < 2e-3, "smooth {smooth}: slid on frame {frame} of {from} to {to}");
            }
        }
    }
}
