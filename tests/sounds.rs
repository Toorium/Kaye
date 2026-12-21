//! Sounds on the timeline: reading each kind of file, and playing them in step with the
//! animation.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use kaye::sound::mixer::{Mixer, Play, Voice};
use kaye::sound::{self, Samples, Sound};
use kaye::strip::{Edge, Strip};

fn read(path: &Path) -> Result<Samples, String> {
    sound::read(path, &AtomicBool::new(false))
}

/// A .wav of 16-bit samples, `channels` taking turns.
fn wav(name: &str, rate: u32, channels: u16, samples: &[i16]) -> PathBuf {
    let folder = std::env::temp_dir().join("kaye-sound-tests");
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join(name);
    let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    let mut file = Vec::new();
    file.extend(b"RIFF");
    file.extend((36 + data.len() as u32).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16u32.to_le_bytes());
    file.extend(1u16.to_le_bytes());
    file.extend(channels.to_le_bytes());
    file.extend(rate.to_le_bytes());
    file.extend((rate * channels as u32 * 2).to_le_bytes());
    file.extend((channels * 2).to_le_bytes());
    file.extend(16u16.to_le_bytes());
    file.extend(b"data");
    file.extend((data.len() as u32).to_le_bytes());
    file.extend(data);
    std::fs::write(&path, file).unwrap();
    path
}

#[test]
fn reads_a_wav_exactly() {
    let path = wav("stereo.wav", 8000, 2, &[1000, -2000, 3000, -4000, 32767, -32768]);
    let samples = read(&path).unwrap();
    assert_eq!(samples.rate, 8000);
    assert_eq!(samples.frames, [[1000, -2000], [3000, -4000], [32767, -32768]]);
    // One channel comes out of both speakers.
    let path = wav("mono.wav", 8000, 1, &[5, -7]);
    assert_eq!(read(&path).unwrap().frames, [[5, 5], [-7, -7]]);
    // More than two are mixed down, so nothing is lost.
    let path = wav("surround.wav", 8000, 4, &[400, 800, 1200, 1600]);
    assert_eq!(read(&path).unwrap().frames, [[1000, 1000]]);
}

/// Each holds a quarter of a second of silence and then a quarter of a tone, so one read with
/// its start cut off or padded would be caught.
#[test]
fn reads_every_kind_of_sound_at_the_right_time() {
    let mut files = vec!["tone.mp3", "tone.ogg", "tone.flac"];
    if kaye::media::PLAYS_VIDEOS {
        // A video's sound, which the system reads.
        files.push("clip.mp4");
    }
    for file in files {
        let samples = read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/sounds").join(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
        assert_eq!(samples.rate, 44100, "{file}");
        assert!((samples.duration() - 0.5).abs() < 0.06, "{file} lasts {}", samples.duration());
        assert!(samples.peak(0.0, 0.22) < 0.05, "{file} is quiet first: {}", samples.peak(0.0, 0.22));
        assert!((samples.peak(0.28, 0.45) - 0.5).abs() < 0.08, "{file} then plays: {}", samples.peak(0.28, 0.45));
        assert!((samples.loudest() - 0.5).abs() < 0.1, "{file}");
    }
}

#[test]
fn says_what_is_wrong_with_a_file() {
    let error = |path: &Path| read(path).err().unwrap();
    assert_eq!(error(Path::new("nowhere/step.wav")), "The file is missing.");
    let folder = std::env::temp_dir().join("kaye-sound-tests");
    std::fs::create_dir_all(&folder).unwrap();
    let broken = folder.join("broken.mp3");
    std::fs::write(&broken, b"not a sound at all").unwrap();
    assert!(!error(&broken).is_empty());
    if kaye::media::PLAYS_VIDEOS {
        let silent = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/sounds/silent.mp4");
        assert_eq!(error(&silent), "There's no sound in this file.");
    }
}

