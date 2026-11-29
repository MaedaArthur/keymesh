//! Importing a Mechvibes v2 sound pack (one audio sprite + `config.json`) as a
//! keymesh pack.
//!
//! Each Mechvibes key slice is one recorded stroke: the press, then the release
//! a little over 100 ms later. The config's own split of the slice into two
//! halves does not follow the sound, so this finds both events by their onsets
//! instead, cuts each one, groups keys (generic letters, space, enter,
//! backspace, modifiers), drops takes far from the group's median level, and
//! writes `pack.toml` plus WAVs. Only import packs whose license covers the audio.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::audio::{RATE, read_any, write_wav};
use crate::dsp::{argmax, envelope, linspace, median, quantile};

/// Samples in one millisecond-wide envelope window.
const ENV: usize = (RATE / 1000) as usize;

/// How many takes each key group keeps.
pub fn max_takes(group: &str) -> usize {
    match group {
        "generic" => 16,
        "space" | "enter" | "backspace" => 3,
        _ => 4,
    }
}

/// The pack group a Mechvibes key name belongs to, if the pack uses it.
pub fn group_of(key: &str) -> Option<&'static str> {
    if key.starts_with("Key") && key.len() == 4 {
        return Some("generic");
    }
    match key {
        "Space" => Some("space"),
        "Enter" | "NumpadEnter" => Some("enter"),
        "Backspace" => Some("backspace"),
        "CapsLock" => Some("modifier"),
        _ if ["Shift", "Control", "Alt", "Meta"].iter().any(|p| key.starts_with(p)) => {
            Some("modifier")
        }
        _ => None,
    }
}

/// One distinct slice of the sprite, in milliseconds.
#[derive(Debug, Clone, PartialEq)]
pub struct Slice {
    pub key: String,
    pub start_ms: f64,
    pub end_ms: f64,
    /// Where the next slice starts; infinite for the last one.
    pub next_ms: f64,
}

/// Distinct slices in time order. The sprite is one continuous recording, so a
/// sound may ring past its slice, up to where the next slice starts.
pub fn slices(config: &serde_json::Value) -> Result<Vec<Slice>> {
    let Some(defs) = config.get("definitions").and_then(|d| d.as_object()) else {
        bail!("v1 configs map raw keycodes; only v2 (named keys) is supported");
    };
    let mut raw: Vec<(&str, f64, f64)> = Vec::new();
    for (key, def) in defs {
        let timing = def.get("timing").and_then(|t| t.as_array());
        let (Some(first), Some(last)) = (timing.and_then(|t| t.first()), timing.and_then(|t| t.last()))
        else {
            continue;
        };
        let (Some(start), Some(end)) = (first.get(0).and_then(|v| v.as_f64()), last.get(1).and_then(|v| v.as_f64()))
        else {
            continue;
        };
        raw.push((key, start, end));
    }
    raw.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.2.total_cmp(&b.2))); // stable
    let mut spans: Vec<(&str, f64, f64)> = Vec::new();
    for (key, a, b) in raw {
        // Numpad aliases reuse the same slice.
        if !spans.iter().any(|s| s.1 == a && s.2 == b) {
            spans.push((key, a, b));
        }
    }
    Ok(spans
        .iter()
        .enumerate()
        .map(|(i, (key, a, b))| Slice {
            key: key.to_string(),
            start_ms: *a,
            end_ms: *b,
            next_ms: spans.get(i + 1).map_or(f64::INFINITY, |s| s.1),
        })
        .collect())
}

/// Press onset, quiet point and release onset (samples), as the finders return them.
pub type Events = Option<(usize, usize, Option<usize>)>;

/// Press onset, where the press has died down (its quietest point before
/// anything else starts), and the release onset if any, in samples.
/// `None` when the segment holds no sound above the floor.
pub fn events(seg: &[f64], floor: f64) -> Events {
    let env = envelope(seg, ENV, 0.0);
    let top = env.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let press = env.iter().position(|v| *v > (floor * 10.0).max(top * 0.2))?;
    // The release: at least 40 ms on, the level climbs back well above the
    // lowest point the press's decay reached (not just a wobble in the decay).
    let (mut lowest, mut quiet) = (f64::INFINITY, press);
    for (i, &level) in env.iter().enumerate().skip(press) {
        if level < lowest {
            (lowest, quiet) = (level, i);
        }
        if i - press >= 40 && level > (lowest * 4.0).max(top * 0.1).max(floor * 8.0) {
            return Some((press * ENV, quiet * ENV, Some(i * ENV)));
        }
    }
    Some((press * ENV, seg.len(), None))
}

