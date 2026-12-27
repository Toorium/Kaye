//! Everything in Preferences, saved as JSON between launches. Unknown or missing
//! values fall back to defaults, so old settings files keep working.

use std::collections::BTreeMap;
use std::path::PathBuf;

use egui::Key;
use serde::{Deserialize, Serialize};

use crate::animation::{EaseStyle, HandleType, Smoothing};

pub type Rgb = [u8; 3];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Shading {
    Studio,
    Shaded,
    /// As it looks in Roblox, see `accustomed.rs`.
    Accustomed,
}

impl Shading {
    pub const ALL: [(Shading, &'static str); 3] = [(Shading::Studio, "Studio"), (Shading::Shaded, "Shaded"), (Shading::Accustomed, "Accustomed")];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ViewportBackground {
    Gradient,
    Solid,
    UiImage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImageFit {
    Cover,
    Stretch,
}

/// How dragging turns the 3D view. A turntable keeps it upright, and a trackball rolls it any
/// way, over the top too.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Orbit {
    Turntable,
    Trackball,
}

/// Which graphics system draws Kaye. Auto lets the driver setup decide.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GraphicsApi {
    #[default]
    Auto,
    Direct3D12,
    Vulkan,
    OpenGl,
    Metal,
}

impl GraphicsApi {
    pub const ALL: [GraphicsApi; 5] = [GraphicsApi::Auto, GraphicsApi::Direct3D12, GraphicsApi::Vulkan, GraphicsApi::OpenGl, GraphicsApi::Metal];

    pub fn label(self) -> &'static str {
        match self {
            GraphicsApi::Auto => "Auto",
            GraphicsApi::Direct3D12 => "Direct3D 12",
            GraphicsApi::Vulkan => "Vulkan",
            GraphicsApi::OpenGl => "OpenGL",
            GraphicsApi::Metal => "Metal",
        }
    }

