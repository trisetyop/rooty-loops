use std::f32::consts::TAU;
use std::path::Path;
use std::sync::Arc;

use daw_core::automation::{Automation, Point, Target};
use daw_core::plugin::Slot;
use daw_core::project::{Block, Channel, Instrument, Lane, MAX_STEPS, Note, Pattern, Project};
use daw_core::synth::{Synth, Wave};
use daw_core::{Clip, engine, file, mixer, wav};

const RATE: u32 = 48_000;

fn n(start: usize, len: usize, pitch: u8, velocity: u8) -> Note {
    Note {
        start,
        len,
        pitch,
        velocity,
    }
}

/// Derau putih deterministik (xorshift).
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

/// Kick lofi hangat & empuk (pillow kick).
fn lofi_kick() -> Clip {
    let mut phase = 0.0;
    let mut lp = 0.0;
    make_clip(0.42, |t| {
        phase += TAU * (46.0 + 95.0 * (-t * 28.0).exp()) / RATE as f32;
        let raw = phase.sin() * (-t * 8.5).exp() * 0.92;
        lp += 0.18 * (raw - lp);
        (lp * 1.15).tanh()
    })
}

/// Snare / rim lofi dusty dengan sedikit noise hangat.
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

/// Hi-hat brushed lofi lembut.
fn lofi_hat() -> Clip {
    let mut noise = rng(0x85eb_ca6b);
    let mut prev = 0.0;
    let mut lp = 0.0;
    make_clip(0.09, |t| {
        let x = noise();
        let hp = x - prev;
        prev = x;
        lp += 0.35 * (hp - lp);
        lp * 0.32 * (-t * 52.0).exp()
    })
}

/// Loop suasana hujan malam + vinyl crackle halus (stereo, 4 bar @ 76 BPM ≈ 12.63s).
fn rain_vinyl_loop(seconds: f32) -> Clip {
    let len = (RATE as f32 * seconds) as usize;
    let fade = RATE as usize / 2; // 0.5s cross-fade edge lembut
    let mut left = Vec::with_capacity(len);
    let mut right = Vec::with_capacity(len);
    let mut r1 = rng(0x1234_5678);
    let mut r2 = rng(0x8765_4321);
    let mut p1 = 0.0f32;
    let mut p2 = 0.0f32;
    let mut lp1 = 0.0f32;
    let mut lp2 = 0.0f32;

    for i in 0..len {
        let env =
            ((i as f32 / fade as f32).min(1.0)).min(((len - i) as f32 / fade as f32).min(1.0));
        // Pink-ish rain noise (sangat lembut)
        let w1 = r1();
        let w2 = r2();
        p1 = 0.96 * p1 + 0.04 * w1;
        p2 = 0.96 * p2 + 0.04 * w2;
        lp1 += 0.14 * (p1 - lp1);
        lp2 += 0.14 * (p2 - lp2);
        // Tiny vinyl dust pops
        let pop_l = if w1 > 0.9993 { 0.24 } else { 0.0 };
        let pop_r = if w2 > 0.9993 { 0.24 } else { 0.0 };
        left.push(((lp1 * 0.55) + pop_l) * env);
        right.push(((lp2 * 0.55) + pop_r) * env);
    }
    Clip::new(RATE, vec![left, right])
}

/// Tambah chord dengan velocity manusiawi (nada atas & bawah sedikit lebih menonjol).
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
        lane.add_note(n(start, len, p, v.min(120)));
    }
}

/// Tambah layer tine Rhodes lembut (1 oktaf di atas, pendek & berkilau).
fn chord_tine(lane: &mut Lane, start: usize, pitches: &[u8], vel: u8) {
    for &p in pitches.iter().skip(1) {
        let up = p.saturating_add(12);
        if up <= 96 {
            lane.add_note(n(start, 2, up, vel));
        }
    }
}

fn empty_pattern(name: &str, length: usize, num_channels: usize) -> Pattern {
    Pattern {
        name: name.into(),
        length,
        lanes: vec![Lane::default(); num_channels],
    }
}

