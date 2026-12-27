//! Menjalankan `Engine` di thread audio. GUI mengirim perintah lewat channel,
//! posisi dilaporkan balik lewat atomic, jadi callback tidak pernah menunggu.
use std::cell::Cell;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{self, Receiver, Sender};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use daw_core::engine::Recorded;
use daw_core::mixer::TRACK_COUNT;
use daw_core::plugin::{Processor, SlotId};
use daw_core::{Clip, Engine, Mode, Project};

const IDLE: usize = usize::MAX;

enum Command {
    PlayClip(Arc<Clip>, Range<usize>, bool),
    Project(Arc<Project>),
    StartSequence(Mode),
    Preview(usize, u8),
    Record(bool),
    AddPlugin(SlotId, Box<dyn Processor>),
    RemovePlugin(SlotId),
    Stop,
}

enum Note {
    On(usize, u8, u8),
    Off(u8),
    AllOff,
}

/// Jalur not live, boleh dipakai dari thread MIDI. Terpisah dari perintah biasa
/// agar penghitung perintah GUI tidak terganggu.
#[derive(Clone)]
pub struct LiveSender {
    notes: Sender<Note>,
    channel: Arc<AtomicUsize>,
}

impl LiveSender {
    /// Instrumen yang dibunyikan oleh not berikutnya.
    pub fn set_channel(&self, channel: usize) {
        self.channel.store(channel, SeqCst);
    }

    pub fn on(&self, key: u8, velocity: u8) {
        let _ = self
            .notes
            .send(Note::On(self.channel.load(SeqCst), key, velocity));
    }

    pub fn off(&self, key: u8) {
        let _ = self.notes.send(Note::Off(key));
    }

    pub fn all_off(&self) {
        let _ = self.notes.send(Note::AllOff);
    }
}

struct Status {
    handled: AtomicU64,
    clip: AtomicUsize,
    step: AtomicUsize,
    /// Puncak tiap track (bit f32) sejak terakhir dibaca GUI.
    peaks: [AtomicU32; TRACK_COUNT],
}

pub struct Player {
    commands: Sender<Command>,
    status: Arc<Status>,
    sent: Cell<u64>,
    /// Perkiraan (posisi clip, step) selama perintah belum diproses thread audio.
    expected: Cell<(usize, usize)>,
    pub live: LiveSender,
    recorded: Receiver<Recorded>,
    /// Sample rate perangkat keluaran.
    pub rate: u32,
    _stream: cpal::Stream,
}

impl Player {
    pub fn new(project: Arc<Project>) -> Result<Self, String> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or("tidak ada perangkat audio keluaran")?;
        let supported = device.default_output_config().map_err(|e| e.to_string())?;
        let config = supported.config();
        let rate = config.sample_rate;
        let (commands, rx) = mpsc::channel();
        let status = Arc::new(Status {
            handled: AtomicU64::new(0),
            clip: AtomicUsize::new(IDLE),
            step: AtomicUsize::new(IDLE),
            peaks: Default::default(),
        });
        let engine = Engine::new(config.sample_rate, project);
        let (notes, note_rx) = mpsc::channel();
        let (record_tx, recorded) = mpsc::channel();
        let live = LiveSender {
            notes,
            channel: Arc::default(),
        };
        let link = Link {
            commands: rx,
            notes: note_rx,
            recorded: record_tx,
        };
        let s = status.clone();
        let stream = match supported.sample_format() {
            SampleFormat::F32 => build::<f32>(&device, config, engine, link, s),
            SampleFormat::I16 => build::<i16>(&device, config, engine, link, s),
            SampleFormat::U16 => build::<u16>(&device, config, engine, link, s),
            SampleFormat::I32 => build::<i32>(&device, config, engine, link, s),
            other => return Err(format!("format sampel tidak didukung: {other}")),
        }?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(Self {
            commands,
            status,
            sent: Cell::new(0),
            expected: Cell::new((IDLE, IDLE)),
            live,
            recorded,
            rate,
            _stream: stream,
        })
    }

    fn send(&self, command: Command) {
        if self.commands.send(command).is_ok() {
            self.sent.set(self.sent.get() + 1);
        }
    }

    fn state(&self) -> (usize, usize) {
        if self.status.handled.load(SeqCst) < self.sent.get() {
            self.expected.get()
        } else {
            (self.status.clip.load(SeqCst), self.status.step.load(SeqCst))
        }
    }

    pub fn play(&self, clip: Arc<Clip>, range: Range<usize>, looping: bool) {
        let range = clip.clamp(range);
        if !range.is_empty() {
            self.expected.set((range.start, self.state().1));
            self.send(Command::PlayClip(clip, range, looping));
        }
    }

    pub fn start_sequence(&self, mode: Mode) {
        self.expected.set((self.state().0, 0));
        self.send(Command::StartSequence(mode));
    }

    pub fn set_project(&self, project: Arc<Project>) {
        self.expected.set(self.state());
        self.send(Command::Project(project));
    }

    pub fn preview(&self, channel: usize, pitch: u8) {
        self.expected.set(self.state());
        self.send(Command::Preview(channel, pitch));
    }

    pub fn add_plugin(&self, id: SlotId, processor: Box<dyn Processor>) {
        self.expected.set(self.state());
        self.send(Command::AddPlugin(id, processor));
    }

    pub fn remove_plugin(&self, id: SlotId) {
        self.expected.set(self.state());
        self.send(Command::RemovePlugin(id));
    }

    pub fn stop(&self) {
        self.expected.set((IDLE, IDLE));
        self.send(Command::Stop);
    }

    pub fn set_recording(&self, on: bool) {
        self.expected.set(self.state());
        self.send(Command::Record(on));
    }

    pub fn take_recorded(&self) -> impl Iterator<Item = Recorded> {
        self.recorded.try_iter()
    }

    pub fn take_peaks(&self) -> [f32; TRACK_COUNT] {
        std::array::from_fn(|i| f32::from_bits(self.status.peaks[i].swap(0, SeqCst)))
    }

    /// Posisi playhead editor (frame) bila sedang memutar.
    pub fn position(&self) -> Option<usize> {
        Some(self.state().0).filter(|&p| p != IDLE)
    }

    /// Step sequencer yang sedang berbunyi.
    pub fn step(&self) -> Option<usize> {
        Some(self.state().1).filter(|&s| s != IDLE)
    }
}

