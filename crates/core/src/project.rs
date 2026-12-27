//! Proyek: daftar channel (instrumen) bersama, dan pattern yang menyimpan
//! step serta not untuk tiap channel.
use crate::plugin::{Slot, SlotId};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::automation::{Automation, Target};
use crate::mixer::{self, Track};
use crate::synth::Synth;
use crate::{Clip, drums};

pub const MAX_STEPS: usize = 64;
/// Nada dasar: dipakai step sequencer, dan nada asli sampel. FL menyebutnya C5.
pub const ROOT: u8 = 60;
/// Step per bar.
pub const BAR: usize = 16;
pub const TRACKS: usize = 8;
pub const MAX_BARS: usize = 512;

/// Satu pattern yang ditaruh di playlist.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Block {
    pub track: usize,
    pub bar: usize,
    pub pattern: usize,
}

#[derive(Clone)]
pub enum Instrument {
    Sampler(Arc<Clip>),
    Synth(Synth),
    Plugin(Slot),
}

#[derive(Clone)]
pub struct Channel {
    pub name: String,
    pub instrument: Instrument,
    /// 0..=1
    pub volume: f32,
    /// -1 (kiri) ..= 1 (kanan)
    pub pan: f32,
    /// Transpose dalam semitone.
    pub pitch: f32,
    pub mute: bool,
    pub solo: bool,
    /// Sampler: potong sampel saat not selesai (default: diputar sampai habis).
    pub cut: bool,
    /// Track mixer tujuan: 0 = master, 1.. = insert.
    pub route: usize,
}

impl Channel {
    pub fn new(name: impl Into<String>, instrument: Instrument) -> Self {
        Self {
            name: name.into(),
            instrument,
            volume: 0.8,
            pan: 0.0,
            pitch: 0.0,
            mute: false,
            solo: false,
            cut: false,
            route: 0,
        }
    }

    pub fn sampler(name: impl Into<String>, clip: Clip) -> Self {
        Self::new(name, Instrument::Sampler(Arc::new(clip)))
    }
}

/// Posisi dan panjang dalam step 1/16.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub start: usize,
    pub len: usize,
    pub pitch: u8,
    /// 1..=127; 100 = keras normal.
    #[serde(default = "default_velocity")]
    pub velocity: u8,
}

pub const VELOCITY: u8 = 100;

fn default_velocity() -> u8 {
    VELOCITY
}

/// Isi satu channel di dalam satu pattern. Bila ada not, step diabaikan.
#[derive(Clone)]
pub struct Lane {
    pub steps: [bool; MAX_STEPS],
    pub notes: Vec<Note>,
}

impl Default for Lane {
    fn default() -> Self {
        Self {
            steps: [false; MAX_STEPS],
            notes: Vec::new(),
        }
    }
}

impl Lane {
    pub fn note_at(&self, step: usize, pitch: u8) -> Option<usize> {
        self.notes
            .iter()
            .position(|n| n.pitch == pitch && (n.start..n.start + n.len).contains(&step))
    }

    /// Tambah not; not lain bernada sama yang bertumpuk digantikan.
    pub fn add_note(&mut self, note: Note) {
        self.notes.retain(|n| {
            n.pitch != note.pitch
                || n.start >= note.start + note.len
                || note.start >= n.start + n.len
        });
        self.notes.push(note);
    }

    /// Ubah step menjadi not, sebelum diedit di piano roll.
    /// `true` bila ada yang diubah.
    pub fn steps_to_notes(&mut self) -> bool {
        if !self.notes.is_empty() || !self.steps.contains(&true) {
            return false;
        }
        for start in (0..MAX_STEPS).filter(|&s| self.steps[s]) {
            self.notes.push(Note {
                start,
                len: 1,
                pitch: ROOT,
                velocity: VELOCITY,
            });
        }
        self.steps = [false; MAX_STEPS];
        true
    }

    /// Kebalikannya, bila semua not masih setara dengan step biasa.
    pub fn notes_to_steps(&mut self) {
        let plain = |n: &Note| n.len == 1 && n.pitch == ROOT && n.velocity == VELOCITY;
        if self.notes.iter().all(plain) {
            for n in std::mem::take(&mut self.notes) {
                self.steps[n.start] = true;
            }
        }
    }
}

#[derive(Clone)]
pub struct Pattern {
    pub name: String,
    /// Panjang dalam step.
    pub length: usize,
    /// Sejajar dengan `Project::channels`.
    pub lanes: Vec<Lane>,
}

