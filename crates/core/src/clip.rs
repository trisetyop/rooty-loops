use std::ops::Range;

/// Data audio per channel (planar), sampel f32 pada rentang -1..1.
pub type Frames = Vec<Vec<f32>>;

#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub sample_rate: u32,
    pub channels: Frames,
}

impl Clip {
    pub fn new(sample_rate: u32, channels: Frames) -> Self {
        debug_assert!(!channels.is_empty());
        debug_assert!(channels.iter().all(|c| c.len() == channels[0].len()));
        Self {
            sample_rate,
            channels,
        }
    }

    pub fn len(&self) -> usize {
        self.channels.first().map_or(0, Vec::len)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Batasi rentang agar selalu valid untuk clip ini.
    pub fn clamp(&self, r: Range<usize>) -> Range<usize> {
        let end = r.end.min(self.len());
        r.start.min(end)..end
    }

    /// Nada uji stereo: arpeggio pendek, supaya editor bisa dicoba tanpa file.
    pub fn demo(sample_rate: u32) -> Self {
        let notes = [
            261.63_f32, 329.63, 392.00, 523.25, 392.00, 329.63, 261.63, 196.00,
        ];
        let note_len = sample_rate as usize / 4;
        let mut mono = Vec::with_capacity(note_len * notes.len());
        for f in notes {
            for i in 0..note_len {
                let t = i as f32 / sample_rate as f32;
                let attack = (i as f32 / (sample_rate as f32 * 0.005)).min(1.0);
                let env = attack * (-t * 12.0).exp();
                let w = std::f32::consts::TAU * f * t;
                mono.push((w.sin() + 0.3 * (2.0 * w).sin()) * env * 0.5);
            }
        }
        Self::new(sample_rate, vec![mono.clone(), mono])
    }
}
