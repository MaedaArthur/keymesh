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
//! ```
//!
//! Groups are `generic`, `space`, `enter`, `backspace` and `modifier`; any
//! missing group falls back to `generic`. Several files in a group are takes,
//! picked at random without repeating the last one. With no release samples
//! at all, releases are derived from the press samples.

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

    fn push(&mut self, sample: Sample) -> SampleId {
        self.samples.push(sample);
        SampleId((self.samples.len() - 1) as u16)
    }
}

/// How intensity maps onto the sound.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToneConfig {
    /// Each value is the change at full intensity (1.4); the opposite at 0.6.
    pub volume_db: f32,
    pub brightness_db: f32,
    pub transient_db: f32,
    pub pitch: f32,
    pub release_db: f32,
    /// Release intensity that counts as "normal" (matches `release_ratio`).
    pub release_nominal: f32,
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

pub struct SamplePack {
    pub name: String,
    pub description: String,
    bank: Arc<SampleBank>,
    press: HashMap<Group, Takes>,
    release: HashMap<Group, Takes>,
    tone: ToneConfig,
    round_robin: bool,
    rng: SmallRng,
}

const DERIVED_RATE: f32 = 1.15;
const DERIVED_DB: f32 = -3.0;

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

        let mut bank = SampleBank { samples: Vec::new() };
        let mut load_group = |files: &[String]| -> Result<Vec<SampleId>, PackError> {
            files
                .iter()
                .map(|path| {
                    let bytes = read(path).map_err(|e| PackError::Io(path.clone(), e))?;
                    let sample = decode_wav(&bytes).map_err(|e| PackError::Wav(path.clone(), e))?;
                    Ok(bank.push(sample))
                })
                .collect()
        };

        let mut press = HashMap::new();
        let mut release = HashMap::new();
        for group in Group::ALL {
            if let Some(files) = manifest.press.get(group.name()).filter(|f| !f.is_empty()) {
                press.insert(group, Takes { ids: load_group(files)?, last: None, derived: false });
            }
            if let Some(files) = manifest.release.get(group.name()).filter(|f| !f.is_empty()) {
                release.insert(group, Takes { ids: load_group(files)?, last: None, derived: false });
            }
        }
        if !press.contains_key(&Group::Generic) {
            return Err(PackError::Manifest("[press] needs a non-empty `generic` list".into()));
        }

        if release.is_empty() {
            for (group, takes) in &press {
                let source = &bank.samples[takes.ids[0].0 as usize];
                let derived = derive_release(source);
                let id = bank.push(derived);
                release.insert(*group, Takes { ids: vec![id], last: None, derived: true });
            }
        }

        Ok(SamplePack {
            name: manifest.name,
            description: manifest.description,
            bank: Arc::new(bank),
            press,
            release,
            tone,
            round_robin: true,
            rng: SmallRng::seed_from_u64(seed),
        })
    }

    pub fn has_derived_releases(&self) -> bool {
        self.release.values().any(|t| t.derived)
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
        let takes = if map.contains_key(&group) {
            map.get_mut(&group)
        } else {
            map.get_mut(&Group::Generic)
        };
        let takes = takes.expect("generic group always present");

        let index = if self.round_robin { pick(&mut self.rng, takes.ids.len(), takes.last) } else { 0 };
        takes.last = Some(index);
        let (rate_mul, derived_db) = if takes.derived { (DERIVED_RATE, DERIVED_DB) } else { (1.0, 0.0) };

        VoiceSpec {
            sample: takes.ids[index],
            rate: stroke.pitch * (1.0 + tone.pitch * n) * rate_mul,
            gain: db_to_gain(tone.volume_db * n + offset_db + derived_db),
            shelf_db: tone.brightness_db * n,
            transient_db: tone.transient_db * n,
        }
    }

    fn bank(&self) -> Arc<SampleBank> {
        self.bank.clone()
    }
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

fn decode_wav(bytes: &[u8]) -> Result<Sample, String> {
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
    Ok(Sample { data: trim_leading_silence(mono, spec.sample_rate), rate: spec.sample_rate })
}

/// Drops silence before the onset (MP3-sourced files often carry some), so
/// it doesn't add latency. Keeps 1 ms of pre-roll.
fn trim_leading_silence(data: Vec<f32>, rate: u32) -> Vec<f32> {
    let peak = data.iter().fold(0f32, |m, x| m.max(x.abs()));
    let threshold = peak * 0.05;
    let onset = data.iter().position(|x| x.abs() >= threshold).unwrap_or(0);
    let start = onset.saturating_sub(rate as usize / 1000);
    data[start..].to_vec()
}

