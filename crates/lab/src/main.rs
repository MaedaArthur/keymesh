//! keymesh-lab: renders typing sequences to WAV so the variation can be tuned
//! by ear. Every scenario is rendered twice — with the model and with it
//! switched off (`-flat`) — for A/B listening.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Parser, ValueEnum};
use keymesh_capture::macos_key;
use keymesh_sound::{Mixer, SamplePack, SoundSource, ToneConfig};
use keymesh_variation::{Key, KeyClass, KeyEvent, Variation, VariationConfig};
use rand::rngs::SmallRng;
use rand::{RngExt, SeedableRng};

const OUT_RATE: u32 = 48_000;
const TAIL_MS: u64 = 600;

#[derive(Parser)]
#[command(about = "Render typing sequences to WAV for listening tests")]
struct Args {
    /// Pack folder (with pack.toml).
    #[arg(long, default_value = "packs/cream")]
    pack: PathBuf,
    /// Output folder.
    #[arg(long, default_value = "lab-out")]
    out: PathBuf,
    #[arg(long, value_enum, default_value_t = Scenario::All)]
    scenario: Scenario,
    /// Render a recorded sequence instead: CSV lines of `class,id,press_ms,release_ms`
    /// where class is generic|space|enter|backspace|modifier.
    #[arg(long)]
    timings: Option<PathBuf>,
    #[arg(long, default_value_t = 1)]
    seed: u64,
    /// Tone and variation settings, in the app's config.toml format.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Print what loading learned about the pack (level calibration) and exit.
    #[arg(long)]
    analyze: bool,
}

#[derive(Clone, Copy, PartialEq, ValueEnum)]
enum Scenario {
    All,
    Sentence,
    Burst,
    Pauses,
    Held,
    /// Fast typing where each key goes down before the previous one is up.
    Rollover,
    /// Groups of 3–5 keys landing within 0–20 ms of each other.
    Chord,
    /// One key tapped fast with two fingers (~95 ms apart).
    Repeat,
}

/// The parts of the app's config.toml the lab uses.
#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct Settings {
    variation: VariationConfig,
    tone: ToneConfig,
}

struct Press {
    key: Key,
    down_ms: f64,
    up_ms: f64,
}

fn main() -> Result<()> {
    let args = Args::parse();
    if args.analyze {
        return analyze(&args.pack);
    }
    fs::create_dir_all(&args.out)?;

    let sequences: Vec<(String, Vec<Press>)> = match &args.timings {
        Some(path) => {
            let name = path.file_stem().map_or("timings".into(), |s| s.to_string_lossy().into_owned());
            vec![(name, read_timings(path)?)]
        }
        None => {
            let mut rng = SmallRng::seed_from_u64(args.seed);
            let all = [
                Scenario::Sentence,
                Scenario::Burst,
                Scenario::Pauses,
                Scenario::Held,
                Scenario::Rollover,
                Scenario::Chord,
                Scenario::Repeat,
            ];
            all.into_iter()
                .filter(|s| args.scenario == Scenario::All || args.scenario == *s)
                .map(|s| (scenario_name(s).to_string(), synthesize(s, &mut rng)))
                .collect()
        }
    };

    let settings = match &args.config {
        Some(path) => toml::from_str::<Settings>(&fs::read_to_string(path)?)
            .with_context(|| format!("reading {}", path.display()))?,
        None => Settings::default(),
    };
    for (name, presses) in &sequences {
        for (suffix, cfg) in [("", settings.variation.clone()), ("-flat", VariationConfig::flat())] {
            let flat = !suffix.is_empty();
            let mut pack = SamplePack::from_dir(&args.pack, settings.tone.clone(), args.seed)
                .with_context(|| format!("loading pack {}", args.pack.display()))?;
            pack.set_round_robin(!flat);
            let audio = render(presses, Variation::new(cfg, args.seed), &mut pack);
            let path = args.out.join(format!("{name}{suffix}.wav"));
            write_wav(&path, &audio)?;
            println!("{:<28} {:>3} keys  {:>5.1} s", path.display(), presses.len(), audio.0.len() as f32 / OUT_RATE as f32);
        }
    }
    Ok(())
}

