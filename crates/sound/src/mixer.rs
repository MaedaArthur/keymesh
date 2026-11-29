//! Voices and the mixer that sums them. Shared by the realtime engine and the
//! lab, so what you hear in a rendered WAV is what the app plays.
//!
//! Each voice is a key's click. Clicks play directly and also excite the one
//! shared body. Nothing here allocates after construction: safe for the
//! audio callback.

use std::sync::Arc;

use crate::body::Body;
use crate::dsp::{Biquad, db_to_gain, hermite};
use crate::pack::{SampleBank, SampleId};

/// Everything needed to start one voice.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoiceSpec {
    pub sample: SampleId,
    /// Playback speed: 1.0 plays the click at its own pitch.
    pub rate: f32,
    /// Click level at the output.
    pub gain: f32,
    /// Click level into the shared body.
    pub body: f32,
    pub shelf_db: f32,
    pub transient_db: f32,
    /// Key travel: the click starts this late, after the travel noise.
    pub delay_ms: f32,
    /// Level of the travel noise (keycap sliding down the stem); 0 = none.
    pub approach: f32,
    /// Start this far into the click (keeps single-take repeats distinct).
    pub offset_ms: f32,
    /// Fraction of the click to play, faded at the cut (partial strokes).
    pub length: f32,
    /// Click level per ear, from where the key sits (1.0 = full).
    pub left: f32,
    pub right: f32,
}

pub const SHELF_HZ: f32 = 3000.0;
const TRANSIENT_MS: f32 = 5.0;
const TRANSIENT_FADE_MS: f32 = 3.0;
const CUT_FADE_MS: f32 = 3.0;
const APPROACH_HZ: f32 = 4500.0;
/// The travel noise keeps going this long under the click, fading out.
const APPROACH_OVERLAP_MS: f32 = 2.0;
const BLOCK: usize = 1024;

struct Voice {
    sample: SampleId,
    pos: f64,
    step: f64,
    end: f64,
    cut_fade: f64,
    left: f32,
    right: f32,
    body: f32,
    shelf: Biquad,
    transient_gain: f32,
    /// Frames since the voice started (travel included).
    frame: u32,
    delay_frames: u32,
    transient_frames: u32,
    fade_frames: u32,
    approach: f32,
    approach_overlap: u32,
    noise: u32,
    noise_filter: Biquad,
}

impl Voice {
    fn new(spec: &VoiceSpec, bank: &SampleBank, out_rate: u32, seed: u32) -> Self {
        let sample_rate = bank.rate(spec.sample) as f64;
        let len = bank.data(spec.sample).len() as f64;
        let out = out_rate as f32;
        let ms = |v: f32| (out * v / 1000.0).max(0.0) as u32;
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
            body: spec.body,
            shelf: Biquad::high_shelf(out, SHELF_HZ, spec.shelf_db),
            transient_gain: db_to_gain(spec.transient_db),
            frame: 0,
            delay_frames: ms(spec.delay_ms),
            transient_frames: ms(TRANSIENT_MS),
            fade_frames: ms(TRANSIENT_FADE_MS).max(1),
            approach: spec.approach,
            approach_overlap: ms(APPROACH_OVERLAP_MS).max(1),
            noise: seed | 1,
            noise_filter: Biquad::band_pass(out, APPROACH_HZ, 0.8),
        }
    }

    /// Adds the click into `left`/`right` and `excite`. Returns false once finished.
    fn mix_into(&mut self, bank: &SampleBank, left: &mut [f32], right: &mut [f32], excite: &mut [f32]) -> bool {
        let data = bank.data(self.sample);
        for ((l, r), e) in left.iter_mut().zip(right.iter_mut()).zip(excite.iter_mut()) {
            let travel = self.approach_level();
            if travel > 0.0 {
                let noise = self.next_noise() * travel;
                *l += noise;
                *r += noise;
            }
            if self.frame < self.delay_frames {
                self.frame += 1;
                continue;
            }
            if self.pos < self.end {
                let since = self.frame - self.delay_frames;
                let env = if since < self.transient_frames {
                    self.transient_gain
                } else {
                    let t = ((since - self.transient_frames) as f32 / self.fade_frames as f32).min(1.0);
                    self.transient_gain + (1.0 - self.transient_gain) * t
                };
                let cut =
                    if self.cut_fade > 0.0 { ((self.end - self.pos) / self.cut_fade).min(1.0) as f32 } else { 1.0 };
                let x = self.shelf.process(hermite(data, self.pos)) * env * cut;
                *l += x * self.left;
                *r += x * self.right;
                *e += x * self.body;
                self.pos += self.step;
            } else if travel <= 0.0 {
                return false;
            }
            self.frame = self.frame.saturating_add(1);
        }
        true
    }

    /// Rises over the travel, then fades out under the click.
    fn approach_level(&self) -> f32 {
        if self.approach <= 0.0 || self.delay_frames == 0 {
            return 0.0;
        }
        if self.frame < self.delay_frames {
            let t = self.frame as f32 / self.delay_frames as f32;
            self.approach * t * t
        } else {
            let after = (self.frame - self.delay_frames) as f32 / self.approach_overlap as f32;
            self.approach * (1.0 - after).max(0.0)
        }
    }

    fn next_noise(&mut self) -> f32 {
        // xorshift32
        self.noise ^= self.noise << 13;
        self.noise ^= self.noise >> 17;
        self.noise ^= self.noise << 5;
        let white = self.noise as f32 / u32::MAX as f32 * 2.0 - 1.0;
        self.noise_filter.process(white)
    }
}

pub struct Mixer {
    bank: Arc<SampleBank>,
    out_rate: u32,
    voices: Vec<Voice>,
    capacity: usize,
    master: f32,
    body: Body,
    excite: Vec<f32>,
    /// Second channel when rendering mono.
    spare: Vec<f32>,
    started: u32,
}

impl Mixer {
    pub fn new(bank: Arc<SampleBank>, out_rate: u32, capacity: usize) -> Self {
        let body = Body::new(bank.body(), out_rate);
        Mixer {
            bank,
            out_rate,
            voices: Vec::with_capacity(capacity),
            capacity,
            master: 1.0,
            body,
            excite: vec![0.0; BLOCK],
            spare: vec![0.0; BLOCK],
            started: 0,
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
        if spec.sample.0 as usize >= self.bank.len() {
            return;
        }
        if self.voices.len() == self.capacity {
            self.voices.remove(0);
        }
        self.started = self.started.wrapping_add(0x9E37_79B9);
        self.voices.push(Voice::new(spec, &self.bank, self.out_rate, self.started));
    }

    /// Overwrites `left` and `right` (same length) with the clicks, placed
    /// where their keys sit, plus the shared body in the center.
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
        let excite = &mut self.excite[..left.len()];
        excite.fill(0.0);
        let bank = &self.bank;
        self.voices.retain_mut(|v| v.mix_into(bank, left, right, excite));
        for ((l, r), &e) in left.iter_mut().zip(right.iter_mut()).zip(excite.iter()) {
            let body = self.body.process(e);
            *l = (*l + body) * self.master;
            *r = (*r + body) * self.master;
        }
    }
}
