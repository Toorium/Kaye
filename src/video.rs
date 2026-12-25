//! Writing a rendered animation: an MP4 through Windows' own encoder, which works on the
//! graphics card where it can, or a PNG for each frame. No interface code.
//!
//! It all happens on another thread. Only a few frames wait at a time and each goes straight
//! to the file, so a long video takes no more memory than a short one.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, TrySendError, sync_channel};
use std::thread::JoinHandle;

use image::RgbaImage;

use crate::sound::mixer::{self, Voice};

/// Whether this system makes videos, and not only pictures.
pub const MAKES_VIDEOS: bool = cfg!(windows);
/// How many frames wait for the encoder. Four at 4K are 130 MB.
const WAITING: usize = 4;
/// Samples a second in a video's sound.
const SOUND_RATE: u32 = 48_000;
const STOPPED: &str = "Stopped.";

pub struct Job {
    /// The MP4, or the folder to make for the pictures.
    pub path: PathBuf,
    /// A PNG for each frame, in place of a video.
    pub pictures: bool,
    /// Both even, as video needs.
    pub size: [u32; 2],
    pub fps: u32,
    /// Where in the timeline's sounds the first frame is, in seconds.
    pub start: f64,
    pub voices: Vec<Voice>,
}

/// Takes frames in order until it's told that was all.
pub struct Writer {
    frames: Option<SyncSender<RgbaImage>>,
    done: Receiver<Result<(), String>>,
    stop: Arc<AtomicBool>,
    written: Arc<AtomicU32>,
    thread: Option<JoinHandle<()>>,
}

impl Writer {
    pub fn start(job: Job) -> Writer {
        let (frames, taken) = sync_channel(WAITING);
        let (answer, done) = sync_channel(1);
        let (stop, written) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU32::new(0)));
        let (stopping, counted) = (stop.clone(), written.clone());
        let thread = std::thread::spawn(move || {
            let mut next = || match taken.recv() {
                _ if stopping.load(Ordering::Relaxed) => Err(STOPPED.to_string()),
                Ok(frame) => Ok(Some(frame)),
                Err(_) => Ok(None),
            };
            let mut wrote = || {
                counted.fetch_add(1, Ordering::Relaxed);
            };
            let result = if job.pictures { pictures(&job, &mut next, &mut wrote) } else { video(&job, &mut next, &mut wrote) };
            let _ = answer.send(result);
        });
        Writer { frames: Some(frames), done, stop, written, thread: Some(thread) }
    }

    /// Hands over the next frame, or gives it back when there's no room yet.
    pub fn offer(&self, frame: RgbaImage) -> Option<RgbaImage> {
        match self.frames.as_ref()?.try_send(frame) {
            Err(TrySendError::Full(frame)) => Some(frame),
            // A writer that's given up says why in `finished`.
            Ok(()) | Err(TrySendError::Disconnected(_)) => None,
        }
    }

    /// Says there are no more frames.
    pub fn end(&mut self) {
        self.frames = None;
    }

    pub fn written(&self) -> u32 {
        self.written.load(Ordering::Relaxed)
    }

    /// How it went, once it's over.
    pub fn finished(&self) -> Option<Result<(), String>> {
        match self.done.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("The video couldn't be written.".to_string())),
        }
    }
}

/// Letting go of one that isn't done cancels it, and takes away what it had written.
impl Drop for Writer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.frames = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

type Next<'a> = &'a mut dyn FnMut() -> Result<Option<RgbaImage>, String>;

fn pictures(job: &Job, next: Next, wrote: &mut dyn FnMut()) -> Result<(), String> {
    std::fs::create_dir(&job.path).map_err(|e| format!("The folder couldn't be made: {e}"))?;
    let mut made = Vec::new();
    let result = (|| {
        while let Some(frame) = next()? {
            let path = job.path.join(format!("{:04}.png", made.len() + 1));
            made.push(path.clone());
            save_png(&path, &frame).map_err(|e| format!("A picture couldn't be written: {e}"))?;
            wrote();
        }
        Ok(())
    })();
    if result.is_err() {
        // Only what was made here goes. The folder stays if anything else got into it.
        made.iter().for_each(|path| drop(std::fs::remove_file(path)));
        let _ = std::fs::remove_dir(&job.path);
    }
    result
}

fn save_png(path: &Path, frame: &RgbaImage) -> image::ImageResult<()> {
    use image::ImageEncoder;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let encoder = PngEncoder::new_with_quality(file, CompressionType::Fast, FilterType::Adaptive);
    encoder.write_image(frame.as_raw(), frame.width(), frame.height(), image::ExtendedColorType::Rgba8)
}

