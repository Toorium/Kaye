//! Render Animation: a small window for what to make, then a card in the corner while it's
//! made. Each frame is drawn by the 3D view's own renderer, a few between Kaye's own frames, so
//! it costs about what playing the animation does. It works on a copy of the scene, so work can
//! go on meanwhile. `crate::video` writes the file on another thread.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use eframe::egui_wgpu;
use egui::{Align, Align2, Area, DragValue, Frame, Id, Key, Layout, Modal, Order, ProgressBar, RichText, Ui, vec2};
use image::RgbaImage;

use super::{FrameShape, KayeApp, chrome, publish_popup::row, sounds, theme, viewport};
use crate::animation::{Animation, FrameNumber};
use crate::camera::{OrbitCamera, ThroughView};
use crate::render::{Reading, ViewportRenderer};
use crate::scene::{BoneId, Scene};
use crate::settings::{LightingSettings, ViewportSettings};
use crate::video::{self, Writer};

const WIDTH: f32 = 340.0;
/// How long each of Kaye's own frames goes on drawing the video's, which keeps it usable.
const TURN: Duration = Duration::from_millis(24);
/// How many frames are on their way back from the graphics card at once.
const IN_FLIGHT: usize = 3;
/// The short side of each size.
const SIZES: [(u32, &str); 4] = [(720, "720p"), (1080, "1080p"), (1440, "1440p"), (2160, "4K")];
/// The widest or tallest a video can be. H.264 encoders stop there.
const LONGEST_SIDE: f32 = 4096.0;
const RATES: [u32; 3] = [24, 30, 60];

/// What to make.
#[derive(Clone, Debug, PartialEq)]
pub struct Wanted {
    /// The camera to look through, or the view as it is.
    pub camera: Option<BoneId>,
    pub pictures: bool,
    pub side: u32,
    pub shape: FrameShape,
    pub fps: u32,
    pub start: FrameNumber,
    pub end: FrameNumber,
    pub grid: bool,
    pub sound: bool,
    pub see_through: bool,
}

impl Wanted {
    /// Even both ways, as video needs.
    pub fn size(&self) -> [u32; 2] {
        let ratio = self.shape.ratio();
        let side = self.side as f32;
        let (width, height) = if ratio >= 1.0 { (side * ratio, side) } else { (side, side / ratio) };
        let fit = if self.pictures { 1.0 } else { (LONGEST_SIDE / width.max(height)).min(1.0) };
        [width, height].map(|v| (v * fit / 2.0).round() as u32 * 2)
    }

    /// Whether it's all of a loop.
    fn goes_round(&self, animation: &crate::animation::Animation) -> bool {
        animation.looping && (self.start, self.end) == (animation.start, animation.end)
    }

    /// How many pictures that makes. A loop's last frame is its first again, so it's left off.
    pub fn count(&self, timeline_fps: f32, looping: bool) -> u32 {
        let length = (self.end - self.start).max(0) as f64 / f64::from(timeline_fps.max(0.1));
        let whole = (length * f64::from(self.fps)).round() as u32;
        if looping { whole.max(1) } else { whole + 1 }
    }
}

#[derive(Default)]
pub struct RenderPopup {
    form: Option<Wanted>,
    /// What was picked last, for the next time.
    last: Option<Wanted>,
    job: Option<Job>,
    done: Option<Done>,
    renderer: Option<ViewportRenderer>,
}

struct Done {
    path: PathBuf,
    result: Result<(), String>,
    until: Instant,
}

/// The work as it was when Render was clicked.
struct Copy {
    scene: Scene,
    animation: Animation,
}

struct Job {
    wanted: Wanted,
    path: PathBuf,
    view: OrbitCamera,
    viewport: ViewportSettings,
    lighting: LightingSettings,
    floor_y: f32,
    lapped: bool,
    /// Physics has to be worked out from the start, which can take a moment.
    preparing: Option<Receiver<Copy>>,
    copy: Option<Copy>,
    count: u32,
    drawn: u32,
    /// On their way back from the graphics card, oldest first.
    reading: VecDeque<Reading>,
    /// One the writer had no room for yet.
    held: Option<RgbaImage>,
    writer: Writer,
    ended: bool,
    began: Instant,
}

impl RenderPopup {
    pub fn is_open(&self) -> bool {
        self.form.is_some()
    }

    pub fn is_rendering(&self) -> bool {
        self.job.is_some()
    }

    /// The scene is another one now, so nothing picked before means anything.
    pub fn leave_project(&mut self) {
        self.form = None;
        self.last = None;
    }
}