#[test]
fn a_sound_saves_with_the_project() {
    let mut scene = kaye::scene::Scene::default();
    let mut step = Sound::new(3, "step.wav".into(), "step".into(), 12.0);
    step.volume = 0.4;
    step.muted = true;
    step.strips.push(Strip { offset: 24.0, trim_in: 0.1, trim_out: 0.5, duration: 0.8 });
    scene.sounds.push(step);
    let back: kaye::scene::Scene = serde_json::from_str(&serde_json::to_string(&scene).unwrap()).unwrap();
    assert_eq!(back.sounds, scene.sounds);
    // A scene with none leaves the field out, so older Kaye opens it unchanged.
    assert!(!serde_json::to_string(&kaye::scene::Scene::default()).unwrap().contains("sounds"));
}

#[test]
fn a_sound_shorter_than_a_frame_can_still_be_trimmed() {
    let mut strip = Strip { offset: 5.0, trim_in: 0.0, trim_out: 0.01, duration: 0.01 };
    strip.drag_edge(Edge::Start, 8.0, 30.0);
    assert_eq!(strip.trim_in, 0.0);
    strip.drag_edge(Edge::End, 5.0, 30.0);
    let (start, end) = strip.span(30.0);
    assert!((end - start - 1.0).abs() < 1e-9);
}

const RATE: u32 = 1000;

/// A sound that counts up, so what's heard says where it was: sample `n` is `n`, and 1000 of
/// them make a second.
fn counting(seconds: f64) -> Arc<Samples> {
    let frames = (0..(seconds * RATE as f64) as i16).map(|n| [n, -n]).collect();
    Arc::new(Samples::new(RATE, frames))
}

fn whole(samples: &Arc<Samples>, origin: f64) -> Voice {
    Voice { samples: samples.clone(), origin, from: 0.0, to: samples.duration(), volume: 1.0 }
}

fn playing(at: f64, range: (f64, f64), looped: bool) -> Play {
    Play { at, speed: 1.0, range, looped }
}

/// What the next `count` samples say about where the left speaker is in the sound.
fn heard(mixer: &mut Mixer, count: usize, now: Instant) -> Vec<f32> {
    let mut out = vec![0.0; count * 2];
    mixer.fill(&mut out, 2, RATE, now);
    out.chunks(2).map(|frame| frame[0] * 32768.0).collect()
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.6
}

#[test]
fn plays_from_where_the_animation_is() {
    let samples = counting(10.0);
    let now = Instant::now();
    let mut mixer = Mixer::default();
    // It starts two seconds into the timeline.
    mixer.set_voices(vec![whole(&samples, 2.0)]);
    mixer.follow(playing(2.5, (0.0, 20.0), false), now);
    let out = heard(&mut mixer, 100, now);
    assert!(out[0].abs() < 200.0, "it comes in without a click");
    assert!(close(out[50], 550.0), "half a second in and 50 samples on: {}", out[50]);
    // Before its start there's nothing, and it comes in on time.
    let mut mixer = Mixer::default();
    mixer.set_voices(vec![whole(&samples, 2.0)]);
    mixer.follow(playing(1.95, (0.0, 20.0), false), now);
    let out = heard(&mut mixer, 100, now);
    assert_eq!(out[40], 0.0);
    assert!(close(out[90], 40.0), "{}", out[90]);
}

#[test]
fn carries_on_while_it_is_in_step_and_jumps_when_it_is_not() {
    let samples = counting(10.0);
    let start = Instant::now();
    let mut mixer = Mixer::default();
    mixer.set_voices(vec![whole(&samples, 0.0)]);
    mixer.follow(playing(1.0, (0.0, 10.0), false), start);
    heard(&mut mixer, 100, start);
    // The animation is drawn a little unevenly, which can't be heard.
    let later = start + Duration::from_millis(100);
    mixer.follow(playing(1.13, (0.0, 10.0), false), later);
    let out = heard(&mut mixer, 100, later);
    assert!(close(out[0], 1100.0) && close(out[99], 1199.0), "no jump: {} {}", out[0], out[99]);
    // The playhead was dragged.
    let moved = start + Duration::from_millis(200);
    mixer.follow(playing(5.0, (0.0, 10.0), false), moved);
    let out = heard(&mut mixer, 100, moved);
    assert!(close(out[50], 5050.0), "{}", out[50]);
    assert!((mixer.position(moved).unwrap() - 5.0).abs() < 1e-6);
}