/// [`events`] for the big stabilized keys (space, enter, backspace, shift).
/// Their press is a soft touch, the hit ~30 ms later, then the stabilizer
/// rattling until the finger lifts, and the first rise after the touch is
/// not the release. Here the press peak is the loudest point of its first
/// 50 ms, and the release is the loudest event 60 ms or more after it,
/// starting where it climbs past a fifth of its own peak.
pub fn events_stabilized(seg: &[f64], floor: f64) -> Events {
    let env = envelope(seg, ENV, 0.0);
    let top = env.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let press = env.iter().position(|v| *v > (floor * 10.0).max(top * 0.2))?;
    let hit = press + argmax(&env[press..(press + 50).min(env.len())]);
    let from = hit + 60;
    if from >= env.len() {
        return Some((press * ENV, seg.len(), None));
    }
    let release_peak = from + argmax(&env[from..]);
    let lowest = env[hit..release_peak].iter().copied().fold(f64::INFINITY, f64::min);
    let level = env[release_peak];
    if level <= (lowest * 4.0).max(top * 0.1).max(floor * 8.0) {
        return Some((press * ENV, seg.len(), None));
    }
    let mut onset = release_peak;
    while onset > from && env[onset - 1] > level * 0.2 {
        onset -= 1;
    }
    let quiet = (hit..onset).fold(hit, |q, i| if env[i] < env[q] { i } else { q });
    Some((press * ENV, quiet * ENV, Some(onset * ENV)))
}

/// Cuts `x[start..end]` (clamped to the signal) with a 1 ms fade in and an 8 ms fade out.
pub fn cut(x: &[f64], start: i64, end: i64) -> Vec<f64> {
    let a = (start.max(0) as usize).min(x.len());
    let b = (end.max(start + 1).max(0) as usize).min(x.len()).max(a);
    let mut seg = x[a..b].to_vec();
    let fade_in = seg.len().min(RATE as usize / 1000);
    for (v, g) in seg.iter_mut().zip(linspace(0.0, 1.0, fade_in)) {
        *v *= g;
    }
    let fade_out = seg.len().min((RATE as f64 * 0.008) as usize);
    let from = seg.len() - fade_out;
    for (v, g) in seg[from..].iter_mut().zip(linspace(1.0, 0.0, fade_out)) {
        *v *= g;
    }
    seg
}

fn peak(t: &[f64]) -> f64 {
    t.iter().fold(0.0, |m, v| f64::max(m, v.abs()))
}

/// The `limit` takes closest to the group's median peak, within ±4 dB.
pub fn consistent(takes: Vec<Vec<f64>>, limit: usize) -> Vec<Vec<f64>> {
    if takes.is_empty() {
        return takes;
    }
    let peaks: Vec<f64> = takes.iter().map(|t| peak(t)).collect();
    let med = median(&peaks);
    let mut keep: Vec<(f64, Vec<f64>)> = takes
        .into_iter()
        .zip(&peaks)
        .filter(|(_, p)| (20.0 * (*p / med).log10()).abs() <= 4.0)
        .map(|(t, p)| ((p - med).abs(), t))
        .collect();
    keep.sort_by(|a, b| a.0.total_cmp(&b.0));
    keep.into_iter().take(limit).map(|(_, t)| t).collect()
}

