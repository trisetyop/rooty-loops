mod common;

use std::f32::consts::TAU;

use daw_core::decode;

const NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

fn goertzel_power(samples: &[f32], freq: f32, rate: f32) -> f32 {
    let w = TAU * freq / rate;
    let coeff = 2.0 * w.cos();
    let (mut q1, mut q2) = (0.0f32, 0.0f32);
    let n = samples.len();
    for (i, &x) in samples.iter().enumerate() {
        let win = 0.5 * (1.0 - (TAU * i as f32 / n as f32).cos());
        let q0 = coeff * q1 - q2 + x * win;
        q2 = q1;
        q1 = q0;
    }
    (q1 * q1 + q2 * q2 - q1 * q2 * coeff).max(0.0)
}

fn segment_chroma(samples: &[f32], rate: f32, low_midi: i32, high_midi: i32) -> [f32; 12] {
    let mut chroma = [0.0f32; 12];
    if samples.len() < 1024 {
        return chroma;
    }
    let win = samples.len().min(8192);
    let step = (samples.len() / 2).max(1);
    for start in (0..samples.len()).step_by(step) {
        let end = (start + win).min(samples.len());
        if end - start < 1024 {
            break;
        }
        let slice = &samples[start..end];
        for midi in low_midi..=high_midi {
            let freq = 440.0 * 2f32.powf((midi as f32 - 69.0) / 12.0);
            chroma[midi.rem_euclid(12) as usize] += goertzel_power(slice, freq, rate).sqrt();
        }
    }
    chroma
}

fn best_chord(chroma: &[f32; 12], bass_pc: usize) -> (usize, &'static str) {
    let templates: &[(&str, &[usize])] = &[
        ("", &[0, 4, 7]),
        ("m", &[0, 3, 7]),
        ("7", &[0, 4, 7, 10]),
        ("m7", &[0, 3, 7, 10]),
        ("maj7", &[0, 4, 7, 11]),
        ("dim", &[0, 3, 6]),
    ];
    let norm: f32 = chroma.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-6);
    let mut best_score = -1.0f32;
    let mut best_root = 0usize;
    let mut best_name = "";
    for root in 0..12 {
        for &(suffix, ivs) in templates {
            let mut dot = 0.0f32;
            let t_norm = (ivs.len() as f32).sqrt();
            for &iv in ivs {
                dot += chroma[(root + iv) % 12];
            }
            let mut score = dot / (norm * t_norm);
            if root == bass_pc {
                score += 0.06;
            }
            if score > best_score {
                best_score = score;
                best_root = root;
                best_name = suffix;
            }
        }
    }
    (best_root, best_name)
}

fn main() {
    let path = common::input(1, "music.wav");
    let clip = decode::load(&path).expect("gagal membaca file musik");
    let rate = clip.sample_rate as f32;
    let len = clip.len();
    let mono: Vec<f32> = if clip.channels.len() > 1 {
        (0..len)
            .map(|i| 0.5 * (clip.channels[0][i] + clip.channels[1][i]))
            .collect()
    } else {
        clip.channels[0].clone()
    };

    // Analisa exact beat grid dengan BPM 60.0..85.0 (step 0.2) memakai flux energi low-band (kick)
    let hop = (rate * 0.01) as usize; // 10 ms
    let env_rate = rate / hop as f32;
    let frames = len / hop;
    let mut lp = 0.0f32;
    let mut energy = Vec::with_capacity(frames);
    for f in 0..frames {
        let s = f * hop;
        let e = (s + hop).min(len);
        let mut sum = 0.0f32;
        for &x in &mono[s..e] {
            lp += 0.03 * (x - lp); // ~200 Hz low-pass untuk kick/bass
            sum += lp * lp;
        }
        energy.push((sum / (e - s).max(1) as f32).sqrt());
    }
    let mut flux = vec![0.0f32; frames];
    for i in 1..frames {
        flux[i] = (energy[i] - energy[i - 1]).max(0.0);
    }

    // Uji pulse score (beat phase + bpm)
    let mut best_bpm = 74.0f32;
    let mut best_score = 0.0f64;
    let mut cands = Vec::new();
    for bpm_10 in 580..=1550 {
        let bpm = bpm_10 as f32 / 10.0;
        let period = env_rate * 60.0 / bpm;
        let mut max_phase = 0.0f64;
        for phase in (0..period.round() as usize).step_by(2) {
            let mut sc = 0.0f64;
            let mut t = phase as f32;
            while (t as usize) < frames {
                let idx = t as usize;
                let w = flux[idx]
                    + if idx > 0 { 0.5 * flux[idx - 1] } else { 0.0 }
                    + if idx + 1 < frames {
                        0.5 * flux[idx + 1]
                    } else {
                        0.0
                    };
                sc += w as f64;
                t += period;
            }
            if sc > max_phase {
                max_phase = sc;
            }
        }
        // Normalisasi dengan jumlah beat (agar BPM tinggi tidak otomatis menang)
        let beats = frames as f64 / period as f64;
        let norm_sc = max_phase / beats.max(1.0);
        cands.push((norm_sc, bpm));
        if norm_sc > best_score {
            best_score = norm_sc;
            best_bpm = bpm;
        }
    }
    cands.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
    println!("=== Top 10 Kick-Beat BPM (Normalized) ===");
    let mut shown = Vec::new();
    for (sc, bpm) in &cands {
        if shown.iter().all(|b: &f32| (b - bpm).abs() >= 2.0) {
            println!("  {:5.1} BPM  (skor: {:.6})", bpm, sc);
            shown.push(*bpm);
            if shown.len() >= 10 {
                break;
            }
        }
    }

    // Check exact phase for best BPM in 68..82 or 120..126 or 144..152
    let target_bpm = if (118.0..=126.0).contains(&best_bpm) {
        best_bpm
    } else if best_bpm > 140.0 {
        best_bpm * 0.5
    } else {
        best_bpm
    };
    let bar_secs = 4.0 * 60.0 / target_bpm;
    println!(
        "Target BPM terpilih: {:.1} (1 bar = {:.3}s)",
        target_bpm, bar_secs
    );

    // Cek perubahan chord tepat tiap 2 detik (memudahkan lihat siklus bar asli)
    let win = (rate * 2.0) as usize;
    let total_steps = len / win;
    let mut prev_label = String::new();
    let mut line = String::new();
    println!("\n=== Perubahan Chord tiap 2s ===");
    for k in 0..total_steps.min(102) {
        let s0 = k * win;
        let s1 = (s0 + win).min(len);
        let seg = &mono[s0..s1];
        let rms = (seg.iter().map(|x| x * x).sum::<f32>() / seg.len() as f32).sqrt();
        let bass_c = segment_chroma(seg, rate, 33, 52);
        let bass_pc = bass_c
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .map_or(0, |x| x.0);
        let harm_c = segment_chroma(seg, rate, 48, 71);
        let (r, suf) = best_chord(&harm_c, bass_pc);
        let label = if r == bass_pc {
            format!("{}{}", NAMES[r], suf)
        } else {
            format!("{}{}/{}", NAMES[r], suf, NAMES[bass_pc])
        };
        if label != prev_label || k % 4 == 0 {
            if !line.is_empty() && k % 4 == 0 {
                println!("{line}");
                line.clear();
            }
            line.push_str(&format!("{:3}s:{:<9}({:.2}) ", k * 2, label, rms));
            prev_label = label;
        }
    }
    if !line.is_empty() {
        println!("{line}");
    }
}
