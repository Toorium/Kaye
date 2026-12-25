//! Autocorrect: clean animations are left alone, and faults put into them are found and put
//! right without touching anything else.

use std::collections::HashSet;
use std::f32::consts::TAU;
use std::path::Path;

use glam::{EulerRot, Quat, Vec3};
use kaye::animation::{Animation, Key, KeyId, KeyKind};
use kaye::autocorrect::{self, Fix, Settings};
use kaye::import::import_file;
use kaye::math::Xf;
use kaye::scene::{BoneId, Scene};

fn r15() -> Scene {
    let mut scene = import_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join("R15Rig.rbxm")).unwrap().scene;
    scene.evaluate();
    scene
}

fn bone(scene: &Scene, name: &str) -> BoneId {
    scene.bones.iter().position(|b| b.name == name).unwrap_or_else(|| panic!("no bone {name}"))
}

fn turned(x: f32, y: f32, z: f32) -> Quat {
    Quat::from_euler(EulerRot::XYZ, x.to_radians(), y.to_radians(), z.to_radians())
}

fn rot(turn: Quat) -> Xf {
    Xf::new(turn, Vec3::ZERO)
}

fn pos(at: Vec3) -> Xf {
    Xf::new(Quat::IDENTITY, at)
}

/// Bones, and how far through its swing each is, how wide, and how often per loop.
const WALK: [(&str, f32, f32, f32); 10] = [
    ("Waist", 0.0, 8.0, 1.0),
    ("Neck", 0.5, 6.0, 1.0),
    ("LeftShoulder", 0.0, 40.0, 1.0),
    ("RightShoulder", 0.5, 40.0, 1.0),
    ("LeftElbow", 0.1, 25.0, 1.0),
    ("RightElbow", 0.6, 25.0, 1.0),
    ("LeftHip", 0.5, 45.0, 1.0),
    ("RightHip", 0.0, 45.0, 1.0),
    ("LeftKnee", 0.75, 30.0, 1.0),
    ("RightKnee", 0.25, 30.0, 1.0),
];

/// A walk that loops, keyed at each of these frames.
fn walk(scene: &Scene, frames: &[i32], end: i32) -> Animation {
    let mut a = Animation { end, looping: true, ..Default::default() };
    for &frame in frames {
        let t = frame as f32 / end as f32;
        for (name, phase, wide, often) in WALK {
            let swing = ((t * often + phase) * TAU).sin();
            a.set_key(bone(scene, name), frame, rot(turned(swing * wide, 0.0, 0.0)));
        }
        a.set_key(bone(scene, "Root"), frame, pos(Vec3::Y * 0.15 * (t * TAU * 2.0).cos()));
    }
    a
}

fn every(step: i32, end: i32) -> Vec<i32> {
    (0..=end).step_by(step as usize).collect()
}

/// A wave: the arm goes up, waves twice with a hold between, and comes down. Plays once.
fn wave(scene: &Scene) -> Animation {
    let mut a = Animation { end: 80, looping: false, ..Default::default() };
    let (shoulder, elbow, neck) = (bone(scene, "RightShoulder"), bone(scene, "RightElbow"), bone(scene, "Neck"));
    let up = [(0, 0.0), (10, 150.0), (60, 150.0), (75, 0.0)];
    for (frame, by) in up {
        a.set_key(shoulder, frame, rot(turned(0.0, 0.0, by)));
    }
    for (frame, by) in [(0, 0.0), (10, 20.0), (17, 50.0), (24, -10.0), (30, 50.0), (40, 50.0), (47, -10.0), (54, 40.0), (75, 0.0)] {
        a.set_key(elbow, frame, rot(turned(0.0, 0.0, by)));
    }
    for (frame, by) in [(0, 0.0), (12, -12.0), (62, -10.0), (75, 0.0)] {
        a.set_key(neck, frame, rot(turned(0.0, by, 0.0)));
    }
    a
}

