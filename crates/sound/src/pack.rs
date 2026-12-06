//! Sound packs: loading samples and turning strokes into voices.
//!
//! A pack is a folder with a `pack.toml` manifest and WAV files:
//!
//! ```toml
//! name = "Cream"
//! [press]
//! generic = ["press/GENERIC_R0.wav", "press/GENERIC_R1.wav"]  # required
//! space = ["press/SPACE.wav"]                                 # optional
//! level_db = 2.0   # optional: louder/quieter than the shared target, for character
//! lead_in_ms = 8.0 # optional: sound kept before the hit (default 2), for soft attacks
//! [release]                                                   # optional
//! generic = ["release/GENERIC.wav"]
//! ```
//!
//! Groups are `generic`, `space`, `enter`, `backspace` and `modifier`; any
//! missing group falls back to `generic`. Several files in a group are takes,
//! picked at random without repeating the last one. With no release samples
//! at all, releases are derived from the press samples.
//!
//! Loading trims silence gently, caps the lead-in before the hit (so hits line
//! up and come quickly), and fades the end (recordings are often cut while
//! still ringing). Groups are level-calibrated against `generic`, so loudness
//! differences between keys come from the variation model, not from how the
//! recording happened to be made; and the whole pack is brought to a shared
//! target, so switching packs doesn't change the volume.

use std::collections::HashMap;
use std::io::{self, Cursor};
use std::path::Path;
use std::sync::Arc;

use keymesh_variation::{Key, KeyClass, Stroke, StrokeKind};
use rand::rngs::SmallRng;
use rand::{RngExt, SeedableRng};
use serde::{Deserialize, Serialize};

use crate::dsp::{Biquad, db_to_gain};
use crate::mixer::VoiceSpec;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SampleId(pub u16);

#[derive(Clone)]
struct Sample {
    data: Vec<f32>,
    rate: u32,
}

/// All decoded samples of a pack, mono f32.
pub struct SampleBank {
    samples: Vec<Sample>,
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

    /// One bank holding all of `banks`, so one engine can play several packs
    /// (keys and clicks); a sample of `banks[i]` moves up by the i-th offset.
    pub fn merged(banks: &[&SampleBank]) -> (SampleBank, Vec<u16>) {
        let mut samples = Vec::new();
        let mut offsets = Vec::new();
        for bank in banks {
            offsets.push(samples.len() as u16);
            samples.extend(bank.samples.iter().cloned());
        }
        (SampleBank { samples }, offsets)
    }
}