#[derive(Clone)]
pub struct Project {
    pub bpm: f32,
    /// 0 = lurus, 0.5 = sangat berayun.
    pub swing: f32,
    /// Track mixer; indeks 0 = master.
    pub mixer: Vec<Track>,
    pub channels: Vec<Channel>,
    pub patterns: Vec<Pattern>,
    pub playlist: Vec<Block>,
    /// Berlaku saat memutar lagu (playlist).
    pub automation: Vec<Automation>,
    /// Pattern yang sedang diedit dan diputar.
    pub current: usize,
}

impl Project {
    /// Semua plugin yang dipakai: instrumen lalu insert mixer.
    pub fn slots(&self) -> impl Iterator<Item = &Slot> {
        let instruments = self.channels.iter().filter_map(|c| match &c.instrument {
            Instrument::Plugin(s) => Some(s),
            _ => None,
        });
        instruments.chain(self.mixer.iter().flat_map(|t| &t.plugins))
    }

    pub fn slots_mut(&mut self) -> impl Iterator<Item = &mut Slot> {
        let instruments = self
            .channels
            .iter_mut()
            .filter_map(|c| match &mut c.instrument {
                Instrument::Plugin(s) => Some(s),
                _ => None,
            });
        instruments.chain(self.mixer.iter_mut().flat_map(|t| &mut t.plugins))
    }

    /// Nomor yang belum dipakai untuk slot plugin baru.
    pub fn next_slot_id(&self) -> SlotId {
        self.slots().map(|s| s.id).max().unwrap_or(0) + 1
    }

    pub fn pattern(&self) -> &Pattern {
        &self.patterns[self.current]
    }

    pub fn add_channel(&mut self, channel: Channel) {
        self.channels.push(channel);
        for p in &mut self.patterns {
            p.lanes.push(Lane::default());
        }
    }

    pub fn remove_channel(&mut self, index: usize) {
        self.channels.remove(index);
        for p in &mut self.patterns {
            p.lanes.remove(index);
        }
        self.automation
            .retain(|a| a.target != Target::Cutoff(index));
        for a in &mut self.automation {
            if let Target::Cutoff(c) = &mut a.target
                && *c > index
            {
                *c -= 1;
            }
        }
    }

    pub fn add_pattern(&mut self) {
        let pattern = Pattern {
            name: format!("Pattern {}", self.patterns.len() + 1),
            length: self.pattern().length,
            lanes: vec![Lane::default(); self.channels.len()],
        };
        self.patterns.push(pattern);
        self.current = self.patterns.len() - 1;
    }

    pub fn duplicate_pattern(&mut self) {
        let mut copy = self.pattern().clone();
        copy.name = format!("Pattern {}", self.patterns.len() + 1);
        self.patterns.push(copy);
        self.current = self.patterns.len() - 1;
    }

    /// Pattern terakhir tidak bisa dihapus.
    pub fn remove_pattern(&mut self) {
        if self.patterns.len() > 1 {
            self.patterns.remove(self.current);
            let gone = self.current;
            self.playlist.retain(|b| b.pattern != gone);
            for b in &mut self.playlist {
                if b.pattern > gone {
                    b.pattern -= 1;
                }
            }
            self.current = self.current.min(self.patterns.len() - 1);
        }
    }

    /// Proyek baru: instrumen bawaan, satu pattern kosong, playlist kosong.
    pub fn empty() -> Self {
        let mut p = Self::demo();
        p.patterns.truncate(1);
        p.patterns[0].lanes = vec![Lane::default(); p.channels.len()];
        p.playlist.clear();
        p.automation.clear();
        p
    }

    /// Panjang blok dalam bar.
    pub fn bars(&self, pattern: usize) -> usize {
        self.patterns[pattern].length.div_ceil(BAR)
    }

    pub fn block_at(&self, track: usize, bar: usize) -> Option<usize> {
        self.playlist
            .iter()
            .position(|b| b.track == track && (b.bar..b.bar + self.bars(b.pattern)).contains(&bar))
    }

    /// Taruh pattern aktif; blok lain di track sama yang tertimpa dibuang.
    pub fn place(&mut self, track: usize, bar: usize) {
        let pattern = self.current;
        let end = bar + self.bars(pattern);
        if track >= TRACKS || end > MAX_BARS {
            return;
        }
        let keep: Vec<Block> = self
            .playlist
            .iter()
            .copied()
            .filter(|b| b.track != track || b.bar >= end || bar >= b.bar + self.bars(b.pattern))
            .collect();
        self.playlist = keep;
        self.playlist.push(Block {
            track,
            bar,
            pattern,
        });
    }

    /// Panjang lagu dalam step.
    pub fn song_steps(&self) -> usize {
        self.playlist
            .iter()
            .map(|b| (b.bar + self.bars(b.pattern)) * BAR)
            .max()
            .unwrap_or(0)
    }

