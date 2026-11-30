//! Realtime output. Owns the audio stream on its own thread, rebuilds it when
//! the device goes away or the pack changes, and mixes voices in the callback
//! with no allocation and no locks.
//!
//! Timing is steady: each voice carries the moment its key was handled and
//! starts a fixed delay after it, placed sample-accurately inside the buffer,
//! instead of at the start of whichever buffer comes next. Without that the
//! delay from key to sound wanders by up to a buffer; with it, only what the
//! device adds after us is left (Bluetooth's ~200 ms becomes a steady echo
//! the ear gets used to, not a jittery one).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, ErrorKind, FromSample, SampleFormat, SizedSample, StreamConfig, SupportedBufferSize};
use keymesh_sound::{Mixer, SampleBank, VoiceSpec};

/// Frames per callback we ask for: ~1.3 ms at 48 kHz.
#[cfg(not(target_os = "linux"))]
const TARGET_BUFFER: u32 = 64;
/// ALSA (and PipeWire behind it) underruns at 64; 256 is ~5 ms at 48 kHz.
#[cfg(target_os = "linux")]
const TARGET_BUFFER: u32 = 256;
const QUEUE: usize = 256;
const VOICES: usize = 32;
const SCRATCH: usize = 8192;
const RETRY: Duration = Duration::from_secs(2);
/// Head room on top of one buffer for the fixed key-to-sound delay: covers
/// the capture thread and the audio thread waking up a little late.
const TIMING_MARGIN: Duration = Duration::from_millis(1);

/// A voice and when its key was handled.
#[derive(Clone, Copy)]
struct Timed {
    spec: VoiceSpec,
    at: Instant,
}

/// Key-to-sound delay as scheduled inside our own output (the device's own
/// latency comes on top, the same for every stroke).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Timing {
    pub strokes: u32,
    /// Shortest and longest delay of the strokes since the last reading.
    pub min: Duration,
    pub max: Duration,
    /// What the delay would have ranged over starting each voice at the
    /// beginning of the next buffer, as before.
    pub unscheduled_min: Duration,
    pub unscheduled_max: Duration,
    /// Strokes that arrived later than the fixed delay and started at once.
    pub late: u32,
}

/// The callback's running numbers for [`Timing`], in µs.
struct TimingStats {
    strokes: AtomicU32,
    min: AtomicU32,
    max: AtomicU32,
    unscheduled_min: AtomicU32,
    unscheduled_max: AtomicU32,
    late: AtomicU32,
}

impl Default for TimingStats {
    fn default() -> Self {
        TimingStats {
            strokes: AtomicU32::new(0),
            min: AtomicU32::new(u32::MAX),
            max: AtomicU32::new(0),
            unscheduled_min: AtomicU32::new(u32::MAX),
            unscheduled_max: AtomicU32::new(0),
            late: AtomicU32::new(0),
        }
    }
}