impl SampleId {
    /// This sample's id once its bank sits `offset` into a merged one.
    pub fn shifted(self, offset: u16) -> SampleId {
        SampleId(self.0 + offset)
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
    /// Overall level.
    pub output_db: f32,

    /// Level of a fully partial (fast same-key) stroke.
    pub partial_click_db: f32,

    /// How much quieter a key at the far edge is in the opposite ear (0 = mono).
    /// The curve eases toward the edges, so keys halfway out keep most of
    /// their side and the outermost ones don't pull too far.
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
            output_db: 0.0,

            partial_click_db: -3.0,

            stereo_db: 2.0,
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
    level_db: f32,
    #[serde(default = "default_lead_in")]
    lead_in_ms: f32,
}

fn default_lead_in() -> f32 {
    LEAD_IN_MS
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
    /// Gain applied to the whole pack to reach the shared target, in dB.
    pub pack_gain_db: f32,
    /// Groups whose sound ran much longer or shorter than the letters' and
    /// were evened out: (group, its length, the letters', what was done).
    pub duration_fixes: Vec<(String, f32, f32, &'static str)>,
    /// How long each group rings once loaded (median over its takes, ms).
    pub group_ms: Vec<(String, f32)>,
}

pub struct SamplePack {
    pub name: String,
    pub description: String,
    bank: Arc<SampleBank>,
    press: HashMap<Group, Takes>,
    release: HashMap<Group, Takes>,
    tone: ToneConfig,
    round_robin: bool,
    rng: SmallRng,
    report: PackReport,
}

const DERIVED_RATE: f32 = 1.15;
const DERIVED_DB: f32 = -3.0;
/// Recorded lead-in kept before the hit, at most: hits line up and come fast.
const LEAD_IN_MS: f32 = 2.0;
/// Fade at the end, so a recording cut while ringing doesn't stop dead.
const END_FADE_MS: f32 = 15.0;
const MAX_CALIBRATION_DB: f32 = 18.0;
/// Every pack's generic hit lands here (RMS around the peak), so switching
/// packs keeps the volume.
const TARGET_LOUDNESS_DB: f32 = -30.0;
/// No sample's peak may end up above this (−1 dBFS).
const MAX_PEAK: f32 = 0.89;
const SINGLE_TAKE_OFFSET_MS: f32 = 1.5;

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

        // A soft attack (a scissor key's touch before the thud) needs more
        // than the default; never so much the hit comes late.
        let lead_in_ms = manifest.lead_in_ms.clamp(0.0, 15.0);
        let load_files = |files: &[String]| -> Result<Vec<Sample>, PackError> {
            files
                .iter()
                .map(|path| {
                    let bytes = read(path).map_err(|e| PackError::Io(path.clone(), e))?;
                    decode_wav(&bytes, lead_in_ms).map_err(|e| PackError::Wav(path.clone(), e))
                })
                .collect()
        };
        let mut press_rec: Vec<(Group, Vec<Sample>)> = Vec::new();
        let mut release_rec: Vec<(Group, Vec<Sample>)> = Vec::new();
        for group in Group::ALL {
            if let Some(files) = manifest.press.get(group.name()).filter(|f| !f.is_empty()) {
                press_rec.push((group, load_files(files)?));
            }
            if let Some(files) = manifest.release.get(group.name()).filter(|f| !f.is_empty()) {
                release_rec.push((group, load_files(files)?));
            }
        }
        if !press_rec.iter().any(|(g, _)| *g == Group::Generic) {
            return Err(PackError::Manifest("[press] needs a non-empty `generic` list".into()));
        }
        let mut duration_fixes = Vec::new();
        even_out_durations("press", &mut press_rec, &mut duration_fixes);
        even_out_durations("release", &mut release_rec, &mut duration_fixes);
        let group_ms = [("press", &press_rec), ("release", &release_rec)]
            .iter()
            .flat_map(|(kind, recs)| recs.iter().map(move |(g, s)| (format!("{kind}.{}", g.name()), median_ms(s))))
            .collect();

        // Each group calibrated against its generic; then the pack to the target.
        let group_gain_db = |recs: &[(Group, Vec<Sample>)]| -> Vec<f32> {
            let reference = recs.iter().find(|(g, _)| *g == Group::Generic).map(|(_, s)| loudness(s));
            recs.iter()
                .map(|(group, group_samples)| match reference {
                    Some(reference) if *group != Group::Generic => {
                        (20.0 * (reference / loudness(group_samples).max(1e-9)).log10())
                            .clamp(-MAX_CALIBRATION_DB, MAX_CALIBRATION_DB)
                    }
                    _ => 0.0,
                })
                .collect()
        };
        let press_gains = group_gain_db(&press_rec);
        let release_gains = group_gain_db(&release_rec);

        let generic = press_rec.iter().find(|(g, _)| *g == Group::Generic).map(|(_, s)| loudness(s)).unwrap_or(1.0);
        let mut pack_gain_db = TARGET_LOUDNESS_DB - 20.0 * generic.max(1e-9).log10() + manifest.level_db;
        let loudest = [(&press_rec, &press_gains), (&release_rec, &release_gains)]
            .into_iter()
            .flat_map(|(recs, gains)| recs.iter().zip(gains.iter()))
            .flat_map(|((_, group_samples), db)| group_samples.iter().map(move |s| peak_of(&s.data) * db_to_gain(*db)))
            .fold(0f32, f32::max);
        if loudest * db_to_gain(pack_gain_db) > MAX_PEAK {
            pack_gain_db = 20.0 * (MAX_PEAK / loudest.max(1e-9)).log10();
        }

        let mut samples: Vec<Sample> = Vec::new();
        let mut calibration_db = Vec::new();
        let mut press = HashMap::new();
        let mut release = HashMap::new();
        for (kind, recs, gains, map) in
            [("press", press_rec, press_gains, &mut press), ("release", release_rec, release_gains, &mut release)]
        {
            for ((group, group_samples), gain_db) in recs.into_iter().zip(gains) {
                if gain_db.abs() > 0.05 {
                    calibration_db.push((format!("{kind}.{}", group.name()), gain_db));
                }
                let gain = db_to_gain(gain_db + pack_gain_db);
                let ids = group_samples
                    .into_iter()
                    .map(|mut s| {
                        s.data.iter_mut().for_each(|x| *x *= gain);
                        samples.push(s);
                        SampleId((samples.len() - 1) as u16)
                    })
                    .collect();
                map.insert(group, Takes { ids, last: None, derived: false });
            }
        }

        // No releases: derive one per press group. Releases for some groups
        // but not the letters: derive the letters', which the rest fall back on.
        let derive: Vec<Group> = if release.is_empty() {
            press.keys().copied().collect()
        } else if !release.contains_key(&Group::Generic) {
            vec![Group::Generic]
        } else {
            Vec::new()
        };
        if !derive.is_empty() {
            let groups: Vec<(Group, SampleId)> = derive.iter().map(|g| (*g, press[g].ids[0])).collect();
            for (group, id) in groups {
                let derived = derive_release(&samples[id.0 as usize]);
                samples.push(derived);
                let id = SampleId((samples.len() - 1) as u16);
                release.insert(group, Takes { ids: vec![id], last: None, derived: true });
            }
        }

        Ok(SamplePack {
            name: manifest.name,
            description: manifest.description,
            bank: Arc::new(SampleBank { samples }),
            press,
            release,
            tone,
            round_robin: true,
            rng: SmallRng::seed_from_u64(seed),
            report: PackReport { calibration_db, pack_gain_db, duration_fixes, group_ms },
        })
    }

