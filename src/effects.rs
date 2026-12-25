//! How ParticleEmitters, Beams and Trails look on a frame, as near as can be to Roblox's own.
//! No interface code. What's in here was measured in Studio, not taken from the documentation.
//!
//! Roblox runs its particles forward from whatever came before. Here every particle is worked
//! out from when and where it was born: `record` plays the animation through once and notes each
//! one's birth, and `draw` puts it where it is at its age. So scrubbing to a frame shows exactly
//! what playing up to it does, and a video comes out the same every time.

use std::f32::consts::{LN_2, PI, TAU};
use std::sync::Arc;

use glam::{Quat, Vec2, Vec3};

use crate::animation::Animation;
use crate::dynamics::lerp;
use crate::instances::{self, FlipbookMode, InOut, Kind, Look, Orientation, Shape, ShapeStyle, TextureMode, along, color_along};
use crate::math::Xf;
use crate::props::Prop;
use crate::scene::{BoneId, Face, Scene};

/// No more than this come out of one emitter in a second, as in Roblox.
const MOST_RATE: f32 = 400.0;
/// The most one emitter lets out over a whole animation, so a long one can't fill the memory.
const MOST_BORN: usize = 60_000;
/// Nor does Roblox go through a flipbook any faster.
const MOST_PICTURES: f32 = 30.0;

// ---- Recording ---------------------------------------------------------------------------------

/// When and where everything comes out over an animation.
#[derive(Debug, Default)]
pub struct Recorded {
    start: f32,
    /// How many moments were noted for each frame.
    per_frame: f32,
    /// How many of those there are before it goes round, or `None` when it doesn't.
    round: Option<usize>,
    fps: f32,
    emitters: Vec<Emitted>,
    trails: Vec<Laid>,
    beams: Vec<Slid>,
}

#[derive(Debug)]
struct Emitted {
    bone: BoneId,
    /// How much of the emitter's own time has gone by at each moment, which TimeScale changes.
    clock: Vec<f32>,
    born: Vec<Born>,
}

/// A particle as it starts out. All that's random about it is settled here.
#[derive(Clone, Copy, Debug)]
struct Born {
    /// The emitter's own time when it came out.
    at: f32,
    life: f32,
    /// In the world, or from the emitter when it's locked to its part.
    pos: Vec3,
    velocity: Vec3,
    pull: Vec3,
    drag: f32,
    turned: f32,
    spin: f32,
    seed: u64,
    /// Came out of one that's always on, so there are some about already when a loop starts.
    always: bool,
}

/// Where a Trail's two ends have been.
#[derive(Debug)]
struct Laid {
    bone: BoneId,
    always: bool,
    moments: Vec<Moment>,
}

#[derive(Clone, Copy, Debug)]
enum Moment {
    Off,
    /// Too close to the last to count.
    Same,
    /// Both ends, and how far they've come in all.
    At([Vec3; 2], f32),
}

/// How many lengths of itself a Beam's texture has slid along by each moment.
#[derive(Debug)]
struct Slid {
    bone: BoneId,
    by: Vec<f32>,
}

/// Numbers that look random but come out the same every time.
struct Dice(u64);

impl Dice {
    fn new(a: u64, b: u64) -> Dice {
        Dice(a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b.wrapping_add(1).wrapping_mul(0xD1B5_4A32_D192_ED03))
    }

    /// From 0 up to 1.
    fn roll(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }

    fn between(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.roll()
    }

    /// From -1 to 1.
    fn either(&mut self) -> f32 {
        self.between(-1.0, 1.0)
    }
}

/// An effect's setting, found once rather than on every frame.
struct Dial {
    prop: Prop,
    control: Option<BoneId>,
    resting: Vec3,
}

impl Dial {
    fn of(scene: &Scene, bone: BoneId, prop: Prop) -> Dial {
        Dial { prop, control: instances::control_of(scene, bone, prop), resting: instances::resting(scene, bone, prop) }
    }

    fn now(&self, scene: &Scene) -> Vec3 {
        self.prop.within(self.control.map_or(self.resting, |c| scene.bones[c].pose.pos))
    }

    fn has_keys(&self, animation: &Animation) -> bool {
        self.control.is_some_and(|c| animation.tracks.get(&c).is_some_and(|t| !t.keys.is_empty()))
    }
}

pub fn has_effects(scene: &Scene) -> bool {
    effects(scene).next().is_some()
}

fn effects(scene: &Scene) -> impl Iterator<Item = (BoneId, Kind)> + '_ {
    scene.bones.iter().enumerate().filter(|(_, b)| !b.removed).filter_map(|(id, _)| Some((id, instances::kind_of(scene, id).filter(|k| k.is_effect())?)))
}

