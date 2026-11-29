//! Sound packs: loading samples and turning strokes into voices.
//!
//! A pack is a folder with a `pack.toml` manifest and WAV files:
//!
//! ```toml
//! name = "Cream"
//! [press]
//! generic = ["press/GENERIC_R0.wav", "press/GENERIC_R1.wav"]  # required
//! space = ["press/SPACE.wav"]                                 # optional
//! [release]                                                   # optional
//! generic = ["release/GENERIC.wav"]
//! [body]                                                      # optional
//! tune = 1.0     # scales the body's frequencies
//! decay = 1.0    # scales how long it rings
//! level = 1.0    # scales how loud it rings
//! modes = [{ freq = 190.0, t60 = 0.09, gain = 1.0 }]  # skip analysis
//! ```
//!
//! Groups are `generic`, `space`, `enter`, `backspace` and `modifier`; any
//! missing group falls back to `generic`. Several files in a group are takes,
//! picked at random without repeating the last one. With no release samples
//! at all, releases are derived from the press samples.
//!
//! Loading turns each recording into a **click** (lead-in capped, hit, a few
//! ms after, faded) and learns the keyboard's shared **body** from what came
//! after the hit. Groups are level-calibrated against `generic`, so loudness
//! differences between keys come from the variation model, not from how the
//! recording happened to be made.

use std::collections::HashMap;
use std::io::{self, Cursor};
use std::path::Path;
use std::sync::Arc;

use keymesh_variation::{Key, KeyClass, Stroke, StrokeKind};
use rand::rngs::SmallRng;
use rand::{RngExt, SeedableRng};
use serde::{Deserialize, Serialize};

use crate::body::{self, Body, BodyModel, Mode};
use crate::dsp::{Biquad, db_to_gain};
use crate::mixer::VoiceSpec;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SampleId(pub u16);

#[derive(Clone)]
struct Sample {
    data: Vec<f32>,
    rate: u32,
}

/// All clicks of a pack (mono f32) plus its body.
pub struct SampleBank {
    samples: Vec<Sample>,
    body: BodyModel,
}

impl SampleBank {
    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    pub fn data(&self, id: SampleId) -> &[f32] {
        &self.samples[id.0 as usize].data
    }

    pub fn rate(&self, id: SampleId) -> u32 {
        self.samples[id.0 as usize].rate
    }

    pub fn body(&self) -> &BodyModel {
        &self.body
    }
}

/// How a stroke maps onto the sound.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToneConfig {
    /// Intensity: each value is the change at full intensity (1.4); the
    /// opposite at 0.6.
    pub volume_db: f32,
    pub brightness_db: f32,
    pub transient_db: f32,
    pub pitch: f32,
    pub release_db: f32,
    /// Release intensity that counts as "normal" (matches `release_ratio`).
    pub release_nominal: f32,
    /// Overall level of clicks and body together.
    pub output_db: f32,

    /// Body: level offset, frequency scale (< 1 = deeper), decay scale.
    pub body_db: f32,
    pub body_tune: f32,
    pub body_decay: f32,
    /// How much less a release excites the body than a press.
    pub release_body_db: f32,

    /// Click level of a fully fused stroke.
    pub fusion_click_db: f32,
    /// Click level of a fully partial (fast same-key) stroke.
    pub partial_click_db: f32,

    /// Scales the key-travel delay before the click (0 turns it off).
    pub travel: f32,
    /// Travel noise level relative to the click.
    pub approach_db: f32,

    /// How much quieter a key at the far edge is in the opposite ear (0 = mono).
    pub stereo_db: f32,
}

impl Default for ToneConfig {
    fn default() -> Self {
        ToneConfig {
            volume_db: 3.0,
            brightness_db: 3.0,
            transient_db: 2.0,
            pitch: 0.015,
            release_db: -6.0,
            release_nominal: 0.6,
            output_db: 4.0,

            body_db: 0.0,
            body_tune: 1.0,
            body_decay: 1.0,
            release_body_db: -6.0,

            fusion_click_db: -18.0,
            partial_click_db: -3.0,

            travel: 1.0,
            approach_db: -30.0,

            stereo_db: 6.0,
        }
    }
}

/// Turns a stroke into a voice. The seam that lets synthesis replace samples
/// later without touching the variation rules.
pub trait SoundSource: Send {
    fn voice(&mut self, key: Key, stroke: &Stroke) -> VoiceSpec;
    fn bank(&self) -> Arc<SampleBank>;
}

