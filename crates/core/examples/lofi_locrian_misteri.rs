use std::f32::consts::TAU;
use std::path::Path;
use std::sync::Arc;

use daw_core::automation::{Automation, Point, Target};
use daw_core::plugin::Slot;
use daw_core::project::{Block, Channel, Instrument, Lane, MAX_STEPS, Note, Pattern, Project};
use daw_core::synth::{Synth, Wave};
use daw_core::{Clip, engine, file, mixer, wav};

const RATE: u32 = 48_000;
const BPM: f32 = 60.0;

// Indeks channel
const KICK: usize = 0;
const SNARE: usize = 1;
const HAT: usize = 2;
const KEYS: usize = 3;
const TINE: usize = 4;
const PAD: usize = 5;
const BASS: usize = 6;
const LEAD: usize = 7;
const VINYL: usize = 9;

/// (panjang dalam step, nada bass, voicing rootless)
type Chord = (usize, u8, [u8; 4]);

// Pusat: D Locrian (D Eb F G Ab Bb C). b2 dan b5 adalah warna khasnya.
const DM7B5: [u8; 4] = [53, 56, 60, 67];
const EBMAJ9: [u8; 4] = [55, 58, 62, 65];
const ABMAJ7S11: [u8; 4] = [55, 60, 62, 63];
const GM11: [u8; 4] = [53, 58, 60, 65];
const CM9: [u8; 4] = [51, 55, 58, 62];
const BB13: [u8; 4] = [56, 62, 65, 67];
const FM11: [u8; 4] = [56, 58, 63, 67];
const DM7B5B9: [u8; 4] = [56, 60, 63, 67];
const A7ALT: [u8; 4] = [55, 61, 65, 72];

// Chord pivot (dominan alterasi) menuju kunci berikutnya
const KE_F: (u8, [u8; 4]) = (36, [58, 64, 68, 75]); // C7alt
const KE_B: (u8, [u8; 4]) = (42, [52, 58, 62, 69]); // F#7alt
const KE_E: (u8, [u8; 4]) = (35, [57, 63, 67, 74]); // B7alt
const KE_D: (u8, [u8; 4]) = (33, A7ALT);

const TEMA_A: &[Chord] = &[
    (16, 38, DM7B5),
    (16, 39, EBMAJ9),
    (8, 38, DM7B5),
    (8, 44, ABMAJ7S11),
    (8, 43, GM11),
    (8, 36, CM9),
];

const TEMA_B: &[Chord] = &[
    (16, 38, DM7B5),
    (16, 44, ABMAJ7S11),
    (16, 34, BB13),
    (8, 41, FM11),
    (8, 39, EBMAJ9),
];

const OUTRO: &[Chord] = &[(16, 38, DM7B5), (16, 44, ABMAJ7S11), (16, 39, EBMAJ9)];

const MELODI_A: &[(usize, usize, u8, u8)] = &[
    (4, 4, 68, 72),
    (10, 2, 72, 66),
    (12, 6, 70, 82),
    (20, 3, 75, 78),
    (24, 2, 74, 68),
    (26, 5, 70, 76),
    (34, 2, 65, 66),
    (36, 4, 68, 74),
    (42, 3, 68, 78),
    (46, 2, 67, 66),
    (50, 4, 70, 76),
    (54, 2, 72, 68),
    (58, 3, 72, 80),
    (62, 2, 70, 68),
];

const MELODI_B: &[(usize, usize, u8, u8)] = &[
    (0, 6, 75, 82),
    (8, 4, 77, 74),
    (12, 3, 72, 70),
    (18, 4, 75, 78),
    (24, 5, 74, 72),
    (30, 2, 68, 66),
    (34, 4, 80, 84),
    (40, 4, 79, 76),
    (46, 2, 74, 68),
    (48, 3, 79, 80),
    (52, 3, 80, 76),
    (56, 4, 77, 78),
    (60, 4, 72, 70),
];

/// Geser progresi sebanyak `key` semitone, lalu ganti chord terakhir dengan pivot.
fn modulasi(prog: &[Chord], key: i8, pivot: Option<(u8, [u8; 4])>) -> Vec<Chord> {
    let mut out: Vec<Chord> = prog
        .iter()
        .map(|&(len, bass, v)| {
            let mut b = bass.saturating_add_signed(key);
            if b < 33 {
                b += 12;
            }
            (len, b, v.map(|p| p.saturating_add_signed(key)))
        })
        .collect();
    if let (Some((bass, v)), Some(last)) = (pivot, out.last_mut()) {
        *last = (last.0, bass, v);
    }
    out
}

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

/// Chord ditahan lama, bass mengendap. Tidak ada comping atau gitar.
fn groove(pat: &mut Pattern, prog: &[Chord]) {
    let mut s = 0;
    for &(len, bass, v) in prog {
        // Nada di-roll satu per satu seperti merayap
        for (i, &p) in v.iter().enumerate() {
            pat.lanes[KEYS].add_note(n(s + i, len - i, p, 56 + i as u8 * 3));
        }
        chord(&mut pat.lanes[PAD], s, len, &v[..3], 40);
        pat.lanes[BASS].add_note(n(s, len - 1, bass, 82));
        s += len;
    }
}

fn drums(pat: &mut Pattern, klimaks: bool) {
    for bar in 0..4 {
        let b = bar * 16;
        pat.lanes[KICK].add_note(n(b, 1, 60, 72));
        pat.lanes[KICK].add_note(n(b + 3, 1, 60, 46));
        if klimaks {
            pat.lanes[SNARE].add_note(n(b + 8, 1, 60, 48));
        }
    }
}