/// An emitter's settings, each with a number for every particle that's born.
struct Settings {
    rate: Dial,
    lifetime: Dial,
    speed: Dial,
    spread: Dial,
    pull: Dial,
    drag: Dial,
    inherit: Dial,
    turned: Dial,
    spin: Dial,
}

struct Emitting {
    bone: BoneId,
    size: Option<Vec3>,
    face: Face,
    look: Look,
    enabled: Dial,
    time_scale: Dial,
    settings: Settings,
    always: bool,
    was_on: bool,
    /// How much of the next particle there is so far.
    due: f32,
    /// Where it was and how fast it was going, for VelocityInheritance.
    before: Option<Xf>,
    bursts: Vec<(f32, u32)>,
    count: u64,
    out: Emitted,
}

impl Emitting {
    fn of(scene: &Scene, animation: &Animation, bone: BoneId) -> Emitting {
        let dial = |prop| Dial::of(scene, bone, prop);
        let object = scene.bones[bone].object.as_deref();
        let enabled = dial(Prop::Enabled);
        let emit = dial(Prop::Emit);
        let keys = emit.control.and_then(|c| animation.tracks.get(&c));
        let bursts = keys.map_or(Vec::new(), |t| t.keys.iter().map(|k| (k.frame as f32, Prop::Emit.within(k.pose.pos).x.round() as u32)).filter(|b| b.1 > 0).collect());
        Emitting {
            bone,
            size: instances::part_size(scene, bone),
            face: object.map_or(Face::Top, |o| o.face),
            look: object.and_then(|o| o.look.clone()).unwrap_or_default(),
            always: !enabled.has_keys(animation),
            enabled,
            time_scale: dial(Prop::TimeScale),
            settings: Settings {
                rate: dial(Prop::Rate),
                lifetime: dial(Prop::Lifetime),
                speed: dial(Prop::Speed),
                spread: dial(Prop::SpreadAngle),
                pull: dial(Prop::Acceleration),
                drag: dial(Prop::Drag),
                inherit: dial(Prop::VelocityInheritance),
                turned: dial(Prop::Rotation),
                spin: dial(Prop::RotSpeed),
            },
            was_on: false,
            due: 0.0,
            before: None,
            bursts,
            count: 0,
            out: Emitted { bone, clock: Vec::new(), born: Vec::new() },
        }
    }

    /// Lets one out, `part` of the way from the last moment to this one.
    fn bear(&mut self, scene: &Scene, at: f32, part: f32, going: Vec3, always: bool) {
        if self.out.born.len() >= MOST_BORN {
            return;
        }
        let seed = self.count;
        self.count += 1;
        let mut dice = Dice::new(self.bone as u64, seed);
        let s = &self.settings;
        let range = |dial: &Dial, dice: &mut Dice| {
            let n = dial.now(scene);
            dice.between(n.x, n.y)
        };
        let life = range(&s.lifetime, &mut dice);
        let speed = range(&s.speed, &mut dice);
        let (pos, way) = start(&self.look, self.face, self.size, s.spread.now(scene), &mut dice);
        let turned = range(&s.turned, &mut dice);
        let spin = range(&s.spin, &mut dice);
        let now = scene.bones[self.bone].frame;
        let here = self.before.map_or(now, |before| lerp(before, now, part));
        let own = way * speed;
        let (pos, velocity) = if self.look.locked_to_part { (pos, own) } else { (here.point(pos), here.rot * own + going * s.inherit.now(scene).x) };
        self.out.born.push(Born { at, life, pos, velocity, pull: s.pull.now(scene), drag: s.drag.now(scene).x, turned: turned.to_radians(), spin: spin.to_radians(), seed, always });
    }

    /// Goes on to the next moment, which is `seconds` after the last. `frame` is where that is.
    fn step(&mut self, scene: &Scene, frame: f32, frames: f32, seconds: f32) {
        let first = self.out.clock.is_empty();
        let passed = if first { 0.0 } else { seconds * self.time_scale.now(scene).x };
        let was = self.out.clock.last().copied().unwrap_or(0.0);
        let clock = was + passed;
        let now = scene.bones[self.bone].frame;
        let going = self.before.filter(|_| seconds > 0.0).map_or(Vec3::ZERO, |b| (now.pos - b.pos) / seconds);
        let on = self.enabled.now(scene).x > 0.5;
        let rate = self.settings.rate.now(scene).x.min(MOST_RATE);
        if on && self.was_on && passed > 0.0 && rate > 0.0 {
            let more = rate * passed;
            let mut next = 1.0 - self.due;
            while next <= more {
                let part = next / more;
                self.bear(scene, was + passed * part, part, going, self.always);
                next += 1.0;
            }
            self.due = (self.due + more).fract();
        }
        if !on || !self.was_on {
            self.due = 0.0;
        }
        self.was_on = on;
        // A burst comes out all at once, whether it's on or not.
        for i in 0..self.bursts.len() {
            let (key, count) = self.bursts[i];
            if key > frame - frames && key <= frame {
                for _ in 0..count {
                    self.bear(scene, clock, 1.0, going, false);
                }
            }
        }
        self.out.clock.push(clock);
        self.before = Some(now);
    }

