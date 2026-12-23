//! Reads videos and their sound with AVFoundation, which comes with macOS.

use std::ffi::c_void;
use std::path::Path;
use std::ptr::NonNull;

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2_av_foundation::{AVAsset, AVAssetReader, AVAssetReaderStatus, AVAssetReaderTrackOutput, AVAssetTrack, AVMediaType, AVMediaTypeAudio, AVMediaTypeVideo};
use objc2_avf_audio::{AVFormatIDKey, AVLinearPCMBitDepthKey, AVLinearPCMIsBigEndianKey, AVLinearPCMIsFloatKey, AVLinearPCMIsNonInterleaved};
use objc2_core_audio_types::kAudioFormatLinearPCM;
use objc2_core_foundation::CGAffineTransform;
use objc2_core_media::{CMAudioFormatDescriptionGetStreamBasicDescription, CMSampleBuffer};
use objc2_core_video::{
    CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_32BGRA,
};
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};

use super::{Layout, Loaded, Read, VIDEO_SIDE, send_frames};

const NO_VIDEO: &str = "Your Mac can't play this video. MP4 and MOV files work best.";
const NO_SOUND: &str = "Your Mac can't play this sound.";

fn asset(path: &Path) -> Result<Retained<AVAsset>, String> {
    let url = NSURL::from_file_path(path).ok_or("The file is missing.")?;
    // SAFETY: a file's URL is all this needs.
    Ok(unsafe { AVAsset::assetWithURL(&url) })
}

/// The first picture or sound track, if the file has one.
fn first_track(asset: &AVAsset, kind: Option<&'static AVMediaType>) -> Option<Retained<AVAssetTrack>> {
    // This waits for the file to be looked through, which is fine off the main thread.
    #[allow(deprecated)]
    // SAFETY: the kind is one of AVFoundation's own.
    unsafe { asset.tracksWithMediaType(kind?) }.firstObject()
}

/// Starts reading one track, decoded the way `settings` says.
fn start(asset: &AVAsset, track: &AVAssetTrack, settings: &[(Option<&NSString>, u32)], problem: &str) -> Result<(Retained<AVAssetReader>, Retained<AVAssetReaderTrackOutput>), String> {
    let (keys, values): (Vec<&NSString>, Vec<Retained<AnyObject>>) = settings.iter().filter_map(|(key, value)| Some(((*key)?, NSNumber::new_u32(*value).into()))).unzip();
    let settings = NSDictionary::from_retained_objects(&keys, &values);
    // SAFETY: every setting is a number, as each of these keys takes.
    unsafe {
        let reader = AVAssetReader::assetReaderWithAsset_error(asset).map_err(|_| problem.to_string())?;
        let output = AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(track, Some(&settings));
        // The bytes are only looked at, so they don't need a copy of their own.
        output.setAlwaysCopiesSampleData(false);
        if !reader.canAddOutput(&output) {
            return Err(problem.to_string());
        }
        reader.addOutput(&output);
        if !reader.startReading() {
            return Err(problem.to_string());
        }
        Ok((reader, output))
    }
}

/// Why reading stopped, when it wasn't at the end.
fn ended(reader: &AVAssetReader, problem: &str) -> Result<(), String> {
    // SAFETY: both can be read at any time.
    if unsafe { reader.status() } == AVAssetReaderStatus::Failed {
        return Err(unsafe { reader.error() }.map_or_else(|| problem.to_string(), |e| e.localizedDescription().to_string()));
    }
    Ok(())
}

/// Phones film sideways and note how to turn it, as a rotation in degrees clockwise.
fn rotation(turn: CGAffineTransform) -> u32 {
    let turned = (turn.b.atan2(turn.a).to_degrees() / 90.0).round() as i32 * 90;
    turned.rem_euclid(360) as u32
}

pub fn read(path: &Path, out: &mut dyn FnMut(Loaded) -> bool) -> Result<(), String> {
    autoreleasepool(|_| {
        let asset = asset(path)?;
        // SAFETY: AVFoundation's own name for pictures.
        let track = first_track(&asset, unsafe { AVMediaTypeVideo }).ok_or(NO_VIDEO)?;
        // SAFETY: these read what the file says about itself.
        let (turn, fps, duration) = unsafe { (rotation(track.preferredTransform()), track.nominalFrameRate(), asset.duration().seconds()) };
        // SAFETY: a CFString is an NSString, and this one lives as long as the program.
        let format = unsafe { &*std::ptr::from_ref(kCVPixelBufferPixelFormatTypeKey).cast::<NSString>() };
        let (reader, output) = start(&asset, &track, &[(Some(format), kCVPixelFormatType_32BGRA)], NO_VIDEO)?;
        let started = Loaded::Started { duration: if duration.is_finite() { duration } else { 0.0 }, fps: if fps.is_finite() && fps > 0.0 { fps } else { 30.0 } };
        if !out(started) {
            return Ok(());
        }
        let mut first = None;
        send_frames(turn, out, &mut || {
            autoreleasepool(|_| {
                // SAFETY: the output was added to a reader that has started.
                let Some(sample) = (unsafe { output.copyNextSampleBuffer() }) else {
                    ended(&reader, NO_VIDEO)?;
                    return Ok(Read { frame: None, last: true });
                };
                // SAFETY: the sample is alive for both. One with no picture has nothing to show.
                let (time, picture) = unsafe { (sample.presentation_time_stamp().seconds(), picture(&sample)) };
                let frame = picture.map(|picture| (time - *first.get_or_insert(time), picture));
                Ok(Read { frame, last: false })
            })
        })
    })
}

