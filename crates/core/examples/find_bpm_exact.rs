mod common;

use daw_core::decode;

fn low_flux(mono: &[f32], _rate: f32, hop: usize) -> Vec<f32> {
    let frames = mono.len() / hop;
    let mut lp = 0.0f32;
    let mut energy = Vec::with_capacity(frames);
    for f in 0..frames {
        let s = f * hop;
        let e = (s + hop).min(mono.len());
        let mut sum = 0.0f32;
        for &x in &mono[s..e] {
            lp += 0.03 * (x - lp);
            sum += lp * lp;
        }
        energy.push((sum / (e - s).max(1) as f32).sqrt());
    }
    let mut flux = vec![0.0f32; frames];
    for i in 1..frames {
        flux[i] = (energy[i] - energy[i - 1]).max(0.0);
    }
    flux
}

fn best_fit(
    flux: &[f32],
    env_rate: f32,
    start_frame: usize,
    end_frame: usize,
    bpm_min: f32,
    bpm_max: f32,
    step: f32,
) -> (f32, f32, f64) {
    let mut best = (bpm_min, 0.0f32, -1.0f64);
    let mut bpm = bpm_min;
    while bpm <= bpm_max + 1e-6 {
        let period = env_rate * 60.0 / bpm;
        let max_p = period.round() as usize;
        for phase in 0..max_p {
            let mut sc = 0.0f64;
            let mut count = 0usize;
            let mut t = start_frame as f32 + phase as f32;
            while (t as usize) < end_frame {
                let idx = t as usize;
                let w = flux[idx]
                    + if idx > start_frame {
                        0.5 * flux[idx - 1]
                    } else {
                        0.0
                    }
                    + if idx + 1 < end_frame {
                        0.5 * flux[idx + 1]
                    } else {
                        0.0
                    };
                sc += w as f64;
                count += 1;
                t += period;
            }
            let norm = sc / count.max(1) as f64;
            if norm > best.2 {
                best = (bpm, phase as f32 / env_rate, norm);
            }
        }
        bpm += step;
    }
    best
}

fn main() {
    let clip = decode::load(&common::input(1, "music.wav")).expect("gagal baca");
    let rate = clip.sample_rate as f32;
    let len = clip.len();
    let mono: Vec<f32> = if clip.channels.len() > 1 {
        (0..len)
            .map(|i| 0.5 * (clip.channels[0][i] + clip.channels[1][i]))
            .collect()
    } else {
        clip.channels[0].clone()
    };

    let hop = (rate * 0.005) as usize; // 5 ms resolution!
    let env_rate = rate / hop as f32;
    let flux = low_flux(&mono, rate, hop);
    let total = flux.len();

    let (bpm_all, phase_all, sc_all) = best_fit(&flux, env_rate, 0, total, 73.0, 76.0, 0.02);
    let (bpm_h1, phase_h1, _) = best_fit(&flux, env_rate, 0, total / 2, 73.0, 76.0, 0.05);
    let (bpm_h2, phase_h2, _) = best_fit(&flux, env_rate, total / 2, total, 73.0, 76.0, 0.05);

    println!("=== Precision Beat Grid (5 ms resolution) ===");
    println!(
        "Full song : {:.3} BPM | phase: {:.3}s | score: {:.6}",
        bpm_all, phase_all, sc_all
    );
    println!("Half 1    : {:.3} BPM | phase: {:.3}s", bpm_h1, phase_h1);
    println!("Half 2    : {:.3} BPM | phase: {:.3}s", bpm_h2, phase_h2);

    // Cari downbeat pertama dekat 0..3.5s
    let beat_s = 60.0 / bpm_all;
    println!("\nBeat grid awal (dalam detik): ");
    for k in 0..8 {
        println!("  Beat {:2} = {:.3}s", k, phase_all + k as f32 * beat_s);
    }

    // Cek selisih antara 74.50 vs bpm_all di akhir lagu (200s)
    let drift_745 = (200.0 / (60.0 / 74.5) - 200.0 / beat_s) * beat_s;
    println!(
        "\nDrift 74.50 vs {:.3} BPM di t=200s: {:.3}s ({:.1} ms)",
        bpm_all,
        drift_745,
        drift_745 * 1000.0
    );
}