#[test]
fn a_loop_goes_round_without_waiting_for_the_animation() {
    let samples = counting(10.0);
    let now = Instant::now();
    let mut mixer = Mixer::default();
    mixer.set_voices(vec![whole(&samples, 0.0)]);
    mixer.follow(playing(1.95, (1.0, 2.0), true), now);
    let out = heard(&mut mixer, 150, now);
    assert!(close(out[40], 1990.0), "{}", out[40]);
    assert!(close(out[80], 1030.0), "round again from one second: {}", out[80]);
    // The animation has gone round as well, a little behind, and that's still in step.
    let later = now + Duration::from_millis(60);
    mixer.follow(playing(1.99, (1.0, 2.0), true), later);
    assert!((mixer.position(later).unwrap() - 1.01).abs() < 1e-6, "{:?}", mixer.position(later));
    // Without looping it stops at the end.
    let mut mixer = Mixer::default();
    mixer.set_voices(vec![whole(&samples, 0.0)]);
    mixer.follow(playing(1.95, (1.0, 2.0), false), now);
    let out = heard(&mut mixer, 150, now);
    assert_eq!(out[100], 0.0);
    assert!(mixer.is_quiet());
}

#[test]
fn speed_and_the_speakers_own_rate_keep_it_in_time() {
    let samples = counting(10.0);
    let now = Instant::now();
    let mut mixer = Mixer::default();
    mixer.set_voices(vec![whole(&samples, 0.0)]);
    mixer.follow(Play { speed: 2.0, ..playing(1.0, (0.0, 10.0), false) }, now);
    let out = heard(&mut mixer, 100, now);
    assert!(close(out[50], 1100.0), "twice as fast gets twice as far: {}", out[50]);
    // Speakers that take five times the samples hear the ones between made up smoothly.
    let mut mixer = Mixer::default();
    mixer.set_voices(vec![whole(&samples, 0.0)]);
    mixer.follow(playing(1.0, (0.0, 10.0), false), now);
    let mut out = vec![0.0; 600];
    mixer.fill(&mut out, 1, RATE * 5, now);
    // Left and right cancel out on one speaker.
    assert!(out.iter().all(|s| s.abs() < 1e-3));
    let mut mixer = Mixer::default();
    mixer.set_voices(vec![whole(&samples, 0.0)]);
    mixer.follow(playing(1.0, (0.0, 10.0), false), now);
    let mut out = vec![0.0; 1200];
    mixer.fill(&mut out, 2, RATE * 5, now);
    assert!((out[2 * 252] * 32768.0 - 1050.4).abs() < 0.01, "{}", out[2 * 252] * 32768.0);
}

#[test]
fn scrubbing_plays_a_moment_and_stops() {
    let samples = counting(10.0);
    let now = Instant::now();
    let mut mixer = Mixer::default();
    mixer.set_voices(vec![whole(&samples, 0.0)]);
    mixer.scrub(3.0, 0.05, now);
    let out = heard(&mut mixer, 100, now);
    assert!(close(out[30], 3030.0), "{}", out[30]);
    assert_eq!(out[70], 0.0);
    assert!(mixer.is_quiet());
    // With nothing to play it through, moments don't pile up.
    for frame in 0..100 {
        mixer.scrub(frame as f64, 0.05, now);
    }
    heard(&mut mixer, 100, now);
    assert!(mixer.is_quiet());
}

#[test]
fn stopping_fades_rather_than_clicks() {
    let loud = Arc::new(Samples::new(48000, vec![[20000, 20000]; 48000]));
    let now = Instant::now();
    let mut mixer = Mixer::default();
    mixer.set_voices(vec![whole(&loud, 0.0)]);
    mixer.follow(playing(0.1, (0.0, 1.0), false), now);
    let mut out = vec![0.0; 2000];
    mixer.fill(&mut out, 2, 48000, now);
    mixer.stop();
    let mut after = vec![0.0; 2000];
    mixer.fill(&mut after, 2, 48000, now);
    let all: Vec<f32> = out.iter().chain(&after).step_by(2).copied().collect();
    assert!((all[900] - 20000.0 / 32768.0).abs() < 1e-3);
    assert!(all.windows(2).all(|pair| (pair[0] - pair[1]).abs() < 0.01), "no jumps anywhere");
    assert_eq!(*all.last().unwrap(), 0.0);
    assert!(mixer.is_quiet());
}