    /// Fills the time before the animation, for one that's been on since long before it. A loop
    /// needs none, since the end of the last time round is what's there.
    fn warm(&mut self, scene: &Scene) {
        let (rate, life) = (self.settings.rate.now(scene).x.min(MOST_RATE), self.settings.lifetime.now(scene).max_element());
        if !self.always || self.enabled.now(scene).x < 0.5 || rate <= 0.0 || self.time_scale.now(scene).x <= 0.0 {
            return;
        }
        for i in (0..(rate * life) as usize).rev() {
            self.bear(scene, -(i as f32) / rate, 1.0, Vec3::ZERO, true);
        }
    }
}

/// Plays the animation through once and notes everything that comes out.
pub fn record(scene: &Scene, animation: &Animation) -> Option<Arc<Recorded>> {
    if !has_effects(scene) {
        return None;
    }
    let mut world = scene.clone();
    let (start, end) = (animation.start, animation.end.max(animation.start));
    animation.apply(&mut world, start as f32);
    let mut emitting: Vec<Emitting> = effects(&world).filter(|(_, k)| *k == Kind::Emitter).map(|(b, _)| Emitting::of(&world, animation, b)).collect();
    let mut laying: Vec<(Laid, Dial, Dial, [Option<BoneId>; 2])> = Vec::new();
    let mut sliding: Vec<(Slid, Dial)> = Vec::new();
    for (bone, kind) in effects(&world) {
        let dial = |prop| Dial::of(&world, bone, prop);
        match kind {
            Kind::Trail => {
                let enabled = dial(Prop::Enabled);
                let ends = world.bones[bone].object.as_ref().map_or([None; 2], |o| o.ends);
                laying.push((Laid { bone, always: !enabled.has_keys(animation), moments: Vec::new() }, enabled, dial(Prop::MinLength), ends));
            }
            Kind::Beam => sliding.push((Slid { bone, by: Vec::new() }, dial(Prop::TextureSpeed))),
            _ => {}
        }
    }
    // Between frames too, for a Trail behind something quick, which would have corners in it.
    let per_frame = if laying.is_empty() { 1 } else { 2 };
    let moments = (end - start) as usize * per_frame + 1;
    let round = (animation.looping && end > start).then_some(moments - 1);
    let (frames, seconds) = (1.0 / per_frame as f32, 1.0 / (animation.fps * per_frame as f32));
    if round.is_none() {
        emitting.iter_mut().for_each(|e| e.warm(&world));
    }
    for i in 0..moments {
        let frame = start as f32 + i as f32 * frames;
        if i > 0 {
            animation.apply(&mut world, frame);
        }
        for e in &mut emitting {
            e.step(&world, frame, frames, seconds);
        }
        for (laid, enabled, least, ends) in &mut laying {
            let [Some(a), Some(b)] = *ends else { continue };
            let here = [world.bones[a].frame.pos, world.bones[b].frame.pos];
            let last = laid.moments.iter().rev().find_map(|m| match m {
                Moment::At(at, far) => Some((*at, *far)),
                _ => None,
            });
            let starting = !matches!(laid.moments.last(), Some(Moment::Same | Moment::At(..)));
            let moved = last.map_or(0.0, |(at, _)| at[0].distance(here[0]).max(at[1].distance(here[1])));
            laid.moments.push(match last {
                _ if enabled.now(&world).x < 0.5 => Moment::Off,
                Some((at, far)) if !starting => {
                    if moved < least.now(&world).x.max(1e-4) {
                        Moment::Same
                    } else {
                        Moment::At(here, far + middle(at).distance(middle(here)))
                    }
                }
                _ => Moment::At(here, last.map_or(0.0, |l| l.1)),
            });
        }
        for (slid, speed) in &mut sliding {
            let by = slid.by.last().map_or(0.0, |by| by + speed.now(&world).x * seconds);
            slid.by.push(by);
        }
    }
    Some(Arc::new(Recorded {
        start: start as f32,
        per_frame: per_frame as f32,
        round,
        fps: animation.fps,
        emitters: emitting.into_iter().map(|e| e.out).collect(),
        trails: laying.into_iter().map(|l| l.0).collect(),
        beams: sliding.into_iter().map(|s| s.0).collect(),
    }))
}

fn middle(ends: [Vec3; 2]) -> Vec3 {
    (ends[0] + ends[1]) * 0.5
}

// ---- Setting off -------------------------------------------------------------------------------

