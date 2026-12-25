//! The window's side of MCP: runs the calls AI apps send, see `mcp`. Each change is one
//! undo step named after the app, such as "Claude Code: Set pose", and calls wait while
//! the owner is in the middle of something, such as a drag.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use eframe::egui_wgpu;
use egui::RichText;
use glam::Vec3;

use super::{KayeApp, Selection, chrome, theme, viewport};
use crate::camera::{OrbitCamera, ThroughView};
use crate::export::Pack;
use crate::mcp::listener::{Call, Listener, Reply};
use crate::mcp::tools::{self, Framing, Kind, Outcome, Pick, Picture, View, ViewChange, Window};
use crate::settings::Shading;
use crate::posing;
use crate::project;
use crate::render::ViewportRenderer;

/// How many calls one frame runs, so a burst doesn't hold up drawing.
const CALLS_PER_FRAME: usize = 8;

#[derive(Default)]
pub struct Ai {
    listener: Option<Listener>,
    /// The port it last tried, so one that's taken isn't tried again every frame.
    tried: Option<u16>,
    /// Why it isn't listening, although it's on.
    pub problem: Option<String>,
    /// A file waiting for the owner to say whether it may be replaced.
    question: Option<Question>,
    /// Files AI apps may replace until Kaye closes: ones the owner said yes to, and ones
    /// they made.
    allowed: HashSet<PathBuf>,
    /// Draws pictures, apart from the 3D view, so that never moves.
    renderer: Option<ViewportRenderer>,
    /// The last thing an AI app did, for the tip on the top bar's sign.
    pub last: Option<String>,
    /// What Copy Setup last said, and when.
    pub copied: Option<(&'static str, Instant)>,
}

impl Ai {
    /// The AI apps connected now, each once.
    pub fn clients(&self) -> Vec<String> {
        self.listener.as_ref().map_or_else(Vec::new, Listener::clients)
    }

    /// The port it's listening on, if it is.
    pub fn port(&self) -> Option<u16> {
        self.listener.as_ref().map(Listener::port)
    }