/// Imports the Mechvibes pack in `pack` into `out`, printing how many takes each group kept.
pub fn import(pack: &Path, out: &Path, name: &str) -> Result<()> {
    let config_path = pack.join("config.json");
    let config: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(&config_path).with_context(|| format!("reading {}", config_path.display()))?,
    )?;
    let audio_file = config
        .get("audio_file")
        .and_then(|v| v.as_str())
        .context("config.json has no audio_file")?;
    let x = read_any(&pack.join(audio_file))?;

    let floor = quantile(&envelope(&x, ENV, 0.0), 0.2);
    let ms = |v: f64| (RATE as f64 * v / 1000.0) as i64;
    let mut press: BTreeMap<&str, Vec<Vec<f64>>> = BTreeMap::new();
    let mut release: BTreeMap<&str, Vec<Vec<f64>>> = BTreeMap::new();
    for s in slices(&config)? {
        let Some(group) = group_of(&s.key) else { continue };
        let (a, b) = (ms(s.start_ms), ms(s.end_ms));
        let len = x.len() as i64;
        let limit = if s.next_ms.is_infinite() { len } else { len.min(ms(s.next_ms) - ms(5.0)) };
        let find = if group == "generic" { events } else { events_stabilized };
        let Some((p, r)) = stroke(&x, a, b, limit, floor, find) else { continue };
        press.entry(group).or_default().push(p);
        if let Some(r) = r {
            release.entry(group).or_default().push(r);
        }
    }

    let desc = config.get("name").and_then(|v| v.as_str()).unwrap_or("");
    write_pack(out, name, &format!("Imported from Mechvibes ({desc})."), press, release)
}

/// One recorded stroke in `x[a..b]` cut into its press and, if heard, its
/// release. Nothing past `limit` is used (where the next stroke starts).
pub fn stroke(
    x: &[f64],
    a: i64,
    b: i64,
    limit: i64,
    floor: f64,
    find: fn(&[f64], f64) -> Events,
) -> Option<(Vec<f64>, Option<Vec<f64>>)> {
    let ms = |v: f64| (RATE as f64 * v / 1000.0) as i64;
    let lo = (a.max(0) as usize).min(x.len());
    let seg = &x[lo..(b.max(0) as usize).min(x.len()).max(lo)];
    let (p, quiet, r) = find(seg, floor)?;
    let (p, quiet) = (p as i64, quiet as i64);
    // The press ends where it has died down, before the finger lifts.
    let p_end = (a + quiet + ms(5.0)).min(a + p + ms(150.0)).min(limit);
    let press = cut(x, a + p - ms(2.0), p_end);
    let release = r.map(|r| {
        let r = r as i64;
        cut(x, a + r - ms(2.0), (a + r + ms(120.0)).min(limit))
    });
    Some((press, release))
}

/// Keeps the most consistent takes of each group and writes them, plus
/// `pack.toml`, to `out`, printing how many each group kept.
pub fn write_pack(
    out: &Path,
    name: &str,
    description: &str,
    press: BTreeMap<&str, Vec<Vec<f64>>>,
    release: BTreeMap<&str, Vec<Vec<f64>>>,
) -> Result<()> {
    let mut lines = vec![
        format!("name = {}", toml_string(name)),
        format!("description = {}", toml_string(description)),
        String::new(),
    ];
    for (kind, groups) in [("press", press), ("release", release)] {
        let mut entries = Vec::new();
        for (group, takes) in groups {
            let total = takes.len();
            let chosen = consistent(takes, max_takes(group));
            let mut files = Vec::new();
            for (i, t) in chosen.iter().enumerate() {
                let rel = format!("{kind}/{}_R{i}.wav", group.to_uppercase());
                write_wav(&out.join(&rel), t)?;
                files.push(format!("\"{rel}\""));
            }
            if !files.is_empty() {
                entries.push(format!("{group} = [{}]", files.join(", ")));
            }
            println!("{kind:8} {group:10} {:2} of {total} takes", chosen.len());
        }
        if !entries.is_empty() {
            lines.push(format!("[{kind}]"));
            lines.extend(entries);
            lines.push(String::new());
        }
    }
    fs::create_dir_all(out)?;
    fs::write(out.join("pack.toml"), lines.join("\n"))?;
    Ok(())
}