#[derive(Debug, Deserialize)]
struct Manifest {
    name: String,
    #[serde(default)]
    description: String,
    press: HashMap<String, Vec<String>>,
    #[serde(default)]
    release: HashMap<String, Vec<String>>,
    #[serde(default)]
    body: BodyManifest,
}

#[derive(Debug, Deserialize)]
#[serde(default)]
struct BodyManifest {
    tune: f32,
    decay: f32,
    level: f32,
    modes: Option<Vec<Mode>>,
}

impl Default for BodyManifest {
    fn default() -> Self {
        BodyManifest { tune: 1.0, decay: 1.0, level: 1.0, modes: None }
    }
}

#[derive(Debug)]
pub enum PackError {
    Io(String, io::Error),
    Manifest(String),
    Wav(String, String),
}

impl std::fmt::Display for PackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PackError::Io(path, e) => write!(f, "{path}: {e}"),
            PackError::Manifest(e) => write!(f, "pack.toml: {e}"),
            PackError::Wav(path, e) => write!(f, "{path}: {e}"),
        }
    }
}

impl std::error::Error for PackError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Group {
    Generic,
    Space,
    Enter,
    Backspace,
    Modifier,
}

impl Group {
    const ALL: [Group; 5] = [Group::Generic, Group::Space, Group::Enter, Group::Backspace, Group::Modifier];

    fn name(self) -> &'static str {
        match self {
            Group::Generic => "generic",
            Group::Space => "space",
            Group::Enter => "enter",
            Group::Backspace => "backspace",
            Group::Modifier => "modifier",
        }
    }

    fn of(class: KeyClass) -> Group {
        match class {
            KeyClass::Generic => Group::Generic,
            KeyClass::Space => Group::Space,
            KeyClass::Enter => Group::Enter,
            KeyClass::Backspace => Group::Backspace,
            KeyClass::Modifier => Group::Modifier,
        }
    }
}

struct Takes {
    ids: Vec<SampleId>,
    last: Option<usize>,
    /// Release made from a press sample: plays a bit higher and softer.
    derived: bool,
}

/// What the pack learned about itself while loading.
#[derive(Debug, Clone, PartialEq)]
pub struct PackReport {
    /// Gain applied to each group to match `generic`, in dB.
    pub calibration_db: Vec<(String, f32)>,
    pub body_analyzed: bool,
}

pub struct SamplePack {
    pub name: String,
    pub description: String,
    bank: Arc<SampleBank>,
    base_body: BodyModel,
    body_manifest: (f32, f32, f32),
    press: HashMap<Group, Takes>,
    release: HashMap<Group, Takes>,
    tone: ToneConfig,
    round_robin: bool,
    rng: SmallRng,
    report: PackReport,
}

const DERIVED_RATE: f32 = 1.15;
const DERIVED_DB: f32 = -3.0;
/// Recorded lead-in kept before the hit, at most.
const LEAD_IN_MS: f32 = 6.0;
/// How much of the recording after the hit belongs to the click: enough to
/// keep the recording's own high-frequency texture.
const CLICK_AFTER_PEAK_MS: f32 = 30.0;
const CLICK_FADE_MS: f32 = 12.0;
/// Window after the click used to calibrate the body's level.
const BODY_WINDOW_MS: f32 = 25.0;
const MAX_CALIBRATION_DB: f32 = 18.0;
/// The body supports the click; its peak never goes above this share of it.
const BODY_MAX_RELATIVE_PEAK: f32 = 0.35;
const SINGLE_TAKE_OFFSET_MS: f32 = 1.5;

/// A decoded recording, split at its hit.
struct Recording {
    full: Vec<f32>,
    rate: u32,
    click_end: usize,
}

impl SamplePack {
    pub fn from_dir(dir: &Path, tone: ToneConfig, seed: u64) -> Result<Self, PackError> {
        Self::load(&|path| std::fs::read(dir.join(path)), tone, seed)
    }

