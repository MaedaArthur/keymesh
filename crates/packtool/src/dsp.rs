//! Small signal-processing helpers shared by the tools: RMS envelopes,
//! quantiles, windows and power spectra.

use rustfft::FftPlanner;
use rustfft::num_complex::Complex;

/// RMS of each consecutive `win`-sample window (the tail that doesn't fill a
/// window is dropped). `eps` is added under the root so silence is not `-inf` dB.
pub fn envelope(x: &[f64], win: usize, eps: f64) -> Vec<f64> {
    let win = win.max(1);
    x.chunks_exact(win)
        .map(|c| (c.iter().map(|v| v * v).sum::<f64>() / win as f64 + eps).sqrt())
        .collect()
}

/// Linearly interpolated quantile (`q` in 0..=1), like numpy's default.
pub fn quantile(values: &[f64], q: f64) -> f64 {
    if values.is_empty() {
        return f64::NAN;
    }
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    let pos = q * (v.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = (lo + 1).min(v.len() - 1);
    v[lo] + (v[hi] - v[lo]) * (pos - lo as f64)
}

pub fn median(values: &[f64]) -> f64 {
    quantile(values, 0.5)
}

/// Index of the first maximum (numpy's `argmax`); 0 for an empty slice.
pub fn argmax(x: &[f64]) -> usize {
    let mut best = 0;
    for (i, v) in x.iter().enumerate() {
        if *v > x[best] {
            best = i;
        }
    }
    best
}

/// Symmetric Hann window, numpy's `hanning`.
pub fn hann(n: usize) -> Vec<f64> {
    if n < 2 {
        return vec![1.0; n];
    }
    (0..n)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (n - 1) as f64).cos())
        .collect()
}

/// `n` evenly spaced values from `a` to `b` inclusive (numpy's `linspace`).
pub fn linspace(a: f64, b: f64, n: usize) -> Vec<f64> {
    match n {
        0 => Vec::new(),
        1 => vec![a],
        _ => (0..n).map(|i| a + (b - a) / (n - 1) as f64 * i as f64).collect(),
    }
}

/// Frequencies of the bins of a real FFT of length `n`.
pub fn rfftfreq(n: usize, rate: f64) -> Vec<f64> {
    (0..=n / 2).map(|i| i as f64 * rate / n as f64).collect()
}

/// Power (`|X|²`) of the real FFT of `x` zero-padded or cut to `n` points.
pub fn power_spectrum(x: &[f64], n: usize) -> Vec<f64> {
    let mut buf: Vec<Complex<f64>> =
        (0..n).map(|i| Complex::new(x.get(i).copied().unwrap_or(0.0), 0.0)).collect();
    FftPlanner::new().plan_fft_forward(n).process(&mut buf);
    buf[..=n / 2].iter().map(|c| c.norm_sqr()).collect()
}

/// Power spectrum of `seg` under a Hann window, at its own length.
pub fn windowed_power(seg: &[f64]) -> Vec<f64> {
    let w = hann(seg.len());
    let shaped: Vec<f64> = seg.iter().zip(&w).map(|(a, b)| a * b).collect();
    power_spectrum(&shaped, seg.len())
}

/// Linear interpolation of `(xs, ys)` at `x`, clamped to the end values
/// outside the range (numpy's `interp`). `xs` must be increasing.
pub fn interp(x: f64, xs: &[f64], ys: &[f64]) -> f64 {
    if x <= xs[0] {
        return ys[0];
    }
    let last = xs.len() - 1;
    if x >= xs[last] {
        return ys[last];
    }
    let hi = xs.partition_point(|v| *v <= x);
    let lo = hi - 1;
    ys[lo] + (ys[hi] - ys[lo]) * (x - xs[lo]) / (xs[hi] - xs[lo])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantile_interpolates_like_numpy() {
        let v = [1.0, 2.0, 3.0, 4.0];
        assert_eq!(median(&v), 2.5);
        assert!((quantile(&v, 0.2) - 1.6).abs() < 1e-12);
    }

    #[test]
    fn interp_clamps_outside() {
        let xs = [1.0, 2.0, 4.0];
        let ys = [0.0, 10.0, 30.0];
        assert_eq!(interp(0.0, &xs, &ys), 0.0);
        assert_eq!(interp(3.0, &xs, &ys), 20.0);
        assert_eq!(interp(9.0, &xs, &ys), 30.0);
    }
}
