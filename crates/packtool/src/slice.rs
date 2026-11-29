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
use crate::import::{cut, events, write_pack};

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

/// How far back a press may reach for its soft start (the touch before the
/// hit), and what the pack keeps of it on load.
const LEAD_MS: usize = 10;
/// A release must stand this far above the background, or it's just noise.
const MIN_RELEASE_SNR_DB: f64 = 20.0;
/// A press with a second bump this close to its peak caught another sound.
const MAX_SECOND_BUMP_DB: f64 = -20.0;
/// Longest press and release kept (ms); the tail fades on its own before.
const PRESS_MS: usize = 300;
const RELEASE_MS: usize = 250;
/// A take still this loud where it had to be cut (the next stroke came)
/// would stop dead; leave it out.
const MAX_END_DB: f64 = -24.0;

/// Press and release takes for every stroke in the given files.
fn takes_of(files: &[PathBuf], gap_ms: usize, highpass_hz: f64) -> Result<(Takes, Takes)> {
    let ms = |v: usize| (RATE as usize * v / 1000) as i64;
    let (mut press, mut release) = (Vec::new(), Vec::new());
    let mut dropped = 0;
    for file in files {
        let x = read_any(file)?;
        // Rumble from the desk or the mic stand, below anything a key makes.
        let x = if highpass_hz > 0.0 { highpass(&x, RATE as f64, highpass_hz) } else { x };
        let env = envelope(&x, ENV, 0.0);
        let floor = quantile(&env, 0.1);
        let noise = quantile(&env, 0.2).max(1e-6);
        let found = strokes(&x, gap_ms);
        for (i, &(a, b)) in found.iter().enumerate() {
            // Leave the stroke a little room to ring, up to the next one.
            let next = found.get(i + 1).map_or(x.len(), |n| n.0) as i64;
            let limit = next - ms(5);
            let end = (b as i64 + ms(60)).min(limit);
            let a = (a as i64 - ms(3)).max(0);
            let lo = (a as usize).min(x.len());
            let Some((p, quiet, r)) = events(&x[lo..(end.max(0) as usize).min(x.len()).max(lo)], floor) else {
                continue;
            };
            let onset = a as usize + p;
            let start = soft_start(&env, onset / ENV, noise, LEAD_MS) * ENV;
            let p_end = (a + quiet as i64 + ms(5)).min(onset as i64 + ms(PRESS_MS)).min(limit);
            let take = fade_into_noise(cut(&x, start as i64 - ms(1), p_end), noise);
            if second_bump_db(&take) > MAX_SECOND_BUMP_DB || end_db(&take) > MAX_END_DB {
                dropped += 1;
                continue;
            }
            press.push(take);
            if let Some(r) = r {
                let r = a + r as i64;
                let take = fade_into_noise(cut(&x, r - ms(2), (r + ms(RELEASE_MS)).min(limit)), noise);
                let snr = 20.0 * (envelope(&take, ENV, 0.0).iter().copied().fold(0.0, f64::max) / noise).log10();
                if snr >= MIN_RELEASE_SNR_DB && end_db(&take) <= MAX_END_DB {
                    release.push(take);
                } else {
                    dropped += 1;
                }
            }
        }
    }
    if dropped > 0 {
        println!("left out {dropped} takes that were mostly noise or caught another sound");
    }
    Ok((press, release))
}

/// Walks back from the onset (1 ms index) while the sound is still clearly
/// above the background, up to `max_ms`: a soft touch before the hit stays.
fn soft_start(env: &[f64], onset: usize, noise: f64, max_ms: usize) -> usize {
    let mut i = onset.min(env.len().saturating_sub(1));
    while i > 0 && onset - i < max_ms && env[i - 1] > noise * 2.0 {
        i -= 1;
    }
    i
}

/// Lowers the tail smoothly as it sinks toward the background hiss, so the
/// take ends in silence instead of the hiss stopping at the cut. The attack
/// is untouched; after the peak the gain only falls, at most 1/25 per ms.
fn fade_into_noise(mut x: Vec<f64>, noise: f64) -> Vec<f64> {
    let fine = envelope(&x, ENV, 0.0);
    if fine.is_empty() {
        return x;
    }
    let smooth: Vec<f64> = (0..fine.len())
        .map(|i| {
            let w = &fine[i.saturating_sub(2)..(i + 3).min(fine.len())];
            (w.iter().map(|v| v * v).sum::<f64>() / w.len() as f64).sqrt()
        })
        .collect();
    let peak = smooth.iter().enumerate().fold((0, 0.0), |m, (i, &v)| if v > m.1 { (i, v) } else { m }).0;
    let mut gains = vec![1.0; smooth.len()];
    let mut g: f64 = 1.0;
    for (i, &level) in smooth.iter().enumerate().skip(peak + 1) {
        let t = ((20.0 * (level / noise).log10() - 3.0) / 15.0).clamp(0.0, 1.0);
        let target = t * t * (3.0 - 2.0 * t);
        g = g.min(target.max(g - 1.0 / 25.0));
        gains[i] = g;
    }
    for (n, v) in x.iter_mut().enumerate() {
        let pos = n as f64 / ENV as f64 - 0.5;
        let i = (pos.max(0.0) as usize).min(gains.len() - 1);
        let next = (i + 1).min(gains.len() - 1);
        let frac = (pos - i as f64).clamp(0.0, 1.0);
        *v *= gains[i] + (gains[next] - gains[i]) * frac;
    }
    let last = gains.iter().rposition(|&g| g > 1e-3).map_or(x.len(), |i| ((i + 2) * ENV).min(x.len()));
    x.truncate(last);
    x
}

