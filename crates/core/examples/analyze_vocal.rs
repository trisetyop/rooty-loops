mod common;

use std::f32::consts::TAU;

use daw_core::decode;

const NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

fn freq_to_midi(f: f32) -> f32 {
    69.0 + 12.0 * (f / 440.0).log2()
}

/// Deteksi pitch dasar (fundamental) per frame memakai Normalized Square Difference / Autocorrelation.
fn detect_pitch(frame: &[f32], rate: f32) -> Option<(f32, f32)> {
    let n = frame.len();
    let energy: f32 = frame.iter().map(|x| x * x).sum();
    let rms = (energy / n as f32).sqrt();
    if rms < 0.015 {
        return None;
    }
    // Rentang suara vokal: ~95 Hz (G2) sampai ~700 Hz (F5)
    let min_lag = (rate / 700.0) as usize;
    let max_lag = (rate / 95.0).min((n / 2) as f32) as usize;
    if max_lag <= min_lag + 2 {
        return None;
    }
    let mut best_lag = 0usize;
    let mut best_r = 0.0f32;
    let mut r0 = 0.0f32;
    for &x in &frame[..n - max_lag] {
        r0 += x * x;
    }
    if r0 < 1e-6 {
        return None;
    }
    // Cari puncak korelasi pertama yang cukup tinggi di atas ambang.
    let mut corrs = vec![0.0f32; max_lag + 1];
    for lag in min_lag..=max_lag {
        let mut num = 0.0f32;
        let mut den = 0.0f32;
        for i in 0..n - max_lag {
            let a = frame[i];
            let b = frame[i + lag];
            num += a * b;
            den += b * b;
        }
        let norm = (r0 * den).sqrt();
        let r = if norm > 1e-9 { num / norm } else { 0.0 };
        corrs[lag] = r;
        if r > best_r {
            best_r = r;
            best_lag = lag;
        }
    }
    // Pilih puncak lokal pertama yang >= 0.88 * best_r (mengurangi octave error).
    let thresh = best_r * 0.88;
    let mut chosen = best_lag;
    for lag in (min_lag + 1)..max_lag {
        if corrs[lag] >= thresh && corrs[lag] >= corrs[lag - 1] && corrs[lag] >= corrs[lag + 1] {
            chosen = lag;
            break;
        }
    }
    if best_r < 0.55 || chosen == 0 {
        return None;
    }
    // Interpolasi parabola untuk akurasi sub-sample.
    let y1 = corrs[chosen - 1];
    let y2 = corrs[chosen];
    let y3 = corrs[chosen + 1];
    let denom = 2.0 * (2.0 * y2 - y1 - y3);
    let shift = if denom.abs() > 1e-6 {
        (y1 - y3) / denom
    } else {
        0.0
    };
    let freq = rate / (chosen as f32 + shift.clamp(-0.5, 0.5));
    Some((freq, best_r))
}

/// Korelasi profil chroma terhadap 24 tangga nada Mayor & Minor (Krumhansl-Schmuckler).
fn detect_key(chroma: &[f64; 12]) {
    const MAJOR: [f64; 12] = [
        6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
    ];
    const MINOR: [f64; 12] = [
        6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
    ];
    let corr = |profile: &[f64; 12], root: usize| -> f64 {
        let mut num = 0.0;
        let mut da = 0.0;
        let mut db = 0.0;
        let ma: f64 = chroma.iter().sum::<f64>() / 12.0;
        let mb: f64 = profile.iter().sum::<f64>() / 12.0;
        for i in 0..12 {
            let a = chroma[(i + root) % 12] - ma;
            let b = profile[i] - mb;
            num += a * b;
            da += a * a;
            db += b * b;
        }
        num / (da * db).sqrt().max(1e-9)
    };
    let mut scores = Vec::new();
    for (root, name) in NAMES.iter().enumerate() {
        scores.push((corr(&MAJOR, root), format!("{name} Major")));
        scores.push((corr(&MINOR, root), format!("{name} Minor")));
    }
    scores.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
    println!("\n=== Top 6 Perkiraan Tangga Nada (Key) ===");
    for (s, label) in scores.iter().take(6) {
        println!("  {:<12} skor: {:.3}", label, s);
    }
}