    /// Pattern 1: beat dan bass. Pattern 2: ditambah melodi.
    pub fn demo() -> Self {
        let mut channels = vec![
            Channel::sampler("Kick", drums::kick()),
            Channel::sampler("Clap", drums::clap()),
            Channel::sampler("Hi-hat", drums::hat()),
            Channel::sampler("Snare", drums::snare()),
            Channel::new("Bass", Instrument::Synth(Synth::bass())),
            Channel::new("Lead", Instrument::Synth(Synth::lead())),
        ];
        for (c, route) in channels.iter_mut().zip([1, 1, 1, 1, 2, 3]) {
            c.route = route;
        }
        let mut mixer = mixer::default_tracks();
        mixer[0].volume = 0.7;
        for (track, name) in mixer[1..].iter_mut().zip(["Drum", "Bass", "Lead"]) {
            track.name = name.into();
        }
        mixer[2].fx.comp_on = true;
        mixer[3].fx.delay_on = true;
        mixer[3].fx.reverb_on = true;
        let mut lanes = vec![Lane::default(); channels.len()];
        for (lane, start, gap) in [(0, 0, 4), (1, 4, 8), (2, 2, 4)] {
            for s in (start..MAX_STEPS).step_by(gap) {
                lanes[lane].steps[s] = true;
            }
        }
        let notes = |list: &[(usize, usize, u8)]| -> Vec<Note> {
            list.iter()
                .map(|&(start, len, pitch)| Note {
                    start,
                    len,
                    pitch,
                    velocity: VELOCITY,
                })
                .collect()
        };
        lanes[4].notes = notes(&[
            (2, 2, 36),
            (6, 2, 36),
            (10, 2, 39),
            (14, 1, 43),
            (15, 1, 46),
        ]);
        let first = Pattern {
            name: "Pattern 1".into(),
            length: 16,
            lanes,
        };
        let mut second = first.clone();
        second.name = "Pattern 2".into();
        second.lanes[5].notes =
            notes(&[(0, 3, 72), (3, 3, 75), (6, 2, 79), (8, 4, 77), (12, 4, 74)]);
        let playlist = (0..8)
            .map(|bar| Block {
                track: 0,
                bar,
                pattern: usize::from(bar >= 4),
            })
            .collect();
        Self {
            playlist,
            automation: Vec::new(),
            bpm: 124.0,
            swing: 0.0,
            mixer,
            channels,
            patterns: vec![first, second],
            current: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_replace_overlaps_on_same_pitch_only() {
        let mut lane = Lane::default();
        let n = |start, len, pitch| Note {
            start,
            len,
            pitch,
            velocity: VELOCITY,
        };
        lane.add_note(n(0, 4, 60));
        lane.add_note(n(0, 4, 64));
        lane.add_note(n(4, 2, 60));
        lane.add_note(n(2, 3, 60));
        assert_eq!(lane.notes, [n(0, 4, 64), n(2, 3, 60)]);
        assert_eq!(lane.note_at(4, 60), Some(1));
        assert_eq!(lane.note_at(5, 60), None);
    }

    #[test]
    fn lanes_follow_channels_and_patterns() {
        let mut p = Project::demo();
        p.add_channel(Channel::new("x", Instrument::Synth(Synth::lead())));
        p.add_pattern();
        p.duplicate_pattern();
        assert!(p.patterns.iter().all(|q| q.lanes.len() == 7));
        p.remove_channel(0);
        assert!(p.patterns.iter().all(|q| q.lanes.len() == 6));
        for _ in 0..10 {
            p.remove_pattern();
        }
        assert_eq!((p.patterns.len(), p.current), (1, 0));
    }

    #[test]
    fn playlist_placement_and_pattern_removal() {
        let mut p = Project::demo();
        p.playlist.clear();
        p.patterns[1].length = 32;
        p.current = 1;
        p.place(0, 2);
        p.current = 0;
        p.place(0, 3); // menimpa bagian kedua blok 32 step
        assert_eq!(p.playlist.len(), 1);
        assert_eq!(p.song_steps(), 64);
        p.place(1, 0);
        p.current = 1;
        p.place(2, 8);
        p.current = 0;
        p.remove_pattern();
        assert_eq!(
            p.playlist,
            [Block {
                track: 2,
                bar: 8,
                pattern: 0
            }]
        );
    }

    #[test]
    fn steps_and_notes_round_trip() {
        let mut lane = Lane::default();
        lane.steps[3] = true;
        lane.steps[40] = true;
        assert!(lane.steps_to_notes());
        assert_eq!(lane.notes.len(), 2);
        assert!(!lane.steps[3]);
        lane.notes_to_steps();
        assert!(lane.steps[3] && lane.steps[40] && lane.notes.is_empty());
        lane.steps_to_notes();
        lane.notes[0].pitch = ROOT + 1;
        lane.notes_to_steps();
        assert_eq!(lane.notes.len(), 2);
    }
}