/// A TOML basic string, escaping quotes and backslashes.
pub fn toml_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A spacebar: a soft touch, the hit 25 ms later, stabilizer rattle, the release.
    fn spacebar() -> Vec<f64> {
        let mut x = vec![0.0; RATE as usize / 4];
        let mut add = |at_ms: usize, len_ms: usize, amp: f64| {
            let a = at_ms * ENV;
            for (i, v) in x[a..a + len_ms * ENV].iter_mut().enumerate() {
                *v += amp * (i as f64 * 0.6).sin() * (-(i as f64) / (len_ms * ENV) as f64 * 3.0).exp();
            }
        };
        add(5, 15, 0.25);
        add(30, 25, 1.0);
        for at in [65, 80, 95, 110] {
            add(at, 8, 0.12);
        }
        add(150, 30, 0.5);
        x
    }

    #[test]
    fn a_spacebar_s_rattle_is_not_its_release() {
        let x = spacebar();
        let (press, quiet, release) = events_stabilized(&x, 1e-5).unwrap();
        let ms = |s: usize| s / ENV;
        assert!(ms(press) <= 6, "press at {} ms", ms(press));
        let r = ms(release.expect("a release"));
        assert!((145..=152).contains(&r), "release at {r} ms");
        // The press ends at the lull after the hit, before the rattle.
        assert!(ms(quiet) > 45 && ms(quiet) < 66, "quiet at {} ms", ms(quiet));
        // The letters' finder stops at the touch and calls the hit or the rattle the release.
        let (_, _, early) = events(&x, 1e-5).unwrap();
        assert!(ms(early.unwrap()) < 140);
    }

    /// 1 ms-resolution burst of `ms` milliseconds at `amp`, starting at `at_ms`.
    fn burst(x: &mut [f64], at_ms: usize, ms: usize, amp: f64) {
        for (i, v) in x.iter_mut().enumerate().take((at_ms + ms) * ENV).skip(at_ms * ENV) {
            *v = amp * if i % 2 == 0 { 1.0 } else { -1.0 };
        }
    }

    #[test]
    fn finds_press_quiet_point_and_release_in_two_bursts() {
        let mut x = vec![0.0; 300 * ENV];
        burst(&mut x, 20, 10, 0.8); // press
        burst(&mut x, 180, 10, 0.4); // release 160 ms later
        let (p, quiet, r) = events(&x, 1e-4).unwrap();
        assert_eq!(p, 20 * ENV);
        assert!((30 * ENV..180 * ENV).contains(&quiet), "quiet at {quiet}");
        assert_eq!(r, Some(180 * ENV));
    }

    #[test]
    fn no_release_when_nothing_returns() {
        let mut x = vec![0.0; 300 * ENV];
        burst(&mut x, 20, 10, 0.8);
        let (p, _, r) = events(&x, 1e-4).unwrap();
        assert_eq!(p, 20 * ENV);
        assert_eq!(r, None);
    }

    #[test]
    fn silence_has_no_events() {
        assert_eq!(events(&vec![0.0; 100 * ENV], 1e-4), None);
    }

    #[test]
    fn consistency_filter_drops_outliers_and_keeps_the_closest() {
        let take = |amp: f64| vec![amp, -amp];
        // Median peak is 0.5; 0.1 is 14 dB under and 0.9 is 5 dB over: both go.
        let kept = consistent(vec![take(0.5), take(0.1), take(0.9), take(0.45), take(0.55)], 2);
        let peaks: Vec<f64> = kept.iter().map(|t| peak(t)).collect();
        assert_eq!(peaks, vec![0.5, 0.45]);
    }

    #[test]
    fn cut_fades_both_ends() {
        let y = cut(&vec![1.0; 2000], 100, 1500);
        assert_eq!(y.len(), 1400);
        assert_eq!(y[0], 0.0);
        assert_eq!(y[y.len() - 1], 0.0);
        assert_eq!(y[700], 1.0);
    }

    #[test]
    fn slices_dedupe_aliases_and_chain_next_starts() {
        let config: serde_json::Value = serde_json::from_str(
            r#"{"definitions": {
                "Enter": {"timing": [[500, 600]]},
                "KeyA": {"timing": [[0, 100]]},
                "NumpadEnter": {"timing": [[500, 600]]},
                "KeyB": {"timing": [[250, 350]]}}}"#,
        )
        .unwrap();
        let s = slices(&config).unwrap();
        let keys: Vec<_> = s.iter().map(|s| s.key.as_str()).collect();
        assert_eq!(keys, ["KeyA", "KeyB", "Enter"]);
        assert_eq!(s[0].next_ms, 250.0);
        assert!(s[2].next_ms.is_infinite());
    }

    #[test]
    fn groups() {
        assert_eq!(group_of("KeyQ"), Some("generic"));
        assert_eq!(group_of("ShiftLeft"), Some("modifier"));
        assert_eq!(group_of("CapsLock"), Some("modifier"));
        assert_eq!(group_of("F1"), None);
    }
}