/// Which way particles leave a side, and the ways SpreadAngle's X and Y turn that.
fn ways(face: Face) -> [Vec3; 3] {
    match face {
        Face::Top => [Vec3::Y, Vec3::Z, Vec3::X],
        Face::Bottom => [Vec3::NEG_Y, Vec3::Z, Vec3::X],
        Face::Front => [Vec3::NEG_Z, Vec3::Y, Vec3::X],
        Face::Back => [Vec3::Z, Vec3::Y, Vec3::X],
        Face::Left => [Vec3::NEG_X, Vec3::Y, Vec3::Z],
        Face::Right => [Vec3::X, Vec3::Y, Vec3::Z],
    }
}

/// One way out of all those within SpreadAngle.
fn spread(face: Face, angle: Vec3, dice: &mut Dice) -> Vec3 {
    let [ahead, x, y] = ways(face);
    let a = dice.either() * angle.x.to_radians();
    let mut b = dice.either() * angle.y.to_radians();
    // Spread every way, they're even over a ball rather than crowding at its two ends.
    let evenly = (angle.x.abs() / 90.0).min(1.0);
    for _ in 0..16 {
        if dice.roll() <= 1.0 - evenly * (1.0 - b.cos().abs()) {
            break;
        }
        b = dice.either() * angle.y.to_radians();
    }
    (ahead * a.cos() + x * a.sin()) * b.cos() + y * b.sin()
}

/// Where in what it's in one starts, and which way it goes. Out of an Attachment, which has no
/// size, they all come from its middle, though they still go the way the shape sends them.
fn start(look: &Look, face: Face, size: Option<Vec3>, angle: Vec3, dice: &mut Dice) -> (Vec3, Vec3) {
    let ahead = ways(face)[0];
    let way = spread(face, angle, dice);
    let back = match look.shape_in_out {
        InOut::Outward => 1.0,
        InOut::Inward => -1.0,
        InOut::Both => {
            if dice.roll() < 0.5 {
                -1.0
            } else {
                1.0
            }
        }
    };
    let half = size.map_or(Vec3::ONE, |size| size * 0.5);
    let on_surface = look.shape_style == ShapeStyle::Surface;
    let partial = look.shape_partial;
    // One that has a way of its own to go is spread about that.
    let turned = |own: Vec3| Quat::from_rotation_arc(ahead, own) * way;
    let (pos, way) = match look.shape {
        Shape::Box => {
            let inside = Vec3::new(dice.either(), dice.either(), dice.either());
            let at = if on_surface { inside * (1.0 - ahead.abs()) + ahead } else { inside };
            (at * half, way)
        }
        Shape::Sphere => {
            let height = dice.between((partial * PI).cos(), 1.0);
            let round = dice.roll() * TAU;
            let across = (1.0 - height * height).max(0.0).sqrt();
            let [_, x, y] = ways(face);
            let own = ahead * height + (x * round.cos() + y * round.sin()) * across;
            let far = if on_surface { 1.0 } else { dice.roll() };
            let own = own * half;
            (own * far, turned(own.normalize_or(ahead)))
        }
        Shape::Cylinder => {
            let axis = match face {
                Face::Top | Face::Bottom | Face::Front => Vec3::X,
                Face::Back => Vec3::NEG_X,
                Face::Right => Vec3::Z,
                Face::Left => Vec3::NEG_Z,
            };
            let along = loop {
                let along = dice.either();
                let wide = 1.0 + (partial - 1.0) * (along + 1.0) * 0.5;
                if on_surface || partial >= 1.0 || dice.roll() <= wide.max(0.02) {
                    break along;
                }
            };
            let wide = 1.0 + (partial - 1.0) * (along + 1.0) * 0.5;
            let round = dice.roll() * TAU;
            let (x, y) = (axis.any_orthonormal_vector(), axis.cross(axis.any_orthonormal_vector()));
            let out = (x * round.cos() + y * round.sin()) * half;
            let far = if on_surface { 1.0 } else { dice.roll() };
            (axis * half * along + out * wide * far, turned(out.normalize_or(ahead)))
        }
        Shape::Disc => {
            let [_, x, y] = ways(face);
            let round = dice.roll() * TAU;
            let far = dice.between(partial * partial, 1.0).sqrt();
            let along = if on_surface { 1.0 } else { dice.either() };
            (((x * round.cos() + y * round.sin()) * far + ahead * along) * half, way)
        }
    };
    (if size.is_some() { pos } else { Vec3::ZERO }, way * back)
}

// ---- Drawing -----------------------------------------------------------------------------------

/// Where a picture is taken from.
#[derive(Clone, Copy, Debug)]
pub struct Eye {
    pub pos: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    /// Everything's seen from the same way, with nothing smaller further off.
    pub flat: bool,
}

impl Eye {
    /// The way back to the eye from somewhere.
    fn from(&self, at: Vec3) -> Vec3 {
        let back = self.right.cross(self.up);
        if self.flat { back } else { (self.pos - at).normalize_or(back) }
    }
}