impl KayeApp {
    /// What Render Animation starts out with: the last choices, or the camera and the whole
    /// animation.
    pub fn render_choices(&self) -> Wanted {
        let is_there = |b: &BoneId| self.scene.cameras().any(|c| c == *b);
        let (start, end) = self.animation.played_range();
        let last = self.rendering.last.clone().unwrap_or(Wanted {
            camera: None,
            pictures: !video::MAKES_VIDEOS,
            side: 1080,
            shape: self.camera_view.shape,
            fps: 60,
            start,
            end,
            grid: false,
            sound: true,
            see_through: false,
        });
        Wanted { camera: self.active_camera().filter(is_there), start, end, ..last }
    }

    pub fn open_render(&mut self, wanted: Wanted) {
        self.pause();
        self.rendering.form = Some(wanted);
    }

    /// Starts one for an AI app, and says how many frames it has.
    pub fn render_for_ai(&mut self, asked: crate::mcp::tools::Render) -> u32 {
        let own = self.render_choices();
        let wanted = Wanted {
            camera: asked.camera.or(own.camera),
            pictures: false,
            side: asked.side.unwrap_or(own.side),
            shape: asked.shape.and_then(|s| FrameShape::ALL.into_iter().find(|f| f.label() == s)).unwrap_or(own.shape),
            fps: asked.fps.unwrap_or(own.fps),
            start: asked.start.unwrap_or(own.start),
            end: asked.end.unwrap_or(own.end),
            grid: asked.grid.unwrap_or(false),
            ..own
        };
        self.start_render(wanted, asked.path);
        self.rendering.job.as_ref().map_or(0, |j| j.count)
    }

    fn start_render(&mut self, wanted: Wanted, path: PathBuf) {
        self.commit_open_edits();
        let voices = if wanted.sound && !wanted.pictures { sounds::voices(self) } else { Vec::new() };
        let fps = self.animation.fps;
        let writer = Writer::start(video::Job { path: path.clone(), pictures: wanted.pictures, size: wanted.size(), fps: wanted.fps, start: f64::from(wanted.start) / f64::from(fps), voices });
        let (tx, rx) = channel();
        let (mut scene, animation) = (self.scene.clone(), self.animation.clone());
        std::thread::spawn(move || {
            scene.dynamics.set_baked(crate::dynamics::bake(&scene, &animation));
            scene.dynamics.set_effects(crate::effects::record(&scene, &animation));
            let _ = tx.send(Copy { scene, animation });
        });
        let mut view = self.camera.clone();
        view.smooth_views = false;
        self.rendering.done = None;
        self.rendering.job = Some(Job {
            count: wanted.count(fps, wanted.goes_round(&self.animation)),
            view,
            viewport: crate::settings::ViewportSettings { show_grid: wanted.grid, ..self.settings.viewport.clone() },
            lighting: self.settings.lighting.clone(),
            floor_y: self.view.show_grid_floor_y,
            lapped: false,
            preparing: Some(rx),
            copy: None,
            drawn: 0,
            reading: VecDeque::new(),
            held: None,
            writer,
            ended: false,
            began: Instant::now(),
            wanted: wanted.clone(),
            path,
        });
        self.rendering.last = Some(wanted);
    }

    fn finish_render(&mut self, result: Result<(), String>) {
        if let Some(job) = self.rendering.job.take() {
            self.rendering.done = Some(Done { path: job.path.clone(), result, until: Instant::now() + Duration::from_secs(12) });
        }
        // It holds pictures as big as the video, which is a lot to keep for the next time.
        self.rendering.renderer = None;
    }
}

/// Swaps the job's copy of everything that's drawn with Kaye's own, and back again.
fn swap(app: &mut KayeApp, job: &mut Job) {
    // A video starts with nothing left over, as the animation does in a game.
    std::mem::swap(&mut app.lapped, &mut job.lapped);
    if let Some(copy) = &mut job.copy {
        std::mem::swap(&mut app.scene, &mut copy.scene);
    }
    std::mem::swap(&mut app.settings.viewport, &mut job.viewport);
    std::mem::swap(&mut app.settings.lighting, &mut job.lighting);
    std::mem::swap(&mut app.view.show_grid_floor_y, &mut job.floor_y);
}

