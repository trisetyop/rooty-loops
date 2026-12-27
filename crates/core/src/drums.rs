//! Drum sintetis bawaan, agar rack langsung bisa dipakai tanpa file sampel.
use std::f32::consts::TAU;

use crate::Clip;

const RATE: u32 = 48_000;

fn make(seconds: f32, mut f: impl FnMut(f32) -> f32) -> Clip {
    let len = (RATE as f32 * seconds) as usize;
    let fade = RATE as usize / 200;
    let data = (0..len)
        .map(|i| {
            // Ujung dipudarkan supaya tidak "klik".
            let tail = ((len - i) as f32 / fade as f32).min(1.0);
            f(i as f32 / RATE as f32).clamp(-1.0, 1.0) * tail
        })
        .collect();
    Clip::new(RATE, vec![data])
}

/// Derau putih deterministik (xorshift).
fn noise() -> impl FnMut() -> f32 {
    let mut x = 0x2545_f491_u32;
    move || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        (x as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

pub fn kick() -> Clip {
    let mut phase = 0.0;
    make(0.4, |t| {
        phase += TAU * (48.0 + 110.0 * (-t * 30.0).exp()) / RATE as f32;
        phase.sin() * (-t * 9.0).exp() * 0.9
    })
}

pub fn snare() -> Clip {
    let mut n = noise();
    make(0.25, |t| {
        let body = (TAU * 185.0 * t).sin() * (-t * 22.0).exp();
        0.45 * body + 0.45 * n() * (-t * 18.0).exp()
    })
}

pub fn hat() -> Clip {
    let mut n = noise();
    let mut prev = 0.0;
    make(0.08, |t| {
        let x = n();
        let high = x - prev;
        prev = x;
        high * 0.25 * (-t * 60.0).exp()
    })
}

pub fn clap() -> Clip {
    let mut n = noise();
    let mut low = 0.0;
    make(0.3, |t| {
        let x = n();
        low += 0.2 * (x - low);
        // Tiga ledakan cepat lalu ekor.
        let env = if t < 0.03 {
            (-(t % 0.01) * 300.0).exp()
        } else {
            (-(t - 0.03) * 20.0).exp()
        };
        (x - low) * env * 0.5
    })
}
