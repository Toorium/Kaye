//! Sounds on the timeline, playing along with the animation: footsteps, hits, music, or a
//! line to lip sync to. This is where one plays and how its file is read. `mixer.rs` puts
//! them together and `output.rs` sends that to the speakers. No interface code.

use std::fs::File;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

use crate::media;
use crate::strip::Strip;

pub mod mixer;
#[cfg(not(target_os = "android"))]
pub mod output;

use mixer::Voice;

/// What Kaye reads by itself.
const OWN_EXTENSIONS: &[&str] = &["wav", "mp3", "ogg", "flac"];
/// What the system reads for it, as it does a video's sound.
const SYSTEM_EXTENSIONS: &[&str] = if cfg!(windows) {
    &["m4a", "aac", "wma"]
} else if cfg!(target_os = "macos") {
    &["m4a", "aac"]
} else {
    &[]
};

/// Only this much of a long sound is kept, in seconds. It's a quarter of a gigabyte.
const LONGEST: usize = 20 * 60;
/// How many samples each entry in `Samples::peaks` covers.
const PEAK: usize = 256;
/// The loudest a sample can be.
const FULL: f32 = 32768.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sound {
    /// Stays the same for the sound's whole life.
    pub id: u64,
    pub path: String,
    pub name: String,
    /// From 0 to 1.
    #[serde(default = "full_volume")]
    pub volume: f32,
    #[serde(default)]
    pub muted: bool,
    /// Every place on the timeline it plays, such as a footstep's on each step. Never empty.
    pub strips: Vec<Strip>,
}

fn full_volume() -> f32 {
    1.0
}

impl Sound {
    pub fn new(id: u64, path: String, name: String, offset: f64) -> Self {
        Self { id, path, name, volume: 1.0, muted: false, strips: vec![Strip::at(offset)] }
    }

    /// Its strips as the mixer plays them, at `fps` timeline frames a second.
    pub fn voices(&self, samples: &Arc<Samples>, fps: f64) -> impl Iterator<Item = Voice> {
        let volume = if self.muted { 0.0 } else { self.volume };
        self.strips.iter().filter(move |_| volume > 0.0).map(move |strip| Voice {
            samples: samples.clone(),
            origin: strip.offset / fps,
            from: strip.trim_in,
            to: strip.trim_out,
            volume,
        })
    }
}

/// An id no sound in the list has.
pub fn next_id(sounds: &[Sound]) -> u64 {
    sounds.iter().map(|s| s.id).max().map_or(1, |id| id + 1)
}

/// Every extension a sound can be added from, for the file picker.
pub fn extensions() -> Vec<&'static str> {
    OWN_EXTENSIONS.iter().chain(SYSTEM_EXTENSIONS).copied().collect()
}

fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension().is_some_and(|own| extensions.iter().any(|e| own.eq_ignore_ascii_case(e)))
}

pub fn is_sound(path: &Path) -> bool {
    has_extension(path, &extensions())
}

/// A sound read into memory, left and right.
pub struct Samples {
    pub rate: u32,
    pub frames: Vec<[i16; 2]>,
    /// The loudest sample in each `PEAK` of them, so a long sound draws quickly.
    peaks: Vec<u16>,
    loudest: f32,
}

impl Samples {
    pub fn new(rate: u32, frames: Vec<[i16; 2]>) -> Self {
        let peaks: Vec<u16> = frames.chunks(PEAK).map(loudest).collect();
        let loudest = peaks.iter().copied().max().unwrap_or(0) as f32 / FULL;
        Self { rate, frames, peaks, loudest }
    }

    /// The loudest it gets anywhere, from 0 to 1.
    pub fn loudest(&self) -> f32 {
        self.loudest
    }

    pub fn duration(&self) -> f64 {
        self.frames.len() as f64 / self.rate as f64
    }

