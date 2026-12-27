use std::f32::consts::TAU;
use std::path::Path;
use std::sync::Arc;

use daw_core::automation::{Automation, Point, Target};
use daw_core::plugin::Slot;
use daw_core::project::{Block, Channel, Instrument, Lane, MAX_STEPS, Note, Pattern, Project};
use daw_core::synth::{Synth, Wave};
use daw_core::{Clip, engine, file, mixer, wav};

const RATE: u32 = 48_000;
const BPM: f32 = 88.0;

// Indeks channel
const KICK: usize = 0;
const SNARE: usize = 1;
const HAT: usize = 2;
const KEYS: usize = 3;
const TINE: usize = 4;
const PAD: usize = 5;
const BASS: usize = 6;
const LEAD: usize = 7;
const GTR: usize = 8;
const VINYL: usize = 9;
const SHRED: usize = 10;
const RIDE: usize = 11;

/// (panjang dalam step, nada bass, voicing rootless)
type Chord = (usize, u8, [u8; 4]);

// F mayor, warna neo-soul
const BBMAJ9: [u8; 4] = [57, 60, 62, 65];
const AM11: [u8; 4] = [55, 60, 62, 64];
const D7B9: [u8; 4] = [54, 57, 60, 63];
const GM9: [u8; 4] = [53, 57, 58, 62];
const C13: [u8; 4] = [58, 62, 64, 69];
const FMAJ9: [u8; 4] = [57, 60, 64, 67];
const F13: [u8; 4] = [57, 62, 63, 67];
const A7ALT: [u8; 4] = [55, 61, 65, 72];
const DM9: [u8; 4] = [53, 57, 60, 64];
const DB9: [u8; 4] = [53, 59, 63, 68];
const CM9: [u8; 4] = [58, 62, 63, 67];
const EBMAJ9: [u8; 4] = [55, 58, 62, 65];
const G13: [u8; 4] = [53, 59, 64, 69];
const C9SUS: [u8; 4] = [58, 62, 65, 67];
const C7B9: [u8; 4] = [58, 61, 64, 67];

const VERSE: &[Chord] = &[
    (16, 34, BBMAJ9),
    (8, 33, AM11),
    (8, 38, D7B9),
    (8, 43, GM9),
    (8, 36, C13),
    (8, 41, FMAJ9),
    (8, 41, F13),
];

const CHORUS: &[Chord] = &[
    (16, 34, BBMAJ9),
    (16, 33, A7ALT),
    (8, 38, DM9),
    (8, 37, DB9),
    (8, 36, CM9),
    (8, 41, F13),
];

const BRIDGE: &[Chord] = &[
    (16, 39, EBMAJ9),
    (8, 38, DM9),
    (8, 43, G13),
    (16, 36, CM9),
    (8, 36, C9SUS),
    (8, 36, C7B9),
];

const ENDING: &[Chord] = &[
    (16, 34, BBMAJ9),
    (8, 33, AM11),
    (8, 38, D7B9),
    (8, 43, GM9),
    (8, 42, GB13),
];

const GB13: [u8; 4] = [52, 56, 58, 63];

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

/// Kick bulat dengan sedikit "klik" agar groove terasa.
fn kick() -> Clip {
    let mut phase = 0.0;
    let mut noise = rng(0x2468_ace1);
    make_clip(0.34, |t| {
        phase += TAU * (50.0 + 110.0 * (-t * 34.0).exp()) / RATE as f32;
        let body = phase.sin() * (-t * 10.0).exp();
        let click = noise() * (-t * 300.0).exp() * 0.18;
        ((body + click) * 1.2).tanh() * 0.9
    })
}

/// Snare + clap: snappy tapi tetap dusty.
fn snare() -> Clip {
    let mut noise = rng(0x9e37_79b9);
    let mut lp = 0.0;
    make_clip(0.22, |t| {
        let body = (TAU * 196.0 * t).sin() * (-t * 30.0).exp() * 0.45;
        // Tiga ledakan pendek berdekatan = karakter clap
        let clap: f32 = [0.0f32, 0.011, 0.022]
            .iter()
            .filter(|&&d| t >= d)
            .map(|&d| (-(t - d) * 55.0).exp())
            .sum();
        let raw = body + noise() * clap * 0.28;
        lp += 0.45 * (raw - lp);
        lp
    })
}

