//! Realtime output. Owns the audio stream on its own thread, rebuilds it when
//! the device goes away or the pack changes, and mixes voices in the callback
//! with no allocation and no locks.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, ErrorKind, FromSample, SampleFormat, SizedSample, StreamConfig, SupportedBufferSize};
use keymesh_sound::{Mixer, SampleBank, VoiceSpec};

/// Frames per callback we ask for: ~1.3 ms at 48 kHz.
const TARGET_BUFFER: u32 = 64;
const QUEUE: usize = 256;
const VOICES: usize = 32;
const SCRATCH: usize = 8192;
const RETRY: Duration = Duration::from_secs(2);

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
    queue: Arc<Mutex<Option<rtrb::Producer<VoiceSpec>>>>,
    volume: Arc<AtomicU32>,
    status: Arc<Mutex<Status>>,
    /// Output delay as the device reports it, in µs; 0 until known.
    latency_us: Arc<AtomicU32>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Engine {
    pub fn start(bank: Arc<SampleBank>, volume: f32) -> Self {
        let (control, rx) = mpsc::channel();
        let queue = Arc::new(Mutex::new(None));
        let volume = Arc::new(AtomicU32::new(volume.to_bits()));
        let status = Arc::new(Mutex::new(Status::Starting));
        let latency_us = Arc::new(AtomicU32::new(0));
        let owner = Owner {
            bank,
            queue: queue.clone(),
            volume: volume.clone(),
            status: status.clone(),
            latency_us: latency_us.clone(),
        };
        let thread = thread::Builder::new()
            .name("keymesh-audio".into())
            .spawn(move || owner.run(rx))
            .expect("spawn audio thread");
        Engine { control, queue, volume, status, latency_us, thread: Some(thread) }
    }

    /// How long after we hand over a sample it reaches the ears: our buffer
    /// plus what the device adds (Bluetooth headphones add ~200 ms).
    pub fn output_latency(&self) -> Option<Duration> {
        match self.latency_us.load(Ordering::Relaxed) {
            0 => None,
            us => Some(Duration::from_micros(us as u64)),
        }
    }

    /// Queues a voice. Dropped silently if the stream isn't up or is saturated.
    pub fn play(&self, spec: VoiceSpec) {
        if let Ok(mut slot) = self.queue.lock()
            && let Some(producer) = slot.as_mut()
        {
            let _ = producer.push(spec);
        }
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
    queue: Arc<Mutex<Option<rtrb::Producer<VoiceSpec>>>>,
    volume: Arc<AtomicU32>,
    status: Arc<Mutex<Status>>,
    latency_us: Arc<AtomicU32>,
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
        let shared = Shared { volume: self.volume.clone(), latency_us: self.latency_us.clone(), broken };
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
    broken: Arc<AtomicBool>,
}

fn build<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    mut mixer: Mixer,
    mut consumer: rtrb::Consumer<VoiceSpec>,
    Shared { volume, latency_us, broken }: Shared,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels.max(1) as usize;
    let mut left = vec![0.0f32; SCRATCH];
    let mut right = vec![0.0f32; SCRATCH];
    device
        .build_output_stream::<T, _, _>(
            *config,
            move |data: &mut [T], info: &cpal::OutputCallbackInfo| {
                let ts = info.timestamp();
                let delay = ts.playback.duration_since(ts.callback).as_micros().min(u32::MAX as u128) as u32;
                latency_us.store(delay.max(1), Ordering::Relaxed);
                while let Ok(spec) = consumer.pop() {
                    mixer.start(&spec);
                }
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
