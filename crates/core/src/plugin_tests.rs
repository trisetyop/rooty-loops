use std::sync::{Arc, Mutex};

use crate::plugin::{Processor, Processors, Slot};
use crate::project::{Channel, Instrument, Project};
use crate::{Engine, Mode, engine, file};

type Log = Arc<Mutex<Vec<(usize, bool, u8)>>>;

/// Instrumen tiruan: bunyi 0,5 selama ada not. Posisi dicatat absolut.
struct Synth {
    log: Log,
    at: usize,
    held: usize,
}

impl Processor for Synth {
    fn note_on(&mut self, offset: usize, key: u8, _: u8) {
        self.log.lock().unwrap().push((self.at + offset, true, key));
        self.held += 1;
    }
    fn note_off(&mut self, offset: usize, key: u8) {
        self.log
            .lock()
            .unwrap()
            .push((self.at + offset, false, key));
        self.held -= 1;
    }
    fn process(&mut self, audio: &mut [[f32; 2]], _: f32) {
        self.at += audio.len();
        audio.fill([if self.held > 0 { 0.5 } else { 0.0 }; 2]);
    }
}

struct Gain(f32);

impl Processor for Gain {
    fn note_on(&mut self, _: usize, _: u8, _: u8) {}
    fn note_off(&mut self, _: usize, _: u8) {}
    fn process(&mut self, audio: &mut [[f32; 2]], _: f32) {
        audio.iter_mut().flatten().for_each(|s| *s *= self.0);
    }
}

fn slot(id: u64) -> Slot {
    Slot {
        id,
        name: format!("P{id}"),
        path: format!("/x/P{id}.vst3"),
        bypass: false,
        state: Arc::new(vec![id as u8; 100]),
    }
}

/// Satu channel plugin, not di step 0 dan 4.
fn project() -> Project {
    let mut p = Project::empty();
    while !p.channels.is_empty() {
        p.remove_channel(0);
    }
    let mut c = Channel::new("Plug", Instrument::Plugin(slot(1)));
    c.volume = 1.0;
    p.add_channel(c);
    p.bpm = 120.0;
    p.mixer[0].volume = 1.0;
    p.mixer[0].limiter = false;
    p.patterns[0].length = 16;
    p.patterns[0].lanes[0].steps[0] = true;
    p.patterns[0].lanes[0].steps[4] = true;
    p
}

fn synth(log: &Log) -> Box<Synth> {
    Box::new(Synth {
        log: log.clone(),
        at: 0,
        held: 0,
    })
}

/// 48 kHz, 120 BPM: satu step = 6000 frame.
#[test]
fn plugin_notes_are_sample_accurate() {
    let log = Log::default();
    let mut e = Engine::new(48_000, Arc::new(project()));
    e.add_processor(1, synth(&log));
    e.start_sequence(Mode::Pattern);
    let mut out = vec![[0.0; 2]; 30_001];
    // Ukuran blok perangkat yang ganjil tidak boleh menggeser waktu.
    for chunk in out.chunks_mut(441) {
        e.render(chunk);
    }
    assert_eq!(
        *log.lock().unwrap(),
        [
            (0, true, 60),
            (6000, false, 60),
            (24_000, true, 60),
            (30_000, false, 60)
        ]
    );
    assert!((out[100][0] - 0.5).abs() < 1e-6);
    assert_eq!(out[7000][0], 0.0);
}

#[test]
fn live_note_and_stop_release_plugin() {
    let log = Log::default();
    let mut e = Engine::new(48_000, Arc::new(project()));
    e.add_processor(1, synth(&log));
    e.live_on(0, 62, 100);
    e.render(&mut [[0.0; 2]; 100]);
    e.live_off(62);
    e.live_on(0, 64, 100);
    e.render(&mut [[0.0; 2]; 100]);
    e.stop();
    let events: Vec<_> = log
        .lock()
        .unwrap()
        .iter()
        .map(|&(_, on, k)| (on, k))
        .collect();
    assert_eq!(events, [(true, 62), (false, 62), (true, 64), (false, 64)]);
}

#[test]
fn inserts_run_and_bad_output_is_removed() {
    let log = Log::default();
    let mut p = project();
    p.channels[0].route = 1;
    p.mixer[1].plugins.push(slot(2));
    p.mixer[0].plugins.push(slot(3));
    let mut e = Engine::new(48_000, Arc::new(p.clone()));
    e.add_processor(1, synth(&log));
    e.add_processor(2, Box::new(Gain(0.5)));
    e.add_processor(3, Box::new(Gain(0.5)));
    e.start_sequence(Mode::Pattern);
    assert!((e.next_frame()[0] - 0.125).abs() < 1e-6);

    // Efek yang mengeluarkan NaN menjadi hening, tidak merusak seterusnya.
    e.add_processor(2, Box::new(Gain(f32::NAN)));
    assert_eq!(e.next_frame(), [0.0, 0.0]);
    p.mixer[1].plugins[0].bypass = true;
    e.set_project(Arc::new(p));
    assert!((e.next_frame()[0] - 0.25).abs() < 1e-6);
}

#[test]
fn offline_render_uses_plugins() {
    let log = Log::default();
    let mut processors = Processors::new();
    processors.insert(1, synth(&log) as Box<dyn Processor>);
    let clip = engine::render_with(Arc::new(project()), 48_000, Mode::Pattern, 1, processors);
    assert!(clip.len() >= 96_000);
    assert!(clip.channels[0][24_100] > 0.4);
}

#[test]
fn plugin_slots_survive_save_and_load() {
    let mut p = project();
    p.mixer[2].plugins.push(slot(7));
    let path = std::env::temp_dir().join(format!("rustdaw-plugin-{}.rdaw", std::process::id()));
    file::save(&path, &p).unwrap();
    let q = file::load(&path).unwrap();
    assert!(q.slots().eq(p.slots()));
    assert_eq!(q.next_slot_id(), 8);
    // File terpotong di bagian state ditolak.
    let bytes = std::fs::read(&path).unwrap();
    std::fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
    assert!(file::load(&path).is_err());
    std::fs::remove_file(&path).unwrap();
}
