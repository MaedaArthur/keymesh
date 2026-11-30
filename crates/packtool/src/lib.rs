//! The pack tools: everything that turns recorded audio into a keymesh pack
//! (or measures one), in-process, with no ffmpeg or Python.
//!
//! - [`import`]: a Mechvibes sprite + `config.json` becomes a pack.
//! - [`room`]: a diffuse, note-free reverb tail for softened packs.
//! - [`slice`]: plain recordings of single keystrokes become a pack.
//! - [`voice`]: re-voices a pack toward reference audio with a gentle EQ.
//! - [`analyze`]: descriptors and "glassy tail" metrics used to validate sound.
//! - [`audio`] and [`dsp`]: decoding, resampling, WAV I/O and the shared math.
//!
//! Signals are `f64` mono at [`audio::RATE`] unless a function says otherwise.

pub mod analyze;
pub mod audio;
pub mod dsp;
pub mod import;
pub mod room;
pub mod slice;
pub mod voice;
