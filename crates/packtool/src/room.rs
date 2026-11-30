//! A little room around a sound: a diffuse tail made of decaying, darkened
//! noise. Noise has no notes in it, so the tail can't ring or turn glassy
//! the way a bank of resonant modes does; it only adds air and distance.

use rustfft::FftPlanner;
use rustfft::num_complex::Complex;

use crate::audio::RATE;

/// Time before the room answers (ms): keeps the hit itself dry and on time.
const PRE_DELAY_MS: f64 = 8.0;
/// The tail is darkened by a one-pole low-pass here (Hz).
const TAIL_HZ: f64 = 2500.0;

/// Impulse response: the dry sound (1.0 at 0) plus a tail that falls 60 dB
/// over `decay_ms`, carrying `wet_db` of the dry's energy.
pub fn impulse_response(decay_ms: f64, wet_db: f64, seed: u64) -> Vec<f64> {
    let pre = (RATE as f64 * PRE_DELAY_MS / 1000.0) as usize;
    let len = pre + (RATE as f64 * decay_ms / 1000.0) as usize;
    let mut ir = vec![0.0; len.max(1)];
    ir[0] = 1.0;
    let mut state = seed | 1;
    let mut lp = 0.0;
    let a = (-2.0 * std::f64::consts::PI * TAIL_HZ / RATE as f64).exp();
    for (i, v) in ir.iter_mut().enumerate().skip(pre) {
        // xorshift noise in -1..1
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let noise = (state >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0;
        lp = a * lp + (1.0 - a) * noise;
        let t = (i - pre) as f64 / RATE as f64;
        *v = lp * (-6.9 * t / (decay_ms / 1000.0)).exp();
    }
    let tail: f64 = ir[1..].iter().map(|v| v * v).sum();
    if tail > 0.0 {
        let scale = (10f64.powf(wet_db / 10.0) / tail).sqrt();
        ir[1..].iter_mut().for_each(|v| *v *= scale);
    }
    ir
}

/// `x` convolved with `h`, full length, through the FFT.
pub fn convolve(x: &[f64], h: &[f64]) -> Vec<f64> {
    let len = x.len() + h.len() - 1;
    let n = len.next_power_of_two();
    let mut planner = FftPlanner::<f64>::new();
    let (fwd, inv) = (planner.plan_fft_forward(n), planner.plan_fft_inverse(n));
    let spectrum = |s: &[f64]| {
        let mut buf: Vec<Complex<f64>> = s.iter().map(|&v| Complex::new(v, 0.0)).collect();
        buf.resize(n, Complex::new(0.0, 0.0));
        fwd.process(&mut buf);
        buf
    };
    let (a, b) = (spectrum(x), spectrum(h));
    let mut y: Vec<Complex<f64>> = a.iter().zip(&b).map(|(p, q)| p * q).collect();
    inv.process(&mut y);
    y.into_iter().take(len).map(|c| c.re / n as f64).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_convolution_matches_the_direct_sum() {
        let x = [1.0, -0.5, 0.25, 0.0, 2.0];
        let h = [0.5, 0.25, -1.0];
        let mut direct = vec![0.0; x.len() + h.len() - 1];
        for (i, a) in x.iter().enumerate() {
            for (j, b) in h.iter().enumerate() {
                direct[i + j] += a * b;
            }
        }
        for (a, b) in convolve(&x, &h).iter().zip(&direct) {
            assert!((a - b).abs() < 1e-12, "{a} vs {b}");
        }
    }

    #[test]
    fn the_hit_stays_dry_and_on_time_and_the_tail_carries_its_share() {
        let ir = impulse_response(300.0, -12.0, 7);
        assert_eq!(ir[0], 1.0);
        let pre = (RATE as f64 * PRE_DELAY_MS / 1000.0) as usize;
        assert!(ir[1..pre].iter().all(|v| *v == 0.0), "nothing before the pre-delay");
        let tail: f64 = ir[1..].iter().map(|v| v * v).sum();
        assert!((10.0 * tail.log10() + 12.0).abs() < 0.01, "tail at {} dB", 10.0 * tail.log10());
        // It decays: the last 50 ms are far below the first 50 ms of the tail.
        let w = (RATE as f64 * 0.05) as usize;
        let energy = |s: &[f64]| s.iter().map(|v| v * v).sum::<f64>();
        assert!(energy(&ir[ir.len() - w..]) < energy(&ir[pre..pre + w]) * 1e-3);
    }
}