    /// Loads a pack through `read`, which returns a file's bytes by its path
    /// inside the pack (e.g. `"pack.toml"`). Lets the app embed a pack.
    pub fn load(
        read: &dyn Fn(&str) -> io::Result<Vec<u8>>,
        tone: ToneConfig,
        seed: u64,
    ) -> Result<Self, PackError> {
        let raw = read("pack.toml").map_err(|e| PackError::Io("pack.toml".into(), e))?;
        let text = String::from_utf8(raw).map_err(|e| PackError::Manifest(e.to_string()))?;
        let manifest: Manifest = toml::from_str(&text).map_err(|e| PackError::Manifest(e.to_string()))?;

        let load_files = |files: &[String]| -> Result<Vec<Recording>, PackError> {
            files
                .iter()
                .map(|path| {
                    let bytes = read(path).map_err(|e| PackError::Io(path.clone(), e))?;
                    decode_wav(&bytes).map_err(|e| PackError::Wav(path.clone(), e))
                })
                .collect()
        };
        let mut press_rec: Vec<(Group, Vec<Recording>)> = Vec::new();
        let mut release_rec: Vec<(Group, Vec<Recording>)> = Vec::new();
        for group in Group::ALL {
            if let Some(files) = manifest.press.get(group.name()).filter(|f| !f.is_empty()) {
                press_rec.push((group, load_files(files)?));
            }
            if let Some(files) = manifest.release.get(group.name()).filter(|f| !f.is_empty()) {
                release_rec.push((group, load_files(files)?));
            }
        }
        let Some(generic_press) = press_rec.iter().find(|(g, _)| *g == Group::Generic) else {
            return Err(PackError::Manifest("[press] needs a non-empty `generic` list".into()));
        };

        // The body, learned from what rings after each generic press.
        let tails: Vec<(&[f32], u32, usize)> =
            generic_press.1.iter().map(|r| (r.full.as_slice(), r.rate, r.click_end)).collect();
        let (modes, body_analyzed) = match &manifest.body.modes {
            Some(modes) if !modes.is_empty() => (modes.clone(), false),
            _ => (body::analyze(&tails), true),
        };

        // Clicks, calibrated per group against generic.
        let mut samples: Vec<Sample> = Vec::new();
        let mut calibration_db = Vec::new();
        let mut press = HashMap::new();
        let mut release = HashMap::new();
        for (kind, recs, map) in [("press", &press_rec, &mut press), ("release", &release_rec, &mut release)] {
            let reference = recs.iter().find(|(g, _)| *g == Group::Generic).map(|(_, r)| loudness(r));
            for (group, recordings) in recs.iter() {
                let gain_db = match reference {
                    Some(reference) if *group != Group::Generic => {
                        (20.0 * (reference / loudness(recordings).max(1e-9)).log10())
                            .clamp(-MAX_CALIBRATION_DB, MAX_CALIBRATION_DB)
                    }
                    _ => 0.0,
                };
                if gain_db.abs() > 0.05 {
                    calibration_db.push((format!("{kind}.{}", group.name()), gain_db));
                }
                let gain = db_to_gain(gain_db);
                let ids = recordings
                    .iter()
                    .map(|r| {
                        let data = r.full[..r.click_end].iter().map(|x| x * gain).collect();
                        samples.push(Sample { data: fade_out(data, r.rate), rate: r.rate });
                        SampleId((samples.len() - 1) as u16)
                    })
                    .collect();
                map.insert(*group, Takes { ids, last: None, derived: false });
            }
        }

        if release.is_empty() {
            let groups: Vec<(Group, SampleId)> = press.iter().map(|(g, t)| (*g, t.ids[0])).collect();
            for (group, id) in groups {
                let derived = derive_release(&samples[id.0 as usize]);
                samples.push(derived);
                let id = SampleId((samples.len() - 1) as u16);
                release.insert(group, Takes { ids: vec![id], last: None, derived: true });
            }
        }

        let generic_click = &samples[press[&Group::Generic].ids[0].0 as usize];
        let base_body = calibrate_body(modes, &generic_press.1[0], generic_click);
        let body_manifest = (manifest.body.tune, manifest.body.decay, manifest.body.level);
        let body = effective_body(&base_body, body_manifest, &tone);

        Ok(SamplePack {
            name: manifest.name,
            description: manifest.description,
            bank: Arc::new(SampleBank { samples, body }),
            base_body,
            body_manifest,
            press,
            release,
            tone,
            round_robin: true,
            rng: SmallRng::seed_from_u64(seed),
            report: PackReport { calibration_db, body_analyzed },
        })
    }

    pub fn has_derived_releases(&self) -> bool {
        self.release.values().any(|t| t.derived)
    }

    pub fn report(&self) -> &PackReport {
        &self.report
    }

    /// The body as it plays, after the pack's and the config's adjustments.
    pub fn body(&self) -> &BodyModel {
        self.bank.body()
    }

    /// Body changes rebuild the bank: hand the new `bank()` to the engine.
    pub fn set_tone(&mut self, tone: ToneConfig) {
        let body = effective_body(&self.base_body, self.body_manifest, &tone);
        if body != *self.bank.body() {
            self.bank = Arc::new(SampleBank { samples: self.bank.samples.clone(), body });
        }
        self.tone = tone;
    }