/// One corner of a piece of an effect. Pieces have four, going round.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Corner {
    pub pos: [f32; 3],
    /// How much nearer it counts as being, from ZOffset.
    pub nearer: f32,
    pub uv: [f32; 2],
    /// Where the same corner is in a flipbook's next picture.
    pub next_uv: [f32; 2],
    /// As Roblox mixes them: encoded for the screen, and past 1 when they're brighter than white.
    pub color: [f32; 4],
    /// How far on to the next picture it is, LightEmission, and 1 with no picture at all.
    pub mix: [f32; 4],
}

/// Pieces that share a picture, drawn in this order.
#[derive(Clone, Debug, PartialEq)]
pub struct Batch {
    pub texture: Option<String>,
    pub corners: Vec<Corner>,
}

/// What drawing effects needs to know beyond the scene.
pub struct View<'a> {
    pub eye: Eye,
    /// Playing has gone round since it started, so what the last time round let out is still about.
    pub lapped: bool,
    /// How brightly things at a point are lit, for LightInfluence.
    pub light: &'a dyn Fn(Vec3) -> Vec3,
    /// How big a picture is, or `None` when it isn't here yet.
    pub picture: &'a dyn Fn(&str) -> Option<[u32; 2]>,
}

/// How an effect's color comes out: its brightness and the light on it.
struct Shade {
    light: Vec3,
    emission: f32,
    nearer: f32,
    plain: f32,
}

impl Shade {
    fn of(scene: &Scene, bone: BoneId, kind: Kind, at: Vec3, view: &View) -> Shade {
        let number = |prop| instances::number(scene, bone, prop).x;
        let influence = number(Prop::LightInfluence).clamp(0.0, 1.0);
        let own = Vec3::splat(number(Prop::Brightness).max(0.0).sqrt());
        let light = if influence > 0.0 { own.lerp((view.light)(at), influence.sqrt()) } else { own };
        let nearer = if kind == Kind::Trail { 0.0 } else { number(Prop::ZOffset) };
        let texture = scene.bones[bone].object.as_ref().and_then(|o| o.look.as_ref()?.texture.as_ref());
        Shade { light, emission: number(Prop::LightEmission).clamp(0.0, 1.0), nearer, plain: if texture.is_none() { 1.0 } else { 0.0 } }
    }

    fn corner(&self, pos: Vec3, uv: Vec2, color: Vec3, alpha: f32) -> Corner {
        let color = (color * self.light).extend(alpha);
        Corner { pos: pos.into(), nearer: self.nearer, uv: uv.into(), next_uv: uv.into(), color: color.into(), mix: [0.0, self.emission, self.plain, 0.0] }
    }
}

