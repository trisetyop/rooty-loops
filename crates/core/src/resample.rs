//! Resampling windowed-sinc (jendela Blackman), dengan tabel kernel.
use std::f64::consts::PI;

/// Jumlah zero-crossing di tiap sisi kernel.
const HALF: usize = 32;
/// Titik tabel per zero-crossing.
const STEPS: usize = 512;

fn table() -> Vec<f32> {
    (0..=HALF * STEPS + 1)
        .map(|i| {
            let x = i as f64 / STEPS as f64;
            if i == 0 {
                return 1.0;
            }
            if x >= HALF as f64 {
                return 0.0;
            }
            let w = PI * x / HALF as f64;
            let window = 0.42 + 0.5 * w.cos() + 0.08 * (2.0 * w).cos();
            ((PI * x).sin() / (PI * x) * window) as f32
        })
        .collect()
}

pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    let step = from as f64 / to as f64;
    let len = (input.len() as f64 / step).round() as usize;
    // Saat menurunkan rate, cutoff ikut turun agar tidak aliasing.
    let cutoff = (to as f64 / from as f64).min(1.0) * 0.95;
    let radius = HALF as f64 / cutoff;
    let kernel = table();
    (0..len)
        .map(|i| {
            let center = i as f64 * step;
            let first = (center - radius).ceil().max(0.0) as usize;
            let last = ((center + radius).floor() as usize).min(input.len() - 1);
            let mut sum = 0.0f64;
            for (j, &s) in input.iter().enumerate().take(last + 1).skip(first) {
                let x = (j as f64 - center).abs() * cutoff * STEPS as f64;
                let k = x as usize;
                let frac = (x - k as f64) as f32;
                let h = kernel[k] + (kernel[k + 1] - kernel[k]) * frac;
                sum += (s * h) as f64;
            }
            (sum * cutoff) as f32
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f64, rate: u32, len: usize) -> Vec<f32> {
        (0..len)
            .map(|i| (2.0 * PI * freq * i as f64 / rate as f64).sin() as f32)
            .collect()
    }

    fn max_error(a: &[f32], b: &[f32]) -> f32 {
        // Tepi dilewati: kernel di sana terpotong.
        (200..a.len().min(b.len()) - 200)
            .map(|i| (a[i] - b[i]).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn sine_survives_up_and_down() {
        for (from, to) in [(44_100, 48_000), (48_000, 44_100), (48_000, 22_050)] {
            let out = resample(&sine(1000.0, from, from as usize / 10), from, to);
            assert_eq!(out.len(), to as usize / 10);
            let err = max_error(&out, &sine(1000.0, to, out.len()));
            assert!(err < 0.002, "{from}->{to}: {err}");
        }
    }

    #[test]
    fn downsampling_removes_frequencies_above_nyquist() {
        let out = resample(&sine(15_000.0, 48_000, 4800), 48_000, 22_050);
        let peak = out[200..out.len() - 200]
            .iter()
            .fold(0f32, |m, s| m.max(s.abs()));
        assert!(peak < 0.01, "{peak}");
    }
}
