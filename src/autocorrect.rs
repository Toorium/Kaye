//! Autocorrect: finds keys that are out of line with the ones around them, in where they put a
//! bone or in when they come, and says what would put them right. It changes nothing by itself.
//! `look` finds suggestions and `accept` carries one out, and that's all the interface knows,
//! so something cleverer can do the guessing later.
//!
//! How a pose is judged: each key is guessed from the two on either side, along a smooth curve
//! through them. The misses alone say little, since a swing's furthest key is far from any
//! guess. But one key that's off leaves its mark on its neighbors' guesses too, in a pattern
//! that's known exactly. Only where that pattern accounts for the roughness is the key at fault.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::animation::{Animation, FrameNumber, Key, KeyId, KeyKind};
use crate::math::Xf;
use crate::scene::{BoneId, BoneKind, RigId, Scene};
use crate::simplify;

/// How many keys to either side a guess goes by.
const BESIDE: usize = 2;
/// How far a key is moved in time at most, in frames.
const FURTHEST: FrameNumber = 6;
/// A foot that moves less than this from one key to the next is standing, in studs.
const PLANTED: f32 = 0.03;
/// Only what's this near the floor can be standing on it, in studs. A joint is a little above
/// the sole.
const GROUND: f32 = 0.8;
/// Two poses this close are a hold, in studs.
const HELD: f32 = 0.004;
/// A bone that goes this much less far on one side of a key than on the other has got somewhere
/// and is staying about there.
const SETTLED: f32 = 0.12;
/// With keys no further apart than this, in frames, one that jumps off and back is a glitch. An
/// accent takes longer.
const GLITCH: FrameNumber = 2;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// From 0, only what's plainly wrong and only partly corrected, to 1.
    pub strength: f32,
    pub poses: bool,
    pub timing: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { strength: 0.5, poses: true, timing: true }
    }
}

impl Settings {
    fn between(&self, weak: f32, strong: f32) -> f32 {
        weak + (strong - weak) * self.strength.clamp(0.0, 1.0)
    }

    /// The least a key is off by, in studs.
    fn least(&self) -> f32 {
        self.between(0.16, 0.03)
    }

    /// How much of the roughness around a key has to be its own doing.
    fn sure(&self) -> f32 {
        self.between(0.92, 0.62)
    }

    /// How far a key can be off next to how far the bone goes around it. Any further, it's a
    /// pose of its own.
    fn most_of_span(&self) -> f32 {
        self.between(0.35, 0.75)
    }

