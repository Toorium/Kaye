//! Shake: a hand that trembles, a rumbling machine, a camera when something lands. Like the
//! rig logic, this has no interface code.
//!
//! Each of the three directions and three turns follows a curve of its own through random
//! numbers, which only depend on the seed and the moment. So a frame looks the same however
//! it's reached, and nothing has to be played through first. On a looping animation the
//! numbers go round with the loop, so its last frame runs right into its first.

use glam::{Quat, Vec3};

use crate::animation::FrameNumber;
use crate::math::Xf;
use crate::modifiers::Shake;
use crate::scene::RigId;

/// How many finer shakes Roughness lays over the first, each twice as quick as the last.
const LAYERS: u32 = 4;

/// The animation each rig plays, which says what moment a frame is.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Clock {
    pub fps: f32,
    pub rigs: Vec<Turn>,
}

/// One rig's animation: its first frame, and how many frames it is before it starts over.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Turn {
    pub rig: RigId,
    pub start: FrameNumber,
    pub round: Option<FrameNumber>,
}

impl Default for Clock {
    fn default() -> Self {
        Self { fps: 30.0, rigs: Vec::new() }
    }
}

/// How far something is moved and turned on a frame, on top of its pose.
pub(crate) fn at(shake: &Shake, clock: &Clock, rig: RigId, frame: f32) -> Xf {
    let turn = clock.rigs.iter().find(|t| t.rig == rig);
    let along = frame - turn.map_or(0.0, |t| t.start as f32);
    let speed = shake.speed.max(0.0) / clock.fps.max(1.0);
    // A loop takes a whole number of shakes, so it ends where it began.
    let (at, round) = match turn.and_then(|t| t.round) {
        Some(round) => {
            let shakes = (round as f32 * speed).round().max(2.0);
            (along / round as f32 * shakes, Some(shakes as i64))
        }
        None => (along * speed, None),
    };
    let rough = shake.roughness.clamp(0.0, 1.0);
    let three = |first: u32| Vec3::from_array(std::array::from_fn(|axis| layered(shake.seed, first + axis as u32, at, round, rough)));
    let turned = three(3) * shake.turn.to_radians();
    Xf::new(Quat::from_scaled_axis(turned), three(0) * shake.movement)
}

/// One direction's shake, about as far as 1 each way.
fn layered(seed: u32, way: u32, at: f32, round: Option<i64>, rough: f32) -> f32 {
    let (mut sum, mut power, mut strength) = (0.0, 0.0, 1.0);
    for layer in 0..LAYERS {
        let times = 1 << layer;
        sum += strength * smooth(seed, way * LAYERS + layer, at * times as f32, round.map(|r| r * times));
        power += strength * strength;
        strength *= rough;
        if strength <= 0.0 {
            break;
        }
    }
    sum / f32::sqrt(power)
}

/// A curve through random numbers from -1 to 1, one for each whole `at`, which starts over
/// every `round` of them.
fn smooth(seed: u32, way: u32, at: f32, round: Option<i64>) -> f32 {
    let (whole, t) = (at.floor() as i64, at - at.floor());
    let [a, b, c, d] = std::array::from_fn(|i| {
        let index = whole + i as i64 - 1;
        random(seed, way, round.map_or(index, |r| index.rem_euclid(r)))
    });
    // Catmull and Rom's curve: through every number, with no corners.
    0.5 * (2.0 * b + (c - a) * t + (2.0 * a - 5.0 * b + 4.0 * c - d) * t * t + (3.0 * b - a - 3.0 * c + d) * t * t * t)
}

/// Always the same number for the same three.
fn random(seed: u32, way: u32, index: i64) -> f32 {
    // SplitMix64's way of scattering bits.
    let mut x = (u64::from(seed) << 32 | u64::from(way)).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (index as u64).wrapping_mul(0xD1B5_4A32_D192_ED03);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    (x >> 40) as f32 / (1 << 23) as f32 - 1.0
}
