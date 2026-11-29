//! Turning a microphone recording plus the key events of the same session
//! into a keymesh pack: find each press and release in the audio, cut it,
//! drop the bad ones, keep the most consistent takes, write the pack.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use keymesh_variation::{KeyClass, StrokeKind};

/// One key going down (and maybe back up), on the audio's timeline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyMark {
    pub class: KeyClass,
    pub pressed_s: f64,
    pub released_s: Option<f64>,
}

/// A cut sound, ready to become a WAV in the pack.
#[derive(Debug, Clone, PartialEq)]
pub struct Take {
    pub class: KeyClass,
    pub kind: StrokeKind,
    pub data: Vec<f32>,
    pub peak: f32,
}

/// Why sounds were left out, for the session summary.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Rejected {
    pub silent: usize,
    pub too_quiet: usize,
    pub clipped: usize,
    pub double_hit: usize,
}

const ENV_MS: f64 = 1.0;
const PRE_ROLL_MS: f64 = 3.0;
const PRESS_SEARCH: (f64, f64) = (-30.0, 150.0);
const RELEASE_SEARCH: (f64, f64) = (-10.0, 120.0);
const PRESS_MAX_MS: f64 = 250.0;
const RELEASE_MAX_MS: f64 = 200.0;
const GAP_BEFORE_NEXT_MS: f64 = 5.0;
const FADE_OUT_MS: f64 = 10.0;
const CLIP: f32 = 0.98;

/// Takes kept per group: generic gets the most variety.
pub fn takes_wanted(class: KeyClass) -> usize {
    if class == KeyClass::Generic { 8 } else { 3 }
}

/// Finds and cuts every press and release around its key event.
pub fn extract(audio: &[f32], rate: u32, marks: &[KeyMark]) -> (Vec<Take>, Rejected) {
    let env = envelope(audio, rate);
    let floor = noise_floor(&env);
    let mut marks = marks.to_vec();
    marks.sort_by(|a, b| a.pressed_s.total_cmp(&b.pressed_s));

    let mut takes = Vec::new();
    let mut rejected = Rejected::default();
    for (i, m) in marks.iter().enumerate() {
        let next_press = marks.get(i + 1).map(|n| n.pressed_s);
        let press_limit = [m.released_s, next_press].into_iter().flatten().fold(f64::INFINITY, f64::min);
        let cut = Cut { audio, env: &env, rate, floor };
        match cut.find(m.pressed_s, press_limit, PRESS_SEARCH, PRESS_MAX_MS, 10.0) {
            Ok(data) => takes.push(take(m.class, StrokeKind::Press, data)),
            Err(reason) => reason.count(&mut rejected),
        }
        if let Some(r) = m.released_s {
            match cut.find(r, next_press.unwrap_or(f64::INFINITY), RELEASE_SEARCH, RELEASE_MAX_MS, 6.0) {
                Ok(data) => takes.push(take(m.class, StrokeKind::Release, data)),
                Err(reason) => reason.count(&mut rejected),
            }
        }
    }
    (takes, rejected)
}

/// Keeps, per group and kind, the takes whose level is closest to the
/// group's median: consistent, without the odd too-hard or too-soft one.
pub fn choose(takes: Vec<Take>) -> Vec<Take> {
    let mut groups: BTreeMap<(u8, u8), Vec<Take>> = BTreeMap::new();
    for t in takes {
        groups.entry((class_index(t.class), (t.kind == StrokeKind::Release) as u8)).or_default().push(t);
    }
    groups
        .into_values()
        .flat_map(|mut group| {
            let wanted = takes_wanted(group[0].class);
            let mut levels: Vec<f32> = group.iter().map(|t| t.peak).collect();
            levels.sort_by(f32::total_cmp);
            let median = levels[levels.len() / 2];
            group.sort_by(|a, b| (a.peak - median).abs().total_cmp(&(b.peak - median).abs()));
            group.truncate(wanted);
            group
        })
        .collect()
}

