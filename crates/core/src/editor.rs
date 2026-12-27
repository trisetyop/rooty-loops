//! Operasi edit dengan undo/redo.
use std::ops::Range;

use crate::resample::resample;
use crate::{Clip, Frames};

const HISTORY_LIMIT: usize = 100;

/// Satu perubahan: di posisi `at`, `removed` diganti dengan `inserted_len` frame.
/// Hanya bagian yang berubah yang disimpan, jadi hemat memori.
struct Change {
    at: usize,
    removed: Frames,
    inserted_len: usize,
}

pub struct Editor {
    clip: Clip,
    clipboard: Option<Clip>,
    undo: Vec<Change>,
    redo: Vec<Change>,
    revision: u64,
}

impl Editor {
    pub fn new(clip: Clip) -> Self {
        Self {
            clip,
            clipboard: None,
            undo: Vec::new(),
            redo: Vec::new(),
            revision: 0,
        }
    }

    pub fn clip(&self) -> &Clip {
        &self.clip
    }

    /// Ganti dokumen (buka file). Clipboard dipertahankan, riwayat dihapus.
    pub fn load(&mut self, clip: Clip) {
        self.clip = clip;
        self.revision += 1;
        self.undo.clear();
        self.redo.clear();
    }

    /// Naik setiap kali isi audio berubah; dipakai GUI untuk membuang cache.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn has_clipboard(&self) -> bool {
        self.clipboard.is_some()
    }

    pub fn copy(&mut self, sel: Range<usize>) {
        let sel = self.clip.clamp(sel);
        if !sel.is_empty() {
            let data = self.slice(sel);
            self.clipboard = Some(Clip::new(self.clip.sample_rate, data));
        }
    }

    pub fn cut(&mut self, sel: Range<usize>) {
        self.copy(sel.clone());
        self.delete(sel);
    }

    pub fn delete(&mut self, sel: Range<usize>) {
        let sel = self.clip.clamp(sel);
        if !sel.is_empty() {
            let empty = vec![Vec::new(); self.clip.channels.len()];
            self.replace(sel, empty);
        }
    }

    /// Ganti `sel` (boleh kosong = sisip di kursor) dengan isi clipboard.
    /// Mengembalikan rentang hasil tempel.
    pub fn paste(&mut self, sel: Range<usize>) -> Option<Range<usize>> {
        let source = self.clipboard.clone()?;
        Some(self.insert(sel, &source))
    }

    /// Sisipkan `source` menggantikan `sel`, disesuaikan ke format dokumen.
    /// Dokumen yang masih kosong dan baru mengikuti format `source`.
    pub fn insert(&mut self, sel: Range<usize>, source: &Clip) -> Range<usize> {
        if self.clip.is_empty() && self.undo.is_empty() && self.redo.is_empty() {
            self.clip = Clip::new(source.sample_rate, vec![Vec::new(); source.channels.len()]);
        }
        let sel = self.clip.clamp(sel);
        let data = adapt(source, self.clip.channels.len(), self.clip.sample_rate);
        let range = sel.start..sel.start + data[0].len();
        if !range.is_empty() || !sel.is_empty() {
            self.replace(sel, data);
        }
        range
    }

    /// Buang semua di luar seleksi.
    pub fn trim(&mut self, sel: Range<usize>) {
        let sel = self.clip.clamp(sel);
        if !sel.is_empty() {
            let data = self.slice(sel);
            self.replace(0..self.clip.len(), data);
        }
    }

    pub fn silence(&mut self, sel: Range<usize>) {
        self.process(sel, |c| c.fill(0.0));
    }

    pub fn reverse(&mut self, sel: Range<usize>) {
        self.process(sel, <[f32]>::reverse);
    }

    pub fn gain_db(&mut self, sel: Range<usize>, db: f32) {
        let g = 10f32.powf(db / 20.0);
        self.process(sel, |c| c.iter_mut().for_each(|s| *s *= g));
    }

    pub fn fade_in(&mut self, sel: Range<usize>) {
        self.process(sel, |c| {
            let last = c.len().saturating_sub(1).max(1) as f32;
            c.iter_mut()
                .enumerate()
                .for_each(|(i, s)| *s *= i as f32 / last);
        });
    }

    pub fn fade_out(&mut self, sel: Range<usize>) {
        self.process(sel, |c| {
            let last = c.len().saturating_sub(1).max(1) as f32;
            c.iter_mut()
                .rev()
                .enumerate()
                .for_each(|(i, s)| *s *= i as f32 / last);
        });
    }

    /// Naikkan puncak seleksi ke 0 dBFS, semua channel dengan gain yang sama.
    pub fn normalize(&mut self, sel: Range<usize>) {
        let sel = self.clip.clamp(sel);
        let peak = self
            .clip
            .channels
            .iter()
            .flat_map(|c| &c[sel.clone()])
            .fold(0f32, |m, s| m.max(s.abs()));
        if peak > 0.0 {
            self.process(sel, |c| c.iter_mut().for_each(|s| *s /= peak));
        }
    }

    pub fn undo(&mut self) {
        if let Some(change) = self.undo.pop() {
            let inverse = apply(&mut self.clip, change);
            self.revision += 1;
            self.redo.push(inverse);
        }
    }

    pub fn redo(&mut self) {
        if let Some(change) = self.redo.pop() {
            let inverse = apply(&mut self.clip, change);
            self.revision += 1;
            self.undo.push(inverse);
        }
    }

    fn slice(&self, r: Range<usize>) -> Frames {
        self.clip
            .channels
            .iter()
            .map(|c| c[r.clone()].to_vec())
            .collect()
    }

    fn process(&mut self, sel: Range<usize>, f: impl Fn(&mut [f32])) {
        let sel = self.clip.clamp(sel);
        if !sel.is_empty() {
            let mut data = self.slice(sel.clone());
            data.iter_mut().for_each(|c| f(c));
            self.replace(sel, data);
        }
    }

    fn replace(&mut self, r: Range<usize>, data: Frames) {
        self.revision += 1;
        let inserted_len = data[0].len();
        let removed = self
            .clip
            .channels
            .iter_mut()
            .zip(data)
            .map(|(c, new)| c.splice(r.clone(), new).collect())
            .collect();
        if self.undo.len() == HISTORY_LIMIT {
            self.undo.remove(0);
        }
        self.undo.push(Change {
            at: r.start,
            removed,
            inserted_len,
        });
        self.redo.clear();
    }
}

