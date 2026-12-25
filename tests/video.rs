//! Rendered animations, written and read back.
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use image::{Rgba, RgbaImage};
use kaye::media::{self, Loaded};
use kaye::sound::{self, Samples, mixer::Voice};
use kaye::video::{Job, Writer};

fn temp(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("kaye-video-{}-{name}", std::process::id()))
}

fn job(path: &Path, size: [u32; 2]) -> Job {
    Job { path: path.to_path_buf(), pictures: false, size, fps: 30, start: 0.0, voices: Vec::new() }
}

/// Hands over `count` frames, waiting for room.
fn send(writer: &Writer, count: u32, frame: impl Fn(u32) -> RgbaImage) {
    for i in 0..count {
        let mut held = Some(frame(i));
        while let Some(frame) = held.take() {
            held = writer.offer(frame);
            if held.is_some() {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

fn wait(writer: &Writer) -> Result<(), String> {
    let began = Instant::now();
    loop {
        if let Some(result) = writer.finished() {
            return result;
        }
        assert!(began.elapsed() < Duration::from_secs(60), "the writer never finished");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn flat(size: [u32; 2], rgb: [u8; 3]) -> RgbaImage {
    RgbaImage::from_pixel(size[0], size[1], Rgba([rgb[0], rgb[1], rgb[2], 255]))
}

#[test]
fn a_video_has_every_frame_its_colors_and_its_sound() {
    let path = temp("whole.mp4");
    let size = [320, 240];
    let rate = 44_100;
    let tone: Vec<[i16; 2]> = (0..rate).map(|i| [((i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 16_000.0) as i16; 2]).collect();
    // It comes in half a second along, and the video starts a quarter of a second along.
    let voice = Voice { samples: Arc::new(Samples::new(rate, tone)), origin: 0.5, from: 0.0, to: 1.0, volume: 1.0 };
    let mut writer = Writer::start(Job { voices: vec![voice], start: 0.25, ..job(&path, size) });
    let colors = [[200, 40, 40], [40, 200, 40], [40, 40, 200], [128, 128, 128]];
    send(&writer, 60, |i| flat(size, colors[i as usize / 15]));
    writer.end();
    wait(&writer).unwrap();
    assert_eq!(writer.written(), 60);

    let (mut frames, mut length) = (Vec::new(), 0.0);
    media::read(&path, &mut |loaded| {
        match loaded {
            Loaded::Started { duration, .. } => length = duration,
            Loaded::Frame(frame) => {
                let rgba = frame.pixels.rgba().unwrap();
                let middle = ((frame.height / 2 * frame.width + frame.width / 2) * 4) as usize;
                frames.push((frame.time, [rgba[middle], rgba[middle + 1], rgba[middle + 2]]));
            }
            Loaded::Failed(why) => panic!("{why}"),
            _ => {}
        }
        true
    });
    assert!((length - 2.0).abs() < 0.1, "{length}");
    assert!(frames.len() >= 45, "{} frames", frames.len());
    for (time, color) in frames {
        // Not right on a change, where the reader may be a frame off.
        if ((time * 2.0).fract() - 0.5).abs() < 0.4 {
            let wanted = colors[(time * 2.0) as usize];
            assert!(color.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 8), "{color:?} at {time}, not {wanted:?}");
        }
    }
    let heard = sound::read(&path, &AtomicBool::new(false)).unwrap();
    assert!(heard.peak(0.0, 0.2) < 0.02, "it's quiet before the sound comes in");
    assert!((heard.peak(0.4, 1.1) - 0.49).abs() < 0.06, "{}", heard.peak(0.4, 1.1));
    assert!(heard.peak(1.35, 1.9) < 0.02, "and after it's over");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn every_size_on_offer_can_be_written() {
    for size in [[1280, 720], [1920, 1080], [1080, 1920], [3840, 2160], [2160, 3840], [4096, 1756], [2160, 2160]] {
        let path = temp(&format!("{}x{}.mp4", size[0], size[1]));
        let mut writer = Writer::start(Job { fps: 60, ..job(&path, size) });
        send(&writer, 6, |i| flat(size, [i as u8 * 40; 3]));
        writer.end();
        let result = wait(&writer);
        let _ = std::fs::remove_file(&path);
        assert!(result.is_ok(), "{size:?}: {result:?}");
    }
}

#[test]
fn pictures_keep_what_is_see_through() {
    let path = temp("pictures");
    let mut writer = Writer::start(Job { pictures: true, ..job(&path, [8, 6]) });
    send(&writer, 3, |i| RgbaImage::from_pixel(8, 6, Rgba([10, 20, i as u8, 128 * (i > 0) as u8])));
    writer.end();
    wait(&writer).unwrap();
    let names: Vec<_> = std::fs::read_dir(&path).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
    assert_eq!(names, ["0001.png", "0002.png", "0003.png"]);
    assert_eq!(image::open(path.join("0003.png")).unwrap().to_rgba8().get_pixel(3, 3).0, [10, 20, 2, 128]);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn canceling_leaves_nothing_and_spares_what_was_there() {
    let path = temp("canceled.mp4");
    std::fs::write(&path, "an older video").unwrap();
    let writer = Writer::start(job(&path, [320, 240]));
    send(&writer, 5, |_| flat([320, 240], [90; 3]));
    drop(writer);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "an older video");
    std::fs::remove_file(&path).unwrap();

    let folder = temp("canceled");
    let writer = Writer::start(Job { pictures: true, ..job(&folder, [8, 8]) });
    send(&writer, 3, |_| flat([8, 8], [90; 3]));
    drop(writer);
    assert!(!folder.exists());
    let own = std::process::id().to_string();
    let left: Vec<_> = std::fs::read_dir(std::env::temp_dir()).unwrap().flatten().map(|f| f.file_name().into_string().unwrap_or_default()).filter(|n| n.contains(&own) && n.contains("canceled")).collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn a_folder_that_is_there_already_is_left_alone() {
    let folder = temp("taken");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("0001.png"), "mine").unwrap();
    let writer = Writer::start(Job { pictures: true, ..job(&folder, [8, 8]) });
    assert!(wait(&writer).is_err());
    assert_eq!(std::fs::read_to_string(folder.join("0001.png")).unwrap(), "mine");
    std::fs::remove_dir_all(folder).unwrap();
}