fn hat() -> Clip {
    let mut noise = rng(0x85eb_ca6b);
    let mut prev = 0.0;
    let mut lp = 0.0;
    make_clip(0.07, |t| {
        let x = noise();
        let hp = x - prev;
        prev = x;
        lp += 0.55 * (hp - lp);
        lp * 0.34 * (-t * 70.0).exp()
    })
}

/// Vinyl crackle tipis saja, tanpa hujan.
fn vinyl_loop(seconds: f32) -> Clip {
    let len = (RATE as f32 * seconds) as usize;
    let make = |seed: u32| -> Vec<f32> {
        let mut r = rng(seed);
        let mut lp = 0.0f32;
        (0..len)
            .map(|_| {
                let w = r();
                let pop = if w > 0.9995 { 0.3 } else { 0.0 };
                lp += 0.5 * (pop + w * 0.006 - lp);
                lp
            })
            .collect()
    };
    let left = make(0x1234_5678);
    let right = make(0x8765_4321);
    Clip::new(RATE, vec![left, right])
}

fn chord(lane: &mut Lane, start: usize, len: usize, pitches: &[u8], vel: u8) {
    for (i, &p) in pitches.iter().enumerate() {
        // Nada teratas ditonjolkan supaya voicing "bernyanyi"
        let v = if i + 1 == pitches.len() { vel + 8 } else { vel };
        lane.add_note(n(start, len, p, v));
    }
}

/// Comping Rhodes, gitar funk, dan bass yang sinkopasi.
/// `full` = bass ramai + gitar; kalau false, aransemen lebih lapang.
fn groove(pat: &mut Pattern, prog: &[Chord], full: bool) {
    let mut s = 0;
    for (i, &(len, bass, v)) in prog.iter().enumerate() {
        let next_bass = prog[(i + 1) % prog.len()].1;

        // "Push": chord masuk 1/16 lebih awal (kecuali di awal pattern)
        let (first, extra) = if s == 0 { (0, 0) } else { (s - 1, 1) };
        if len == 16 {
            chord(&mut pat.lanes[KEYS], first, 4 + extra, &v, 76);
            chord(&mut pat.lanes[KEYS], s + 6, 2, &v, 62);
            chord(&mut pat.lanes[KEYS], s + 10, 3, &v, 70);
        } else {
            chord(&mut pat.lanes[KEYS], first, 3 + extra, &v, 76);
            chord(&mut pat.lanes[KEYS], s + 5, 2, &v, 64);
        }
        chord(&mut pat.lanes[PAD], s, len - 1, &v[..3], 40);
        // Kilau tine satu oktaf di atas, jawaban di off-beat
        pat.lanes[TINE].add_note(n(s + 3, 1, v[2] + 12, 40));
        pat.lanes[TINE].add_note(n(s + len - 3, 2, v[3] + 12, 34));

        let b = &mut pat.lanes[BASS];
        if !full {
            b.add_note(n(s, 5, bass, 92));
            b.add_note(n(s + len - 2, 2, bass, 70));
        } else if len == 16 {
            b.add_note(n(s, 3, bass, 104));
            b.add_note(n(s + 6, 1, bass + 12, 66));
            b.add_note(n(s + 7, 2, bass, 88));
            b.add_note(n(s + 10, 2, bass + 7, 82));
            b.add_note(n(s + 12, 1, bass + 12, 74));
            b.add_note(n(s + 14, 2, next_bass - 1, 80)); // approach kromatik
        } else {
            b.add_note(n(s, 2, bass, 104));
            b.add_note(n(s + 3, 1, bass + 12, 70));
            b.add_note(n(s + 5, 1, bass + 7, 78));
            b.add_note(n(s + 7, 1, next_bass - 1, 80));
        }

        if full {
            // "Chick" gitar pendek: hanya 2 nada teratas
            let hits: &[usize] = if len == 16 {
                &[2, 5, 9, 13, 15]
            } else {
                &[2, 4, 7]
            };
            for (k, &h) in hits.iter().enumerate() {
                let vel = if k % 2 == 0 { 72 } else { 48 };
                chord(&mut pat.lanes[GTR], s + h, 1, &[v[2] + 12, v[3] + 12], vel);
            }
        }
        s += len;
    }
}