fn apply(clip: &mut Clip, change: Change) -> Change {
    let range = change.at..change.at + change.inserted_len;
    let inserted_len = change.removed[0].len();
    let removed = clip
        .channels
        .iter_mut()
        .zip(change.removed)
        .map(|(c, old)| c.splice(range.clone(), old).collect())
        .collect();
    Change {
        at: change.at,
        removed,
        inserted_len,
    }
}

/// Samakan jumlah channel dan sample rate sumber dengan tujuan.
fn adapt(src: &Clip, channels: usize, rate: u32) -> Frames {
    let n = src.channels.len();
    (0..channels)
        .map(|ch| {
            let data: Vec<f32> = if channels == 1 && n > 1 {
                (0..src.len())
                    .map(|i| src.channels.iter().map(|c| c[i]).sum::<f32>() / n as f32)
                    .collect()
            } else {
                src.channels[ch.min(n - 1)].clone()
            };
            resample(&data, src.sample_rate, rate)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ed(v: &[f32]) -> Editor {
        Editor::new(Clip::new(48_000, vec![v.to_vec()]))
    }

    fn data(e: &Editor) -> &[f32] {
        &e.clip().channels[0]
    }

    #[test]
    fn cut_paste_undo_redo() {
        let mut e = ed(&[1.0, 2.0, 3.0, 4.0]);
        e.cut(1..3);
        assert_eq!(data(&e), [1.0, 4.0]);
        assert_eq!(e.paste(2..2), Some(2..4));
        assert_eq!(data(&e), [1.0, 4.0, 2.0, 3.0]);
        e.undo();
        e.undo();
        assert_eq!(data(&e), [1.0, 2.0, 3.0, 4.0]);
        e.redo();
        e.redo();
        assert_eq!(data(&e), [1.0, 4.0, 2.0, 3.0]);
    }

    #[test]
    fn trim_reverse_fade_normalize() {
        let mut e = ed(&[0.1, 0.5, 0.5, 0.25, 0.9]);
        e.trim(1..4);
        assert_eq!(data(&e), [0.5, 0.5, 0.25]);
        e.reverse(0..3);
        assert_eq!(data(&e), [0.25, 0.5, 0.5]);
        e.normalize(0..3);
        assert_eq!(data(&e), [0.5, 1.0, 1.0]);
        e.fade_in(0..3);
        assert_eq!(data(&e), [0.0, 0.5, 1.0]);
        e.fade_out(0..3);
        assert_eq!(data(&e), [0.0, 0.25, 0.0]);
    }

    #[test]
    fn out_of_range_is_safe() {
        let mut e = ed(&[1.0, 2.0]);
        e.delete(5..9);
        e.silence(1..99);
        assert_eq!(data(&e), [1.0, 0.0]);
        e.delete(0..2);
        assert!(e.clip().is_empty());
        e.normalize(0..0);
        e.undo();
        assert_eq!(data(&e), [1.0, 0.0]);
    }

    #[test]
    fn paste_converts_channels_and_rate() {
        let mut e = Editor::new(Clip::new(24_000, vec![vec![0.2; 100], vec![0.4; 100]]));
        e.copy(0..100);
        e.load(Clip::new(48_000, vec![vec![0.0]]));
        e.paste(0..0);
        assert_eq!(e.clip().len(), 201);
        assert!((data(&e)[100] - 0.3).abs() < 1e-3);
    }

    #[test]
    fn empty_document_adopts_recording_format() {
        let mut e = Editor::new(Clip::new(48_000, vec![vec![]]));
        let take = Clip::new(44_100, vec![vec![0.5; 10], vec![0.5; 10]]);
        assert_eq!(e.insert(0..0, &take), 0..10);
        assert_eq!(e.clip(), &take);
        e.undo();
        assert!(e.clip().is_empty());
        e.redo();
        assert_eq!(e.clip(), &take);
    }
}
