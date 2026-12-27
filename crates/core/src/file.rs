//! File proyek `.rdaw`: magic, panjang header, header JSON, lalu data sampel
//! (f32 little-endian). Sampel disimpan di dalamnya, jadi cukup satu file.
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::Clip;
use crate::automation::{Automation, Point, Target};
use crate::mixer::{self, TRACK_COUNT, Track};
use crate::plugin::{MAX_INSERT_PLUGINS, Slot};
use crate::project::{
    BAR, Block, Channel, Instrument, Lane, MAX_BARS, MAX_STEPS, Note, Pattern, Project, TRACKS,
};
use crate::synth::Synth;

const MAGIC: &[u8; 6] = b"RDAW1\n";
const MAX_HEADER: u64 = 16 << 20;

#[derive(Serialize, Deserialize)]
struct Header {
    bpm: f32,
    swing: f32,
    /// Hanya ada di file tahap 5.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    master: Option<f32>,
    #[serde(default)]
    mixer: Vec<Track>,
    current: usize,
    channels: Vec<ChannelData>,
    patterns: Vec<PatternData>,
    playlist: Vec<Block>,
    #[serde(default)]
    automation: Vec<Automation>,
    /// Panjang state tiap slot plugin, urut seperti `Project::slots`.
    #[serde(default)]
    states: Vec<u64>,
}

#[derive(Serialize, Deserialize)]
struct ChannelData {
    name: String,
    volume: f32,
    pan: f32,
    pitch: f32,
    mute: bool,
    solo: bool,
    cut: bool,
    #[serde(default)]
    route: usize,
    instrument: InstrumentData,
}

#[derive(Serialize, Deserialize)]
enum InstrumentData {
    Synth(Synth),
    Plugin(Slot),
    Sampler {
        sample_rate: u32,
        channels: usize,
        frames: usize,
    },
}

#[derive(Serialize, Deserialize)]
struct PatternData {
    name: String,
    length: usize,
    lanes: Vec<LaneData>,
}

#[derive(Serialize, Deserialize)]
struct LaneData {
    steps: Vec<usize>,
    notes: Vec<Note>,
}

/// Tulis ke file sementara lalu ganti nama, agar proyek lama tidak rusak
/// bila penyimpanan gagal di tengah jalan.
pub fn save(path: &Path, project: &Project) -> Result<(), String> {
    let temp = path.with_extension("rdaw.tmp");
    write(&temp, project)
        .and_then(|()| std::fs::rename(&temp, path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&temp);
            e.to_string()
        })
}

fn write(path: &Path, p: &Project) -> std::io::Result<()> {
    let header = Header {
        bpm: p.bpm,
        swing: p.swing,
        master: None,
        mixer: p.mixer.clone(),
        current: p.current,
        playlist: p.playlist.clone(),
        automation: p.automation.clone(),
        states: p.slots().map(|s| s.state.len() as u64).collect(),
        channels: p
            .channels
            .iter()
            .map(|c| ChannelData {
                name: c.name.clone(),
                volume: c.volume,
                pan: c.pan,
                pitch: c.pitch,
                mute: c.mute,
                solo: c.solo,
                cut: c.cut,
                route: c.route,
                instrument: match &c.instrument {
                    Instrument::Synth(s) => InstrumentData::Synth(*s),
                    Instrument::Plugin(s) => InstrumentData::Plugin(s.clone()),
                    Instrument::Sampler(clip) => InstrumentData::Sampler {
                        sample_rate: clip.sample_rate,
                        channels: clip.channels.len(),
                        frames: clip.len(),
                    },
                },
            })
            .collect(),
        patterns: p
            .patterns
            .iter()
            .map(|q| PatternData {
                name: q.name.clone(),
                length: q.length,
                lanes: q
                    .lanes
                    .iter()
                    .map(|l| LaneData {
                        steps: (0..MAX_STEPS).filter(|&s| l.steps[s]).collect(),
                        notes: l.notes.clone(),
                    })
                    .collect(),
            })
            .collect(),
    };
    let json = serde_json::to_vec(&header)?;
    let mut out = BufWriter::new(File::create(path)?);
    out.write_all(MAGIC)?;
    out.write_all(&(json.len() as u64).to_le_bytes())?;
    out.write_all(&json)?;
    for c in &p.channels {
        if let Instrument::Sampler(clip) = &c.instrument {
            for s in clip.channels.iter().flatten() {
                out.write_all(&s.to_le_bytes())?;
            }
        }
    }
    for slot in p.slots() {
        out.write_all(&slot.state)?;
    }
    out.into_inner()?.sync_all()
}