fn analyze(pack: &Path) -> Result<()> {
    let pack = SamplePack::from_dir(pack, ToneConfig::default(), 0)
        .with_context(|| format!("loading pack {}", pack.display()))?;
    println!("{}: pack gain {:+.1} dB to the shared level; groups against generic:", pack.name, pack.report().pack_gain_db);
    for (group, db) in &pack.report().calibration_db {
        println!("  {group:<20} {db:+.1} dB");
    }
    let lengths: Vec<String> = pack.report().group_ms.iter().map(|(g, ms)| format!("{g} {ms:.0}")).collect();
    println!("  rings (ms): {}", lengths.join(", "));
    for (group, ms, letters, done) in &pack.report().duration_fixes {
        println!("  {group:<20} rang {ms:.0} ms vs the letters' {letters:.0} ms: {done}");
    }
    Ok(())
}

fn render(presses: &[Press], mut variation: Variation, pack: &mut SamplePack) -> (Vec<f32>, Vec<f32>) {
    let mut events: Vec<(f64, KeyEvent)> = Vec::new();
    for p in presses {
        let at = |ms: f64| Duration::from_micros((ms * 1000.0) as u64);
        events.push((p.down_ms, KeyEvent::Pressed { key: p.key, at: at(p.down_ms) }));
        events.push((p.up_ms, KeyEvent::Released { key: p.key, at: at(p.up_ms) }));
    }
    events.sort_by(|a, b| a.0.total_cmp(&b.0));

    let end_ms = events.last().map_or(0.0, |e| e.0) + TAIL_MS as f64;
    let total = (end_ms / 1000.0 * OUT_RATE as f64) as usize;
    let bank = pack.bank();
    let mut mixer = Mixer::new(Arc::clone(&bank), OUT_RATE, 32);
    let mut left = vec![0.0f32; total];
    let mut right = vec![0.0f32; total];
    let mut cursor = 0;

    for (ms, event) in events {
        let frame = ((ms / 1000.0 * OUT_RATE as f64) as usize).min(total);
        mixer.render_stereo(&mut left[cursor..frame], &mut right[cursor..frame]);
        cursor = frame;
        if let Some(stroke) = variation.on_event(event) {
            let key = match event {
                KeyEvent::Pressed { key, .. } | KeyEvent::Released { key, .. } => key,
            };
            mixer.start(&pack.voice(key, &stroke));
        }
    }
    mixer.render_stereo(&mut left[cursor..], &mut right[cursor..]);
    (left, right)
}

fn scenario_name(s: Scenario) -> &'static str {
    match s {
        Scenario::All => "all",
        Scenario::Sentence => "sentence",
        Scenario::Burst => "burst",
        Scenario::Pauses => "pauses",
        Scenario::Held => "held",
        Scenario::Rollover => "rollover",
        Scenario::Chord => "chord",
        Scenario::Repeat => "repeat",
    }
}

