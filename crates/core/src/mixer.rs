//! Mixer: pengaturan track dan DSP efek. Urutan: EQ -> compressor -> delay ->
//! reverb. Semua buffer dialokasikan di awal, tidak di thread audio.
use std::f32::consts::TAU;

use serde::{Deserialize, Serialize};

use crate::plugin::Slot;

/// Jumlah insert; track 0 adalah master.
pub const INSERTS: usize = 8;
pub const TRACK_COUNT: usize = INSERTS + 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fx {
    pub eq_on: bool,
    pub low_db: f32,
    pub mid_db: f32,
    pub mid_hz: f32,
    pub high_db: f32,
    pub comp_on: bool,
    pub threshold_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub makeup_db: f32,
    pub delay_on: bool,
    /// Waktu delay dalam step 1/16, mengikuti tempo.
    pub delay_steps: u32,
    pub feedback: f32,
    pub delay_mix: f32,
    pub reverb_on: bool,
    pub size: f32,
    pub damp: f32,
    pub reverb_mix: f32,
}

impl Default for Fx {
    fn default() -> Self {
        Self {
            eq_on: false,
            low_db: 0.0,
            mid_db: 0.0,
            mid_hz: 1000.0,
            high_db: 0.0,
            comp_on: false,
            threshold_db: -18.0,
            ratio: 4.0,
            attack_ms: 10.0,
            release_ms: 120.0,
            makeup_db: 0.0,
            delay_on: false,
            delay_steps: 3,
            feedback: 0.4,
            delay_mix: 0.3,
            reverb_on: false,
            size: 0.6,
            damp: 0.4,
            reverb_mix: 0.25,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Track {
    pub name: String,
    pub volume: f32,
    pub pan: f32,
    pub mute: bool,
    /// Hanya dipakai master.
    pub limiter: bool,
    pub fx: Fx,
    /// Efek plugin, dijalankan sebelum efek bawaan.
    pub plugins: Vec<Slot>,
}

impl Default for Track {
    fn default() -> Self {
        Self {
            name: String::new(),
            volume: 1.0,
            pan: 0.0,
            mute: false,
            limiter: false,
            fx: Fx::default(),
            plugins: Vec::new(),
        }
    }
}

impl Track {
    /// Batasi nilai (misalnya dari file) ke rentang yang aman.
    pub fn sanitize(&mut self) {
        self.volume = self.volume.clamp(0.0, 1.25);
        self.pan = self.pan.clamp(-1.0, 1.0);
        let f = &mut self.fx;
        for db in [&mut f.low_db, &mut f.mid_db, &mut f.high_db] {
            *db = db.clamp(-18.0, 18.0);
        }
        f.mid_hz = f.mid_hz.clamp(100.0, 8000.0);
        f.threshold_db = f.threshold_db.clamp(-60.0, 0.0);
        f.ratio = f.ratio.clamp(1.0, 20.0);
        f.attack_ms = f.attack_ms.clamp(0.1, 200.0);
        f.release_ms = f.release_ms.clamp(5.0, 1000.0);
        f.makeup_db = f.makeup_db.clamp(0.0, 24.0);
        f.delay_steps = f.delay_steps.clamp(1, 16);
        f.feedback = f.feedback.clamp(0.0, 0.9);
        f.delay_mix = f.delay_mix.clamp(0.0, 1.0);
        f.size = f.size.clamp(0.0, 1.0);
        f.damp = f.damp.clamp(0.0, 1.0);
        f.reverb_mix = f.reverb_mix.clamp(0.0, 1.0);
    }
}

/// Master (dengan limiter) diikuti insert kosong.
pub fn default_tracks() -> Vec<Track> {
    (0..TRACK_COUNT)
        .map(|i| Track {
            name: if i == 0 {
                "Master".into()
            } else {
                format!("Insert {i}")
            },
            limiter: i == 0,
            ..Track::default()
        })
        .collect()
}

fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// Cegah angka denormal yang membebani CPU saat ekor efek meluruh.
fn flush(x: f32) -> f32 {
    if x.abs() < 1e-15 { 0.0 } else { x }
}

#[derive(Clone, Copy, Default)]
struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    z: [[f32; 2]; 2],
}

enum Shape {
    LowShelf,
    Peak,
    HighShelf,
}

impl Biquad {
    /// Rumus RBJ Audio EQ Cookbook.
    fn set(&mut self, shape: Shape, hz: f32, db: f32, rate: f32) {
        let a = 10f32.powf(db / 40.0);
        let w = TAU * hz.min(rate * 0.45) / rate;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * 0.8);
        let shelf = 2.0 * a.sqrt() * alpha;
        let (p, m) = (a + 1.0, a - 1.0);
        let (b0, b1, b2, a0, a1, a2) = match shape {
            Shape::Peak => (
                1.0 + alpha * a,
                -2.0 * cos,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cos,
                1.0 - alpha / a,
            ),
            Shape::LowShelf => (
                a * (p - m * cos + shelf),
                2.0 * a * (m - p * cos),
                a * (p - m * cos - shelf),
                p + m * cos + shelf,
                -2.0 * (m + p * cos),
                p + m * cos - shelf,
            ),
            Shape::HighShelf => (
                a * (p + m * cos + shelf),
                -2.0 * a * (m + p * cos),
                a * (p + m * cos - shelf),
                p - m * cos + shelf,
                2.0 * (m - p * cos),
                p - m * cos - shelf,
            ),
        };
        self.b = [b0 / a0, b1 / a0, b2 / a0];
        self.a = [a1 / a0, a2 / a0];
    }

    fn run(&mut self, ch: usize, x: f32) -> f32 {
        let y = self.b[0] * x + self.z[ch][0];
        self.z[ch][0] = flush(self.b[1] * x - self.a[0] * y + self.z[ch][1]);
        self.z[ch][1] = flush(self.b[2] * x - self.a[1] * y);
        y
    }
}

/// Buffer melingkar dengan umpan balik; dipakai delay, comb, dan all-pass.
struct Line {
    buf: Vec<f32>,
    len: usize,
    pos: usize,
    low: f32,
}

impl Line {
    fn new(len: usize) -> Self {
        Self {
            buf: vec![0.0; len.max(1)],
            len: len.max(1),
            pos: 0,
            low: 0.0,
        }
    }