/// Muat proyek. File dianggap tidak tepercaya: semua ukuran dan indeks diperiksa.
pub fn load(path: &Path) -> Result<Project, String> {
    let bad = || "file proyek rusak".to_string();
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut left = file.metadata().map_err(|e| e.to_string())?.len();
    let mut input = BufReader::new(file);
    let mut start = [0; 14];
    input.read_exact(&mut start).map_err(|_| bad())?;
    if &start[..6] != MAGIC {
        return Err("bukan file proyek Rooty Loops".into());
    }
    let size = u64::from_le_bytes(start[6..].try_into().unwrap());
    left = left.saturating_sub(start.len() as u64);
    if size > left.min(MAX_HEADER) {
        return Err(bad());
    }
    left -= size;
    let mut json = vec![0; size as usize];
    input.read_exact(&mut json).map_err(|_| bad())?;
    let h: Header = serde_json::from_slice(&json).map_err(|_| bad())?;

    let mut channels = Vec::new();
    for c in h.channels {
        let instrument = match c.instrument {
            InstrumentData::Synth(s) => Instrument::Synth(s),
            InstrumentData::Plugin(s) => Instrument::Plugin(s),
            InstrumentData::Sampler {
                sample_rate,
                channels: n,
                frames,
            } => {
                let bytes = (frames as u64)
                    .checked_mul(n as u64 * 4)
                    .filter(|&b| b <= left && (1..=2).contains(&n) && sample_rate > 0)
                    .ok_or_else(bad)?;
                left -= bytes;
                let mut data = Vec::with_capacity(n);
                for _ in 0..n {
                    let mut raw = vec![0; frames * 4];
                    input.read_exact(&mut raw).map_err(|_| bad())?;
                    let samples = raw.as_chunks::<4>().0.iter().map(|b| {
                        let x = f32::from_le_bytes(*b);
                        if x.is_finite() { x } else { 0.0 }
                    });
                    data.push(samples.collect());
                }
                Instrument::Sampler(Arc::new(Clip::new(sample_rate, data)))
            }
        };
        let mut channel = Channel::new(c.name, instrument);
        channel.volume = c.volume.clamp(0.0, 1.0);
        channel.pan = c.pan.clamp(-1.0, 1.0);
        channel.pitch = c.pitch.clamp(-24.0, 24.0);
        channel.mute = c.mute;
        channel.solo = c.solo;
        channel.cut = c.cut;
        channel.route = c.route.min(TRACK_COUNT - 1);
        channels.push(channel);
    }

    let mut patterns = Vec::new();
    for q in h.patterns {
        if q.lanes.len() != channels.len() || !(1..=MAX_STEPS).contains(&q.length) {
            return Err(bad());
        }
        let mut lanes = Vec::new();
        for l in q.lanes {
            let mut lane = Lane::default();
            for s in l.steps {
                *lane.steps.get_mut(s).ok_or_else(bad)? = true;
            }
            let valid = |n: &Note| {
                n.start < MAX_STEPS
                    && (1..=MAX_STEPS).contains(&n.len)
                    && n.pitch < 128
                    && (1..=127).contains(&n.velocity)
            };
            if !l.notes.iter().all(valid) {
                return Err(bad());
            }
            lane.notes = l.notes;
            lanes.push(lane);
        }
        patterns.push(Pattern {
            name: q.name,
            length: q.length,
            lanes,
        });
    }
    let valid = |b: &Block| b.track < TRACKS && b.bar < MAX_BARS && b.pattern < patterns.len();
    if patterns.is_empty() || !h.playlist.iter().all(valid) {
        return Err(bad());
    }
    let mut tracks = h.mixer;
    if tracks.is_empty() {
        tracks = mixer::default_tracks();
        tracks[0].volume = h.master.unwrap_or(0.6);
    } else if tracks.len() != TRACK_COUNT {
        return Err(bad());
    }
    tracks.iter_mut().for_each(Track::sanitize);
    let mut automation: Vec<Automation> = Vec::new();
    for a in h.automation {
        let exists = match a.target {
            Target::Cutoff(c) => c < channels.len(),
            Target::Volume(t) | Target::Pan(t) | Target::DelayMix(t) | Target::ReverbMix(t) => {
                t < TRACK_COUNT
            }
        };
        if !exists || a.points.len() > MAX_BARS * BAR {
            return Err(bad());
        }
        let mut clean = Automation {
            target: a.target,
            points: Vec::new(),
        };
        for p in a.points {
            if p.step > MAX_BARS * BAR || !p.value.is_finite() {
                return Err(bad());
            }
            clean.set(Point {
                value: p.value.clamp(0.0, 1.0),
                ..p
            });
        }
        automation.push(clean);
    }
    let mut project = Project {
        bpm: h.bpm.clamp(40.0, 260.0),
        swing: h.swing.clamp(0.0, 0.5),
        mixer: tracks,
        current: h.current.min(patterns.len() - 1),
        channels,
        patterns,
        playlist: h.playlist,
        automation,
    };

    // State plugin ada setelah data sampel.
    let mut ids = std::collections::HashSet::new();
    if project.slots().count() != h.states.len()
        || !project
            .slots()
            .all(|s| ids.insert(s.id) && s.id < u32::MAX as u64)
        || project
            .mixer
            .iter()
            .any(|t| t.plugins.len() > MAX_INSERT_PLUGINS)
    {
        return Err(bad());
    }
    for (slot, size) in project.slots_mut().zip(h.states) {
        if size > left {
            return Err(bad());
        }
        left -= size;
        let mut state = vec![0; size as usize];
        input.read_exact(&mut state).map_err(|_| bad())?;
        slot.state = Arc::new(state);
    }
    Ok(project)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine;

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("{name}-{}.rdaw", std::process::id()))
    }

    #[test]
    fn saved_project_sounds_identical() {
        let path = temp("round");
        let mut p = Project::demo();
        p.swing = 0.2;
        p.channels[5].pan = 0.5;
        p.patterns[0].lanes[4].notes[0].velocity = 37;
        p.automation.push(Automation {
            target: Target::Cutoff(4),
            points: vec![Point {
                step: 8,
                value: 0.3,
            }],
        });
        save(&path, &p).unwrap();
        let q = load(&path).unwrap();
        assert_eq!(q.automation, p.automation);
        assert_eq!(q.patterns[0].lanes[4].notes, p.patterns[0].lanes[4].notes);
        let a = engine::render_song(Arc::new(p), 22_050);
        let b = engine::render_song(Arc::new(q), 22_050);
        assert!(!a.is_empty());
        assert_eq!(a, b);
        std::fs::remove_file(path).unwrap();
    }

    /// File buatan tahap 5 (tanpa mixer dan route) tetap bisa dibuka.
    #[test]
    fn opens_files_without_mixer() {
        let path = temp("old");
        let json = br#"{"bpm":100.0,"swing":0.0,"master":0.5,"current":0,"channels":[],
            "patterns":[{"name":"a","length":16,"lanes":[]}],"playlist":[]}"#;
        let mut bytes = MAGIC.to_vec();
        bytes.extend((json.len() as u64).to_le_bytes());
        bytes.extend_from_slice(json);
        std::fs::write(&path, bytes).unwrap();
        let p = load(&path).unwrap();
        assert_eq!((p.mixer.len(), p.mixer[0].volume), (TRACK_COUNT, 0.5));
        assert!(p.mixer[0].limiter);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn old_notes_get_default_velocity() {
        let n: Note = serde_json::from_str(r#"{"start":0,"len":1,"pitch":60}"#).unwrap();
        assert_eq!(n.velocity, 100);
    }

    #[test]
    fn damaged_files_are_rejected_without_panic() {
        let path = temp("bad");
        save(&path, &Project::demo()).unwrap();
        let good = std::fs::read(&path).unwrap();
        for cut in [0, 5, 13, 100, good.len() - 1] {
            std::fs::write(&path, &good[..cut]).unwrap();
            assert!(load(&path).is_err(), "potong di {cut}");
        }
        let mut huge = good.clone();
        huge[6..14].copy_from_slice(&u64::MAX.to_le_bytes());
        std::fs::write(&path, huge).unwrap();
        assert!(load(&path).is_err());
        std::fs::remove_file(path).unwrap();
    }
}
