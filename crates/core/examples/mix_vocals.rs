mod common;

use std::path::Path;
use std::sync::Arc;

use daw_core::mixer::{Fx, Strip, Track};
use daw_core::plugin::Slot;
use daw_core::{Clip, decode, file, resample, wav};

fn stats(name: &str, clip: &Clip) -> (usize, usize) {
    let mut peak = 0.0f32;
    let mut sum_sq = 0.0f64;
    let mut total = 0usize;
    let mut first_active: Option<usize> = None;
    let mut last_active: usize = 0;
    let frames = clip.len();
    for i in 0..frames {
        let mut frame_abs = 0.0f32;
        for ch in &clip.channels {
            let s = ch[i];
            let a = s.abs();
            peak = peak.max(a);
            frame_abs = frame_abs.max(a);
            sum_sq += (s as f64) * (s as f64);
            total += 1;
        }
        if frame_abs > 0.015 {
            if first_active.is_none() {
                first_active = Some(i);
            }
            last_active = i;
        }
    }
    let rms = (sum_sq / total.max(1) as f64).sqrt() as f32;
    let to_db = |x: f32| if x > 1e-9 { 20.0 * x.log10() } else { -120.0 };
    let secs = frames as f32 / clip.sample_rate as f32;
    let start_s = first_active.unwrap_or(0) as f32 / clip.sample_rate as f32;
    let end_s = last_active as f32 / clip.sample_rate as f32;
    println!(
        "[{name}] {:.2}s | {} Hz | {} ch | Peak: {:.2} dBFS | RMS: {:.2} dBFS | Active: {:.2}s..{:.2}s",
        secs,
        clip.sample_rate,
        clip.channels.len(),
        to_db(peak),
        to_db(rms),
        start_s,
        end_s
    );
    (first_active.unwrap_or(0), last_active)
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

/// Susun ulang instrumental agar mencakup seluruh durasi vokal aktif secara mulus:
/// Intro (0..4 bar) -> looping bagian tengah (4..36 bar) secukupnya -> Ending (36..40 bar).
fn extend_instrumental(inst: &[Vec<f32>; 2], rate: u32, needed_len: usize) -> [Vec<f32>; 2] {
    let bar_frames = (16.0 * (60.0 / 76.0) / 4.0) * rate as f32; // ~3.1579s per bar
    let intro_end = (4.0 * bar_frames) as usize; // 4 bar (~12.63s)
    let body_end = ((32.0 * bar_frames) as usize).min(inst[0].len()); // 32 bar (~101.05s)
    let ending_start = ((32.0 * bar_frames) as usize).min(inst[0].len());
    let ending_len = inst[0].len().saturating_sub(ending_start);
    let body_len = body_end.saturating_sub(intro_end);
    let xfade = (rate as usize) / 2; // 0.5s crossfade halus

    let mut out_l = inst[0][..intro_end.min(inst[0].len())].to_vec();
    let mut out_r = inst[1][..intro_end.min(inst[1].len())].to_vec();

    while out_l.len() + ending_len < needed_len && body_len > xfade {
        let start_pos = out_l.len();
        for i in 0..body_len {
            let mut l = inst[0][intro_end + i];
            let mut r = inst[1][intro_end + i];
            if i < xfade && start_pos >= xfade {
                let t = i as f32 / xfade as f32;
                let idx = start_pos - xfade + i;
                out_l[idx] = out_l[idx] * (1.0 - t) + l * t;
                out_r[idx] = out_r[idx] * (1.0 - t) + r * t;
                continue;
            }
            if i + xfade > body_len {
                let rem = (body_len - i) as f32 / xfade as f32;
                l *= rem.clamp(0.0, 1.0);
                r *= rem.clamp(0.0, 1.0);
            }
            out_l.push(l);
            out_r.push(r);
        }
    }

    // Tempelkan Outro + Ending asli dengan fade-out manis di akhir lagu
    let end_pos = out_l.len();
    for i in 0..ending_len {
        let l = inst[0][ending_start + i];
        let r = inst[1][ending_start + i];
        if i < xfade && end_pos >= xfade {
            let t = i as f32 / xfade as f32;
            let idx = end_pos - xfade + i;
            out_l[idx] = out_l[idx] * (1.0 - t) + l * t;
            out_r[idx] = out_r[idx] * (1.0 - t) + r * t;
            continue;
        }
        out_l.push(l);
        out_r.push(r);
    }

    [out_l, out_r]
}

fn main() {
    let rate = 48_000u32;
    let bpm = 76.0f32;
    let step_secs = (60.0 / bpm) / 4.0;
    let bar4_frames = (64.0 * step_secs * rate as f32) as usize; // ~12.63s (akhir Intro)

    let vocal_path = common::input(1, "vocals.wav");
    let raw_vocal = decode::load(&vocal_path).expect("gagal membaca file vokal");
    stats("Vocal Raw", &raw_vocal);

    let inst_path = Path::new("lofi_hujan_malam_master.wav");
    let raw_inst = decode::load(inst_path).expect("gagal membaca lofi_hujan_malam_master.wav");
    stats("Instrumental", &raw_inst);

    let full_vocal = to_48k_stereo(&raw_vocal, rate);
    let (v_start_48k, v_end_48k) = stats("Vocal 48k", &Clip::new(rate, full_vocal.to_vec()));

    // Pangkas keheningan panjang di depan & belakang vokal (sisakan 0.4s nafas di depan, 1.5s ekor di belakang)
    let lead_pad = (0.4 * rate as f32) as usize;
    let tail_pad = (1.5 * rate as f32) as usize;
    let trim_start = v_start_48k.saturating_sub(lead_pad);
    let trim_end = (v_end_48k + tail_pad).min(full_vocal[0].len());
    let mut vocal = [
        full_vocal[0][trim_start..trim_end].to_vec(),
        full_vocal[1][trim_start..trim_end].to_vec(),
    ];

    // Fade in/out sangat halus di ujung vokal agar tidak klik
    let v_fade = (0.15 * rate as f32) as usize;
    let vl = vocal[0].len();
    for i in 0..v_fade.min(vl / 2) {
        let g = i as f32 / v_fade as f32;
        vocal[0][i] *= g;
        vocal[1][i] *= g;
        vocal[0][vl - 1 - i] *= g;
        vocal[1][vl - 1 - i] *= g;
    }

    // Normalisasi vokal ke peak -5.5 dBFS sebelum masuk compressor
    let v_peak = vocal[0]
        .iter()
        .chain(&vocal[1])
        .fold(0.0f32, |m, &x| m.max(x.abs()));
    if v_peak > 1e-6 {
        let target = 10f32.powf(-5.5 / 20.0);
        let g = target / v_peak;
        for ch in &mut vocal {
            for s in ch {
                *s *= g;
            }
        }
    }

    // Vokal masuk tepat setelah Intro 4 bar (~12.63s)
    let vocal_offset = bar4_frames;
    let vocal_len = vocal[0].len();
    let needed_len = vocal_offset + vocal_len + (rate as usize * 6);

    let base_inst = to_48k_stereo(&raw_inst, rate);
    let inst = extend_instrumental(&base_inst, rate, needed_len);
    let out_len = inst[0]
        .len()
        .max(vocal_offset + vocal_len + (rate as usize * 4));
    println!(
        "Vokal dipangkas: {:.2}s..{:.2}s ({:.2}s aktif) | Instrumental diperpanjang jadi {:.2}s",
        trim_start as f32 / rate as f32,
        trim_end as f32 / rate as f32,
        vocal_len as f32 / rate as f32,
        out_len as f32 / rate as f32
    );

    // Strip Vokal (de-mud EQ + vocal compressor + subtle dotted-8th delay + airy hall reverb)
    let mut vocal_strip = Strip::new(rate as f32);
    let vocal_fx = Fx {
        eq_on: true,
        low_db: -5.5,
        mid_db: 2.4,
        mid_hz: 1900.0,
        high_db: 1.5,
        comp_on: true,
        threshold_db: -18.0,
        ratio: 3.5,
        attack_ms: 12.0,
        release_ms: 110.0,
        makeup_db: 5.0,
        delay_on: true,
        delay_steps: 3,
        feedback: 0.28,
        delay_mix: 0.14,
        reverb_on: true,
        size: 0.72,
        damp: 0.48,
        reverb_mix: 0.26,
    };
    vocal_strip.update(
        &Track {
            name: "Vocals".into(),
            fx: vocal_fx.clone(),
            ..Track::default()
        },
        step_secs,
    );

    // EQ Carving Instrumental agar vokal punya ruang bernafas di mid 1.5 kHz
    let mut inst_strip = Strip::new(rate as f32);
    inst_strip.update(
        &Track {
            name: "Inst".into(),
            fx: Fx {
                eq_on: true,
                low_db: 0.8,
                mid_db: -2.4,
                mid_hz: 1500.0,
                high_db: -1.0,
                ..Fx::default()
            },
            ..Track::default()
        },
        step_secs,
    );

    // Master Bus Glue Compression + Limiter
    let mut master_strip = Strip::new(rate as f32);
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
                makeup_db: 1.4,
                ..Fx::default()
            },
            ..Track::default()
        },
        step_secs,
    );

    // Sidechain ducking halus saat vokal menyanyi
    let mut env = 0.0f32;
    let att_c = (-1.0 / (0.020 * rate as f32)).exp();
    let rel_c = (-1.0 / (0.280 * rate as f32)).exp();

    let mut out_l = Vec::with_capacity(out_len);
    let mut out_r = Vec::with_capacity(out_len);
    let v_gain = 1.05f32;
    let i_gain = 0.88f32;
    let fade_start = out_len.saturating_sub(rate as usize * 3);

    for i in 0..out_len {
        let il = if i < inst[0].len() { inst[0][i] } else { 0.0 };
        let ir = if i < inst[1].len() { inst[1][i] } else { 0.0 };
        let i_frame = inst_strip.process([il, ir]);

        let (vl, vr) = if i >= vocal_offset && i < vocal_offset + vocal_len {
            let vi = i - vocal_offset;
            (vocal[0][vi], vocal[1][vi])
        } else {
            (0.0, 0.0)
        };
        let v_frame = vocal_strip.process([vl, vr]);

        let v_abs = v_frame[0].abs().max(v_frame[1].abs());
        if v_abs > env {
            env = att_c * env + (1.0 - att_c) * v_abs;
        } else {
            env = rel_c * env + (1.0 - rel_c) * v_abs;
        }
        let duck = (1.0 - (env * 0.45).min(0.24)).max(0.76);

        let sum = [
            i_frame[0] * i_gain * duck + v_frame[0] * v_gain,
            i_frame[1] * i_gain * duck + v_frame[1] * v_gain,
        ];
        let mut m = master_strip.process(sum);

        if i >= fade_start {
            let t = (out_len - i) as f32 / (rate as f32 * 3.0);
            let f = t.clamp(0.0, 1.0);
            m[0] *= f;
            m[1] *= f;
        }

        out_l.push(m[0]);
        out_r.push(m[1]);
    }

    let mixed = Clip::new(rate, vec![out_l, out_r]);
    let out_wav = Path::new("lofi_hujan_malam_with_vocals.wav");
    wav::save(out_wav, &mixed).expect("gagal menyimpan WAV hasil mix");
    stats("Final Mix + Vocals", &mixed);
    println!("Berhasil menyimpan {}", out_wav.display());

    // Simpan juga proyek VST3 .rdaw dengan channel Vocals terpasang di Insert 8!
    if let Ok(mut proj) = file::load(Path::new("lofi_hujan_malam_vst.rdaw")) {
        let vocal_clip = Clip::new(rate, vec![vocal[0].clone(), vocal[1].clone()]);
        let mut vc = daw_core::project::Channel::sampler("Vocals", vocal_clip);
        vc.volume = 0.94;
        vc.pan = 0.0;
        vc.route = 8; // Insert 8 khusus vokal
        let v_idx = proj.channels.len();
        proj.channels.push(vc);
        proj.mixer[8].name = "Vocals".into();
        proj.mixer[8].fx = Fx {
            eq_on: true,
            low_db: -5.5,
            mid_db: 2.4,
            mid_hz: 1900.0,
            high_db: 1.5,
            delay_on: true,
            delay_steps: 3,
            feedback: 0.28,
            delay_mix: 0.14,
            ..Fx::default()
        };
        // Pasang WetCompressor + DragonflyPlateReverb + CHOWTapeModel pada track Vocals!
        proj.mixer[8].plugins = vec![
            vst_slot(101, "WetCompressor"),
            vst_slot(102, "CHOWTapeModel"),
            vst_slot(103, "DragonflyPlateReverb"),
        ];
        for pat in &mut proj.patterns {
            pat.lanes.push(daw_core::project::Lane::default());
        }
        // Trigger vokal tepat di awal Verse 1 (Bar 4 = Pattern 1)
        if let Some(p) = proj.patterns.get_mut(1) {
            p.lanes[v_idx].add_note(daw_core::project::Note {
                start: 0,
                len: 64,
                pitch: 60,
                velocity: 108,
            });
        }
        let rdaw_out = Path::new("lofi_hujan_malam_with_vocals_vst.rdaw");
        file::save(rdaw_out, &proj).expect("gagal menyimpan .rdaw dengan vokal");
        println!("Berhasil menyimpan {}", rdaw_out.display());
    }
}