    /// Whether the owner is being asked something, which keeps shortcuts away from it.
    pub fn is_asking(&self) -> bool {
        self.question.is_some()
    }
}

struct Question {
    call: Call,
    job: Job,
}

enum Job {
    Save(PathBuf),
    Export(tools::Export),
}

impl Job {
    fn path(&self) -> &Path {
        match self {
            Job::Save(path) => path,
            Job::Export(export) => &export.path,
        }
    }
}

/// Runs whatever AI apps have asked for since the last frame.
pub(super) fn poll(app: &mut KayeApp, ctx: &egui::Context, render_state: Option<&egui_wgpu::RenderState>) {
    sync_listener(app, ctx);
    question(app, ctx);
    if app.ai.question.is_some() || busy(app, ctx) {
        return;
    }
    for _ in 0..CALLS_PER_FRAME {
        let Some(call) = app.ai.listener.as_ref().and_then(Listener::next_call) else {
            return;
        };
        run(app, ctx, render_state, call);
        if app.ai.question.is_some() {
            return;
        }
    }
    // There may be more waiting.
    ctx.request_repaint();
}

/// The owner is in the middle of something a change would cut into.
fn busy(app: &KayeApp, ctx: &egui::Context) -> bool {
    app.session.is_some() || app.leaving.is_some() || ctx.input(|i| i.pointer.any_down())
}

/// Listens while Preferences says to, on the port it says.
fn sync_listener(app: &mut KayeApp, ctx: &egui::Context) {
    let wanted = app.settings.system.ai_apps.then_some(app.settings.system.ai_port);
    if wanted == app.ai.tried {
        return;
    }
    // A port still being typed or dragged would start a listener on every number on the way.
    let changing_port = wanted.is_some() && app.ai.tried.is_some();
    if changing_port && (ctx.egui_wants_keyboard_input() || ctx.dragged_id().is_some()) {
        return;
    }
    app.ai.tried = wanted;
    // The old one goes first, which frees its port.
    app.ai.listener = None;
    app.ai.problem = None;
    let Some(port) = wanted else {
        return;
    };
    let repaint = ctx.clone();
    match Listener::start(port, move || repaint.request_repaint()) {
        Ok(listener) => app.ai.listener = Some(listener),
        Err(error) => app.ai.problem = Some(format!("Kaye couldn't listen on port {port}: {error}. Pick another port.")),
    }
}

fn run(app: &mut KayeApp, ctx: &egui::Context, render_state: Option<&egui_wgpu::RenderState>, call: Call) {
    let Some(spec) = tools::spec(&call.tool) else {
        let text = format!("Kaye has no tool called {}.", call.tool);
        call.reply(Reply::error(text));
        return;
    };
    let label = format!("{}: {}", call.client, spec.title);
    app.ai.last = Some(label.clone());
    let project = app.project_path.clone();
    let tool = |ws: &mut crate::plugins::Workspace| tools::run(&call.tool, &call.args, ws, project.as_deref());
    let result = match spec.kind {
        Kind::Change => app.run_workspace(&label, tool),
        Kind::Look | Kind::Write | Kind::Window => app.peek_workspace(tool),
    };
    match result {
        Err(message) => call.reply(Reply::error(message)),
        Ok(Outcome::Done(text)) => call.reply(Reply::text(text)),
        Ok(Outcome::Save(path)) => write(app, ctx, call, Job::Save(path)),
        Ok(Outcome::Export(export)) => write(app, ctx, call, Job::Export(export)),
        Ok(Outcome::Window(window)) => {
            let reply = window_call(app, ctx, window);
            call.reply(reply);
        }
        Ok(Outcome::Picture(picture)) => {
            let reply = match take_picture(app, render_state, &picture) {
                Ok((text, png)) => Reply::picture(text, png),
                Err(message) => Reply::error(message),
            };
            call.reply(reply);
        }
    }
}

fn reply_of(result: Result<String, String>) -> Reply {
    match result {
        Ok(text) => Reply::text(text),
        Err(message) => Reply::error(message),
    }
}

/// Does what only the window can, for a tool that works on Kaye rather than the work.
fn window_call(app: &mut KayeApp, ctx: &egui::Context, window: Window) -> Reply {
    match window {
        Window::Settings(section) => reply_of(tools::read_settings(&app.settings, section.as_deref())),
        // Kaye picks the change up next frame, as it does the owner's, and keeps it.
        Window::ChangeSettings(changes) => reply_of(tools::change_settings(&mut app.settings, &changes)),
        Window::Select(picks) => Reply::text(select(app, &picks)),
        Window::View(change) => Reply::text(view(app, &change)),
        Window::Undo { steps, redo } => undo(app, steps, redo),
        Window::Replace(rig, path) => {
            let (old, name) = (app.scene.rigs[rig].name.clone(), path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned()));
            app.read_replacement(ctx, rig, move || Some(path));
            Reply::text(format!("Replacing {old} with the rig in {name}. It takes a moment, so call get_scene to see it."))
        }
        Window::Publish { clip, name, description } => {
            let title = app.animation.clips[clip].name.clone();
            if app.login().is_empty() && !crate::login::available() {
                return Reply::error("Kaye isn't connected to Roblox. The owner can connect it under Edit > Preferences > System.".to_string());
            }
            if app.offer_publish(clip, name, description) {
                Reply::text(format!("Publish to Roblox is open on \"{title}\" for the owner to check. It only goes up if they click Publish, and get_scene gives its ID after that."))
            } else {
                Reply::error("Publish to Roblox is open already, so the owner has to finish with it first.".to_string())
            }
        }
        Window::Render(render) => {
            if app.rendering.is_rendering() {
                return Reply::error("Kaye is rendering another video already. Wait for that one.".to_string());
            }
            let path = render.path.display().to_string();
            let count = app.render_for_ai(render);
            Reply::text(format!("Rendering {count} frames to {path}. The file is there once it's done."))
        }
        Window::Import(path) => {
            let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
            app.import_paths(ctx, vec![path]);
            Reply::text(format!("Bringing in {name}. It takes a moment, so call get_scene to see it."))
        }
    }
}