    /// Off: always the first take of each group (the robotic baseline).
    pub fn set_round_robin(&mut self, on: bool) {
        self.round_robin = on;
    }
}

impl SoundSource for SamplePack {
    fn voice(&mut self, key: Key, stroke: &Stroke) -> VoiceSpec {
        let group = Group::of(key.class);
        let tone = &self.tone;
        let press = stroke.kind == StrokeKind::Press;
        let (map, n, offset_db, body_db) = if press {
            (&mut self.press, (stroke.intensity - 1.0) / 0.4, 0.0, tone.body_db)
        } else {
            (
                &mut self.release,
                (stroke.intensity / tone.release_nominal.max(0.05) - 1.0) / 0.4,
                tone.release_db,
                tone.body_db + tone.release_db + tone.release_body_db,
            )
        };
        let n = n.clamp(-1.0, 1.0);
        let takes = if map.contains_key(&group) { map.get_mut(&group) } else { map.get_mut(&Group::Generic) };
        let takes = takes.expect("generic group always present");

        let index = if self.round_robin { pick(&mut self.rng, takes.ids.len(), takes.last) } else { 0 };
        takes.last = Some(index);
        let single = takes.ids.len() == 1;
        let (rate_mul, derived_db) = if takes.derived { (DERIVED_RATE, DERIVED_DB) } else { (1.0, 0.0) };

        let pan = (key.x as f32 / 100.0).clamp(-1.0, 1.0);
        let partial = stroke.partial.clamp(0.0, 1.0);
        let fusion = stroke.fusion.clamp(0.0, 1.0);
        let level_db = tone.volume_db * n + tone.output_db;
        let click_db = level_db + offset_db + derived_db + tone.fusion_click_db * fusion + tone.partial_click_db * partial;
        let body_gain = db_to_gain(level_db + body_db) * (1.0 - 0.4 * partial);

        // Harder strokes travel faster; partial ones travel less.
        let travel_ms = if press { tone.travel * (6.0 - 3.5 * (n + 1.0) / 2.0) * (1.0 - 0.5 * partial) } else { 0.0 };
        let offset_ms = if single && self.round_robin { self.rng.random_range(0.0..SINGLE_TAKE_OFFSET_MS) } else { 0.0 };

        VoiceSpec {
            sample: takes.ids[index],
            rate: stroke.pitch * (1.0 + tone.pitch * n) * rate_mul,
            gain: db_to_gain(click_db),
            body: body_gain,
            shelf_db: tone.brightness_db * n,
            transient_db: tone.transient_db * n * (1.0 - partial),
            delay_ms: travel_ms.max(0.0),
            approach: if travel_ms > 0.0 { db_to_gain(tone.approach_db + level_db) * (1.0 - fusion) } else { 0.0 },
            offset_ms,
            length: 1.0 - 0.4 * partial,
            left: db_to_gain(-tone.stereo_db * pan.max(0.0)),
            right: db_to_gain(-tone.stereo_db * (-pan).max(0.0)),
        }
    }

    fn bank(&self) -> Arc<SampleBank> {
        self.bank.clone()
    }
}

fn effective_body(base: &BodyModel, (tune, decay, level): (f32, f32, f32), tone: &ToneConfig) -> BodyModel {
    base.adjusted(tune * tone.body_tune, decay * tone.body_decay, level * db_to_gain(tone.body_db))
}

/// Sets the body's level so that one generic stroke rings like its recording
/// did right after the click, and records its peak as the energy reference.
fn calibrate_body(modes: Vec<Mode>, recording: &Recording, click: &Sample) -> BodyModel {
    let unit = BodyModel { modes, level: 1.0, reference: f32::MAX };
    let window = (click.rate as f32 * BODY_WINDOW_MS / 1000.0) as usize;
    let start = recording.click_end;
    let end = (start + window).min(recording.full.len());

    let mut body = Body::new(&unit, click.rate);
    let simulated: Vec<f32> = (0..start + window)
        .map(|i| body.process(click.data.get(i).copied().unwrap_or(0.0)))
        .collect();
    let rms = |s: &[f32]| (s.iter().map(|v| v * v).sum::<f32>() / s.len().max(1) as f32).sqrt();
    let sim = rms(&simulated[start..start + window]);
    let level = if end > start + window / 4 && sim > 1e-9 {
        rms(&recording.full[start..end]) / sim
    } else {
        // Recording too short after the hit: ring at a fifth of the click.
        let click_peak = click.data.iter().fold(0f32, |m, v| m.max(v.abs()));
        let sim_peak = simulated.iter().fold(0f32, |m, v| m.max(v.abs()));
        0.2 * click_peak / sim_peak.max(1e-9)
    };
    // A bounce or rattle right after the click can inflate the match; cap it.
    let click_peak = click.data.iter().fold(0f32, |m, v| m.max(v.abs()));
    let sim_peak = simulated.iter().fold(0f32, |m, v| m.max(v.abs())).max(1e-9);
    let level = level.min(BODY_MAX_RELATIVE_PEAK * click_peak / sim_peak);
    BodyModel { modes: unit.modes, level, reference: (sim_peak * level).max(1e-6) }
}