    pub fn has_derived_releases(&self) -> bool {
        self.release.values().any(|t| t.derived)
    }

    pub fn report(&self) -> &PackReport {
        &self.report
    }

    pub fn set_tone(&mut self, tone: ToneConfig) {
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
        let (map, n, offset_db) = match stroke.kind {
            StrokeKind::Press => (&mut self.press, (stroke.intensity - 1.0) / 0.4, 0.0),
            StrokeKind::Release => (
                &mut self.release,
                (stroke.intensity / tone.release_nominal.max(0.05) - 1.0) / 0.4,
                tone.release_db,
            ),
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
        let gain_db = tone.volume_db * n + tone.output_db + offset_db + derived_db + tone.partial_click_db * partial;
        let offset_ms = if single && self.round_robin { self.rng.random_range(0.0..SINGLE_TAKE_OFFSET_MS) } else { 0.0 };

        VoiceSpec {
            sample: takes.ids[index],
            rate: stroke.pitch * (1.0 + tone.pitch * n) * rate_mul,
            gain: db_to_gain(gain_db),
            shelf_db: tone.brightness_db * n,
            transient_db: tone.transient_db * n * (1.0 - partial),
            offset_ms,
            length: 1.0 - 0.4 * partial,
            left: db_to_gain(-tone.stereo_db * side(pan)),
            right: db_to_gain(-tone.stereo_db * side(-pan)),
        }
    }

    fn bank(&self) -> Arc<SampleBank> {
        self.bank.clone()
    }
}

/// Average loudness of a group's hits (RMS over 10 ms from the peak).
/// How far a key at `pan` (−1 left … 1 right) leans to the right, 0..1:
/// rises quickly near the center and flattens toward the edge.
fn side(pan: f32) -> f32 {
    let p = pan.clamp(0.0, 1.0);
    1.0 - (1.0 - p) * (1.0 - p)
}

/// Space, enter and the rest should ring about as long as a letter, or typing
/// stops flowing: a spacebar that is over in half the time pokes out. Longer
/// than this many letters is faded down to `TRIM_TO`; shorter than `TOO_SHORT`
/// plays the letters' sound instead.
const TOO_LONG: f32 = 1.3;
const TRIM_TO: f32 = 1.15;
const TOO_SHORT: f32 = 0.65;
const TRIM_FADE_MS: f32 = 25.0;

fn median_ms(samples: &[Sample]) -> f32 {
    let mut ms: Vec<f32> = samples.iter().map(sounding_ms).collect();
    ms.sort_by(f32::total_cmp);
    ms[ms.len() / 2]
}

fn even_out_durations(kind: &str, recs: &mut Vec<(Group, Vec<Sample>)>, fixes: &mut Vec<(String, f32, f32, &'static str)>) {
    let Some(letters) = recs.iter().find(|(g, _)| *g == Group::Generic).map(|(_, s)| median_ms(s)) else { return };
    recs.retain_mut(|(group, samples)| {
        if *group == Group::Generic {
            return true;
        }
        let ms = median_ms(samples);
        let name = format!("{kind}.{}", group.name());
        if ms < letters * TOO_SHORT {
            fixes.push((name, ms, letters, "plays the letters' sound"));
            return false;
        }
        if ms > letters * TOO_LONG {
            for s in samples.iter_mut() {
                let onset = sound_start(&s.data, s.rate);
                let keep = onset + (s.rate as f32 * letters * TRIM_TO / 1000.0) as usize;
                if keep < s.data.len() {
                    s.data.truncate(keep);
                    s.data = fade_out(std::mem::take(&mut s.data), s.rate, TRIM_FADE_MS);
                }
            }
            fixes.push((name, ms, letters, "faded out sooner"));
        }
        true
    });
}

/// From the first to the last millisecond within 40 dB of the loudest one
/// (RMS over 1 ms, closer to what the ear follows than single samples).
fn sounding_ms(s: &Sample) -> f32 {
    let (first, last) = sounding_span(&s.data, s.rate);
    (last - first) as f32 * 1000.0 / s.rate as f32
}

fn sound_start(data: &[f32], rate: u32) -> usize {
    sounding_span(data, rate).0
}

/// First and last sample of the sounding part (see [`sounding_ms`]).
fn sounding_span(data: &[f32], rate: u32) -> (usize, usize) {
    let w = (rate as usize / 1000).max(1);
    let env: Vec<f32> = data.chunks(w).map(|c| (c.iter().map(|x| x * x).sum::<f32>() / c.len() as f32).sqrt()).collect();
    let threshold = env.iter().copied().fold(0.0, f32::max) * 0.01;
    let first = env.iter().position(|&e| e >= threshold).unwrap_or(0);
    let last = env.iter().rposition(|&e| e >= threshold).unwrap_or(first);
    (first * w, ((last + 1) * w).min(data.len()))
}

fn loudness(samples: &[Sample]) -> f32 {
    let values: Vec<f32> = samples
        .iter()
        .map(|s| {
            let peak = peak_index(&s.data);
            let lead = (s.rate as usize * 2 / 1000).min(peak);
            let end = (peak + s.rate as usize / 100).min(s.data.len());
            let w = &s.data[peak - lead..end];
            (w.iter().map(|v| v * v).sum::<f32>() / w.len().max(1) as f32).sqrt()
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

fn peak_of(data: &[f32]) -> f32 {
    data.iter().fold(0f32, |m, x| m.max(x.abs()))
}

fn peak_index(data: &[f32]) -> usize {
    data.iter().enumerate().fold((0, 0f32), |(bi, bv), (i, &v)| if v.abs() > bv { (i, v.abs()) } else { (bi, bv) }).0
}

fn decode_wav(bytes: &[u8], lead_in_ms: f32) -> Result<Sample, String> {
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
    Ok(Sample { data: shape(mono, spec.sample_rate, lead_in_ms), rate: spec.sample_rate })
}

/// Gentle trim, lead-in capped before the hit, faded end.
fn shape(data: Vec<f32>, rate: u32, lead_in_ms: f32) -> Vec<f32> {
    let lead = (rate as f32 * lead_in_ms / 1000.0) as usize;
    let data = trim_leading_silence(data, rate);
    let peak = peak_index(&data);
    let data = if peak > lead { fade_in(data[peak - lead..].to_vec(), rate) } else { data };
    fade_out(data, rate, END_FADE_MS)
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

/// Fades the last `ms` — or the last third, for very short sounds, so the fade
/// doesn't swallow the hit.
fn fade_out(mut data: Vec<f32>, rate: u32, ms: f32) -> Vec<f32> {
    let n = ((rate as f32 * ms / 1000.0) as usize).min(data.len() / 3);
    let len = data.len();
    for i in 0..n {
        let t = (i + 1) as f32 / n as f32; // 1/n .. 1 toward the end
        data[len - n + i] *= 0.5 + 0.5 * (std::f32::consts::PI * t).cos();
    }
    data
}

/// A provisional release from a press: half as long, without the low end,
/// faded out. Pitch and level are adjusted at playback.
fn derive_release(press: &Sample) -> Sample {
    let mut hp = Biquad::high_pass(press.rate as f32, 500.0);
    let len = (press.data.len() / 2).max(1);
    let data = press.data[..len].iter().map(|&x| hp.process(x)).collect();
    Sample { data: fade_out(data, press.rate, 10.0), rate: press.rate }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mixer::Mixer;

    const LETTER: Key = Key::new(4, KeyClass::Generic);
    const SPACE: Key = Key::new(49, KeyClass::Space);
    const RATE: u32 = 44_100;

    fn stroke(kind: StrokeKind, intensity: f32) -> Stroke {
        Stroke { kind, intensity, pitch: 1.0, partial: 0.0 }
    }

    /// `lead` samples of soft rising noise, then a decaying noise burst,
    /// scaled by `level`. `tail` keeps it ringing loud until the very end.
    fn click_wav(seed: u64, len: usize, lead: usize, level: f32, tail: bool) -> Vec<u8> {
        let mut rng = SmallRng::seed_from_u64(seed);
        let spec = hound::WavSpec { channels: 1, sample_rate: RATE, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut cursor = Cursor::new(Vec::new());
        let mut w = hound::WavWriter::new(&mut cursor, spec).unwrap();
        for i in 0..len {
            let x: f32 = rng.random_range(-1.0..1.0);
            let v = if i < lead {
                x * 0.05 * i as f32 / lead as f32
            } else if tail {
                x * 0.5
            } else {
                x * (-((i - lead) as f32) / 600.0).exp()
            };
            w.write_sample((v * level * 9_000.0) as i16).unwrap();
        }
        w.finalize().unwrap();
        cursor.into_inner()
    }

    /// A hit that rings about three times as long as `click_wav`'s.
    fn slow_wav(seed: u64, len: usize) -> Vec<u8> {
        let mut rng = SmallRng::seed_from_u64(seed);
        let spec = hound::WavSpec { channels: 1, sample_rate: RATE, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut cursor = Cursor::new(Vec::new());
        let mut w = hound::WavWriter::new(&mut cursor, spec).unwrap();
        for i in 0..len {
            let x: f32 = rng.random_range(-1.0..1.0);
            w.write_sample((x * (-(i as f32) / 1800.0).exp() * 9_000.0) as i16).unwrap();
        }
        w.finalize().unwrap();
        cursor.into_inner()
    }

    fn pack_with(manifest: &'static str, tone: ToneConfig) -> SamplePack {
        let read = move |path: &str| -> io::Result<Vec<u8>> {
            match path {
                "pack.toml" => Ok(manifest.as_bytes().to_vec()),
                "a.wav" => Ok(click_wav(1, 3000, 0, 1.0, false)),
                "b.wav" => Ok(click_wav(2, 3000, 0, 1.0, false)),
                "c.wav" => Ok(click_wav(3, 3000, 0, 1.0, false)),
                "loud.wav" => Ok(click_wav(5, 3000, 0, 3.5, false)),
                "late.wav" => Ok(click_wav(6, 5000, 1800, 1.0, false)),
                "cut.wav" => Ok(click_wav(7, 3000, 0, 1.0, true)),
                "r.wav" => Ok(click_wav(4, 2000, 0, 0.7, false)),
                "long.wav" => Ok(slow_wav(8, 9000)),
                "short.wav" => Ok(click_wav(9, 800, 0, 1.0, false)),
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
            let hard = render(&mut pack, LETTER, stroke(StrokeKind::Press, 1.4), 6000);
            let soft = render(&mut pack, LETTER, stroke(StrokeKind::Press, 0.6), 6000);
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
        let generic = loudness(&[Sample { data: pack.bank.data(pack.press[&Group::Generic].ids[0]).to_vec(), rate: RATE }]);
        let space = loudness(&[Sample { data: pack.bank.data(pack.press[&Group::Space].ids[0]).to_vec(), rate: RATE }]);
        let diff_db = 20.0 * (space / generic).log10();
        assert!(diff_db.abs() < 1.0, "space vs generic {diff_db} dB");
        assert!(pack.report().calibration_db.iter().any(|(g, db)| g == "press.space" && *db < -8.0));
    }

    #[test]
    fn every_pack_lands_at_the_same_level() {
        let quiet = pack_with("name = \"Q\"\n[press]\ngeneric = [\"a.wav\", \"b.wav\"]\n", ToneConfig::default());
        let loud = pack_with("name = \"L\"\n[press]\ngeneric = [\"loud.wav\"]\n", ToneConfig::default());
        let level = |p: &SamplePack| {
            let data = p.bank.data(p.press[&Group::Generic].ids[0]).to_vec();
            20.0 * loudness(&[Sample { data, rate: RATE }]).log10()
        };
        assert!((level(&quiet) - TARGET_LOUDNESS_DB).abs() < 0.5, "quiet pack at {}", level(&quiet));
        assert!((level(&loud) - TARGET_LOUDNESS_DB).abs() < 0.5, "loud pack at {}", level(&loud));
        assert!(quiet.report().pack_gain_db > loud.report().pack_gain_db);
    }

    #[test]
    fn level_boost_never_clips() {
        let manifest = "name = \"T\"\nlevel_db = 40.0\n[press]\ngeneric = [\"a.wav\"]\n";
        let pack = pack_with(manifest, ToneConfig::default());
        let p = peak_of(pack.bank.data(pack.press[&Group::Generic].ids[0]));
        assert!(p <= MAX_PEAK + 1e-4, "peak {p}");
    }

    #[test]
    fn long_lead_ins_are_capped_so_hits_come_fast() {
        let manifest = "name = \"T\"\n[press]\ngeneric = [\"a.wav\"]\nspace = [\"late.wav\"]\n";
        let pack = pack_with(manifest, ToneConfig::default());
        let late = pack.bank.data(pack.press[&Group::Space].ids[0]);
        assert!(peak_index(late) as f32 <= RATE as f32 * (LEAD_IN_MS + 0.5) / 1000.0);
    }

    #[test]
    fn a_pack_can_keep_a_longer_lead_in() {
        let lead = |manifest: &'static str| {
            let pack = pack_with(manifest, ToneConfig::default());
            peak_index(pack.bank.data(pack.press[&Group::Space].ids[0])) as f32 * 1000.0 / RATE as f32
        };
        let default = lead("name = \"T\"\n[press]\ngeneric = [\"a.wav\"]\nspace = [\"late.wav\"]\n");
        let soft = lead("name = \"T\"\nlead_in_ms = 8.0\n[press]\ngeneric = [\"a.wav\"]\nspace = [\"late.wav\"]\n");
        assert!(soft > default + 4.0 && soft <= 8.5, "default {default} ms, soft {soft} ms");
    }

    #[test]
    fn sounds_never_start_mid_waveform() {
        let mut pack = pack_with(BASIC, ToneConfig::default());
        let out = render(&mut pack, LETTER, stroke(StrokeKind::Press, 1.4), 3000);
        let first = peak(&out[..(RATE / 10_000) as usize]); // first 0.1 ms
        assert!(first < peak(&out) * 0.05, "first 0.1 ms {first} vs peak {}", peak(&out));
    }

    #[test]
    fn recordings_cut_while_ringing_fade_out() {
        let manifest = "name = \"T\"\n[press]\ngeneric = [\"cut.wav\"]\n";
        let pack = pack_with(manifest, ToneConfig::default());
        let data = pack.bank.data(pack.press[&Group::Generic].ids[0]);
        let last = peak(&data[data.len() - 10..]);
        let before = peak(&data[data.len() - 900..data.len() - 700]);
        assert!(last < before * 0.05, "last {last} vs 20 ms before {before}");
    }

    #[test]
    fn short_sounds_keep_their_hit() {
        let data = vec![0.5; (RATE as usize) * 20 / 1000]; // 20 ms
        let faded = fade_out(data, RATE, END_FADE_MS);
        let kept = faded.iter().filter(|&&v| v == 0.5).count();
        assert!(kept >= faded.len() * 2 / 3, "only {kept} of {} untouched", faded.len());
    }

    #[test]
    fn keys_pressed_together_both_sound() {
        use keymesh_variation::{KeyEvent, Variation, VariationConfig};
        use std::time::Duration;
        // No randomness, so only the gap to the letter can change the space.
        let cfg = VariationConfig { tremor: 0.0, drift_range: 0.0, ..Default::default() };
        let space_after = |gap_ms: u64| {
            let mut v = Variation::new(cfg.clone(), 0);
            let mut pack = pack_with(BASIC, ToneConfig::default());
            v.on_event(KeyEvent::Pressed { key: LETTER, at: Duration::from_secs(1) });
            let at = Duration::from_secs(1) + Duration::from_millis(gap_ms);
            let s = v.on_event(KeyEvent::Pressed { key: SPACE, at }).unwrap();
            pack.voice(SPACE, &s).gain
        };
        let together = space_after(5);
        let apart = space_after(300);
        let db = 20.0 * (together / apart).log10();
        assert!(db > -3.0, "space with a letter is {db:.1} dB under one on its own");
    }

    #[test]
    fn partial_strokes_are_shorter_and_softer() {
        let mut pack = pack_with(BASIC, ToneConfig::default());
        let full = pack.voice(LETTER, &stroke(StrokeKind::Press, 1.0));
        let partial = pack.voice(LETTER, &Stroke { partial: 1.0, ..stroke(StrokeKind::Press, 1.0) });
        assert!(partial.gain < full.gain && partial.length < full.length);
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
        let mut pack = pack_with(manifest, ToneConfig::default());
        assert!(pack.has_derived_releases());
        let press = render(&mut pack, LETTER, stroke(StrokeKind::Press, 1.0), 6000);
        let release = render(&mut pack, LETTER, stroke(StrokeKind::Release, 0.6), 6000);
        let len = |x: &[f32]| x.iter().rposition(|v| v.abs() > 1e-6).unwrap_or(0);
        assert!(len(&release) < len(&press));
        assert!(energy(&release) < energy(&press) / 2.0);
    }

    #[test]
    fn edge_keys_lean_less_than_a_straight_line_would() {
        // Halfway out keeps 75% of the edge's lean; the edge itself is the cap.
        assert!((side(0.5) - 0.75).abs() < 1e-6);
        assert_eq!(side(1.0), 1.0);
        assert_eq!((side(0.0), side(-0.7)), (0.0, 0.0));
    }

    #[test]
    fn keys_sound_from_where_they_sit() {
        let mut pack = pack_with(BASIC, ToneConfig::default());
        let s = stroke(StrokeKind::Press, 1.0);
        let right = pack.voice(LETTER.at(100), &s);
        let left = pack.voice(LETTER.at(-100), &s);
        let center = pack.voice(SPACE, &s);
        let edge_db = ToneConfig::default().stereo_db;
        assert!((20.0 * right.left.log10() + edge_db).abs() < 1e-3 && right.right == 1.0);
        assert!((20.0 * left.right.log10() + edge_db).abs() < 1e-3 && left.left == 1.0);
        assert_eq!((center.left, center.right), (1.0, 1.0));

        let mut mono = pack_with(BASIC, ToneConfig { stereo_db: 0.0, ..ToneConfig::default() });
        let edge = mono.voice(LETTER.at(100), &s);
        assert_eq!((edge.left, edge.right), (1.0, 1.0));
    }

    #[test]
    fn a_voice_can_start_exactly_inside_a_buffer() {
        let mut pack = pack_with(BASIC, ToneConfig::default());
        let spec = pack.voice(LETTER, &stroke(StrokeKind::Press, 1.0));
        let play = |wait: u32| {
            let mut mixer = Mixer::new(pack.bank(), RATE, 4);
            mixer.start_after(&spec, wait);
            let mut out = vec![0.0; 3000];
            // Two renders, so the wait crosses a buffer boundary.
            let (a, b) = out.split_at_mut(70);
            mixer.render(a);
            mixer.render(b);
            out
        };
        let now = play(0);
        let later = play(100);
        assert!(later[..100].iter().all(|x| *x == 0.0), "silent while waiting");
        assert_eq!(&later[100..], &now[..2900], "then the same sound, 100 frames on");
    }

    #[test]
    fn stereo_render_puts_the_sound_on_its_side() {
        let mut pack = pack_with(BASIC, ToneConfig::default());
        let spec = pack.voice(LETTER.at(100), &stroke(StrokeKind::Press, 1.0));
        let mut mixer = Mixer::new(pack.bank(), RATE, 4);
        mixer.start(&spec);
        let (mut l, mut r) = (vec![0.0; 2000], vec![0.0; 2000]);
        mixer.render_stereo(&mut l, &mut r);
        assert!(energy(&r) > energy(&l) * 1.4, "right {} vs left {}", energy(&r), energy(&l)); // 2 dB ≈ 1.6×
    }

    #[test]
    fn releases_without_letters_still_play_every_key() {
        let manifest = "name = \"T\"\n[press]\ngeneric = [\"a.wav\"]\nspace = [\"b.wav\"]\n[release]\nspace = [\"r.wav\"]\n";
        let mut pack = pack_with(manifest, ToneConfig::default());
        let up = stroke(StrokeKind::Release, 0.6);
        let _ = pack.voice(LETTER, &up);
        let _ = pack.voice(SPACE, &up);
        assert!(pack.has_derived_releases());
    }

    #[test]
    fn a_spacebar_rings_about_as_long_as_a_letter() {
        let manifest = "name = \"T\"\n[press]\ngeneric = [\"a.wav\", \"b.wav\"]\nspace = [\"long.wav\"]\nenter = [\"short.wav\"]\n";
        let pack = pack_with(manifest, ToneConfig::default());
        let ms = |g: Group| sounding_ms(&Sample { data: pack.bank.data(pack.press[&g].ids[0]).to_vec(), rate: RATE });
        let letters = ms(Group::Generic);
        let space = ms(Group::Space);
        assert!(space <= letters * TRIM_TO + 1.0, "space {space} ms vs letters {letters} ms");
        assert!(!pack.press.contains_key(&Group::Enter), "a too-short enter plays the letters");
        let fixes: Vec<&str> = pack.report().duration_fixes.iter().map(|f| f.0.as_str()).collect();
        assert_eq!(fixes, ["press.space", "press.enter"]);
    }

    #[test]
    fn merged_banks_keep_every_sample_reachable() {
        let keys = pack_with(BASIC, ToneConfig::default());
        let clicks = pack_with("name = \"C\"\n[press]\ngeneric = [\"loud.wav\"]\n", ToneConfig::default());
        let (merged, offsets) = SampleBank::merged(&[&keys.bank, &clicks.bank]);
        assert_eq!(offsets, [0, keys.bank.len() as u16]);
        assert_eq!(merged.len(), keys.bank.len() + clicks.bank.len());
        let id = clicks.press[&Group::Generic].ids[0];
        assert_eq!(merged.data(id.shifted(offsets[1])), clicks.bank.data(id));
        assert_eq!(merged.data(SampleId(0)), keys.bank.data(SampleId(0)));
    }

    #[test]
    fn manifest_without_generic_is_rejected() {
        let read = |path: &str| -> io::Result<Vec<u8>> {
            match path {
                "pack.toml" => Ok(b"name = \"X\"\n[press]\nspace = [\"a.wav\"]\n".to_vec()),
                _ => Ok(click_wav(1, 100, 0, 1.0, false)),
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