/// Every effect as it is on the frame the scene is on, the furthest first.
pub fn draw(scene: &Scene, recorded: Option<&Recorded>, view: &View) -> Vec<Batch> {
    let mut found: Vec<(f32, Batch)> = Vec::new();
    for (bone, kind) in effects(scene) {
        if !instances::shows(scene, bone) {
            continue;
        }
        let Some(look) = scene.bones[bone].object.as_ref().and_then(|o| o.look.as_ref()) else {
            continue;
        };
        let picture = look.texture.as_deref().map(|t| (view.picture)(t));
        // Roblox shows nothing until the picture's there.
        let size = match picture {
            Some(None) => continue,
            Some(Some(size)) => size,
            // A Beam or a Trail with none is plain, and an emitter with none shows nothing.
            None if kind == Kind::Emitter => continue,
            None => [1, 1],
        };
        let mut at = scene.bones[bone].frame.pos;
        let corners = match kind {
            Kind::Emitter => recorded.map_or(Vec::new(), |r| r.particles(scene, bone, look, size, view)),
            Kind::Trail => recorded.map_or(Vec::new(), |r| r.trail(scene, bone, look, view)),
            _ => beam(scene, recorded, bone, look, view),
        };
        if corners.is_empty() {
            continue;
        }
        if kind != Kind::Emitter {
            at = corners.iter().map(|c| Vec3::from(c.pos)).sum::<Vec3>() / corners.len() as f32;
        }
        let nearer = corners[0].nearer;
        found.push((view.eye.pos.distance(at) - nearer, Batch { texture: look.texture.clone(), corners }));
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    found.into_iter().map(|f| f.1).collect()
}

impl Recorded {
    /// How many moments in the scene's frame is.
    fn moment(&self, scene: &Scene) -> f32 {
        ((scene.dynamics.frame - self.start) * self.per_frame).max(0.0)
    }

    fn particles(&self, scene: &Scene, bone: BoneId, look: &Look, picture: [u32; 2], view: &View) -> Vec<Corner> {
        let Some(e) = self.emitters.iter().find(|e| e.bone == bone) else {
            return Vec::new();
        };
        let now = read(&e.clock, self.moment(scene));
        let lap = self.round.and_then(|_| e.clock.last().copied()).filter(|l| *l > 1e-4);
        let holder = scene.bones[bone].frame;
        let shade = Shade::of(scene, bone, Kind::Emitter, holder.pos, view);
        let mut found: Vec<(f32, [Corner; 4])> = Vec::new();
        for born in &e.born {
            let mut age = now - born.at;
            if age < 0.0 {
                match lap {
                    Some(lap) if born.always || view.lapped => age += lap,
                    _ => continue,
                }
            }
            while age < born.life {
                let (piece, far) = particle(born, age, look, holder, picture, &shade, &view.eye);
                if piece[0].color[3] > 0.001 {
                    found.push((far, piece));
                }
                match lap {
                    Some(lap) if born.always || view.lapped => age += lap,
                    _ => break,
                }
            }
        }
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        found.into_iter().flat_map(|f| f.1).collect()
    }

    fn trail(&self, scene: &Scene, bone: BoneId, look: &Look, view: &View) -> Vec<Corner> {
        let ends = scene.bones[bone].object.as_ref().map_or([None; 2], |o| o.ends);
        let (Some(laid), [Some(a), Some(b)]) = (self.trails.iter().find(|t| t.bone == bone), ends) else {
            return Vec::new();
        };
        let number = |prop| instances::number(scene, bone, prop).x;
        let (life, most) = (number(Prop::TrailLifetime), number(Prop::MaxLength));
        let now = self.moment(scene).min(laid.moments.len().saturating_sub(1) as f32);
        let seconds = 1.0 / (self.fps * self.per_frame);
        // Back from now through where the ends have been, until that's older than it lasts. Each
        // strip is one time it was on.
        let mut strips: Vec<Vec<(f32, [Vec3; 2])>> = Vec::new();
        let mut open = number(Prop::Enabled) > 0.5;
        if open {
            strips.push(vec![(0.0, [scene.bones[a].frame.pos, scene.bones[b].frame.pos])]);
        }
        let mut i = now.floor() as isize;
        let mut gone = 0.0;
        loop {
            if i < 0 {
                let Some(round) = self.round.filter(|_| laid.always || view.lapped) else { break };
                i += round as isize;
                gone += round as f32;
            }
            let age = (now + gone - i as f32) * seconds;
            match laid.moments.get(i as usize) {
                Some(Moment::At(at, _)) => {
                    if !open {
                        strips.push(Vec::new());
                        open = true;
                    }
                    strips.last_mut().expect("one was just started").push((age, *at));
                }
                Some(Moment::Off) | None => open = false,
                Some(Moment::Same) => {}
            }
            // One past the end, so the end itself can be found between the two.
            if age >= life {
                break;
            }
            i -= 1;
        }
        let shade = Shade::of(scene, bone, Kind::Trail, middle([scene.bones[a].frame.pos, scene.bones[b].frame.pos]), view);
        let repeat = number(Prop::TextureLength).max(0.01);
        // How far the ends had come by now, which a Static texture stays put by.
        let far_now = laid.moments[..=now as usize].iter().rev().find_map(|m| if let Moment::At(_, far) = m { Some(*far) } else { None }).unwrap_or(0.0);
        let mut out = Vec::new();
        for mut strip in strips {
            cut(&mut strip, life, most);
            let lengths: Vec<f32> = strip.windows(2).map(|w| middle(w[0].1).distance(middle(w[1].1))).collect();
            let total: f32 = lengths.iter().sum();
            if total < 1e-4 {
                continue;
            }
            let mut come = 0.0;
            let mut last: Option<[Corner; 2]> = None;
            for (k, (age, at)) in strip.iter().enumerate() {
                let time = (age / life.max(1e-4)).clamp(0.0, 1.0);
                let along_it = match look.texture_mode {
                    TextureMode::Stretch => come / total * repeat,
                    TextureMode::Wrap => come / repeat,
                    TextureMode::Static => (come - far_now) / repeat,
                };
                let wide = along(&look.size, time, 0.0).max(0.0);
                let center = middle(*at);
                let mut half = (at[1] - at[0]) * 0.5;
                if look.face_camera {
                    let next = strip.get(k + 1).or(strip.get(k.wrapping_sub(1))).map_or(center, |n| middle(n.1));
                    let run = if k + 1 < strip.len() { next - center } else { center - next };
                    half = view.eye.from(center).cross(run).normalize_or_zero() * half.length();
                }
                let (color, alpha) = (color_along(&look.color, time), 1.0 - along(&look.transparency, time, 0.0));
                let pair = [-1.0, 1.0].map(|side: f32| shade.corner(center + half * wide * side, Vec2::new(side * 0.5 + 0.5, along_it), color, alpha.clamp(0.0, 1.0)));
                if let Some([c, d]) = last.replace(pair) {
                    out.extend([c, d, pair[1], pair[0]]);
                }
                come += lengths.get(k).copied().unwrap_or(0.0);
            }
        }
        out
    }
}

/// Ends a Trail's strip exactly where it runs out of time or length.
fn cut(strip: &mut Vec<(f32, [Vec3; 2])>, life: f32, most: f32) {
    let mut come = 0.0;
    for k in 1..strip.len() {
        let ((before, a), (age, b)) = (strip[k - 1], strip[k]);
        let step = middle(a).distance(middle(b));
        let mut keep = 1.0f32;
        if age > life {
            keep = keep.min((life - before) / (age - before).max(1e-6));
        }
        if most > 0.0 && come + step > most {
            keep = keep.min((most - come) / step.max(1e-6));
        }
        if keep < 1.0 {
            let keep = keep.max(0.0);
            strip[k] = (before + (age - before) * keep, [a[0].lerp(b[0], keep), a[1].lerp(b[1], keep)]);
            strip.truncate(k + 1);
            return;
        }
        come += step;
    }
}

/// A list with a number for each moment, in between two of them.
fn read(list: &[f32], at: f32) -> f32 {
    let Some(last) = list.len().checked_sub(1) else {
        return 0.0;
    };
    let at = at.clamp(0.0, last as f32);
    let first = at.floor() as usize;
    list[first] + (list[(first + 1).min(last)] - list[first]) * at.fract()
}

/// How far something goes and how fast it's then going, with a steady pull on it and air
/// halving its speed `drag` times a second.
fn flown(velocity: Vec3, pull: Vec3, drag: f32, t: f32) -> (Vec3, Vec3) {
    let k = drag * LN_2;
    if k.abs() < 1e-3 {
        return (velocity * t + pull * t * t * 0.5, velocity + pull * t);
    }
    let left = (-k * t).exp();
    let reach = (1.0 - left) / k;
    (velocity * reach + pull * ((t - reach) / k), velocity * left + pull * reach)
}

fn particle(born: &Born, age: f32, look: &Look, holder: Xf, picture: [u32; 2], shade: &Shade, eye: &Eye) -> ([Corner; 4], f32) {
    let time = (age / born.life.max(1e-4)).clamp(0.0, 1.0);
    let mut dice = Dice::new(born.seed, 0x5EED);
    let (gone, mut velocity) = flown(born.velocity, born.pull, born.drag, age);
    let mut at = born.pos + gone;
    if look.locked_to_part {
        (at, velocity) = (holder.point(at), holder.rot * velocity);
    }
    let back = eye.from(at);
    let turned = born.turned + born.spin * age;
    // Seen from the front, turning goes counter-clockwise for ones that face the camera, and
    // clockwise for ones that go by their own way.
    let (right, up, turned) = match look.orientation {
        Orientation::Camera => (eye.right, eye.up, turned),
        Orientation::CameraUpright => (Vec3::Y.cross(back).normalize_or(eye.right), Vec3::Y, turned),
        Orientation::Along => match velocity.try_normalize() {
            Some(way) => (-way, way.cross(back).normalize_or(eye.up), -turned),
            None => (eye.right, eye.up, turned),
        },
        Orientation::Across => {
            let n = velocity.normalize_or(Vec3::Y);
            let up = (Vec3::Y - n * n.y).try_normalize().unwrap_or(if n.y > 0.0 { Vec3::NEG_Z } else { Vec3::Z });
            (up.cross(n), up, -turned)
        }
    };
    let (sin, cos) = turned.sin_cos();
    let (right, up) = (right * cos + up * sin, up * cos - right * sin);
    let size = along(&look.size, time, dice.either()).max(0.0);
    let squash = along(&look.squash, time, dice.either());
    let more = 1.0 + squash.abs();
    // Size is from the middle to the edge, so one of size 2 is four studs across.
    let (wide, high) = if squash >= 0.0 { (size / more, size * more) } else { (size * more, size / more) };
    let alpha = (1.0 - along(&look.transparency, time, dice.either())).clamp(0.0, 1.0);
    let color = color_along(&look.color, time);
    let (now, next, part) = pictures(look, time, age, &mut dice);
    // Half a dot in from the edges, or the other side of the picture would show there.
    let inset = Vec2::new(0.5 / picture[0].max(1) as f32, 0.5 / picture[1].max(1) as f32);
    let cell = Vec2::new(1.0 / look.flipbook.columns.max(1) as f32, 1.0 / look.flipbook.rows.max(1) as f32);
    let place = |index: u32, corner: Vec2| {
        let from = Vec2::new((index % look.flipbook.columns.max(1)) as f32, (index / look.flipbook.columns.max(1)) as f32) * cell;
        from + inset + corner * (cell - inset * 2.0)
    };
    let corners = [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y].map(|c| {
        let pos = at + right * wide * (c.x * 2.0 - 1.0) + up * high * (1.0 - c.y * 2.0);
        let mut corner = shade.corner(pos, place(now, c), color, alpha);
        corner.next_uv = place(next, c).into();
        corner.mix[0] = part;
        corner
    });
    (corners, if eye.flat { -at.dot(back) } else { eye.pos.distance(at) })
}

/// Which picture of its flipbook a particle shows, the one after, and how far between them it is.
fn pictures(look: &Look, time: f32, age: f32, dice: &mut Dice) -> (u32, u32, f32) {
    let book = &look.flipbook;
    let count = book.count();
    let speed = dice.between(book.speed[0], book.speed[1]).clamp(0.0, MOST_PICTURES);
    let first = if book.random_start { (dice.roll() * count as f32) as u32 } else { 0 };
    if count < 2 {
        return (0, 0, 0.0);
    }
    let along = match book.mode {
        // Once through over its whole life, however long that is.
        FlipbookMode::OneShot => time * count as f32,
        _ => age * speed,
    };
    let (step, part) = (along.floor() as u32, along.fract());
    let picture = |step: u32| match book.mode {
        FlipbookMode::Loop => (first + step) % count,
        FlipbookMode::OneShot => (first + step).min(count - 1),
        FlipbookMode::PingPong => {
            let at = (first + step) % (count * 2 - 2);
            if at < count { at } else { count * 2 - 2 - at }
        }
        FlipbookMode::Random => (Dice::new(dice.0, u64::from(step)).roll() * count as f32) as u32 % count,
    };
    (picture(step), picture(step + 1), if book.blend { part } else { 0.0 })
}

/// A Beam's curve goes out of its first Attachment along that one's X axis, and into its second
/// along that one's.
fn beam(scene: &Scene, recorded: Option<&Recorded>, bone: BoneId, look: &Look, view: &View) -> Vec<Corner> {
    let ends = scene.bones[bone].object.as_ref().map_or([None; 2], |o| o.ends);
    let number = |prop| instances::number(scene, bone, prop).x;
    let ([Some(a), Some(b)], true) = (ends, number(Prop::Enabled) > 0.5) else {
        return Vec::new();
    };
    let (a, b) = (scene.bones[a].frame, scene.bones[b].frame);
    let curve = [a.pos, a.pos + a.rot * Vec3::X * number(Prop::CurveSize0), b.pos - b.rot * Vec3::X * number(Prop::CurveSize1), b.pos];
    let on_curve = |t: f32| {
        let s = 1.0 - t;
        curve[0] * (s * s * s) + curve[1] * (3.0 * s * s * t) + curve[2] * (3.0 * s * t * t) + curve[3] * (t * t * t)
    };
    let count = look.segments.max(1);
    let points: Vec<Vec3> = (0..=count).map(|i| on_curve(i as f32 / count as f32)).collect();
    let slid = recorded.and_then(|r| Some(read(&r.beams.iter().find(|s| s.bone == bone)?.by, r.moment(scene)))).unwrap_or(0.0);
    let repeat = number(Prop::TextureLength).max(0.01);
    let total: f32 = points.windows(2).map(|w| w[0].distance(w[1])).sum();
    let shade = Shade::of(scene, bone, Kind::Beam, (a.pos + b.pos) * 0.5, view);
    let (width0, width1) = (number(Prop::Width0), number(Prop::Width1));
    let mut out = Vec::new();
    let mut last: Option<[Corner; 2]> = None;
    let mut come = 0.0;
    for (i, at) in points.iter().enumerate() {
        let t = i as f32 / count as f32;
        let across = if look.face_camera {
            // Square to the line straight between its ends, however it curves.
            (b.pos - a.pos).cross(view.eye.from(*at)).normalize_or_zero()
        } else {
            (a.rot * Vec3::NEG_Y).lerp(b.rot * Vec3::NEG_Y, t).normalize_or_zero()
        };
        let half = across * (width0 + (width1 - width0) * t) * 0.5;
        // Stretched, TextureLength is how many times over the picture goes.
        let along_it = if look.texture_mode == TextureMode::Stretch { t * repeat } else { come / repeat };
        let (color, alpha) = (color_along(&look.color, t), 1.0 - along(&look.transparency, t, 0.0));
        let pair = [-1.0, 1.0].map(|side: f32| shade.corner(*at + half * side, Vec2::new(side * 0.5 + 0.5, along_it - slid), color, alpha.clamp(0.0, 1.0)));
        if let Some([c, d]) = last.replace(pair) {
            out.extend([c, d, pair[1], pair[0]]);
        }
        if let Some(next) = points.get(i + 1) {
            come += at.distance(*next);
        }
    }
    if total > 1e-4 { out } else { Vec::new() }
}

