//! Impor file audio (WAV, MP3, FLAC, OGG Vorbis) lewat symphonia.
use std::fs::File;
use std::path::Path;

use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

use crate::Clip;

pub const EXTENSIONS: &[&str] = &["wav", "mp3", "flac", "ogg"];

/// Muat file audio. Hanya dua channel pertama yang diambil.
pub fn load(path: &Path) -> Result<Clip, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            stream,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| format!("format tidak dikenali: {e}"))?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or("tidak ada track audio")?;
    let track_id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or("parameter codec tidak ada")?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(|e| format!("codec tidak didukung: {e}"))?;

    let mut channels: Vec<Vec<f32>> = Vec::new();
    let mut rate = 0;
    let mut buf: Vec<f32> = Vec::new();
    while let Some(packet) = format.next_packet().map_err(|e| e.to_string())? {
        if packet.track_id != track_id {
            continue;
        }
        let audio = match decoder.decode(&packet) {
            Ok(audio) => audio,
            // Paket rusak dilewati.
            Err(Error::DecodeError(_)) => continue,
            Err(e) => return Err(e.to_string()),
        };
        let n = audio.spec().channels().count();
        if channels.is_empty() {
            rate = audio.spec().rate();
            channels = vec![Vec::new(); n.clamp(1, 2)];
        }
        audio.copy_to_vec_interleaved(&mut buf);
        for frame in buf.chunks_exact(n) {
            for (c, out) in channels.iter_mut().enumerate() {
                out.push(frame[c.min(n - 1)]);
            }
        }
    }
    if channels.is_empty() {
        return Err("file tidak berisi audio".into());
    }
    Ok(Clip::new(rate, channels))
}