/// Average loudness of a group's hits (RMS over the first 10 ms of the click).
fn loudness(recordings: &[Recording]) -> f32 {
    let values: Vec<f32> = recordings
        .iter()
        .map(|r| {
            let peak = peak_index(&r.full[..r.click_end]);
            let lead = (r.rate as usize * 2 / 1000).min(peak);
            let end = (peak + r.rate as usize / 100).min(r.click_end);
            let s = &r.full[peak - lead..end];
            (s.iter().map(|v| v * v).sum::<f32>() / s.len().max(1) as f32).sqrt()
        })
        .collect();
    values.iter().sum::<f32>() / values.len().max(1) as f32
}

/// Random take, never the same as `last` when there is a choice.
fn pick(rng: &mut SmallRng, len: usize, last: Option<usize>) -> usize {
    match (len, last) {
        (0 | 1, _) => 0,
        (n, Some(last)) => {
            let i = rng.random_range(0..n - 1);
            if i >= last { i + 1 } else { i }
        }
        (n, None) => rng.random_range(0..n),
    }
}

fn peak_index(data: &[f32]) -> usize {
    data.iter().enumerate().fold((0, 0f32), |(bi, bv), (i, &v)| if v.abs() > bv { (i, v.abs()) } else { (bi, bv) }).0
}

fn decode_wav(bytes: &[u8]) -> Result<Recording, String> {
    let mut reader = hound::WavReader::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let spec = reader.spec();
    let channels = spec.channels.max(1) as usize;
    let interleaved: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>(),
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1i64 << (spec.bits_per_sample - 1)) as f32;
            reader.samples::<i32>().map(|s| s.map(|v| v as f32 * scale)).collect()
        }
    }
    .map_err(|e| e.to_string())?;
    let mono: Vec<f32> = interleaved
        .chunks(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect();
    if mono.is_empty() {
        return Err("empty audio".into());
    }
    Ok(split(mono, spec.sample_rate))
}

/// Trims silence gently, caps the lead-in before the hit, and marks where the
/// click ends (a few ms after the hit).
fn split(data: Vec<f32>, rate: u32) -> Recording {
    let ms = |v: f32| (rate as f32 * v / 1000.0) as usize;
    let full = trim_leading_silence(data, rate);
    let peak = peak_index(&full);
    let full = if peak > ms(LEAD_IN_MS) { fade_in(full[peak - ms(LEAD_IN_MS)..].to_vec(), rate) } else { full };
    let peak = peak_index(&full);
    let click_end = (peak + ms(CLICK_AFTER_PEAK_MS)).min(full.len());
    Recording { full, rate, click_end }
}

/// Drops silence before the sound (below −50 dB of its peak), keeping 2 ms
/// of pre-roll, and fades in over 1 ms so it never starts mid-waveform.
fn trim_leading_silence(data: Vec<f32>, rate: u32) -> Vec<f32> {
    let peak = data.iter().fold(0f32, |m, x| m.max(x.abs()));
    let threshold = peak * 0.003;
    let onset = data.iter().position(|x| x.abs() >= threshold).unwrap_or(0);
    let start = onset.saturating_sub(rate as usize * 2 / 1000);
    fade_in(data[start..].to_vec(), rate)
}

fn fade_in(mut data: Vec<f32>, rate: u32) -> Vec<f32> {
    let n = (rate as usize / 1000).min(data.len());
    for (i, x) in data.iter_mut().take(n).enumerate() {
        *x *= 0.5 - 0.5 * (std::f32::consts::PI * i as f32 / n as f32).cos();
    }
    data
}

fn fade_out(mut data: Vec<f32>, rate: u32) -> Vec<f32> {
    let n = ((rate as f32 * CLICK_FADE_MS / 1000.0) as usize).min(data.len());
    let len = data.len();
    for i in 0..n {
        let t = (i + 1) as f32 / n as f32; // 1/n .. 1 toward the end
        data[len - n + i] *= 0.5 + 0.5 * (std::f32::consts::PI * t).cos();
    }
    data
}

