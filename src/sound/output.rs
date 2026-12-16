//! Sends the mix to the speakers. The speakers are opened on a thread of their own, since that
//! can take a while, and again whenever Windows moves to others, such as headphones being
//! plugged in. They're let go of when nothing has played for a moment.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, Stream, StreamConfig};

use super::mixer::Mixer;

/// How often the thread looks at whether the sound has ended or the speakers have changed.
const CHECK: Duration = Duration::from_millis(200);
/// How long the speakers stay on after the last sound, so stepping through frames is smooth.
const REST: Duration = Duration::from_secs(3);

pub struct Output {
    mixer: Arc<Mutex<Mixer>>,
    /// Dropping it ends the thread.
    wake: Sender<()>,
    playing: Arc<AtomicBool>,
}

impl Output {
    /// Opens the speakers, ready for the first sound.
    pub fn open() -> Self {
        let mixer = Arc::new(Mutex::new(Mixer::default()));
        let playing = Arc::new(AtomicBool::new(false));
        let (wake, woken) = channel();
        let (mix, on) = (mixer.clone(), playing.clone());
        std::thread::spawn(move || run(mix, on, woken));
        Self { mixer, wake, playing }
    }

    /// Changes what's playing.
    pub fn mix<T>(&self, change: impl FnOnce(&mut Mixer) -> T) -> T {
        let mut mixer = lock(&self.mixer);
        let result = change(&mut mixer);
        if !mixer.is_quiet() && !self.playing.swap(true, Ordering::SeqCst) {
            let _ = self.wake.send(());
        }
        result
    }
}

fn lock(mixer: &Mutex<Mixer>) -> MutexGuard<'_, Mixer> {
    mixer.lock().unwrap_or_else(PoisonError::into_inner)
}

fn run(mixer: Arc<Mutex<Mixer>>, playing: Arc<AtomicBool>, woken: Receiver<()>) {
    let gone = Arc::new(AtomicBool::new(false));
    let mut speakers = open(&mixer, &gone);
    while woken.recv().is_ok() {
        if let Some(stream) = &speakers {
            let _ = stream.play();
        }
        let mut last = Instant::now();
        loop {
            if speakers.is_none() || gone.load(Ordering::SeqCst) {
                // The old ones have to go first.
                drop(speakers.take());
                gone.store(false, Ordering::SeqCst);
                speakers = open(&mixer, &gone);
                if let Some(stream) = &speakers {
                    let _ = stream.play();
                }
            }
            if woken.recv_timeout(CHECK) == Err(RecvTimeoutError::Disconnected) {
                return;
            }
            let mix = lock(&mixer);
            if !mix.is_quiet() {
                last = Instant::now();
            } else if last.elapsed() > REST {
                // Under the lock, so a sound starting now wakes this up again.
                playing.store(false, Ordering::SeqCst);
                break;
            }
        }
        if let Some(stream) = &speakers {
            let _ = stream.pause();
        }
    }
}

/// The speakers Windows is using now, or `None` when there aren't any.
fn open(mixer: &Arc<Mutex<Mixer>>, gone: &Arc<AtomicBool>) -> Option<Stream> {
    let device = cpal::default_host().default_output_device()?;
    let kind = device.default_output_config().ok()?;
    let config: StreamConfig = kind.config();
    match kind.sample_format() {
        SampleFormat::F32 => stream::<f32>(&device, config, mixer, gone),
        SampleFormat::I16 => stream::<i16>(&device, config, mixer, gone),
        SampleFormat::I24 => stream::<cpal::I24>(&device, config, mixer, gone),
        SampleFormat::I32 => stream::<i32>(&device, config, mixer, gone),
        SampleFormat::U8 => stream::<u8>(&device, config, mixer, gone),
        _ => None,
    }
}

fn stream<T: SizedSample + FromSample<f32>>(device: &cpal::Device, config: StreamConfig, mixer: &Arc<Mutex<Mixer>>, gone: &Arc<AtomicBool>) -> Option<Stream> {
    let (mixer, gone) = (mixer.clone(), gone.clone());
    let (channels, rate) = (config.channels as usize, config.sample_rate);
    let mut mix = Vec::new();
    let fill = move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
        mix.resize(out.len(), 0.0);
        lock(&mixer).fill(&mut mix, channels, rate, Instant::now());
        for (out, sample) in out.iter_mut().zip(&mix) {
            *out = T::from_sample(*sample);
        }
    };
    // Told when they're unplugged or Windows moves to others. The rest sorts itself out.
    let failed = move |error: cpal::Error| {
        if matches!(error.kind(), cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated) {
            gone.store(true, Ordering::SeqCst);
        }
    };
    device.build_output_stream(config, fill, failed, None).ok()
}
