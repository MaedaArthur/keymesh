//! Sound sources and the voice mixer.

mod body;
pub mod dsp;
mod mixer;
mod pack;

pub use body::{Body, BodyModel, Mode, analyze as analyze_body};
pub use mixer::{Mixer, SHELF_HZ, VoiceSpec};
pub use pack::{PackError, SampleBank, SampleId, SamplePack, SoundSource, ToneConfig};
