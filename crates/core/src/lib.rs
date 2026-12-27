//! Mesin audio tanpa GUI.
pub mod automation;
pub mod clip;
pub mod decode;
pub mod drums;
pub mod editor;
pub mod engine;
pub mod file;
pub mod midi;
pub mod mixer;
pub mod peaks;
pub mod plugin;
pub mod project;
pub mod resample;
pub mod synth;
pub mod wav;

pub use clip::{Clip, Frames};
pub use editor::Editor;
pub use engine::{Engine, Mode};
pub use project::Project;

#[cfg(test)]
mod plugin_tests;