    fn read(&self) -> f32 {
        self.buf[self.pos]
    }

    fn write(&mut self, x: f32) {
        self.buf[self.pos] = flush(x);
        self.pos = (self.pos + 1) % self.len;
    }

    fn clear(&mut self) {
        self.buf.fill(0.0);
        self.low = 0.0;
    }
}

/// Reverb gaya Freeverb: 8 comb paralel lalu 4 all-pass berurutan per channel.
struct Reverb {
    combs: [Vec<Line>; 2],
    passes: [Vec<Line>; 2],
}

impl Reverb {
    fn new(rate: f32) -> Self {
        // Panjang asli Freeverb pada 44.1 kHz; channel kanan digeser 23 sampel.
        let make = |lengths: &[usize], offset: usize| {
            lengths
                .iter()
                .map(|&n| Line::new(((n + offset) as f32 * rate / 44_100.0) as usize))
                .collect()
        };
        let combs = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
        let passes = [556, 441, 341, 225];
        Self {
            combs: [make(&combs, 0), make(&combs, 23)],
            passes: [make(&passes, 0), make(&passes, 23)],
        }
    }

    fn run(&mut self, input: [f32; 2], size: f32, damp: f32) -> [f32; 2] {
        let feed = (input[0] + input[1]) * 0.015;
        let feedback = 0.7 + 0.28 * size;
        let damp = damp * 0.4;
        std::array::from_fn(|ch| {
            let mut out = 0.0;
            for c in &mut self.combs[ch] {
                let y = c.read();
                c.low = flush(y * (1.0 - damp) + c.low * damp);
                c.write(feed + c.low * feedback);
                out += y;
            }
            for p in &mut self.passes[ch] {
                let y = p.read();
                p.write(out + y * 0.5);
                out = y - out;
            }
            out
        })
    }