fn select(app: &mut KayeApp, picks: &[Pick]) -> String {
    let selection = |pick: &Pick| match *pick {
        Pick::Bone(b) => Selection::Bone(b),
        Pick::Rig(r) => Selection::Rig(r),
        Pick::Folder(f) => Selection::Folder(f),
    };
    let Some((first, rest)) = picks.split_first() else {
        app.select(Selection::None);
        return "Selected nothing.".to_string();
    };
    app.select(selection(first));
    for pick in rest {
        app.toggle(selection(pick));
    }
    app.scroll_to_selection = true;
    let scene = &app.scene;
    let names: Vec<&str> = picks
        .iter()
        .map(|pick| match *pick {
            Pick::Bone(b) => scene.bones[b].name.as_str(),
            Pick::Rig(r) => scene.rigs[r].name.as_str(),
            Pick::Folder(f) => scene.folders[f].name.as_str(),
        })
        .collect();
    format!("Selected {}.", names.join(", "))
}

fn view(app: &mut KayeApp, change: &ViewChange) -> String {
    let mut said = Vec::new();
    if let Some(camera) = change.camera {
        app.camera_view.camera = Some(camera);
    }
    if let Some(preset) = change.preset {
        app.camera_view.through = false;
        app.camera.set_preset(preset);
        said.push(format!("turned to the {} view", preset.label().to_lowercase()));
    }
    if let Some(ortho) = change.orthographic {
        app.camera.set_ortho(ortho);
        said.push(if ortho { "orthographic" } else { "in perspective" }.to_string());
    }
    if let Some(shading) = change.shading {
        app.settings.viewport.shading = shading;
        said.push(match shading {
            Shading::Studio => "in the Studio look".to_string(),
            Shading::Shaded => "shaded".to_string(),
            Shading::Accustomed => "lit as Roblox does".to_string(),
        });
    }
    for (on, flag, what) in [(change.show_parts, &mut app.view.show_parts, "parts"), (change.show_bones, &mut app.view.show_bones, "bones")] {
        if let Some(on) = on {
            *flag = on;
            said.push(format!("{} {what}", if on { "showing" } else { "hiding" }));
        }
    }
    if let Some(on) = change.show_grid {
        app.settings.viewport.show_grid = on;
        said.push(format!("{} the grid", if on { "showing" } else { "hiding" }));
    }
    let camera = app.active_camera();
    let camera_name = camera.map(|c| app.scene.bones[c].name.clone()).unwrap_or_default();
    if let Some(on) = change.camera_view {
        app.camera_view.through = on && camera.is_some();
        said.push(match (on, camera) {
            (true, Some(_)) => format!("looking through {camera_name}"),
            (true, None) => "with no camera to look through".to_string(),
            (false, _) => "not looking through a camera".to_string(),
        });
    }
    if let Some(on) = change.camera_preview {
        app.camera_view.preview = on && camera.is_some();
        said.push(match (on, camera) {
            (true, Some(_)) => format!("previewing {camera_name}"),
            (true, None) => "with no camera to preview".to_string(),
            (false, _) => "with no camera preview".to_string(),
        });
    }
    match change.framing {
        Some(Framing::All) => {
            app.camera_view.through = false;
            app.frame_all();
            said.push("framing everything".to_string());
        }
        Some(Framing::Selection) => {
            app.camera_view.through = false;
            app.frame_selection();
            said.push("framing the selection".to_string());
        }
        None => {}
    }
    if said.is_empty() {
        return "The view is as it was.".to_string();
    }
    format!("The view is {}.", said.join(", "))
}

fn undo(app: &mut KayeApp, steps: usize, redo: bool) -> Reply {
    let mut done = Vec::new();
    for _ in 0..steps {
        let can = if redo { app.history.can_redo() } else { app.history.can_undo() };
        if !can {
            break;
        }
        let label = if redo { app.redo() } else { app.undo() };
        done.push(label.unwrap_or_else(|| "a step".to_string()));
    }
    let verb = if redo { "redo" } else { "undo" };
    if done.is_empty() {
        return Reply::error(format!("There's nothing to {verb}."));
    }
    let short = if done.len() < steps { format!(" That was all there was to {verb}.") } else { String::new() };
    Reply::text(format!("{}: {}.{short}", if redo { "Redid" } else { "Undid" }, done.join(", ")))
}