fn synthesize(scenario: Scenario, rng: &mut SmallRng) -> Vec<Press> {
    let mut t = 300.0;
    let mut out = Vec::new();
    let jitter = |rng: &mut SmallRng, spread: f64| -> f64 {
        // Log-normal-ish multiplier around 1.
        let g: f64 = (0..4).map(|_| rng.random_range(-1.0..1.0)).sum::<f64>() / 2.0;
        (g * spread).exp()
    };
    let press = |out: &mut Vec<Press>, key: Key, t: f64, hold: f64| {
        out.push(Press { key, down_ms: t, up_ms: t + hold });
    };
    match scenario {
        Scenario::Sentence => {
            let text = "The quick brown fox jumps over the lazy dog. Pack my box with five dozen liquor jugs.\n";
            for c in text.chars() {
                let hold = 85.0 * jitter(rng, 0.2);
                if c.is_uppercase() {
                    let shift = macos_key(56);
                    press(&mut out, shift, t - 60.0, hold + 110.0);
                }
                press(&mut out, key_for(c), t, hold);
                let base = if c == ' ' { 210.0 } else if c == '.' { 450.0 } else { 160.0 };
                t += base * jitter(rng, 0.3);
            }
        }
        Scenario::Burst => {
            for c in "asdfghjkl asdfghjkl qwertyuiop".chars() {
                press(&mut out, key_for(c), t, 60.0 * jitter(rng, 0.2));
                t += 68.0 * jitter(rng, 0.15);
            }
        }
        Scenario::Pauses => {
            for word in ["hello", "there", "thinking", "about", "it"] {
                for c in word.chars().chain([' ']) {
                    press(&mut out, key_for(c), t, 85.0 * jitter(rng, 0.2));
                    t += 150.0 * jitter(rng, 0.3);
                }
                t += rng.random_range(1000.0..2500.0);
            }
        }
        Scenario::Held => {
            for c in "a s d f".chars() {
                let hold = if c == ' ' { 90.0 } else { rng.random_range(600.0..1200.0) };
                press(&mut out, key_for(c), t, hold);
                t += hold + 250.0;
            }
        }
        Scenario::Rollover => {
            for c in "the quick brown fox jumps over the lazy dog and then types even faster ".chars() {
                let gap = 85.0 * jitter(rng, 0.25);
                press(&mut out, key_for(c), t, gap * 1.5 * jitter(rng, 0.2));
                t += gap;
            }
        }
        Scenario::Chord => {
            for group in ["asdf", "jkl", "qwert", "zxc", "uiop", "gh j", "vbnm", "er t"] {
                for c in group.chars() {
                    press(&mut out, key_for(c), t + rng.random_range(0.0..20.0), 150.0 * jitter(rng, 0.2));
                }
                t += 650.0;
            }
        }
        Scenario::Repeat => {
            let backspace = key_for('\u{8}');
            press(&mut out, backspace, t, 70.0);
            t += 1500.0;
            for _ in 0..20 {
                press(&mut out, backspace, t, 45.0 * jitter(rng, 0.15));
                t += 95.0 * jitter(rng, 0.12);
            }
        }
        Scenario::All => unreachable!(),
    }
    out
}

/// macOS virtual key codes, so the per-key character matches the app.
fn key_for(c: char) -> Key {
    const LAYOUT: &str = "asdfhgzxcv_bqweryt123465=97-80]ou[ip_lj'k;\\,/nm.";
    let id = match c.to_ascii_lowercase() {
        ' ' => 49,
        '\n' => 36,
        '\u{8}' => 51,
        l => LAYOUT.find(l).map_or(100 + l as u32, |i| i as u32),
    };
    macos_key(id as u16)
}

fn read_timings(path: &Path) -> Result<Vec<Press>> {
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = line.split(',').map(str::trim).collect();
        if f.len() != 4 {
            bail!("{}:{}: expected class,id,press_ms,release_ms", path.display(), n + 1);
        }
        let class = match f[0] {
            "generic" => KeyClass::Generic,
            "space" => KeyClass::Space,
            "enter" => KeyClass::Enter,
            "backspace" => KeyClass::Backspace,
            "modifier" => KeyClass::Modifier,
            other => bail!("{}:{}: unknown class {other}", path.display(), n + 1),
        };
        let parse = |s: &str| s.parse::<f64>().with_context(|| format!("{}:{}: bad number {s}", path.display(), n + 1));
        let id: u16 = f[1].parse()?;
        let key = Key { class, ..macos_key(id) };
        out.push(Press { key, down_ms: parse(f[2])?, up_ms: parse(f[3])? });
    }
    Ok(out)
}

fn write_wav(path: &Path, (left, right): &(Vec<f32>, Vec<f32>)) -> Result<()> {
    let spec = hound::WavSpec { channels: 2, sample_rate: OUT_RATE, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec)?;
    for (&l, &r) in left.iter().zip(right.iter()) {
        w.write_sample((l.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)?;
        w.write_sample((r.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)?;
    }
    w.finalize()?;
    Ok(())
}
