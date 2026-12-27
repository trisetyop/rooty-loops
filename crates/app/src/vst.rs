//! Host VST3: daftar plugin, pemuatan, jembatan ke mesin audio, panel
//! parameter, dan jendela asli plugin.
//!
//! Plugin dibuat dan dihancurkan di thread GUI. Thread audio hanya memegang
//! salinan `Arc`, jadi GUI menunggu salinan itu dilepas sebelum menghancurkan.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard};

use daw_core::engine::BLOCK;
use daw_core::plugin::{Processor, Processors, Slot, SlotId};
use daw_core::project::{Instrument, Project};
use eframe::egui::{self, Slider};
use vst3_host::audio::BusAudioBuffers;
use vst3_host::midi::{MidiChannel, MidiEvent};
use vst3_host::parameters::Parameter;
use vst3_host::plugin::ControlLink;
use vst3_host::window::PluginWindow;
use vst3_host::{Plugin, Vst3Host};

#[derive(Clone)]
pub struct PluginFile {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Instrument,
    Effect,
}

type Shared = Arc<Mutex<Plugin>>;

/// Plugin yang panik di thread lain tidak boleh mengunci seluruh aplikasi.
fn lock(plugin: &Shared) -> MutexGuard<'_, Plugin> {
    plugin.lock().unwrap_or_else(|e| e.into_inner())
}

/// Jembatan antara mesin audio dan satu plugin.
struct Bridge {
    plugin: Shared,
    buffers: BusAudioBuffers,
    events: Vec<(usize, MidiEvent)>,
    bpm: f32,
    /// Selama render offline, jembatan realtime diam.
    offline: Option<Arc<AtomicBool>>,
}

impl Processor for Bridge {
    fn note_on(&mut self, offset: usize, key: u8, velocity: u8) {
        let event = MidiEvent::NoteOn {
            channel: MidiChannel::Ch1,
            note: key,
            velocity,
        };
        self.events.push((offset, event));
    }

    fn note_off(&mut self, offset: usize, key: u8) {
        let event = MidiEvent::NoteOff {
            channel: MidiChannel::Ch1,
            note: key,
            velocity: 0,
        };
        self.events.push((offset, event));
    }

    fn process(&mut self, audio: &mut [[f32; 2]], bpm: f32) {
        let instrument = self.buffers.inputs.is_empty();
        if self.offline.as_ref().is_some_and(|f| f.load(SeqCst)) {
            audio.fill([0.0; 2]);
            return;
        }
        let mut plugin = lock(&self.plugin);
        if bpm != self.bpm {
            self.bpm = bpm;
            let _ = plugin.set_tempo(bpm as f64);
        }
        for (offset, event) in self.events.drain(..) {
            let _ = plugin.send_midi_event_at(event, offset as i32);
        }
        let n = audio.len().min(BLOCK);
        let buses = self.buffers.inputs.iter_mut();
        for bus in buses.chain(&mut self.buffers.outputs) {
            for channel in &mut bus.channels {
                // Kapasitasnya sudah BLOCK, jadi tidak ada alokasi.
                channel.clear();
                channel.resize(n, 0.0);
            }
        }
        if let Some(main) = self.buffers.inputs.first_mut() {
            match main.channels.as_mut_slice() {
                [] => {}
                [mono] => {
                    for (to, x) in mono.iter_mut().zip(audio.iter()) {
                        *to = (x[0] + x[1]) * 0.5;
                    }
                }
                [left, right, ..] => {
                    for ((l, r), x) in left.iter_mut().zip(right).zip(audio.iter()) {
                        (*l, *r) = (x[0], x[1]);
                    }
                }
            }
        }
        let done = plugin.process_bus_audio(&mut self.buffers).is_ok();
        let out = self.buffers.outputs.first().map(|b| b.channels.as_slice());
        match out {
            Some([left, rest @ ..]) if done => {
                let right = rest.first().unwrap_or(left);
                for ((to, l), r) in audio.iter_mut().zip(left).zip(right) {
                    *to = [*l, *r];
                }
            }
            // Efek yang gagal dilewati; instrumen diam.
            _ if instrument => audio.fill([0.0; 2]),
            _ => {}
        }
    }
}

struct Loaded {
    window: Option<PluginWindow>,
    plugin: Shared,
    link: Option<ControlLink>,
    name: String,
    path: String,
    has_gui: bool,
    params: Vec<Parameter>,
}

impl Loaded {
    fn refresh_params(&mut self) {
        let mut params = lock(&self.plugin).get_parameters().unwrap_or_default();
        // Parameter baca-saja dan ribuan "MIDI CC" buatan wrapper tidak perlu.
        params.retain(|p| !p.is_read_only && !p.name.starts_with("MIDI Ch."));
        self.params = params;
    }