/// Writes a file, once the owner has said a file that's there may be replaced. A file an AI
/// app made itself since Kaye opened needs no asking.
fn write(app: &mut KayeApp, ctx: &egui::Context, call: Call, job: Job) {
    if !job.path().exists() {
        app.ai.allowed.insert(job.path().to_path_buf());
    } else if !app.ai.allowed.contains(job.path()) {
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
        app.ai.question = Some(Question { call, job });
        return;
    }
    match job {
        Job::Save(path) => save(app, ctx, call, path),
        Job::Export(job) => {
            let reply = export(app, &job);
            call.reply(reply);
        }
    }
}

/// Asks whether an AI app may replace a file, and goes on with the answer.
fn question(app: &mut KayeApp, ctx: &egui::Context) {
    let Some(question) = &app.ai.question else {
        return;
    };
    let path = question.job.path().to_path_buf();
    let file = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
    let folder = path.parent().map(|p| p.display().to_string()).unwrap_or_default();
    let client = question.call.client.clone();
    let mut answer = None;
    let modal = egui::Modal::new(egui::Id::unique("ai_replace_file")).frame(chrome::dialog_frame(ctx)).show(ctx, |ui| {
        ui.set_width(340.0);
        chrome::dialog_title(ui, format!("{client} wants to replace {file}"));
        ui.label(RichText::new(folder).small().color(theme::text_dim()));
        ui.add_space(14.0);
        chrome::dialog_buttons(ui, |ui| {
            if ui.add(chrome::main_button("Replace")).clicked() {
                answer = Some(true);
            }
            if ui.add(chrome::dialog_button("Don't Replace")).clicked() {
                answer = Some(false);
            }
        });
    });
    if modal.should_close() && answer.is_none() {
        answer = Some(false);
    }
    let Some(replace) = answer else {
        return;
    };
    let Some(Question { call, job }) = app.ai.question.take() else {
        return;
    };
    if replace {
        app.ai.allowed.insert(path);
        write(app, ctx, call, job);
    } else {
        call.reply(Reply::error(format!("The owner chose not to replace {file}, so nothing was written. Pick another path, or ask them.")));
    }
}

/// Saves on another thread, as Save does, and answers once it's done.
fn save(app: &mut KayeApp, ctx: &egui::Context, call: Call, path: PathBuf) {
    app.settle_edits();
    let (scene, animation, view) = (app.scene.clone(), app.animation.clone(), app.project_view());
    let (tx, repaint) = (app.save_tx.clone(), ctx.clone());
    app.saving += 1;
    std::thread::spawn(move || {
        let saved = project::save(&path, &scene, &animation, &view).map(|()| project::fingerprint(&scene, &animation));
        let reply = match &saved {
            Ok(_) => Reply::text(format!("Saved the project to {}.", path.display())),
            Err(message) => Reply::error(format!("The project couldn't be saved to {}: {message}", path.display())),
        };
        // The window hears first, so a call right after this sees the project's new file.
        let _ = tx.send(Some((path, saved)));
        repaint.request_repaint();
        call.reply(reply);
    });
}

fn export(app: &mut KayeApp, export: &tools::Export) -> Reply {
    let name = app.scene.rigs[export.rig].name.clone();
    match app.write_export(&export.path, export.rig, export.pack) {
        Ok(()) => {
            let what = match export.pack {
                Pack::Rig => format!("{name} with its animations"),
                Pack::Keyframe => format!("{name}'s animations"),
                Pack::CurrentKeyframe => format!("{name}'s animation"),
                Pack::Glb => format!("{name}'s meshes and bones"),
            };
            let unsent = export.pack == Pack::Rig && !crate::models::send::unsent(&app.scene, export.rig).is_empty();
            let warning = if unsent { " Its mesh isn't on Roblox yet, so Studio can't show it until File > Upload Model to Roblox is used in Kaye." } else { "" };
            Reply::text(format!("Exported {what} to {}.{warning}", export.path.display()))
        }
        Err(message) => Reply::error(format!("{name} couldn't be exported: {message}")),
    }
}

