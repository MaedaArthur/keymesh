//! Measurements used to judge sound by numbers: per-pack descriptors and the
//! "glassy tail" metrics (HF ring, peakiness) on rendered WAVs.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};

use crate::audio::read_wav;
use crate::dsp::{argmax, envelope, median, windowed_power};

/// Per-take descriptors; see [`describe`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Descriptors {
    /// Spectral centroid of the first 40 ms (Hz): bright vs dark.
    pub centroid: f64,
    /// Share of energy below 500 Hz: thock weight.
    pub low: f64,
    /// Share above 4 kHz: clack/click edge.
    pub high: f64,
    /// ms from the peak until the envelope stays 20 dB below it.
    pub decay_ms: f64,
    /// Peak envelope level (dB).
    pub level_db: f64,
}

/// Descriptors of one take (1 ms envelope, 40 ms from 2 ms before the peak).
pub fn take(x: &[f64], rate: u32) -> Descriptors {
    let r = rate as f64;
    let k = ((r / 1000.0) as usize).max(1);
    let e = envelope(x, k, 1e-20);
    let pk = argmax(&e);
    let start = pk.saturating_sub(2) * (r / 1000.0) as usize;
    let n = (0.04 * r) as usize;
    let mut seg: Vec<f64> = x.iter().skip(start).take(n).copied().collect();
    seg.resize(n, 0.0);
    let s = windowed_power(&seg);
    let freq = |i: usize| i as f64 * r / n as f64;
    let sum_where = |pred: &dyn Fn(f64) -> bool| -> f64 {
        s.iter().enumerate().filter(|(i, _)| pred(freq(*i))).map(|(_, v)| v).sum()
    };
    let total = sum_where(&|f| f > 40.0) + 1e-20;
    let centroid = s.iter().enumerate().map(|(i, v)| freq(i) * v).sum::<f64>() / (s.iter().sum::<f64>() + 1e-20);
    let decay = e[pk..].iter().rposition(|v| *v > e[pk] * 0.1).unwrap_or(0);
    Descriptors {
        centroid,
        low: sum_where(&|f| f > 40.0 && f < 500.0) / total,
        high: sum_where(&|f| f > 4000.0) / total,
        decay_ms: decay as f64,
        level_db: 20.0 * e.iter().copied().fold(f64::NEG_INFINITY, f64::max).log10(),
    }
}

/// Sound descriptors of a pack, from its letter press takes (and releases).
#[derive(Debug, Clone, PartialEq)]
pub struct PackSummary {
    pub name: String,
    pub dir: String,
    pub median: Descriptors,
    /// Release level minus press level (dB); NaN with no release takes.
    pub release_db: f64,
    pub takes: usize,
}

fn generic_takes(dir: &Path) -> Result<Vec<Descriptors>> {
    let mut files: Vec<_> = match fs::read_dir(dir) {
        Ok(d) => d
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                let n = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                n.starts_with("GENERIC") && n.ends_with(".wav")
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    files.sort();
    files
        .iter()
        .map(|f| read_wav(f).map(|(x, r)| take(&x, r)))
        .collect()
}

/// Reads `<dir>/pack.toml` for the name and measures the `GENERIC*` takes.
pub fn describe(dir: &Path) -> Result<PackSummary> {
    let manifest = fs::read_to_string(dir.join("pack.toml")).with_context(|| format!("reading {}/pack.toml", dir.display()))?;
    let dir_name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let name = manifest
        .parse::<toml::Table>()
        .ok()
        .and_then(|t| t.get("name").and_then(|n| n.as_str().map(str::to_string)))
        .unwrap_or_else(|| dir_name.clone());
    let rows = generic_takes(&dir.join("press"))?;
    let rel = generic_takes(&dir.join("release"))?;
    let col = |f: fn(&Descriptors) -> f64| median(&rows.iter().map(f).collect::<Vec<_>>());
    let m = Descriptors {
        centroid: col(|d| d.centroid),
        low: col(|d| d.low),
        high: col(|d| d.high),
        decay_ms: col(|d| d.decay_ms),
        level_db: col(|d| d.level_db),
    };
    let release_db = if rel.is_empty() {
        f64::NAN
    } else {
        median(&rel.iter().map(|d| d.level_db).collect::<Vec<_>>()) - m.level_db
    };
    Ok(PackSummary { name, dir: dir_name, median: m, release_db, takes: rows.len() })
}

impl PackSummary {
    /// One aligned line, as the original `describe.py` printed.
    pub fn line(&self) -> String {
        let name: String = self.name.chars().take(22).collect();
        format!(
            "{name:22} {:20} cen {:6.0}  low {:4.0}%  high {:4.0}%  decay {:4.0}ms  rel {:+5.1}dB  takes {}",
            self.dir,
            self.median.centroid,
            self.median.low * 100.0,
            self.median.high * 100.0,
            self.median.decay_ms,
            self.release_db,
            self.takes
        )
    }
}

/// Starts of distinct hits: the first sample over 0.1% of the peak 2 ms energy,
/// then 0.8 s of dead time.
pub fn tail_hits(x: &[f64], rate: u32) -> Vec<usize> {
    let w = (rate as f64 * 0.002) as usize;
    // numpy "same" convolution of x² with a w-long box, centered.
    let n = x.len();
    let mut prefix = vec![0.0; n + 1];
    for i in 0..n {
        prefix[i + 1] = prefix[i] + x[i] * x[i];
    }
    let offset = (w - 1) / 2; // numpy trims (w - 1) / 2 from the full output's start
    let e: Vec<f64> = (0..n)
        .map(|i| {
            // full[i + offset] covers x[i + offset - w + 1 ..= i + offset]
            let hi = (i + offset + 1).min(n);
            let lo = (i + offset + 1).saturating_sub(w).min(n);
            (prefix[hi] - prefix[lo]) / w as f64
        })
        .collect();
    let th = e.iter().copied().fold(f64::NEG_INFINITY, f64::max) * 1e-3;
    let (mut out, mut i) = (Vec::new(), 0);
    while i < n {
        if e[i] > th {
            out.push(i);
            i += (rate as f64 * 0.8) as usize;
        } else {
            i += 1;
        }
    }
    out
}

/// Power above `lo` Hz of a Hann-windowed segment.
fn band(seg: &[f64], rate: u32, lo: f64) -> Vec<f64> {
    let s = windowed_power(seg);
    let n = seg.len();
    s.iter().enumerate().filter(|(i, _)| *i as f64 * rate as f64 / n as f64 >= lo).map(|(_, v)| *v).collect()
}

/// How "glassy" the tail after each isolated hit is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TailMetrics {
    /// Energy above 2 kHz from 40 to 250 ms after the hit, relative to the hit (0-20 ms), dB.
    pub ring_db: f64,
    /// Strongest spectral peak above 1 kHz vs the median, in the tail (dB); narrow tall peaks are glass.
    pub peakiness_db: f64,
}

