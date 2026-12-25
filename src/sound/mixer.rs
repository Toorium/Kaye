//! Plays the timeline's sounds together. It's told where the animation is and hands out
//! samples for the speakers, keeping time by itself in between. Times are in seconds of the
//! timeline unless they say otherwise.

use std::sync::Arc;
use std::time::Instant;

use super::{FULL, Samples};

/// How long playing takes to come in or fade, so it starts, stops and jumps without a click.
const FADE: f64 = 0.004;
/// How far playing can be from the animation before it jumps to where that is.
const ASTRAY: f64 = 0.08;

/// One sound lying on the timeline.
#[derive(Clone)]
pub struct Voice {
    pub samples: Arc<Samples>,
    /// When the sound's own start falls, which can be before the timeline's.
    pub origin: f64,
    /// The part that plays, in seconds of the sound.
    pub from: f64,
    pub to: f64,
    pub volume: f32,
}

impl Voice {
    /// What it plays at a moment of the timeline, left and right.
    fn at(&self, moment: f64) -> [f32; 2] {
        let time = moment - self.origin;
        if time < self.from || time >= self.to {
            return [0.0; 2];
        }
        let place = time * self.samples.rate as f64;
        let before = place.floor();
        let t = (place - before) as f32;
        let frame = |offset: i64| -> [f32; 2] {
            let index = before as i64 + offset;
            match usize::try_from(index).ok().and_then(|i| self.samples.frames.get(i)) {
                Some([left, right]) => [*left as f32, *right as f32],
                None => [0.0; 2],
            }
        };
        let [a, b, c, d] = [frame(-1), frame(0), frame(1), frame(2)];
        // Trimming cuts in anywhere, so a cut fades.
        let mut gain = self.volume / FULL;
        if self.from > 0.0 {
            gain *= ((time - self.from) / FADE).min(1.0) as f32;
        }
        gain *= ((self.to - time) / FADE).min(1.0) as f32;
        [0, 1].map(|side| {
            // A smooth curve through the samples, for when the speakers run at another rate.
            let (a, b, c, d) = (a[side], b[side], c[side], d[side]);
            let curve = b + 0.5 * t * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)));
            curve * gain
        })
    }
}

/// Everything together at one moment, for a sound that goes to a file.
pub fn mixed(voices: &[Voice], moment: f64) -> [f32; 2] {
    let sum = voices.iter().map(|v| v.at(moment)).fold([0.0; 2], |a, b| [a[0] + b[0], a[1] + b[1]]);
    sum.map(|v: f32| v.clamp(-1.0, 1.0))
}

/// Where the animation is and how it's playing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Play {
    pub at: f64,
    /// Seconds of the timeline that pass each second.
    pub speed: f64,
    /// It plays from the first to the second of these, then goes round again if it loops.
    pub range: (f64, f64),
    pub looped: bool,
}

/// One place on the timeline being played. Jumping leaves the old one to fade and starts
/// another.
struct Head {
    play: Play,
    gain: f64,
    leaving: bool,
    /// Seconds until it leaves by itself, for a moment played while scrubbing.
    left: f64,
    /// When `noted` was where it was, to know where it is between fills.
    note: Instant,
    noted: f64,
    /// The speakers have taken some of it.
    started: bool,
}

impl Head {
    fn new(play: Play, left: f64, now: Instant) -> Self {
        Self { play, gain: 0.0, leaving: false, left, note: now, noted: play.at, started: false }
    }

    /// Where it is now.
    fn heard(&self, now: Instant) -> f64 {
        let at = self.noted + now.saturating_duration_since(self.note).as_secs_f64() * self.play.speed;
        self.play.wrapped(at)
    }
}

impl Play {
    /// A moment past the end of a loop, brought back round.
    fn wrapped(&self, at: f64) -> f64 {
        let (start, end) = self.range;
        if self.looped && at >= end && end > start { start + (at - start) % (end - start) } else { at }
    }
}

#[derive(Default)]
pub struct Mixer {
    voices: Vec<Voice>,
    heads: Vec<Head>,
}

impl Mixer {
    pub fn set_voices(&mut self, voices: Vec<Voice>) {
        self.voices = voices;
    }

    /// Plays from where the animation is, or carries on if it's already there. Called over
    /// and over while the animation plays.
    pub fn follow(&mut self, play: Play, now: Instant) {
        if let Some(head) = self.heads.iter_mut().find(|h| !h.leaving && h.left.is_infinite()) {
            // The speakers can take a moment to open, and then they start from here.
            if !head.started {
                *head = Head::new(play, f64::INFINITY, now);
                return;
            }
            let mut apart = (head.heard(now) - play.at).abs();
            if play.looped {
                // The end of a loop is next to its start.
                apart = apart.min((play.range.1 - play.range.0 - apart).abs());
            }
            if apart <= ASTRAY {
                // Timed from here at the new speed.
                (head.noted, head.note) = (head.heard(now), now);
                head.play = Play { at: head.play.at, ..play };
                return;
            }
        }
        self.stop();
        self.heads.push(Head::new(play, f64::INFINITY, now));
    }

    /// Plays a moment of the timeline, for hearing where the playhead was put.
    pub fn scrub(&mut self, at: f64, length: f64, now: Instant) {
        self.stop();
        self.heads.push(Head::new(Play { at, speed: 1.0, range: (at, f64::INFINITY), looped: false }, length, now));
    }

    pub fn stop(&mut self) {
        self.heads.retain_mut(|head| {
            head.leaving = true;
            // One that hasn't been heard yet has nothing to fade.
            head.gain > 0.0
        });
    }

    pub fn is_quiet(&self) -> bool {
        self.heads.is_empty()
    }

    /// Where playback has got to, if anything's playing.
    pub fn position(&self, now: Instant) -> Option<f64> {
        self.heads.iter().find(|h| !h.leaving).map(|h| h.heard(now))
    }

    /// Fills `out` with what comes next, for `channels` speakers taking `rate` samples a second.
    pub fn fill(&mut self, out: &mut [f32], channels: usize, rate: u32, now: Instant) {
        out.fill(0.0);
        let step = 1.0 / rate as f64;
        for head in &mut self.heads {
            (head.started, head.noted, head.note) = (true, head.play.at, now);
        }
        for frame in out.chunks_exact_mut(channels.max(1)) {
            let mut mix = [0.0f32; 2];
            let mut round = None;
            for head in &mut self.heads {
                let toward = if head.leaving { -step } else { step };
                head.gain = (head.gain + toward / FADE).clamp(0.0, 1.0);
                for voice in &self.voices {
                    let [left, right] = voice.at(head.play.at);
                    mix[0] += left * head.gain as f32;
                    mix[1] += right * head.gain as f32;
                }
                head.play.at += step * head.play.speed;
                head.left -= step;
                if !head.leaving && (head.left <= 0.0 || head.play.at >= head.play.range.1) {
                    head.leaving = true;
                    // Round again, over the end of this time round.
                    if head.play.looped {
                        let mut next = Head::new(Play { at: head.play.wrapped(head.play.at), ..head.play }, head.left, now);
                        (next.started, next.note, next.noted) = (true, head.note, head.noted);
                        round = Some(next);
                    }
                }
            }
            self.heads.retain(|h| !h.leaving || h.gain > 0.0);
            self.heads.extend(round);
            match frame {
                [one] => *one = ((mix[0] + mix[1]) * 0.5).clamp(-1.0, 1.0),
                [left, right, ..] => (*left, *right) = (mix[0].clamp(-1.0, 1.0), mix[1].clamp(-1.0, 1.0)),
                [] => {}
            }
        }
    }
}
