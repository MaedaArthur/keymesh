//! Re-voicing a real recorded pack toward another switch, measured from
//! reference audio.
//!
//! There is no openly licensed recording of most famous switches. This starts
//! from a real pack of a similar switch (same family: linear, tactile,
//! clicky), measures the average press spectrum of reference audio of the
//! target switch (sound tests: isolated presses or slow typing) and of the
//! base pack, and applies the difference as a gentle EQ: 1/3-octave bands,
//! smoothed, clamped to ±max-db, minimum phase so transients don't smear. Only
//! the timbre moves; the takes, timing and releases stay the real recordings.
//! The reference audio is only measured, never copied into the pack.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use rustfft::FftPlanner;
use rustfft::num_complex::Complex;

use crate::audio::{RATE, read_any, read_wav, write_wav};
use crate::dsp::{argmax, envelope, hann, interp, median, power_spectrum, quantile, rfftfreq};
use crate::import::toml_string;

const NFFT: usize = 4096;
const WINDOW_MS: usize = 40;
const SAMPLES_PER_MS: usize = (RATE / 1000) as usize;

/// 1/3-octave band centers, ~40 Hz to 16 kHz.
pub fn bands() -> Vec<f64> {
    (-14..=12).map(|k| 1000.0 * 2f64.powf(k as f64 / 3.0)).collect()
}

fn window_len() -> usize {
    RATE as usize * WINDOW_MS / 1000
}

/// Peak positions (samples) of distinct strokes: the louder half (the presses).
pub fn hits(x: &[f64], gap_ms: usize) -> Vec<usize> {
    let e = envelope(x, SAMPLES_PER_MS, 1e-20);
    let floor = quantile(&e, 0.3);
    let emax = e.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let th = (floor * 8.0).max(emax * 0.05);
    let (mut peaks, mut i) = (Vec::new(), 0);
    while i < e.len() {
        if e[i] > th {
            let j = i + argmax(&e[i..(i + 20).min(e.len())]);
            peaks.push((e[j], j));
            i = j + gap_ms;
        } else {
            i += 1;
        }
    }
    peaks.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
    let keep = (peaks.len() / 2).max(1);
    peaks.iter().take(keep).map(|(_, j)| j * RATE as usize / 1000).collect()
}

/// Average power spectrum of the strokes in 1/3-octave bands (dB), level-normalized.
pub fn spectrum(segments: &[&[f64]]) -> Vec<f64> {
    let centers = bands();
    let f = rfftfreq(NFFT, RATE as f64);
    let mut acc = vec![0.0; f.len()];
    for s in segments {
        let s = &s[..s.len().min(window_len())];
        let w = hann(s.len());
        let shaped: Vec<f64> = s.iter().zip(&w).map(|(a, b)| a * b).collect();
        let p = power_spectrum(&shaped, NFFT);
        let norm: f64 = f.iter().zip(&p).filter(|(f, _)| **f > 200.0 && **f < 8000.0).map(|(_, p)| p).sum();
        for (a, p) in acc.iter_mut().zip(&p) {
            *a += p / (norm + 1e-20);
        }
    }
    let third = 2f64.powf(1.0 / 6.0);
    let b: Vec<f64> = centers
        .iter()
        .map(|c| {
            let sel: Vec<f64> = f
                .iter()
                .zip(&acc)
                .filter(|(f, _)| **f >= c / third && **f < c * third)
                .map(|(_, a)| *a)
                .collect();
            10.0 * (sel.iter().sum::<f64>() / sel.len() as f64 + 1e-20).log10()
        })
        .collect();
    let mid = mean_where(&b, &centers, 200.0, 8000.0);
    b.iter().map(|v| v - mid).collect()
}

/// Mean of `v` over the bands with center strictly between `lo` and `hi`.
fn mean_where(v: &[f64], centers: &[f64], lo: f64, hi: f64) -> f64 {
    let sel: Vec<f64> = v.iter().zip(centers).filter(|(_, c)| **c > lo && **c < hi).map(|(v, _)| *v).collect();
    sel.iter().sum::<f64>() / sel.len() as f64
}