/// Draws the next frame and sets it on its way back.
fn draw(app: &mut KayeApp, rs: &egui_wgpu::RenderState, job: &mut Job) -> Result<(), String> {
    let wanted = job.wanted.clone();
    if let Some(copy) = &mut job.copy {
        let at = wanted.start as f32 + job.drawn as f32 * copy.animation.fps / wanted.fps as f32;
        copy.animation.apply(&mut copy.scene, at.min(wanted.end.max(wanted.start) as f32));
    }
    swap(app, job);
    let mut view = job.view.clone();
    let mut look = Default::default();
    if let Some(lens) = wanted.camera {
        view.through = Some(ThroughView { frame: app.scene.bones[lens].frame, fov: crate::movers::fov(&app.scene, lens).to_radians() });
        look = crate::camera_effects::look(&app.scene, lens);
    }
    let mut input = viewport::video_frame(app, &view, look, wanted.size());
    swap(app, job);
    if !wanted.grid {
        input.style.grid_opacity = 0.0;
    }
    if wanted.see_through && wanted.pictures {
        input.style.background_alpha = 0.0;
    }
    let shadows = app.settings.system.shadow_resolution;
    let renderer = app.rendering.renderer.get_or_insert_with(|| {
        let mut renderer = ViewportRenderer::new(&rs.device, true, shadows);
        renderer.off_screen = true;
        renderer
    });
    renderer.configure(&rs.device, true, shadows);
    renderer.render(rs, &input);
    *app.spare_parts.borrow_mut() = input.parts;
    job.reading.push_back(renderer.start_reading(rs).ok_or("The picture couldn't be read back from the graphics card.")?);
    job.drawn += 1;
    Ok(())
}

/// Carries on with what's being made, for a little while.
pub fn update(app: &mut KayeApp, ctx: &egui::Context, render_state: Option<&egui_wgpu::RenderState>) {
    let Some(mut job) = app.rendering.job.take() else {
        return;
    };
    let result = render_state.ok_or_else(|| "Kaye's 3D view isn't ready yet.".to_string()).and_then(|rs| turn(app, rs, &mut job));
    let result = match result {
        Err(message) => Some(Err(message)),
        Ok(()) => job.writer.finished(),
    };
    // With the writer busy there's nothing to do but wait a little.
    let waiting = job.held.is_some() || job.ended || job.preparing.is_some();
    app.rendering.job = Some(job);
    match result {
        Some(result) => app.finish_render(result),
        None if waiting => ctx.request_repaint_after(Duration::from_millis(8)),
        None => ctx.request_repaint(),
    }
}

fn turn(app: &mut KayeApp, rs: &egui_wgpu::RenderState, job: &mut Job) -> Result<(), String> {
    if let Some(preparing) = &job.preparing {
        match preparing.try_recv() {
            Ok(copy) => (job.copy, job.preparing, job.began) = (Some(copy), None, Instant::now()),
            Err(std::sync::mpsc::TryRecvError::Empty) => return Ok(()),
            Err(_) => return Err("The animation couldn't be got ready.".to_string()),
        }
    }
    let began = Instant::now();
    while !job.ended {
        if let Some(frame) = job.held.take() {
            job.held = job.writer.offer(frame);
            if job.held.is_some() {
                return Ok(());
            }
        }
        if job.drawn < job.count && job.reading.len() < IN_FLIGHT {
            draw(app, rs, job)?;
        } else if let Some(reading) = job.reading.pop_front() {
            let mut frame = reading.finish(rs).ok_or("The picture couldn't be read back from the graphics card.")?;
            if job.wanted.see_through && job.wanted.pictures {
                video::straighten(&mut frame);
            }
            job.held = Some(frame);
        } else {
            job.writer.end();
            job.ended = true;
        }
        if began.elapsed() > TURN {
            break;
        }
    }
    Ok(())
}

pub fn window(app: &mut KayeApp, ctx: &egui::Context) {
    card(app, ctx);
    let Some(mut wanted) = app.rendering.form.take() else {
        return;
    };
    let (mut render, mut close) = (false, false);
    Modal::new(Id::unique("render_animation")).frame(chrome::dialog_frame(ctx)).show(ctx, |ui| {
        ui.set_width(WIDTH);
        ui.spacing_mut().item_spacing.y = 6.0;
        chrome::dialog_title(ui, "Render Animation");
        ui.add_space(4.0);
        fields(app, ui, &mut wanted);
        ui.add_space(6.0);
        chrome::dialog_buttons(ui, |ui| {
            render = ui.add_enabled(!app.rendering.is_rendering(), chrome::main_button("Render")).clicked();
            close = ui.add(chrome::dialog_button("Cancel")).clicked();
        });
    });
    close |= ctx.input(|i| i.key_pressed(Key::Escape)) && !egui::Popup::is_any_open(ctx);
    if render {
        if let Some(path) = pick_path(&app.work_name(), wanted.pictures) {
            app.start_render(wanted, path);
            return;
        }
    }
    if !close {
        app.rendering.form = Some(wanted);
    }
}