/// A provisional release from a press: half as long, without the low end,
/// faded out. Pitch and level are adjusted at playback.
fn derive_release(press: &Sample) -> Sample {
    let mut hp = Biquad::high_pass(press.rate as f32, 500.0);
    let len = (press.data.len() / 2).max(1);
    let fade = (press.rate as usize / 100).min(len);
    let data = press.data[..len]
        .iter()
        .enumerate()
        .map(|(i, &x)| {
            let left = len - i;
            let g = if left < fade { left as f32 / fade as f32 } else { 1.0 };
            hp.process(x) * g
        })
        .collect();
    Sample { data, rate: press.rate }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mixer::Mixer;

    const LETTER: Key = Key { id: 4, class: KeyClass::Generic };

    /// WAV bytes of a decaying noise burst: broadband, like a click.
    fn click_wav(seed: u64, len: usize) -> Vec<u8> {
        let mut rng = SmallRng::seed_from_u64(seed);
        let spec = hound::WavSpec { channels: 1, sample_rate: 44_100, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut cursor = Cursor::new(Vec::new());
        let mut w = hound::WavWriter::new(&mut cursor, spec).unwrap();
        for i in 0..len {
            let env = (-(i as f32) / 600.0).exp();
            let x: f32 = rng.random_range(-1.0..1.0);
            w.write_sample((x * env * 20_000.0) as i16).unwrap();
        }
        w.finalize().unwrap();
        cursor.into_inner()
    }

    fn test_pack(with_release: bool) -> SamplePack {
        let mut manifest = String::from("name = \"Test\"\n[press]\ngeneric = [\"a.wav\", \"b.wav\", \"c.wav\"]\n");
        if with_release {
            manifest.push_str("[release]\ngeneric = [\"r.wav\"]\n");
        }
        let read = move |path: &str| -> io::Result<Vec<u8>> {
            match path {
                "pack.toml" => Ok(manifest.clone().into_bytes()),
                "a.wav" => Ok(click_wav(1, 3000)),
                "b.wav" => Ok(click_wav(2, 3000)),
                "c.wav" => Ok(click_wav(3, 3000)),
                "r.wav" => Ok(click_wav(4, 2000)),
                _ => Err(io::ErrorKind::NotFound.into()),
            }
        };
        SamplePack::load(&read, ToneConfig::default(), 0).unwrap()
    }

    fn render(pack: &mut SamplePack, stroke: Stroke) -> Vec<f32> {
        let spec = pack.voice(LETTER, &stroke);
        let mut mixer = Mixer::new(pack.bank(), 44_100, 4);
        mixer.start(&spec);
        let mut out = vec![0.0; 6000];
        mixer.render(&mut out);
        out
    }

    fn energy(x: &[f32]) -> f32 {
        x.iter().map(|v| v * v).sum()
    }

    /// Energy of the first difference: weighs high frequencies more.
    fn bright_energy(x: &[f32]) -> f32 {
        x.windows(2).map(|w| (w[1] - w[0]).powi(2)).sum()
    }

    #[test]
    fn harder_strokes_are_louder_and_brighter() {
        let mut pack = test_pack(true);
        let mut hard_e = 0.0;
        let mut soft_e = 0.0;
        let mut hard_ratio = 0.0;
        let mut soft_ratio = 0.0;
        // Alternate takes are random; average over a few to compare like with like.
        for _ in 0..12 {
            let hard = render(&mut pack, Stroke { kind: StrokeKind::Press, intensity: 1.4, pitch: 1.0 });
            let soft = render(&mut pack, Stroke { kind: StrokeKind::Press, intensity: 0.6, pitch: 1.0 });
            hard_e += energy(&hard);
            soft_e += energy(&soft);
            hard_ratio += bright_energy(&hard) / energy(&hard);
            soft_ratio += bright_energy(&soft) / energy(&soft);
        }
        assert!(hard_e > soft_e * 1.5, "energy {hard_e} vs {soft_e}");
        assert!(hard_ratio > soft_ratio * 1.05, "brightness {hard_ratio} vs {soft_ratio}");
    }

    #[test]
    fn takes_never_repeat_back_to_back() {
        let mut pack = test_pack(true);
        let stroke = Stroke { kind: StrokeKind::Press, intensity: 1.0, pitch: 1.0 };
        let ids: Vec<SampleId> = (0..200).map(|_| pack.voice(LETTER, &stroke).sample).collect();
        assert!(ids.windows(2).all(|w| w[0] != w[1]));
        assert_eq!(ids.iter().collect::<std::collections::HashSet<_>>().len(), 3);
    }

    #[test]
    fn missing_releases_are_derived_shorter_and_softer() {
        let mut pack = test_pack(false);
        assert!(pack.has_derived_releases());
        let press = render(&mut pack, Stroke { kind: StrokeKind::Press, intensity: 1.0, pitch: 1.0 });
        let release = render(&mut pack, Stroke { kind: StrokeKind::Release, intensity: 0.6, pitch: 1.0 });
        let len = |x: &[f32]| x.iter().rposition(|v| v.abs() > 1e-6).unwrap_or(0);
        assert!(len(&release) < len(&press));
        assert!(energy(&release) < energy(&press) / 2.0);
    }

    #[test]
    fn manifest_without_generic_is_rejected() {
        let read = |path: &str| -> io::Result<Vec<u8>> {
            match path {
                "pack.toml" => Ok(b"name = \"X\"\n[press]\nspace = [\"a.wav\"]\n".to_vec()),
                _ => Ok(click_wav(1, 100)),
            }
        };
        assert!(matches!(SamplePack::load(&read, ToneConfig::default(), 0), Err(PackError::Manifest(_))));
    }

    #[test]
    fn leading_silence_is_trimmed() {
        let mut data = vec![0.0; 2000];
        data.extend([0.5, -0.4, 0.3]);
        let trimmed = trim_leading_silence(data, 44_100);
        assert!(trimmed.len() < 100);
    }
}