    fn open_window(&mut self) -> Result<(), String> {
        let link = self.link.clone().map(|l| (l, self.name.clone()));
        let mut window = PluginWindow::with_link(self.plugin.clone(), link);
        window.open().map_err(|e| e.to_string())?;
        self.window = Some(window);
        Ok(())
    }
}

pub struct Vst {
    rate: u32,
    host: Option<Vst3Host>,
    pub files: Vec<PluginFile>,
    folders: Vec<PathBuf>,
    loaded: HashMap<SlotId, Loaded>,
    /// Slot yang gagal dimuat beserta sebabnya; state-nya tetap disimpan.
    pub failed: HashMap<SlotId, String>,
    /// Menunggu thread audio melepas salinannya.
    retired: Vec<Shared>,
    offline: Arc<AtomicBool>,
    last_id: SlotId,
    /// Slot yang panelnya sedang terbuka.
    pub selected: Option<SlotId>,
    search: String,
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn standard_folders() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if cfg!(target_os = "windows") {
        if let Some(p) = std::env::var_os("CommonProgramFiles") {
            out.push(PathBuf::from(p).join("VST3"));
        }
        if let Some(p) = std::env::var_os("LOCALAPPDATA") {
            out.push(PathBuf::from(p).join("Programs/Common/VST3"));
        }
    } else if cfg!(target_os = "macos") {
        out.push("/Library/Audio/Plug-Ins/VST3".into());
        out.extend(home().map(|h| h.join("Library/Audio/Plug-Ins/VST3")));
    } else {
        out.extend(home().map(|h| h.join(".vst3")));
        out.push("/usr/lib/vst3".into());
        out.push("/usr/local/lib/vst3".into());
    }
    out
}

/// Daftar folder tambahan yang dipilih pengguna.
fn config() -> Option<PathBuf> {
    home().map(|h| h.join(".rustdaw-vst3"))
}

/// Hanya melihat nama berkas; plugin baru dimuat saat dipilih.
fn scan(folder: &Path, depth: usize, out: &mut Vec<PluginFile>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for path in entries.flatten().map(|e| e.path()) {
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("vst3"))
        {
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            out.push(PluginFile {
                name: name.into(),
                path,
            });
        } else if depth > 0 && path.is_dir() {
            scan(&path, depth - 1, out);
        }
    }
}

/// "25.000000 %" menjadi "25 %".
fn tidy(text: String) -> String {
    let (number, rest) = text.split_at(text.find(' ').unwrap_or(text.len()));
    if number.contains('.') && number.parse::<f64>().is_ok() {
        let number = number.trim_end_matches('0').trim_end_matches('.');
        format!("{number}{rest}")
    } else {
        text
    }
}

impl Vst {
    pub fn new(rate: u32) -> Self {
        let folders = config()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|s| s.lines().map(PathBuf::from).collect())
            .unwrap_or_default();
        let mut vst = Self {
            rate,
            host: None,
            files: Vec::new(),
            folders,
            loaded: HashMap::new(),
            failed: HashMap::new(),
            retired: Vec::new(),
            offline: Arc::default(),
            last_id: 0,
            selected: None,
            search: String::new(),
        };
        vst.rescan();
        vst
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    pub fn rescan(&mut self) {
        let mut files = Vec::new();
        for folder in standard_folders().iter().chain(&self.folders) {
            scan(folder, 3, &mut files);
        }
        files.sort_by_key(|f| (f.name.to_lowercase(), f.path.clone()));
        files.dedup_by(|a, b| a.path == b.path);
        self.files = files;
        // Coba lagi slot yang tadinya tidak ditemukan.
        self.failed.clear();
    }

    pub fn add_folder(&mut self, folder: PathBuf) -> Result<(), String> {
        if !self.folders.contains(&folder) {
            self.folders.push(folder);
        }
        self.rescan();
        let text: Vec<_> = self.folders.iter().filter_map(|f| f.to_str()).collect();
        match config() {
            Some(path) => std::fs::write(path, text.join("\n")).map_err(|e| e.to_string()),
            None => Ok(()),
        }
    }

    pub fn next_id(&self, project: &Project) -> SlotId {
        project.next_slot_id().max(self.last_id + 1)
    }

    /// Lokasi dari file proyek tidak langsung dipercaya: memuat plugin berarti
    /// menjalankan kode, jadi hanya yang ada di folder plugin yang dipakai.
    fn resolve(&self, path: &str) -> Option<PathBuf> {
        let path = Path::new(path);
        let exact = self.files.iter().find(|f| f.path == path);
        let named = || {
            let name = path.file_name()?;
            self.files.iter().find(|f| f.path.file_name() == Some(name))
        };
        exact.or_else(named).map(|f| f.path.clone())
    }