/// The audio from 2 ms before each position on, for the positions with room for a full window.
pub fn stroke_windows<'a>(x: &'a [f64], positions: &[usize]) -> Vec<&'a [f64]> {
    let pre = (RATE as f64 * 0.002) as usize;
    positions
        .iter()
        .filter(|p| **p >= pre && **p + window_len() < x.len())
        .map(|p| &x[p - pre..])
        .collect()
}

/// EQ gains (dB per band) that move `base` toward `ref_`: smoothed over three
/// bands, centered on the mid-range level, clamped to ±`max_db`, with the
/// extremes (mostly mic and room) halved.
pub fn curve(ref_: &[f64], base: &[f64], max_db: f64) -> Vec<f64> {
    let centers = bands();
    let d: Vec<f64> = ref_.iter().zip(base).map(|(a, b)| a - b).collect();
    let n = d.len();
    // Moving average of 3 with the edge values repeated: no narrow bumps.
    let mut d: Vec<f64> = (0..n)
        .map(|i| (d[i.saturating_sub(1)] + d[i] + d[(i + 1).min(n - 1)]) / 3.0)
        .collect();
    // Keep the overall level; loudness is normalized on load anyway.
    let mid = mean_where(&d, &centers, 200.0, 8000.0);
    for (v, c) in d.iter_mut().zip(&centers) {
        *v = (*v - mid).clamp(-max_db, max_db);
        if *c < 60.0 || *c > 14000.0 {
            *v *= 0.5;
        }
    }
    d
}

/// Minimum-phase FIR (`taps / 2` long) whose magnitude follows the band gains,
/// interpolated on a log-frequency axis. Real cepstrum, folded, exponentiated.
pub fn min_phase_fir(gains_db: &[f64], taps: usize) -> Vec<f64> {
    let centers = bands();
    let log_centers: Vec<f64> = centers.iter().map(|c| c.ln()).collect();
    let half = taps / 2;
    let mag: Vec<f64> = rfftfreq(taps, RATE as f64)
        .iter()
        .map(|f| 10f64.powf(interp(f.max(20.0).ln(), &log_centers, gains_db) / 20.0))
        .collect();
    // Mirror to a full, even spectrum: mag[0..=half] then mag[half-1..=1].
    let full: Vec<Complex<f64>> = mag.iter().chain(mag[1..half].iter().rev()).map(|m| Complex::new(m.ln(), 0.0)).collect();
    let mut planner = FftPlanner::<f64>::new();
    let (fwd, inv) = (planner.plan_fft_forward(taps), planner.plan_fft_inverse(taps));
    let mut cep = full;
    inv.process(&mut cep);
    let scale = 1.0 / taps as f64;
    let cep: Vec<f64> = cep.iter().map(|c| c.re * scale).collect();
    let mut fold = vec![Complex::new(0.0, 0.0); taps];
    fold[0].re = cep[0];
    for i in 1..half {
        fold[i].re = 2.0 * cep[i];
    }
    fold[half].re = cep[half];
    fwd.process(&mut fold);
    let mut spec: Vec<Complex<f64>> = fold.iter().map(|c| c.exp()).collect();
    inv.process(&mut spec);
    let window = hann(taps);
    (0..half).map(|i| spec[i].re * scale * window[half + i]).collect()
}

/// Full convolution, `x * h`.
fn convolve(x: &[f64], h: &[f64]) -> Vec<f64> {
    let mut y = vec![0.0; x.len() + h.len() - 1];
    for (i, xi) in x.iter().enumerate() {
        if *xi != 0.0 {
            for (j, hj) in h.iter().enumerate() {
                y[i + j] += xi * hj;
            }
        }
    }
    y
}

/// Applies the EQ filter `h` to a take: a quarter-filter of room for its
/// ringing past the end, then an 5 ms fade out.
pub fn apply(x: &[f64], h: &[f64]) -> Vec<f64> {
    let mut y = convolve(x, h);
    y.truncate(x.len() + h.len() / 4);
    let tail = y.len().min((RATE as f64 * 0.005) as usize);
    let from = y.len() - tail;
    for (i, v) in y[from..].iter_mut().enumerate() {
        *v *= 1.0 - i as f64 / (tail.max(2) - 1) as f64;
    }
    y
}