impl TimingStats {
    fn record(&self, delay_us: u32, unscheduled_us: u32, late: bool) {
        self.strokes.fetch_add(1, Ordering::Relaxed);
        self.min.fetch_min(delay_us, Ordering::Relaxed);
        self.max.fetch_max(delay_us, Ordering::Relaxed);
        self.unscheduled_min.fetch_min(unscheduled_us, Ordering::Relaxed);
        self.unscheduled_max.fetch_max(unscheduled_us, Ordering::Relaxed);
        if late {
            self.late.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// The numbers since the last reading, which starts a new one. A stroke
    /// recorded mid-reading may land in either; that's fine for a log line.
    fn take(&self) -> Option<Timing> {
        let us = |a: &AtomicU32, reset: u32| Duration::from_micros(a.swap(reset, Ordering::Relaxed) as u64);
        let strokes = self.strokes.swap(0, Ordering::Relaxed);
        let timing = Timing {
            strokes,
            min: us(&self.min, u32::MAX),
            max: us(&self.max, 0),
            unscheduled_min: us(&self.unscheduled_min, u32::MAX),
            unscheduled_max: us(&self.unscheduled_max, 0),
            late: self.late.swap(0, Ordering::Relaxed),
        };
        (strokes > 0).then_some(timing)
    }
}


#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Starting,
    Running { device: String, rate: u32, buffer_frames: Option<u32> },
    Failed(String),
}

enum Control {
    SetBank(Arc<SampleBank>),
    Shutdown,
}

pub struct Engine {
    control: mpsc::Sender<Control>,
    queue: Arc<Mutex<Option<rtrb::Producer<Timed>>>>,
    volume: Arc<AtomicU32>,
    status: Arc<Mutex<Status>>,
    /// Output delay as the device reports it, in µs; 0 until known.
    latency_us: Arc<AtomicU32>,
    timing: Arc<TimingStats>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Engine {
    pub fn start(bank: Arc<SampleBank>, volume: f32) -> Self {
        let (control, rx) = mpsc::channel();
        let queue = Arc::new(Mutex::new(None));
        let volume = Arc::new(AtomicU32::new(volume.to_bits()));
        let status = Arc::new(Mutex::new(Status::Starting));
        let latency_us = Arc::new(AtomicU32::new(0));
        let timing = Arc::new(TimingStats::default());
        let owner = Owner {
            bank,
            queue: queue.clone(),
            volume: volume.clone(),
            status: status.clone(),
            latency_us: latency_us.clone(),
            timing: timing.clone(),
        };
        let thread = thread::Builder::new()
            .name("keymesh-audio".into())
            .spawn(move || owner.run(rx))
            .expect("spawn audio thread");
        Engine { control, queue, volume, status, latency_us, timing, thread: Some(thread) }
    }

    /// How long after we hand over a sample it reaches the ears: our buffer
    /// plus what the device adds (Bluetooth headphones add ~200 ms).
    pub fn output_latency(&self) -> Option<Duration> {
        match self.latency_us.load(Ordering::Relaxed) {
            0 => None,
            us => Some(Duration::from_micros(us as u64)),
        }
    }

    /// Queues a voice for the key handled just now; it sounds a fixed delay
    /// later. Dropped silently if the stream isn't up or is saturated.
    pub fn play(&self, spec: VoiceSpec) {
        let at = Instant::now();
        if let Ok(mut slot) = self.queue.lock()
            && let Some(producer) = slot.as_mut()
        {
            let _ = producer.push(Timed { spec, at });
        }
    }

    /// Key-to-sound timing since the last call, if anything played.
    pub fn take_timing(&self) -> Option<Timing> {
        self.timing.take()
    }

    pub fn set_volume(&self, volume: f32) {
        self.volume.store(volume.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn set_bank(&self, bank: Arc<SampleBank>) {
        let _ = self.control.send(Control::SetBank(bank));
    }

    pub fn status(&self) -> Status {
        self.status.lock().map(|s| s.clone()).unwrap_or(Status::Starting)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.control.send(Control::Shutdown);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Owner {
    bank: Arc<SampleBank>,
    queue: Arc<Mutex<Option<rtrb::Producer<Timed>>>>,
    volume: Arc<AtomicU32>,
    status: Arc<Mutex<Status>>,
    latency_us: Arc<AtomicU32>,
    timing: Arc<TimingStats>,
}

impl Owner {
    fn run(mut self, rx: mpsc::Receiver<Control>) {
        loop {
            let broken = Arc::new(AtomicBool::new(false));
            let stream = match self.open(broken.clone()) {
                Ok((stream, status)) => {
                    log::info!("audio: {status:?}");
                    self.set_status(status);
                    Some(stream)
                }
                Err(e) => {
                    log::warn!("audio: {e}");
                    self.set_status(Status::Failed(e));
                    None
                }
            };

            // Wait until something forces a rebuild.
            loop {
                match rx.recv_timeout(if stream.is_some() { Duration::from_millis(500) } else { RETRY }) {
                    Ok(Control::SetBank(bank)) => {
                        self.bank = bank;
                        break;
                    }
                    Ok(Control::Shutdown) | Err(RecvTimeoutError::Disconnected) => return,
                    Err(RecvTimeoutError::Timeout) => {
                        if stream.is_none() || broken.load(Ordering::Relaxed) {
                            break;
                        }
                        self.follow_default_device();
                    }
                }
            }
            if let Ok(mut slot) = self.queue.lock() {
                *slot = None;
            }
            drop(stream);
        }
    }

    /// The stream follows the default output on its own; keep its name current.
    fn follow_default_device(&self) {
        let Some(name) = default_device_name() else { return };
        if let Ok(mut status) = self.status.lock()
            && let Status::Running { device, .. } = &mut *status
            && *device != name
        {
            log::info!("audio: now playing on {name}");
            *device = name;
        }
    }

    fn set_status(&self, status: Status) {
        if let Ok(mut s) = self.status.lock() {
            *s = status;
        }
    }

    fn open(&self, broken: Arc<AtomicBool>) -> Result<(cpal::Stream, Status), String> {
        let host = cpal::default_host();
        let device = host.default_output_device().ok_or("no output device")?;
        let name = device.description().map(|d| d.name().to_string()).unwrap_or_else(|_| "output".into());
        let supported = device.default_output_config().map_err(|e| e.to_string())?;

        let buffer_frames = match supported.buffer_size() {
            SupportedBufferSize::Range { min, max } => Some(TARGET_BUFFER.clamp(*min, *max)),
            SupportedBufferSize::Unknown => None,
        };
        let config = StreamConfig {
            channels: supported.channels(),
            sample_rate: supported.sample_rate(),
            buffer_size: buffer_frames.map_or(BufferSize::Default, BufferSize::Fixed),
        };

        self.latency_us.store(0, Ordering::Relaxed);
        let (producer, consumer) = rtrb::RingBuffer::new(QUEUE);
        let mixer = Mixer::new(self.bank.clone(), config.sample_rate, VOICES);
        let shared = Shared {
            volume: self.volume.clone(),
            latency_us: self.latency_us.clone(),
            timing: self.timing.clone(),
            broken,
        };
        let stream = match supported.sample_format() {
            SampleFormat::F32 => build::<f32>(&device, &config, mixer, consumer, shared),
            SampleFormat::I16 => build::<i16>(&device, &config, mixer, consumer, shared),
            SampleFormat::I32 => build::<i32>(&device, &config, mixer, consumer, shared),
            other => return Err(format!("unsupported sample format {other}")),
        }?;
        stream.play().map_err(|e| e.to_string())?;

        if let Ok(mut slot) = self.queue.lock() {
            *slot = Some(producer);
        }
        Ok((stream, Status::Running { device: name, rate: config.sample_rate, buffer_frames }))
    }
}

fn default_device_name() -> Option<String> {
    let device = cpal::default_host().default_output_device()?;
    device.description().ok().map(|d| d.name().to_string())
}

/// What the audio callback shares with the rest of the engine.
struct Shared {
    volume: Arc<AtomicU32>,
    latency_us: Arc<AtomicU32>,
    timing: Arc<TimingStats>,
    broken: Arc<AtomicBool>,
}

/// The fixed key-to-sound delay for one stream: one buffer (the longest seen)
/// plus [`TIMING_MARGIN`].
#[derive(Default)]
struct Schedule {
    longest: usize,
}

#[derive(Debug, PartialEq)]
enum Placement {
    /// Starts `wait` frames into this buffer.
    Now { wait: u32, delay_us: u32, unscheduled_us: u32, late: bool },
    /// Falls past the end of this buffer.
    Later,
}

impl Schedule {
    fn delay(&mut self, frames: usize, rate: f64) -> Duration {
        self.longest = self.longest.max(frames);
        Duration::from_secs_f64(self.longest as f64 / rate) + TIMING_MARGIN
    }

    /// Where a voice for a key handled `at` lands in the buffer starting `now`.
    fn place(&self, at: Instant, now: Instant, delay: Duration, frames: usize, rate: f64) -> Placement {
        let age = now.saturating_duration_since(at);
        let us = |d: Duration| d.as_micros().min(u32::MAX as u128) as u32;
        let Some(wait) = delay.checked_sub(age) else {
            return Placement::Now { wait: 0, delay_us: us(age), unscheduled_us: us(age), late: true };
        };
        let wait_frames = (wait.as_secs_f64() * rate).round() as usize;
        if wait_frames >= frames {
            return Placement::Later;
        }
        Placement::Now { wait: wait_frames as u32, delay_us: us(delay), unscheduled_us: us(age), late: false }
    }
}

fn build<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    mut mixer: Mixer,
    mut consumer: rtrb::Consumer<Timed>,
    Shared { volume, latency_us, timing, broken }: Shared,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels.max(1) as usize;
    let mut left = vec![0.0f32; SCRATCH];
    let mut right = vec![0.0f32; SCRATCH];
    let rate = config.sample_rate as f64;
    // Voices whose start falls in a later buffer; allocated once, here.
    let mut pending: Vec<Timed> = Vec::with_capacity(QUEUE);
    let mut schedule = Schedule::default();
    device
        .build_output_stream::<T, _, _>(
            *config,
            move |data: &mut [T], info: &cpal::OutputCallbackInfo| {
                let ts = info.timestamp();
                let delay = ts.playback.duration_since(ts.callback).as_micros().min(u32::MAX as u128) as u32;
                latency_us.store(delay.max(1), Ordering::Relaxed);
                let now = Instant::now();
                let frames = data.len() / channels;
                while pending.len() < pending.capacity()
                    && let Ok(timed) = consumer.pop()
                {
                    pending.push(timed);
                }
                let delay = schedule.delay(frames, rate);
                pending.retain(|t| match schedule.place(t.at, now, delay, frames, rate) {
                    Placement::Now { wait, delay_us, unscheduled_us, late } => {
                        mixer.start_after(&t.spec, wait);
                        timing.record(delay_us, unscheduled_us, late);
                        false
                    }
                    Placement::Later => true,
                });
                mixer.set_master(f32::from_bits(volume.load(Ordering::Relaxed)));
                for chunk in data.chunks_mut(SCRATCH * channels) {
                    let frames = chunk.len() / channels;
                    let (l, r) = (&mut left[..frames], &mut right[..frames]);
                    mixer.render_stereo(l, r);
                    for ((frame, &a), &b) in chunk.chunks_mut(channels).zip(l.iter()).zip(r.iter()) {
                        // First two channels are left/right; any others get both.
                        match frame {
                            [only] => *only = T::from_sample(((a + b) * 0.5).clamp(-1.0, 1.0)),
                            [first, second, rest @ ..] => {
                                *first = T::from_sample(a.clamp(-1.0, 1.0));
                                *second = T::from_sample(b.clamp(-1.0, 1.0));
                                rest.fill(T::from_sample(((a + b) * 0.5).clamp(-1.0, 1.0)));
                            }
                            [] => {}
                        }
                    }
                }
            },
            move |err| match err.kind() {
                // Rerouted by the backend, or a glitch: the stream is still fine.
                ErrorKind::DeviceChanged | ErrorKind::Xrun => log::debug!("audio: {err}"),
                _ => {
                    log::warn!("audio stream error: {err}");
                    broken.store(true, Ordering::Relaxed);
                }
            },
            None,
        )
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 48_000.0;

    #[test]
    fn every_stroke_lands_the_same_delay_after_its_key() {
        let mut schedule = Schedule::default();
        let delay = schedule.delay(64, RATE);
        assert_eq!(delay, Duration::from_secs_f64(64.0 / RATE) + TIMING_MARGIN);
        let now = Instant::now() + Duration::from_millis(10);
        let mut placed = 0;
        // Keys handled at different moments before the buffer that starts at `now`.
        for age_us in [100, 900, 1300, 2000] {
            let at = now - Duration::from_micros(age_us);
            match schedule.place(at, now, delay, 64, RATE) {
                Placement::Now { wait, late, .. } => {
                    assert!(!late);
                    let lands = age_us as f64 / 1e6 + wait as f64 / RATE;
                    let off = lands - delay.as_secs_f64();
                    assert!(off.abs() <= 0.5 / RATE + 1e-9, "age {age_us} µs lands {off:e} s off");
                    placed += 1;
                }
                // Too fresh for this buffer: it would land past its end.
                Placement::Later => assert!(delay - Duration::from_micros(age_us) >= Duration::from_secs_f64(63.5 / RATE)),
            }
        }
        assert!(placed >= 2);
    }

    #[test]
    fn a_stroke_that_arrives_too_late_starts_at_once() {
        let mut schedule = Schedule::default();
        let delay = schedule.delay(64, RATE);
        let now = Instant::now() + Duration::from_millis(50);
        let placed = schedule.place(now - delay - Duration::from_millis(3), now, delay, 64, RATE);
        assert!(matches!(placed, Placement::Now { wait: 0, late: true, .. }));
    }

    #[test]
    fn the_delay_follows_the_longest_buffer() {
        let mut schedule = Schedule::default();
        let short = schedule.delay(64, RATE);
        let long = schedule.delay(512, RATE);
        assert!(long > short);
        assert_eq!(schedule.delay(64, RATE), long, "it never shrinks mid-stream");
    }

    #[test]
    fn timing_numbers_reset_on_reading() {
        let stats = TimingStats::default();
        stats.record(2300, 400, false);
        stats.record(2300, 1500, true);
        let t = stats.take().unwrap();
        assert_eq!((t.strokes, t.late), (2, 1));
        assert_eq!((t.min, t.max), (Duration::from_micros(2300), Duration::from_micros(2300)));
        assert_eq!((t.unscheduled_min, t.unscheduled_max), (Duration::from_micros(400), Duration::from_micros(1500)));
        assert!(stats.take().is_none());
        stats.record(2100, 50, false);
        assert_eq!(stats.take().unwrap().min, Duration::from_micros(2100));
    }
}