/// A sample's picture, shrunk. The outer `None` is for a sample that isn't a picture, and the
/// inner one for a picture that couldn't be read.
fn picture(sample: &CMSampleBuffer) -> Option<Option<image::RgbImage>> {
    // SAFETY: the bytes are only read between the lock and the unlock, and they run for as many
    // rows as the picture is tall.
    unsafe {
        let buffer = sample.image_buffer()?;
        if CVPixelBufferLockBaseAddress(&buffer, CVPixelBufferLockFlags::ReadOnly) != 0 {
            return Some(None);
        }
        let (width, height, row) = (CVPixelBufferGetWidth(&buffer) as u32, CVPixelBufferGetHeight(&buffer) as u32, CVPixelBufferGetBytesPerRow(&buffer));
        let start = CVPixelBufferGetBaseAddress(&buffer).cast::<u8>();
        let layout = Layout { width, height, stride: row as i32, shown: (0, 0, width, height) };
        let picture = if start.is_null() { None } else { layout.picture(std::slice::from_raw_parts(start, row * height as usize), VIDEO_SIDE) };
        CVPixelBufferUnlockBaseAddress(&buffer, CVPixelBufferLockFlags::ReadOnly);
        Some(picture)
    }
}

pub fn read_sound(path: &Path, out: &mut dyn FnMut(u32, usize, &[i16]) -> bool) -> Result<(), String> {
    autoreleasepool(|_| {
        let asset = asset(path)?;
        // SAFETY: AVFoundation's own names, for sound and for 16-bit samples with the channels
        // taking turns.
        let (track, settings) = unsafe {
            let track = first_track(&asset, AVMediaTypeAudio).ok_or("There's no sound in this file.")?;
            let settings = [
                (AVFormatIDKey, kAudioFormatLinearPCM),
                (AVLinearPCMBitDepthKey, 16),
                (AVLinearPCMIsFloatKey, 0),
                (AVLinearPCMIsBigEndianKey, 0),
                (AVLinearPCMIsNonInterleaved, 0),
            ];
            (track, settings)
        };
        let (reader, output) = start(&asset, &track, &settings, NO_SOUND)?;
        let mut bytes: Vec<u8> = Vec::new();
        let mut samples: Vec<i16> = Vec::new();
        loop {
            let more = autoreleasepool(|_| {
                // SAFETY: the output was added to a reader that has started.
                let Some(sample) = (unsafe { output.copyNextSampleBuffer() }) else {
                    return ended(&reader, NO_SOUND).map(|()| false);
                };
                let Some((rate, channels)) = read_samples(&sample, &mut bytes) else {
                    return Ok(true);
                };
                samples.clear();
                samples.extend(bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
                Ok(out(rate, channels, &samples))
            })?;
            if !more {
                return Ok(());
            }
        }
    })
}

/// Copies a piece of sound's bytes out, and says how many samples a second and channels it has.
fn read_samples(sample: &CMSampleBuffer, bytes: &mut Vec<u8>) -> Option<(u32, usize)> {
    // SAFETY: the description belongs to the sample, and the copy is exactly as long as `bytes`.
    unsafe {
        let format = sample.format_description()?;
        let format = CMAudioFormatDescriptionGetStreamBasicDescription(&format).as_ref()?;
        let data = sample.data_buffer()?;
        bytes.clear();
        bytes.resize(data.data_length(), 0);
        if bytes.is_empty() || data.copy_data_bytes(0, bytes.len(), NonNull::new(bytes.as_mut_ptr().cast::<c_void>())?) != 0 {
            return None;
        }
        Some((format.mSampleRate as u32, format.mChannelsPerFrame as usize))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sideways_video_is_turned_upright() {
        let turn = |a: f64, b: f64, c: f64, d: f64| rotation(CGAffineTransform { a, b, c, d, tx: 0.0, ty: 0.0 });
        assert_eq!(turn(1.0, 0.0, 0.0, 1.0), 0);
        assert_eq!(turn(0.0, 1.0, -1.0, 0.0), 90);
        assert_eq!(turn(-1.0, 0.0, 0.0, -1.0), 180);
        assert_eq!(turn(0.0, -1.0, 1.0, 0.0), 270);
    }
}
