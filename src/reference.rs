//! Reference clips: a picture, GIF or video shown in its own window, playing along with
//! the timeline. This is where a clip sits on the timeline and how much of it shows. The
//! pictures themselves are read by `media.rs`. No interface code.

use serde::{Deserialize, Serialize};

use crate::strip::Strip;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reference {
    /// Stays the same for the reference's whole life, so its window can be found again.
    pub id: u64,
    pub path: String,
    pub name: String,
    #[serde(flatten)]
    pub strip: Strip,
    /// The clip's own frame rate, for playing it one frame per timeline frame. 0 for a picture.
    #[serde(default)]
    pub fps: f32,
}

impl Reference {
    pub fn new(id: u64, path: String, name: String, offset: f64) -> Self {
        Self { id, path, name, strip: Strip::at(offset), fps: 0.0 }
    }

    pub fn is_picture(&self) -> bool {
        self.strip.is_endless()
    }

    /// Timeline frames for each second of the clip. Matching the frame rate plays it at its
    /// real speed. Otherwise each of its frames takes one timeline frame, so it plays slower
    /// or faster than it was filmed.
    pub fn rate(&self, animation_fps: f32, match_fps: bool) -> f64 {
        let own = if match_fps || self.fps <= 0.0 { animation_fps } else { self.fps };
        own.max(1.0) as f64
    }
}

/// An id no reference in the list has.
pub fn next_id(references: &[Reference]) -> u64 {
    references.iter().map(|r| r.id).max().map_or(1, |id| id + 1)
}

/// Where a reference's window was left, kept with the view rather than the work.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowPlace {
    pub id: u64,
    /// Left, top, width and height, in points.
    pub rect: [f32; 4],
    pub open: bool,
    /// In a window of its own outside Kaye's.
    pub popped: bool,
}