    /// Muat plugin untuk satu slot dan buat jembatannya.
    pub fn load(&mut self, slot: &Slot, kind: Kind) -> Result<Box<dyn Processor>, String> {
        let path = self
            .resolve(&slot.path)
            .ok_or_else(|| format!("{} tidak ditemukan di folder plugin", slot.name))?;
        let error = |e: vst3_host::Error| format!("{}: {e}", slot.name);
        if self.host.is_none() {
            let host = Vst3Host::builder()
                .sample_rate(self.rate as f64)
                .block_size(BLOCK)
                .build()
                .map_err(error)?;
            self.host = Some(host);
        }
        let host = self.host.as_mut().expect("baru dibuat");
        let mut plugin = host.load_plugin(&path).map_err(error)?;
        let info = plugin.info().clone();
        match kind {
            Kind::Instrument if !info.has_midi_input => {
                return Err(format!("{} bukan instrumen", slot.name));
            }
            Kind::Effect if info.audio_inputs == 0 => {
                return Err(format!("{} bukan efek", slot.name));
            }
            _ => {}
        }
        if !slot.state.is_empty() {
            plugin.load_state(&slot.state).map_err(error)?;
        }
        plugin.start_processing().map_err(error)?;
        let buffers = plugin.create_bus_audio_buffers(BLOCK).map_err(error)?;
        let link = plugin.control_link();
        let plugin = Arc::new(Mutex::new(plugin));
        let bridge = Bridge {
            plugin: plugin.clone(),
            buffers,
            events: Vec::with_capacity(256),
            bpm: 0.0,
            offline: Some(self.offline.clone()),
        };
        let mut loaded = Loaded {
            window: None,
            plugin,
            link,
            name: slot.name.clone(),
            path: slot.path.clone(),
            has_gui: info.has_gui,
            params: Vec::new(),
        };
        loaded.refresh_params();
        self.failed.remove(&slot.id);
        self.last_id = self.last_id.max(slot.id);
        self.loaded.insert(slot.id, loaded);
        Ok(Box::new(bridge))
    }

    fn unload(&mut self, id: SlotId) {
        if let Some(mut loaded) = self.loaded.remove(&id) {
            loaded.window = None;
            self.retired.push(loaded.plugin);
        }
        if self.selected == Some(id) {
            self.selected = None;
        }
    }

    /// Samakan plugin yang termuat dengan isi proyek. Mengembalikan jembatan
    /// baru, nomor yang harus dilepas mesin, dan pesan kesalahan.
    #[allow(clippy::type_complexity)]
    pub fn reconcile(
        &mut self,
        project: &Project,
    ) -> (Vec<(SlotId, Box<dyn Processor>)>, Vec<SlotId>, Vec<String>) {
        let mut wanted: Vec<(&Slot, Kind)> = Vec::new();
        for c in &project.channels {
            if let Instrument::Plugin(s) = &c.instrument {
                wanted.push((s, Kind::Instrument));
            }
        }
        for t in &project.mixer {
            wanted.extend(t.plugins.iter().map(|s| (s, Kind::Effect)));
        }
        let keeps =
            |id: &SlotId, l: &Loaded| wanted.iter().any(|(s, _)| s.id == *id && s.path == l.path);
        let gone: Vec<SlotId> = self
            .loaded
            .iter()
            .filter(|(id, l)| !keeps(id, l))
            .map(|(&id, _)| id)
            .collect();
        gone.iter().for_each(|&id| self.unload(id));
        self.failed
            .retain(|id, _| wanted.iter().any(|(s, _)| s.id == *id));

        let (mut added, mut errors) = (Vec::new(), Vec::new());
        for (slot, kind) in wanted {
            if self.loaded.contains_key(&slot.id) || self.failed.contains_key(&slot.id) {
                continue;
            }
            match self.load(slot, kind) {
                Ok(p) => added.push((slot.id, p)),
                Err(e) => {
                    errors.push(e.clone());
                    self.failed.insert(slot.id, e);
                }
            }
        }
        (added, gone, errors)
    }

    /// Lepas semuanya, misalnya sebelum membuka proyek lain.
    pub fn unload_all(&mut self) -> Vec<SlotId> {
        let ids: Vec<SlotId> = self.loaded.keys().copied().collect();
        ids.iter().for_each(|&id| self.unload(id));
        self.failed.clear();
        self.last_id = 0;
        ids
    }

    /// Salin state plugin yang termuat ke proyek, sebelum disimpan.
    pub fn capture(&self, project: &mut Project) -> Result<(), String> {
        for slot in project.slots_mut() {
            if let Some(l) = self.loaded.get(&slot.id) {
                let state = lock(&l.plugin)
                    .save_state()
                    .map_err(|e| format!("{}: {e}", slot.name))?;
                slot.state = Arc::new(state);
            }
        }
        Ok(())
    }