/// A punch: wind up slowly, strike in two frames, hold, and settle. Everything lands together.
fn punch(scene: &Scene) -> Animation {
    let mut a = Animation { end: 40, looping: false, ..Default::default() };
    let poses: [(i32, [f32; 4], f32); 7] = [
        (0, [0.0, 0.0, 0.0, 0.0], 0.0),
        (8, [-20.0, -30.0, 60.0, 10.0], -0.3),
        (14, [-30.0, -50.0, 100.0, 15.0], -0.5),
        (16, [35.0, 90.0, 5.0, -10.0], 1.0),
        (22, [38.0, 92.0, 4.0, -11.0], 1.05),
        (30, [15.0, 30.0, 20.0, -4.0], 0.4),
        (38, [0.0, 0.0, 0.0, 0.0], 0.0),
    ];
    for (frame, turns, ahead) in poses {
        for (name, by) in ["Waist", "RightShoulder", "RightElbow", "Neck"].into_iter().zip(turns) {
            a.set_key(bone(scene, name), frame, rot(turned(if name == "Waist" { 0.0 } else { by }, if name == "Waist" { by } else { 0.0 }, 0.0)));
        }
        a.set_key(bone(scene, "Root"), frame, pos(Vec3::NEG_Z * ahead));
    }
    a
}

fn look(scene: &Scene, a: &Animation, strength: f32) -> Vec<Fix> {
    autocorrect::look(scene, a, None, Settings { strength, ..Default::default() }, &HashSet::new())
}

fn say(scene: &Scene, fixes: &[Fix]) -> String {
    let lines = fixes.iter().map(|f| match f {
        Fix::Pose { bone, frame, from, to } => format!("{} at {frame} by {:.1} deg, {:.2} studs", scene.bones[*bone].name, from.rot.angle_between(to.rot).to_degrees(), from.pos.distance(to.pos)),
        Fix::Timing { bones, frame, to } => format!("{} bones from {frame} to {to}", bones.len()),
    });
    lines.collect::<Vec<_>>().join("\n")
}

fn spoil(a: &mut Animation, bone: BoneId, frame: i32, by: Quat, along: Vec3) {
    let key = *a.key_at(bone, frame).unwrap();
    a.tracks.get_mut(&bone).unwrap().insert(Key { pose: Xf::new(key.pose.rot * by, key.pose.pos + along), ..key });
}

fn off(a: &Animation, b: &Animation, bone: BoneId, frame: i32) -> f32 {
    let (a, b) = (a.key_at(bone, frame).unwrap().pose, b.key_at(bone, frame).unwrap().pose);
    a.rot.angle_between(b.rot).to_degrees() + a.pos.distance(b.pos) * 60.0
}