/// What [`match_voice`] settled on, for printing and tests.
pub struct Voicing {
    pub gains: Vec<f64>,
}

/// Voices the pack `base` toward the `refs` audio into `out`.
pub fn match_voice(base: &Path, out: &Path, refs: &[PathBuf], name: &str, description: &str, max_db: f64) -> Result<Voicing> {
    let mut ref_specs = Vec::new();
    for r in refs {
        let x = read_any(r)?;
        let pos = hits(&x, 120);
        ref_specs.push(spectrum(&stroke_windows(&x, &pos)));
        println!("reference {}: {} presses", file_name(r), pos.len());
    }
    // Each reference is a different board, mic and room; the median keeps what they share.
    let ref_: Vec<f64> = (0..bands().len())
        .map(|b| median(&ref_specs.iter().map(|s| s[b]).collect::<Vec<_>>()))
        .collect();

    let mut base_audio = Vec::new();
    let mut takes: Vec<PathBuf> = fs::read_dir(base.join("press"))
        .with_context(|| format!("reading {}/press", base.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            let n = file_name(p);
            n.starts_with("GENERIC") && n.ends_with(".wav")
        })
        .collect();
    takes.sort();
    for t in &takes {
        base_audio.push(check_rate(t)?);
    }
    let positions: Vec<usize> = base_audio
        .iter()
        .map(|x| (argmax(&envelope(x, SAMPLES_PER_MS, 1e-20)) * RATE as usize / 1000).max((RATE as f64 * 0.002) as usize))
        .collect();
    let segments: Vec<&[f64]> = base_audio
        .iter()
        .zip(&positions)
        .flat_map(|(x, p)| stroke_windows(x, &[*p]))
        .collect();
    let base_spec = spectrum(&segments);

    let gains = curve(&ref_, &base_spec, max_db);
    let eq: Vec<String> = bands().iter().zip(&gains).map(|(c, g)| format!("{c:.0}:{g:+.1}")).collect();
    println!("EQ (Hz: dB): {}", eq.join("  "));
    let description = if description.is_empty() {
        format!("Voiced from {} toward {} sound tests.", file_name(base), name)
    } else {
        description.to_string()
    };
    let note = format!(
        "These are the {} recordings below, re-voiced (EQ only) by\nkeymesh-pack match-voice toward the measured spectrum of {} sound\ntests. No reference audio is included.",
        file_name(base),
        name
    );
    let h = min_phase_fir(&gains, 2048);
    write_voiced(base, out, &|_: &Path, x: &[f64]| apply(x, &h), name, &description, None, &note)?;
    Ok(Voicing { gains })
}

/// A gentle high cut: 0 dB below `from_hz`, sloping (in log frequency) to
/// `-cut_db` two octaves up, flat above. No steep filter, so nothing goes dull.
pub fn soft_gains(from_hz: f64, cut_db: f64) -> Vec<f64> {
    bands()
        .iter()
        .map(|&f| {
            let t = ((f / from_hz).log2() / 2.0).clamp(0.0, 1.0);
            -cut_db * t * t * (3.0 - 2.0 * t)
        })
        .collect()
}

/// A broad bump of `db` around `hz`, one octave wide: body without a ring.
pub fn body_gains(hz: f64, db: f64) -> Vec<f64> {
    bands().iter().map(|&f| db * (-(f / hz).log2().powi(2) / (2.0 * 0.5 * 0.5)).exp()).collect()
}

/// How [`soften`] reshapes a pack.
pub struct Softening {
    /// Highs: 0 dB at `from_hz`, sloping to `-cut_db` two octaves up.
    pub from_hz: f64,
    pub cut_db: f64,
    /// A broad bump of `body_db` around `body_hz` (0 = none).
    pub body_hz: f64,
    pub body_db: f64,
    /// A little room: a tail falling 60 dB over `room_ms` (0 = none) at `room_db`.
    pub room_ms: f64,
    pub room_db: f64,
    pub level_db: f64,
}