/// Median ring and peakiness over the first 12 hits of the WAV at `path`.
pub fn tail(path: &Path) -> Result<TailMetrics> {
    let (x, r) = read_wav(path)?;
    let rate = r as f64;
    let (mut rings, mut tones) = (Vec::new(), Vec::new());
    for h in tail_hits(&x, r).into_iter().take(12) {
        let hit = &x[h..(h + (0.02 * rate) as usize).min(x.len())];
        let from = (h + (0.04 * rate) as usize).min(x.len());
        let tail = &x[from..(h + (0.25 * rate) as usize).min(x.len())];
        if tail.len() < (0.2 * rate) as usize {
            continue;
        }
        let rh = band(hit, r, 2000.0).iter().sum::<f64>() * (tail.len() as f64 / hit.len() as f64);
        let rt = band(tail, r, 2000.0).iter().sum::<f64>();
        rings.push(10.0 * (rt / rh + 1e-12).log10());
        let s: Vec<f64> = band(tail, r, 1000.0).iter().map(|v| v + 1e-20).collect();
        let top = s.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        tones.push(10.0 * (top / median(&s)).log10());
    }
    Ok(TailMetrics { ring_db: median(&rings), peakiness_db: median(&tones) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, freq: f64, secs: f64, decay: f64) -> Vec<f64> {
        (0..(rate as f64 * secs) as usize)
            .map(|i| {
                let t = i as f64 / rate as f64;
                0.8 * (-t / decay).exp() * (2.0 * std::f64::consts::PI * freq * t).sin()
            })
            .collect()
    }

    #[test]
    fn a_low_tone_is_dark_and_a_high_one_is_bright() {
        let dark = take(&tone(44_100, 200.0, 0.3, 0.05), 44_100);
        let bright = take(&tone(44_100, 6000.0, 0.3, 0.05), 44_100);
        assert!(dark.centroid < 500.0 && dark.low > 0.9);
        assert!(bright.centroid > 5000.0 && bright.high > 0.9);
    }

    #[test]
    fn decay_follows_the_envelope() {
        let short = take(&tone(44_100, 1000.0, 0.5, 0.01), 44_100);
        let long = take(&tone(44_100, 1000.0, 0.5, 0.08), 44_100);
        assert!(long.decay_ms > short.decay_ms * 3.0);
    }

    #[test]
    fn hits_are_spaced_by_the_dead_time() {
        let mut x = vec![0.0; 44_100 * 3];
        for start in [1000, 60_000] {
            for i in 0..200 {
                x[start + i] = 0.5;
            }
        }
        let h = tail_hits(&x, 44_100);
        assert_eq!(h.len(), 2);
        assert!(h[0] < 1200 && h[1] > 59_000);
    }
}
