use std::path::Path;

use hound::{SampleFormat, WavSpec, WavWriter};

use crate::Clip;

/// Simpan sebagai WAV 32-bit float (tanpa kehilangan presisi).
pub fn save(path: &Path, clip: &Clip) -> Result<(), hound::Error> {
    let spec = WavSpec {
        channels: clip.channels.len() as u16,
        sample_rate: clip.sample_rate,
        bits_per_sample: 32,
        sample_format: SampleFormat::Float,
    };
    let mut writer = WavWriter::create(path, spec)?;
    for i in 0..clip.len() {
        for c in &clip.channels {
            writer.write_sample(c[i])?;
        }
    }
    writer.finalize()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let path = std::env::temp_dir().join(format!("daw-core-{}.wav", std::process::id()));
        let clip = Clip::new(44_100, vec![vec![0.0, 0.5, -0.5], vec![1.0, -1.0, 0.25]]);
        save(&path, &clip).unwrap();
        assert_eq!(crate::decode::load(&path).unwrap(), clip);
        std::fs::remove_file(path).unwrap();
    }
}
