//! keymesh-record: record your own keyboard into a keymesh pack.
//!
//! Listens to the microphone and to which keys move at the same time, walks
//! you through a few presses of each kind of key, then cuts and keeps the
//! best takes and writes a pack keymesh can play.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::Parser;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use keymesh_record::{KeyMark, choose, extract, group_name, takes_wanted, write_pack};
use keymesh_variation::{KeyClass, KeyEvent, StrokeKind};

#[derive(Parser)]
#[command(about = "Record your own keyboard into a keymesh pack")]
struct Args {
    /// Pack name (also its folder name).
    name: String,
    /// Where to write the pack [default: ~/.config/keymesh/packs/<name>].
    #[arg(long)]
    out: Option<PathBuf>,
    /// Letter presses to collect.
    #[arg(long, default_value_t = 16)]
    letters: usize,
    /// Also save the whole session as raw.wav, for troubleshooting.
    #[arg(long)]
    keep_raw: bool,
}

struct Step {
    class: KeyClass,
    count: usize,
    say: &'static str,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let out = match args.out {
        Some(p) => p,
        None => packs_dir()?.join(&args.name),
    };

    if !keymesh_capture::has_permission() {
        keymesh_capture::request_permission();
        if cfg!(target_os = "linux") {
            bail!("{}", keymesh_capture::permission_help());
        }
        bail!("this terminal needs Input Monitoring (System Settings ▸ Privacy & Security). Allow it and run again.");
    }

    let mic = Mic::start()?;
    println!("Microphone: {}", mic.device);
    println!("Put the mic near the keyboard, the closer the better.\n");
    print!("Measuring the room, stay quiet for 2 seconds… ");
    std::io::stdout().flush()?;
    thread::sleep(Duration::from_secs(2));
    println!("done.\n");

    let events: Arc<Mutex<Vec<(Instant, KeyEvent)>>> = Arc::default();
    let sink = events.clone();
    let capture = keymesh_capture::start(move |source, event| {
        if source != keymesh_capture::Source::Keyboard {
            return;
        }
        if let Ok(mut e) = sink.lock() {
            e.push((Instant::now(), event));
        }
    })
    .map_err(|e| anyhow::anyhow!("listening to the keyboard: {e}"))?;

    let steps = [
        Step { class: KeyClass::Generic, count: args.letters, say: "Press letter keys one at a time, about one per second. Hold each a moment (¼ s) before letting go." },
        Step { class: KeyClass::Space, count: 6, say: "Now SPACE, same pace." },
        Step { class: KeyClass::Enter, count: 4, say: "Now ENTER." },
        Step { class: KeyClass::Backspace, count: 4, say: "Now BACKSPACE (delete)." },
        Step { class: KeyClass::Modifier, count: 4, say: "Last: SHIFT." },
    ];
    println!("Your keystrokes will also show up in this terminal; that's fine.\n");
    for step in &steps {
        println!("{}", step.say);
        let from = events.lock().map(|e| e.len()).unwrap_or(0);
        loop {
            thread::sleep(Duration::from_millis(100));
            let done = events.lock().map(|e| presses_of(&e[from..], step.class)).unwrap_or(0);
            print!("\r  {done}/{}  ", step.count);
            std::io::stdout().flush()?;
            if done >= step.count {
                println!("✓");
                break;
            }
        }
    }
    thread::sleep(Duration::from_millis(800)); // let the last release ring out
    drop(capture);
    let (audio, rate, origin) = mic.stop();

    if audio.iter().all(|v| v.abs() < 1e-4) {
        bail!("the microphone recorded silence. Allow the microphone for this terminal (on macOS: System Settings ▸ Privacy & Security) and try again.");
    }
    let events = events.lock().map(|e| e.clone()).unwrap_or_default();
    let marks = marks(&events, origin);
    let (takes, rejected) = extract(&audio, rate, &marks);
    let chosen = choose(takes);

    println!("\nKept:");
    for class in [KeyClass::Generic, KeyClass::Space, KeyClass::Enter, KeyClass::Backspace, KeyClass::Modifier] {
        let count = |kind| chosen.iter().filter(|t| t.class == class && t.kind == kind).count();
        println!(
            "  {:<10} {} press, {} release (up to {})",
            group_name(class),
            count(StrokeKind::Press),
            count(StrokeKind::Release),
            takes_wanted(class)
        );
    }
    let dropped = rejected.silent + rejected.too_quiet + rejected.clipped + rejected.double_hit;
    if dropped > 0 {
        println!(
            "Left out {dropped}: {} not heard, {} too quiet, {} distorted, {} double hits.",
            rejected.silent, rejected.too_quiet, rejected.clipped, rejected.double_hit
        );
    }
    if !chosen.iter().any(|t| t.class == KeyClass::Generic && t.kind == StrokeKind::Press) {
        bail!("couldn't hear the letter keys clearly. Move the mic closer, make the room quieter, and try again.");
    }

    write_pack(&out, &args.name, rate, &chosen).with_context(|| format!("writing {}", out.display()))?;
    if args.keep_raw {
        write_raw(&out.join("raw.wav"), rate, &audio)?;
    }
    println!("\nSaved to {}", out.display());
    println!("In keymesh, pick it under Switch (restart keymesh if it was already open).");
    Ok(())
}

