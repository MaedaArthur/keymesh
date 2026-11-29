//! The keyboard's body: one bank of resonant modes (case, plate) shared by
//! every key. Strokes don't play their own tails — they excite this.

use std::f32::consts::PI;

use serde::{Deserialize, Serialize};

use crate::dsp::Biquad;

/// One resonance: frequency, time to decay by 60 dB, relative gain.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Mode {
    pub freq: f32,
    pub t60: f32,
    pub gain: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BodyModel {
    pub modes: Vec<Mode>,
    /// Output scale, calibrated so one stroke matches its recording.
    pub level: f32,
    /// Typical body peak for one normal stroke; the energy cap's reference.
    pub reference: f32,
}

const MIN_T60: f32 = 0.015;
const MAX_T60: f32 = 1.0;
/// Longest decay the analysis will believe from short recordings.
const MAX_ANALYZED_T60: f32 = 0.3;
/// Below this, short recordings show mic rumble more than the case.
const LOWEST_MODE_HZ: f32 = 150.0;
/// Above this a keyboard case doesn't ring as a tone; high modes made every
/// stroke sound like struck glass.
const HIGHEST_MODE_HZ: f32 = 1200.0;
/// Widest a resonance may be: a damped case, not a bell. Also bounds decay:
/// at 1 kHz a Q of 10 rings for ~22 ms.
const MAX_Q: f32 = 10.0;

/// Longest decay a mode at `freq` may have under `MAX_Q`.
fn max_t60(freq: f32) -> f32 {
    MAX_Q * 1000f32.ln() / (PI * freq.max(1.0))
}

impl BodyModel {
    /// Tuned copy: `tune` scales frequencies, `decay` scales decay times,
    /// `level` scales output.
    pub fn adjusted(&self, tune: f32, decay: f32, level: f32) -> BodyModel {
        BodyModel {
            modes: self
                .modes
                .iter()
                .map(|m| Mode { freq: m.freq * tune, t60: (m.t60 * decay).clamp(MIN_T60, MAX_T60), gain: m.gain })
                .collect(),
            level: self.level * level,
            reference: self.reference * level,
        }
    }

    pub fn fallback() -> BodyModel {
        BodyModel {
            modes: vec![
                Mode { freq: 190.0, t60: 0.09, gain: 1.0 },
                Mode { freq: 430.0, t60: 0.05, gain: 0.7 },
                Mode { freq: 950.0, t60: 0.02, gain: 0.4 },
            ],
            level: 1.0,
            reference: 0.1,
        }
    }
}

/// The running resonator. No allocation after construction.
pub struct Body {
    filters: Vec<(Biquad, f32)>,
    level: f32,
    reference: f32,
    envelope: f32,
    envelope_fall: f32,
}

impl Body {
    pub fn new(model: &BodyModel, rate: u32) -> Body {
        let r = rate as f32;
        let filters = model
            .modes
            .iter()
            .filter(|m| m.freq > 20.0 && m.freq < r * 0.45)
            .map(|m| {
                // A resonance decaying 60 dB in t60 has Q = π·f·t60 / ln(1000).
                let q = (PI * m.freq * m.t60 / 1000f32.ln()).clamp(0.5, MAX_Q);
                (Biquad::band_pass(r, m.freq, q), m.gain)
            })
            .collect();
        Body {
            filters,
            level: model.level,
            reference: model.reference.max(1e-6),
            envelope: 0.0,
            envelope_fall: (-1.0 / (0.02 * r)).exp(),
        }
    }

    /// One sample: takes the summed excitation, returns the body's output.
    /// Excitation is softened as the body is already ringing hard, so a
    /// burst can't build into a wall.
    #[inline]
    pub fn process(&mut self, excitation: f32) -> f32 {
        let load = (self.envelope / self.reference - 0.5).max(0.0);
        let x = excitation / (1.0 + load);
        let mut y = 0.0;
        for (f, g) in &mut self.filters {
            y += f.process(x) * *g;
        }
        y *= self.level;
        self.envelope = y.abs().max(self.envelope * self.envelope_fall);
        y
    }
}