/// Deteksi tempo (BPM) dari autokorelasi onset envelope.
fn detect_bpm(mono: &[f32], rate: f32) {
    let hop = (rate * 0.01) as usize; // 10 ms per frame = 100 Hz envelope
    let env_rate = rate / hop as f32;
    let frames = mono.len() / hop;
    let mut rms = Vec::with_capacity(frames);
    for f in 0..frames {
        let start = f * hop;
        let end = (start + hop).min(mono.len());
        let e: f32 = mono[start..end].iter().map(|x| x * x).sum();
        rms.push((e / (end - start).max(1) as f32).sqrt());
    }
    // Onset strength = selisih energi positif (rectified derivative).
    let mut onset = vec![0.0f32; frames];
    for i in 1..frames {
        onset[i] = (rms[i] - rms[i - 1]).max(0.0);
    }
    // Normalisasi & kurangi rata-rata.
    let mean: f32 = onset.iter().sum::<f32>() / onset.len().max(1) as f32;
    for x in &mut onset {
        *x -= mean;
    }

    let mut candidates = Vec::new();
    for bpm_10 in 600..=1500 {
        let bpm = bpm_10 as f32 / 10.0;
        let lag = (env_rate * 60.0 / bpm).round() as usize;
        if lag >= onset.len() / 2 {
            continue;
        }
        let mut s = 0.0f64;
        // Bobot untuk beat 1x, 2x, 4x agar lebih mantap.
        for &mult in &[1usize, 2, 4] {
            let l = lag * mult;
            if l < onset.len() {
                let mut num = 0.0f64;
                let count = onset.len() - l;
                for i in 0..count {
                    num += (onset[i] as f64) * (onset[i + l] as f64);
                }
                s += (num / count as f64) / mult as f64;
            }
        }
        candidates.push((s, bpm));
    }
    candidates.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
    println!("\n=== Top 10 Perkiraan Tempo (BPM) ===");
    let mut shown = Vec::new();
    for (score, bpm) in &candidates {
        if shown.iter().all(|b: &f32| (b - bpm).abs() >= 2.0) {
            println!("  {:5.1} BPM  (skor: {:.6})", bpm, score);
            shown.push(*bpm);
            if shown.len() >= 10 {
                break;
            }
        }
    }
    let _ = TAU;
}

fn main() {
    let path = common::input(1, "vocals.wav");
    let clip = decode::load(&path).expect("gagal membaca vocal");
    let rate = clip.sample_rate as f32;
    let len = clip.len();
    let mono: Vec<f32> = if clip.channels.len() > 1 {
        (0..len)
            .map(|i| 0.5 * (clip.channels[0][i] + clip.channels[1][i]))
            .collect()
    } else {
        clip.channels[0].clone()
    };

    println!(
        "File: {} | {:.2}s | {} Hz",
        path.display(),
        len as f32 / rate,
        clip.sample_rate
    );

    // 1. Pitch histogram (chroma) + profil melodi per segmen 4 detik
    let win = (rate * 0.046) as usize; // ~46 ms
    let hop = (rate * 0.023) as usize; // ~23 ms
    let mut chroma = [0.0f64; 12];
    let mut total_voiced = 0usize;
    let mut midi_sum = 0.0f64;

    let mut pos = 0usize;
    let mut sec_buckets: Vec<([f64; 12], f64, usize)> =
        vec![([0.0; 12], 0.0, 0); (len as f32 / rate / 4.0) as usize + 2];

    while pos + win <= len {
        let frame = &mono[pos..pos + win];
        if let Some((freq, conf)) = detect_pitch(frame, rate) {
            let midi = freq_to_midi(freq);
            let rounded = midi.round() as i32;
            let pc = rounded.rem_euclid(12) as usize;
            let w = conf as f64;
            chroma[pc] += w;
            midi_sum += midi as f64;
            total_voiced += 1;

            let sec = (pos as f32 / rate / 4.0) as usize;
            if let Some(b) = sec_buckets.get_mut(sec) {
                b.0[pc] += w;
                b.1 += midi as f64;
                b.2 += 1;
            }
        }
        pos += hop;
    }

    println!("Total frame bersuara (voiced): {total_voiced}");
    if total_voiced > 0 {
        println!(
            "Rata-rata nada vokal: MIDI {:.1} (~{})",
            midi_sum / total_voiced as f64,
            NAMES[(midi_sum / total_voiced as f64).round() as usize % 12]
        );
    }

    println!("\n=== Distribusi Nada (Chroma) ===");
    let max_c = chroma.iter().copied().fold(1.0f64, f64::max);
    for (i, &v) in chroma.iter().enumerate() {
        let bars = ((v / max_c) * 32.0).round() as usize;
        println!(
            "  {:<2} {:6.1}%  {}",
            NAMES[i],
            v / chroma.iter().sum::<f64>() * 100.0,
            "#".repeat(bars)
        );
    }

    detect_key(&chroma);
    detect_bpm(&mono, rate);

    println!("\n=== Peta Nada & Bagian Vokal (per 4 detik) ===");
    for (idx, (bc, msum, cnt)) in sec_buckets.iter().enumerate() {
        let t0 = idx * 4;
        let t1 = t0 + 4;
        if *cnt == 0 {
            continue;
        }
        let mut order: Vec<(usize, f64)> = bc.iter().copied().enumerate().collect();
        order.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
        let top: Vec<String> = order
            .iter()
            .take(3)
            .filter(|x| x.1 > 0.0)
            .map(|x| NAMES[x.0].to_string())
            .collect();
        let avg_midi = msum / *cnt as f64;
        println!(
            "  {:3}s-{:3}s | voiced:{:3} | avg_MIDI:{:4.1} | nada dominan: {}",
            t0,
            t1,
            cnt,
            avg_midi,
            top.join(" ")
        );
    }
}
