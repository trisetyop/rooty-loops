//! Synth subtractive sederhana: osilator -> low-pass -> amplop ADSR.
use std::f32::consts::TAU;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Wave {
    Sine,
    Triangle,
    Saw,
    Square,
}

impl Wave {
    pub const ALL: [Wave; 4] = [Wave::Sine, Wave::Triangle, Wave::Saw, Wave::Square];

    pub fn label(self) -> &'static str {
        match self {
            Wave::Sine => "Sine",
            Wave::Triangle => "Triangle",
            Wave::Saw => "Saw",
            Wave::Square => "Square",
        }
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct Synth {
    pub wave: Wave,
    /// Detik.
    pub attack: f32,
    pub decay: f32,
    /// 0..=1
    pub sustain: f32,
    pub release: f32,
    /// Hz
    pub cutoff: f32,
}

impl Synth {
    pub fn bass() -> Self {
        Self {
            wave: Wave::Saw,
            attack: 0.003,
            decay: 0.15,
            sustain: 0.6,
            release: 0.08,
            cutoff: 700.0,
        }
    }

    pub fn lead() -> Self {
        Self {
            wave: Wave::Square,
            attack: 0.01,
            decay: 0.2,
            sustain: 0.5,
            release: 0.25,
            cutoff: 3500.0,
        }
    }
}

/// Frekuensi not MIDI (69 = 440 Hz).
pub fn frequency(pitch: f32) -> f32 {
    440.0 * 2f32.powf((pitch - 69.0) / 12.0)
}

pub struct SynthVoice {
    params: Synth,
    rate: f32,
    phase: f32,
    inc: f32,
    /// Sisa frame sebelum not dilepas.
    gate: usize,
    age: f32,
    level: f32,
    released_from: Option<f32>,
    low: [f32; 2],
    coeff: f32,
}

impl SynthVoice {
    pub fn new(params: Synth, pitch: f32, gate: usize, rate: f32) -> Self {
        let mut voice = Self {
            params,
            rate,
            phase: 0.0,
            inc: (frequency(pitch) / rate).min(0.45),
            gate,
            age: 0.0,
            level: 0.0,
            released_from: None,
            low: [0.0; 2],
            coeff: 0.0,
        };
        voice.set_cutoff(params.cutoff);
        voice
    }

    pub fn set_cutoff(&mut self, hz: f32) {
        self.coeff = 1.0 - (-TAU * hz.min(self.rate * 0.45) / self.rate).exp();
    }

    /// Lepas not sekarang (tuts diangkat).
    pub fn release(&mut self) {
        self.gate = 0;
    }

    /// Sampel berikutnya, `None` bila not sudah habis.
    pub fn next_sample(&mut self) -> Option<f32> {
        let p = self.params;
        let dt = 1.0 / self.rate;
        if self.gate > 0 {
            self.gate -= 1;
            self.age += dt;
            self.level = if self.age < p.attack {
                self.age / p.attack
            } else {
                let t = ((self.age - p.attack) / p.decay.max(dt)).min(1.0);
                1.0 + (p.sustain - 1.0) * t
            };
        } else {
            let from = *self.released_from.get_or_insert(self.level);
            self.level -= from * dt / p.release.max(0.002);
            if self.level <= 0.0 {
                return None;
            }
        }

        let t = self.phase;
        let raw = match p.wave {
            Wave::Sine => (TAU * t).sin(),
            Wave::Triangle => 1.0 - 4.0 * (t - 0.5).abs(),
            // PolyBLEP mengurangi aliasing pada tepi tajam.
            Wave::Saw => 2.0 * t - 1.0 - blep(t, self.inc),
            Wave::Square => {
                let s = if t < 0.5 { 1.0 } else { -1.0 };
                s + blep(t, self.inc) - blep((t + 0.5).fract(), self.inc)
            }
        };
        self.phase = (self.phase + self.inc).fract();
        self.low[0] += self.coeff * (raw - self.low[0]);
        self.low[1] += self.coeff * (self.low[0] - self.low[1]);
        Some(self.low[1] * self.level * 0.4)
    }
}

fn blep(t: f32, dt: f32) -> f32 {
    if t < dt {
        let x = t / dt;
        2.0 * x - x * x - 1.0
    } else if t > 1.0 - dt {
        let x = (t - 1.0) / dt;
        x * x + 2.0 * x + 1.0
    } else {
        0.0
    }
}
