//! Mixer realtime: pemutaran clip editor, sequencer, dan voice sampler.
//! Tidak bergantung pada perangkat audio, sehingga bisa dites dan dipakai
//! untuk render offline.
use std::ops::Range;
use std::sync::Arc;

use crate::Clip;
use crate::automation::Target;
use crate::mixer::{Strip, TRACK_COUNT};
use crate::plugin::{Processor, Processors, SlotId, sanitize};
use crate::project::{BAR, Instrument, Note, Project, ROOT, VELOCITY};
use crate::synth::SynthVoice;

const MAX_VOICES: usize = 64;
/// Automasi diterapkan tiap sekian frame; juga ukuran blok terbesar yang
/// diterima plugin.
pub const BLOCK: usize = 64;

struct SampleVoice {
    clip: Arc<Clip>,
    pos: f64,
    inc: f64,
    range: Range<usize>,
    looping: bool,
    gain: [f32; 2],
    /// Sisa frame sampai not dipotong (sampel dari piano roll).
    gate: Option<usize>,
}

impl SampleVoice {
    fn new(clip: Arc<Clip>, range: Range<usize>, inc: f64, gain: [f32; 2], looping: bool) -> Self {
        let pos = range.start as f64;
        Self {
            clip,
            pos,
            inc,
            range,
            looping,
            gain,
            gate: None,
        }
    }

    /// Tambahkan satu frame ke `out`. `false` bila voice selesai.
    fn mix(&mut self, out: &mut [f32; 2]) -> bool {
        // Potongan not dipudarkan singkat agar tidak "klik".
        let mut fade = 1.0;
        if let Some(gate) = &mut self.gate {
            if *gate == 0 {
                return false;
            }
            fade = (*gate as f32 / 256.0).min(1.0);
            *gate -= 1;
        }
        let i = self.pos as usize;
        let t = (self.pos - i as f64) as f32;
        let last = self.range.end - 1;
        let n = self.clip.channels.len();
        for (ch, o) in out.iter_mut().enumerate() {
            let data = &self.clip.channels[ch.min(n - 1)];
            let at = |k: usize| data[k.clamp(self.range.start, last)];
            let x = cubic(at(i.saturating_sub(1)), at(i), at(i + 1), at(i + 2), t);
            *o += x * self.gain[ch] * fade;
        }
        self.pos += self.inc;
        if self.pos >= self.range.end as f64 {
            if !self.looping {
                return false;
            }
            self.pos = self.range.start as f64;
        }
        true
    }
}

/// Interpolasi Hermite 4 titik.
fn cubic(a: f32, b: f32, c: f32, d: f32, t: f32) -> f32 {
    let c1 = 0.5 * (c - a);
    let c2 = a - 2.5 * b + 2.0 * c - 0.5 * d;
    let c3 = 0.5 * (d - a) + 1.5 * (b - c);
    ((c3 * t + c2) * t + c1) * t + b
}

enum Voice {
    Sample(SampleVoice),
    Synth(Box<SynthVoice>, [f32; 2]),
}

impl Voice {
    fn mix(&mut self, out: &mut [f32; 2]) -> bool {
        match self {
            Voice::Sample(v) => v.mix(out),
            Voice::Synth(v, gain) => match v.next_sample() {
                Some(x) => {
                    out[0] += x * gain[0];
                    out[1] += x * gain[1];
                    true
                }
                None => false,
            },
        }
    }
}

/// Memutar pattern aktif berulang, atau seluruh playlist.
#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Pattern,
    Song,
}

struct Active {
    route: usize,
    channel: usize,
    /// Tuts yang menahan not ini (hanya untuk not live).
    key: Option<u8>,
    voice: Voice,
}

/// Not hasil rekaman, siap dimasukkan ke pattern.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Recorded {
    pub pattern: usize,
    pub channel: usize,
    pub note: Note,
}

/// Tuts yang sedang ditahan saat merekam.
struct Held {
    key: u8,
    channel: usize,
    velocity: u8,
    /// Step (dihitung sejak mulai putar) terdekat saat ditekan.
    start: usize,
}

/// Not plugin yang sedang berbunyi.
struct PluginNote {
    slot: SlotId,
    pitch: u8,
    /// Tuts yang menahan not ini (hanya untuk not live).
    live: Option<u8>,
    /// Sisa frame sampai dilepas.
    left: Option<usize>,
}

struct Sequence {
    mode: Mode,
    next: usize,
    current: usize,
    /// Jumlah step yang sudah berbunyi sejak mulai.
    count: usize,
    /// Sisa frame (boleh pecahan) sampai step berikutnya, agar tempo tidak meleset.
    wait: f64,
}