/// Ujung channel di sisi thread audio.
struct Link {
    commands: Receiver<Command>,
    notes: Receiver<Note>,
    recorded: Sender<Recorded>,
}

fn build<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut engine: Engine,
    link: Link,
    status: Arc<Status>,
) -> Result<cpal::Stream, String> {
    let out_channels = config.channels as usize;
    let mut handled = 0;
    let mut block = [[0.0f32; 2]; 512];
    device
        .build_output_stream(
            config,
            move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
                for command in link.commands.try_iter() {
                    handled += 1;
                    match command {
                        Command::PlayClip(clip, range, looping) => {
                            engine.play_clip(clip, range, looping)
                        }
                        Command::Project(p) => engine.set_project(p),
                        Command::StartSequence(m) => engine.start_sequence(m),
                        Command::Preview(c, p) => engine.preview(c, p),
                        Command::Record(on) => engine.set_recording(on),
                        Command::AddPlugin(id, p) => engine.add_processor(id, p),
                        Command::RemovePlugin(id) => engine.remove_processor(id),
                        Command::Stop => engine.stop(),
                    }
                }
                for note in link.notes.try_iter() {
                    match note {
                        Note::On(c, key, velocity) => engine.live_on(c, key, velocity),
                        Note::Off(key) => engine.live_off(key),
                        Note::AllOff => engine.live_all_off(),
                    }
                }
                for part in out.chunks_mut(out_channels * block.len()) {
                    let frames = part.len() / out_channels;
                    engine.render(&mut block[..frames]);
                    for (frame, [l, r]) in part.chunks_mut(out_channels).zip(block) {
                        for (ch, s) in frame.iter_mut().enumerate() {
                            let x = match (out_channels, ch) {
                                (1, _) => (l + r) * 0.5,
                                (_, 0) => l,
                                (_, 1) => r,
                                _ => 0.0,
                            };
                            *s = T::from_sample(x);
                        }
                    }
                }
                for recorded in engine.take_recorded() {
                    let _ = link.recorded.send(recorded);
                }
                status
                    .clip
                    .store(engine.clip_position().unwrap_or(IDLE), SeqCst);
                status
                    .step
                    .store(engine.current_step().unwrap_or(IDLE), SeqCst);
                // Untuk f32 non-negatif, urutan bit sama dengan urutan nilai.
                for (slot, peak) in status.peaks.iter().zip(engine.take_peaks()) {
                    slot.fetch_max(peak.to_bits(), SeqCst);
                }
                status.handled.store(handled, SeqCst);
            },
            |e| eprintln!("audio: {e}"),
            None,
        )
        .map_err(|e| e.to_string())
}
