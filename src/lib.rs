//! Kaye: a Blender-style animation tool built only for Roblox rigs.

pub mod animation;
pub mod app;
pub mod assets;
#[cfg(windows)]
pub mod association;
pub mod breakdown;
pub mod camera;
pub mod clothing;
pub mod curve_animations;
pub mod dragdrop;
pub mod dynamics;
#[cfg(feature = "devtools")]
pub mod devscript;
pub mod export;
pub mod gizmo;
pub mod history;
pub mod import;
pub mod library;
pub mod materials;
pub mod math;
pub mod mcp;
pub mod media;
pub mod modifiers;
pub mod onion;
pub mod plugins;
pub mod posing;
pub mod project;
mod ragdoll;
pub mod reference;
pub mod rigging;
pub mod rbxmesh;
pub mod render;
pub mod replace;
pub mod retarget;
pub mod retime;
pub mod scene;
pub mod secrets;
pub mod sequences;
pub mod settings;
pub mod shake;
pub mod sound;
pub mod spring;
pub mod strip;
pub mod templates;
pub mod update;