/// Softens a pack's highs (see [`soft_gains`]), optionally adds body and a
/// little room, and sets its level.
pub fn soften(base: &Path, out: &Path, name: &str, description: &str, how: &Softening) -> Result<Voicing> {
    let mut gains = soft_gains(how.from_hz, how.cut_db);
    if how.body_db != 0.0 {
        gains.iter_mut().zip(body_gains(how.body_hz, how.body_db)).for_each(|(g, b)| *g += b);
    }
    let eq: Vec<String> = bands().iter().zip(&gains).map(|(c, g)| format!("{c:.0}:{g:+.1}")).collect();
    println!("EQ (Hz: dB): {}", eq.join("  "));
    let h = min_phase_fir(&gains, 2048);
    let room = (how.room_ms > 0.0).then(|| crate::room::impulse_response(how.room_ms, how.room_db, 0x5eed));
    let process = |_: &Path, x: &[f64]| {
        let y = apply(x, &h);
        let Some(ir) = &room else { return y };
        let mut y = crate::room::convolve(&y, ir);
        let tail = y.len().min((RATE as f64 * 0.01) as usize);
        let from = y.len() - tail;
        for (i, v) in y[from..].iter_mut().enumerate() {
            *v *= 1.0 - i as f64 / (tail.max(2) - 1) as f64;
        }
        y
    };
    let mut note = format!(
        "These are the {} recordings below, reshaped by keymesh-pack soften\n(EQ: from 0 dB at {} Hz sloping to -{} dB two octaves up",
        file_name(base),
        how.from_hz,
        how.cut_db
    );
    if how.body_db != 0.0 {
        note += &format!(", {:+} dB around {} Hz", how.body_db, how.body_hz);
    }
    if how.room_ms > 0.0 {
        note += &format!("; a {} ms room tail at {} dB", how.room_ms, how.room_db);
    }
    note += ").";
    write_voiced(base, out, &process, name, description, Some(how.level_db), &note)?;
    Ok(Voicing { gains })
}

/// Pulls a take's tail down: untouched until `hold_ms` past its peak, then
/// falling 60 dB every `fall_ms` (a straight line in dB, like a damped ring),
/// and cut once 80 dB down. The attack and the hit itself stay as recorded.
pub fn shorten(x: &[f64], hold_ms: f64, fall_ms: f64) -> Vec<f64> {
    let peak = argmax(&envelope(x, SAMPLES_PER_MS, 1e-20)) * SAMPLES_PER_MS;
    let hold = peak + (hold_ms * SAMPLES_PER_MS as f64) as usize;
    let db_per_sample = 60.0 / (fall_ms.max(1.0) * SAMPLES_PER_MS as f64);
    let end = hold + (80.0 / db_per_sample) as usize;
    x.iter()
        .take(end)
        .enumerate()
        .map(|(n, v)| if n <= hold { *v } else { v * 10f64.powf(-((n - hold) as f64) * db_per_sample / 20.0) })
        .collect()
}

/// How [`tighten`] shortens a pack.
pub struct Tightening {
    /// Time after each take's peak left as recorded (ms).
    pub hold_ms: f64,
    /// Then the tail falls 60 dB over this many ms.
    pub fall_ms: f64,
    /// Gain on the release takes (dB): a release that answers the press.
    pub release_db: f64,
    pub level_db: f64,
}

/// Shortens every take's tail (see [`shorten`]), lifts the releases, and sets
/// the pack's level.
pub fn tighten(base: &Path, out: &Path, name: &str, description: &str, how: &Tightening) -> Result<()> {
    let release_gain = 10f64.powf(how.release_db / 20.0);
    let process = |rel: &Path, x: &[f64]| {
        let y = shorten(x, how.hold_ms, how.fall_ms);
        if rel.starts_with("release") { y.iter().map(|v| v * release_gain).collect() } else { y }
    };
    let mut note = format!(
        "These are the {} recordings below, shortened by keymesh-pack tighten\n(tails falling 60 dB over {} ms from {} ms past the peak",
        file_name(base),
        how.fall_ms,
        how.hold_ms
    );
    if how.release_db != 0.0 {
        note += &format!("; releases {:+} dB", how.release_db);
    }
    note += ").";
    write_voiced(base, out, &process, name, description, Some(how.level_db), &note)
}