fn fields(app: &KayeApp, ui: &mut Ui, wanted: &mut Wanted) {
    let choose = |ui: &mut Ui, id: &str, chosen: String, options: &mut dyn FnMut(&mut Ui)| {
        let width = ui.available_width();
        chrome::dropdown(id).selected_text(chosen).width(width).truncate().show_ui(ui, options);
    };
    let name = |camera: Option<BoneId>| camera.map_or_else(|| "Current View".to_string(), |c| app.scene.bones[c].name.clone());
    if wanted.camera.is_some_and(|c| !app.scene.cameras().any(|b| b == c)) {
        wanted.camera = None;
    }
    row(ui, "Camera", |ui| {
        choose(ui, "render_camera", name(wanted.camera), &mut |ui| {
            for camera in app.scene.cameras().map(Some).chain([None]) {
                ui.selectable_value(&mut wanted.camera, camera, name(camera));
            }
        });
    });
    let kind = |pictures: bool| if pictures { "PNG for Each Frame" } else { "MP4 Video" };
    row(ui, "Format", |ui| {
        choose(ui, "render_format", kind(wanted.pictures).to_string(), &mut |ui| {
            for pictures in [false, true] {
                if pictures || video::MAKES_VIDEOS {
                    ui.selectable_value(&mut wanted.pictures, pictures, kind(pictures));
                }
            }
        });
    });
    row(ui, "Size", |ui| {
        let size = |side: u32| SIZES.iter().find(|s| s.0 == side).map_or_else(|| side.to_string(), |s| s.1.to_string());
        choose(ui, "render_size", size(wanted.side), &mut |ui| {
            for (side, label) in SIZES {
                ui.selectable_value(&mut wanted.side, side, label);
            }
        });
    });
    row(ui, "Shape", |ui| {
        choose(ui, "render_shape", wanted.shape.label().to_string(), &mut |ui| {
            for shape in FrameShape::ALL {
                ui.selectable_value(&mut wanted.shape, shape, shape.label());
            }
        });
    });
    row(ui, "Frame Rate", |ui| {
        choose(ui, "render_rate", format!("{} fps", wanted.fps), &mut |ui| {
            for fps in RATES {
                ui.selectable_value(&mut wanted.fps, fps, format!("{fps} fps"));
            }
        });
    });
    row(ui, "Frames", |ui| {
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 18.0) * 0.5;
            ui.add_sized([width, ui.spacing().interact_size.y], DragValue::new(&mut wanted.start).speed(0.2));
            ui.label("to");
            ui.add_sized([width, ui.spacing().interact_size.y], DragValue::new(&mut wanted.end).speed(0.2));
        });
        wanted.end = wanted.end.max(wanted.start);
    });
    row(ui, "", |ui| {
        ui.checkbox(&mut wanted.grid, "Grid");
        if wanted.pictures {
            ui.checkbox(&mut wanted.see_through, "See-Through Background");
        } else {
            ui.add_enabled(!app.scene.sounds.is_empty(), egui::Checkbox::new(&mut wanted.sound, "Sounds"));
        }
    });
    let [width, height] = wanted.size();
    let count = wanted.count(app.animation.fps, wanted.goes_round(&app.animation));
    let summary = format!("{width} x {height}, {:.1} seconds, {count} frames", count as f32 / wanted.fps as f32);
    row(ui, "", |ui| {
        ui.label(RichText::new(summary).small().color(theme::text_dim()));
    });
}

