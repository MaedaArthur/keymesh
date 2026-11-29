//! Reading and writing audio: any common format decoded in-process with
//! symphonia, downmixed to mono, resampled to [`RATE`], plus 16-bit WAV I/O.

use std::fs::File;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::formats::TrackType;
use symphonia::core::formats::probe::Hint;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

/// The sample rate packs are written at.
pub const RATE: u32 = 44_100;

/// Decodes any supported file to mono at its own sample rate (channels averaged).
pub fn decode_file(path: &Path) -> Result<(Vec<f64>, u32)> {
    let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .with_context(|| format!("unrecognized audio format: {}", path.display()))?;
    let track = format.default_track(TrackType::Audio).ok_or_else(|| anyhow!("no audio track"))?;
    let track_id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| anyhow!("no audio codec parameters"))?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .context("unsupported codec")?;

    let mut mono = Vec::new();
    let mut rate = 0;
    let mut scratch: Vec<f32> = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(SymError::IoError(_)) => break,
            Err(e) => return Err(e).context("reading audio"),
        };
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buf) => {
                let channels = buf.spec().channels().count().max(1);
                rate = buf.spec().rate();
                scratch.resize(buf.samples_interleaved(), 0.0);
                buf.copy_to_slice_interleaved(&mut scratch);
                mono.extend(
                    scratch
                        .chunks_exact(channels)
                        .map(|f| f.iter().map(|v| *v as f64).sum::<f64>() / channels as f64),
                );
            }
            Err(SymError::DecodeError(_)) | Err(SymError::IoError(_)) => continue,
            Err(e) => return Err(e).context("decoding audio"),
        }
    }
    if rate == 0 || mono.is_empty() {
        bail!("{}: no audio decoded", path.display());
    }
    Ok((mono, rate))
}

/// Decodes `path` to mono at [`RATE`], rounded to 16 bits like a WAV would be,
/// so what the tools measure is what a pack will hold.
pub fn read_any(path: &Path) -> Result<Vec<f64>> {
    let (x, rate) = decode_file(path)?;
    Ok(quantize16(&resample(&x, rate, RATE)))
}

/// Rounds to the 16-bit grid and clips to full scale.
pub fn quantize16(x: &[f64]) -> Vec<f64> {
    x.iter().map(|v| (v * 32768.0).round().clamp(-32768.0, 32767.0) / 32768.0).collect()
}

/// Half-width of the resampling kernel, in zero crossings of the lowpass.
const ZERO_CROSSINGS: f64 = 24.0;

/// Windowed-sinc resampler (Blackman-Harris), exact for rational ratios:
/// the kernel for each of the `to / gcd` output phases is precomputed.
/// Downsampling lowpasses just under the new Nyquist.
pub fn resample(x: &[f64], from: u32, to: u32) -> Vec<f64> {
    if from == to || x.is_empty() {
        return x.to_vec();
    }
    let g = gcd(from, to);
    let (up, down) = ((to / g) as usize, (from / g) as usize);
    // Cutoff relative to the input rate's Nyquist (1.0 = no filtering needed).
    let scale = (to as f64 / from as f64).min(1.0) * 0.97;
    let half = (ZERO_CROSSINGS / scale).ceil() as i64;
    let kernels: Vec<Vec<f64>> = (0..up)
        .map(|phase| {
            let frac = phase as f64 / up as f64; // output position past an input sample
            let taps: Vec<f64> = (-half + 1..=half)
                .map(|k| {
                    let t = k as f64 - frac;
                    scale * sinc(scale * t) * blackman_harris(t / half as f64)
                })
                .collect();
            let sum: f64 = taps.iter().sum();
            taps.iter().map(|v| v / sum).collect()
        })
        .collect();
    let out_len = (x.len() as u64 * up as u64 / down as u64) as usize;
    (0..out_len)
        .map(|n| {
            let pos = n * down;
            let center = (pos / up) as i64;
            let kernel = &kernels[pos % up];
            kernel
                .iter()
                .enumerate()
                .map(|(i, w)| {
                    let idx = center - half + 1 + i as i64;
                    if idx >= 0 && (idx as usize) < x.len() { w * x[idx as usize] } else { 0.0 }
                })
                .sum()
        })
        .collect()
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-12 {
        1.0
    } else {
        (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
    }
}

/// Blackman-Harris window over `u` in -1..=1 (zero outside).
fn blackman_harris(u: f64) -> f64 {
    if u.abs() >= 1.0 {
        return 0.0;
    }
    let p = std::f64::consts::PI * (u + 1.0);
    0.35875 - 0.48829 * p.cos() + 0.14128 * (2.0 * p).cos() - 0.01168 * (3.0 * p).cos()
}

/// Reads a WAV as mono (channels averaged) with its sample rate.
pub fn read_wav(path: &Path) -> Result<(Vec<f64>, u32)> {
    let mut reader =
        hound::WavReader::open(path).with_context(|| format!("opening {}", path.display()))?;
    let spec = reader.spec();
    let channels = spec.channels.max(1) as usize;
    let samples: Vec<f64> = match spec.sample_format {
        hound::SampleFormat::Float => {
            reader.samples::<f32>().map(|s| s.map(f64::from)).collect::<Result<_, _>>()?
        }
        hound::SampleFormat::Int => {
            let scale = 2f64.powi(spec.bits_per_sample as i32 - 1);
            reader.samples::<i32>().map(|s| s.map(|v| v as f64 / scale)).collect::<Result<_, _>>()?
        }
    };
    let mono = samples
        .chunks_exact(channels)
        .map(|f| f.iter().sum::<f64>() / channels as f64)
        .collect();
    Ok((mono, spec.sample_rate))
}

/// Writes mono 16-bit WAV at [`RATE`], creating parent folders. Samples are
/// clipped to full scale and truncated toward zero, as the Python tools did.
pub fn write_wav(path: &Path, x: &[f64]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec)?;
    for v in x {
        w.write_sample((v.clamp(-1.0, 1.0) * 32767.0) as i16)?;
    }
    w.finalize()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f64, rate: u32, secs: f64) -> Vec<f64> {
        (0..(rate as f64 * secs) as usize)
            .map(|i| 0.5 * (2.0 * std::f64::consts::PI * freq * i as f64 / rate as f64).sin())
            .collect()
    }

    #[test]
    fn a_sine_stays_a_sine_at_the_right_frequency() {
        for from in [48_000, 22_050, 96_000] {
            let y = resample(&sine(1000.0, from, 0.5), from, RATE);
            let want = sine(1000.0, RATE, 0.5);
            // Skip the edges, where the kernel hangs off the signal.
            let (a, b) = (2000, y.len().min(want.len()) - 2000);
            let err = y[a..b].iter().zip(&want[a..b]).map(|(p, q)| (p - q).abs()).fold(0.0, f64::max);
            assert!(err < 2e-3, "from {from}: max error {err}");
        }
    }

    #[test]
    fn resampling_keeps_length_ratio() {
        let y = resample(&vec![0.0; 48_000], 48_000, RATE);
        assert_eq!(y.len(), 44_100);
    }

    #[test]
    fn quantize_rounds_to_16_bit() {
        assert_eq!(quantize16(&[0.5, 2.0, -2.0]), vec![0.5, 32767.0 / 32768.0, -1.0]);
    }
}
