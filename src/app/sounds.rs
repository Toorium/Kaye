//! Sounds on the timeline: reading their files on other threads, and keeping what the
//! speakers play in step with the animation. Their rows are in `timeline/strips.rs`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Instant;

use super::{BottomTab, KayeApp, ToastKind};
use crate::reference::Reference;
use crate::sound::mixer::Play;
use crate::sound::output::Output;
use crate::sound::{self, Samples, Sound, next_id};
use crate::strip::Strip;

/// The least of a sound that scrubbing to a frame plays, in seconds. A frame alone can be
/// too short to make out.
const SCRUB: f64 = 0.05;

#[derive(Default)]
pub struct Sounds {
    files: HashMap<u64, File>,
    /// Opened along with the first sound.
    output: Option<Output>,
    picked: Option<Receiver<Picked>>,
    /// The sounds the speakers were last given, with the frame rate and how many had been read.
    laid: (Vec<Sound>, f32, usize),
    /// The frame last time and whether it was playing. `None` when another project has opened,
    /// so going to its frame makes no sound.
    last: Option<(f32, bool)>,
}

impl Sounds {
    pub fn clear(&mut self) {
        *self = Self { picked: self.picked.take(), ..Self::default() };
    }

    /// The sound's samples once its file has been read.
    pub fn samples(&self, id: u64) -> Option<&Arc<Samples>> {
        match &self.files.get(&id)?.state {
            State::Ready(samples) => Some(samples),
            _ => None,
        }
    }

    /// What went wrong reading it.
    pub fn error(&self, id: u64) -> Option<&str> {
        match &self.files.get(&id)?.state {
            State::Failed(error) => Some(error),
            _ => None,
        }
    }

    /// Something can be heard while the animation plays.
    pub fn is_heard(&self) -> bool {
        self.output.is_some()
    }
}

/// Files picked in a dialog, on their way back from its thread.
enum Picked {
    New(Vec<PathBuf>),
    /// Another file for the sound with this id.
    Instead(u64, PathBuf),
}

struct File {
    path: String,
    state: State,
    /// Stops the reading thread when the sound goes.
    stop: Arc<AtomicBool>,
}

enum State {
    Reading(Receiver<Result<Samples, String>>),
    Ready(Arc<Samples>),
    Failed(String),
}

impl File {
    fn read(path: &str, ctx: &egui::Context) -> Self {
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (file, halt, repaint) = (PathBuf::from(path), stop.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(sound::read(&file, &halt));
            repaint.request_repaint();
        });
        Self { path: path.to_string(), state: State::Reading(rx), stop }
    }
}