/// Writes `dir/pack.toml` plus `press/` and `release/` WAVs.
pub fn write_pack(dir: &Path, name: &str, rate: u32, takes: &[Take]) -> std::io::Result<()> {
    let mut lists: BTreeMap<(&str, &str), Vec<String>> = BTreeMap::new();
    for kind in ["press", "release"] {
        fs::create_dir_all(dir.join(kind))?;
    }
    for t in takes {
        let kind = if t.kind == StrokeKind::Press { "press" } else { "release" };
        let group = group_name(t.class);
        let list = lists.entry((kind, group)).or_default();
        let file = format!("{kind}/{}_R{}.wav", group.to_uppercase(), list.len());
        write_wav(&dir.join(&file), rate, &t.data)?;
        list.push(file);
    }
    let mut toml = format!("name = \"{}\"\ndescription = \"Recorded with keymesh-record.\"\n", name.replace('"', "'"));
    for kind in ["press", "release"] {
        let entries: Vec<String> = lists
            .iter()
            .filter(|((k, _), _)| *k == kind)
            .map(|((_, g), files)| {
                let quoted: Vec<String> = files.iter().map(|f| format!("\"{f}\"")).collect();
                format!("{g} = [{}]", quoted.join(", "))
            })
            .collect();
        if !entries.is_empty() {
            toml.push_str(&format!("\n[{kind}]\n{}\n", entries.join("\n")));
        }
    }
    fs::write(dir.join("pack.toml"), toml)
}

pub fn group_name(class: KeyClass) -> &'static str {
    match class {
        KeyClass::Generic => "generic",
        KeyClass::Space => "space",
        KeyClass::Enter => "enter",
        KeyClass::Backspace => "backspace",
        KeyClass::Modifier => "modifier",
    }
}

fn class_index(class: KeyClass) -> u8 {
    match class {
        KeyClass::Generic => 0,
        KeyClass::Space => 1,
        KeyClass::Enter => 2,
        KeyClass::Backspace => 3,
        KeyClass::Modifier => 4,
    }
}

enum Reject {
    Silent,
    TooQuiet,
    Clipped,
    DoubleHit,
}

impl Reject {
    fn count(self, r: &mut Rejected) {
        match self {
            Reject::Silent => r.silent += 1,
            Reject::TooQuiet => r.too_quiet += 1,
            Reject::Clipped => r.clipped += 1,
            Reject::DoubleHit => r.double_hit += 1,
        }
    }
}

struct Cut<'a> {
    audio: &'a [f32],
    env: &'a [f32],
    rate: u32,
    floor: f32,
}

impl Cut<'_> {
    /// The sound starting near `at_s`, ending before `limit_s`.
    /// `snr` is how far above the noise floor it must rise, as a ratio.
    fn find(&self, at_s: f64, limit_s: f64, (before, after): (f64, f64), max_ms: f64, snr: f32) -> Result<Vec<f32>, Reject> {
        let ms = |s: f64| (s * 1000.0 / ENV_MS).round().max(0.0) as usize; // seconds → envelope index
        let limit = ms(limit_s - GAP_BEFORE_NEXT_MS / 1000.0).min(self.env.len());
        let lo = ms(at_s + before / 1000.0).min(limit);
        let hi = ms(at_s + after / 1000.0).min(limit);
        if hi <= lo {
            return Err(Reject::Silent);
        }
        let window = &self.env[lo..hi];
        let local_max = window.iter().fold(0f32, |m, v| m.max(*v));
        let threshold = (self.floor * snr).max(local_max * 0.15);
        let Some(onset) = window.iter().position(|&v| v > threshold && v > self.floor * snr).map(|i| lo + i) else {
            return Err(Reject::Silent);
        };

        let end_limit = (onset + (max_ms / ENV_MS) as usize).min(limit).max(onset + 1);
        let segment = &self.env[onset..end_limit];
        let peak_env = segment.iter().fold(0f32, |m, v| m.max(*v));
        if peak_env < self.floor * snr * 3.0 {
            return Err(Reject::TooQuiet);
        }
        // A second hit: the level falls well below the peak, then climbs back.
        let peak_at = segment.iter().position(|&v| v == peak_env).unwrap_or(0);
        let mut lowest = peak_env;
        for &v in &segment[peak_at..] {
            lowest = lowest.min(v);
            if lowest < peak_env * 0.3 && v > peak_env * 0.6 {
                return Err(Reject::DoubleHit);
            }
        }
        // Stop once it has settled into the noise for good.
        let last_loud = segment.iter().rposition(|&v| v > self.floor * 4.0).unwrap_or(0);
        let end_env = onset + (last_loud + 5).min(segment.len());

        let frames_per_env = self.rate as f64 * ENV_MS / 1000.0;
        let start = ((onset as f64 * frames_per_env) - PRE_ROLL_MS / 1000.0 * self.rate as f64).max(0.0) as usize;
        let end = ((end_env as f64 * frames_per_env) as usize).min(self.audio.len());
        let data = &self.audio[start..end.max(start + 1)];
        if data.iter().any(|v| v.abs() >= CLIP) {
            return Err(Reject::Clipped);
        }
        Ok(faded(data.to_vec(), self.rate))
    }
}