    /// Jalankan render offline dengan plugin yang sama; pemutaran realtime
    /// didiamkan selama itu.
    pub fn render_offline<T>(&self, render: impl FnOnce(Processors) -> T) -> T {
        let mut processors = Processors::new();
        self.offline.store(true, SeqCst);
        for (&id, l) in &self.loaded {
            let Ok(buffers) = lock(&l.plugin).create_bus_audio_buffers(BLOCK) else {
                continue;
            };
            let mut bridge = Bridge {
                plugin: l.plugin.clone(),
                buffers,
                events: Vec::with_capacity(256),
                bpm: 0.0,
                offline: None,
            };
            // Lepas not yang mungkin masih tertahan.
            if bridge.buffers.inputs.is_empty() {
                (0..128).for_each(|key| bridge.note_off(0, key));
            }
            processors.insert(id, Box::new(bridge));
        }
        let result = render(processors);
        self.offline.store(false, SeqCst);
        result
    }

    /// Dipanggil tiap frame GUI. `true` bila plugin mengubah pengaturannya.
    pub fn service(&mut self) -> bool {
        self.retired.retain(|p| Arc::strong_count(p) > 1);
        let mut changed = false;
        for l in self.loaded.values_mut() {
            if let Some(link) = &l.link {
                link.service();
                link.take_host_notifications();
                changed |= link.take_dirty();
            }
            let Some(window) = &l.window else { continue };
            if let Some(link) = &l.link {
                link.service_run_loop();
            }
            let _ = window.service_platform_events();
            let closed = window.closed_by_user();
            let edits = {
                let mut plugin = lock(&l.plugin);
                let _ = plugin.service_host_requests();
                plugin.get_parameter_changes()
            };
            // Saat jendela dibuka, plugin juga melaporkan nilai yang tidak
            // berubah; itu tidak boleh menandai proyek "belum disimpan".
            for (id, value) in edits {
                if let Some(p) = l.params.iter_mut().find(|p| p.id == id) {
                    changed |= (p.value - value).abs() > 1e-6;
                    p.value = value;
                }
            }
            if closed {
                l.window = None;
            }
        }
        changed
    }

    pub fn window_open(&self) -> bool {
        self.loaded.values().any(|l| l.window.is_some())
    }

    /// Panel parameter plugin terpilih. `true` bila ada yang diubah.
    pub fn panel(&mut self, ctx: &egui::Context, status: &mut String) -> bool {
        let Some(id) = self.selected else {
            return false;
        };
        let Some(l) = self.loaded.get_mut(&id) else {
            if let Some(e) = self.failed.get(&id) {
                *status = e.clone();
            }
            self.selected = None;
            return false;
        };
        let search = &mut self.search;
        let mut open = true;
        let mut changed = false;
        egui::Window::new(format!("Plugin: {}", l.name))
            .id(egui::Id::unique("plugin_panel"))
            .open(&mut open)
            .default_width(420.0)
            .default_pos([460.0, 140.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let button = egui::Button::new("Jendela asli plugin");
                    if ui.add_enabled(l.has_gui, button).clicked()
                        && let Err(e) = l.open_window()
                    {
                        *status = format!("Jendela plugin gagal dibuka: {e}");
                    }
                    if ui.button("Segarkan").clicked() {
                        l.refresh_params();
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Cari");
                    ui.text_edit_singleline(search);
                });
                let needle = search.to_lowercase();
                let shown: Vec<usize> = (0..l.params.len())
                    .filter(|&i| l.params[i].name.to_lowercase().contains(&needle))
                    .collect();
                if shown.is_empty() {
                    ui.weak("Tidak ada parameter.");
                    return;
                }
                let height = ui.spacing().interact_size.y;
                egui::ScrollArea::vertical().max_height(300.0).show_rows(
                    ui,
                    height,
                    shown.len(),
                    |ui, rows| {
                        let mut plugin = lock(&l.plugin);
                        for &i in &shown[rows] {
                            let p = &mut l.params[i];
                            ui.horizontal(|ui| {
                                let mut value = p.value;
                                let mut slider =
                                    Slider::new(&mut value, 0.0..=1.0).show_value(false);
                                if p.step_count > 0 {
                                    slider = slider.step_by(1.0 / p.step_count as f64);
                                }
                                if ui.add(slider).changed()
                                    && plugin.set_parameter(p.id, value).is_ok()
                                {
                                    p.value = value;
                                    changed = true;
                                }
                                let text = plugin
                                    .format_parameter(p.id, p.value)
                                    .map(tidy)
                                    .unwrap_or_else(|_| format!("{:.2}", p.value));
                                ui.label(format!("{}: {text} {}", p.name, p.unit));
                            });
                        }
                    },
                );
            });
        if !open {
            self.selected = None;
        }
        changed
    }
}