    /// How loud it gets between two of its seconds, from 0 to 1.
    pub fn peak(&self, from: f64, to: f64) -> f32 {
        let sample = |time: f64| (time.max(0.0) * self.rate as f64) as usize;
        let first = sample(from);
        let last = sample(to).max(first + 1).min(self.frames.len());
        if first >= last {
            return 0.0;
        }
        let loudest = if last - first < PEAK * 2 {
            loudest(&self.frames[first..last])
        } else {
            self.peaks[first / PEAK..last.div_ceil(PEAK)].iter().copied().max().unwrap_or(0)
        };
        loudest as f32 / FULL
    }
}

fn loudest(frames: &[[i16; 2]]) -> u16 {
    frames.iter().map(|[left, right]| left.unsigned_abs().max(right.unsigned_abs())).max().unwrap_or(0)
}

/// Takes in a sound as it's decoded.
struct Reading<'a> {
    rate: u32,
    frames: Vec<[i16; 2]>,
    stop: &'a AtomicBool,
}

impl Reading<'_> {
    /// Returns false once there's enough, or nobody wants it any more.
    fn add(&mut self, rate: u32, channels: usize, samples: &[i16]) -> bool {
        self.rate = rate;
        self.frames.extend(samples.chunks_exact(channels.max(1)).map(|frame| match *frame {
            [one] => [one, one],
            [left, right] => [left, right],
            // Surround sound keeps what's in every speaker, in the middle.
            _ => [(frame.iter().map(|s| *s as i32).sum::<i32>() / channels as i32) as i16; 2],
        }));
        self.frames.len() < LONGEST * rate as usize && !self.stop.load(Ordering::Relaxed)
    }
}

/// Reads a sound file, or the sound in a video. `stop` gives up on it early.
pub fn read(path: &Path, stop: &AtomicBool) -> Result<Samples, String> {
    let file = File::open(path).map_err(|e| if e.kind() == ErrorKind::NotFound { "The file is missing.".to_string() } else { e.to_string() })?;
    let mut reading = Reading { rate: 0, frames: Vec::new(), stop };
    if has_extension(path, OWN_EXTENSIONS) {
        // What it has before a fault is still worth playing.
        let _ = decode(file, path, &mut reading);
    }
    if reading.frames.is_empty() {
        media::read_sound(path, &mut |rate, channels, samples| reading.add(rate, channels, samples))?;
    }
    if reading.frames.is_empty() || reading.rate == 0 {
        return Err("There's no sound in this file.".to_string());
    }
    reading.frames.shrink_to_fit();
    Ok(Samples::new(reading.rate, reading.frames))
}

fn decode(file: File, path: &Path, out: &mut Reading) -> Result<(), Error> {
    let mut hint = Hint::new();
    if let Some(extension) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(extension);
    }
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut format = symphonia::default::get_probe().probe(&hint, stream, FormatOptions::default(), MetadataOptions::default())?;
    let track = format.default_track(TrackType::Audio).ok_or(Error::Unsupported("no sound"))?;
    let id = track.id;
    let params = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or(Error::Unsupported("no codec"))?;
    let mut decoder = symphonia::default::get_codecs().make_audio_decoder(params, &AudioDecoderOptions::default())?;
    let mut samples: Vec<i16> = Vec::new();
    while let Some(packet) = format.next_packet()? {
        if packet.track_id != id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(decoded) => {
                decoded.copy_to_vec_interleaved(&mut samples);
                if !out.add(decoded.spec().rate(), decoded.spec().channels().count(), &samples) {
                    break;
                }
            }
            // One bad piece doesn't spoil the rest.
            Err(Error::DecodeError(_)) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Sound isn't played on Android yet, so the mix goes nowhere.
#[cfg(target_os = "android")]
pub mod output {
    use super::mixer::Mixer;

    pub struct Output;

    impl Output {
        pub fn open() -> Self {
            Self
        }

        pub fn mix<T>(&self, change: impl FnOnce(&mut Mixer) -> T) -> T {
            change(&mut Mixer::default())
        }
    }
}