    /// Whether this operating system has it at all.
    pub fn exists_here(self) -> bool {
        match self {
            GraphicsApi::Auto => true,
            GraphicsApi::Direct3D12 => cfg!(windows),
            GraphicsApi::Vulkan | GraphicsApi::OpenGl => !cfg!(target_os = "macos"),
            GraphicsApi::Metal => cfg!(target_os = "macos"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InterfaceSettings {
    pub ui_scale: f32,
    pub tooltips: bool,
    pub show_fps: bool,
}

impl Default for InterfaceSettings {
    fn default() -> Self {
        Self {
            ui_scale: 1.0,
            tooltips: true,
            show_fps: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeSettings {
    pub accent: Rgb,
    pub accent_soft: Rgb,
    pub panel: Rgb,
    pub header: Rgb,
    pub field: Rgb,
    pub text: Rgb,
    pub background_image: Option<String>,
    pub image_opacity: f32,
    pub panel_opacity: f32,
    pub image_fit: ImageFit,
    /// Interface colors set on their own in All Colors, by `theme::UiColor::key`. Any not
    /// here follow the main colors above.
    pub colors: BTreeMap<String, Rgb>,
}

impl Default for ThemeSettings {
    fn default() -> Self {
        Self {
            accent: [0xF3, 0x6B, 0x70],
            accent_soft: [0xFF, 0xA8, 0xA3],
            panel: [0x42, 0x42, 0x42],
            header: [0x4B, 0x4B, 0x4B],
            field: [0x54, 0x54, 0x54],
            text: [0xE6, 0xE6, 0xE6],
            background_image: None,
            image_opacity: 1.0,
            panel_opacity: 1.0,
            image_fit: ImageFit::Cover,
            colors: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewportSettings {
    pub shading: Shading,
    /// Only in the file, see `Settings::written`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub accustomed: bool,
    pub background: ViewportBackground,
    pub background_top: Rgb,
    pub background_bottom: Rgb,
    pub show_grid: bool,
    /// Shows the path of whatever's selected, with handles to bend it by.
    pub graph_3d: bool,
    /// The floor goes by under the rig at `walk_speed` studs a second as it plays.
    pub walk: bool,
    pub walk_speed: f32,
    pub grid_color: Rgb,
    pub grid_opacity: f32,
    pub clay: Rgb,
    pub part_colors: bool,
    pub part_edges: f32,
    pub bone_color: Rgb,
    pub link_color: Rgb,
    pub bone_width: f32,
    pub joint_size: f32,
    pub gizmo_size: f32,
    pub field_of_view: f32,
    /// Snapping, like Studio's Move and Rotate increments. Moves and turns go in steps of
    /// `move_step` studs and `rotate_step` degrees from where they started. Holding Ctrl
    /// during a drag flips it, as in Blender.
    pub snap: bool,
    pub snap_move: bool,
    pub snap_rotate: bool,
    pub move_step: f32,
    pub rotate_step: f32,
}

impl Default for ViewportSettings {
    fn default() -> Self {
        Self {
            shading: Shading::Studio,
            accustomed: false,
            background: ViewportBackground::Solid,
            background_top: [0x3D, 0x3D, 0x3D],
            background_bottom: [0x2F, 0x2F, 0x2F],
            show_grid: true,
            graph_3d: false,
            walk: false,
            walk_speed: crate::walk::WALK_SPEED,
            grid_color: [0x8D, 0x8D, 0x8D],
            grid_opacity: 1.0,
            clay: [0x75, 0x75, 0x75],
            // On, so a file's textures and materials show without hunting for a switch.
            part_colors: true,
            part_edges: 0.3,
            bone_color: [0xF2, 0xF2, 0xF2],
            link_color: [0xB8, 0xB8, 0xB8],
            bone_width: 7.0,
            joint_size: 3.6,
            gizmo_size: 1.0,
            field_of_view: 34.0,
            snap: false,
            snap_move: true,
            snap_rotate: true,
            move_step: 1.0,
            rotate_step: 15.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LightingSettings {
    pub sun_azimuth: f32,
    pub sun_elevation: f32,
    pub sun_color: Rgb,
    pub sun_strength: f32,
    pub sky_ambient: Rgb,
    pub ground_ambient: Rgb,
    pub shadows: bool,
    pub shadow_softness: f32,
    pub shadow_strength: f32,
    pub floor_shadows: bool,
}

impl Default for LightingSettings {
    /// Modeled on Roblox's default daytime look: a strong sun, a generous flat
    /// ambient, and soft shadows that never go fully black.
    fn default() -> Self {
        Self {
            sun_azimuth: 30.0,
            sun_elevation: 58.0,
            sun_color: [0xFF, 0xF8, 0xEC],
            sun_strength: 0.72,
            sky_ambient: [0x9C, 0xA4, 0xB0],
            ground_ambient: [0x72, 0x70, 0x6C],
            shadows: true,
            shadow_softness: 2.5,
            shadow_strength: 0.45,
            floor_shadows: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AnimationSettings {
    pub auto_key: bool,
    pub key_start_pose: bool,
    pub only_insert_needed: bool,
    pub default_style: EaseStyle,
    pub default_handle: HandleType,
    pub smoothing: Smoothing,
    pub show_seconds: bool,
    pub tick_spacing: f32,
    pub key_size: f32,
    pub allow_negative_frames: bool,
    /// The animation ends on its last key, and the end follows as keys come and go.
    pub smart_timeline: bool,
    pub default_fps: f32,
    pub default_end: i32,
    pub looping: bool,
    pub playback_speed: f32,
    pub play_every_frame: bool,
    /// How far behind the mouse G, R and R R leave a bone, from 0 (exactly with it) to
    /// `gizmo::MAX_WEIGHT`. See `gizmo::Weights`.
    pub grab_weight: f32,
    pub rotate_weight: f32,
    pub free_rotate_weight: f32,
    /// Each animation keeps its own frame rate and modifiers. Like smoothing, it's really
    /// the open project's, in `Animation::separate`, and this follows it.
    pub individual_properties: bool,
    /// Reference videos play at their real speed whatever the frame rate. Off, each of
    /// their frames takes one timeline frame, so they play slower or faster.
    pub match_reference_fps: bool,
    /// Moving the playhead plays a moment of the sounds where it lands.
    pub scrub_sound: bool,
}

impl Default for AnimationSettings {
    fn default() -> Self {
        Self {
            auto_key: true,
            key_start_pose: true,
            only_insert_needed: false,
            default_style: EaseStyle::Bezier,
            default_handle: HandleType::AutoClamped,
            smoothing: Smoothing::Continuous,
            show_seconds: false,
            tick_spacing: 80.0,
            key_size: 6.0,
            allow_negative_frames: false,
            smart_timeline: false,
            default_fps: 30.0,
            default_end: 120,
            looping: true,
            playback_speed: 1.0,
            play_every_frame: false,
            grab_weight: 0.0,
            rotate_weight: 0.0,
            free_rotate_weight: 0.0,
            individual_properties: false,
            match_reference_fps: true,
            scrub_sound: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NavigationSettings {
    pub orbit: Orbit,
    pub orbit_speed: f32,
    pub zoom_speed: f32,
    pub pan_speed: f32,
    pub invert_zoom: bool,
    pub zoom_to_mouse: bool,
    pub orbit_around_selection: bool,
    pub smooth_views: bool,
    pub view_speed: f32,
    pub alt_left_orbit: bool,
    /// The six side views are Orthographic while they last.
    pub auto_ortho: bool,
    /// Holding the right mouse button flies the view with W A S D, as in Roblox Studio.
    pub fly: bool,
    /// Studs a second.
    pub fly_speed: f32,
}

impl Default for NavigationSettings {
    fn default() -> Self {
        Self {
            orbit: Orbit::Turntable,
            orbit_speed: 1.0,
            zoom_speed: 1.0,
            pan_speed: 1.0,
            invert_zoom: false,
            zoom_to_mouse: false,
            orbit_around_selection: false,
            smooth_views: true,
            view_speed: 1.0,
            alt_left_orbit: true,
            auto_ortho: true,
            fly: false,
            fly_speed: 20.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SystemSettings {
    pub antialiasing: bool,
    pub render_scale: f32,
    pub shadow_resolution: u32,
    pub vsync: bool,
    pub high_performance_gpu: bool,
    pub graphics_api: GraphicsApi,
    pub playback_fps_limit: u32,
    pub undo_steps: usize,
    /// An Open Cloud key with the `legacy-asset:manage` scope, for real meshes.
    pub roblox_api_key: String,
    /// Lets AI apps such as Claude Code work in Kaye, see `mcp`. Off until turned on.
    pub ai_apps: bool,
    /// The port on 127.0.0.1 that AI apps reach Kaye at.
    pub ai_port: u16,
}

impl Default for SystemSettings {
    fn default() -> Self {
        Self {
            antialiasing: true,
            render_scale: 1.0,
            shadow_resolution: 2048,
            vsync: true,
            high_performance_gpu: true,
            graphics_api: GraphicsApi::Auto,
            playback_fps_limit: 0,
            undo_steps: 256,
            roblox_api_key: String::new(),
            ai_apps: false,
            ai_port: crate::mcp::DEFAULT_PORT,
        }
    }
}

/// Where downloaded meshes and textures are kept, beside the settings.
pub fn assets_folder() -> Option<PathBuf> {
    Some(settings_path()?.with_file_name("assets"))
}

/// Where someone puts plugins, beside the settings.
pub fn plugins_folder() -> Option<PathBuf> {
    Some(settings_path()?.with_file_name("plugins"))
}

/// The list of files opened lately, beside the settings.
pub fn recent_list() -> Option<PathBuf> {
    Some(settings_path()?.with_file_name("recent.json"))
}

/// Where copies of work in progress are kept, beside the settings.
pub fn backups_folder() -> Option<PathBuf> {
    Some(settings_path()?.with_file_name("backups"))
}

/// Where the home page's pictures of files are kept, beside the settings.
pub fn thumbnails_folder() -> Option<PathBuf> {
    Some(settings_path()?.with_file_name("thumbnails"))
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Which default look this file has been upgraded to. Files from before this
    /// field read as 0.
    #[serde(default)]
    pub look: u32,
    /// Signing in with Roblox has come up by itself, which it does once.
    #[serde(default)]
    pub sign_in_offered: bool,
    pub interface: InterfaceSettings,
    pub theme: ThemeSettings,
    pub viewport: ViewportSettings,
    pub lighting: LightingSettings,
    pub animation: AnimationSettings,
    pub navigation: NavigationSettings,
    pub system: SystemSettings,
    pub keys: KeyMap,
}

fn settings_path() -> Option<PathBuf> {
    // Scripted test runs keep away from the real settings.
    #[cfg(feature = "devtools")]
    if let Some(path) = std::env::var_os("KAYE_SETTINGS") {
        return Some(PathBuf::from(path));
    }
    Some(own_folder()?.join("Kaye").join("settings.json"))
}

/// Kaye's own folder, with the settings in it.
pub fn data_folder() -> Option<PathBuf> {
    settings_path()?.parent().map(PathBuf::from)
}

/// The folder where programs keep their own files for this account.
#[cfg(target_os = "macos")]
fn own_folder() -> Option<PathBuf> {
    Some(std::env::home_dir()?.join("Library").join("Application Support"))
}

#[cfg(not(target_os = "macos"))]
fn own_folder() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(PathBuf::from)
}

/// Exists while Kaye is starting up. Finding it on launch means the last start died
/// with the chosen graphics API, which can't be changed from a window that won't open.
pub struct StartupMarker(Option<PathBuf>);

impl StartupMarker {
    pub fn path() -> Self {
        Self(settings_path().map(|p| p.with_file_name("starting")))
    }

    pub fn left_behind(&self) -> bool {
        self.0.as_ref().is_some_and(|p| p.exists())
    }

    pub fn set(&self) {
        if let Some(path) = &self.0 {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(path, "");
        }
    }

    pub fn clear(&self) {
        if let Some(path) = &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The default look this build ships with.
const CURRENT_LOOK: u32 = 4;

/// Moves a value to the new default only if it's still the old one.
fn follow_default<T: PartialEq>(value: &mut T, old: T, new: T) {
    if *value == old {
        *value = new;
    }
}

impl Settings {
    pub fn load() -> Self {
        let mut settings = settings_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|text| serde_json::from_str::<Settings>(&text).ok())
            .unwrap_or_default()
            .upgraded();
        if key_kept_securely() {
            let in_file = std::mem::take(&mut settings.system.roblox_api_key);
            if in_file.is_empty() {
                settings.system.roblox_api_key = crate::secrets::load_key().unwrap_or_default();
            } else {
                // Older versions wrote the key into the file. Saving moves it out.
                settings.system.roblox_api_key = in_file;
                settings.save();
            }
        }
        settings
    }

    /// Every save writes all values, so a saved file holds the old defaults as if
    /// they'd been chosen. This moves those to the current look and leaves anything
    /// the user really changed alone.
    pub fn upgraded(mut self) -> Self {
        if std::mem::take(&mut self.viewport.accustomed) {
            self.viewport.shading = Shading::Accustomed;
        }
        if self.look < 1 {
            let theme = &mut self.theme;
            follow_default(&mut theme.panel, [0x20, 0x20, 0x20], [0x2B, 0x2B, 0x2B]);
            follow_default(&mut theme.header, [0x2B, 0x2B, 0x2B], [0x33, 0x33, 0x33]);
            follow_default(&mut theme.field, [0x38, 0x38, 0x38], [0x4E, 0x4E, 0x4E]);
            follow_default(&mut theme.text, [0xF2, 0xF2, 0xF2], [0xE6, 0xE6, 0xE6]);
            let view = &mut self.viewport;
            follow_default(&mut view.background_top, [0x2B, 0x2B, 0x2B], [0x42, 0x42, 0x42]);
            follow_default(&mut view.background_bottom, [0x21, 0x21, 0x21], [0x2F, 0x2F, 0x2F]);
            let new_animation = AnimationSettings::default();
            follow_default(&mut self.animation.tick_spacing, 48.0, new_animation.tick_spacing);
            follow_default(&mut self.animation.key_size, 5.0, new_animation.key_size);
        }
        if self.look < 2 {
            // Maya's interface, around Blender's dark viewport.
            let (theme, new_theme) = (&mut self.theme, ThemeSettings::default());
            follow_default(&mut theme.panel, [0x2B, 0x2B, 0x2B], new_theme.panel);
            follow_default(&mut theme.header, [0x33, 0x33, 0x33], new_theme.header);
            follow_default(&mut theme.field, [0x4E, 0x4E, 0x4E], new_theme.field);
            follow_default(&mut theme.text, [0xE6, 0xE6, 0xE6], new_theme.text);
            let (view, new_view) = (&mut self.viewport, ViewportSettings::default());
            follow_default(&mut view.background, ViewportBackground::Gradient, new_view.background);
            follow_default(&mut view.background_top, [0x42, 0x42, 0x42], new_view.background_top);
        }
        if self.look < 3 {
            // Part Colors was off by default, which hid every texture on a new install.
            follow_default(&mut self.viewport.part_colors, false, true);
        }
        if self.look < 4 {
            // Kaye's own interface, after the one modeled on Maya's.
            let (theme, new_theme) = (&mut self.theme, ThemeSettings::default());
            follow_default(&mut theme.panel, [0x44, 0x44, 0x44], new_theme.panel);
            follow_default(&mut theme.field, [0x5D, 0x5D, 0x5D], new_theme.field);
            follow_default(&mut theme.text, [0xC8, 0xC8, 0xC8], new_theme.text);
        }
        self.look = CURRENT_LOOK;
        self
    }

    /// Losing this isn't worth interrupting anyone over, since the settings still
    /// apply for the current session.
    /// As it goes in the file. Kaye 2.0.0 forgets every setting when it meets a shading it
    /// doesn't know, so there it says Shaded, with the real one beside it.
    fn written(&self) -> Self {
        let mut written = self.clone();
        if written.viewport.shading == Shading::Accustomed {
            (written.viewport.shading, written.viewport.accustomed) = (Shading::Shaded, true);
        }
        written
    }

    pub fn save(&self) {
        let Some(path) = settings_path() else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let mut written = self.written();
        if key_kept_securely() {
            let key = &self.system.roblox_api_key;
            let stored = crate::secrets::load_key().unwrap_or_default() == *key || crate::secrets::save_key(key);
            // If the system won't hold it, the file keeps it, so the key isn't lost.
            if stored {
                written.system.roblox_api_key.clear();
            }
        }
        if let Ok(text) = serde_json::to_string_pretty(&written) {
            let _ = std::fs::write(path, text);
        }
    }
}

/// Whether the API key lives in the system's secure store rather than the settings file.
/// Scripted test runs keep theirs in their own settings file, away from the real key.
pub(crate) fn key_kept_securely() -> bool {
    #[cfg(feature = "devtools")]
    if std::env::var_os("KAYE_SETTINGS").is_some() {
        return false;
    }
    crate::secrets::available()
}

/// A key with its modifiers, stored as text like `Ctrl+Shift+Z`. On a Mac, Ctrl stands for Cmd,
/// so the same settings file works on both.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct KeyCombo {
    pub key: Key,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl KeyCombo {
    pub fn parse(text: &str) -> Option<Self> {
        let (mut ctrl, mut shift, mut alt) = (false, false, false);
        let mut rest = text;
        loop {
            if let Some(after) = rest.strip_prefix("Ctrl+") {
                ctrl = true;
                rest = after;
            } else if let Some(after) = rest.strip_prefix("Shift+") {
                shift = true;
                rest = after;
            } else if let Some(after) = rest.strip_prefix("Alt+") {
                alt = true;
                rest = after;
            } else {
                break;
            }
        }
        Some(Self {
            key: Key::from_name(rest)?,
            ctrl,
            shift,
            alt,
        })
    }

    /// As people here know it: `Cmd+Shift+Z` on a Mac.
    pub fn label(&self) -> String {
        let text = self.to_string();
        if cfg!(target_os = "macos") { text.replace("Ctrl+", "Cmd+").replace("Alt+", "Option+") } else { text }
    }

    /// Whether this is the key pressed. A Mac's delete key is the one Windows calls Backspace,
    /// so there it counts as Delete too.
    pub fn is_key(&self, key: Key) -> bool {
        key == self.key || (cfg!(target_os = "macos") && self.key == Key::Delete && key == Key::Backspace)
    }

    pub fn matches(&self, modifiers: egui::Modifiers) -> bool {
        (modifiers.ctrl || modifiers.command) == self.ctrl && modifiers.shift == self.shift && modifiers.alt == self.alt
    }
}

impl std::fmt::Display for KeyCombo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.ctrl {
            write!(f, "Ctrl+")?;
        }
        if self.shift {
            write!(f, "Shift+")?;
        }
        if self.alt {
            write!(f, "Alt+")?;
        }
        write!(f, "{}", self.key.name())
    }
}

impl From<KeyCombo> for String {
    fn from(combo: KeyCombo) -> String {
        combo.to_string()
    }
}

impl TryFrom<String> for KeyCombo {
    type Error = String;
    fn try_from(text: String) -> Result<Self, String> {
        KeyCombo::parse(&text).ok_or(text)
    }
}

macro_rules! actions {
    ($($variant:ident: $section:literal, $label:literal, $default:literal, $repeats:literal;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        pub enum Action { $($variant,)* }

        impl Action {
            pub const ALL: &[Action] = &[$(Action::$variant,)*];

            pub fn section(self) -> &'static str {
                match self { $(Action::$variant => $section,)* }
            }

            pub fn label(self) -> &'static str {
                match self { $(Action::$variant => $label,)* }
            }

            pub fn default_combo(self) -> KeyCombo {
                let text = match self {
                    // macOS keeps F11 for showing the desktop.
                    Action::Fullscreen if cfg!(target_os = "macos") => "Ctrl+Shift+F",
                    $(Action::$variant => $default,)*
                };
                KeyCombo::parse(text).expect("built-in shortcut is valid")
            }

            /// Whether there's anything for it to do in this version.
            pub fn is_offered(self) -> bool {
                use Action::*;
                crate::LATER || !matches!(self, AddBone | ExtrudeBone | MirrorBones | PaintWeights | SmallerBrush | LargerBrush)
            }

            /// The action a settings file means, or nothing for one this version doesn't have.
            fn named(name: String) -> Option<Self> {
                serde_json::from_value(serde_json::Value::String(name)).ok()
            }

            /// Holding the key keeps triggering this action.
            pub fn repeats(self) -> bool {
                match self { $(Action::$variant => $repeats,)* }
            }
        }
    };
}

actions! {
    Undo: "General", "Undo", "Ctrl+Z", true;
    Redo: "General", "Redo", "Ctrl+Shift+Z", true;
    NewProject: "General", "New", "Ctrl+N", false;
    OpenProject: "General", "Open Project", "Ctrl+O", false;
    Save: "General", "Save", "Ctrl+S", false;
    SaveAs: "General", "Save As", "Ctrl+Shift+S", false;
    Import: "General", "Import Rig", "Ctrl+I", false;
    Preferences: "General", "Preferences", "Ctrl+Comma", false;
    Deselect: "General", "Deselect All", "Alt+A", false;
    AddCamera: "General", "Add Camera", "Shift+A", false;
    Delete: "General", "Delete", "Delete", false;
    CopyPose: "Posing", "Copy Pose, Keys", "Ctrl+C", false;
    PastePose: "Posing", "Paste Pose, Keys", "Ctrl+V", false;
    PasteMirrored: "Posing", "Paste Mirrored", "Ctrl+Shift+V", false;
    MirrorPose: "Posing", "Mirror Pose, Keys", "Ctrl+M", false;
    ToolSelect: "Tools", "Select Tool", "Q", false;
    ToolMove: "Tools", "Move Tool", "W", false;
    ToolRotate: "Tools", "Rotate Tool", "E", false;
    ToolScale: "Tools", "Scale Tool", "T", false;
    Grab: "Posing", "Grab", "G", false;
    Rotate: "Posing", "Rotate, Free Rotate", "R", false;
    Scale: "Posing", "Scale", "S", false;
    AxisX: "Posing", "Lock X", "X", false;
    AxisY: "Posing", "Lock Y", "Y", false;
    AxisZ: "Posing", "Lock Z", "Z", false;
    Confirm: "Posing", "Confirm", "Enter", false;
    Cancel: "Posing", "Cancel", "Escape", false;
    ClearPosition: "Posing", "Clear Position", "Alt+G", false;
    ClearRotation: "Posing", "Clear Rotation", "Alt+R", false;
    PlayPause: "Animation", "Play, Pause", "Space", false;
    FrameBack: "Animation", "Previous Frame", "ArrowLeft", true;
    FrameForward: "Animation", "Next Frame", "ArrowRight", true;
    JumpStart: "Animation", "Jump to Start", "Shift+ArrowLeft", false;
    JumpEnd: "Animation", "Jump to End", "Shift+ArrowRight", false;
    PrevKey: "Animation", "Previous Keyframe", "ArrowDown", true;
    NextKey: "Animation", "Next Keyframe", "ArrowUp", true;
    InsertKey: "Animation", "Insert Keyframe", "I", false;
    DeleteKey: "Animation", "Delete Keyframe", "Alt+I", false;
    DeleteSelectedKeys: "Animation", "Delete Selected Keys", "X", false;
    DuplicateKeys: "Animation", "Duplicate Selected Keys", "Shift+D", false;
    ScaleKeys: "Animation", "Scale Selected Keys", "S", false;
    KeyType: "Animation", "Key Type", "R", false;
    Breakdown: "Animation", "Breakdown", "Shift+E", false;
    InsertFrames: "Animation", "Insert Frames", "F5", false;
    RemoveFrames: "Animation", "Remove Frames", "Shift+F5", false;
    MarkPreview: "Animation", "Set Preview Range", "P", false;
    PreviewSelected: "Animation", "Preview Selected Keys", "Ctrl+Alt+P", false;
    ClearPreview: "Animation", "Clear Preview Range", "Alt+P", false;
    AddMarker: "Animation", "Add Marker", "M", false;
    AddOnionSkin: "Animation", "Add Onion Skin", "Shift+O", false;
    DeleteOnionSkin: "Animation", "Delete Onion Skin", "Alt+O", false;
    FrameSelected: "View", "Frame Selected", "F", false;
    FrameAll: "View", "Frame All", "Home", false;
    ToggleShading: "View", "Studio, Shaded", "Shift+Z", false;
    ToggleOrtho: "View", "Orthographic", "5", false;
    ViewFront: "View", "Front View", "1", false;
    ViewBack: "View", "Back View", "Ctrl+1", false;
    ViewRight: "View", "Right View", "3", false;
    ViewLeft: "View", "Left View", "Ctrl+3", false;
    ViewTop: "View", "Top View", "7", false;
    ViewBottom: "View", "Bottom View", "Ctrl+7", false;
    CameraView: "View", "Camera View", "0", false;
    CameraPreview: "View", "Camera Preview", "Ctrl+0", false;
    Fullscreen: "View", "Fullscreen", "F11", false;
    ToggleSnap: "View", "Snapping", "Shift+Tab", false;
    Graph3d: "View", "3D Graph", "Shift+G", false;
    FlyForward: "WASD Camera", "Forward", "W", false;
    FlyBack: "WASD Camera", "Back", "S", false;
    FlyLeft: "WASD Camera", "Left", "A", false;
    FlyRight: "WASD Camera", "Right", "D", false;
    FlyUp: "WASD Camera", "Up", "E", false;
    FlyDown: "WASD Camera", "Down", "Q", false;
    JoinParts: "Rigging", "Join Parts", "Enter", false;
    AddAttachment: "Rigging", "Add Attachment", "Shift+T", false;
    AddBone: "Rigging", "Add Bone", "B", false;
    ExtrudeBone: "Rigging", "Extrude Bone", "E", false;
    MirrorBones: "Rigging", "Mirror Bones", "Ctrl+M", false;
    PaintWeights: "Rigging", "Paint Weights", "P", false;
    SmallerBrush: "Rigging", "Smaller Brush", "OpenBracket", true;
    LargerBrush: "Rigging", "Larger Brush", "CloseBracket", true;
}

/// Only stores what someone changed. Everything else follows the defaults.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(transparent)]
pub struct KeyMap(pub BTreeMap<Action, KeyCombo>);

/// Shortcuts this version doesn't have are skipped, since one of those would lose every other
/// setting along with it.
impl<'de> Deserialize<'de> for KeyMap {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let saved = BTreeMap::<String, serde_json::Value>::deserialize(from)?;
        let known = |(action, combo): (String, serde_json::Value)| Some((Action::named(action)?, serde_json::from_value::<KeyCombo>(combo).ok()?));
        Ok(Self(saved.into_iter().filter_map(known).collect()))
    }
}

impl KeyMap {
    pub fn get(&self, action: Action) -> KeyCombo {
        self.0.get(&action).copied().unwrap_or_else(|| action.default_combo())
    }

    pub fn set(&mut self, action: Action, combo: KeyCombo) {
        if combo == action.default_combo() {
            self.0.remove(&action);
        } else {
            self.0.insert(action, combo);
        }
    }

    /// Whether another action in a group active at the same time uses this combo.
    /// Posing keys only run during a drag, and everything else only outside one,
    /// so `X` can mean both Lock X and Delete Keys without clashing. In the same way
    /// `R` is Key Type over the timeline and Rotate over the 3D view, `S` scales keys or
    /// what's in the 3D view, whichever was picked last, and flying only listens
    /// while the right mouse button is held, when nothing else does. What the Rigging tab has
    /// is never up at the same time as the timeline, and `E` there extrudes a picked bone and
    /// is the Rotate Tool otherwise.
    pub fn conflicts(&self, action: Action) -> bool {
        let combo = self.get(action);
        let modal = |a: Action| matches!(a, Action::AxisX | Action::AxisY | Action::AxisZ | Action::Confirm);
        let apart = |a: Action, b: Action| {
            (a == Action::KeyType && matches!(b, Action::Grab | Action::Rotate | Action::Scale)) || (a == Action::ScaleKeys && b == Action::Scale)
                || (a.section() == Action::JoinParts.section() && (b.section() == Action::MarkPreview.section() || b == Action::MirrorPose))
                || (a == Action::ExtrudeBone && b == Action::ToolRotate)
        };
        let flying = |a: Action| a.section() == Action::FlyForward.section();
        Action::ALL
            .iter()
            .any(|other| *other != action && other.is_offered() && action.is_offered() && flying(*other) == flying(action) && self.get(*other) == combo && modal(*other) == modal(action) && !apart(action, *other) && !apart(*other, action))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shortcut_from_another_version_loses_only_itself() {
        let saved = r#"{"interface":{"ui_scale":1.5},"keys":{"FootLock":"K","InsertKey":"Shift+K","Undo":"Nonsense"}}"#;
        let loaded: Settings = serde_json::from_str(saved).unwrap();
        assert_eq!(loaded.interface.ui_scale, 1.5);
        assert_eq!(loaded.keys.0.keys().copied().collect::<Vec<_>>(), [Action::InsertKey]);
        assert_eq!(loaded.keys.get(Action::InsertKey).to_string(), "Shift+K");
        assert_eq!(serde_json::from_str::<Settings>(&serde_json::to_string(&loaded).unwrap()).unwrap(), loaded);
    }

    #[test]
    fn every_default_shortcut_parses_and_round_trips() {
        for action in Action::ALL {
            let combo = action.default_combo();
            assert_eq!(KeyCombo::parse(&combo.to_string()), Some(combo), "{action:?}");
        }
    }

    #[test]
    fn default_shortcuts_have_no_conflicts() {
        let keys = KeyMap::default();
        for action in Action::ALL {
            assert!(!keys.conflicts(*action), "{action:?} conflicts");
        }
    }

    #[test]
    fn flying_shares_its_keys_only_with_what_waits_for_it() {
        let mut keys = KeyMap::default();
        keys.set(Action::FlyUp, KeyCombo::parse("W").unwrap());
        assert!(keys.conflicts(Action::FlyUp) && keys.conflicts(Action::FlyForward));
        assert!(!keys.conflicts(Action::ToolMove));
        keys.set(Action::AddBone, KeyCombo::parse("W").unwrap());
        assert_eq!(keys.conflicts(Action::AddBone), crate::LATER, "tools work in the Rigging tab too");
        let nav = Settings::default().navigation;
        assert!(nav.auto_ortho && !nav.fly, "Auto Orthographic starts on, and flying off");
    }

    #[test]
    fn rebinding_is_saved_and_detects_conflicts() {
        let mut settings = Settings::default();
        settings.keys.set(Action::Grab, KeyCombo::parse("Ctrl+T").unwrap());
        settings.keys.set(Action::ToolSelect, KeyCombo::parse("R").unwrap());
        assert!(settings.keys.conflicts(Action::Rotate));
        assert!(settings.keys.conflicts(Action::ToolSelect));

        let text = serde_json::to_string(&settings).unwrap();
        let loaded: Settings = serde_json::from_str(&text).unwrap();
        assert_eq!(loaded, settings);
        assert_eq!(loaded.keys.get(Action::Grab).to_string(), "Ctrl+T");

        settings.keys.set(Action::Grab, Action::Grab.default_combo());
        assert!(!settings.keys.0.contains_key(&Action::Grab), "defaults aren't stored");
    }

    #[test]
    fn an_older_kaye_can_read_what_accustomed_leaves() {
        let mut settings = Settings::default();
        settings.viewport.shading = Shading::Accustomed;
        let text = serde_json::to_string(&settings.written()).unwrap();
        assert!(!text.contains("Accustomed") && text.contains(r#""shading":"Shaded""#));
        assert_eq!(serde_json::from_str::<Settings>(&text).unwrap().upgraded().viewport, settings.viewport);
        assert!(!serde_json::to_string(&Settings::default().written()).unwrap().contains("accustomed"));
    }

    #[test]
    fn missing_or_old_settings_fall_back_to_defaults() {
        let partial: Settings = serde_json::from_str(r#"{"interface":{"ui_scale":1.5},"unknown":1}"#).unwrap();
        assert_eq!(partial.interface.ui_scale, 1.5);
        assert!(partial.interface.tooltips);
        assert_eq!(partial.viewport, ViewportSettings::default());
    }

    #[test]
    fn an_older_file_moves_to_the_new_look_and_keeps_chosen_colors() {
        let old = r#"{"look":3,"interface":{"shelf_tab":"View"},"theme":{"accent":[243,107,112],"panel":[68,68,68],"field":[93,93,93],"text":[10,20,30]}}"#;
        let settings = serde_json::from_str::<Settings>(old).unwrap().upgraded();
        let new = ThemeSettings::default();
        assert_eq!((settings.theme.panel, settings.theme.field), (new.panel, new.field), "these were only ever the defaults");
        assert_eq!(settings.theme.text, [10, 20, 30], "this was picked");
        assert_eq!(settings.look, CURRENT_LOOK);
    }

    #[test]
    fn shortcuts_read_the_way_each_system_writes_them() {
        let label = |text: &str| KeyCombo::parse(text).unwrap().label();
        if cfg!(target_os = "macos") {
            assert_eq!(label("Ctrl+Shift+Z"), "Cmd+Shift+Z");
            assert_eq!(label("Ctrl+Alt+P"), "Cmd+Option+P");
        } else {
            assert_eq!(label("Ctrl+Shift+Z"), "Ctrl+Shift+Z");
            assert_eq!(label("Ctrl+Alt+P"), "Ctrl+Alt+P");
        }
        let delete = Action::Delete.default_combo();
        assert!(delete.is_key(Key::Delete));
        assert_eq!(delete.is_key(Key::Backspace), cfg!(target_os = "macos"));
        assert!(!Action::Grab.default_combo().is_key(Key::Backspace));
    }

    #[test]
    fn modifiers_must_match_exactly() {
        let combo = KeyCombo::parse("Shift+D").unwrap();
        assert!(combo.matches(egui::Modifiers::SHIFT));
        assert!(!combo.matches(egui::Modifiers::NONE));
        assert!(!combo.matches(egui::Modifiers::SHIFT | egui::Modifiers::CTRL));
    }
}