fn take(class: KeyClass, kind: StrokeKind, data: Vec<f32>) -> Take {
    let peak = data.iter().fold(0f32, |m, v| m.max(v.abs()));
    Take { class, kind, data, peak }
}

/// RMS in 1 ms windows.
fn envelope(audio: &[f32], rate: u32) -> Vec<f32> {
    let w = ((rate as f64 * ENV_MS / 1000.0) as usize).max(1);
    audio.chunks(w).map(|c| (c.iter().map(|v| v * v).sum::<f32>() / c.len() as f32).sqrt()).collect()
}

/// The room's level: the quiet fifth of the recording.
fn noise_floor(env: &[f32]) -> f32 {
    let mut sorted = env.to_vec();
    sorted.sort_by(f32::total_cmp);
    sorted.get(sorted.len() / 5).copied().unwrap_or(0.0).max(1e-5)
}

fn faded(mut data: Vec<f32>, rate: u32) -> Vec<f32> {
    let n_in = (rate as usize / 1000).min(data.len());
    for (i, x) in data.iter_mut().take(n_in).enumerate() {
        *x *= i as f32 / n_in as f32;
    }
    let n_out = ((rate as f64 * FADE_OUT_MS / 1000.0) as usize).min(data.len());
    let len = data.len();
    for i in 0..n_out {
        data[len - n_out + i] *= 1.0 - (i + 1) as f32 / n_out as f32;
    }
    data
}

