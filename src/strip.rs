//! Where a clip lies on the timeline: a reference video's, or a sound's. No interface code.
//!
//! A clip is placed like one in a video editor. `offset` is the timeline frame its own
//! start lands on, and `trim_in` and `trim_out` are how far into it, in seconds, it starts
//! and stops showing. Moving the strip changes `offset`, and dragging its ends changes the
//! trims, so the clip itself never slides under the strip.

use serde::{Deserialize, Serialize};

use crate::reference::Reference;
use crate::sound::Sound;

/// The shortest a strip can be trimmed to, in timeline frames.
pub const SHORTEST: f64 = 1.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Strip {
    pub offset: f64,
    pub trim_in: f64,
    pub trim_out: f64,
    /// The clip's length in seconds. 0 for a picture, which lasts as long as its strip.
    #[serde(default)]
    pub duration: f64,
}

/// Every clip on the timeline as it lies, for undo.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Clips {
    pub references: Vec<Reference>,
    pub sounds: Vec<Sound>,
}

/// Which end of a strip is being dragged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

/// `rate` is how many timeline frames a second of the clip takes.
impl Strip {
    pub fn at(offset: f64) -> Self {
        Self { offset, ..Self::default() }
    }

    /// Has no length of its own, as a picture doesn't.
    pub fn is_endless(&self) -> bool {
        self.duration <= 0.0
    }

    /// Where the strip starts and ends on the timeline.
    pub fn span(&self, rate: f64) -> (f64, f64) {
        (self.offset + self.trim_in * rate, self.offset + self.trim_out * rate)
    }

    /// The moment of the clip to show at a timeline frame. Outside the strip it holds the
    /// first or last frame shown.
    pub fn time_at(&self, frame: f64, rate: f64) -> f64 {
        ((frame - self.offset) / rate).clamp(self.trim_in, self.trim_out.max(self.trim_in))
    }

    /// Gives a new clip its whole length once that's known. A picture gets `frames` of the
    /// timeline instead.
    pub fn fill_length(&mut self, frames: f64, rate: f64) {
        if self.trim_out <= self.trim_in {
            self.trim_out = if self.is_endless() { self.trim_in + frames.max(SHORTEST) / rate } else { self.duration };
        }
    }

    /// Takes in how long the clip really is, now that it's been read.
    pub fn measure(&mut self, duration: f64) {
        // Only write what really changed, since anything written counts as unsaved work.
        if (self.duration - duration).abs() > 1e-4 {
            self.duration = duration;
            if !self.is_endless() {
                self.trim_out = self.trim_out.min(duration);
                self.trim_in = self.trim_in.min(self.trim_out);
            }
        }
    }

    /// Moves the strip by whole frames.
    pub fn move_by(&mut self, frames: f64) {
        self.offset += frames;
    }

    /// Moves the strip so it starts on `frame`.
    pub fn start_at(&mut self, frame: f64, rate: f64) {
        self.offset = frame - self.trim_in * rate;
    }

    /// Drags one end of the strip to `frame`. A clip can't be trimmed past its own ends or
    /// shorter than a frame. A picture has no ends of its own, so its start moves the strip
    /// instead.
    pub fn drag_edge(&mut self, edge: Edge, frame: f64, rate: f64) {
        let shortest = SHORTEST / rate;
        match edge {
            Edge::Start if self.is_endless() => {
                let end = self.offset + self.trim_out * rate;
                let start = frame.min(end - SHORTEST);
                self.offset = start - self.trim_in * rate;
                self.trim_out = (end - self.offset) / rate;
            }
            // A clip shorter than a frame has nowhere to trim to.
            Edge::Start => {
                self.trim_in = ((frame - self.offset) / rate).clamp(0.0, (self.trim_out - shortest).max(0.0));
            }
            Edge::End => {
                let longest = if self.is_endless() { f64::MAX } else { self.duration.max(self.trim_in + shortest) };
                self.trim_out = ((frame - self.offset) / rate).clamp(self.trim_in + shortest, longest);
            }
        }
    }
}