fn drums(pat: &mut Pattern, full: bool) {
    for bar in 0..4 {
        let b = bar * 16;
        let kicks: &[usize] = match (full, bar % 2) {
            (false, _) => &[0, 10],
            (true, 0) => &[0, 3, 10, 11],
            (true, _) => &[0, 7, 9, 14],
        };
        for &k in kicks {
            let v = if k == 0 { 108 } else { 82 };
            pat.lanes[KICK].add_note(n(b + k, 1, 60, v));
        }
        pat.lanes[SNARE].add_note(n(b + 4, 1, 60, 90));
        pat.lanes[SNARE].add_note(n(b + 12, 1, 60, 94));
        if full {
            // Ghost notes: sumber rasa funky
            let ghosts: &[usize] = if bar % 2 == 0 { &[7, 15] } else { &[2, 11, 15] };
            for &g in ghosts {
                pat.lanes[SNARE].add_note(n(b + g, 1, 60, 30));
            }
        }
        for s in 0..16 {
            let v = match s % 4 {
                0 => 62,
                2 => 74, // aksen off-beat
                3 if full => 32,
                1 if full && bar % 2 == 1 => 24,
                _ => continue,
            };
            pat.lanes[HAT].add_note(n(b + s, 1, 60, v));
        }
    }
}

fn melody(pat: &mut Pattern, notes: &[(usize, usize, u8, u8)]) {
    for &(s, l, p, v) in notes {
        pat.lanes[LEAD].add_note(n(s, l, p, v));
    }
}

/// Ride cymbal: beberapa partial inharmonik + desis, ekor panjang.
fn ride() -> Clip {
    let mut noise = rng(0x5151_7777);
    let mut prev = 0.0;
    make_clip(0.6, |t| {
        let x = noise();
        let hp = x - prev;
        prev = x;
        let ping: f32 = [3150.0f32, 4730.0, 6190.0]
            .iter()
            .map(|&f| (TAU * f * t).sin())
            .sum();
        (ping * 0.07 + hp * 0.10) * (-t * 7.0).exp()
    })
}

/// Lari 1/16 untuk shred; 0 berarti diam.
fn run(pat: &mut Pattern, bar: usize, notes: [u8; 16]) {
    for (i, &p) in notes.iter().enumerate() {
        if p != 0 {
            let v = if i % 4 == 0 { 96 } else { 74 };
            pat.lanes[SHRED].add_note(n(bar * 16 + i, 1, p, v));
        }
    }
}

fn blank(name: &str, channels: usize) -> Pattern {
    let mut pat = Pattern {
        name: name.into(),
        length: MAX_STEPS,
        lanes: vec![Lane::default(); channels],
    };
    pat.lanes[VINYL].add_note(n(0, 64, 60, 100));
    pat
}

/// Breakdown: vamp ii-V, bass maju ke depan, lalu build-up di bar terakhir.
fn breakdown(channels: usize) -> Pattern {
    let mut pat = blank("07 Breakdown", channels);
    for bar in 0..4 {
        let b = bar * 16;
        let (root, v) = if bar % 2 == 0 { (43, GM9) } else { (36, C13) };
        chord(&mut pat.lanes[KEYS], b, 2, &v, 72);
        chord(&mut pat.lanes[KEYS], b + 11, 1, &v, 56);
        for &(s, l, up, vel) in &[
            (0, 2, 0, 108),
            (3, 1, 12, 78),
            (4, 1, 0, 60),
            (6, 2, 10, 90),
            (9, 1, 12, 84),
            (10, 1, 7, 76),
            (12, 2, 3, 88),
            (14, 1, 5, 80),
            (15, 1, 6, 74),
        ] {
            pat.lanes[BASS].add_note(n(b + s, l, root + up, vel));
        }
        if bar >= 1 {
            pat.lanes[KICK].add_note(n(b, 1, 60, 100));
            pat.lanes[KICK].add_note(n(b + 10, 1, 60, 82));
            pat.lanes[SNARE].add_note(n(b + 4, 1, 60, 70));
            if bar < 3 {
                pat.lanes[SNARE].add_note(n(b + 12, 1, 60, 76));
            }
        }
        if bar >= 2 {
            for &s in &[2, 5, 9, 13] {
                chord(&mut pat.lanes[GTR], b + s, 1, &[v[2] + 12, v[3] + 12], 60);
            }
        }
    }
    for i in 0..8 {
        pat.lanes[SNARE].add_note(n(56 + i, 1, 60, 36 + i as u8 * 10));
    }
    pat
}