fn section(name: &str, channels: usize, prog: &[Chord]) -> Pattern {
    let mut pat = Pattern {
        name: name.into(),
        length: MAX_STEPS,
        lanes: vec![Lane::default(); channels],
    };
    groove(&mut pat, prog);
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
            synth(Wave::Triangle, 0.05, 0.90, 0.40, 1.40, 950.0),
        ),
        Channel::new("Tine", synth(Wave::Sine, 0.003, 0.14, 0.06, 0.18, 4200.0)),
        Channel::new("Soft Pad", synth(Wave::Sine, 1.20, 1.00, 0.85, 2.20, 700.0)),
        Channel::new(
            "Funk Bass",
            synth(Wave::Triangle, 0.01, 0.22, 0.65, 0.14, 520.0),
        ),
        Channel::new("Lead", synth(Wave::Sine, 0.18, 0.60, 0.60, 1.60, 1500.0)),
        Channel::new(
            "Funk Gtr",
            synth(Wave::Saw, 0.002, 0.07, 0.05, 0.05, 2800.0),
        ),
        Channel::sampler("Vinyl", vinyl_loop(loop_secs)),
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
        (0.13, 0.32, 6),
        (0.20, 0.00, 7),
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
    tracks[0].fx.high_db = -3.5;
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
        (2, 0.85, 0.42),
        (3, 0.92, 0.55),
        (5, 0.90, 0.48),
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
    tracks[5].fx.feedback = 0.40;
    tracks[5].fx.delay_mix = 0.26;

    let nc = channels.len();

    // Melodi ikut digeser sesuai kunci
    let tema = |name: &str,
                prog: &[Chord],
                notes: &[(usize, usize, u8, u8)],
                key: i8,
                pivot,
                full: bool| {
        let mut pat = section(name, nc, &modulasi(prog, key, pivot));
        drums(&mut pat, full);
        // Drone nada dasar + lonceng tritone yang jauh
        let dasar = 38u8.saturating_add_signed(key);
        pat.lanes[PAD].add_note(n(0, 64, dasar, 46));
        pat.lanes[TINE].add_note(n(28, 4, dasar + 36, 30));
        pat.lanes[TINE].add_note(n(56, 8, dasar + 42, 26));
        for &(s, l, p, v) in notes {
            pat.lanes[LEAD].add_note(n(s, l, p.saturating_add_signed(key), v));
        }
        pat
    };

    // Intro: tanpa drum di dua bar pertama
    let mut intro = tema("01 Kabut (D)", TEMA_A, &[], 0, None, false);
    for lane in [KICK, SNARE, HAT] {
        intro.lanes[lane] = Lane::default();
    }
    for bar in 2..4 {
        intro.lanes[KICK].add_note(n(bar * 16, 1, 60, 86));
        intro.lanes[SNARE].add_note(n(bar * 16 + 12, 1, 60, 60));
    }

    let a = tema("02 Tema A (D)", TEMA_A, MELODI_A, 0, None, false);
    let a_ke_f = tema(
        "03 Tema A, pivot ke F",
        TEMA_A,
        MELODI_A,
        0,
        Some(KE_F),
        false,
    );
    let b_f = tema("04 Tema B (F)", TEMA_B, MELODI_B, 3, Some(KE_D), true);
    let a_ke_b = tema(
        "05 Tema A, pivot ke B",
        TEMA_A,
        MELODI_A,
        0,
        Some(KE_B),
        false,
    );
    let a_b = tema("06 Bayangan (B)", TEMA_A, MELODI_A, -3, Some(KE_E), false);
    let b_e = tema("07 Puncak (E)", TEMA_B, MELODI_B, 2, Some(KE_D), true);

    // Outro: kembali ke D, ditutup Dm7b5(b9) yang di-roll
    let mut outro = section("08 Hilang (D)", nc, OUTRO);
    for bar in 0..3 {
        outro.lanes[KICK].add_note(n(bar * 16, 1, 60, 80));
        outro.lanes[SNARE].add_note(n(bar * 16 + 12, 1, 60, 56));
    }
    for (i, &p) in DM7B5B9.iter().enumerate() {
        outro.lanes[KEYS].add_note(n(48 + i * 2, 16 - i * 2, p, 66));
    }
    outro.lanes[BASS].add_note(n(48, 16, 38, 82));
    outro.lanes[LEAD].add_note(n(4, 8, 68, 66));
    outro.lanes[LEAD].add_note(n(20, 8, 70, 64));
    outro.lanes[LEAD].add_note(n(36, 6, 68, 60));
    outro.lanes[LEAD].add_note(n(54, 10, 75, 56));

    let order: &[usize] = &[0, 1, 2, 3, 1, 4, 5, 6, 1, 7];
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

    // Rhodes muncul pelan dari balik kabut
    let mut keys_cutoff = Automation {
        target: Target::Cutoff(KEYS),
        points: Vec::new(),
    };
    keys_cutoff.set(Point {
        step: 0,
        value: 0.34,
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
        value: 0.36,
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
        swing: 0.08,
        mixer: tracks,
        channels,
        patterns: vec![intro, a, a_ke_f, b_f, a_ke_b, a_b, b_e, outro],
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

    let vst_path = Path::new("lofi_locrian_misteri_vst.rdaw");
    file::save(vst_path, &vst_project).expect("gagal menyimpan proyek VST3 .rdaw");

    let rdaw_path = Path::new("lofi_locrian_misteri_master.rdaw");
    file::save(rdaw_path, &project).expect("gagal menyimpan file proyek .rdaw");

    let wav_path = Path::new("lofi_locrian_misteri_master.wav");
    let clip = engine::render_song(Arc::new(project), RATE);
    wav::save(wav_path, &clip).expect("gagal merender audio .wav");

    println!(
        "Selesai: {} ({:.1} detik)",
        wav_path.display(),
        clip.len() as f32 / clip.sample_rate as f32
    );
    report_stats(&clip);
}
