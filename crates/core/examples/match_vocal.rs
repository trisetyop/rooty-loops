mod common;

use std::f32::consts::TAU;
use std::path::Path;
use std::sync::Arc;

use daw_core::automation::{Automation, Point, Target};
use daw_core::mixer::{Fx, Strip, Track};
use daw_core::plugin::Slot;
use daw_core::project::{Block, Channel, Instrument, Lane, MAX_STEPS, Note, Pattern, Project};
use daw_core::synth::{Synth, Wave};
use daw_core::{Clip, decode, engine, file, mixer, resample, wav};

const RATE: u32 = 48_000;
const BPM: f32 = 74.56; // Terkunci presisi 5ms ke referensi (phase Beat 0 = +0.180s)
const BEAT_OFFSET_SECS: f32 = 0.180;

fn n(start: usize, len: usize, pitch: u8, velocity: u8) -> Note {
    Note {
        start,
        len,
        pitch,
        velocity,
    }
}

fn rng(seed: u32) -> impl FnMut() -> f32 {
    let mut x = seed;
    move || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        (x as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

fn make_clip(seconds: f32, mut f: impl FnMut(f32) -> f32) -> Clip {
    let len = (RATE as f32 * seconds) as usize;
    let fade = RATE as usize / 200;
    let data = (0..len)
        .map(|i| {
            let tail = ((len - i) as f32 / fade as f32).min(1.0);
            f(i as f32 / RATE as f32).clamp(-1.0, 1.0) * tail
        })
        .collect();
    Clip::new(RATE, vec![data])
}

fn lofi_kick() -> Clip {
    let mut phase = 0.0;
    let mut lp = 0.0;
    make_clip(0.42, |t| {
        phase += TAU * (46.0 + 98.0 * (-t * 28.0).exp()) / RATE as f32;
        let raw = phase.sin() * (-t * 8.5).exp() * 0.94;
        lp += 0.20 * (raw - lp);
        (lp * 1.18).tanh()
    })
}

fn lofi_snare() -> Clip {
    let mut noise = rng(0x9e37_79b9);
    let mut lp = 0.0;
    make_clip(0.28, |t| {
        let body = (TAU * 172.0 * t).sin() * (-t * 24.0).exp() * 0.55;
        let crack = noise() * (-t * 19.0).exp() * 0.42;
        let raw = body + crack;
        lp += 0.28 * (raw - lp);
        lp * 1.1
    })
}

fn lofi_hat() -> Clip {
    let mut noise = rng(0x85eb_ca6b);
    let mut prev = 0.0;
    let mut lp = 0.0;
    make_clip(0.09, |t| {
        let x = noise();
        let hp = x - prev;
        prev = x;
        lp += 0.35 * (hp - lp);
        lp * 0.30 * (-t * 52.0).exp()
    })
}

fn rain_vinyl_loop(seconds: f32) -> Clip {
    let len = (RATE as f32 * seconds) as usize;
    let fade = RATE as usize / 2;
    let mut left = Vec::with_capacity(len);
    let mut right = Vec::with_capacity(len);
    let mut r1 = rng(0x1234_5678);
    let mut r2 = rng(0x8765_4321);
    let (mut p1, mut p2, mut lp1, mut lp2) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for i in 0..len {
        let env =
            ((i as f32 / fade as f32).min(1.0)).min(((len - i) as f32 / fade as f32).min(1.0));
        let (w1, w2) = (r1(), r2());
        p1 = 0.96 * p1 + 0.04 * w1;
        p2 = 0.96 * p2 + 0.04 * w2;
        lp1 += 0.14 * (p1 - lp1);
        lp2 += 0.14 * (p2 - lp2);
        let pop_l = if w1 > 0.9994 { 0.20 } else { 0.0 };
        let pop_r = if w2 > 0.9994 { 0.20 } else { 0.0 };
        left.push(((lp1 * 0.44) + pop_l) * env);
        right.push(((lp2 * 0.44) + pop_r) * env);
    }
    Clip::new(RATE, vec![left, right])
}

fn chord_voiced(lane: &mut Lane, start: usize, len: usize, pitches: &[u8], base_vel: u8) {
    let last = pitches.len().saturating_sub(1);
    for (idx, &p) in pitches.iter().enumerate() {
        let v = if idx == last {
            base_vel.saturating_add(6)
        } else if idx == 0 {
            base_vel.saturating_add(2)
        } else {
            base_vel.saturating_sub(4)
        };
        lane.add_note(n(start, len, p, v.min(118)));
    }
}

fn chord_tine(lane: &mut Lane, start: usize, pitches: &[u8], vel: u8) {
    for &p in pitches.iter().skip(1) {
        let up = p.saturating_add(12);
        if up <= 96 {
            lane.add_note(n(start, 2, up, vel));
        }
    }
}

fn empty_pattern(name: &str, length: usize, nc: usize) -> Pattern {
    Pattern {
        name: name.into(),
        length,
        lanes: vec![Lane::default(); nc],
    }
}

/// Level 0 = Intro lembut, 1 = Verse santai, 2 = Chorus penuh, 3 = Solo Break kuat.
fn fill_drums(pat: &mut Pattern, level: u8) {
    for bar in 0..4 {
        let b = bar * 16;
        if level >= 1 {
            let kicks: &[usize] = match (level, bar % 2 == 0) {
                (3, true) => &[0, 6, 8, 10],
                (3, false) => &[0, 7, 10, 14],
                (2, true) => &[0, 6, 10],
                (2, false) => &[0, 7, 10, 14],
                (_, true) => &[0, 10],
                (_, false) => &[0, 7, 10],
            };
            for &k in kicks {
                let vel = if k == 0 {
                    102
                } else if k == 14 {
                    60
                } else {
                    84
                };
                pat.lanes[0].add_note(n(b + k, 1, 60, vel));
            }
            pat.lanes[1].add_note(n(b + 4, 1, 60, if level >= 2 { 86 } else { 74 }));
            pat.lanes[1].add_note(n(b + 12, 1, 60, if level >= 2 { 90 } else { 78 }));
            if bar == 3 || (level >= 2 && bar == 1) {
                pat.lanes[1].add_note(n(b + 15, 1, 60, 42));
            }
        }
        for s in (0..16).step_by(2) {
            let v = match (level, s % 4 == 0) {
                (3, true) => 78,
                (3, false) => 52,
                (2, true) => 70,
                (2, false) => 46,
                (1, true) => 58,
                (1, false) => 38,
                (_, true) => 30,
                (_, false) => 18,
            };
            pat.lanes[2].add_note(n(b + s, 1, 60, v));
        }
    }
}

fn add_rain(pat: &mut Pattern) {
    pat.lanes[8].add_note(n(0, 64, 60, 92));
}

fn put_chords(pat: &mut Pattern, list: &[(usize, usize, u8, &[u8])], with_bass: bool, vel: u8) {
    for &(start, len, bass, voicing) in list {
        chord_voiced(&mut pat.lanes[3], start, len, voicing, vel);
        chord_tine(&mut pat.lanes[4], start, voicing, vel.saturating_sub(32));
        chord_voiced(
            &mut pat.lanes[5],
            start,
            len,
            &voicing[..3],
            vel.saturating_sub(24),
        );
        if with_bass {
            pat.lanes[6].add_note(n(start, len, bass, 92));
            if len >= 12 {
                pat.lanes[6].add_note(n(start + 8, len - 8, bass, 76));
            }
        }
    }
}

fn to_48k_stereo(clip: &Clip, rate: u32) -> [Vec<f32>; 2] {
    let ch0 = if clip.sample_rate != rate {
        resample::resample(&clip.channels[0], clip.sample_rate, rate)
    } else {
        clip.channels[0].clone()
    };
    let ch1 = if clip.channels.len() > 1 {
        if clip.sample_rate != rate {
            resample::resample(&clip.channels[1], clip.sample_rate, rate)
        } else {
            clip.channels[1].clone()
        }
    } else {
        ch0.clone()
    };
    [ch0, ch1]
}

fn vst_slot(id: u64, name: &str) -> Slot {
    Slot {
        id,
        name: name.into(),
        path: format!(r"C:\Program Files\Common Files\VST3\{name}.vst3"),
        bypass: false,
        state: Arc::new(Vec::new()),
    }
}

fn report_stats(label: &str, clip: &Clip) {
    let mut peak = 0.0f32;
    let mut sum_sq = 0.0f64;
    let mut total = 0usize;
    for ch in &clip.channels {
        for &s in ch {
            peak = peak.max(s.abs());
            sum_sq += (s as f64) * (s as f64);
            total += 1;
        }
    }
    let rms = (sum_sq / total.max(1) as f64).sqrt() as f32;
    let db = |x: f32| if x > 1e-9 { 20.0 * x.log10() } else { -120.0 };
    println!(
        "[{label}] {:.2}s | Peak: {:.2} dBFS | RMS: {:.2} dBFS | Crest: {:.2} dB",
        clip.len() as f32 / clip.sample_rate as f32,
        db(peak),
        db(rms),
        db(peak) - db(rms)
    );
}

fn main() {
    // Diperiksa di awal agar tidak gagal setelah render panjang.
    let vocal_path = common::input(1, "vocals.wav");
    let step_secs = (60.0 / BPM) / 4.0;
    let bar4_secs = 64.0 * step_secs;

    let mut channels = vec![
        Channel::sampler("Kick", lofi_kick()),
        Channel::sampler("Snare", lofi_snare()),
        Channel::sampler("Hi-hat", lofi_hat()),
        Channel::new(
            "Keys (Rhodes)",
            Instrument::Synth(Synth {
                wave: Wave::Triangle,
                attack: 0.015,
                decay: 0.48,
                sustain: 0.46,
                release: 0.45,
                cutoff: 1320.0,
            }),
        ),
        Channel::new(
            "Keys Tine",
            Instrument::Synth(Synth {
                wave: Wave::Sine,
                attack: 0.004,
                decay: 0.16,
                sustain: 0.08,
                release: 0.22,
                cutoff: 3200.0,
            }),
        ),
        Channel::new(
            "Warm Pad",
            Instrument::Synth(Synth {
                wave: Wave::Sine,
                attack: 0.30,
                decay: 0.55,
                sustain: 0.72,
                release: 0.95,
                cutoff: 920.0,
            }),
        ),
        Channel::new(
            "Sub Bass",
            Instrument::Synth(Synth {
                wave: Wave::Triangle,
                attack: 0.012,
                decay: 0.24,
                sustain: 0.78,
                release: 0.22,
                cutoff: 440.0,
            }),
        ),
        Channel::new(
            "Solo Synth",
            Instrument::Synth(Synth {
                wave: Wave::Triangle,
                attack: 0.028,
                decay: 0.32,
                sustain: 0.46,
                release: 0.50,
                cutoff: 1780.0,
            }),
        ),
        Channel::sampler("Rain & Vinyl", rain_vinyl_loop(bar4_secs)),
    ];

    let mix: &[(f32, f32, usize)] = &[
        (0.84, 0.00, 1),  // Kick (tengah tegas)
        (0.56, 0.06, 1),  // Snare (sedikit kanan)
        (0.32, -0.26, 1), // Hi-hat (kiri ringan)
        (0.66, -0.24, 2), // Keys (kiri lebih lebar → tengah lega untuk vokal!)
        (0.28, 0.28, 2),  // Keys Tine (kanan lebih lebar → stereo sparkle!)
        (0.38, 0.18, 3),  // Pad (kanan lembut di belakang)
        (0.76, 0.00, 4),  // Bass (fondasi mono tengah)
        (0.52, 0.08, 5),  // Solo Synth (tengah-kanan)
        (0.13, 0.00, 6),  // Rain & Vinyl (latar halus)
    ];
    for (c, &(vol, pan, route)) in channels.iter_mut().zip(mix) {
        c.volume = vol;
        c.pan = pan;
        c.route = route;
    }

    let mut tracks = mixer::default_tracks();
    // 0: Master — perekat halus, tidak menggerus pemisahan EQ antar bus
    tracks[0].name = "Master".into();
    tracks[0].volume = 0.88;
    tracks[0].limiter = true;
    tracks[0].fx.eq_on = true;
    tracks[0].fx.low_db = 0.8;
    tracks[0].fx.mid_db = 0.0;
    tracks[0].fx.mid_hz = 1000.0;
    tracks[0].fx.high_db = -1.0;

    // 1: Drums — punch bawah, minggir dari zona vokal (1.8 kHz)
    tracks[1].name = "Drums".into();
    tracks[1].fx.eq_on = true;
    tracks[1].fx.low_db = 2.2;
    tracks[1].fx.mid_db = -4.0;
    tracks[1].fx.mid_hz = 1800.0;
    tracks[1].fx.high_db = -2.5;
    tracks[1].fx.comp_on = true;
    tracks[1].fx.threshold_db = -15.0;
    tracks[1].fx.ratio = 3.0;
    tracks[1].fx.reverb_on = true;
    tracks[1].fx.size = 0.36;
    tracks[1].fx.damp = 0.72;
    tracks[1].fx.reverb_mix = 0.10;

    // 2: Keys (Rhodes + Tine) — clean low-cut dari bass & dip di 2.2 kHz untuk vokal
    tracks[2].name = "Keys".into();
    tracks[2].fx.eq_on = true;
    tracks[2].fx.low_db = -6.5;
    tracks[2].fx.mid_db = -3.5;
    tracks[2].fx.mid_hz = 2200.0;
    tracks[2].fx.high_db = -3.0;
    tracks[2].fx.delay_on = true;
    tracks[2].fx.delay_steps = 3;
    tracks[2].fx.feedback = 0.28;
    tracks[2].fx.delay_mix = 0.14;
    tracks[2].fx.reverb_on = true;
    tracks[2].fx.size = 0.72;
    tracks[2].fx.damp = 0.58;
    tracks[2].fx.reverb_mix = 0.30;

    // 3: Pad — jauh di belakang, bersih dari bass & vokal
    tracks[3].name = "Pad".into();
    tracks[3].fx.eq_on = true;
    tracks[3].fx.low_db = -7.0;
    tracks[3].fx.mid_db = -4.5;
    tracks[3].fx.mid_hz = 1900.0;
    tracks[3].fx.high_db = -4.5;
    tracks[3].fx.reverb_on = true;
    tracks[3].fx.size = 0.88;
    tracks[3].fx.damp = 0.62;
    tracks[3].fx.reverb_mix = 0.48;

    // 4: Bass — fondasi murni di bawah 200 Hz, buang mud & high
    tracks[4].name = "Bass".into();
    tracks[4].fx.eq_on = true;
    tracks[4].fx.low_db = 2.5;
    tracks[4].fx.mid_db = -3.5;
    tracks[4].fx.mid_hz = 420.0;
    tracks[4].fx.high_db = -8.0;
    tracks[4].fx.comp_on = true;
    tracks[4].fx.threshold_db = -16.0;
    tracks[4].fx.ratio = 4.0;
    tracks[4].fx.makeup_db = 2.2;

    // 5: Solo Synth — jernih di 1.4 kHz saat mengisi jeda vokal
    tracks[5].name = "Solo".into();
    tracks[5].fx.eq_on = true;
    tracks[5].fx.low_db = -6.0;
    tracks[5].fx.mid_db = 1.8;
    tracks[5].fx.mid_hz = 1400.0;
    tracks[5].fx.high_db = -1.5;
    tracks[5].fx.delay_on = true;
    tracks[5].fx.delay_steps = 3;
    tracks[5].fx.feedback = 0.42;
    tracks[5].fx.delay_mix = 0.28;
    tracks[5].fx.reverb_on = true;
    tracks[5].fx.size = 0.80;
    tracks[5].fx.damp = 0.50;
    tracks[5].fx.reverb_mix = 0.38;

    // 6: Ambience (Rain & Vinyl) — tekstur halus tanpa ganggu vokal/keys
    tracks[6].name = "Ambience".into();
    tracks[6].fx.eq_on = true;
    tracks[6].fx.low_db = -6.0;
    tracks[6].fx.mid_db = -4.0;
    tracks[6].fx.mid_hz = 1600.0;
    tracks[6].fx.high_db = -5.0;

    let nc = channels.len();

    // Progressi orisinal terinspirasi penuh dari analisa referensi (G Major / E Minor + slash chords)
    // 1. Intro (0-13s): Gmaj7 -> Bm/D -> Em9 -> A7/C# -> G/B -> Am7 -> D7 -> Gmaj7
    let prog_intro: &[(usize, usize, u8, &[u8])] = &[
        (0, 8, 43, &[55, 59, 62, 66]),  // Gmaj7
        (8, 8, 38, &[54, 59, 62, 66]),  // Bm/D
        (16, 8, 40, &[55, 59, 62, 66]), // Em9
        (24, 8, 37, &[55, 57, 61, 64]), // A7/C#
        (32, 8, 35, &[55, 59, 62, 67]), // G/B
        (40, 8, 45, &[55, 59, 60, 64]), // Am9
        (48, 8, 38, &[54, 57, 60, 64]), // D7
        (56, 8, 43, &[55, 59, 62, 66]), // Gmaj7
    ];

    // 2. Verse (emulation struktur referensi): Em9 -> B7/D# -> G/B -> Am7 -> Cmaj9 -> Bm7 -> Em9 -> B7/D#
    let prog_verse: &[(usize, usize, u8, &[u8])] = &[
        (0, 10, 40, &[55, 59, 62, 66]),  // Em9
        (10, 6, 39, &[54, 57, 59, 63]),  // B7/D#
        (16, 10, 35, &[55, 59, 62, 67]), // G/B
        (26, 6, 45, &[55, 59, 60, 64]),  // Am9
        (32, 10, 36, &[55, 59, 62, 64]), // Cmaj9
        (42, 6, 35, &[54, 57, 59, 62]),  // Bm7
        (48, 8, 40, &[55, 59, 62, 66]),  // Em9
        (56, 8, 39, &[54, 57, 59, 63]),  // B7/D#
    ];

    // 3. Chorus (64-90s & 142-168s): Cmaj9 -> Gmaj7/B -> Bm7 -> Am7 -> G/D -> B7/D# -> Cmaj9 -> Am9
    let prog_chorus: &[(usize, usize, u8, &[u8])] = &[
        (0, 8, 36, &[55, 59, 62, 64]),  // Cmaj9
        (8, 8, 35, &[55, 59, 62, 66]),  // Gmaj7/B
        (16, 8, 35, &[54, 57, 59, 62]), // Bm7
        (24, 8, 45, &[55, 59, 60, 64]), // Am9
        (32, 8, 38, &[55, 59, 62, 67]), // G/D
        (40, 8, 39, &[54, 57, 59, 63]), // B7/D#
        (48, 8, 36, &[55, 59, 62, 64]), // Cmaj9
        (56, 8, 39, &[54, 57, 59, 63]), // B7/D#
    ];

    // 4. Solo Break (103-116s, energi tertinggi di referensi!): Cmaj9/B -> Bm7 -> E7/G# -> Am7 -> B7/D# -> Em9
    let prog_solo: &[(usize, usize, u8, &[u8])] = &[
        (0, 8, 35, &[55, 59, 60, 64]),   // Cmaj9/B
        (8, 8, 35, &[54, 57, 59, 62]),   // Bm7
        (16, 8, 44, &[56, 59, 62, 64]),  // E7/G#
        (24, 8, 45, &[55, 59, 60, 64]),  // Am9
        (32, 12, 39, &[54, 57, 59, 63]), // B7/D#
        (44, 4, 42, &[54, 57, 60, 64]),  // D9/F#
        (48, 8, 43, &[55, 59, 62, 66]),  // Gmaj9
        (56, 8, 40, &[55, 59, 62, 66]),  // Em9
    ];

    // 5. Ending (193-206s): Cmaj9 -> G/B -> Am9 -> Em9 panjang
    let prog_ending: &[(usize, usize, u8, &[u8])] = &[
        (0, 16, 36, &[55, 59, 62, 64]),  // Cmaj9
        (16, 16, 35, &[55, 59, 62, 67]), // G/B
        (32, 16, 45, &[55, 59, 60, 64]), // Am9
        (48, 16, 40, &[55, 59, 62, 66]), // Em9
    ];

    let mut p_intro1 = empty_pattern("01 Intro (Gmaj7-Bm/D)", MAX_STEPS, nc);
    fill_drums(&mut p_intro1, 0);
    put_chords(&mut p_intro1, prog_intro, true, 68);
    add_rain(&mut p_intro1);

    let mut p_intro2 = empty_pattern("02 Intro Build", MAX_STEPS, nc);
    fill_drums(&mut p_intro2, 1);
    put_chords(&mut p_intro2, prog_verse, true, 74);
    add_rain(&mut p_intro2);

    let mut p_verse = empty_pattern("03 Verse (Em9-B7/D#)", MAX_STEPS, nc);
    fill_drums(&mut p_verse, 1);
    put_chords(&mut p_verse, prog_verse, true, 78);
    add_rain(&mut p_verse);

    let mut p_chorus = empty_pattern("04 Chorus (Cmaj9-G/B)", MAX_STEPS, nc);
    fill_drums(&mut p_chorus, 2);
    put_chords(&mut p_chorus, prog_chorus, true, 84);
    add_rain(&mut p_chorus);

    let mut p_solo = empty_pattern("05 Solo Break (E7/G#)", MAX_STEPS, nc);
    fill_drums(&mut p_solo, 3);
    put_chords(&mut p_solo, prog_solo, true, 86);
    for &(s, l, p, v) in &[
        (0, 4, 71, 86),
        (4, 2, 74, 88),
        (6, 2, 76, 92),
        (8, 6, 78, 94),
        (14, 2, 76, 86),
        (16, 4, 74, 88),
        (20, 4, 71, 82),
        (24, 4, 72, 90),
        (28, 4, 76, 92),
        (32, 6, 75, 96), // D#6 di atas B7/D#!
        (38, 2, 78, 90),
        (40, 4, 79, 98),
        (44, 4, 78, 92),
        (48, 4, 74, 88),
        (52, 4, 71, 82),
        (56, 8, 76, 90), // resolve Em9
    ] {
        p_solo.lanes[7].add_note(n(s, l, p, v));
    }
    add_rain(&mut p_solo);

    let mut p_ending = empty_pattern("06 Ending (Em9)", MAX_STEPS, nc);
    put_chords(&mut p_ending, prog_ending, true, 66);
    p_ending.lanes[7].add_note(n(48, 16, 78, 58)); // F#6 lembut menggantung
    add_rain(&mut p_ending);

    // 16 blok x 4 bar = 64 bar (~206.17s @ 74.5 BPM — persis dengan referensi 204.77s!)
    let order: &[usize] = &[
        0, // Bar  0- 3 (  0.0 -  12.9s): Intro 1
        1, // Bar  4- 7 ( 12.9 -  25.8s): Intro Build
        2, // Bar  8-11 ( 25.8 -  38.7s): Verse 1A
        2, // Bar 12-15 ( 38.7 -  51.5s): Verse 1B
        2, // Bar 16-19 ( 51.5 -  64.4s): Pre-Chorus
        3, // Bar 20-23 ( 64.4 -  77.3s): Chorus 1A (lift!)
        3, // Bar 24-27 ( 77.3 -  90.2s): Chorus 1B
        2, // Bar 28-31 ( 90.2 - 103.1s): Post-Chorus
        4, // Bar 32-35 (103.1 - 116.0s): SOLO BREAK (pas di jeda vokal!)
        2, // Bar 36-39 (116.0 - 128.9s): Verse 2A
        2, // Bar 40-43 (128.9 - 141.7s): Verse 2B
        3, // Bar 44-47 (141.7 - 154.6s): Chorus 2A
        3, // Bar 48-51 (154.6 - 167.5s): Chorus 2B
        3, // Bar 52-55 (167.5 - 180.4s): Final Chorus
        2, // Bar 56-59 (180.4 - 193.3s): Outro Groove
        5, // Bar 60-63 (193.3 - 206.2s): Ending Fade
    ];
    let playlist: Vec<Block> = order
        .iter()
        .enumerate()
        .map(|(idx, &pattern)| Block {
            track: 0,
            bar: idx * 4,
            pattern,
        })
        .collect();

    let total_steps = order.len() * 64;
    let mut master_fade = Automation {
        target: Target::Volume(0),
        points: Vec::new(),
    };
    master_fade.set(Point {
        step: 0,
        value: 0.70,
    });
    master_fade.set(Point {
        step: total_steps - 64,
        value: 0.70,
    });
    master_fade.set(Point {
        step: total_steps - 16,
        value: 0.36,
    });
    master_fade.set(Point {
        step: total_steps,
        value: 0.0,
    });

    let mut project = Project {
        bpm: BPM,
        swing: 0.04,
        mixer: tracks,
        channels,
        patterns: vec![p_intro1, p_intro2, p_verse, p_chorus, p_solo, p_ending],
        playlist,
        automation: vec![master_fade],
        current: 4,
    };

    let inst_clip = engine::render_song(Arc::new(project.clone()), RATE);
    report_stats("Original Backing 74.5 BPM", &inst_clip);

    // Mix dengan vokal asli (mulai tepat di t = 0.00s)
    let raw_vocal = decode::load(&vocal_path).expect("gagal memuat vokal");
    let mut vocal = to_48k_stereo(&raw_vocal, RATE);
    let v_peak = vocal[0]
        .iter()
        .chain(&vocal[1])
        .fold(0.0f32, |m, &x| m.max(x.abs()));
    if v_peak > 1e-6 {
        let g = 10f32.powf(-5.5 / 20.0) / v_peak;
        for ch in &mut vocal {
            for s in ch {
                *s *= g;
            }
        }
    }

    let mut vocal_strip = Strip::new(RATE as f32);
    vocal_strip.update(
        &Track {
            name: "Vocals".into(),
            fx: Fx {
                eq_on: true,
                low_db: -8.5, // bebas rumble & tidak bertumpuk dengan bass/kick
                mid_db: 3.2,  // kantong artikulasi vokal yang jernih
                mid_hz: 2400.0,
                high_db: 2.2, // udara halus di atas 5 kHz
                comp_on: true,
                threshold_db: -18.0,
                ratio: 3.0,
                attack_ms: 14.0,
                release_ms: 100.0,
                makeup_db: 3.0,
                delay_on: true,
                delay_steps: 3,
                feedback: 0.18,
                delay_mix: 0.04,
                reverb_on: true,
                size: 0.46,
                damp: 0.62,
                reverb_mix: 0.09,
            },
            ..Track::default()
        },
        step_secs,
    );

    let mut master_strip = Strip::new(RATE as f32);
    master_strip.update(
        &Track {
            name: "Master".into(),
            limiter: true,
            fx: Fx {
                comp_on: true,
                threshold_db: -12.0,
                ratio: 2.0,
                attack_ms: 25.0,
                release_ms: 160.0,
                makeup_db: 1.5,
                ..Fx::default()
            },
            ..Track::default()
        },
        step_secs,
    );

    let offset_frames = (BEAT_OFFSET_SECS * RATE as f32).round() as usize;
    let out_len = (offset_frames + inst_clip.len()).max(vocal[0].len() + RATE as usize * 2);
    let mut env = 0.0f32;
    let att_c = (-1.0 / (0.020 * RATE as f32)).exp();
    let rel_c = (-1.0 / (0.280 * RATE as f32)).exp();
    let fade_start = out_len.saturating_sub(RATE as usize * 6);

    let mut out_l = Vec::with_capacity(out_len);
    let mut out_r = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let il = if i >= offset_frames && i - offset_frames < inst_clip.len() {
            inst_clip.channels[0][i - offset_frames]
        } else {
            0.0
        };
        let ir = if i >= offset_frames && i - offset_frames < inst_clip.len() {
            inst_clip.channels[1][i - offset_frames]
        } else {
            0.0
        };
        let vl = if i < vocal[0].len() { vocal[0][i] } else { 0.0 };
        let vr = if i < vocal[1].len() { vocal[1][i] } else { 0.0 };
        let vf = vocal_strip.process([vl, vr]);

        let v_abs = vf[0].abs().max(vf[1].abs());
        env = if v_abs > env {
            att_c * env + (1.0 - att_c) * v_abs
        } else {
            rel_c * env + (1.0 - rel_c) * v_abs
        };
        let duck = (1.0 - (env * 0.20).min(0.08)).max(0.92);

        let mut m = master_strip.process([
            il * 1.18 * duck + vf[0] * 1.26,
            ir * 1.18 * duck + vf[1] * 1.26,
        ]);
        if i >= fade_start {
            let t = ((out_len - i) as f32 / (RATE as f32 * 6.0)).clamp(0.0, 1.0);
            m[0] *= t;
            m[1] *= t;
        }
        out_l.push(m[0]);
        out_r.push(m[1]);
    }

    let mixed = Clip::new(RATE, vec![out_l, out_r]);
    let wav_path = Path::new("lofi_vocal_refsync_74_5bpm.wav");
    wav::save(wav_path, &mixed).expect("gagal menyimpan wav");
    report_stats("Final Ref-Synced Mix", &mixed);

    // Simpan proyek VST3 .rdaw dengan vokal diselaraskan ke Beat 0 (pangkas 180ms lead-in agar sync di grid DAW)
    let v_trim = offset_frames.min(vocal[0].len().saturating_sub(1));
    let vocal_clip = Clip::new(
        RATE,
        vec![vocal[0][v_trim..].to_vec(), vocal[1][v_trim..].to_vec()],
    );
    let mut vc = Channel::sampler("Vocals (Original)", vocal_clip);
    vc.volume = 1.0;
    vc.route = 7;
    let v_idx = project.channels.len();
    project.channels.push(vc);
    for pat in &mut project.patterns {
        pat.lanes.push(Lane::default());
    }
    project.patterns[0].lanes[v_idx].add_note(n(0, 64, 60, 108));

    project.mixer[7].name = "Vocals".into();
    project.mixer[7].volume = 1.18;
    project.mixer[7].fx = Fx {
        eq_on: true,
        low_db: -8.5,
        mid_db: 3.2,
        mid_hz: 2400.0,
        high_db: 2.2,
        delay_on: true,
        delay_steps: 3,
        feedback: 0.18,
        delay_mix: 0.04,
        reverb_on: true,
        size: 0.46,
        damp: 0.62,
        reverb_mix: 0.09,
        ..Fx::default()
    };
    let mut id = 1u64;
    project.mixer[0].plugins = vec![
        vst_slot(id, "CHOWTapeModel"),
        vst_slot(id + 1, "WetCompressor"),
    ];
    id += 2;
    project.mixer[1].plugins = vec![
        vst_slot(id, "WetCompressor"),
        vst_slot(id + 1, "DragonflyRoomReverb"),
    ];
    id += 2;
    project.mixer[2].plugins = vec![
        vst_slot(id, "CHOWTapeModel"),
        vst_slot(id + 1, "DragonflyHallReverb"),
    ];
    id += 2;
    project.mixer[3].plugins = vec![vst_slot(id, "DragonflyHallReverb")];
    id += 1;
    project.mixer[4].plugins = vec![vst_slot(id, "WetCompressor")];
    id += 1;
    project.mixer[5].plugins = vec![
        vst_slot(id, "CHOWTapeModel"),
        vst_slot(id + 1, "DragonflyPlateReverb"),
    ];
    id += 2;
    project.mixer[7].plugins = vec![
        vst_slot(id, "WetCompressor"),
        vst_slot(id + 1, "CHOWTapeModel"),
        vst_slot(id + 2, "DragonflyPlateReverb"),
    ];

    let rdaw_path = Path::new("lofi_vocal_refsync_74_5bpm_vst.rdaw");
    file::save(rdaw_path, &project).expect("gagal menyimpan rdaw");
    println!(
        "Berhasil menyimpan {} dan {}",
        wav_path.display(),
        rdaw_path.display()
    );
}