/// The renderer's colors have their alpha in them already, and a PNG's don't.
pub fn straighten(frame: &mut RgbaImage) {
    for pixel in frame.pixels_mut() {
        let alpha = pixel[3];
        if alpha == 0 {
            *pixel = image::Rgba([0; 4]);
        } else if alpha < 255 {
            for c in &mut pixel.0[..3] {
                let light = crate::render::srgb_to_linear(f32::from(*c) / 255.0) * 255.0 / f32::from(alpha);
                *c = (linear_to_srgb(light.min(1.0)) * 255.0).round() as u8;
            }
        }
    }
}

fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

/// Enough bits a second for flat colors and hard edges to stay clean.
fn bitrate(size: [u32; 2], fps: u32) -> u32 {
    (f64::from(size[0]) * f64::from(size[1]) * f64::from(fps) * 0.16).clamp(3e6, 120e6) as u32
}

/// The frame as video keeps it: how bright each pixel is, then a color for each four, in the
/// limits and mix HD video uses (BT.709).
fn nv12(frame: &RgbaImage, out: &mut [u8]) {
    let (width, height) = (frame.width() as usize, frame.height() as usize);
    let (bright, colors) = out.split_at_mut(width * height);
    let pixels = frame.as_raw();
    for (row, line) in bright.chunks_exact_mut(width).enumerate() {
        for (y, p) in line.iter_mut().zip(pixels[row * width * 4..].chunks_exact(4)) {
            let (r, g, b) = (i32::from(p[0]), i32::from(p[1]), i32::from(p[2]));
            *y = ((11966 * r + 40254 * g + 4064 * b + 32768) / 65536 + 16) as u8;
        }
    }
    for (row, line) in colors.chunks_exact_mut(width).enumerate() {
        let (top, under) = (&pixels[row * 2 * width * 4..], &pixels[(row * 2 + 1) * width * 4..]);
        for (i, uv) in line.chunks_exact_mut(2).enumerate() {
            let sum = |c: usize| i32::from(top[i * 8 + c]) + i32::from(top[i * 8 + 4 + c]) + i32::from(under[i * 8 + c]) + i32::from(under[i * 8 + 4 + c]);
            let (r, g, b) = (sum(0), sum(1), sum(2));
            uv[0] = (((-6596 * r - 22189 * g + 28784 * b + 131_072) >> 18) + 128).clamp(0, 255) as u8;
            uv[1] = (((28784 * r - 26145 * g - 2639 * b + 131_072) >> 18) + 128).clamp(0, 255) as u8;
        }
    }
}

#[cfg(not(windows))]
fn video(_job: &Job, _next: Next, _wrote: &mut dyn FnMut()) -> Result<(), String> {
    Err("Kaye only makes videos on Windows. Render pictures here.".to_string())
}

#[cfg(windows)]
fn video(job: &Job, next: Next, wrote: &mut dyn FnMut()) -> Result<(), String> {
    // The file that's there is only replaced by one that's whole.
    let unfinished = job.path.with_extension(format!("{}.part.mp4", std::process::id()));
    let result = crate::media::with_media_foundation(|| unsafe { encoder::write(job, &unfinished, next, wrote) })
        .and_then(|()| std::fs::rename(&unfinished, &job.path).map_err(|e| format!("The video couldn't be saved: {e}")));
    if result.is_err() {
        let _ = std::fs::remove_file(&unfinished);
    }
    result
}

#[cfg(windows)]
mod encoder {
    use super::*;
    use windows::Win32::Media::MediaFoundation::*;
    use windows::core::{GUID, HSTRING, Result as Told};

    /// A second as Media Foundation counts it.
    const SECOND: u64 = 10_000_000;

    struct Open {
        writer: IMFSinkWriter,
        video: u32,
        sound: Option<u32>,
    }

    const fn pair(high: u32, low: u32) -> u64 {
        (high as u64) << 32 | low as u64
    }

    unsafe fn picture_type(job: &Job, format: &GUID) -> Told<IMFMediaType> {
        unsafe {
            let kind = MFCreateMediaType()?;
            kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            kind.SetGUID(&MF_MT_SUBTYPE, format)?;
            kind.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            kind.SetUINT64(&MF_MT_FRAME_SIZE, pair(job.size[0], job.size[1]))?;
            kind.SetUINT64(&MF_MT_FRAME_RATE, pair(job.fps, 1))?;
            kind.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
            kind.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
            kind.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
            kind.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
            kind.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
            Ok(kind)
        }
    }

