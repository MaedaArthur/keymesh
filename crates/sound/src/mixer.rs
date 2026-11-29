//! Voices and the mixer that sums them. Shared by the realtime engine and the
//! lab, so what you hear in a rendered WAV is what the app plays.
//!
//! Nothing here allocates after construction: safe for the audio callback.

use std::sync::Arc;

use crate::dsp::{Biquad, db_to_gain, hermite};
use crate::pack::{SampleBank, SampleId};

/// Everything needed to start one voice.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoiceSpec {
    pub sample: SampleId,
    /// Playback speed: 1.0 plays the sample at its own pitch.
    pub rate: f32,
    pub gain: f32,
    pub shelf_db: f32,
    pub transient_db: f32,
    /// Start this far into the sample (keeps single-take repeats distinct).
    pub offset_ms: f32,
    /// Fraction of the sample to play, faded at the cut (partial strokes).
    pub length: f32,
    /// Level per ear, from where the key sits (1.0 = full).
    pub left: f32,
    pub right: f32,
}

pub const SHELF_HZ: f32 = 3000.0;
const TRANSIENT_MS: f32 = 5.0;
const TRANSIENT_FADE_MS: f32 = 3.0;
const CUT_FADE_MS: f32 = 3.0;
const BLOCK: usize = 1024;

struct Voice {
    sample: SampleId,
    pos: f64,
    step: f64,
    end: f64,
    cut_fade: f64,
    left: f32,
    right: f32,
    shelf: Biquad,
    transient_gain: f32,
    frame: u32,
    transient_frames: u32,
    fade_frames: u32,
    /// Output frames of silence before the voice starts (sample-accurate timing).
    wait: u32,
}

impl Voice {
    fn new(spec: &VoiceSpec, bank: &SampleBank, out_rate: u32, wait: u32) -> Self {
        let sample_rate = bank.rate(spec.sample) as f64;
        let len = bank.data(spec.sample).len() as f64;
        let out = out_rate as f32;
        let start = (spec.offset_ms as f64 / 1000.0 * sample_rate).min(len * 0.5);
        let end = start + (len - start) * spec.length.clamp(0.05, 1.0) as f64;
        Voice {
            sample: spec.sample,
            pos: start,
            step: spec.rate as f64 * sample_rate / out_rate as f64,
            end,
            cut_fade: if end < len { CUT_FADE_MS as f64 / 1000.0 * sample_rate } else { 0.0 },
            left: spec.gain * spec.left,
            right: spec.gain * spec.right,
            shelf: Biquad::high_shelf(out, SHELF_HZ, spec.shelf_db),
            transient_gain: db_to_gain(spec.transient_db),
            frame: 0,
            transient_frames: (out * TRANSIENT_MS / 1000.0) as u32,
            fade_frames: (out * TRANSIENT_FADE_MS / 1000.0).max(1.0) as u32,
            wait,
        }
    }

    /// Adds into `left`/`right`. Returns false once the sample has run out.
    fn mix_into(&mut self, bank: &SampleBank, left: &mut [f32], right: &mut [f32]) -> bool {
        let data = bank.data(self.sample);
        let skip = (self.wait as usize).min(left.len());
        self.wait -= skip as u32;
        for (l, r) in left[skip..].iter_mut().zip(right[skip..].iter_mut()) {
            if self.pos >= self.end {
                return false;
            }
            let env = if self.frame < self.transient_frames {
                self.transient_gain
            } else {
                let t = ((self.frame - self.transient_frames) as f32 / self.fade_frames as f32).min(1.0);
                self.transient_gain + (1.0 - self.transient_gain) * t
            };
            let cut = if self.cut_fade > 0.0 { ((self.end - self.pos) / self.cut_fade).min(1.0) as f32 } else { 1.0 };
            let x = self.shelf.process(hermite(data, self.pos)) * env * cut;
            *l += x * self.left;
            *r += x * self.right;
            self.pos += self.step;
            self.frame = self.frame.saturating_add(1);
        }
        true
    }
}

pub struct Mixer {
    bank: Arc<SampleBank>,
    out_rate: u32,
    voices: Vec<Voice>,
    capacity: usize,
    master: f32,
    /// Second channel when rendering mono.
    spare: Vec<f32>,
}

impl Mixer {
    pub fn new(bank: Arc<SampleBank>, out_rate: u32, capacity: usize) -> Self {
        Mixer {
            bank,
            out_rate,
            voices: Vec::with_capacity(capacity),
            capacity,
            master: 1.0,
            spare: vec![0.0; BLOCK],
        }
    }

    pub fn set_master(&mut self, gain: f32) {
        self.master = gain;
    }

    pub fn active(&self) -> usize {
        self.voices.len()
    }

    /// Starts a voice; when full, the oldest one is dropped to make room.
    pub fn start(&mut self, spec: &VoiceSpec) {
        self.start_after(spec, 0);
    }

    /// Starts a voice `frames` output frames into the next render, so a
    /// stroke can land exactly where its timing puts it inside a buffer.
    pub fn start_after(&mut self, spec: &VoiceSpec, frames: u32) {
        if spec.sample.0 as usize >= self.bank.len() {
            return;
        }
        if self.voices.len() == self.capacity {
            self.voices.remove(0);
        }
        self.voices.push(Voice::new(spec, &self.bank, self.out_rate, frames));
    }

    /// Overwrites `left` and `right` (same length) with every voice, placed
    /// where its key sits.
    pub fn render_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.chunks_mut(BLOCK).zip(right.chunks_mut(BLOCK)) {
            self.render_block(l, r);
        }
    }

    /// Overwrites `out` with both ears mixed down.
    pub fn render(&mut self, out: &mut [f32]) {
        for chunk in out.chunks_mut(BLOCK) {
            let mut spare = std::mem::take(&mut self.spare);
            let r = &mut spare[..chunk.len()];
            self.render_block(chunk, r);
            for (o, &x) in chunk.iter_mut().zip(r.iter()) {
                *o = (*o + x) * 0.5;
            }
            self.spare = spare;
        }
    }

    fn render_block(&mut self, left: &mut [f32], right: &mut [f32]) {
        left.fill(0.0);
        right.fill(0.0);
        let bank = &self.bank;
        self.voices.retain_mut(|v| v.mix_into(bank, left, right));
        if self.master != 1.0 {
            for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                *l *= self.master;
                *r *= self.master;
            }
        }
    }
}
