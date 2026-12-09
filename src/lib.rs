//! MeloTune v1.4.0 core library: analysis, editing model and rendering.
//! The GUI lives in the binary (`melotune_v1.4.0.rs`); everything here is headless.

pub mod analysis;
pub mod demo;
pub mod dsp;
pub mod input;
pub mod live;
pub mod macros;
pub mod midi;
pub mod model;
pub mod music;
pub mod progress;
pub mod project;
pub mod recovery;
pub mod render;
pub mod ring;
pub mod shortcuts;
pub mod wav;

pub const VERSION: &str = "1.4.0";
pub const APP_NAME: &str = "MeloTune";