/// Writes every take of `base`, run through `process` (given the take's path
/// inside the pack), into `out`, with a new name and description (and level,
/// if given) and a note on top of the LICENSE.
fn write_voiced(
    base: &Path,
    out: &Path,
    process: &dyn Fn(&Path, &[f64]) -> Vec<f64>,
    name: &str,
    description: &str,
    level_db: Option<f64>,
    note: &str,
) -> Result<()> {
    if out.exists() {
        fs::remove_dir_all(out)?;
    }
    copy_without_wavs(base, out)?;
    let mut wavs = Vec::new();
    collect_wavs(base, &mut wavs)?;
    wavs.sort();
    for src in wavs {
        if file_name(&src) == "raw.wav" {
            continue;
        }
        let rel = src.strip_prefix(base)?;
        write_wav(&out.join(rel), &process(rel, &check_rate(&src)?))?;
    }

    let manifest = out.join("pack.toml");
    let text = fs::read_to_string(&manifest).with_context(|| format!("reading {}", manifest.display()))?;
    let mut lines = vec![format!("name = {}", toml_string(name)), format!("description = {}", toml_string(description))];
    if let Some(db) = level_db {
        lines.push(format!("level_db = {db:.1}"));
    }
    lines.extend(
        text.lines()
            .filter(|l| !["name =", "description =", "level_db ="].iter().any(|p| l.starts_with(p)))
            .map(str::to_string),
    );
    fs::write(&manifest, lines.join("\n") + "\n")?;
    let license = out.join("LICENSE");
    if license.exists() {
        let old = fs::read_to_string(&license)?;
        fs::write(&license, format!("{note}\n\n{old}"))?;
    }
    Ok(())
}

fn check_rate(path: &Path) -> Result<Vec<f64>> {
    let (x, rate) = read_wav(path)?;
    if rate != RATE {
        bail!("{}: {rate} Hz, expected {RATE}", path.display());
    }
    Ok(x)
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `copytree` without the WAVs (they are rewritten, filtered) and without `raw.wav`.
fn copy_without_wavs(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let path = entry?.path();
        let dest = to.join(file_name(&path));
        if path.is_dir() {
            copy_without_wavs(&path, &dest)?;
        } else if path.extension().is_none_or(|e| e != "wav") {
            fs::copy(&path, &dest)?;
        }
    }
    Ok(())
}