#[test]
fn volume_mute_and_trims_are_heard() {
    let samples = counting(10.0);
    let now = Instant::now();
    let mut sound = Sound::new(1, String::new(), String::new(), 30.0);
    // From two to four seconds in, so it's heard from the third to the fifth of the timeline.
    sound.strips[0] = Strip { offset: 30.0, trim_in: 2.0, trim_out: 4.0, duration: 10.0 };
    sound.strips.push(Strip { offset: 300.0, trim_in: 0.0, trim_out: 10.0, duration: 10.0 });
    sound.volume = 0.5;
    let at = |sound: &Sound, moment: f64| {
        let mut mixer = Mixer::default();
        mixer.set_voices(sound.voices(&samples, 30.0).collect());
        mixer.follow(playing(moment, (0.0, 100.0), false), now);
        heard(&mut mixer, 51, now)[50]
    };
    assert_eq!(at(&sound, 2.5), 0.0, "trimmed off");
    assert!(close(at(&sound, 3.5), 2550.0 * 0.5), "{}", at(&sound, 3.5));
    assert_eq!(at(&sound, 5.5), 0.0);
    assert!(close(at(&sound, 11.0), 1050.0 * 0.5), "and again at ten seconds: {}", at(&sound, 11.0));
    sound.muted = true;
    assert_eq!(at(&sound, 3.5), 0.0);
}

#[test]
fn speakers_that_open_late_start_where_the_animation_is() {
    let samples = counting(10.0);
    let start = Instant::now();
    let mut mixer = Mixer::default();
    mixer.set_voices(vec![whole(&samples, 0.0)]);
    for wait in [0, 50, 100] {
        mixer.follow(playing(1.0 + wait as f64 / 1000.0, (0.0, 10.0), false), start + Duration::from_millis(wait));
    }
    let out = heard(&mut mixer, 100, start + Duration::from_millis(110));
    assert!(close(out[50], 1150.0), "{}", out[50]);
}

#[test]
fn a_waveform_shows_each_moment() {
    // A second of quiet with one hit in the middle.
    let mut frames = vec![[100, -100]; 48000];
    frames[24000] = [-16384, 200];
    let samples = Samples::new(48000, frames);
    assert_eq!(samples.duration(), 1.0);
    for width in [0.001, 0.1] {
        let hit = samples.peak(0.5 - width * 0.5, 0.5 + width * 0.5);
        assert!((hit - 0.5).abs() < 1e-3, "{hit}");
        assert!(samples.peak(0.2, 0.2 + width) < 0.01);
    }
    assert_eq!(samples.peak(1.5, 2.0), 0.0, "nothing past the end");
    assert_eq!(samples.loudest(), 0.5);
}

#[test]
fn files_that_moved_with_the_project_are_found_again() {
    let here = wav("moved.wav", 8000, 1, &[1, 2, 3]);
    let folder = here.parent().unwrap();
    let mut scene = kaye::scene::Scene::default();
    scene.sounds.push(Sound::new(1, "Z:\\somewhere\\else\\moved.wav".into(), "moved".into(), 0.0));
    scene.sounds.push(Sound::new(2, "/Users/me/moved.wav".into(), "moved".into(), 0.0));
    scene.sounds.push(Sound::new(3, "Z:\\somewhere\\gone.wav".into(), "gone".into(), 0.0));
    kaye::project::find_moved_files(&mut scene, folder);
    assert_eq!(Path::new(&scene.sounds[0].path), here);
    assert_eq!(Path::new(&scene.sounds[1].path), here);
    assert_eq!(scene.sounds[2].path, "Z:\\somewhere\\gone.wav", "one that's nowhere keeps its old path");
}