/// A provisional release from a press click: half as long, without the low
/// end, faded out. Pitch and level are adjusted at playback.
fn derive_release(press: &Sample) -> Sample {
    let mut hp = Biquad::high_pass(press.rate as f32, 500.0);
    let len = (press.data.len() / 2).max(1);
    let data = press.data[..len].iter().map(|&x| hp.process(x)).collect();
    Sample { data: fade_out(data, press.rate), rate: press.rate }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mixer::Mixer;

    const LETTER: Key = Key::new(4, KeyClass::Generic);
    const SPACE: Key = Key::new(49, KeyClass::Space);
    const RATE: u32 = 44_100;

    fn stroke(kind: StrokeKind, intensity: f32) -> Stroke {
        Stroke { kind, intensity, pitch: 1.0, fusion: 0.0, partial: 0.0 }
    }

    /// A click: `lead` samples of soft rising noise, then a decaying noise
    /// burst ringing at 300 Hz, scaled by `level`.
    fn click_wav(seed: u64, len: usize, lead: usize, level: f32) -> Vec<u8> {
        let mut rng = SmallRng::seed_from_u64(seed);
        let spec = hound::WavSpec { channels: 1, sample_rate: RATE, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut cursor = Cursor::new(Vec::new());
        let mut w = hound::WavWriter::new(&mut cursor, spec).unwrap();
        for i in 0..len {
            let x: f32 = rng.random_range(-1.0..1.0);
            let v = if i < lead {
                x * 0.05 * i as f32 / lead as f32
            } else {
                let t = (i - lead) as f32;
                x * (-t / 400.0).exp() + 0.4 * (t * 2.0 * std::f32::consts::PI * 300.0 / RATE as f32).sin() * (-t / 2500.0).exp()
            };
            w.write_sample((v * level * 9_000.0) as i16).unwrap();
        }
        w.finalize().unwrap();
        cursor.into_inner()
    }

    fn pack_with(manifest: &'static str, tone: ToneConfig) -> SamplePack {
        let read = move |path: &str| -> io::Result<Vec<u8>> {
            match path {
                "pack.toml" => Ok(manifest.as_bytes().to_vec()),
                "a.wav" => Ok(click_wav(1, 4000, 0, 1.0)),
                "b.wav" => Ok(click_wav(2, 4000, 0, 1.0)),
                "c.wav" => Ok(click_wav(3, 4000, 0, 1.0)),
                "loud.wav" => Ok(click_wav(5, 4000, 0, 3.5)),
                "late.wav" => Ok(click_wav(6, 6000, 1800, 1.0)),
                "r.wav" => Ok(click_wav(4, 3000, 0, 0.7)),
                _ => Err(io::ErrorKind::NotFound.into()),
            }
        };
        SamplePack::load(&read, tone, 0).unwrap()
    }

    const BASIC: &str = "name = \"T\"\n[press]\ngeneric = [\"a.wav\", \"b.wav\", \"c.wav\"]\n[release]\ngeneric = [\"r.wav\"]\n";

    fn render(pack: &mut SamplePack, key: Key, stroke: Stroke, frames: usize) -> Vec<f32> {
        let spec = pack.voice(key, &stroke);
        let mut mixer = Mixer::new(pack.bank(), RATE, 4);
        mixer.start(&spec);
        let mut out = vec![0.0; frames];
        mixer.render(&mut out);
        out
    }

    fn energy(x: &[f32]) -> f32 {
        x.iter().map(|v| v * v).sum()
    }

    fn peak(x: &[f32]) -> f32 {
        x.iter().fold(0f32, |m, v| m.max(v.abs()))
    }

    /// Energy of the first difference: weighs high frequencies more.
    fn bright_energy(x: &[f32]) -> f32 {
        x.windows(2).map(|w| (w[1] - w[0]).powi(2)).sum()
    }

    #[test]
    fn harder_strokes_are_louder_and_brighter() {
        let mut pack = pack_with(BASIC, ToneConfig::default());
        let (mut hard_e, mut soft_e, mut hard_r, mut soft_r) = (0.0, 0.0, 0.0, 0.0);
        for _ in 0..12 {
            let hard = render(&mut pack, LETTER, stroke(StrokeKind::Press, 1.4), 8000);
            let soft = render(&mut pack, LETTER, stroke(StrokeKind::Press, 0.6), 8000);
            hard_e += energy(&hard);
            soft_e += energy(&soft);
            hard_r += bright_energy(&hard) / energy(&hard);
            soft_r += bright_energy(&soft) / energy(&soft);
        }
        assert!(hard_e > soft_e * 1.5, "energy {hard_e} vs {soft_e}");
        assert!(hard_r > soft_r * 1.05, "brightness {hard_r} vs {soft_r}");
    }

    #[test]
    fn takes_never_repeat_back_to_back() {
        let mut pack = pack_with(BASIC, ToneConfig::default());
        let s = stroke(StrokeKind::Press, 1.0);
        let ids: Vec<SampleId> = (0..200).map(|_| pack.voice(LETTER, &s).sample).collect();
        assert!(ids.windows(2).all(|w| w[0] != w[1]));
        assert_eq!(ids.iter().collect::<std::collections::HashSet<_>>().len(), 3);
    }

    #[test]
    fn groups_are_calibrated_to_generic() {
        let manifest = "name = \"T\"\n[press]\ngeneric = [\"a.wav\", \"b.wav\"]\nspace = [\"loud.wav\"]\n";
        let pack = pack_with(manifest, ToneConfig::default());
        let gen_click = pack.bank.data(pack.press[&Group::Generic].ids[0]);
        let space_click = pack.bank.data(pack.press[&Group::Space].ids[0]);
        let rms = |s: &[f32]| (energy(s) / s.len() as f32).sqrt();
        let diff_db = 20.0 * (rms(space_click) / rms(gen_click)).log10();
        assert!(diff_db.abs() < 1.0, "space vs generic {diff_db} dB");
        assert!(pack.report().calibration_db.iter().any(|(g, db)| g == "press.space" && *db < -8.0));
    }

    #[test]
    fn long_lead_ins_are_capped_so_hits_line_up() {
        let manifest = "name = \"T\"\n[press]\ngeneric = [\"a.wav\"]\nspace = [\"late.wav\"]\n";
        let pack = pack_with(manifest, ToneConfig::default());
        let late = pack.bank.data(pack.press[&Group::Space].ids[0]);
        assert!(peak_index(late) as f32 <= RATE as f32 * (LEAD_IN_MS + 0.5) / 1000.0);
    }

    #[test]
    fn clicks_never_start_mid_waveform() {
        // Worst case: a recording that hits at its very first sample, no travel.
        let mut pack = pack_with(BASIC, ToneConfig { travel: 0.0, ..ToneConfig::default() });
        let out = render(&mut pack, LETTER, stroke(StrokeKind::Press, 1.4), 4000);
        let first = peak(&out[..(RATE / 10_000) as usize]); // first 0.1 ms
        assert!(first < peak(&out) * 0.05, "first 0.1 ms {first} vs peak {}", peak(&out));
    }

    #[test]
    fn travel_delays_the_hit_and_fills_it_with_noise() {
        let mut pack = pack_with(BASIC, ToneConfig::default());
        let out = render(&mut pack, LETTER, stroke(StrokeKind::Press, 1.0), 4000);
        let hit = peak_index(&out) as f32 / RATE as f32 * 1000.0;
        assert!(hit >= 2.5, "hit at {hit} ms");
        assert!(peak(&out[..(RATE / 1000) as usize * 2]) > 0.0, "silent travel");
    }

    #[test]
    fn one_stroke_rings_out_to_silence() {
        let mut pack = pack_with(BASIC, ToneConfig::default());
        let out = render(&mut pack, LETTER, stroke(StrokeKind::Press, 1.0), RATE as usize * 2);
        let tail = peak(&out[out.len() - 441..]);
        assert!(20.0 * (tail / peak(&out)).log10() < -60.0);
    }

    #[test]
    fn fused_strokes_hand_their_click_to_the_body() {
        let mut pack = pack_with(BASIC, ToneConfig::default());
        let alone = pack.voice(LETTER, &stroke(StrokeKind::Press, 1.0));
        let fused = pack.voice(LETTER, &Stroke { fusion: 1.0, ..stroke(StrokeKind::Press, 1.0) });
        assert!(20.0 * (fused.gain / alone.gain).log10() <= -17.0);
        assert_eq!(fused.body, alone.body);
        assert_eq!(fused.approach, 0.0);
    }

    #[test]
    fn partial_strokes_are_shorter_and_softer() {
        let mut pack = pack_with(BASIC, ToneConfig::default());
        let full = pack.voice(LETTER, &stroke(StrokeKind::Press, 1.0));
        let partial = pack.voice(LETTER, &Stroke { partial: 1.0, ..stroke(StrokeKind::Press, 1.0) });
        assert!(partial.gain < full.gain && partial.body < full.body);
        assert!(partial.length < full.length && partial.delay_ms < full.delay_ms);
    }

    #[test]
    fn single_take_repeats_start_at_different_points() {
        let manifest = "name = \"T\"\n[press]\ngeneric = [\"a.wav\"]\n";
        let mut pack = pack_with(manifest, ToneConfig::default());
        let offsets: Vec<f32> = (0..20).map(|_| pack.voice(SPACE, &stroke(StrokeKind::Press, 1.0)).offset_ms).collect();
        assert!(offsets.windows(2).any(|w| w[0] != w[1]));
        assert!(offsets.iter().all(|&o| (0.0..SINGLE_TAKE_OFFSET_MS).contains(&o)));
    }

    #[test]
    fn missing_releases_are_derived_shorter_and_softer() {
        let manifest = "name = \"T\"\n[press]\ngeneric = [\"a.wav\", \"b.wav\"]\n";
        let silent_body = ToneConfig { body_db: -200.0, travel: 0.0, ..ToneConfig::default() };
        let mut pack = pack_with(manifest, silent_body);
        assert!(pack.has_derived_releases());
        let press = render(&mut pack, LETTER, stroke(StrokeKind::Press, 1.0), 6000);
        let release = render(&mut pack, LETTER, stroke(StrokeKind::Release, 0.6), 6000);
        let len = |x: &[f32]| x.iter().rposition(|v| v.abs() > 1e-6).unwrap_or(0);
        assert!(len(&release) < len(&press));
        assert!(energy(&release) < energy(&press) / 2.0);
    }

    #[test]
    fn body_can_be_tuned_from_the_config() {
        let mut pack = pack_with(BASIC, ToneConfig::default());
        let before = pack.body().modes[0].freq;
        let bank = pack.bank();
        pack.set_tone(ToneConfig { body_tune: 0.5, ..ToneConfig::default() });
        assert!((pack.body().modes[0].freq - before * 0.5).abs() < 1e-3);
        assert!(!Arc::ptr_eq(&bank, &pack.bank()), "new bank for the engine");
    }

    #[test]
    fn keys_sound_from_where_they_sit() {
        let mut pack = pack_with(BASIC, ToneConfig::default());
        let s = stroke(StrokeKind::Press, 1.0);
        let right = pack.voice(LETTER.at(100), &s);
        let left = pack.voice(LETTER.at(-100), &s);
        let center = pack.voice(SPACE, &s);
        assert!((20.0 * right.left.log10() + 6.0).abs() < 1e-3 && right.right == 1.0);
        assert!((20.0 * left.right.log10() + 6.0).abs() < 1e-3 && left.left == 1.0);
        assert_eq!((center.left, center.right), (1.0, 1.0));

        let mut mono = pack_with(BASIC, ToneConfig { stereo_db: 0.0, ..ToneConfig::default() });
        let edge = mono.voice(LETTER.at(100), &s);
        assert_eq!((edge.left, edge.right), (1.0, 1.0));
    }

    #[test]
    fn stereo_render_puts_the_click_on_its_side() {
        let mut pack = pack_with(BASIC, ToneConfig { travel: 0.0, ..ToneConfig::default() });
        let spec = pack.voice(LETTER.at(100), &stroke(StrokeKind::Press, 1.0));
        let mut mixer = Mixer::new(pack.bank(), RATE, 4);
        mixer.start(&spec);
        let (mut l, mut r) = (vec![0.0; 2000], vec![0.0; 2000]);
        mixer.render_stereo(&mut l, &mut r);
        assert!(energy(&r) > energy(&l) * 1.5, "right {} vs left {}", energy(&r), energy(&l));
    }

    #[test]
    fn body_never_outweighs_the_click() {
        let pack = pack_with(BASIC, ToneConfig::default());
        let click = pack.bank.data(pack.press[&Group::Generic].ids[0]);
        assert!(pack.body().reference <= BODY_MAX_RELATIVE_PEAK * peak(click) + 1e-6);
    }

    #[test]
    fn manifest_without_generic_is_rejected() {
        let read = |path: &str| -> io::Result<Vec<u8>> {
            match path {
                "pack.toml" => Ok(b"name = \"X\"\n[press]\nspace = [\"a.wav\"]\n".to_vec()),
                _ => Ok(click_wav(1, 100, 0, 1.0)),
            }
        };
        assert!(matches!(SamplePack::load(&read, ToneConfig::default(), 0), Err(PackError::Manifest(_))));
    }

    #[test]
    fn leading_silence_is_trimmed_gently() {
        let mut data = vec![0.0; 2000];
        data.extend([0.5, -0.4, 0.3]);
        let trimmed = trim_leading_silence(data, RATE);
        assert!(trimmed.len() < 100);
        assert_eq!(trimmed[0], 0.0);
    }
}