fn write_wav(path: &Path, rate: u32, data: &[f32]) -> std::io::Result<()> {
    let spec = hound::WavSpec { channels: 1, sample_rate: rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).map_err(std::io::Error::other)?;
    for &x in data {
        w.write_sample((x.clamp(-1.0, 1.0) * i16::MAX as f32) as i16).map_err(std::io::Error::other)?;
    }
    w.finalize().map_err(std::io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::rngs::SmallRng;
    use rand::{RngExt, SeedableRng};

    const RATE: u32 = 48_000;

    /// A room: soft noise, with decaying bursts at the given times (s, level).
    fn room(secs: f64, bursts: &[(f64, f32)], seed: u64) -> Vec<f32> {
        let mut rng = SmallRng::seed_from_u64(seed);
        let mut audio: Vec<f32> = (0..(secs * RATE as f64) as usize).map(|_| rng.random_range(-0.001..0.001)).collect();
        for &(at, level) in bursts {
            let start = (at * RATE as f64) as usize;
            for i in 0..(RATE as usize / 20) {
                let decay = (-(i as f32) / 300.0).exp();
                if let Some(s) = audio.get_mut(start + i) {
                    *s += rng.random_range(-1.0..1.0) * level * decay;
                }
            }
        }
        audio
    }

    fn mark(class: KeyClass, pressed: f64, released: f64) -> KeyMark {
        KeyMark { class, pressed_s: pressed, released_s: Some(released) }
    }

    #[test]
    fn finds_presses_and_releases_near_their_events() {
        // Sound arrives 12 ms after the key event (mic latency); release is softer.
        let bursts: Vec<(f64, f32)> = (0..5).flat_map(|i| {
            let t = 1.0 + i as f64;
            [(t + 0.012, 0.5), (t + 0.3 + 0.012, 0.15)]
        }).collect();
        let audio = room(7.0, &bursts, 1);
        let marks: Vec<KeyMark> = (0..5).map(|i| mark(KeyClass::Generic, 1.0 + i as f64, 1.3 + i as f64)).collect();
        let (takes, rejected) = extract(&audio, RATE, &marks);
        assert_eq!(rejected, Rejected::default());
        assert_eq!(takes.iter().filter(|t| t.kind == StrokeKind::Press).count(), 5);
        assert_eq!(takes.iter().filter(|t| t.kind == StrokeKind::Release).count(), 5);
        for t in &takes {
            // Pre-roll kept, then the hit within the first few ms.
            let peak_at = t.data.iter().position(|v| v.abs() == t.peak).unwrap() as f64 / RATE as f64 * 1000.0;
            assert!(peak_at < 8.0, "peak at {peak_at} ms");
            assert!(t.data.len() < RATE as usize / 4, "too long: {} ms", t.data.len() * 1000 / RATE as usize);
        }
    }

    #[test]
    fn rejects_silence_clipping_and_double_hits() {
        let audio = room(6.0, &[(2.01, 3.0), (3.01, 0.5), (3.06, 0.5)], 2);
        let marks = [
            mark(KeyClass::Generic, 1.0, 1.2), // no sound
            mark(KeyClass::Generic, 2.0, 2.2), // clipped
            mark(KeyClass::Generic, 3.0, 3.2), // double hit
        ];
        let (takes, rejected) = extract(&audio, RATE, &marks);
        assert!(takes.iter().all(|t| t.kind == StrokeKind::Release) || takes.is_empty());
        assert_eq!((rejected.clipped, rejected.double_hit), (1, 1));
        assert!(rejected.silent >= 1);
    }

    #[test]
    fn keeps_the_most_consistent_takes() {
        let mut takes: Vec<Take> = (0..12).map(|i| take(KeyClass::Generic, StrokeKind::Press, vec![0.0, 0.3 + i as f32 * 0.001])).collect();
        takes.push(take(KeyClass::Generic, StrokeKind::Press, vec![0.0, 0.9])); // outlier
        takes.push(take(KeyClass::Space, StrokeKind::Press, vec![0.2]));
        let chosen = choose(takes);
        let generic: Vec<&Take> = chosen.iter().filter(|t| t.class == KeyClass::Generic).collect();
        assert_eq!(generic.len(), 8);
        assert!(generic.iter().all(|t| t.peak < 0.5), "outlier kept");
        assert_eq!(chosen.iter().filter(|t| t.class == KeyClass::Space).count(), 1);
    }

    #[test]
    fn writes_a_pack_the_loader_understands() {
        let dir = std::env::temp_dir().join(format!("keymesh-record-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let takes = vec![
            take(KeyClass::Generic, StrokeKind::Press, vec![0.1; 480]),
            take(KeyClass::Generic, StrokeKind::Press, vec![0.2; 480]),
            take(KeyClass::Space, StrokeKind::Release, vec![0.1; 480]),
        ];
        write_pack(&dir, "My \"board\"", RATE, &takes).unwrap();
        let toml = fs::read_to_string(dir.join("pack.toml")).unwrap();
        assert!(toml.contains("name = \"My 'board'\""));
        assert!(toml.contains("generic = [\"press/GENERIC_R0.wav\", \"press/GENERIC_R1.wav\"]"));
        assert!(toml.contains("[release]\nspace = [\"release/SPACE_R0.wav\"]"));
        assert!(dir.join("press/GENERIC_R1.wav").is_file());
        fs::remove_dir_all(&dir).unwrap();
    }
}