/// Finds the body's modes from recordings: the tail after the hit of each
/// sample (`(data, rate, tail_start)`).
pub fn analyze(tails: &[(&[f32], u32, usize)]) -> Vec<Mode> {
    let octaves = (HIGHEST_MODE_HZ / LOWEST_MODE_HZ).log2();
    let freqs: Vec<f32> =
        (0..=(octaves * 48.0) as usize).map(|i| LOWEST_MODE_HZ * 2f32.powf(i as f32 / 48.0)).collect();
    let mut power = vec![0.0f32; freqs.len()];
    let mut used = 0;
    for &(data, rate, start) in tails {
        let tail = &data[start.min(data.len())..];
        if tail.len() < (rate as usize / 100) {
            continue; // under 10 ms: nothing to learn
        }
        used += 1;
        let n = tail.len() as f32;
        for (k, &f) in freqs.iter().enumerate() {
            if f >= rate as f32 * 0.45 {
                continue;
            }
            let w = 2.0 * PI * f / rate as f32;
            let (mut re, mut im) = (0.0f32, 0.0f32);
            for (i, &x) in tail.iter().enumerate() {
                let hann = 0.5 - 0.5 * (2.0 * PI * i as f32 / n).cos();
                let (s, c) = (w * i as f32).sin_cos();
                re += x * hann * c;
                im -= x * hann * s;
            }
            power[k] += re * re + im * im;
        }
    }
    if used == 0 {
        return BodyModel::fallback().modes;
    }

    // Strongest local maxima, at least 1/6 octave apart, within 30 dB of the top.
    let mut peaks: Vec<usize> = (1..power.len() - 1)
        .filter(|&k| power[k] > power[k - 1] && power[k] >= power[k + 1])
        .collect();
    peaks.sort_by(|&a, &b| power[b].total_cmp(&power[a]));
    let top = power[*peaks.first().unwrap_or(&0)].max(1e-20);
    let mut chosen: Vec<usize> = Vec::new();
    for k in peaks {
        if chosen.len() == 5 || power[k] < top * 1e-3 {
            break;
        }
        if chosen.iter().all(|&c| (k as i32 - c as i32).abs() >= 8) {
            chosen.push(k);
        }
    }
    chosen.sort();

    // The tail's overall decay: the fallback, and a ceiling for each mode.
    let broadband: Vec<f32> =
        tails.iter().filter_map(|&(data, rate, start)| fit_t60(&data[start.min(data.len())..], rate)).collect();
    let overall = if broadband.is_empty() { 0.08 } else { broadband.iter().sum::<f32>() / broadband.len() as f32 }
        .clamp(MIN_T60, MAX_ANALYZED_T60);
    let ceiling = (overall * 2.5).min(MAX_ANALYZED_T60);

    chosen
        .into_iter()
        .map(|k| {
            let freq = freqs[k];
            let t60s: Vec<f32> = tails
                .iter()
                .filter_map(|&(data, rate, start)| decay_time(&data[start.min(data.len())..], rate, freq))
                .collect();
            let t60 = if t60s.is_empty() { overall } else { t60s.iter().sum::<f32>() / t60s.len() as f32 };
            Mode { freq, t60: t60.clamp(MIN_T60, ceiling.min(max_t60(freq))), gain: (power[k] / top).sqrt() }
        })
        .collect()
}

/// Decay time of the band around `freq`.
fn decay_time(tail: &[f32], rate: u32, freq: f32) -> Option<f32> {
    let mut bp = Biquad::band_pass(rate as f32, freq, 6.0);
    let filtered: Vec<f32> = tail.iter().map(|&x| bp.process(x)).collect();
    fit_t60(&filtered, rate)
}