/// Pattern drum lofi santai (64 step = 4 bar).
fn fill_lofi_drums(pat: &mut Pattern, level: u8) {
    // 0: Kick, 1: Snare, 2: Hi-hat
    for bar in 0..4 {
        let b = bar * 16;
        if level >= 1 {
            let kicks: &[usize] = match (level, bar % 2 == 0) {
                (2, true) => &[0, 6, 10],
                (2, false) => &[0, 7, 10, 14],
                (_, true) => &[0, 10],
                (_, false) => &[0, 7, 10],
            };
            for &k in kicks {
                let vel = match k {
                    0 => 104,
                    14 => 62,
                    _ => 86,
                };
                pat.lanes[0].add_note(n(b + k, 1, 60, vel));
            }
            pat.lanes[1].add_note(n(b + 4, 1, 60, if level == 2 { 86 } else { 78 }));
            pat.lanes[1].add_note(n(b + 12, 1, 60, if level == 2 { 90 } else { 82 }));
            if bar == 3 || (level == 2 && bar == 1) {
                pat.lanes[1].add_note(n(b + 15, 1, 60, 44));
            }
            if level == 2 && bar == 3 {
                pat.lanes[1].add_note(n(b + 9, 1, 60, 38));
            }
        }
        for s in (0..16).step_by(2) {
            let v = match (level, s % 4 == 0) {
                (2, true) => 76,
                (2, false) => 50,
                (1, true) => 66,
                (1, false) => 44,
                (_, true) => 38,
                (_, false) => 24,
            };
            pat.lanes[2].add_note(n(b + s, 1, 60, v));
        }
        if level == 2 && (bar == 1 || bar == 3) {
            pat.lanes[2].add_note(n(b + 11, 1, 60, 34));
            pat.lanes[2].add_note(n(b + 15, 1, 60, 28));
        }
    }
}

/// Trigger loop hujan & vinyl tiap 4 bar (channel 9).
fn add_rain(pat: &mut Pattern) {
    pat.lanes[9].add_note(n(0, 64, 60, 100));
}

/// Progressi A: Em9 -> B7/D# -> Em9/D -> A7/C# -> Cmaj9 -> G/B -> Am9 -> D9/F#
fn chords_part_a(pat: &mut Pattern, with_bass: bool) {
    // 3 = Keys (warm), 4 = Keys Tine, 5 = Pad, 6 = Bass
    let list: &[(usize, usize, u8, &[u8])] = &[
        (0, 12, 40, &[55, 59, 62, 66]),
        (12, 4, 39, &[54, 57, 59, 63]),
        (16, 12, 38, &[55, 59, 64, 66]),
        (28, 4, 37, &[55, 57, 61, 64]),
        (32, 10, 36, &[55, 59, 62, 64]),
        (42, 6, 35, &[55, 59, 62, 67]),
        (48, 10, 45, &[55, 59, 60, 64]),
        (58, 6, 42, &[54, 57, 60, 64]),
    ];
    for &(start, len, bass, voicing) in list {
        let v = if len <= 6 { 82 } else { 76 };
        chord_voiced(&mut pat.lanes[3], start, len, voicing, v);
        chord_tine(&mut pat.lanes[4], start, voicing, 44);
        chord_voiced(&mut pat.lanes[5], start, len, &voicing[..3], 52);
        if with_bass {
            pat.lanes[6].add_note(n(start, len, bass, 96));
            if len >= 10 {
                pat.lanes[6].add_note(n(start + 8, len - 8, bass, 80));
            }
        }
    }
}

/// Progressi B (Chorus): Cmaj9 -> D/C -> Bm7 -> E7/G# -> Am9 -> Cm/Eb -> G/D -> B7/D#
fn chords_part_b(pat: &mut Pattern) {
    let list: &[(usize, usize, u8, &[u8])] = &[
        (0, 8, 36, &[55, 59, 62, 64]),
        (8, 8, 36, &[54, 57, 62, 66]),
        (16, 8, 35, &[54, 57, 62, 66]),
        (24, 8, 44, &[56, 59, 62, 64]),
        (32, 8, 45, &[55, 59, 60, 64]),
        (40, 8, 39, &[55, 60, 63, 67]),
        (48, 8, 38, &[55, 59, 62, 67]),
        (56, 8, 39, &[54, 57, 59, 63]),
    ];
    for &(start, len, bass, voicing) in list {
        chord_voiced(&mut pat.lanes[3], start, len, voicing, 82);
        chord_tine(&mut pat.lanes[4], start, voicing, 50);
        chord_voiced(&mut pat.lanes[5], start, len, &voicing[..3], 58);
        pat.lanes[6].add_note(n(start, len, bass, 98));
    }
}