/// Where keymesh looks for your packs (same as the app's config folder).
fn packs_dir() -> Result<PathBuf> {
    if cfg!(target_os = "windows") {
        return Ok(dirs::config_dir().context("no config folder")?.join("keymesh").join("packs"));
    }
    Ok(dirs::home_dir().context("no home folder")?.join(".config/keymesh/packs"))
}

fn presses_of(events: &[(Instant, KeyEvent)], class: KeyClass) -> usize {
    events.iter().filter(|(_, e)| matches!(e, KeyEvent::Pressed { key, .. } if key.class == class)).count()
}

/// Pairs each press with its release, on the recording's timeline.
fn marks(events: &[(Instant, KeyEvent)], origin: Instant) -> Vec<KeyMark> {
    let secs = |t: &Instant| t.checked_duration_since(origin).map_or(0.0, |d| d.as_secs_f64());
    let mut marks: Vec<KeyMark> = Vec::new();
    let mut open: HashMap<u32, usize> = HashMap::new();
    for (t, event) in events {
        match event {
            KeyEvent::Pressed { key, .. } => {
                open.insert(key.id, marks.len());
                marks.push(KeyMark { class: key.class, pressed_s: secs(t), released_s: None });
            }
            KeyEvent::Released { key, .. } => {
                if let Some(i) = open.remove(&key.id) {
                    marks[i].released_s = Some(secs(t));
                }
            }
        }
    }
    marks
}

fn write_raw(path: &std::path::Path, rate: u32, data: &[f32]) -> Result<()> {
    let spec = hound::WavSpec { channels: 1, sample_rate: rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec)?;
    for &x in data {
        w.write_sample((x.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)?;
    }
    w.finalize()?;
    Ok(())
}

/// The microphone, recorded to memory (mono).
struct Mic {
    device: String,
    stream: cpal::Stream,
    rate: u32,
    stop: Arc<AtomicBool>,
    writer: thread::JoinHandle<Vec<f32>>,
    /// When the first recorded sample was captured.
    origin: Arc<OnceLock<Instant>>,
}

impl Mic {
    fn start() -> Result<Mic> {
        let device = cpal::default_host().default_input_device().context("no microphone found")?;
        let name = device.description().map(|d| d.name().to_string()).unwrap_or_else(|_| "microphone".into());
        let supported = device.default_input_config().context("reading the microphone's format")?;
        let config = supported.config();
        let rate = config.sample_rate;
        let (producer, mut consumer) = rtrb::RingBuffer::<f32>::new(rate as usize * 4);
        let origin = Arc::new(OnceLock::new());
        let stream = match supported.sample_format() {
            SampleFormat::F32 => build::<f32>(&device, &config, producer, origin.clone()),
            SampleFormat::I16 => build::<i16>(&device, &config, producer, origin.clone()),
            SampleFormat::I32 => build::<i32>(&device, &config, producer, origin.clone()),
            other => bail!("unsupported microphone format {other}"),
        }?;
        stream.play().context("starting the microphone")?;

        let stop = Arc::new(AtomicBool::new(false));
        let done = stop.clone();
        let writer = thread::spawn(move || {
            let mut audio = Vec::new();
            loop {
                let finished = done.load(Ordering::Relaxed);
                while let Ok(x) = consumer.pop() {
                    audio.push(x);
                }
                if finished {
                    return audio;
                }
                thread::sleep(Duration::from_millis(20));
            }
        });
        Ok(Mic { device: name, stream, rate, stop, writer, origin })
    }

    fn stop(self) -> (Vec<f32>, u32, Instant) {
        drop(self.stream);
        self.stop.store(true, Ordering::Relaxed);
        let audio = self.writer.join().unwrap_or_default();
        let origin = self.origin.get().copied().unwrap_or_else(Instant::now);
        (audio, self.rate, origin)
    }
}

fn build<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut producer: rtrb::Producer<f32>,
    origin: Arc<OnceLock<Instant>>,
) -> Result<cpal::Stream>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = config.channels.max(1) as usize;
    device
        .build_input_stream::<T, _, _>(
            *config,
            move |data: &[T], info: &cpal::InputCallbackInfo| {
                origin.get_or_init(|| {
                    let ts = info.timestamp();
                    Instant::now() - ts.callback.duration_since(ts.capture)
                });
                for frame in data.chunks(channels) {
                    let mono = frame.iter().map(|&s| s.to_sample::<f32>()).sum::<f32>() / channels as f32;
                    let _ = producer.push(mono);
                }
            },
            |err| eprintln!("microphone: {err}"),
            None,
        )
        .context("opening the microphone")
}