    unsafe fn sound_type(format: &GUID, bytes_a_second: u32) -> Told<IMFMediaType> {
        unsafe {
            let kind = MFCreateMediaType()?;
            kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            kind.SetGUID(&MF_MT_SUBTYPE, format)?;
            kind.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            kind.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, SOUND_RATE)?;
            kind.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
            kind.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes_a_second)?;
            Ok(kind)
        }
    }

    unsafe fn open(job: &Job, path: &Path, on_card: bool) -> Told<Open> {
        unsafe {
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 2)?;
            if let Some(attributes) = &attributes {
                attributes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, u32::from(on_card))?;
                attributes.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
            }
            let writer = MFCreateSinkWriterFromURL(&HSTRING::from(path.as_os_str()), None, attributes.as_ref())?;
            let out = picture_type(job, &MFVideoFormat_H264)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, bitrate(job.size, job.fps))?;
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            let video = writer.AddStream(&out)?;
            let given = picture_type(job, &MFVideoFormat_NV12)?;
            given.SetUINT32(&MF_MT_DEFAULT_STRIDE, job.size[0])?;
            writer.SetInputMediaType(video, &given, None)?;
            let sound = if job.voices.is_empty() {
                None
            } else {
                let sound = writer.AddStream(&sound_type(&MFAudioFormat_AAC, 24_000)?)?;
                let given = sound_type(&MFAudioFormat_PCM, SOUND_RATE * 4)?;
                given.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
                writer.SetInputMediaType(sound, &given, None)?;
                Some(sound)
            };
            writer.BeginWriting()?;
            Ok(Open { writer, video, sound })
        }
    }

    /// One piece of a stream, `fill` writing its bytes.
    unsafe fn give(writer: &IMFSinkWriter, stream: u32, time: u64, length: u64, bytes: usize, fill: impl FnOnce(&mut [u8])) -> Told<()> {
        unsafe {
            let buffer = MFCreateMemoryBuffer(bytes as u32)?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None)?;
            fill(std::slice::from_raw_parts_mut(data, bytes));
            buffer.Unlock()?;
            buffer.SetCurrentLength(bytes as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(time as i64)?;
            sample.SetSampleDuration(length as i64)?;
            writer.WriteSample(stream, &sample)
        }
    }

    pub unsafe fn write(job: &Job, path: &Path, next: Next, wrote: &mut dyn FnMut()) -> Result<(), String> {
        unsafe {
            // A card's encoder can turn down a size that Windows' own takes.
            let open = open(job, path, true).or_else(|_| open(job, path, false)).map_err(|e| format!("Windows couldn't start a video this size: {}", e.message()))?;
            let failed = |e: windows::core::Error| format!("The video couldn't be written: {}", e.message());
            let fps = u64::from(job.fps);
            let [width, height] = job.size.map(|s| s as usize);
            let mut index = 0u64;
            while let Some(frame) = next()? {
                if frame.dimensions() != (job.size[0], job.size[1]) {
                    return Err("A frame came out the wrong size.".to_string());
                }
                let (time, after) = (index * SECOND / fps, (index + 1) * SECOND / fps);
                if let Some(sound) = open.sound {
                    let sample = |frame: u64| frame * u64::from(SOUND_RATE) / fps;
                    let (from, to) = (sample(index), sample(index + 1));
                    let at = |sample: u64| sample * SECOND / u64::from(SOUND_RATE);
                    give(&open.writer, sound, at(from), at(to) - at(from), (to - from) as usize * 4, |out| {
                        for (bytes, sample) in out.chunks_exact_mut(4).zip(from..) {
                            let [left, right] = mixer::mixed(&job.voices, job.start + sample as f64 / f64::from(SOUND_RATE)).map(|v| (v * 32767.0) as i16);
                            bytes[..2].copy_from_slice(&left.to_le_bytes());
                            bytes[2..].copy_from_slice(&right.to_le_bytes());
                        }
                    })
                    .map_err(failed)?;
                }
                give(&open.writer, open.video, time, after - time, width * height * 3 / 2, |out| nv12(&frame, out)).map_err(failed)?;
                index += 1;
                wrote();
            }
            if index == 0 {
                return Err("There were no frames to write.".to_string());
            }
            open.writer.Finalize().map_err(failed)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_go_into_the_limits_video_uses() {
        let of = |rgb: [u8; 3]| {
            let mut out = [0; 6];
            nv12(&RgbaImage::from_pixel(2, 2, image::Rgba([rgb[0], rgb[1], rgb[2], 255])), &mut out);
            [out[0], out[4], out[5]]
        };
        assert_eq!(of([0, 0, 0]), [16, 128, 128]);
        assert_eq!(of([255, 255, 255]), [235, 128, 128]);
        // Pure red, green and blue as BT.709 has them.
        for (got, wanted) in [(of([255, 0, 0]), [63, 102, 240]), (of([0, 255, 0]), [173, 42, 26]), (of([0, 0, 255]), [32, 240, 118])] {
            assert!(got.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 1), "{got:?} {wanted:?}");
        }
    }

    #[test]
    fn a_see_through_pixel_gets_its_own_color_back() {
        // Half of white, as the renderer keeps it: half the light, encoded.
        let half = (linear_to_srgb(128.0 / 255.0) * 255.0).round() as u8;
        let mut frame = RgbaImage::from_pixel(1, 1, image::Rgba([half, half, half, 128]));
        straighten(&mut frame);
        assert!(frame.as_raw()[..3].iter().all(|c| *c >= 254) && frame.as_raw()[3] == 128);
    }
}