/// Bagian jazz: walking bass, ride, comping Charleston.
fn jazz(
    name: &str,
    channels: usize,
    bars: [([u8; 4], [u8; 4]); 4],
    lead: &[(usize, usize, u8, u8)],
) -> Pattern {
    let mut pat = blank(name, channels);
    for (bar, (v, walk)) in bars.iter().enumerate() {
        let b = bar * 16;
        chord(&mut pat.lanes[KEYS], b, 3, v, 66);
        chord(&mut pat.lanes[KEYS], b + 6, 2, v, 56);
        for (beat, &p) in walk.iter().enumerate() {
            let vel = if beat % 2 == 0 { 94 } else { 84 };
            pat.lanes[BASS].add_note(n(b + beat * 4, 3, p, vel));
        }
        for &(s, vel) in &[(0, 72), (4, 88), (7, 46), (8, 72), (12, 88), (15, 46)] {
            pat.lanes[RIDE].add_note(n(b + s, 1, 60, vel));
        }
        pat.lanes[HAT].add_note(n(b + 4, 1, 60, 50));
        pat.lanes[HAT].add_note(n(b + 12, 1, 60, 50));
        pat.lanes[KICK].add_note(n(b, 1, 60, 48));
        pat.lanes[SNARE].add_note(n(b + 10 + (bar % 2) * 4, 1, 60, 32));
    }
    melody(&mut pat, lead);
    pat
}

fn section(name: &str, channels: usize, prog: &[Chord], full: bool) -> Pattern {
    let mut pat = Pattern {
        name: name.into(),
        length: MAX_STEPS,
        lanes: vec![Lane::default(); channels],
    };
    groove(&mut pat, prog, full);
    pat.lanes[VINYL].add_note(n(0, 64, 60, 100));
    pat
}