    fn clear(&mut self) {
        let lines = self.combs.iter_mut().chain(&mut self.passes);
        lines.flatten().for_each(Line::clear);
    }
}

/// Keadaan DSP satu track.
pub struct Strip {
    pub params: Track,
    rate: f32,
    eq: [Biquad; 3],
    envelope: f32,
    attack: f32,
    release: f32,
    delay: [Line; 2],
    reverb: Reverb,
    limit_gain: f32,
}

/// Delay terpanjang: 16 step pada 40 BPM.
const MAX_DELAY_SECONDS: f32 = 6.0;
const CEILING: f32 = 0.98;

impl Strip {
    pub fn new(rate: f32) -> Self {
        let line = || Line::new((rate * MAX_DELAY_SECONDS) as usize + 1);
        Self {
            params: Track::default(),
            rate,
            eq: Default::default(),
            envelope: 0.0,
            attack: 0.0,
            release: 0.0,
            delay: [line(), line()],
            reverb: Reverb::new(rate),
            limit_gain: 1.0,
        }
    }

    /// Terapkan pengaturan baru. `step_seconds` = durasi satu step 1/16.
    pub fn update(&mut self, track: &Track, step_seconds: f32) {
        let f = &track.fx;
        // Efek yang dimatikan dibersihkan agar ekor lama tidak muncul lagi.
        if self.params.fx.delay_on && !f.delay_on {
            self.delay.iter_mut().for_each(Line::clear);
        }
        if self.params.fx.reverb_on && !f.reverb_on {
            self.reverb.clear();
        }
        let rate = self.rate;
        self.eq[0].set(Shape::LowShelf, 200.0, f.low_db, rate);
        self.eq[1].set(Shape::Peak, f.mid_hz, f.mid_db, rate);
        self.eq[2].set(Shape::HighShelf, 5000.0, f.high_db, rate);
        self.attack = (-1.0 / (f.attack_ms * 0.001 * rate)).exp();
        self.release = (-1.0 / (f.release_ms * 0.001 * rate)).exp();
        let len = (f.delay_steps as f32 * step_seconds * rate).round() as usize;
        for line in &mut self.delay {
            line.len = len.clamp(1, line.buf.len());
            line.pos %= line.len;
        }
        self.params.clone_from(track);
    }

    /// Buang semua ekor suara (tombol Stop).
    pub fn reset(&mut self) {
        self.eq.iter_mut().for_each(|b| b.z = Default::default());
        self.envelope = 0.0;
        self.limit_gain = 1.0;
        self.delay.iter_mut().for_each(Line::clear);
        self.reverb.clear();
    }

    /// Lama hening yang menandakan ekor delay/reverb sudah habis (frame).
    /// `None` bila track ini tidak punya ekor.
    pub fn tail_window(&self) -> Option<usize> {
        let f = &self.params.fx;
        let delay = if f.delay_on { self.delay[0].len } else { 0 };
        (f.delay_on || f.reverb_on).then(|| delay + self.rate as usize / 10)
    }