/// Progressi Solo (C): Cmaj9 -> G/B -> Am9 -> Em7/G -> D9/F# -> Cm/Eb -> B7/D# -> Em9
fn chords_solo(pat: &mut Pattern) {
    let list: &[(usize, usize, u8, &[u8])] = &[
        (0, 8, 36, &[55, 59, 62, 64]),
        (8, 8, 35, &[55, 59, 62, 67]),
        (16, 8, 45, &[55, 59, 60, 64]),
        (24, 8, 43, &[55, 59, 62, 64]),
        (32, 8, 42, &[54, 57, 60, 64]),
        (40, 8, 39, &[55, 60, 63, 67]),
        (48, 8, 39, &[54, 57, 59, 63]),
        (56, 8, 40, &[55, 59, 62, 66]),
    ];
    for &(start, len, bass, voicing) in list {
        chord_voiced(&mut pat.lanes[3], start, len, voicing, 80);
        chord_tine(&mut pat.lanes[4], start, voicing, 46);
        chord_voiced(&mut pat.lanes[5], start, len, &voicing[..3], 60);
        pat.lanes[6].add_note(n(start, len, bass, 98));
    }
}

fn fill_melody(pat: &mut Pattern, ch: usize, notes: &[(usize, usize, u8, u8)]) {
    for &(s, l, p, v) in notes {
        pat.lanes[ch].add_note(n(s, l, p, v));
    }
}

fn report_stats(clip: &Clip) {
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
    let to_db = |x: f32| if x > 1e-9 { 20.0 * x.log10() } else { -120.0 };
    println!(
        "Statistik Master -> Peak: {:.2} dBFS | RMS: {:.2} dBFS | Dynamic Range (Crest): {:.2} dB",
        to_db(peak),
        to_db(rms),
        to_db(peak) - to_db(rms)
    );
}

fn vst_slot(id: &mut u64, name: &str) -> Slot {
    let slot_id = *id;
    *id += 1;
    Slot {
        id: slot_id,
        name: name.into(),
        path: format!(r"C:\Program Files\Common Files\VST3\{name}.vst3"),
        bypass: false,
        state: Arc::new(Vec::new()),
    }
}

