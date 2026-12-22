//! How fast a walk or a run goes, from how fast the foot on the ground slides back.

use glam::{Quat, Vec3};

use crate::animation::Animation;
use crate::math::Xf;
use crate::modifiers;
use crate::scene::{BoneId, BoneLink, Drive, RigId, Scene};

/// Roblox's own `Humanoid.WalkSpeed`.
pub const WALK_SPEED: f32 = 16.0;
/// How far off the lowest point of the whole walk a foot still counts as on the ground, as a
/// share of how tall the legs are.
const ON_THE_GROUND: f32 = 0.06;
/// Feet this close in height are both as low, in studs.
const LEVEL: f32 = 0.02;
/// Anything slower is standing.
const SLOWEST: f32 = 0.5;

/// The way a rig faces along the floor.
pub fn facing(scene: &Scene, rig: RigId) -> Vec3 {
    let standing_on = scene.rigs[rig].parts.iter().find(|p| scene.parts[**p].drive == Drive::Root);
    let ahead = standing_on.map_or(scene.rigs[rig].placement.rot, |p| scene.parts[*p].world.rot) * Vec3::NEG_Z;
    Vec3::new(ahead.x, 0.0, ahead.z).try_normalize().unwrap_or(Vec3::NEG_Z)
}

/// The corners of what a bone moves, as it stands now.
fn corners(scene: &Scene, bone: BoneId) -> Vec<Vec3> {
    match scene.bones[bone].link {
        BoneLink::Joint { part1, .. } => {
            let part = &scene.parts[part1];
            let (offset, size) = part.drawn_box();
            let at = part.world * Xf::new(Quat::IDENTITY, offset);
            let side = |bits: usize, bit: usize| if bits & (1 << bit) == 0 { -0.5 } else { 0.5 };
            (0..8).map(|i| at.point(size * Vec3::new(side(i, 0), side(i, 1), side(i, 2)))).collect()
        }
        _ => vec![scene.bones[bone].head(), scene.bones[bone].tail()],
    }
}

fn lowest(points: &[Vec3]) -> f32 {
    points.iter().map(|p| p.y).fold(f32::INFINITY, f32::min)
}

/// The ends of the limbs a rig stands on.
fn feet(resting: &Scene, rig: RigId) -> Vec<BoneId> {
    let tips = modifiers::limb_tips(resting, rig);
    let heights: Vec<f32> = tips.iter().map(|tip| lowest(&corners(resting, *tip))).collect();
    let ground = heights.iter().copied().fold(f32::INFINITY, f32::min);
    tips.into_iter().zip(heights).filter(|(_, height)| height - ground < 0.3).map(|(tip, _)| tip).collect()
}

/// The WalkSpeed at which a rig's feet stay where they're put down, in studs a second. `None`
/// when it isn't walking.
pub fn matching_speed(scene: &Scene, animation: &Animation, rig: RigId) -> Option<f32> {
    let mut world = scene.clone();
    let mut resting = scene.clone();
    resting.modifiers.clear();
    resting.bones.iter_mut().for_each(|b| b.pose = Xf::IDENTITY);
    resting.evaluate();
    let feet = feet(&resting, rig);
    let tall = feet.iter().map(|foot| resting.bones[*foot].head().y - lowest(&corners(&resting, *foot))).fold(0.0, f32::max);
    let top = scene.joints(rig).iter().map(|b| resting.bones[*b].head().y).fold(f32::NEG_INFINITY, f32::max);
    let legs = (top - feet.iter().map(|foot| lowest(&corners(&resting, *foot))).fold(f32::INFINITY, f32::min)) * 0.5;
    let back = -facing(scene, rig);
    let (start, end) = animation.range_of(rig);
    let mut before: Option<Vec<Vec3>> = None;
    // For each step in time, how low the lowest point is and how fast it goes back.
    let mut steps: Vec<(f32, f32)> = Vec::new();
    for frame in start..=end {
        animation.apply(&mut world, frame as f32);
        let now: Vec<Vec3> = feet.iter().flat_map(|foot| corners(&world, *foot)).collect();
        if let Some(before) = &before {
            let halfway: Vec<(f32, f32)> = before.iter().zip(&now).map(|(a, b)| ((a.y + b.y) * 0.5, (*b - *a).dot(back) * animation.fps)).collect();
            let low = halfway.iter().map(|h| h.0).fold(f32::INFINITY, f32::min);
            // When both feet are as low, it's the one going back that carries the body.
            let standing = halfway.iter().filter(|h| h.0 <= low + LEVEL).map(|h| h.1);
            steps.extend(standing.max_by(f32::total_cmp).map(|speed| (low, speed)));
        }
        before = Some(now);
    }
    let ground = steps.iter().map(|s| s.0).fold(f32::INFINITY, f32::min);
    let mut speeds: Vec<f32> = steps.iter().filter(|s| s.0 <= ground + legs.max(tall) * ON_THE_GROUND).map(|s| s.1).collect();
    speeds.sort_unstable_by(f32::total_cmp);
    speeds.get(speeds.len() / 2).copied().filter(|speed| *speed >= SLOWEST)
}
