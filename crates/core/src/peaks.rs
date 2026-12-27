//! Ringkasan min/max per blok, agar menggambar file panjang tetap ringan.
use std::ops::Range;

const BLOCK: usize = 256;

pub struct Peaks {
    channels: Vec<Vec<(f32, f32)>>,
}

impl Peaks {
    pub fn new(channels: &[Vec<f32>]) -> Self {
        let channels = channels
            .iter()
            .map(|c| c.chunks(BLOCK).map(min_max).collect())
            .collect();
        Self { channels }
    }

    /// Min/max rentang `r` pada channel `ch`. Rentang lebar dibulatkan ke blok.
    pub fn range(&self, ch: usize, data: &[f32], r: Range<usize>) -> (f32, f32) {
        if r.len() < BLOCK * 2 {
            return min_max(&data[r]);
        }
        self.channels[ch][r.start / BLOCK..r.end.div_ceil(BLOCK)]
            .iter()
            .fold((f32::MAX, f32::MIN), |(l, h), &(a, b)| (l.min(a), h.max(b)))
    }
}

fn min_max(data: &[f32]) -> (f32, f32) {
    data.iter()
        .fold((f32::MAX, f32::MIN), |(l, h), &s| (l.min(s), h.max(s)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_spike_in_long_and_short_ranges() {
        let mut data = vec![0.0; 10_000];
        data[5000] = 0.9;
        data[9999] = -0.7;
        let p = Peaks::new(std::slice::from_ref(&data));
        assert_eq!(p.range(0, &data, 0..10_000), (-0.7, 0.9));
        assert_eq!(p.range(0, &data, 4990..5010), (0.0, 0.9));
        assert_eq!(p.range(0, &data, 0..1000), (0.0, 0.0));
    }
}