/// The picture's size in pixels, square unless it's the owner's own view.
fn picture_size(app: &KayeApp, picture: &Picture) -> [u32; 2] {
    let side = picture.size as f32;
    let aspect = match picture.view {
        View::Current if app.viewport_rect.is_positive() => app.viewport_rect.aspect_ratio(),
        // Just the camera's frame, so its field of view is the picture's.
        View::Camera(_) => app.camera_view.shape.ratio(),
        _ => 1.0,
    };
    let (width, height) = if aspect >= 1.0 { (side, side / aspect) } else { (side * aspect, side) };
    [width.round().max(1.0) as u32, height.round().max(1.0) as u32]
}

/// Where a picture is taken from, turned with the rig so Front faces it.
fn picture_camera(app: &KayeApp, picture: &Picture) -> OrbitCamera {
    let mut camera = app.camera.clone();
    camera.smooth_views = false;
    let (yaw, pitch) = match picture.view {
        View::Current => return camera,
        View::Camera(lens) => {
            let bone = &app.scene.bones[lens];
            camera.through = Some(ThroughView { frame: bone.frame, fov: crate::movers::fov(&app.scene, lens).to_radians() });
            return camera;
        }
        View::Preset(preset) => preset.angles(),
        View::ThreeQuarter => {
            let start = OrbitCamera::default();
            (start.yaw, start.pitch)
        }
    };
    // Characters face -Z, which Front looks back along.
    let forward = posing::rig_space(&app.scene, picture.rig).rot * Vec3::NEG_Z;
    let facing = if forward.x.abs() + forward.z.abs() > 1e-3 { (-forward.x).atan2(-forward.z) } else { 0.0 };
    camera.through = None;
    camera.ortho = false;
    camera.yaw = yaw + facing;
    camera.pitch = pitch;
    camera.roll = 0.0;
    if let Some((min, max)) = app.scene.bounds(Some(picture.rig)) {
        camera.frame_bounds(min, max);
    }
    camera
}

/// Draws a picture apart from the 3D view, and gives it as a PNG with what it shows.
fn take_picture(app: &mut KayeApp, render_state: Option<&egui_wgpu::RenderState>, picture: &Picture) -> Result<(String, Vec<u8>), String> {
    let rs = render_state.ok_or("Kaye's 3D view isn't ready yet.")?;
    // Another frame is posed on a copy, which stands in for the scene only while the
    // picture is set up.
    let mut posed = (picture.frame != app.whole_frame()).then(|| {
        let mut scene = app.scene.clone();
        app.animation.apply(&mut scene, picture.frame as f32);
        scene
    });
    if let Some(scene) = &mut posed {
        std::mem::swap(&mut app.scene, scene);
    }
    let camera = picture_camera(app, picture);
    let look = if let View::Camera(lens) = picture.view { crate::camera_effects::look(&app.scene, lens) } else { app.camera_look() };
    let input = viewport::picture_frame(app, &camera, look, picture_size(app, picture));
    if let Some(scene) = &mut posed {
        std::mem::swap(&mut app.scene, scene);
    }
    let (antialiasing, shadows) = (app.settings.system.antialiasing, app.settings.system.shadow_resolution);
    let renderer = app.ai.renderer.get_or_insert_with(|| ViewportRenderer::new(&rs.device, antialiasing, shadows));
    renderer.configure(&rs.device, antialiasing, shadows);
    renderer.render(rs, &input);
    let pixels = renderer.read_pixels(rs).ok_or("The picture couldn't be read back from the graphics card.")?;
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(pixels).to_rgb8().write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| format!("The picture couldn't be made: {e}"))?;
    let view = match picture.view {
        View::Preset(preset) => format!("{} view", preset.label()),
        View::ThreeQuarter => "Three-quarter view".to_string(),
        View::Current => "The owner's view".to_string(),
        View::Camera(lens) => return Ok((format!("Through {} on frame {}.", app.scene.bones[lens].name, picture.frame), png)),
    };
    Ok((format!("{view} of {} on frame {}.", app.scene.rigs[picture.rig].name, picture.frame), png))
}