pub struct Engine {
    rate: f64,
    project: Arc<Project>,
    sequence: Option<Sequence>,
    voices: Vec<Active>,
    recording: bool,
    held: Vec<Held>,
    /// Not yang menunggu step awalnya lewat, agar tidak berbunyi dua kali.
    pending: Vec<(usize, Recorded)>,
    recorded: Vec<Recorded>,
    control: u32,
    processors: Processors,
    sounding: Vec<PluginNote>,
    /// Posisi frame di blok yang sedang dibuat.
    offset: usize,
    strips: Vec<Strip>,
    peaks: [f32; TRACK_COUNT],
    clip: Option<SampleVoice>,
}

impl Engine {
    pub fn new(rate: u32, project: Arc<Project>) -> Self {
        let mut engine = Self {
            strips: (0..TRACK_COUNT).map(|_| Strip::new(rate as f32)).collect(),
            peaks: [0.0; TRACK_COUNT],
            rate: rate as f64,
            project,
            sequence: None,
            recording: false,
            held: Vec::with_capacity(32),
            pending: Vec::with_capacity(32),
            recorded: Vec::with_capacity(64),
            control: 0,
            processors: Processors::new(),
            sounding: Vec::with_capacity(MAX_VOICES),
            offset: 0,
            voices: Vec::with_capacity(MAX_VOICES),
            clip: None,
        };
        engine.update_strips();
        engine
    }

    fn update_strips(&mut self) {
        let step = (self.step_frames() / self.rate) as f32;
        for (strip, track) in self.strips.iter_mut().zip(&self.project.mixer) {
            strip.update(track, step);
        }
    }

    pub fn add_processor(&mut self, id: SlotId, processor: Box<dyn Processor>) {
        self.processors.insert(id, processor);
    }

    pub fn remove_processor(&mut self, id: SlotId) {
        self.sounding.retain(|n| n.slot != id);
        self.processors.remove(&id);
    }

    /// Lepas not plugin yang memenuhi syarat.
    fn release_plugin_notes(&mut self, mut pick: impl FnMut(&PluginNote) -> bool) {
        let mut i = 0;
        while i < self.sounding.len() {
            if pick(&self.sounding[i]) {
                let note = self.sounding.swap_remove(i);
                if let Some(p) = self.processors.get_mut(&note.slot) {
                    p.note_off(self.offset, note.pitch);
                }
            } else {
                i += 1;
            }
        }
    }

    /// Puncak tiap track sejak panggilan terakhir.
    pub fn take_peaks(&mut self) -> [f32; TRACK_COUNT] {
        std::mem::take(&mut self.peaks)
    }

    pub fn set_project(&mut self, project: Arc<Project>) {
        self.project = project;
        self.update_strips();
    }

    pub fn play_clip(&mut self, clip: Arc<Clip>, range: Range<usize>, looping: bool) {
        let range = clip.clamp(range);
        if !range.is_empty() {
            let inc = clip.sample_rate as f64 / self.rate;
            self.clip = Some(SampleVoice::new(clip, range, inc, [1.0, 1.0], looping));
        }
    }

    pub fn start_sequence(&mut self, mode: Mode) {
        self.sequence = Some(Sequence {
            mode,
            next: 0,
            current: 0,
            count: 0,
            wait: 0.0,
        });
        self.control = 0;
        // Kembalikan nilai mixer yang mungkin diubah automasi.
        self.update_strips();
    }

    /// Selama aktif, not live yang dimainkan saat mode pattern ikut direkam.
    pub fn set_recording(&mut self, on: bool) {
        if !on {
            self.finish_recording();
        }
        self.recording = on;
    }

