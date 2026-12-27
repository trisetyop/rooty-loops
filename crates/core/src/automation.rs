//! Automasi sepanjang lagu: titik-titik yang dihubungkan garis lurus.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Target {
    /// Volume track mixer (0 = master).
    Volume(usize),
    Pan(usize),
    DelayMix(usize),
    ReverbMix(usize),
    /// Cutoff synth pada channel.
    Cutoff(usize),
}

impl Target {
    /// Ubah nilai ternormalisasi 0..=1 ke nilai asli parameter.
    pub fn scale(self, x: f32) -> f32 {
        match self {
            Target::Volume(_) => x * 1.25,
            Target::Pan(_) => x * 2.0 - 1.0,
            Target::DelayMix(_) | Target::ReverbMix(_) => x,
            // Skala logaritmik 50 Hz - 18 kHz, sesuai pendengaran.
            Target::Cutoff(_) => 50.0 * 360f32.powf(x),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Point {
    /// Posisi dalam step 1/16 dari awal lagu.
    pub step: usize,
    /// 0..=1
    pub value: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Automation {
    pub target: Target,
    /// Urut menurut `step`, tanpa step ganda.
    pub points: Vec<Point>,
}

impl Automation {
    /// Nilai ternormalisasi di posisi `step`; `None` bila belum ada titik.
    pub fn value_at(&self, step: f64) -> Option<f32> {
        let after = self.points.partition_point(|p| p.step as f64 <= step);
        let previous = after.checked_sub(1).map(|i| self.points[i]);
        match (previous, self.points.get(after)) {
            (Some(a), Some(b)) => {
                let t = (step - a.step as f64) / (b.step - a.step) as f64;
                Some(a.value + (b.value - a.value) * t as f32)
            }
            (Some(p), None) => Some(p.value),
            (None, Some(p)) => Some(p.value),
            (None, None) => None,
        }
    }

    /// Tambah titik, mengganti titik di step yang sama. Mengembalikan indeksnya.
    pub fn set(&mut self, point: Point) -> usize {
        match self.points.binary_search_by_key(&point.step, |p| p.step) {
            Ok(i) => {
                self.points[i] = point;
                i
            }
            Err(i) => {
                self.points.insert(i, point);
                i
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolates_between_sorted_points() {
        let mut a = Automation {
            target: Target::Volume(0),
            points: Vec::new(),
        };
        assert_eq!(a.value_at(0.0), None);
        a.set(Point {
            step: 16,
            value: 1.0,
        });
        a.set(Point {
            step: 0,
            value: 0.0,
        });
        a.set(Point {
            step: 16,
            value: 0.8,
        });
        assert_eq!(a.points.len(), 2);
        assert_eq!(a.value_at(8.0), Some(0.4));
        assert_eq!(a.value_at(99.0), Some(0.8));
    }
}