/// Level of the last 10 ms before the 8 ms cut fade, relative to the peak (dB).
fn end_db(x: &[f64]) -> f64 {
    let env = envelope(x, ENV, 0.0);
    if env.len() < 30 {
        return f64::NEG_INFINITY;
    }
    let top = env.iter().copied().fold(0.0, f64::max);
    let tail = &env[env.len() - 18..env.len() - 8];
    let level = (tail.iter().map(|v| v * v).sum::<f64>() / tail.len() as f64).sqrt();
    20.0 * (level.max(1e-12) / top.max(1e-12)).log10()
}

/// The loudest moment 40 ms or more after the peak, relative to the peak (dB).
fn second_bump_db(x: &[f64]) -> f64 {
    let env = envelope(x, ENV, 0.0);
    let (peak, top) = env.iter().enumerate().fold((0, 0.0), |m, (i, &v)| if v > m.1 { (i, v) } else { m });
    let later = env.iter().skip(peak + 40).copied().fold(0.0, f64::max);
    20.0 * (later.max(1e-12) / top.max(1e-12)).log10()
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
    write_pack(out, name, description, press, release)?;
    // Keep the soft start on load too (the default keeps only 2 ms).
    let manifest = out.join("pack.toml");
    let text = std::fs::read_to_string(&manifest)?;
    let text = text.replacen("\n\n", &format!("\nlead_in_ms = {LEAD_MS}.0\n\n"), 1);
    std::fs::write(&manifest, text)?;
    Ok(())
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
    fn the_tail_sinks_into_silence_instead_of_stopping_on_hiss() {
        let noise = 1e-3;
        // A hit decaying into steady hiss, 300 ms long.
        let x: Vec<f64> = (0..RATE as usize * 3 / 10)
            .map(|i| {
                let t = i as f64 / RATE as f64;
                0.5 * (-t * 60.0).exp() * (i as f64 * 0.9).sin() + noise * ((i * 7919 % 101) as f64 / 50.0 - 1.0)
            })
            .collect();
        let y = fade_into_noise(x.clone(), noise);
        assert!(y.len() < x.len(), "the hiss after the hit is trimmed");
        let peak = |s: &[f64]| s.iter().fold(0.0, |m: f64, v| m.max(v.abs()));
        assert_eq!(peak(&y[..441]), peak(&x[..441]), "the attack is untouched");
        let end = &y[y.len() - 88..]; // the last 2 ms
        assert!(peak(end) < noise * 0.5, "it ends below the hiss: {}", peak(end));
    }

    #[test]
    fn a_soft_touch_before_the_hit_is_kept() {
        let mut env = vec![1e-3; 100];
        for (i, v) in env.iter_mut().enumerate().skip(40).take(10) {
            *v = 0.01 * (i - 39) as f64; // a soft ramp up from 40 ms to the hit at 50
        }
        env[50] = 0.5;
        assert_eq!(soft_start(&env, 50, 1e-3, 15), 40);
        assert_eq!(soft_start(&env, 50, 1e-3, 4), 46);
    }

    #[test]
    fn a_take_cut_while_still_ringing_is_caught() {
        let mut x = vec![0.0; RATE as usize / 5];
        burst(&mut x, 0, 150, 0.5); // still loud at 100 ms
        assert!(end_db(&x[..RATE as usize / 10]) > MAX_END_DB);
        let mut y = vec![0.0; RATE as usize / 5];
        burst(&mut y, 0, 20, 0.5);
        assert!(end_db(&y) < MAX_END_DB);
    }

    #[test]
    fn a_second_sound_inside_a_press_is_caught() {
        let mut x = vec![0.0; RATE as usize / 5];
        burst(&mut x, 0, 20, 0.5);
        assert!(second_bump_db(&x) < -40.0);
        burst(&mut x, 90, 10, 0.3);
        assert!(second_bump_db(&x) > -20.0);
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