    pub fn take_recorded(&mut self) -> std::vec::Drain<'_, Recorded> {
        self.recorded.drain(..)
    }

    /// Tuts ditekan: bunyi sampai `live_off` (sampel tanpa `cut` sampai habis).
    pub fn live_on(&mut self, channel: usize, key: u8, velocity: u8) {
        self.live_off(key);
        self.note_on(channel, key, None, velocity, Some(key));
        if self.recording
            && let Some(start) = self.nearest_step()
            && self.held.len() < 32
        {
            self.held.push(Held {
                key,
                channel,
                velocity,
                start,
            });
        }
    }

    pub fn live_off(&mut self, key: u8) {
        self.release_plugin_notes(|n| n.live == Some(key));
        for a in self.voices.iter_mut().filter(|a| a.key == Some(key)) {
            a.key = None;
            match &mut a.voice {
                Voice::Synth(v, _) => v.release(),
                Voice::Sample(v) => {
                    if self.project.channels.get(a.channel).is_some_and(|c| c.cut) {
                        v.gate = Some(256);
                    }
                }
            }
        }
        if let Some(i) = self.held.iter().position(|h| h.key == key) {
            let held = self.held.swap_remove(i);
            self.record(held);
        }
    }

    pub fn live_all_off(&mut self) {
        self.release_plugin_notes(|n| n.live.is_some());
        while let Some(key) = self.voices.iter().find_map(|a| a.key) {
            self.live_off(key);
        }
        while let Some(held) = self.held.pop() {
            self.record(held);
        }
    }

    /// Step terdekat dari posisi sekarang, hanya saat mode pattern berjalan.
    fn nearest_step(&self) -> Option<usize> {
        let seq = self.sequence.as_ref()?;
        if seq.mode != Mode::Pattern {
            return None;
        }
        let close_to_next = seq.wait < self.step_frames() / 2.0;
        // Sebelum step pertama berbunyi, `count` masih 0.
        Some(if close_to_next {
            seq.count
        } else {
            seq.count.saturating_sub(1)
        })
    }

    fn record(&mut self, held: Held) {
        let Some(end) = self.nearest_step() else {
            return;
        };
        let length = self.project.pattern().length;
        let start = held.start % length;
        let note = Note {
            start,
            len: end.saturating_sub(held.start).clamp(1, length - start),
            pitch: held.key,
            velocity: held.velocity,
        };
        let recorded = Recorded {
            pattern: self.project.current,
            channel: held.channel,
            note,
        };
        let count = self.sequence.as_ref().map_or(0, |s| s.count);
        if held.start >= count {
            self.pending.push((held.start, recorded));
        } else {
            self.recorded.push(recorded);
        }
    }

    /// Selesaikan not yang masih ditahan atau tertunda.
    fn finish_recording(&mut self) {
        while let Some(held) = self.held.pop() {
            self.record(held);
        }
        self.recorded.extend(self.pending.drain(..).map(|(_, r)| r));
    }

    pub fn stop(&mut self) {
        self.finish_recording();
        self.sequence = None;
        self.clip = None;
        self.voices.clear();
        self.release_plugin_notes(|_| true);
        self.strips.iter_mut().for_each(Strip::reset);
        self.update_strips();
    }

    /// Frame per step 1/16, tanpa swing.
    fn step_frames(&self) -> f64 {
        self.rate * 60.0 / self.project.bpm as f64 / 4.0
    }

    /// Bunyikan not sekali (klik instrumen atau tuts piano roll).
    pub fn preview(&mut self, channel: usize, pitch: u8) {
        let gate = (self.step_frames() * 2.0) as usize;
        self.note_on(channel, pitch, Some(gate), VELOCITY, None);
    }

    /// `gate` = panjang not dalam frame; `None` = sampel diputar sampai habis.
    /// `key` terisi untuk not live yang ditahan.
    fn note_on(
        &mut self,
        channel: usize,
        pitch: u8,
        gate: Option<usize>,
        velocity: u8,
        key: Option<u8>,
    ) {
        let step = self.step_frames() as usize;
        let Some(c) = self.project.channels.get(channel) else {
            return;
        };
        let volume = c.volume * velocity as f32 / VELOCITY as f32;
        let gain = [
            volume * (1.0 - c.pan).min(1.0),
            volume * (1.0 + c.pan).min(1.0),
        ];
        let semitones = pitch as f32 + c.pitch;
        if let Instrument::Plugin(slot) = &c.instrument {
            let slot = slot.id;
            // Volume dan pan diterapkan ke keluaran plugin, velocity diteruskan.
            let pitch = semitones.round().clamp(0.0, 127.0) as u8;
            self.release_plugin_notes(|n| n.slot == slot && n.pitch == pitch);
            if let Some(p) = self.processors.get_mut(&slot) {
                p.note_on(self.offset, pitch, velocity);
                self.sounding.push(PluginNote {
                    slot,
                    pitch,
                    live: key,
                    // Kotak step tanpa panjang not ditahan selama satu step.
                    left: gate.or(key.is_none().then_some(step)),
                });
            }
            return;
        }
        let voice = match &c.instrument {
            Instrument::Plugin(_) => return,
            Instrument::Sampler(sample) => {
                if sample.is_empty() {
                    return;
                }
                let inc = sample.sample_rate as f64 / self.rate
                    * 2f64.powf((semitones - ROOT as f32) as f64 / 12.0);
                let range = 0..sample.len();
                let mut v = SampleVoice::new(sample.clone(), range, inc, gain, false);
                v.gate = gate.filter(|_| c.cut);
                Voice::Sample(v)
            }
            Instrument::Synth(params) => {
                let held = if key.is_some() { usize::MAX } else { step };
                let gate = gate.unwrap_or(held);
                let mut params = *params;
                if let Some(x) = self.automated(Target::Cutoff(channel)) {
                    params.cutoff = x;
                }
                let v = SynthVoice::new(params, semitones, gate, self.rate as f32);
                Voice::Synth(Box::new(v), gain)
            }
        };
        if self.voices.len() == MAX_VOICES {
            self.voices.remove(0);
        }
        let route = c.route.min(TRACK_COUNT - 1);
        self.voices.push(Active {
            route,
            channel,
            key,
            voice,
        });
    }

    pub fn clip_position(&self) -> Option<usize> {
        self.clip.as_ref().map(|v| v.pos as usize)
    }

    /// Posisi lagu dalam step (dengan pecahan), hanya saat memutar playlist.
    fn song_position(&self) -> Option<f64> {
        let seq = self.sequence.as_ref().filter(|s| s.mode == Mode::Song)?;
        let left = (seq.wait / self.step_frames()).clamp(0.0, 1.0);
        Some(seq.current as f64 + 1.0 - left)
    }

    /// Nilai asli parameter menurut automasi di posisi sekarang.
    fn automated(&self, target: Target) -> Option<f32> {
        let position = self.song_position()?;
        let lane = self
            .project
            .automation
            .iter()
            .find(|a| a.target == target)?;
        lane.value_at(position).map(|x| target.scale(x))
    }

    fn apply_automation(&mut self) {
        let Some(position) = self.song_position() else {
            return;
        };
        for lane in &self.project.automation {
            let Some(x) = lane.value_at(position) else {
                continue;
            };
            let value = lane.target.scale(x);
            match lane.target {
                Target::Cutoff(channel) => {
                    for a in self.voices.iter_mut().filter(|a| a.channel == channel) {
                        if let Voice::Synth(v, _) = &mut a.voice {
                            v.set_cutoff(value);
                        }
                    }
                }
                Target::Volume(t) | Target::Pan(t) | Target::DelayMix(t) | Target::ReverbMix(t) => {
                    let Some(strip) = self.strips.get_mut(t) else {
                        continue;
                    };
                    let p = &mut strip.params;
                    match lane.target {
                        Target::Volume(_) => p.volume = value,
                        Target::Pan(_) => p.pan = value,
                        Target::DelayMix(_) => p.fx.delay_mix = value,
                        _ => p.fx.reverb_mix = value,
                    }
                }
            }
        }
    }

    /// Step yang sedang berbunyi.
    pub fn current_step(&self) -> Option<usize> {
        self.sequence.as_ref().map(|s| s.current)
    }

    fn advance(&mut self) {
        let base = self.step_frames();
        let Some(seq) = &mut self.sequence else {
            return;
        };
        if seq.wait > 0.0 {
            seq.wait -= 1.0;
            return;
        }
        let project = self.project.clone();
        let mode = seq.mode;
        let total = match mode {
            Mode::Pattern => project.pattern().length,
            Mode::Song => project.song_steps(),
        };
        if total == 0 {
            self.sequence = None;
            return;
        }
        let step = seq.next % total;
        // Swing: step genap diperpanjang, step ganjil diperpendek.
        let swing = if step.is_multiple_of(2) {
            project.swing
        } else {
            -project.swing
        } as f64;
        seq.wait += base * (1.0 + swing) - 1.0;
        seq.current = step;
        seq.next = (step + 1) % total;
        seq.count += 1;
        let count = seq.count;
        match mode {
            Mode::Pattern => self.play_step(&project, project.current, step, base),
            Mode::Song => {
                for b in &project.playlist {
                    let start = b.bar * BAR;
                    let end = start + project.patterns[b.pattern].length;
                    if (start..end).contains(&step) {
                        self.play_step(&project, b.pattern, step - start, base);
                    }
                }
            }
        }
        // Not rekaman yang step awalnya baru saja lewat boleh masuk pattern.
        let mut i = 0;
        while i < self.pending.len() {
            if self.pending[i].0 < count {
                let (_, recorded) = self.pending.remove(i);
                self.recorded.push(recorded);
            } else {
                i += 1;
            }
        }
    }

    fn play_step(&mut self, project: &Project, pattern: usize, step: usize, base: f64) {
        let solo = project.channels.iter().any(|c| c.solo);
        let lanes = &project.patterns[pattern].lanes;
        for (i, (c, lane)) in project.channels.iter().zip(lanes).enumerate() {
            if c.mute || (solo && !c.solo) {
                continue;
            }
            if lane.notes.is_empty() {
                if lane.steps[step] {
                    self.note_on(i, ROOT, None, VELOCITY, None);
                }
            } else {
                for n in lane.notes.iter().filter(|n| n.start == step) {
                    let gate = (n.len as f64 * base) as usize;
                    self.note_on(i, n.pitch, Some(gate), n.velocity, None);
                }
            }
        }
    }

    /// Hasilkan satu frame stereo.
    pub fn next_frame(&mut self) -> [f32; 2] {
        let mut out = [[0.0; 2]];
        self.render(&mut out);
        out[0]
    }

    /// Isi `out`, dipotong menjadi blok pendek agar plugin bisa mengolahnya.
    pub fn render(&mut self, out: &mut [[f32; 2]]) {
        let mut done = 0;
        while done < out.len() {
            let left = match self.control {
                0 => BLOCK,
                n => n as usize,
            };
            let n = left.min(out.len() - done);
            self.render_block(&mut out[done..done + n]);
            done += n;
        }
    }

    fn render_block(&mut self, out: &mut [[f32; 2]]) {
        let n = out.len();
        let mut buses = [[[0.0f32; 2]; BLOCK]; TRACK_COUNT];
        #[allow(clippy::needless_range_loop)] // `i` juga offset plugin
        for i in 0..n {
            self.offset = i;
            self.tick_plugin_notes();
            self.advance();
            if self.control == 0 {
                self.control = BLOCK as u32;
                self.apply_automation();
            }
            self.control -= 1;
            self.voices
                .retain_mut(|a| a.voice.mix(&mut buses[a.route][i]));
        }
        self.offset = 0;

        let project = self.project.clone();
        let bpm = project.bpm;
        for c in &project.channels {
            if let Instrument::Plugin(slot) = &c.instrument
                && let Some(p) = self.processors.get_mut(&slot.id)
            {
                let mut block = [[0.0; 2]; BLOCK];
                p.process(&mut block[..n], bpm);
                sanitize(&mut block[..n]);
                if slot.bypass {
                    continue;
                }
                let gain = [
                    c.volume * (1.0 - c.pan).min(1.0),
                    c.volume * (1.0 + c.pan).min(1.0),
                ];
                let bus = &mut buses[c.route.min(TRACK_COUNT - 1)];
                for (to, x) in bus.iter_mut().zip(&block[..n]) {
                    to[0] += x[0] * gain[0];
                    to[1] += x[1] * gain[1];
                }
            }
        }

        let mut sum = buses[0];
        for (t, bus) in buses.iter_mut().enumerate().skip(1) {
            self.run_inserts(&project, t, &mut bus[..n]);
            for (to, x) in sum.iter_mut().zip(&bus[..n]) {
                let y = self.strips[t].process(*x);
                self.peaks[t] = self.peaks[t].max(y[0].abs()).max(y[1].abs());
                *to = [to[0] + y[0], to[1] + y[1]];
            }
        }
        self.run_inserts(&project, 0, &mut sum[..n]);
        for (to, x) in out.iter_mut().zip(&sum[..n]) {
            let mut y = self.strips[0].process(*x);
            self.peaks[0] = self.peaks[0].max(y[0].abs()).max(y[1].abs());
            // Pemutaran editor tidak lewat mixer.
            if self.clip.as_mut().is_some_and(|v| !v.mix(&mut y)) {
                self.clip = None;
            }
            *to = y.map(|s| s.clamp(-1.0, 1.0));
        }
    }

    fn run_inserts(&mut self, project: &Project, track: usize, audio: &mut [[f32; 2]]) {
        let Some(track) = project.mixer.get(track) else {
            return;
        };
        for slot in track.plugins.iter().filter(|s| !s.bypass) {
            if let Some(p) = self.processors.get_mut(&slot.id) {
                p.process(audio, project.bpm);
                sanitize(audio);
            }
        }
    }

    /// Lepas not plugin yang panjangnya habis, sebelum step berikutnya.
    fn tick_plugin_notes(&mut self) {
        if self.sounding.is_empty() {
            return;
        }
        for n in &mut self.sounding {
            n.left = n.left.map(|x| x.saturating_sub(1));
        }
        self.release_plugin_notes(|n| n.left == Some(0));
    }
}