fn synth(
    wave: Wave,
    attack: f32,
    decay: f32,
    sustain: f32,
    release: f32,
    cutoff: f32,
) -> Instrument {
    Instrument::Synth(Synth {
        wave,
        attack,
        decay,
        sustain,
        release,
        cutoff,
    })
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

fn report_stats(clip: &Clip) {
    let mut peak = 0.0f32;
    let mut sum_sq = 0.0f64;
    let mut total = 0usize;
    for &s in clip.channels.iter().flatten() {
        peak = peak.max(s.abs());
        sum_sq += (s as f64) * (s as f64);
        total += 1;
    }
    let rms = (sum_sq / total.max(1) as f64).sqrt() as f32;
    let to_db = |x: f32| if x > 1e-9 { 20.0 * x.log10() } else { -120.0 };
    println!(
        "Peak: {:.2} dBFS | RMS: {:.2} dBFS | Crest: {:.2} dB",
        to_db(peak),
        to_db(rms),
        to_db(peak) - to_db(rms)
    );
}

fn main() {
    let loop_secs = 64.0 * (60.0 / BPM) / 4.0;
    let mut channels = vec![
        Channel::sampler("Kick", kick()),
        Channel::sampler("Snare Clap", snare()),
        Channel::sampler("Hi-hat", hat()),
        Channel::new(
            "Rhodes",
            synth(Wave::Triangle, 0.006, 0.36, 0.40, 0.18, 2100.0),
        ),
        Channel::new("Tine", synth(Wave::Sine, 0.003, 0.14, 0.06, 0.18, 4200.0)),
        Channel::new(
            "Soft Pad",
            synth(Wave::Triangle, 0.08, 0.50, 0.60, 0.30, 1100.0),
        ),
        Channel::new(
            "Funk Bass",
            synth(Wave::Saw, 0.004, 0.16, 0.50, 0.07, 620.0),
        ),
        Channel::new(
            "Lead",
            synth(Wave::Triangle, 0.012, 0.22, 0.50, 0.20, 2400.0),
        ),
        Channel::new(
            "Funk Gtr",
            synth(Wave::Saw, 0.002, 0.07, 0.05, 0.05, 2800.0),
        ),
        Channel::sampler("Vinyl", vinyl_loop(loop_secs)),
        Channel::new(
            "Shred Lead",
            synth(Wave::Saw, 0.003, 0.10, 0.65, 0.06, 3400.0),
        ),
        Channel::sampler("Ride", ride()),
    ];

    // (volume, pan, bus)
    let mix: &[(f32, f32, usize)] = &[
        (0.78, 0.00, 1),
        (0.52, 0.04, 1),
        (0.30, -0.20, 1),
        (0.46, -0.12, 2),
        (0.20, 0.24, 2),
        (0.18, 0.10, 3),
        (0.54, 0.00, 4),
        (0.46, 0.06, 5),
        (0.22, 0.32, 6),
        (0.20, 0.00, 7),
        (0.34, -0.06, 5), // Shred -> bus Lead
        (0.30, 0.26, 1),  // Ride -> bus Drums
    ];
    for (c, &(vol, pan, route)) in channels.iter_mut().zip(mix) {
        c.volume = vol;
        c.pan = pan;
        c.route = route;
    }

    let mut tracks = mixer::default_tracks();
    tracks[0].name = "Master".into();
    tracks[0].volume = 0.90;
    tracks[0].limiter = true;
    tracks[0].fx.eq_on = true;
    tracks[0].fx.low_db = 1.5;
    tracks[0].fx.mid_db = -0.5;
    tracks[0].fx.mid_hz = 450.0;
    tracks[0].fx.high_db = -1.0;
    tracks[0].fx.comp_on = true;
    tracks[0].fx.threshold_db = -14.0;
    tracks[0].fx.ratio = 2.0;
    tracks[0].fx.attack_ms = 25.0;
    tracks[0].fx.release_ms = 160.0;
    tracks[0].fx.makeup_db = 1.5;

    for (i, name) in ["Drums", "Keys", "Pad", "Bass", "Lead", "Guitar", "Vinyl"]
        .iter()
        .enumerate()
    {
        tracks[i + 1].name = (*name).into();
    }

    tracks[1].fx.comp_on = true;
    tracks[1].fx.threshold_db = -15.0;
    tracks[1].fx.ratio = 3.0;
    tracks[1].fx.attack_ms = 14.0;
    tracks[1].fx.release_ms = 100.0;
    tracks[1].fx.makeup_db = 1.0;
    tracks[1].fx.eq_on = true;
    tracks[1].fx.low_db = 2.5;
    tracks[1].fx.high_db = -3.0;

    // Ruang dibuat kecil & kering supaya tidak terasa mistis
    for &(t, size, mix) in &[
        (1, 0.25, 0.07),
        (2, 0.42, 0.16),
        (3, 0.55, 0.22),
        (5, 0.45, 0.18),
        (6, 0.30, 0.10),
    ] {
        tracks[t].fx.reverb_on = true;
        tracks[t].fx.size = size;
        tracks[t].fx.damp = 0.6;
        tracks[t].fx.reverb_mix = mix;
    }

    tracks[4].fx.comp_on = true;
    tracks[4].fx.threshold_db = -16.0;
    tracks[4].fx.ratio = 4.0;
    tracks[4].fx.attack_ms = 10.0;
    tracks[4].fx.release_ms = 90.0;
    tracks[4].fx.makeup_db = 1.5;

    tracks[5].fx.delay_on = true;
    tracks[5].fx.delay_steps = 3;
    tracks[5].fx.feedback = 0.25;
    tracks[5].fx.delay_mix = 0.16;

    let nc = channels.len();

    let verse_melody: &[(usize, usize, u8, u8)] = &[
        (2, 2, 69, 80),
        (4, 1, 72, 70),
        (6, 3, 74, 86),
        (11, 2, 72, 74),
        (14, 2, 69, 72),
        (18, 2, 72, 80),
        (21, 2, 69, 72),
        (24, 2, 72, 82),
        (27, 2, 69, 74),
        (30, 1, 63, 66),
        (34, 2, 70, 80),
        (36, 1, 72, 72),
        (38, 3, 74, 86),
        (41, 2, 69, 74),
        (44, 3, 67, 78),
        (50, 2, 69, 78),
        (53, 2, 72, 76),
        (55, 4, 76, 90),
        (59, 2, 75, 80),
        (62, 2, 72, 72),
    ];
    let chorus_melody: &[(usize, usize, u8, u8)] = &[
        (0, 3, 77, 90),
        (3, 2, 74, 76),
        (6, 4, 72, 82),
        (11, 1, 74, 70),
        (12, 3, 77, 86),
        (16, 3, 77, 90),
        (19, 2, 73, 78),
        (22, 4, 72, 82),
        (28, 1, 69, 68),
        (30, 2, 73, 80),
        (32, 3, 76, 88),
        (35, 2, 77, 80),
        (38, 1, 76, 72),
        (40, 3, 75, 90),
        (43, 2, 77, 78),
        (46, 2, 75, 74),
        (48, 3, 74, 86),
        (51, 2, 75, 78),
        (54, 2, 79, 92),
        (56, 3, 74, 80),
        (60, 3, 69, 74),
    ];
    let bridge_melody: &[(usize, usize, u8, u8)] = &[
        (0, 2, 74, 80),
        (2, 1, 77, 76),
        (3, 3, 79, 92),
        (7, 2, 77, 80),
        (10, 2, 74, 76),
        (13, 2, 70, 72),
        (16, 2, 72, 80),
        (19, 2, 76, 84),
        (22, 2, 77, 82),
        (24, 1, 76, 72),
        (25, 1, 74, 70),
        (26, 3, 71, 86),
        (30, 2, 76, 80),
        (33, 2, 75, 82),
        (35, 2, 79, 86),
        (37, 4, 82, 96),
        (42, 2, 79, 80),
        (44, 3, 74, 76),
        (48, 3, 77, 86),
        (51, 3, 74, 78),
        (54, 2, 70, 72),
        (56, 2, 76, 82),
        (58, 2, 73, 80),
        (60, 4, 72, 76),
    ];

    let mut intro = section("01 Intro", nc, VERSE, false);
    // Intro: hanya hi-hat di 2 bar pertama, lalu kick & snare masuk
    drums(&mut intro, false);
    for lane in [KICK, SNARE] {
        intro.lanes[lane] = Lane::default();
    }
    for bar in 2..4 {
        intro.lanes[KICK].add_note(n(bar * 16, 1, 60, 96));
        intro.lanes[SNARE].add_note(n(bar * 16 + 12, 1, 60, 76));
    }

    let mut verse = section("02 Verse", nc, VERSE, true);
    drums(&mut verse, true);
    melody(&mut verse, verse_melody);

    let mut chorus = section("03 Chorus", nc, CHORUS, true);
    drums(&mut chorus, true);
    melody(&mut chorus, chorus_melody);

    // Bridge: drum & bass lebih lapang, melodi jadi fokus
    let mut bridge = section("04 Bridge", nc, BRIDGE, false);
    drums(&mut bridge, false);
    melody(&mut bridge, bridge_melody);

    // Solo 1: arpeggio dan lari naik-turun di atas chord chorus
    let mut solo_a = section("05 Solo Shred A", nc, CHORUS, true);
    drums(&mut solo_a, true);
    run(
        &mut solo_a,
        0,
        [0, 0, 70, 72, 74, 77, 81, 84, 82, 81, 77, 74, 81, 77, 74, 72],
    );
    run(
        &mut solo_a,
        1,
        [
            69, 73, 77, 79, 82, 85, 89, 85, 84, 82, 79, 77, 73, 77, 73, 72,
        ],
    );
    run(
        &mut solo_a,
        2,
        [
            74, 76, 77, 81, 84, 88, 86, 81, 73, 77, 80, 83, 87, 85, 83, 80,
        ],
    );
    run(
        &mut solo_a,
        3,
        [
            75, 79, 82, 86, 84, 82, 79, 75, 74, 75, 79, 81, 86, 87, 89, 0,
        ],
    );

    // Solo 2: klimaks, sequence lebih tinggi
    let mut solo_b = section("06 Solo Shred B", nc, CHORUS, true);
    drums(&mut solo_b, true);
    run(
        &mut solo_b,
        0,
        [
            86, 84, 81, 77, 84, 81, 77, 74, 81, 77, 74, 70, 77, 74, 70, 69,
        ],
    );
    run(
        &mut solo_b,
        1,
        [
            69, 73, 79, 84, 73, 79, 84, 85, 79, 84, 85, 89, 84, 85, 89, 91,
        ],
    );
    run(
        &mut solo_b,
        2,
        [
            93, 89, 88, 86, 84, 81, 77, 76, 92, 89, 85, 83, 80, 77, 75, 73,
        ],
    );
    run(
        &mut solo_b,
        3,
        [75, 79, 82, 86, 87, 86, 82, 79, 81, 86, 87, 89, 0, 0, 0, 0],
    );
    solo_b.lanes[SHRED].add_note(n(60, 4, 93, 104));

    let brk = breakdown(nc);

    let jazz_a = jazz(
        "08 Jazzy A",
        nc,
        [
            (GM9, [43, 45, 46, 47]),
            (C13, [36, 40, 43, 42]),
            (FMAJ9, [41, 43, 45, 39]),
            (D7B9, [38, 42, 45, 44]),
        ],
        &[
            (2, 2, 70, 76),
            (4, 2, 74, 82),
            (6, 4, 77, 86),
            (12, 2, 81, 80),
            (14, 2, 79, 72),
            (18, 2, 76, 78),
            (20, 2, 74, 72),
            (22, 3, 70, 80),
            (28, 4, 69, 76),
            (34, 2, 69, 72),
            (36, 2, 72, 76),
            (38, 2, 76, 82),
            (40, 6, 79, 88),
            (50, 2, 78, 80),
            (52, 2, 75, 76),
            (54, 2, 72, 74),
            (56, 2, 69, 72),
            (58, 4, 70, 80),
        ],
    );
    let jazz_b = jazz(
        "09 Jazzy B",
        nc,
        [
            (GM9, [43, 38, 46, 43]),
            (GB13, [42, 40, 37, 40]),
            (FMAJ9, [41, 45, 48, 46]),
            (C7B9, [36, 40, 43, 35]),
        ],
        &[
            (0, 2, 74, 82),
            (3, 2, 77, 78),
            (6, 2, 81, 86),
            (8, 6, 82, 90),
            (16, 2, 80, 84),
            (19, 2, 75, 76),
            (22, 2, 76, 78),
            (24, 6, 70, 80),
            (34, 2, 72, 74),
            (36, 2, 76, 78),
            (38, 2, 79, 82),
            (40, 2, 81, 86),
            (43, 4, 76, 80),
            (48, 2, 73, 78),
            (50, 2, 76, 80),
            (52, 2, 79, 84),
            (54, 2, 82, 88),
            (58, 5, 76, 80),
        ],
    );

    // Ending: turun pelan, ditutup Fmaj9 yang di-roll dan ditahan
    let mut ending = section("10 Ending", nc, ENDING, false);
    drums(&mut ending, false);
    for lane in [KICK, SNARE, HAT] {
        let mut kept = Lane::default();
        for bar in 0..3 {
            let (step, vel) = match lane {
                KICK => (0, 92),
                SNARE => (12, 70),
                _ => (8, 48),
            };
            kept.add_note(n(bar * 16 + step, 1, 60, vel));
        }
        ending.lanes[lane] = kept;
    }
    ending.lanes[KICK].add_note(n(48, 1, 60, 96));
    for (i, &p) in FMAJ9.iter().enumerate() {
        ending.lanes[KEYS].add_note(n(48 + i, 16 - i, p, 70));
        ending.lanes[TINE].add_note(n(52 + i * 2, 2, p + 12, 44));
    }
    ending.lanes[PAD].add_note(n(48, 16, 57, 44));
    ending.lanes[PAD].add_note(n(48, 16, 64, 44));
    ending.lanes[BASS].add_note(n(48, 14, 41, 90));
    melody(
        &mut ending,
        &[
            (2, 4, 77, 78),
            (8, 6, 74, 70),
            (18, 4, 72, 72),
            (26, 4, 75, 70),
            (34, 4, 74, 70),
            (42, 4, 70, 66),
            (52, 12, 79, 60),
        ],
    );

    // Intro, V, C, V, C, Bridge, Solo A, Solo B, Breakdown, Jazz A, Jazz B, C, Ending
    let order: &[usize] = &[0, 1, 2, 1, 2, 3, 4, 5, 6, 7, 8, 2, 9];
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

    // Rhodes membuka filter saat intro
    let mut keys_cutoff = Automation {
        target: Target::Cutoff(KEYS),
        points: Vec::new(),
    };
    keys_cutoff.set(Point {
        step: 0,
        value: 0.45,
    });
    keys_cutoff.set(Point {
        step: 64,
        value: 0.64,
    });
    // Filter menutup saat breakdown lalu membuka lagi menuju jazz
    keys_cutoff.set(Point {
        step: 8 * 64 - 1,
        value: 0.62,
    });
    keys_cutoff.set(Point {
        step: 8 * 64,
        value: 0.38,
    });
    keys_cutoff.set(Point {
        step: 9 * 64,
        value: 0.64,
    });
    keys_cutoff.set(Point {
        step: total_steps,
        value: 0.60,
    });

    // Fade-out di bar terakhir
    let mut master_vol = Automation {
        target: Target::Volume(0),
        points: Vec::new(),
    };
    master_vol.set(Point {
        step: 0,
        value: 0.72,
    });
    master_vol.set(Point {
        step: total_steps - 12,
        value: 0.72,
    });
    master_vol.set(Point {
        step: total_steps,
        value: 0.0,
    });

    let project = Project {
        bpm: BPM,
        swing: 0.28,
        mixer: tracks,
        channels,
        patterns: vec![
            intro, verse, chorus, bridge, solo_a, solo_b, brk, jazz_a, jazz_b, ending,
        ],
        playlist,
        automation: vec![keys_cutoff, master_vol],
        current: 2,
    };

    // Versi VST3
    let mut vst_project = project.clone();
    let mut next_id = 1u64;
    let racks: &[(usize, &[&str])] = &[
        (0, &["CHOWTapeModel", "WetCompressor"]),
        (1, &["WetCompressor", "DragonflyRoomReverb"]),
        (2, &["CHOWTapeModel", "DragonflyPlateReverb"]),
        (3, &["DragonflyHallReverb"]),
        (4, &["WetCompressor"]),
        (5, &["DragonflyPlateReverb"]),
        (6, &["DragonflyRoomReverb"]),
    ];
    for &(t, names) in racks {
        let track = &mut vst_project.mixer[t];
        // Matikan efek bawaan yang digantikan plugin
        if names.contains(&"WetCompressor") {
            track.fx.comp_on = false;
        }
        if names.iter().any(|name| name.starts_with("Dragonfly")) {
            track.fx.reverb_on = false;
        }
        track.plugins = names
            .iter()
            .map(|name| vst_slot(&mut next_id, name))
            .collect();
    }

    let vst_path = Path::new("lofi_rnb_chill_vst.rdaw");
    file::save(vst_path, &vst_project).expect("gagal menyimpan proyek VST3 .rdaw");

    let rdaw_path = Path::new("lofi_rnb_chill_master.rdaw");
    file::save(rdaw_path, &project).expect("gagal menyimpan file proyek .rdaw");

    let wav_path = Path::new("lofi_rnb_chill_master.wav");
    let clip = engine::render_song(Arc::new(project), RATE);
    wav::save(wav_path, &clip).expect("gagal merender audio .wav");

    println!(
        "Selesai: {} ({:.1} detik)",
        wav_path.display(),
        clip.len() as f32 / clip.sample_rate as f32
    );
    report_stats(&clip);
}