fn collect_wavs(dir: &Path, into: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            collect_wavs(&path, into)?;
        } else if path.extension().is_some_and(|e| e == "wav") {
            into.push(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_body_bump_is_broad_and_centered() {
        let g = body_gains(450.0, 4.0);
        let at = |hz: f64| g[bands().iter().position(|f| (f / hz - 1.0).abs() < 0.12).unwrap()];
        assert!((at(450.0) - 4.0).abs() < 0.3);
        assert!(at(315.0) > 2.0 && at(630.0) > 2.0, "still lifted half an octave away");
        assert!(at(3000.0).abs() < 0.05 && at(60.0).abs() < 0.05, "gone far away");
    }

    #[test]
    fn shorten_keeps_the_hit_and_pulls_the_tail_down() {
        let ms = SAMPLES_PER_MS;
        // A hit at 5 ms ringing out slowly, 300 ms long.
        let x: Vec<f64> = (0..300 * ms)
            .map(|n| {
                let t = n as f64 / ms as f64 - 5.0;
                if t < 0.0 { 0.0 } else { (-t / 80.0).exp() * (n as f64 * 0.9).sin() }
            })
            .collect();
        let y = shorten(&x, 3.0, 40.0);
        let hold = 8 * ms; // the peak's 1 ms window starts at 5 ms, plus 3 ms
        assert_eq!(&y[..=hold], &x[..=hold], "the hit is untouched");
        let at = |n: usize| y[n] / x[n];
        assert!((20.0 * at(hold + 40 * ms).abs().log10() + 60.0).abs() < 0.1, "60 dB down one fall later");
        assert!(y.len() < hold + 54 * ms, "cut once 80 dB down: {} ms", y.len() / ms);
    }

    #[test]
    fn soft_gains_leave_the_body_and_slope_down_the_highs() {
        let g = soft_gains(2500.0, 6.0);
        for (f, db) in bands().iter().zip(&g) {
            if *f <= 2500.0 {
                assert_eq!(*db, 0.0, "{f} Hz");
            }
            if *f >= 10_000.0 {
                assert!((db + 6.0).abs() < 1e-9, "{f} Hz: {db}");
            }
        }
        assert!(g.windows(2).all(|w| w[1] <= w[0] + 1e-12), "never rises");
    }

    /// Deterministic white noise (xorshift), -1..1.
    fn noise(n: usize, mut state: u64) -> Vec<f64> {
        (0..n)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 11) as f64 / (1u64 << 52) as f64 - 1.0
            })
            .collect()
    }

    #[test]
    fn white_noise_has_a_flat_spectrum() {
        let x = noise(RATE as usize * 4, 0x9E3779B97F4A7C15);
        let segs: Vec<&[f64]> = x.chunks(window_len() + 100).filter(|c| c.len() > window_len()).collect();
        let s = spectrum(&segs);
        let (lo, hi) = s.iter().fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
        // The lowest bands hold only a few bins, so allow some scatter.
        assert!(hi - lo < 4.0, "range {lo:.1}..{hi:.1} dB");
    }

    #[test]
    fn min_phase_fir_follows_the_target_gains() {
        let centers = bands();
        let gains: Vec<f64> = centers.iter().map(|c| 4.0 * (c / 1000.0).log2().sin().clamp(-1.0, 1.0)).collect();
        let h = min_phase_fir(&gains, 2048);
        for (c, g) in centers.iter().zip(&gains) {
            if *c < 150.0 || *c > 10000.0 {
                continue;
            }
            let w = -2.0 * std::f64::consts::PI * c / RATE as f64;
            let (re, im) = h.iter().enumerate().fold((0.0, 0.0), |(r, i), (n, v)| (r + v * (w * n as f64).cos(), i + v * (w * n as f64).sin()));
            let db = 20.0 * re.hypot(im).log10();
            assert!((db - g).abs() < 0.5, "{c:.0} Hz: wanted {g:+.2} dB, got {db:+.2}");
        }
    }

    #[test]
    fn curve_is_clamped_centered_and_halves_the_edges() {
        let base = vec![0.0; bands().len()];
        let ref_: Vec<f64> = (0..base.len()).map(|i| if i % 2 == 0 { 30.0 } else { -30.0 }).collect();
        let g = curve(&ref_, &base, 6.0);
        assert!(g.iter().all(|v| v.abs() <= 6.0 + 1e-9));
        assert!(g[0].abs() <= 3.0 + 1e-9, "40 Hz band is halved");
        let flat = curve(&vec![5.0; base.len()], &base, 6.0);
        assert!(flat.iter().all(|v| v.abs() < 1e-9), "a uniform offset is just level");
    }

    #[test]
    fn hits_finds_the_louder_half() {
        let mut x = vec![0.0; RATE as usize * 2];
        for (k, amp) in [(100, 0.9), (400, 0.2), (700, 0.8), (1000, 0.1)] {
            for i in 0..SAMPLES_PER_MS * 5 {
                x[k * SAMPLES_PER_MS + i] = amp * if i % 2 == 0 { 1.0 } else { -1.0 };
            }
        }
        let h = hits(&x, 120);
        assert_eq!(h.len(), 2);
        assert!(h.iter().all(|p| (p * 1000 / RATE as usize).abs_diff(100) <= 1 || (p * 1000 / RATE as usize).abs_diff(700) <= 1), "{h:?}");
    }
}