/// Render pattern aktif sebanyak `loops` kali, termasuk ekor suara terakhir.
pub fn render(project: Arc<Project>, rate: u32, loops: usize) -> Clip {
    render_with(project, rate, Mode::Pattern, loops, Processors::new())
}

/// Render seluruh playlist. Playlist kosong menghasilkan clip kosong.
pub fn render_song(project: Arc<Project>, rate: u32) -> Clip {
    render_with(project, rate, Mode::Song, 1, Processors::new())
}

/// Render dengan plugin. `loops` hanya berlaku untuk mode pattern. Plugin
/// harus sudah disiapkan pada `rate` yang sama.
pub fn render_with(
    project: Arc<Project>,
    rate: u32,
    mode: Mode,
    loops: usize,
    mut processors: Processors,
) -> Clip {
    let steps = match mode {
        Mode::Pattern => project.pattern().length * loops,
        Mode::Song => project.song_steps(),
    };
    // Swing saling meniadakan tiap pasang step, jadi total panjang tetap.
    let frames = (rate as f64 * 60.0 / project.bpm as f64 / 4.0 * steps as f64).round() as usize;
    // Habiskan sisa suara dari pemutaran sebelumnya (ekor reverb plugin, dll.).
    for p in processors.values_mut() {
        for _ in 0..rate as usize / BLOCK {
            p.process(&mut [[0.0; 2]; BLOCK], project.bpm);
        }
    }
    let has_plugins = !processors.is_empty();
    let mut engine = Engine::new(rate, project);
    engine.processors = processors;
    engine.start_sequence(mode);
    let mut channels = vec![Vec::with_capacity(frames), Vec::with_capacity(frames)];
    let mut block = [[0.0f32; 2]; 256];
    let mut push = |f: &[[f32; 2]]| {
        channels[0].extend(f.iter().map(|x| x[0]));
        channels[1].extend(f.iter().map(|x| x[1]));
    };
    let mut left = frames;
    while left > 0 {
        let n = left.min(block.len());
        engine.render(&mut block[..n]);
        push(&block[..n]);
        left -= n;
    }
    engine.sequence = None;
    // Teruskan sampai not dan ekor efek habis; dibatasi 30 detik.
    let mut window = engine.strips.iter().filter_map(Strip::tail_window).max();
    if has_plugins {
        // Plugin tidak melaporkan ekornya, jadi tunggu satu detik hening.
        window = Some(window.unwrap_or(0).max(rate as usize));
    }
    let mut quiet = 0;
    for _ in 0..rate as usize * 30 {
        let idle = engine.voices.is_empty() && engine.sounding.is_empty();
        if idle && window.is_none_or(|w| quiet >= w) {
            break;
        }
        let frame = engine.next_frame();
        quiet = if frame.iter().all(|s| s.abs() < 1e-4) {
            quiet + 1
        } else {
            0
        };
        push(&[frame]);
    }
    Clip::new(rate, channels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::{Automation, Point};
    use crate::project::{Channel, Lane, Note, Pattern};
    use crate::synth::{Synth, Wave};

    fn project(channel: Channel, lane: Lane, swing: f32, bpm: f32) -> Project {
        Project {
            bpm,
            swing,
            mixer: crate::mixer::default_tracks()
                .into_iter()
                .map(|mut t| {
                    t.limiter = false;
                    t
                })
                .collect(),
            playlist: Vec::new(),
            automation: Vec::new(),
            channels: vec![channel],
            patterns: vec![Pattern {
                name: "t".into(),
                length: 16,
                lanes: vec![lane],
            }],
            current: 0,
        }
    }

    /// Sampel satu impuls, sehingga tiap trigger mudah dicari.
    fn click(steps: &[usize], swing: f32, bpm: f32) -> Project {
        let mut c = Channel::sampler("x", Clip::new(48_000, vec![vec![1.0]]));
        c.volume = 1.0;
        let mut lane = Lane::default();
        for &s in steps {
            lane.steps[s] = true;
        }
        project(c, lane, swing, bpm)
    }

    fn onsets(clip: &Clip) -> Vec<usize> {
        (0..clip.len())
            .filter(|&i| clip.channels[0][i] > 0.5)
            .collect()
    }

    #[test]
    fn steps_land_on_exact_frames() {
        let out = render(Arc::new(click(&[0, 1, 4], 0.0, 120.0)), 48_000, 2);
        assert_eq!(onsets(&out), [0, 6000, 24_000, 96_000, 102_000, 120_000]);
        assert_eq!(out.len(), 192_000);
    }

    #[test]
    fn fractional_tempo_does_not_drift() {
        let out = render(Arc::new(click(&[0], 0.0, 127.0)), 44_100, 64);
        let bar = 44_100.0 * 60.0 / 127.0 * 4.0;
        for (n, at) in onsets(&out).into_iter().enumerate() {
            assert!((at as f64 - n as f64 * bar).abs() <= 1.0, "bar {n}: {at}");
        }
    }

    #[test]
    fn swing_delays_offbeats_only() {
        let out = render(Arc::new(click(&[0, 1, 2], 0.5, 120.0)), 48_000, 1);
        assert_eq!(onsets(&out), [0, 9000, 12_000]);
    }

    #[test]
    fn routing_goes_through_insert_and_master() {
        let mut p = click(&[0], 0.0, 120.0);
        p.channels[0].route = 2;
        p.mixer[2].volume = 0.5;
        p.mixer[0].volume = 0.5;
        let out = render(Arc::new(p.clone()), 48_000, 1);
        assert_eq!(out.channels[0][0], 0.25);
        p.mixer[2].mute = true;
        let out = render(Arc::new(p.clone()), 48_000, 1);
        assert_eq!(out.channels[0][0], 0.0);
        // Ekor delay ikut terender setelah pattern selesai.
        p.mixer[2].mute = false;
        p.mixer[2].fx.delay_on = true;
        p.mixer[2].fx.delay_steps = 16;
        let out = render(Arc::new(p), 48_000, 1);
        assert!(out.len() > 96_000 + 96_000);
    }

    fn sine_synth() -> Channel {
        let synth = Synth {
            wave: Wave::Sine,
            attack: 0.001,
            decay: 0.001,
            sustain: 1.0,
            release: 0.01,
            cutoff: 20_000.0,
        };
        Channel::new("s", Instrument::Synth(synth))
    }

    fn run(engine: &mut Engine, frames: usize) -> f32 {
        (0..frames).fold(0.0, |m, _| m.max(engine.next_frame()[0].abs()))
    }

    #[test]
    fn live_note_holds_until_released() {
        let p = project(sine_synth(), Lane::default(), 0.0, 120.0);
        let mut e = Engine::new(48_000, Arc::new(p));
        e.live_on(0, 69, 100);
        assert!(run(&mut e, 96_000) > 0.3);
        assert!(run(&mut e, 4800) > 0.3);
        e.live_off(69);
        run(&mut e, 1000);
        assert_eq!(run(&mut e, 4800), 0.0);
    }

    #[test]
    fn records_quantized_notes_into_the_loop() {
        let p = project(sine_synth(), Lane::default(), 0.0, 120.0);
        let mut e = Engine::new(48_000, Arc::new(p));
        e.set_recording(true);
        e.start_sequence(Mode::Pattern);
        // Satu step = 6000 frame. Tekan sedikit sebelum step 4, lepas dekat step 7.
        run(&mut e, 4 * 6000 - 500);
        e.live_on(0, 64, 80);
        run(&mut e, 3 * 6000 + 700);
        e.live_off(64);
        let got: Vec<Recorded> = e.take_recorded().collect();
        let note = Note {
            start: 4,
            len: 3,
            pitch: 64,
            velocity: 80,
        };
        assert_eq!(
            got,
            [Recorded {
                pattern: 0,
                channel: 0,
                note
            }]
        );
        // Ketukan pendek menjelang step berikutnya baru dikirim setelah step itu lewat.
        run(&mut e, 6000 - 700);
        e.live_on(0, 60, 100);
        e.live_off(60);
        assert_eq!(e.take_recorded().count(), 0);
        run(&mut e, 6000);
        assert_eq!(e.take_recorded().count(), 1);
    }

    #[test]
    fn automation_fades_master_in_song_mode_only() {
        let mut p = project(sine_synth(), Lane::default(), 0.0, 120.0);
        p.patterns[0].lanes[0].notes.push(Note {
            start: 0,
            len: 16,
            pitch: 69,
            velocity: VELOCITY,
        });
        p.place(0, 0);
        p.automation.push(Automation {
            target: Target::Volume(0),
            points: vec![
                Point {
                    step: 0,
                    value: 0.0,
                },
                Point {
                    step: 16,
                    value: 0.8,
                },
            ],
        });
        let p = Arc::new(p);
        let song = render_song(p.clone(), 48_000);
        let peak = |from: usize| {
            song.channels[0][from..from + 4800]
                .iter()
                .fold(0f32, |m, s| m.max(s.abs()))
        };
        assert!(peak(0) < 0.03, "{}", peak(0));
        assert!((peak(45_600) - 0.168).abs() < 0.01, "{}", peak(45_600));
        assert!(peak(90_000) > 0.3);
        let pattern = render(p, 48_000, 1);
        assert!(pattern.channels[0][..4800].iter().any(|s| s.abs() > 0.3));
    }

    #[test]
    fn velocity_and_cutoff_automation_change_the_sound() {
        let mut lane = Lane::default();
        lane.notes.push(Note {
            start: 0,
            len: 16,
            pitch: 93,
            velocity: 50,
        });
        let mut p = project(sine_synth(), lane, 0.0, 120.0);
        p.place(0, 0);
        let loud = render_song(Arc::new(p.clone()), 48_000);
        let level = |c: &Clip| c.channels[0].iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!((level(&loud) - 0.16).abs() < 0.01, "{}", level(&loud));
        p.automation.push(Automation {
            target: Target::Cutoff(0),
            points: vec![Point {
                step: 0,
                value: 0.0,
            }],
        });
        // Cutoff 50 Hz meredam nada 1760 Hz.
        assert!(level(&render_song(Arc::new(p), 48_000)) < 0.01);
    }

    #[test]
    fn song_follows_playlist() {
        let mut p = click(&[0], 0.0, 120.0);
        p.add_pattern();
        p.patterns[1].lanes[0].steps[4] = true;
        p.place(0, 1); // pattern 2 di bar 2
        p.current = 0;
        p.place(0, 3); // pattern 1 di bar 4
        let out = render_song(Arc::new(p), 48_000);
        assert_eq!(onsets(&out), [96_000 + 24_000, 288_000]);
        assert_eq!(out.len(), 384_000);
    }

    #[test]
    fn mute_solo_and_pan() {
        let mut p = click(&[0], 0.0, 120.0);
        p.add_channel(p.channels[0].clone());
        p.patterns[0].lanes[1] = p.patterns[0].lanes[0].clone();
        p.channels[0].pan = -1.0;
        p.channels[1].pan = 1.0;
        p.channels[1].solo = true;
        let out = render(Arc::new(p.clone()), 48_000, 1);
        assert_eq!((out.channels[0][0], out.channels[1][0]), (0.0, 1.0));
        p.channels[1].mute = true;
        let out = render(Arc::new(p), 48_000, 1);
        assert_eq!((out.channels[0][0], out.channels[1][0]), (0.0, 0.0));
    }

    #[test]
    fn synth_note_has_right_pitch_and_length() {
        let synth = Synth {
            wave: Wave::Sine,
            attack: 0.001,
            decay: 0.001,
            sustain: 1.0,
            release: 0.01,
            cutoff: 20_000.0,
        };
        let lane = Lane {
            notes: vec![Note {
                start: 4,
                len: 8,
                pitch: 69,
                velocity: VELOCITY,
            }],
            ..Lane::default()
        };
        let c = Channel::new("s", Instrument::Synth(synth));
        let out = render(Arc::new(project(c, lane, 0.0, 120.0)), 48_000, 1);
        let data = &out.channels[0];
        // Hening sebelum step 4, berbunyi 1 detik, lalu hening setelah release.
        assert!(data[..24_000].iter().all(|&s| s == 0.0));
        assert!(data[73_000..].iter().all(|&s| s == 0.0));
        let crossings = data[24_000..72_000]
            .windows(2)
            .filter(|w| w[0] < 0.0 && w[1] >= 0.0)
            .count();
        assert!((439..=441).contains(&crossings), "{crossings}");
    }

    #[test]
    fn sample_note_is_transposed_and_cut() {
        let mut c = Channel::sampler("x", Clip::new(48_000, vec![vec![0.5; 48_000]]));
        let lane = Lane {
            notes: vec![Note {
                start: 0,
                len: 2,
                pitch: ROOT + 12,
                velocity: VELOCITY,
            }],
            ..Lane::default()
        };
        // Tanpa `cut`, sampel (satu oktaf naik) diputar sampai habis.
        let full = render(
            Arc::new(project(c.clone(), lane.clone(), 0.0, 120.0)),
            48_000,
            1,
        );
        assert!(full.channels[0][23_000] != 0.0);
        c.cut = true;
        let out = render(Arc::new(project(c, lane, 0.0, 120.0)), 48_000, 1);
        let last = out.channels[0].iter().rposition(|&s| s != 0.0).unwrap();
        assert!((11_990..12_000).contains(&last), "{last}");
    }
}