fn main() {
    let bar4_secs = 64.0 * (60.0 / 76.0) / 4.0; // ~12.63s untuk 4 bar @ 76 BPM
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
                release: 0.42,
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
                cutoff: 900.0,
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
                cutoff: 450.0,
            }),
        ),
        Channel::new(
            "Melody Lead",
            Instrument::Synth(Synth {
                wave: Wave::Triangle,
                attack: 0.028,
                decay: 0.34,
                sustain: 0.38,
                release: 0.52,
                cutoff: 1620.0,
            }),
        ),
        Channel::new(
            "Solo Synth",
            Instrument::Synth(Synth {
                wave: Wave::Saw,
                attack: 0.022,
                decay: 0.28,
                sustain: 0.52,
                release: 0.44,
                cutoff: 1920.0,
            }),
        ),
        Channel::sampler("Rain & Vinyl", rain_vinyl_loop(bar4_secs)),
    ];

    // Gain staging & stereo image yang luas namun tetap fokus.
    let mix: &[(f32, f32, usize)] = &[
        (0.76, 0.00, 1),  // 0 Kick -> Drums
        (0.48, 0.05, 1),  // 1 Snare -> Drums
        (0.28, -0.22, 1), // 2 Hi-hat -> Drums
        (0.52, -0.14, 2), // 3 Keys -> Keys
        (0.24, 0.20, 2),  // 4 Keys Tine -> Keys (berkilau di sisi kanan!)
        (0.28, 0.12, 3),  // 5 Pad -> Pad
        (0.68, 0.00, 4),  // 6 Bass -> Bass
        (0.42, 0.08, 5),  // 7 Lead -> Lead
        (0.36, -0.08, 6), // 8 Solo -> Solo
        (0.18, 0.00, 7),  // 9 Rain & Vinyl -> Ambience
    ];
    for (c, &(vol, pan, route)) in channels.iter_mut().zip(mix) {
        c.volume = vol;
        c.pan = pan;
        c.route = route;
    }

    let mut tracks = mixer::default_tracks();
    // 0: Master — hangat ala kaset analog, de-mud mid, glue compression + limiter.
    tracks[0].name = "Master".into();
    tracks[0].volume = 0.90;
    tracks[0].limiter = true;
    tracks[0].fx.eq_on = true;
    tracks[0].fx.low_db = 1.8;
    tracks[0].fx.mid_db = -0.8;
    tracks[0].fx.mid_hz = 450.0;
    tracks[0].fx.high_db = -3.2;
    tracks[0].fx.comp_on = true;
    tracks[0].fx.threshold_db = -14.0;
    tracks[0].fx.ratio = 2.0;
    tracks[0].fx.attack_ms = 25.0;
    tracks[0].fx.release_ms = 180.0;
    tracks[0].fx.makeup_db = 1.6;

    // 1: Drums — pillow punch + room pendek hangat.
    tracks[1].name = "Drums".into();
    tracks[1].fx.eq_on = true;
    tracks[1].fx.low_db = 3.0;
    tracks[1].fx.mid_db = -1.5;
    tracks[1].fx.mid_hz = 500.0;
    tracks[1].fx.high_db = -6.0;
    tracks[1].fx.comp_on = true;
    tracks[1].fx.threshold_db = -15.0;
    tracks[1].fx.ratio = 3.0;
    tracks[1].fx.attack_ms = 14.0;
    tracks[1].fx.release_ms = 110.0;
    tracks[1].fx.makeup_db = 1.0;
    tracks[1].fx.reverb_on = true;
    tracks[1].fx.size = 0.38;
    tracks[1].fx.damp = 0.70;
    tracks[1].fx.reverb_mix = 0.12;

    // 2: Keys (Rhodes + Tine) — ruang luas & hangat.
    tracks[2].name = "Keys".into();
    tracks[2].fx.eq_on = true;
    tracks[2].fx.low_db = -3.5;
    tracks[2].fx.mid_db = 1.2;
    tracks[2].fx.mid_hz = 800.0;
    tracks[2].fx.high_db = -2.5;
    tracks[2].fx.delay_on = true;
    tracks[2].fx.delay_steps = 3;
    tracks[2].fx.feedback = 0.32;
    tracks[2].fx.delay_mix = 0.16;
    tracks[2].fx.reverb_on = true;
    tracks[2].fx.size = 0.74;
    tracks[2].fx.damp = 0.56;
    tracks[2].fx.reverb_mix = 0.36;

    // 3: Pad — jauh di belakang, menyatukan harmoni.
    tracks[3].name = "Pad".into();
    tracks[3].fx.eq_on = true;
    tracks[3].fx.low_db = -4.0;
    tracks[3].fx.high_db = -3.0;
    tracks[3].fx.reverb_on = true;
    tracks[3].fx.size = 0.88;
    tracks[3].fx.damp = 0.58;
    tracks[3].fx.reverb_mix = 0.54;

    // 4: Bass — tegas, rata, dan tidak menutupi kick.
    tracks[4].name = "Bass".into();
    tracks[4].fx.eq_on = true;
    tracks[4].fx.low_db = 2.0;
    tracks[4].fx.high_db = -6.0;
    tracks[4].fx.comp_on = true;
    tracks[4].fx.threshold_db = -16.0;
    tracks[4].fx.ratio = 4.0;
    tracks[4].fx.attack_ms = 12.0;
    tracks[4].fx.release_ms = 130.0;
    tracks[4].fx.makeup_db = 2.0;

    // 5: Lead — fokus di kantong mid.
    tracks[5].name = "Lead".into();
    tracks[5].fx.eq_on = true;
    tracks[5].fx.low_db = -4.0;
    tracks[5].fx.mid_db = 2.0;
    tracks[5].fx.mid_hz = 1400.0;
    tracks[5].fx.high_db = -2.2;
    tracks[5].fx.delay_on = true;
    tracks[5].fx.delay_steps = 3;
    tracks[5].fx.feedback = 0.44;
    tracks[5].fx.delay_mix = 0.28;
    tracks[5].fx.reverb_on = true;
    tracks[5].fx.size = 0.80;
    tracks[5].fx.damp = 0.50;
    tracks[5].fx.reverb_mix = 0.40;

    // 6: Solo Synth — bernyanyi di atas seluruh instrumen.
    tracks[6].name = "Solo".into();
    tracks[6].fx.eq_on = true;
    tracks[6].fx.low_db = -4.5;
    tracks[6].fx.mid_db = 2.5;
    tracks[6].fx.mid_hz = 1600.0;
    tracks[6].fx.high_db = -1.8;
    tracks[6].fx.comp_on = true;
    tracks[6].fx.threshold_db = -16.0;
    tracks[6].fx.ratio = 2.5;
    tracks[6].fx.attack_ms = 16.0;
    tracks[6].fx.release_ms = 140.0;
    tracks[6].fx.makeup_db = 1.2;
    tracks[6].fx.delay_on = true;
    tracks[6].fx.delay_steps = 3;
    tracks[6].fx.feedback = 0.48;
    tracks[6].fx.delay_mix = 0.34;
    tracks[6].fx.reverb_on = true;
    tracks[6].fx.size = 0.84;
    tracks[6].fx.damp = 0.46;
    tracks[6].fx.reverb_mix = 0.44;

    // 7: Ambience (Rain & Vinyl)
    tracks[7].name = "Ambience".into();
    tracks[7].fx.eq_on = true;
    tracks[7].fx.low_db = -3.0;
    tracks[7].fx.high_db = -4.5;
    tracks[7].fx.reverb_on = true;
    tracks[7].fx.size = 0.7;
    tracks[7].fx.damp = 0.65;
    tracks[7].fx.reverb_mix = 0.25;

    let nc = channels.len();

    let verse_melody: &[(usize, usize, u8, u8)] = &[
        (2, 4, 71, 78),
        (6, 2, 74, 72),
        (8, 4, 78, 86),
        (12, 4, 75, 76),
        (16, 6, 76, 84),
        (22, 2, 74, 70),
        (24, 4, 71, 74),
        (28, 4, 73, 76),
        (34, 4, 74, 80),
        (38, 4, 71, 72),
        (42, 6, 79, 86),
        (48, 4, 76, 78),
        (52, 4, 72, 72),
        (56, 2, 74, 68),
        (58, 6, 78, 80),
    ];

    let chorus_melody: &[(usize, usize, u8, u8)] = &[
        (0, 4, 76, 84),
        (4, 4, 74, 76),
        (8, 6, 78, 88),
        (14, 2, 76, 72),
        (16, 4, 74, 80),
        (20, 4, 71, 74),
        (24, 4, 74, 82),
        (28, 4, 76, 86),
        (32, 6, 79, 92),
        (38, 2, 76, 76),
        (40, 6, 75, 94),
        (46, 2, 74, 74),
        (48, 4, 71, 80),
        (52, 4, 74, 76),
        (56, 4, 75, 82),
        (60, 4, 71, 74),
    ];

    // Pattern 0: Intro
    let mut intro = empty_pattern("01 Intro", MAX_STEPS, nc);
    fill_lofi_drums(&mut intro, 0);
    chords_part_a(&mut intro, true);
    add_rain(&mut intro);

    // Pattern 1: Verse 1
    let mut verse1 = empty_pattern("02 Verse 1", MAX_STEPS, nc);
    fill_lofi_drums(&mut verse1, 1);
    chords_part_a(&mut verse1, true);
    fill_melody(&mut verse1, 7, verse_melody);
    add_rain(&mut verse1);

    // Pattern 2: Chorus 1
    let mut chorus1 = empty_pattern("03 Chorus 1", MAX_STEPS, nc);
    fill_lofi_drums(&mut chorus1, 2);
    chords_part_b(&mut chorus1);
    fill_melody(&mut chorus1, 7, chorus_melody);
    add_rain(&mut chorus1);

    // Pattern 3: Verse 2
    let mut verse2 = empty_pattern("04 Verse 2", MAX_STEPS, nc);
    fill_lofi_drums(&mut verse2, 1);
    chords_part_a(&mut verse2, true);
    fill_melody(&mut verse2, 7, verse_melody);
    fill_melody(
        &mut verse2,
        8,
        &[
            (10, 2, 66, 52),
            (12, 4, 63, 56),
            (26, 2, 64, 52),
            (28, 4, 61, 56),
            (46, 2, 67, 54),
            (60, 4, 66, 58),
        ],
    );
    add_rain(&mut verse2);

    // Pattern 4: Chorus Full
    let mut chorus2 = empty_pattern("05 Chorus Full", MAX_STEPS, nc);
    fill_lofi_drums(&mut chorus2, 2);
    chords_part_b(&mut chorus2);
    fill_melody(&mut chorus2, 7, chorus_melody);
    fill_melody(
        &mut chorus2,
        8,
        &[
            (0, 8, 71, 54),
            (8, 8, 74, 58),
            (16, 8, 69, 54),
            (24, 8, 71, 60),
            (32, 6, 72, 64),
            (40, 6, 72, 68),
            (48, 8, 67, 56),
            (56, 8, 66, 62),
        ],
    );
    add_rain(&mut chorus2);

    // Pattern 5: Solo 1
    let mut solo1 = empty_pattern("06 Solo 1", MAX_STEPS, nc);
    fill_lofi_drums(&mut solo1, 2);
    chords_solo(&mut solo1);
    fill_melody(
        &mut solo1,
        8,
        &[
            (2, 2, 71, 82),
            (4, 2, 74, 86),
            (6, 4, 76, 92),
            (10, 2, 79, 88),
            (12, 4, 78, 84),
            (16, 2, 76, 86),
            (18, 2, 74, 80),
            (20, 4, 72, 88),
            (24, 2, 71, 78),
            (26, 2, 74, 84),
            (28, 4, 76, 90),
            (32, 2, 78, 92),
            (34, 2, 76, 84),
            (36, 4, 74, 86),
            (40, 6, 75, 96),
            (46, 2, 72, 76),
            (48, 3, 71, 84),
            (51, 3, 75, 90),
            (54, 2, 78, 92),
            (56, 8, 76, 88),
        ],
    );
    add_rain(&mut solo1);

    // Pattern 6: Solo Climax
    let mut solo2 = empty_pattern("07 Solo Climax", MAX_STEPS, nc);
    fill_lofi_drums(&mut solo2, 2);
    chords_solo(&mut solo2);
    fill_melody(
        &mut solo2,
        8,
        &[
            (0, 1, 71, 78),
            (1, 1, 74, 82),
            (2, 2, 76, 88),
            (4, 2, 79, 94),
            (6, 2, 78, 86),
            (8, 2, 79, 96),
            (10, 2, 83, 102),
            (12, 4, 79, 92),
            (16, 1, 78, 88),
            (17, 1, 76, 84),
            (18, 2, 74, 88),
            (20, 2, 72, 82),
            (22, 2, 74, 86),
            (24, 4, 76, 92),
            (28, 2, 74, 82),
            (30, 2, 71, 80),
            (32, 2, 74, 88),
            (34, 2, 78, 94),
            (36, 2, 81, 100),
            (38, 2, 79, 90),
            (40, 4, 79, 98),
            (44, 4, 75, 100),
            (48, 2, 78, 92),
            (50, 1, 76, 82),
            (51, 1, 75, 86),
            (52, 2, 71, 84),
            (54, 2, 75, 88),
            (56, 8, 76, 90),
        ],
    );
    add_rain(&mut solo2);

    // Pattern 7: Outro A
    let mut outro_a = empty_pattern("08 Outro A", MAX_STEPS, nc);
    fill_lofi_drums(&mut outro_a, 0);
    chords_part_a(&mut outro_a, true);
    fill_melody(&mut outro_a, 7, verse_melody);
    add_rain(&mut outro_a);

    // Pattern 8: Ending
    let mut ending = empty_pattern("09 Ending", MAX_STEPS, nc);
    chord_voiced(&mut ending.lanes[3], 0, 8, &[55, 59, 62, 64], 72);
    chord_tine(&mut ending.lanes[4], 0, &[55, 59, 62, 64], 40);
    chord_voiced(&mut ending.lanes[5], 0, 8, &[55, 59, 62], 50);
    ending.lanes[6].add_note(n(0, 8, 36, 84));
    chord_voiced(&mut ending.lanes[3], 8, 8, &[55, 59, 62, 67], 70);
    chord_tine(&mut ending.lanes[4], 8, &[55, 59, 62, 67], 38);
    chord_voiced(&mut ending.lanes[5], 8, 8, &[55, 59, 62], 48);
    ending.lanes[6].add_note(n(8, 8, 35, 80));
    chord_voiced(&mut ending.lanes[3], 16, 8, &[55, 59, 60, 64], 68);
    chord_tine(&mut ending.lanes[4], 16, &[55, 59, 60, 64], 36);
    chord_voiced(&mut ending.lanes[5], 16, 8, &[55, 59, 60], 46);
    ending.lanes[6].add_note(n(16, 8, 45, 78));
    chord_voiced(&mut ending.lanes[3], 24, 8, &[55, 60, 63, 67], 66);
    chord_tine(&mut ending.lanes[4], 24, &[55, 60, 63, 67], 36);
    chord_voiced(&mut ending.lanes[5], 24, 8, &[55, 60, 63], 46);
    ending.lanes[6].add_note(n(24, 8, 39, 76));
    chord_voiced(&mut ending.lanes[3], 32, 30, &[55, 59, 62, 66], 62);
    chord_tine(&mut ending.lanes[4], 32, &[55, 59, 62, 66], 34);
    chord_voiced(&mut ending.lanes[5], 32, 30, &[55, 59, 62, 66], 48);
    ending.lanes[6].add_note(n(32, 28, 40, 74));
    fill_melody(
        &mut ending,
        7,
        &[
            (0, 8, 76, 74),
            (8, 8, 74, 70),
            (16, 8, 72, 68),
            (24, 8, 75, 72),
            (32, 16, 71, 66),
            (40, 20, 78, 56),
        ],
    );
    add_rain(&mut ending);

    let order: &[usize] = &[0, 1, 2, 3, 4, 5, 6, 4, 7, 8];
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

    // Automasi 1: Cutoff Keys membuka pelan di Intro & meredup di Ending
    let mut keys_cutoff = Automation {
        target: Target::Cutoff(3),
        points: Vec::new(),
    };
    keys_cutoff.set(Point {
        step: 0,
        value: 0.36,
    });
    keys_cutoff.set(Point {
        step: 64,
        value: 0.56,
    });
    keys_cutoff.set(Point {
        step: total_steps - 64,
        value: 0.56,
    });
    keys_cutoff.set(Point {
        step: total_steps,
        value: 0.40,
    });

    // Automasi 2: Reverb Pad mengembang saat Solo & Ending
    let mut pad_reverb = Automation {
        target: Target::ReverbMix(3),
        points: Vec::new(),
    };
    pad_reverb.set(Point {
        step: 0,
        value: 0.50,
    });
    pad_reverb.set(Point {
        step: 320,
        value: 0.52,
    });
    pad_reverb.set(Point {
        step: 384,
        value: 0.68,
    });
    pad_reverb.set(Point {
        step: 512,
        value: 0.54,
    });
    pad_reverb.set(Point {
        step: total_steps,
        value: 0.72,
    });

    // Automasi 3: Master fade-out halus di 4 bar terakhir
    let mut master_vol = Automation {
        target: Target::Volume(0),
        points: Vec::new(),
    };
    master_vol.set(Point {
        step: 0,
        value: 0.72,
    });
    master_vol.set(Point {
        step: total_steps - 48,
        value: 0.72,
    });
    master_vol.set(Point {
        step: total_steps - 16,
        value: 0.42,
    });
    master_vol.set(Point {
        step: total_steps,
        value: 0.0,
    });

    let project = Project {
        bpm: 76.0,
        swing: 0.22,
        mixer: tracks,
        channels,
        patterns: vec![
            intro, verse1, chorus1, verse2, chorus2, solo1, solo2, outro_a, ending,
        ],
        playlist,
        automation: vec![keys_cutoff, pad_reverb, master_vol],
        current: 5,
    };

    // Simpan juga versi dengan VST3 terpasang pada mixer bus!
    let vst_rdaw_path = Path::new("lofi_hujan_malam_vst.rdaw");
    let mut vst_project = project.clone();
    let mut next_id = 1u64;
    let t = &mut vst_project.mixer;

    // 0: Master — CHOWTapeModel (analog tape warmth) + WetCompressor (vintage glue)
    t[0].fx.comp_on = false; // serahkan glue comp ke WetCompressor
    t[0].plugins = vec![
        vst_slot(&mut next_id, "CHOWTapeModel"),
        vst_slot(&mut next_id, "WetCompressor"),
    ];

    // 1: Drums — WetCompressor + DragonflyRoomReverb
    t[1].fx.comp_on = false;
    t[1].fx.reverb_on = false;
    t[1].plugins = vec![
        vst_slot(&mut next_id, "WetCompressor"),
        vst_slot(&mut next_id, "DragonflyRoomReverb"),
    ];

    // 2: Keys — CHOWTapeModel (wobbly cassette Rhodes) + DragonflyHallReverb
    t[2].fx.reverb_on = false;
    t[2].plugins = vec![
        vst_slot(&mut next_id, "CHOWTapeModel"),
        vst_slot(&mut next_id, "DragonflyHallReverb"),
    ];

    // 3: Pad — DragonflyHallReverb
    t[3].fx.reverb_on = false;
    t[3].plugins = vec![vst_slot(&mut next_id, "DragonflyHallReverb")];

    // 4: Bass — WetCompressor
    t[4].fx.comp_on = false;
    t[4].plugins = vec![vst_slot(&mut next_id, "WetCompressor")];

    // 5: Lead — DragonflyPlateReverb
    t[5].fx.reverb_on = false;
    t[5].plugins = vec![vst_slot(&mut next_id, "DragonflyPlateReverb")];

    // 6: Solo — CHOWTapeModel + DragonflyPlateReverb
    t[6].fx.reverb_on = false;
    t[6].plugins = vec![
        vst_slot(&mut next_id, "CHOWTapeModel"),
        vst_slot(&mut next_id, "DragonflyPlateReverb"),
    ];

    // 7: Ambience (Rain & Vinyl) — DragonflyEarlyReflections
    t[7].fx.reverb_on = false;
    t[7].plugins = vec![vst_slot(&mut next_id, "DragonflyEarlyReflections")];

    file::save(vst_rdaw_path, &vst_project).expect("gagal menyimpan proyek VST3 .rdaw");
    println!(
        "Berhasil membuat {} (dengan {} slot VST3 aktif di Mixer)",
        vst_rdaw_path.display(),
        next_id - 1
    );

    let rdaw_path = Path::new("lofi_hujan_malam_master.rdaw");
    file::save(rdaw_path, &project).expect("gagal menyimpan file proyek .rdaw");

    let wav_path = Path::new("lofi_hujan_malam_master.wav");
    let clip = engine::render_song(Arc::new(project), RATE);
    wav::save(wav_path, &clip).expect("gagal merender audio .wav");

    let secs = clip.len() as f32 / clip.sample_rate as f32;
    println!(
        "Berhasil membuat {} dan {} ({:.1} detik, {} Hz, {} channel)",
        rdaw_path.display(),
        wav_path.display(),
        secs,
        clip.sample_rate,
        clip.channels.len()
    );
    report_stats(&clip);
}
