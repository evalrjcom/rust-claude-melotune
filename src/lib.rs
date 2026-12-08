//! MeloTune v1.0.1 core library: analysis, editing model and rendering.
//! The GUI lives in the binary (`melotune_v1.0.1.rs`); everything here is headless.

pub mod analysis;
pub mod demo;
pub mod dsp;
pub mod macros;
pub mod midi;
pub mod model;
pub mod music;
pub mod project;
pub mod render;
pub mod wav;

pub const VERSION: &str = "1.0.1";
pub const APP_NAME: &str = "MeloTune";
