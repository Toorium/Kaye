//! Kaye: a Blender-style animation tool built only for Roblox rigs.

/// Whether to offer what's kept back for a later update: particles, Beams and Trails, rigs from
/// other programs, and making bones and painting weights in the Rigging tab. A project that has
/// any of it already still opens, plays and exports with it. `--features later` turns it on.
pub const LATER: bool = cfg!(feature = "later");

pub mod accustomed;
pub mod animation;
pub mod app;
pub mod assets;
#[cfg(windows)]
pub mod association;
pub mod breakdown;
pub mod camera;
pub mod camera_effects;
pub mod clothing;
pub mod curve_animations;
pub mod dragdrop;
pub mod duplicate;
pub mod dynamics;
mod effect_export;
pub mod effects;
#[cfg(feature = "devtools")]
pub mod devscript;
pub mod export;
pub mod gizmo;
pub mod history;
pub mod import;
pub mod instances;
pub mod library;
pub mod lighting;
#[cfg(target_os = "macos")]
pub mod mac;
pub mod materials;
pub mod math;
pub mod mcp;
pub mod media;
pub mod models;
pub mod modifiers;
pub mod movers;
pub mod onion;
pub mod plugins;
pub mod posing;
pub mod project;
pub mod props;
pub mod livesync;
pub mod login;
pub mod publish;
mod ragdoll;
pub mod reference;
pub mod rigging;
pub mod rbxmesh;
pub mod render;
pub mod replace;
pub mod retarget;
pub mod retime;
pub mod scale;
pub mod scene;
pub mod secrets;
pub mod sequences;
pub mod settings;
pub mod shake;
pub mod simplify;
pub mod skeleton;
pub mod sound;
pub mod spring;
pub mod strip;
pub mod templates;
pub mod update;
pub mod video;
pub mod walk;
pub mod weights;