    pub fn process(&mut self, mut x: [f32; 2]) -> [f32; 2] {
        let f = &self.params.fx;
        if f.eq_on {
            for (ch, s) in x.iter_mut().enumerate() {
                for band in &mut self.eq {
                    *s = band.run(ch, *s);
                }
            }
        }
        if f.comp_on {
            let peak = x[0].abs().max(x[1].abs());
            let k = if peak > self.envelope {
                self.attack
            } else {
                self.release
            };
            self.envelope = flush(peak + k * (self.envelope - peak));
            let over = 20.0 * self.envelope.max(1e-6).log10() - f.threshold_db;
            let reduction = over.max(0.0) * (1.0 - 1.0 / f.ratio);
            let gain = db_to_gain(f.makeup_db - reduction);
            x = x.map(|s| s * gain);
        }
        if f.delay_on {
            for (s, line) in x.iter_mut().zip(&mut self.delay) {
                let echo = line.read();
                line.write(*s + echo * f.feedback);
                *s += echo * f.delay_mix;
            }
        }
        if f.reverb_on {
            let wet = self.reverb.run(x, f.size, f.damp);
            for (s, w) in x.iter_mut().zip(wet) {
                *s += w * f.reverb_mix * 3.0;
            }
        }
        if self.params.mute {
            return [0.0; 2];
        }
        let p = &self.params;
        x[0] *= p.volume * (1.0 - p.pan).min(1.0);
        x[1] *= p.volume * (1.0 + p.pan).min(1.0);
        if p.limiter {
            // Turun seketika, pulih pelan: puncak tidak pernah melewati batas.
            let peak = x[0].abs().max(x[1].abs());
            let target = (CEILING / peak.max(CEILING)).min(1.0);
            let recover = self.limit_gain + (1.0 - self.limit_gain) * 2.0 / self.rate * 10.0;
            self.limit_gain = target.min(recover);
            x = x.map(|s| s * self.limit_gain);
        }
        x
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    fn strip(edit: impl FnOnce(&mut Track)) -> Strip {
        let mut t = Track::default();
        edit(&mut t);
        let mut s = Strip::new(RATE);
        s.update(&t, 0.125);
        s
    }

    /// Puncak sinus setelah keadaan tunak.
    fn peak_of_sine(s: &mut Strip, hz: f32, amp: f32) -> f32 {
        (0..48_000)
            .map(|i| {
                let x = (TAU * hz * i as f32 / RATE).sin() * amp;
                s.process([x, x])[0].abs()
            })
            .skip(24_000)
            .fold(0.0, f32::max)
    }

    #[test]
    fn eq_boosts_only_its_band() {
        let mut s = strip(|t| {
            t.fx.eq_on = true;
            t.fx.low_db = 12.0;
        });
        let low = peak_of_sine(&mut s, 40.0, 0.1);
        let high = peak_of_sine(&mut s, 7001.0, 0.1);
        assert!((low - 0.398).abs() < 0.02, "{low}");
        assert!((high - 0.1).abs() < 0.005, "{high}");
    }

    #[test]
    fn compressor_reduces_by_ratio() {
        let mut s = strip(|t| {
            t.fx.comp_on = true;
            t.fx.threshold_db = -20.0;
            t.fx.ratio = 4.0;
            t.fx.attack_ms = 1.0;
            t.fx.release_ms = 500.0;
        });
        // Masukan 0 dB, 20 dB di atas ambang, ratio 4 -> keluar sekitar -15 dB.
        let out = peak_of_sine(&mut s, 1000.0, 1.0);
        assert!((out - 0.178).abs() < 0.015, "{out}");
    }

    #[test]
    fn delay_echoes_on_the_beat() {
        let mut s = strip(|t| {
            t.fx.delay_on = true;
            t.fx.delay_steps = 2;
            t.fx.feedback = 0.5;
            t.fx.delay_mix = 1.0;
        });
        let out: Vec<f32> = (0..30_000)
            .map(|i| s.process([if i == 0 { 1.0 } else { 0.0 }; 2])[0])
            .collect();
        assert_eq!((out[0], out[12_000], out[24_000]), (1.0, 1.0, 0.5));
    }

    #[test]
    fn reverb_rings_then_dies_away() {
        let mut s = strip(|t| t.fx.reverb_on = true);
        let out: Vec<f32> = (0..48_000 * 8)
            .map(|i| s.process([if i == 0 { 1.0 } else { 0.0 }; 2])[0])
            .collect();
        let peak = |a: &[f32]| a.iter().fold(0f32, |m, x| m.max(x.abs()));
        assert!(peak(&out[2000..24_000]) > 0.001);
        assert!(peak(&out[48_000 * 7..]) < 1e-4);
    }

    #[test]
    fn limiter_never_exceeds_ceiling() {
        let mut s = strip(|t| t.limiter = true);
        for i in 0..10_000 {
            let x = (i as f32 * 0.01).sin() * 4.0;
            let [l, r] = s.process([x, -x]);
            assert!(l.abs() <= CEILING + 1e-6 && r.abs() <= CEILING + 1e-6);
        }
    }
}