#[test]
fn clean_animations_are_left_alone() {
    let s = r15();
    let clean = [
        ("walk every 5", walk(&s, &every(5, 40), 40)),
        ("walk every 4", walk(&s, &every(4, 32), 32)),
        ("walk every 3", walk(&s, &every(3, 24), 24)),
        ("walk with quarters", walk(&s, &every(10, 40), 40)),
        ("walk on every frame", walk(&s, &every(1, 30), 30)),
        ("walk that doesn't loop", Animation { looping: false, ..walk(&s, &every(5, 40), 40) }),
        ("walk on uneven frames", walk(&s, &[0, 4, 9, 15, 20, 26, 31, 36, 40], 40)),
        ("wave", wave(&s)),
        ("punch", punch(&s)),
    ];
    let mut wrong = String::new();
    for (name, a) in &clean {
        for strength in [0.0, 0.5] {
            let fixes = look(&s, a, strength);
            if !fixes.is_empty() {
                wrong += &format!("{name} at {strength}:\n{}\n", say(&s, &fixes));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

#[test]
fn a_pose_out_of_line_goes_back_in() {
    let s = r15();
    let (mut wrong, mut found, mut tried) = (String::new(), 0, 0);
    for (step, end) in [(5, 40), (4, 32), (3, 30)] {
        let clean = walk(&s, &every(step, end), end);
        for (name, by) in [("LeftShoulder", turned(16.0, 0.0, 0.0)), ("RightHip", turned(0.0, 0.0, 14.0)), ("LeftElbow", turned(-10.0, 10.0, 0.0)), ("RightKnee", turned(12.0, 0.0, 0.0))] {
            for frame in every(step, end).into_iter().skip(1).rev().skip(1) {
                let bone = bone(&s, name);
                let mut a = clean.clone();
                spoil(&mut a, bone, frame, by, Vec3::ZERO);
                let before = off(&a, &clean, bone, frame);
                let fixes = look(&s, &a, 1.0);
                let only = fixes.iter().all(|f| f.keys() == [(bone, frame)]);
                fixes.iter().for_each(|f| autocorrect::accept(&mut a, f));
                let after = a.key_at(bone, frame).map_or(999.0, |_| off(&a, &clean, bone, frame));
                tried += 1;
                found += fixes.len();
                // One further off than the bone goes all around it can be meant, so it may be left.
                if fixes.len() > 1 || !only || (!fixes.is_empty() && after > before * 0.35) {
                    wrong += &format!("{name} at {frame} every {step}: {before:.1} to {after:.1}, {}\n", say(&s, &fixes).replace('\n', "; "));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
    assert!(found * 100 >= tried * 95, "found {found} of {tried}");
}

#[test]
fn a_position_goes_back_on_its_path() {
    let s = r15();
    let root = bone(&s, "Root");
    let mut clean = Animation { end: 60, looping: false, ..Default::default() };
    for frame in every(6, 60) {
        let t = frame as f32 / 60.0;
        clean.set_key(root, frame, pos(Vec3::new(t * 12.0, (t * 3.0).sin() * 2.0, 0.0)));
    }
    assert!(look(&s, &clean, 1.0).is_empty(), "{}", say(&s, &look(&s, &clean, 1.0)));
    let mut a = clean.clone();
    spoil(&mut a, root, 30, Quat::IDENTITY, Vec3::new(0.0, 0.5, 0.4));
    let fixes = look(&s, &a, 1.0);
    assert_eq!(fixes.len(), 1, "{}", say(&s, &fixes));
    autocorrect::accept(&mut a, &fixes[0]);
    assert!(off(&a, &clean, root, 30) < 4.0, "{}", off(&a, &clean, root, 30));
}

#[test]
fn a_column_off_the_beat_goes_back_on_together() {
    let s = r15();
    let clean = walk(&s, &every(5, 40), 40);
    for frame in every(5, 40).into_iter().skip(1).rev().skip(1) {
        for by in [-2, 2] {
            let keys: HashSet<KeyId> = clean.tracks.keys().map(|b| (*b, frame)).collect();
            let mut a = clean.moved(&keys, by);
            let fixes = look(&s, &a, 0.5);
            assert_eq!(fixes.len(), 1, "{frame} by {by}: {}", say(&s, &fixes));
            assert!(matches!(&fixes[0], Fix::Timing { bones, .. } if bones.len() == clean.tracks.len()));
            autocorrect::accept(&mut a, &fixes[0]);
            assert_eq!(a, clean, "{frame} by {by}");
        }
    }
}

#[test]
fn a_hold_keeps_its_length() {
    let s = r15();
    let clean = walk(&s, &every(10, 90), 90);
    let end: HashSet<KeyId> = clean.tracks.keys().map(|b| (*b, 30)).collect();
    // On frame 24 instead of 30, in the pose from 20.
    let mut a = clean.moved(&end, -6);
    for track in a.tracks.values_mut() {
        let pose = track.key_at(20).unwrap().pose;
        let key = *track.key_at(24).unwrap();
        track.insert(Key { pose, ..key });
    }
    let fixes = look(&s, &a, 0.5);
    assert!(!fixes.iter().any(|f| f.is_timing() && [20, 24].contains(&f.frame())), "{}", say(&s, &fixes));
}

#[test]
fn a_column_with_no_beat_goes_where_the_motion_is_smooth() {
    let s = r15();
    let frames = [0, 5, 12, 17, 25, 31, 36, 44, 50];
    let clean = walk(&s, &frames, 50);
    assert!(look(&s, &clean, 0.5).is_empty(), "{}", say(&s, &look(&s, &clean, 0.5)));
    let mut good = 0;
    for frame in [12, 17, 25, 31, 36] {
        let keys: HashSet<KeyId> = clean.tracks.keys().map(|b| (*b, frame)).collect();
        let a = clean.moved(&keys, 3);
        let fixes = look(&s, &a, 0.5);
        let timing: Vec<&Fix> = fixes.iter().filter(|f| f.is_timing()).collect();
        assert!(fixes.len() == timing.len() && timing.len() <= 1, "{frame}: {}", say(&s, &fixes));
        if let Some(Fix::Timing { frame: from, to, .. }) = timing.first() {
            assert_eq!(*from, frame + 3);
            assert!((to - frame).abs() <= 1, "{frame} went to {to}");
            good += 1;
        }
    }
    assert!(good >= 3, "only {good} of 5 found");
}

#[test]
fn one_bone_off_from_the_rest_joins_them() {
    let s = r15();
    let clean = walk(&s, &every(5, 40), 40);
    let knee = bone(&s, "LeftKnee");
    let mut a = clean.moved(&HashSet::from([(knee, 20)]), 1);
    let fixes = look(&s, &a, 0.5);
    assert_eq!(fixes, [Fix::Timing { bones: vec![knee], frame: 21, to: 20 }]);
    autocorrect::accept(&mut a, &fixes[0]);
    assert_eq!(a, clean);
    // One that always comes a little later is dragging on purpose.
    let late: HashSet<KeyId> = every(5, 40)[1..8].iter().map(|f| (knee, *f)).collect();
    let dragging = clean.moved(&late, 2);
    let fixes = look(&s, &dragging, 0.5);
    assert!(fixes.is_empty(), "{}", say(&s, &fixes));
}

#[test]
fn ends_holds_and_extremes_are_left_as_they_are() {
    let s = r15();
    let arm = bone(&s, "LeftShoulder");
    let clean = walk(&s, &every(5, 40), 40);
    let bad = turned(20.0, 0.0, 0.0);
    let mut a = clean.clone();
    spoil(&mut a, arm, 0, bad, Vec3::ZERO);
    spoil(&mut a, arm, 40, bad, Vec3::ZERO);
    assert!(look(&s, &a, 1.0).iter().flat_map(Fix::keys).all(|(_, f)| f != 0 && f != 40));
    let mut a = clean.clone();
    spoil(&mut a, arm, 20, bad, Vec3::ZERO);
    let key = Key { kind: KeyKind::Extreme, ..*a.key_at(arm, 20).unwrap() };
    a.tracks.get_mut(&arm).unwrap().insert(key);
    assert!(look(&s, &a, 1.0).iter().all(|f| f.keys() != [(arm, 20)]));
    let mut a = clean.clone();
    let held = a.key_at(arm, 15).unwrap().pose;
    a.set_key(arm, 20, held);
    assert!(look(&s, &a, 1.0).iter().flat_map(Fix::keys).all(|k| k != (arm, 15) && k != (arm, 20)));
}

#[test]
fn a_foot_on_the_ground_isnt_dragged_off_it() {
    let s = r15();
    let (hip, knee) = (bone(&s, "LeftHip"), bone(&s, "LeftKnee"));
    let mut a = walk(&s, &every(5, 40), 40);
    // Standing still from 15 to 20, on a knee that would otherwise be out of line.
    a.tracks.retain(|b, _| *b == hip || *b == knee);
    spoil(&mut a, knee, 20, turned(14.0, 0.0, 0.0), Vec3::ZERO);
    assert!(look(&s, &a, 1.0).iter().any(|f| f.keys() == [(knee, 20)]), "it's out of line to begin with");
    let (was, held) = (*a.key_at(hip, 15).unwrap(), *a.key_at(knee, 20).unwrap());
    a.set_key(hip, 20, was.pose);
    a.set_key(knee, 15, rot(held.pose.rot * turned(0.3, 0.0, 0.0)));
    assert!(look(&s, &a, 1.0).iter().flat_map(Fix::keys).all(|k| k != (knee, 20) && k != (knee, 15)));
}

#[test]
fn only_the_picked_and_not_the_skipped() {
    let s = r15();
    let (arm, hip) = (bone(&s, "LeftShoulder"), bone(&s, "RightHip"));
    let mut a = walk(&s, &every(5, 40), 40);
    spoil(&mut a, arm, 20, turned(18.0, 0.0, 0.0), Vec3::ZERO);
    spoil(&mut a, hip, 10, turned(18.0, 0.0, 0.0), Vec3::ZERO);
    let settings = Settings { strength: 1.0, ..Default::default() };
    assert_eq!(look(&s, &a, 1.0).len(), 2, "{}", say(&s, &look(&s, &a, 1.0)));
    let picked = autocorrect::look(&s, &a, Some(&HashSet::from([(arm, 20)])), settings, &HashSet::new());
    assert_eq!(picked.iter().flat_map(Fix::keys).collect::<Vec<_>>(), [(arm, 20)]);
    let rest = autocorrect::look(&s, &a, None, settings, &HashSet::from([(arm, 20)]));
    assert_eq!(rest.iter().flat_map(Fix::keys).collect::<Vec<_>>(), [(hip, 10)]);
    assert!(autocorrect::look(&s, &a, None, Settings { poses: false, ..settings }, &HashSet::new()).is_empty());
}

#[test]
fn accepting_all_puts_a_messy_walk_right_and_then_stops() {
    let s = r15();
    let clean = walk(&s, &every(5, 60), 60);
    let settings = Settings { strength: 1.0, ..Default::default() };
    let mut a = clean.clone();
    let bad = [("LeftShoulder", 10, 15.0), ("RightKnee", 25, -14.0), ("Neck", 30, 2.5), ("RightHip", 50, 12.0)];
    for (name, frame, by) in bad {
        spoil(&mut a, bone(&s, name), frame, turned(by, 0.0, 0.0), Vec3::ZERO);
    }
    let column: HashSet<KeyId> = clean.tracks.keys().map(|b| (*b, 35)).collect();
    let mut a = a.moved(&column, 2);
    let spoiled = a.clone();
    let done = autocorrect::accept_all(&s, &mut a, None, settings, &HashSet::new());
    assert!((5..=6).contains(&done.len()), "{done:?}");
    for (name, frame, by) in bad {
        let left = off(&a, &clean, bone(&s, name), frame);
        assert!(left < by.abs() * 0.35, "{name} is still off by {left} of {by}");
    }
    assert!(column.iter().all(|k| a.key_at(k.0, 35).is_some()));
    assert_eq!(spoiled.tracks.values().map(|t| t.keys.len()).sum::<usize>(), a.tracks.values().map(|t| t.keys.len()).sum::<usize>());
    let again = look(&s, &a, 1.0);
    assert!(again.is_empty(), "{}", say(&s, &again));
}

#[test]
fn a_captured_animation_is_looked_through_quickly() {
    let s = r15();
    let mut a = walk(&s, &every(1, 1200), 1200);
    for (index, bone) in a.tracks.keys().copied().collect::<Vec<_>>().into_iter().enumerate() {
        for frame in (20 + index as i32..1190).step_by(37) {
            spoil(&mut a, bone, frame, turned(4.0, 3.0, 0.0), Vec3::ZERO);
        }
    }
    let began = std::time::Instant::now();
    let found = look(&s, &a, 1.0).len();
    println!("{found} of {} in {:?}", a.tracks.len() * 32, began.elapsed());
    assert!(began.elapsed().as_secs_f32() < 6.0);
    assert!(found >= a.tracks.len() * 31, "{found}");
}