/// A line fitted to the level in dB over time, extrapolated to 60 dB. `None`
/// unless the signal clearly decays along it (enough points, good fit).
fn fit_t60(signal: &[f32], rate: u32) -> Option<f32> {
    let window = (rate as usize / 333).max(1); // 3 ms
    let points: Vec<(f32, f32)> = signal
        .chunks(window)
        .enumerate()
        .skip(1) // filter settling
        .filter_map(|(i, c)| {
            let rms = (c.iter().map(|v| v * v).sum::<f32>() / c.len() as f32).sqrt();
            (rms > 1e-6).then(|| (i as f32 * window as f32 / rate as f32, 20.0 * rms.log10()))
        })
        .collect();
    // Stop at a second event (a bounce, a rattle): the level jumping back up.
    let mut lowest = f32::INFINITY;
    let end = points
        .iter()
        .position(|p| {
            lowest = lowest.min(p.1);
            p.1 > lowest + 6.0
        })
        .unwrap_or(points.len());
    let points = &points[..end];
    if points.len() < 4 {
        return None;
    }
    let n = points.len() as f32;
    let (mx, my) = points.iter().fold((0.0, 0.0), |(a, b), p| (a + p.0 / n, b + p.1 / n));
    let (sxy, sxx, syy) = points.iter().fold((0.0, 0.0, 0.0), |(a, b, c), p| {
        (a + (p.0 - mx) * (p.1 - my), b + (p.0 - mx).powi(2), c + (p.1 - my).powi(2))
    });
    let slope = sxy / sxx.max(1e-12); // dB per second, negative when decaying
    let r2 = sxy * sxy / (sxx * syy).max(1e-12);
    (slope < -20.0 && r2 > 0.6).then(|| 60.0 / -slope)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ringing(freq: f32, t60: f32, rate: u32, secs: f32) -> Vec<f32> {
        let n = (rate as f32 * secs) as usize;
        (0..n)
            .map(|i| {
                let t = i as f32 / rate as f32;
                (2.0 * PI * freq * t).sin() * 10f32.powf(-3.0 * t / t60)
            })
            .collect()
    }

    #[test]
    fn analysis_finds_the_ringing_mode_and_its_decay() {
        let data = ringing(300.0, 0.07, 44_100, 0.1);
        let modes = analyze(&[(&data, 44_100, 0)]);
        let m = modes.iter().max_by(|a, b| a.gain.total_cmp(&b.gain)).unwrap();
        assert!((m.freq - 300.0).abs() < 300.0 * 0.03, "freq {}", m.freq);
        assert!((m.t60 - 0.07).abs() < 0.025, "t60 {}", m.t60);
    }

    #[test]
    fn no_glassy_modes() {
        // A long, high ringing tone in the recording must not become a bell.
        let data = ringing(4700.0, 0.3, 44_100, 0.1);
        for m in analyze(&[(&data, 44_100, 0)]) {
            assert!(m.freq <= HIGHEST_MODE_HZ * 1.01, "mode at {} Hz", m.freq);
            assert!(m.t60 <= max_t60(m.freq) + 1e-6);
        }
    }

    #[test]
    fn decay_fit_ignores_a_second_event() {
        let mut data = ringing(440.0, 0.1, 44_100, 0.06);
        let bounce = ringing(440.0, 0.1, 44_100, 0.03);
        let at = data.len() / 2;
        for (d, v) in data[at..].iter_mut().zip(bounce.iter()) {
            *d += v * 0.5;
        }
        let t60 = fit_t60(&data, 44_100).expect("fits the part before the bounce");
        assert!((t60 - 0.1).abs() < 0.03, "t60 {t60}");
    }

    #[test]
    fn one_stroke_decays_to_silence() {
        let model = BodyModel { reference: 0.05, ..BodyModel::fallback() };
        let mut body = Body::new(&model, 48_000);
        let mut out = Vec::new();
        for i in 0..96_000 {
            out.push(body.process(if i < 48 { 1.0 } else { 0.0 }));
        }
        let peak = out.iter().fold(0f32, |m, v| m.max(v.abs()));
        let end = out[out.len() - 480..].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(20.0 * (end / peak).log10() < -60.0);
    }

    #[test]
    fn bursts_stay_bounded() {
        let model = BodyModel::fallback();
        let single = {
            let mut b = Body::new(&model, 48_000);
            (0..9600).map(|i| b.process(if i < 48 { 1.0 } else { 0.0 }).abs()).fold(0f32, f32::max)
        };
        let model = BodyModel { reference: single, ..model };
        let mut body = Body::new(&model, 48_000);
        let mut peak = 0f32;
        for i in 0..200 * 1440 {
            // a hit every 30 ms, 200 times
            let x = if i % 1440 < 48 { 1.0 } else { 0.0 };
            peak = peak.max(body.process(x).abs());
        }
        assert!(peak < single * 3.0, "burst peak {peak} vs single {single}");
    }
}