    /// How much of the way a pose is corrected.
    fn share(&self) -> f32 {
        self.between(0.7, 1.0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Fix {
    /// The bone moves and turns to where the motion was heading.
    Pose { bone: BoneId, frame: FrameNumber, from: Xf, to: Xf },
    /// These bones' keys all go to another frame.
    Timing { bones: Vec<BoneId>, frame: FrameNumber, to: FrameNumber },
}

impl Fix {
    pub fn frame(&self) -> FrameNumber {
        match self {
            Fix::Pose { frame, .. } | Fix::Timing { frame, .. } => *frame,
        }
    }

    pub fn is_timing(&self) -> bool {
        matches!(self, Fix::Timing { .. })
    }

    /// The keys it changes.
    pub fn keys(&self) -> Vec<KeyId> {
        match self {
            Fix::Pose { bone, frame, .. } => vec![(*bone, *frame)],
            Fix::Timing { bones, frame, .. } => bones.iter().map(|b| (*b, *frame)).collect(),
        }
    }
}

/// Puts one right.
pub fn accept(animation: &mut Animation, fix: &Fix) {
    match fix {
        Fix::Pose { bone, frame, to, .. } => {
            if let Some(track) = animation.tracks.get_mut(bone) {
                if let Some(key) = track.key_at(*frame).copied() {
                    track.insert(Key { pose: *to, ..key });
                }
            }
        }
        Fix::Timing { frame, to, .. } => *animation = animation.moved(&fix.keys().into_iter().collect(), to - frame),
    }
}

/// Accepts everything there is to, one round after another, since putting one right can bring
/// out the next. A key is only ever changed once each way. Gives what was done.
pub fn accept_all(scene: &Scene, animation: &mut Animation, keys: Option<&HashSet<KeyId>>, settings: Settings, leave: &HashSet<KeyId>) -> Vec<Fix> {
    let (mut leave, mut keys) = (leave.clone(), keys.cloned());
    let mut done = Vec::new();
    for _ in 0..6 {
        let fixes = look(scene, animation, keys.as_ref(), settings, &leave);
        if fixes.is_empty() {
            break;
        }
        for fix in &fixes {
            accept(animation, fix);
            match fix {
                Fix::Pose { bone, frame, .. } => drop(leave.insert((*bone, *frame))),
                // It can still turn out to need its pose looked at, where it is now.
                Fix::Timing { bones, frame, to } => {
                    if let Some(keys) = &mut keys {
                        for bone in bones {
                            if keys.remove(&(*bone, *frame)) {
                                keys.insert((*bone, *to));
                            }
                        }
                    }
                }
            }
        }
        done.extend(fixes);
    }
    done
}

/// What's out of line, in order of time. `keys` are the only ones that may change, or any of
/// them. `leave` are ones that have been skipped.
pub fn look(scene: &Scene, animation: &Animation, keys: Option<&HashSet<KeyId>>, settings: Settings, leave: &HashSet<KeyId>) -> Vec<Fix> {
    let mut resting = scene.clone();
    resting.modifiers.clear();
    resting.bones.iter_mut().for_each(|b| b.pose = Xf::IDENTITY);
    resting.evaluate();
    let rest: Vec<Xf> = resting.bones.iter().map(|b| b.frame).collect();
    let wanted: Option<BTreeSet<RigId>> = keys.map(|keys| keys.iter().map(|(b, _)| scene.bones[*b].rig).collect());
    let mut rigs: BTreeMap<RigId, Vec<Motion>> = BTreeMap::new();
    for (bone, track) in &animation.tracks {
        let b = &scene.bones[*bone];
        let poses = b.kind.is_joint() || matches!(b.kind, BoneKind::Camera | BoneKind::Shape | BoneKind::IkTarget | BoneKind::IkPole | BoneKind::IkTop | BoneKind::LookTarget);
        if b.removed || !poses || track.keys.len() < 3 || wanted.as_ref().is_some_and(|w| !w.contains(&b.rig)) {
            continue;
        }
        let round = animation.loops(b.rig).then(|| animation.range_of(b.rig)).map(|(start, end)| end - start);
        rigs.entry(b.rig).or_default().push(Motion { bone: *bone, keys: track.keys.iter().copied().collect(), round, reach: simplify::reach(scene, &rest, *bone) });
    }
    let may = |bone: BoneId, frame: FrameNumber| keys.is_none_or(|k| k.contains(&(bone, frame))) && !leave.contains(&(bone, frame));
    let mut fixes = Vec::new();
    for motions in rigs.values() {
        let timing = if settings.timing { timing(motions, settings, &may) } else { Vec::new() };
        if settings.poses {
            // A key that comes at the wrong time looks like a wrong pose, and makes its neighbors
            // look wrong too, so poses are judged with the timing already put right.
            let moves: BTreeMap<KeyId, FrameNumber> = timing.iter().flat_map(|f| if let Fix::Timing { to, .. } = f { f.keys().into_iter().map(|k| (k, *to)).collect() } else { Vec::new() }).collect();
            let candidates = one_offs(motions, motions.iter().flat_map(|m| m.poses(settings, &may, &moves)).collect());
            if !candidates.is_empty() {
                let standing = Standing::new(scene, animation, motions, &candidates);
                fixes.extend(candidates.into_iter().filter(|f| !standing.holds(f)));
            }
        }
        fixes.extend(timing);
    }
    fixes.sort_by_key(|f| (f.frame(), !f.is_timing(), f.keys()));
    fixes
}

/// Leaves out the frames where much of the body is off at once. That's a pose someone made.
fn one_offs(motions: &[Motion], fixes: Vec<Fix>) -> Vec<Fix> {
    let mut off: BTreeMap<FrameNumber, usize> = BTreeMap::new();
    fixes.iter().for_each(|f| *off.entry(f.frame()).or_default() += 1);
    let keyed = |frame: FrameNumber| motions.iter().filter(|m| m.keys.iter().any(|k| k.frame == frame)).count();
    let made = |frame: FrameNumber| off[&frame] >= 3 && off[&frame] * 3 > keyed(frame);
    fixes.into_iter().filter(|f| !made(f.frame())).collect()
}

/// One bone's keys.
#[derive(Clone)]
struct Motion {
    bone: BoneId,
    keys: Vec<Key>,
    /// How many frames its loop is, when it goes round.
    round: Option<FrameNumber>,
    /// How far a turn of one radian moves the end of the limb, in studs.
    reach: f32,
}

/// A key's place next to another: when, how far off, and how far turned as an axis as long as
/// the angle.
#[derive(Clone, Copy)]
struct Spot {
    at: f32,
    pos: Vec3,
    turn: Vec3,
}

/// How far off a key is, and what says so.
#[derive(Clone, Copy, Default)]
struct Miss {
    by: Vec3,
    /// How much of the roughness around it that accounts for.
    share: f32,
    /// How far the bone goes around there, without this key.
    span: f32,
    /// How far the keys are from their guesses, squared, with the shakier guesses counting less.
    rough: f32,
    /// How many guesses say so.
    guesses: usize,
}

impl Motion {
    /// How many of its keys there are in a lap of its loop, when it has one that's worth going
    /// round. The last key of a loop is its first again.
    fn lap(&self) -> Option<usize> {
        let (first, last) = (self.keys.first()?.frame, self.keys.last()?.frame);
        let round = self.round?;
        let own = if last - first == round { self.keys.len() - 1 } else { self.keys.len() };
        // With fewer, a key would be among the ones it's guessed from.
        (last - first <= round && own > BESIDE * 2).then_some(own)
    }

    /// The keys around one, as far as its guesses and its neighbors' reach, and which of them
    /// it is. A loop carries on round its ends.
    fn around(&self, index: usize, moved: Option<(usize, f32)>) -> (Vec<Spot>, usize) {
        let own = &self.keys[index].pose;
        let from = own.rot.inverse();
        let far = (BESIDE * 2) as isize;
        let lap = self.lap().filter(|lap| index < *lap);
        let mut place = 0;
        let mut spots = Vec::with_capacity(BESIDE * 4 + 1);
        for by in -far..=far {
            let at = index as isize + by;
            let (i, laps) = match lap {
                Some(lap) => (at.rem_euclid(lap as isize) as usize, at.div_euclid(lap as isize)),
                None if (0..self.keys.len() as isize).contains(&at) => (at as usize, 0),
                None => continue,
            };
            if by == 0 {
                place = spots.len();
            }
            let key = &self.keys[i];
            let turn = from * key.pose.rot;
            spots.push(Spot {
                at: key.frame as f32 + (laps * self.round.unwrap_or(0) as isize) as f32 + moved.filter(|m| m.0 == i).map_or(0.0, |m| m.1),
                pos: key.pose.pos - own.pos,
                turn: if turn.w < 0.0 { (-turn).to_scaled_axis() } else { turn.to_scaled_axis() },
            });
        }
        (spots, place)
    }

    /// How far off a key is, in where it is and how it's turned. `moved` tries one of the keys
    /// this many frames later.
    fn miss(&self, index: usize, moved: Option<(usize, f32)>) -> Option<[Miss; 2]> {
        let (around, place) = self.around(index, moved);
        // Beside the ends there are too few for a pattern to show, so those are never judged.
        let mut marks: Vec<(usize, Vec<(usize, f32)>)> = Vec::new();
        for spot in place.saturating_sub(BESIDE)..(place + BESIDE + 1).min(around.len()) {
            // Keys bunched up on one side make a curve that flies off.
            let steady = |weights: &Vec<(usize, f32)>| moved.is_some() || weights.iter().map(|(_, w)| w.abs()).sum::<f32>() < 3.0;
            if let Some(weights) = guess(&around, spot).filter(steady) {
                marks.push((spot, weights));
            }
        }
        if marks.len() < 4 || !marks.iter().any(|(spot, _)| *spot == place) {
            return None;
        }
        // Turned most of the way round, there's no telling which way it went.
        let turned = around.iter().map(|s| s.turn.length()).fold(0.0, f32::max);
        let judge = |of: fn(&Spot) -> Vec3| {
            let mut miss = Miss::default();
            let (mut marked, mut both, mut all) = (0.0, Vec3::ZERO, 0.0);
            for (spot, weights) in &marks {
                let off = of(&around[*spot]) - weights.iter().map(|(i, w)| of(&around[*i]) * *w).sum::<Vec3>();
                let mark = if *spot == place { 1.0 } else { -weights.iter().find(|(i, _)| *i == place).map_or(0.0, |(_, w)| *w) };
                both += off * mark;
                marked += mark * mark;
                all += off.length_squared();
                miss.rough += off.length_squared() / (1.0 + weights.iter().map(|(_, w)| w * w).sum::<f32>()) / marks.len() as f32;
            }
            miss.guesses = marks.len();
            miss.by = both / marked;
            miss.share = if all > 1e-12 { both.length_squared() / (marked * all) } else { 0.0 };
            let near: Vec<Vec3> = around.iter().enumerate().filter(|(i, _)| *i != place && i.abs_diff(place) <= BESIDE).map(|(_, s)| of(s)).collect();
            miss.span = near.iter().enumerate().flat_map(|(i, a)| near[i + 1..].iter().map(move |b| a.distance(*b))).fold(0.0, f32::max);
            miss
        };
        (turned < 2.6).then(|| [judge(|s| s.pos), judge(|s| s.turn)])
    }

    /// Whether a key is the same as one beside it.
    fn is_held(&self, index: usize) -> bool {
        let own = &self.keys[index].pose;
        let same = |other: &Key| other.pose.pos.distance(own.pos) + other.pose.rot.angle_between(own.rot) * self.reach < HELD;
        index > 0 && same(&self.keys[index - 1]) || self.keys.get(index + 1).is_some_and(same)
    }

    /// Whether a key is part of a hold in a bone that does move, which is how long someone wanted
    /// it to be.
    fn pauses(&self, index: usize) -> bool {
        self.is_held(index) && !(0..self.keys.len()).all(|i| self.is_held(i))
    }

    /// Whether a key can be judged at all: not the first, the last, an extreme or part of a hold.
    fn is_open(&self, index: usize) -> bool {
        index > 0 && index + 1 < self.keys.len() && self.keys[index].kind != KeyKind::Extreme && self.keys[index].sets_all() && !self.is_held(index)
    }

    /// Whether it gets somewhere on this key and about stays, or was about staying until then.
    fn settles(&self, index: usize) -> bool {
        let far = |a: usize, b: usize| {
            let (a, b) = (&self.keys[a].pose, &self.keys[b].pose);
            a.pos.distance(b.pos) + a.rot.angle_between(b.rot) * self.reach
        };
        let (before, after) = (far(index - 1, index), far(index, index + 1));
        before.min(after) < before.max(after) * SETTLED
    }

    /// How far off a key is by where it is and how it's turned, going by what's sure enough,
    /// and whether that's so far that it's a pose of its own.
    fn judged(&self, index: usize, settings: Settings) -> Option<(f32, [Vec3; 2], bool)> {
        let misses = self.miss(index, None)?;
        let (mut off, mut own) = (0.0, false);
        let close = |a: usize, b: usize| self.keys.get(b).is_some_and(|k| k.frame - self.keys[a].frame <= GLITCH);
        let glitch = index > 0 && close(index - 1, index) && close(index, index + 1);
        let by = [0, 1].map(|i| {
            let (miss, reach) = (misses[i], if i == 0 { 1.0 } else { self.reach });
            let far = miss.by.length();
            // Fewer guesses line up by chance more easily.
            let sure = 1.0 - (1.0 - settings.sure()) * (miss.guesses - 1) as f32 / (BESIDE * 2) as f32;
            if far * reach < settings.least() || miss.share < sure {
                return Vec3::ZERO;
            }
            off += far * reach;
            own |= !glitch && far > miss.span * settings.most_of_span();
            miss.by
        });
        (off > 0.0).then_some((off, by, own))
    }

    fn poses(&self, settings: Settings, may: &dyn Fn(BoneId, FrameNumber) -> bool, moves: &BTreeMap<KeyId, FrameNumber>) -> Vec<Fix> {
        if !self.keys.iter().all(Key::sets_all) {
            return Vec::new();
        }
        let mut open: Vec<bool> = (0..self.keys.len()).map(|i| self.is_open(i) && may(self.bone, self.keys[i].frame)).collect();
        if !open.contains(&true) {
            return Vec::new();
        }
        let mut now = self.clone();
        for (index, key) in now.keys.iter_mut().enumerate() {
            if let Some(to) = moves.get(&(self.bone, key.frame)) {
                (key.frame, open[index]) = (*to, false);
            }
        }
        let count = now.keys.len();
        let lap = now.lap();
        let near = |a: usize, b: usize, far: usize| a.abs_diff(b) <= far || lap.is_some_and(|lap| count - a.abs_diff(b) <= far + count - lap);
        let mut judged: Vec<Option<(f32, [Vec3; 2], bool)>> = (0..count).map(|i| now.judged(i, settings)).collect();
        let mut settled = vec![false; count];
        let mut done = Vec::new();
        // The worst goes first, since it throws off its neighbors' guesses.
        loop {
            let worst = judged.iter().enumerate().filter(|(i, _)| !settled[*i]).filter_map(|(i, j)| Some((i, (*j)?)));
            let Some((index, (_, [pos, turn], own))) = worst.max_by(|a, b| a.1.0.total_cmp(&b.1.0)) else { break };
            settled[index] = true;
            if own || !open[index] {
                // It stays, so there's no telling about the ones beside it.
                settled.iter_mut().enumerate().for_each(|(other, settled)| *settled |= near(other, index, BESIDE));
                continue;
            }
            let pose = &mut now.keys[index].pose;
            *pose = Xf::new((pose.rot * Quat::from_scaled_axis(-turn * settings.share())).normalize(), pose.pos - pos * settings.share());
            done.push(index);
            for other in (0..count).filter(|o| !settled[*o] && near(*o, index, BESIDE * 2)) {
                judged[other] = now.judged(other, settings);
            }
        }
        done.into_iter().map(|i| Fix::Pose { bone: self.bone, frame: self.keys[i].frame, from: self.keys[i].pose, to: now.keys[i].pose }).collect()
    }
}

/// How much each key around one counts toward the guess of it: the one smooth curve through the
/// nearest two on either side. `None` where they say too little.
fn guess(around: &[Spot], place: usize) -> Option<Vec<(usize, f32)>> {
    let near: Vec<usize> = (place.saturating_sub(BESIDE)..(place + BESIDE + 1).min(around.len())).filter(|i| *i != place).collect();
    if near.len() < 3 || near[0] > place || near[near.len() - 1] < place {
        return None;
    }
    let at = around[place].at;
    let weight = |i: usize| near.iter().filter(|j| **j != i).map(|j| (at - around[*j].at) / (around[i].at - around[*j].at)).product::<f32>();
    Some(near.iter().map(|i| (*i, weight(*i))).collect())
}

/// Every key of one rig that lands on one frame.
struct Column<'a> {
    frame: FrameNumber,
    /// Whose, and which of its keys.
    keys: Vec<(&'a Motion, usize)>,
}

impl Column<'_> {
    fn can_move(&self, may: &dyn Fn(BoneId, FrameNumber) -> bool) -> bool {
        self.keys.iter().all(|(m, i)| m.keys[*i].kind != KeyKind::Extreme && may(m.bone, self.frame) && *i > 0 && *i + 1 < m.keys.len() && !m.pauses(*i))
    }

    fn moved_to(&self, to: FrameNumber) -> Fix {
        Fix::Timing { bones: self.keys.iter().map(|(m, _)| m.bone).collect(), frame: self.frame, to }
    }
}

fn timing(motions: &[Motion], settings: Settings, may: &dyn Fn(BoneId, FrameNumber) -> bool) -> Vec<Fix> {
    let mut by_frame: BTreeMap<FrameNumber, Vec<(&Motion, usize)>> = BTreeMap::new();
    for motion in motions {
        for (index, key) in motion.keys.iter().enumerate() {
            by_frame.entry(key.frame).or_default().push((motion, index));
        }
    }
    let columns: Vec<Column> = by_frame.into_iter().map(|(frame, keys)| Column { frame, keys }).collect();
    let strays = strays(&columns, motions.len(), may);
    let gone: HashSet<KeyId> = strays.iter().flat_map(Fix::keys).collect();
    // What's left once those are where they belong.
    let columns: Vec<Column> = columns
        .into_iter()
        .map(|c| Column { frame: c.frame, keys: c.keys.into_iter().filter(|(m, _)| !gone.contains(&(m.bone, c.frame))).collect() })
        .filter(|c| !c.keys.is_empty())
        .collect();
    let beat = beat(&columns);
    let mut fixes: Vec<Fix> = strays;
    let mut last_moved = None;
    for index in 1..columns.len().saturating_sub(1) {
        let (before, column, after) = (&columns[index - 1], &columns[index], &columns[index + 1]);
        // Next to one that's moving, there's nothing steady to go by.
        if last_moved == Some(index - 1) || !column.can_move(may) {
            continue;
        }
        let on_beat = beat.filter(|b| after.frame - before.frame == b * 2 && column.frame - before.frame != *b).map(|b| before.frame + b);
        let to = match on_beat {
            Some(to) if (to - column.frame).abs() <= FURTHEST => Some(to),
            _ => smoother(column, before.frame, after.frame, settings, beat.is_some_and(|b| column.frame - before.frame == b || after.frame - column.frame == b)),
        };
        if let Some(to) = to {
            fixes.push(column.moved_to(to));
            last_moved = Some(index);
        }
    }
    fixes
}

/// Keys a frame or two from where all the others land, on bones that otherwise land with them.
fn strays(columns: &[Column], bones: usize, may: &dyn Fn(BoneId, FrameNumber) -> bool) -> Vec<Fix> {
    if bones < 3 {
        return Vec::new();
    }
    // Where most of the bones come together.
    let main: Vec<&Column> = columns.iter().filter(|c| c.keys.len() * 2 >= bones && c.keys.len() >= 2).collect();
    let on_main = |frame: FrameNumber| main.iter().any(|c| c.frame == frame);
    let mut fixes: Vec<Fix> = Vec::new();
    for column in columns.iter().filter(|c| !on_main(c.frame)) {
        for (motion, index) in &column.keys {
            let with_others = motion.keys.iter().filter(|k| on_main(k.frame)).count();
            // One that's often apart from the rest is meant to be.
            let usually = with_others * 4 >= motion.keys.len() * 3 && with_others >= 3;
            let Some(home) = main.iter().map(|c| c.frame).filter(|f| (f - column.frame).abs() <= 2).min_by_key(|f| (f - column.frame).abs()) else { continue };
            let free = motion.keys.iter().all(|k| k.frame != home);
            let open = *index > 0 && *index + 1 < motion.keys.len() && motion.keys[*index].kind != KeyKind::Extreme && !motion.pauses(*index);
            let passes = motion.keys.iter().any(|k| k.frame != column.frame && (k.frame - column.frame).signum() == (home - column.frame).signum() && (k.frame - column.frame).abs() < (home - column.frame).abs());
            if !(usually && free && open && !passes && may(motion.bone, column.frame)) {
                continue;
            }
            match fixes.iter_mut().find(|f| matches!(f, Fix::Timing { frame, to, .. } if *frame == column.frame && *to == home)) {
                Some(Fix::Timing { bones, .. }) => bones.push(motion.bone),
                _ => fixes.push(Fix::Timing { bones: vec![motion.bone], frame: column.frame, to: home }),
            }
        }
    }
    fixes
}

/// How many frames apart the keys come, when the animation clearly keeps to it.
fn beat(columns: &[Column]) -> Option<FrameNumber> {
    let gaps: Vec<FrameNumber> = columns.windows(2).map(|w| w[1].frame - w[0].frame).collect();
    let mut counts: BTreeMap<FrameNumber, usize> = BTreeMap::new();
    gaps.iter().for_each(|g| *counts.entry(*g).or_default() += 1);
    let (beat, count) = counts.into_iter().max_by_key(|(_, count)| *count)?;
    // One key out of place spoils two gaps.
    (beat >= 3 && count >= 3 && (gaps.len() - count) * 5 <= gaps.len() * 2).then_some(beat)
}

/// The frame where these keys would fit a smooth motion, when they come too early or too late.
/// It takes several bones that agree, since for one, the pose might as well be what's wrong.
fn smoother(column: &Column, before: FrameNumber, after: FrameNumber, settings: Settings, half_on_beat: bool) -> Option<FrameNumber> {
    let moving: Vec<(&Motion, usize)> = column.keys.iter().copied().filter(|(m, i)| m.is_open(*i) && m.keys.iter().all(Key::sets_all)).collect();
    // On a beat with one of its neighbors, it's where it was put.
    let settling = moving.iter().filter(|(m, i)| m.settles(*i)).count();
    if moving.len() < 2 || half_on_beat || settling * 2 >= moving.len() {
        return None;
    }
    // How rough each bone is with the column this far along.
    let rough = |by: FrameNumber| -> Option<Vec<f32>> {
        moving
            .iter()
            .map(|(m, i)| {
                let [pos, turn] = m.miss(*i, Some((*i, by as f32)))?;
                Some(pos.rough + turn.rough * m.reach * m.reach)
            })
            .collect()
    };
    let now = rough(0)?;
    let off = moving.iter().filter(|(m, i)| m.miss(*i, Some((*i, 0.0))).is_some_and(|[pos, turn]| pos.by.length() + turn.by.length() * m.reach > settings.least())).count();
    if off < 2 || off * 2 < moving.len() {
        return None;
    }
    // A strike is quick on purpose, so nothing is squeezed in closer than it was.
    let tightest = |at: FrameNumber| (at - before).min(after - at);
    let options = (before + 1..after).filter(|f| *f != column.frame && (f - column.frame).abs() <= FURTHEST && tightest(*f) >= tightest(column.frame));
    let (to, then) = options.filter_map(|f| Some((f, rough(f - column.frame)?))).min_by(|a, b| a.1.iter().sum::<f32>().total_cmp(&b.1.iter().sum()))?;
    let better = now.iter().zip(&then).filter(|(now, then)| **then < **now * 0.5).count();
    (then.iter().sum::<f32>() < now.iter().sum::<f32>() * settings.between(0.08, 0.3) && better >= 2 && better * 3 >= moving.len() * 2).then_some(to)
}

/// Where hands and feet are on the keys around the ones to be corrected.
struct Standing {
    floor: f32,
    /// By frame, the end of every bone.
    ends: BTreeMap<FrameNumber, Vec<Vec3>>,
    /// The tips of whatever hangs from each bone, itself when nothing does.
    tips: BTreeMap<BoneId, Vec<BoneId>>,
    beside: BTreeMap<KeyId, Vec<FrameNumber>>,
}

impl Standing {
    fn new(scene: &Scene, animation: &Animation, motions: &[Motion], fixes: &[Fix]) -> Self {
        let mut beside: BTreeMap<KeyId, Vec<FrameNumber>> = BTreeMap::new();
        let mut tips = BTreeMap::new();
        for (bone, frame) in fixes.iter().flat_map(Fix::keys) {
            let Some(motion) = motions.iter().find(|m| m.bone == bone) else { continue };
            let index = motion.keys.partition_point(|k| k.frame < frame);
            beside.insert((bone, frame), [index.checked_sub(1), Some(index + 1)].into_iter().flatten().filter_map(|i| motion.keys.get(i)).map(|k| k.frame).collect());
            tips.entry(bone).or_insert_with(|| {
                let (mut tips, mut next) = (Vec::new(), vec![bone]);
                while let Some(at) = next.pop() {
                    let below: Vec<BoneId> = scene.bones[at].children.iter().copied().filter(|c| !scene.bones[*c].removed).collect();
                    if below.is_empty() { tips.push(at) } else { next.extend(below) }
                }
                tips
            });
        }
        let frames: BTreeSet<FrameNumber> = beside.iter().flat_map(|((_, frame), beside)| beside.iter().chain([frame])).copied().collect();
        let mut world = scene.clone();
        let ends = frames
            .into_iter()
            .map(|frame| {
                animation.apply(&mut world, frame as f32);
                (frame, world.bones.iter().map(|b| b.tail()).collect())
            })
            .collect();
        Self { floor: scene.dynamics.floor, ends, tips, beside }
    }

    /// Whether correcting a bone would drag along something that stands still there.
    fn holds(&self, fix: &Fix) -> bool {
        fix.keys().iter().any(|key| {
            let (Some(own), Some(beside), Some(tips)) = (self.ends.get(&key.1), self.beside.get(key), self.tips.get(&key.0)) else { return false };
            beside.iter().filter_map(|f| self.ends.get(f)).any(|other| tips.iter().any(|t| own[*t].y < self.floor + GROUND && own[*t].distance(other[*t]) < PLANTED))
        })
    }
}