/// How far along it is, or how it went, out of the way in the corner.
fn card(app: &mut KayeApp, ctx: &egui::Context) {
    if app.rendering.done.as_ref().is_some_and(|d| d.result.is_ok() && d.until < Instant::now()) {
        app.rendering.done = None;
    }
    if app.rendering.job.is_none() && app.rendering.done.is_none() {
        return;
    }
    let (mut cancel, mut close) = (false, false);
    Area::new(Id::unique("render_card")).order(Order::Foreground).anchor(Align2::LEFT_BOTTOM, vec2(14.0, -14.0)).show(ctx, |ui| {
        Frame::window(&ctx.global_style()).inner_margin(12.0).show(ui, |ui| {
            ui.set_width(280.0);
            ui.spacing_mut().item_spacing.y = 7.0;
            if let Some(job) = &app.rendering.job {
                let written = job.writer.written();
                let share = written as f32 / job.count.max(1) as f32;
                let text = if job.preparing.is_some() { "Getting ready...".to_string() } else { format!("Rendering frame {written} of {}", job.count) };
                ui.label(RichText::new(text).color(theme::ink()));
                ui.add(ProgressBar::new(share).desired_height(6.0).fill(theme::accent()).corner_radius(theme::RADIUS));
                ui.horizontal(|ui| {
                    if let Some(left) = left(written, job.count, job.began.elapsed()) {
                        ui.label(RichText::new(left).small().color(theme::text_dim()));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| cancel = ui.add(chrome::dialog_button("Cancel")).clicked());
                });
            } else if let Some(done) = &app.rendering.done {
                let name = done.path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                match &done.result {
                    Ok(()) => ui.label(RichText::new(format!("Rendered {name}")).color(theme::ink())),
                    Err(message) => ui.label(RichText::new(message).color(theme::warning())),
                };
                chrome::dialog_buttons(ui, |ui| {
                    close = ui.add(chrome::dialog_button("Close")).clicked();
                    if done.result.is_ok() && ui.add(chrome::main_button("Show File")).clicked() {
                        show_file(&done.path);
                        close = true;
                    }
                });
                ctx.request_repaint_after(Duration::from_secs(1));
            }
        });
    });
    if cancel {
        app.rendering.job = None;
        app.rendering.renderer = None;
    }
    if close {
        app.rendering.done = None;
    }
}

/// How much longer it'll take, once there's enough to go by.
fn left(written: u32, count: u32, so_far: Duration) -> Option<String> {
    if written < 5 || so_far < Duration::from_secs(1) {
        return None;
    }
    let seconds = (so_far.as_secs_f64() / f64::from(written) * f64::from(count.saturating_sub(written))).ceil() as u64;
    Some(if seconds >= 60 { format!("{} min {} s left", seconds / 60, seconds % 60) } else { format!("{seconds} s left") })
}

fn show_file(path: &std::path::Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Explorer reads its own command line, quotes and all.
        let _ = std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
    }
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg("-R").arg(path).spawn();
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = path;
}

fn pick_path(name: &str, pictures: bool) -> Option<PathBuf> {
    #[cfg(feature = "devtools")]
    if let Some(path) = std::env::var_os("KAYE_DEV_RENDER_AS") {
        return Some(path.into());
    }
    if !pictures {
        let path = rfd::FileDialog::new().set_title("Render animation").add_filter("Video", &["mp4"]).set_file_name(format!("{name}.mp4")).save_file()?;
        return Some(if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4")) { path } else { path.with_added_extension("mp4") });
    }
    // The pictures get a folder of their own, so they can't land on anything that's there.
    let inside = rfd::FileDialog::new().set_title("Where to put the folder of pictures").pick_folder()?;
    let free = |n: u32| inside.join(if n == 1 { format!("{name} Frames") } else { format!("{name} Frames {n}") });
    (1..).map(free).find(|path| !path.exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted() -> Wanted {
        Wanted { camera: None, pictures: false, side: 1080, shape: FrameShape::Wide, fps: 60, start: 0, end: 30, grid: false, sound: true, see_through: false }
    }

    #[test]
    fn sizes_are_even_and_named_after_the_short_side() {
        assert_eq!(wanted().size(), [1920, 1080]);
        assert_eq!(Wanted { shape: FrameShape::Phone, ..wanted() }.size(), [1080, 1920]);
        for shape in FrameShape::ALL {
            for (side, _) in SIZES {
                let [width, height] = Wanted { shape, side, pictures: true, ..wanted() }.size();
                assert!(width % 2 == 0 && height % 2 == 0 && width.min(height) == side);
                let [width, height] = Wanted { shape, side, ..wanted() }.size();
                assert!(width % 2 == 0 && height % 2 == 0 && width.max(height) <= 4096);
            }
        }
    }

    #[test]
    fn a_loop_leaves_out_the_frame_it_starts_on_again() {
        assert_eq!(wanted().count(30.0, false), 61);
        assert_eq!(wanted().count(30.0, true), 60);
        assert_eq!(Wanted { end: 0, ..wanted() }.count(30.0, true), 1);
        assert_eq!(Wanted { fps: 24, ..wanted() }.count(60.0, true), 12);
    }

    #[test]
    fn it_says_how_long_is_left() {
        assert_eq!(left(2, 100, Duration::from_secs(9)), None);
        assert_eq!(left(50, 100, Duration::from_secs(10)).unwrap(), "10 s left");
        assert_eq!(left(10, 100, Duration::from_secs(10)).unwrap(), "1 min 30 s left");
    }
}
