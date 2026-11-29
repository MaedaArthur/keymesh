//! Builds a pack from plain recordings of single keystrokes: either one file
//! per key, or long takes of isolated presses with quiet between them (most
//! openly licensed keyboard recordings look like this).
//!
//! The audio is split wherever it stays quiet for a while; each piece is one
//! stroke, cut into its press and release the same way Mechvibes slices are.
//! Files are given per group, so a spacebar recording becomes the space
//! group; groups left out fall back to the letters when the pack loads.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use crate::audio::{RATE, read_any};
use crate::dsp::{envelope, highpass, quantile};
use crate::import::{stroke, write_pack};

const ENV: usize = (RATE / 1000) as usize;

/// Cut takes, one signal each.
type Takes = Vec<Vec<f64>>;

/// Where each stroke starts and ends (samples): runs of sound separated by at
/// least `gap_ms` of quiet. Quiet is measured against the recording's own
/// background (its median level, since keys sound only a fraction of the
/// time), on a 10 ms envelope so the hiss's own flicker doesn't count.
pub fn strokes(x: &[f64], gap_ms: usize) -> Vec<(usize, usize)> {
    let fine = envelope(x, ENV, 0.0);
    if fine.is_empty() {
        return Vec::new();
    }
    let env: Vec<f64> = (0..fine.len())
        .map(|i| {
            let w = &fine[i.saturating_sub(5)..(i + 5).min(fine.len())];
            (w.iter().map(|v| v * v).sum::<f64>() / w.len() as f64).sqrt()
        })
        .collect();
    let background = quantile(&env, 0.5);
    let top = env.iter().copied().fold(0.0, f64::max);
    let loud = (background * 2.5).max(top * 0.01);
    let mut out = Vec::new();
    let (mut start, mut last) = (None, 0);
    for (i, &level) in env.iter().enumerate() {
        if level > loud {
            if start.is_none() {
                start = Some(i);
            }
            last = i;
        } else if let Some(s) = start
            && i - last >= gap_ms
        {
            out.push((s, last + 1));
            start = None;
        }
    }
    if let Some(s) = start {
        out.push((s, last + 1));
    }
    // A blip (the 10 ms envelope stretches it to about 15) is the desk or
    // the mic, not a key: a key's press alone rings longer.
    out.into_iter().filter(|(s, e)| e - s >= 15).map(|(s, e)| (s * ENV, e * ENV)).collect()
}

/// Press and release takes for every stroke in the given files.
fn takes_of(files: &[PathBuf], gap_ms: usize, highpass_hz: f64) -> Result<(Takes, Takes)> {
    let ms = |v: usize| (RATE as usize * v / 1000) as i64;
    let (mut press, mut release) = (Vec::new(), Vec::new());
    for file in files {
        let x = read_any(file)?;
        // Rumble from the desk or the mic stand, below anything a key makes.
        let x = if highpass_hz > 0.0 { highpass(&x, RATE as f64, highpass_hz) } else { x };
        let floor = quantile(&envelope(&x, ENV, 0.0), 0.1);
        let found = strokes(&x, gap_ms);
        for (i, &(a, b)) in found.iter().enumerate() {
            // Leave the stroke a little room to ring, up to the next one.
            let next = found.get(i + 1).map_or(x.len(), |n| n.0) as i64;
            let limit = next - ms(5);
            let end = (b as i64 + ms(60)).min(limit);
            let a = (a as i64 - ms(3)).max(0);
            if let Some((p, r)) = stroke(&x, a, end, limit, floor) {
                press.push(p);
                release.extend(r);
            }
        }
    }
    Ok((press, release))
}

/// The recordings that make up each group.
pub struct Sources {
    pub generic: Vec<PathBuf>,
    pub space: Vec<PathBuf>,
    pub enter: Vec<PathBuf>,
    pub backspace: Vec<PathBuf>,
    pub modifier: Vec<PathBuf>,
}

pub fn slice(sources: &Sources, out: &Path, name: &str, description: &str, gap_ms: usize, highpass_hz: f64) -> Result<()> {
    let mut press = BTreeMap::new();
    let mut release = BTreeMap::new();
    for (group, files) in [
        ("generic", &sources.generic),
        ("space", &sources.space),
        ("enter", &sources.enter),
        ("backspace", &sources.backspace),
        ("modifier", &sources.modifier),
    ] {
        if files.is_empty() {
            continue;
        }
        let (p, r) = takes_of(files, gap_ms, highpass_hz)?;
        if !p.is_empty() {
            press.insert(group, p);
        }
        if !r.is_empty() {
            release.insert(group, r);
        }
    }
    if !press.contains_key("generic") {
        bail!("no keystrokes found in the letter recordings");
    }
    write_pack(out, name, description, press, release)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn burst(x: &mut [f64], at_ms: usize, len_ms: usize, amp: f64) {
        let a = at_ms * ENV;
        for (i, v) in x[a..a + len_ms * ENV].iter_mut().enumerate() {
            *v += amp * (i as f64 * 0.7).sin() * (-(i as f64) / (len_ms * ENV) as f64 * 4.0).exp();
        }
    }

    #[test]
    fn isolated_strokes_split_at_the_quiet() {
        let mut x = vec![0.0; RATE as usize * 3];
        for (i, s) in x.iter_mut().enumerate() {
            *s = 1e-4 * ((i * 7919) % 13) as f64 / 13.0; // a little room noise
        }
        // Three strokes, each a press and a softer release 100 ms later.
        for at in [200, 1100, 2000] {
            burst(&mut x, at, 30, 0.5);
            burst(&mut x, at + 100, 20, 0.15);
        }
        let found = strokes(&x, 200);
        assert_eq!(found.len(), 3, "{found:?}");
        // Press and release stay in the same stroke.
        for (&(a, b), at) in found.iter().zip([200, 1100, 2000]) {
            assert!(a <= at * ENV && b >= (at + 100) * ENV, "{a}..{b} for {at} ms");
        }
    }

    #[test]
    fn a_short_gap_keeps_typing_together_and_a_blip_is_dropped() {
        let mut x = vec![0.0; RATE as usize];
        burst(&mut x, 100, 30, 0.5);
        burst(&mut x, 250, 30, 0.5); // 120 ms after the first ends
        burst(&mut x, 700, 2, 0.5); // a 2 ms tick
        assert_eq!(strokes(&x, 200).len(), 1);
        assert_eq!(strokes(&x, 100).len(), 2);
    }
}