impl Drop for File {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Timeline frames for each second of a sound, which always plays at its real speed.
pub fn rate(app: &KayeApp) -> f64 {
    app.animation.fps.max(1.0) as f64
}

/// Opens the file picker for new sounds.
pub fn pick_files(app: &mut KayeApp, ctx: &egui::Context) {
    pick(app, ctx, "Add a sound", |dialog| dialog.pick_files().map(Picked::New));
}

/// Opens the file picker for a file to put in place of a sound's.
pub fn pick_replacement(app: &mut KayeApp, ctx: &egui::Context, id: u64) {
    pick(app, ctx, "Replace the sound", move |dialog| dialog.pick_file().map(|path| Picked::Instead(id, path)));
}

fn pick(app: &mut KayeApp, ctx: &egui::Context, title: &'static str, ask: impl FnOnce(rfd::FileDialog) -> Option<Picked> + Send + 'static) {
    let (tx, rx) = channel();
    let repaint = ctx.clone();
    std::thread::spawn(move || {
        let dialog = rfd::FileDialog::new().set_title(title).add_filter("Sounds", &sound::extensions()).add_filter("All files", &["*"]);
        if let Some(picked) = ask(dialog) {
            let _ = tx.send(picked);
        }
        repaint.request_repaint();
    });
    app.sounds.picked = Some(rx);
}

fn name_of(path: &Path) -> String {
    path.file_stem().map_or_else(|| "Sound".to_string(), |s| s.to_string_lossy().into_owned())
}

/// Adds every file as a sound, as one undo step.
pub fn add_all(app: &mut KayeApp, paths: &[PathBuf]) {
    app.edit_clips("Add sound", |app| paths.iter().for_each(|path| add(app, path)));
}

/// Adds a sound starting at the playhead, where a footstep or a hit would go.
fn add(app: &mut KayeApp, path: &Path) {
    let sound = Sound::new(next_id(&app.scene.sounds), path.to_string_lossy().into_owned(), name_of(path), app.frame.round() as f64);
    push(app, sound);
}

/// Adds the sound of a reference video, lying where the video does.
pub fn add_from(app: &mut KayeApp, reference: &Reference) {
    let mut sound = Sound::new(next_id(&app.scene.sounds), reference.path.clone(), reference.name.clone(), 0.0);
    sound.strips = vec![reference.strip];
    push(app, sound);
}

fn push(app: &mut KayeApp, sound: Sound) {
    app.scene.sounds.push(sound);
    // Where its row is, above the bones.
    app.bottom_tab = BottomTab::Timeline;
    app.timeline.scroll = 0.0;
}

/// Puts another file in a sound's place, which starts everywhere the old one did.
fn replace(app: &mut KayeApp, id: u64, path: &Path) {
    let rate = rate(app);
    if let Some(sound) = app.scene.sounds.iter_mut().find(|s| s.id == id) {
        sound.path = path.to_string_lossy().into_owned();
        sound.name = name_of(path);
        for strip in &mut sound.strips {
            *strip = Strip::at(strip.span(rate).0);
        }
    }
}

/// Runs every frame: takes in picked files and ones that have been read, then plays.
pub fn update(app: &mut KayeApp, ctx: &egui::Context) {
    if let Some(rx) = &app.sounds.picked {
        match rx.try_recv() {
            Ok(picked) => {
                app.sounds.picked = None;
                match picked {
                    Picked::New(paths) => add_all(app, &paths),
                    Picked::Instead(id, path) => app.edit_clips("Replace sound", |app| replace(app, id, &path)),
                }
            }
            Err(TryRecvError::Disconnected) => app.sounds.picked = None,
            Err(TryRecvError::Empty) => {}
        }
    }
    read_files(app, ctx);
    play(app);
}

/// Gives every strip of a sound its real length.
fn measure(sound: &mut Sound, duration: f64, rate: f64) {
    for strip in &mut sound.strips {
        strip.measure(duration);
        strip.fill_length(0.0, rate);
    }
}

fn read_files(app: &mut KayeApp, ctx: &egui::Context) {
    let rate = rate(app);
    let mut errors = Vec::new();
    let sounds = &mut app.scene.sounds;
    app.sounds.files.retain(|id, file| sounds.iter().any(|s| s.id == *id && s.path == file.path));
    for sound in sounds {
        let file = app.sounds.files.entry(sound.id).or_insert_with(|| File::read(&sound.path, ctx));
        let State::Reading(rx) = &file.state else {
            // Undo can bring back a strip from before its file had been read.
            if let State::Ready(samples) = &file.state {
                measure(sound, samples.duration(), rate);
            }
            continue;
        };
        let read = match rx.try_recv() {
            Ok(read) => read,
            Err(TryRecvError::Empty) => continue,
            Err(TryRecvError::Disconnected) => Err("Kaye can't read this sound.".to_string()),
        };
        match read {
            Ok(samples) => {
                measure(sound, samples.duration(), rate);
                file.state = State::Ready(Arc::new(samples));
            }
            Err(error) => {
                errors.push(format!("{}: {error}", sound.name));
                file.state = State::Failed(error);
            }
        }
    }
    for error in errors {
        app.toast(ToastKind::Error, error);
    }
}

/// Tells the speakers what lies where and where the animation is.
fn play(app: &mut KayeApp) {
    let fps = rate(app);
    let last = app.sounds.last.replace((app.frame, app.playing));
    if app.scene.sounds.is_empty() {
        (app.sounds.output, app.sounds.laid) = Default::default();
        return;
    }
    let sounds = &mut app.sounds;
    let output = sounds.output.get_or_insert_with(Output::open);
    let ready = sounds.files.values().filter(|f| matches!(f.state, State::Ready(_))).count();
    if sounds.laid.0 != app.scene.sounds || (sounds.laid.1, sounds.laid.2) != (app.animation.fps, ready) {
        sounds.laid = (app.scene.sounds.clone(), app.animation.fps, ready);
        let voices = app.scene.sounds.iter().filter_map(|sound| match &sounds.files.get(&sound.id)?.state {
            State::Ready(samples) => Some(sound.voices(samples, fps)),
            _ => None,
        });
        let voices = voices.flatten().collect();
        output.mix(|mix| mix.set_voices(voices));
    }
    let (now, at) = (Instant::now(), app.frame as f64 / fps);
    let was_playing = last.is_some_and(|(_, playing)| playing);
    if app.playing {
        let (start, end) = app.animation.played_range();
        let play = Play {
            at,
            speed: app.play_speed as f64,
            range: (start as f64 / fps, end as f64 / fps),
            looped: app.animation.goes_round(),
        };
        output.mix(|mix| mix.follow(play, now));
    } else if was_playing {
        output.mix(|mix| mix.stop());
    } else if app.settings.animation.scrub_sound && last.is_some_and(|(frame, _)| frame != app.frame) {
        output.mix(|mix| mix.scrub(at, SCRUB.max(1.0 / fps), now));
    }
}

/// Every sound that's been read, as it lies on the timeline.
pub fn voices(app: &KayeApp) -> Vec<crate::sound::mixer::Voice> {
    let fps = app.animation.fps as f64;
    let ready = |sound: &crate::sound::Sound| match &app.sounds.files.get(&sound.id)?.state {
        State::Ready(samples) => Some(sound.voices(samples, fps).collect::<Vec<_>>()),
        _ => None,
    };
    app.scene.sounds.iter().filter_map(ready).flatten().collect()
}

/// Stops everything, for when the timeline isn't there to play.
pub fn silence(app: &mut KayeApp) {
    if let Some(output) = &app.sounds.output {
        output.mix(|mix| mix.stop());
    }
    app.sounds.last = None;
}
