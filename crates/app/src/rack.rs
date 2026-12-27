//! Tampilan Channel Rack (step sequencer), pemilih pattern, dan piano roll.
use daw_core::Mode;
use daw_core::engine::Recorded;
use daw_core::mixer::INSERTS;
use daw_core::plugin::SlotId;
use daw_core::project::{Channel, Instrument, Lane, MAX_STEPS, Note, Project, ROOT};
use daw_core::synth::{Synth, Wave};
use eframe::egui::{self, Color32, DragValue, Sense, Stroke, Vec2};

use crate::piano::PianoRoll;
use crate::vst::PluginFile;

/// Permintaan yang harus ditangani App.
pub enum Action {
    PlayStop,
    Play(Mode),
    Preview(usize, u8),
    AddFile,
    AddFromEditor,
    Render(usize),
    RenderSong,
    /// Instrumen VST3 baru.
    AddInstrument(PluginFile),
    /// Insert efek VST3 pada track mixer.
    AddEffect(usize, PluginFile),
    OpenPlugin(SlotId),
    RescanPlugins,
    AddPluginFolder,
}

pub struct Rack {
    pub project: Project,
    /// Ada perubahan yang perlu dikirim ke thread audio.
    pub changed: bool,
    /// Proyek pernah diubah (untuk konfirmasi sebelum menutup).
    pub dirty: bool,
    loops: usize,
    /// Track yang efeknya sedang tampil di Mixer.
    pub mix_selected: usize,
    /// Instrumen untuk MIDI/keyboard PC di luar piano roll.
    pub live_channel: usize,
    /// Tab Channel Rack sedang tampil (piano roll terlihat).
    pub visible: bool,
    pub auto_selected: usize,
    /// Titik automasi yang sedang ditarik.
    pub auto_drag: Option<usize>,
    piano: Option<PianoRoll>,
    /// Clipboard not piano roll (bisa disalin lintas channel/pattern).
    note_clipboard: Vec<Note>,
    /// Plugin yang terpasang di komputer, dan slot yang gagal dimuat.
    pub plugins: Vec<PluginFile>,
    pub broken: Vec<SlotId>,
}

impl Rack {
    pub fn new() -> Self {
        Self {
            project: Project::demo(),
            changed: false,
            dirty: false,
            loops: 4,
            mix_selected: 0,
            live_channel: 0,
            visible: false,
            auto_selected: 0,
            auto_drag: None,
            piano: None,
            note_clipboard: Vec::new(),
            plugins: Vec::new(),
            broken: Vec::new(),
        }
    }

    /// Ganti seluruh proyek (baru atau dibuka dari file).
    pub fn replace(&mut self, project: Project) {
        self.project = project;
        self.piano = None;
        self.changed = true;
        self.dirty = false;
    }

    pub fn piano_channel(&self) -> Option<usize> {
        self.piano
            .as_ref()
            .filter(|_| self.visible)
            .map(|p| p.channel)
    }

    /// Instrumen yang dimainkan: piano roll yang terbuka, atau pilihan pengguna.
    pub fn target_channel(&self) -> usize {
        let last = self.project.channels.len().saturating_sub(1);
        self.piano_channel().unwrap_or(self.live_channel).min(last)
    }

    /// Masukkan not hasil rekaman ke pattern.
    pub fn add_recorded(&mut self, r: Recorded) {
        let open = self.piano.as_ref().is_some_and(|p| p.channel == r.channel);
        let lane = self
            .project
            .patterns
            .get_mut(r.pattern)
            .and_then(|p| p.lanes.get_mut(r.channel));
        if let Some(lane) = lane {
            lane.steps_to_notes();
            lane.add_note(r.note);
            if !open {
                lane.notes_to_steps();
            }
            self.touch();
        }
    }

    pub fn touch(&mut self) {
        self.changed = true;
        self.dirty = true;
    }

    pub fn show(&mut self, ui: &mut egui::Ui, step: Option<usize>) -> Option<Action> {
        let mut action = None;
        let mut changed = false;
        self.transport(ui, step, &mut action, &mut changed);
        self.pattern_bar(ui, &mut changed);
        ui.separator();
        if self.piano.is_some() {
            self.piano_view(ui, step, &mut action, &mut changed);
        } else {
            self.channels(ui, step, &mut action, &mut changed);
        }
        if changed {
            self.touch();
        }
        action
    }

    fn transport(
        &mut self,
        ui: &mut egui::Ui,
        step: Option<usize>,
        action: &mut Option<Action>,
        changed: &mut bool,
    ) {
        ui.horizontal_wrapped(|ui| {
            let label = if step.is_some() {
                "■ Stop"
            } else {
                "▶ Putar"
            };
            if ui.button(label).clicked() {
                *action = Some(Action::PlayStop);
            }
            let p = &mut self.project;
            ui.label("BPM");
            let bpm = DragValue::new(&mut p.bpm).range(40.0..=260.0).speed(0.5);
            *changed |= ui.add(bpm).changed();
            ui.label("Swing");
            let swing = DragValue::new(&mut p.swing).range(0.0..=0.5).speed(0.005);
            *changed |= ui.add(swing).changed();
            ui.label("Master");
            let master = DragValue::new(&mut p.mixer[0].volume)
                .range(0.0..=1.0)
                .speed(0.01);
            *changed |= ui.add(master.fixed_decimals(2)).changed();
            ui.separator();
            if ui.button("+ Synth").clicked() {
                let n = p.channels.len() + 1;
                let synth = Instrument::Synth(Synth::lead());
                p.add_channel(Channel::new(format!("Synth {n}"), synth));
                *changed = true;
            }
            if ui.button("+ Sampel dari file").clicked() {
                *action = Some(Action::AddFile);
            }
            if ui.button("+ Dari editor").clicked() {
                *action = Some(Action::AddFromEditor);
            }
            plugin_menu(ui, "+ VST3", &self.plugins, action, Action::AddInstrument);
            ui.separator();
            ui.label("Ulang");
            ui.add(DragValue::new(&mut self.loops).range(1..=64));
            if ui.button("Render ke editor").clicked() {
                *action = Some(Action::Render(self.loops));
            }
        });
    }

    fn pattern_bar(&mut self, ui: &mut egui::Ui, changed: &mut bool) {
        ui.horizontal_wrapped(|ui| {
            let p = &mut self.project;
            for i in 0..p.patterns.len() {
                let label = ui.selectable_label(p.current == i, &p.patterns[i].name);
                if label.clicked() && p.current != i {
                    p.current = i;
                    *changed = true;
                }
            }
            if ui.button("+").on_hover_text("Pattern baru").clicked() {
                p.add_pattern();
                *changed = true;
            }
            if ui.button("Duplikat").clicked() {
                p.duplicate_pattern();
                *changed = true;
            }
            let can_remove = p.patterns.len() > 1;
            if ui
                .add_enabled(can_remove, egui::Button::new("Hapus pattern"))
                .clicked()
            {
                p.remove_pattern();
                *changed = true;
            }
            ui.separator();
            let pattern = &mut p.patterns[p.current];
            ui.label("Nama");
            let edit = egui::TextEdit::singleline(&mut pattern.name).desired_width(100.0);
            *changed |= ui.add(edit).changed();
            ui.label("Step");
            for n in [16, 32, MAX_STEPS] {
                *changed |= ui
                    .selectable_value(&mut pattern.length, n, n.to_string())
                    .changed();
            }
        });
    }

    fn piano_view(
        &mut self,
        ui: &mut egui::Ui,
        step: Option<usize>,
        action: &mut Option<Action>,
        changed: &mut bool,
    ) {
        let Some(piano) = &mut self.piano else { return };
        let i = piano.channel;
        let p = &mut self.project;
        let mut close = false;
        ui.horizontal_wrapped(|ui| {
            close = ui.button("← Rack").clicked();
            ui.strong(&p.channels[i].name);
            let c = &mut p.channels[i];
            if matches!(c.instrument, Instrument::Sampler(_)) {
                *changed |= ui
                    .checkbox(&mut c.cut, "Potong sesuai panjang not")
                    .changed();
            }
            match &mut p.channels[i].instrument {
                Instrument::Synth(s) => *changed |= synth_controls(ui, s),
                Instrument::Plugin(s) => {
                    if ui.button("🎛 Atur plugin").clicked() {
                        *action = Some(Action::OpenPlugin(s.id));
                    }
                }
                Instrument::Sampler(_) => {}
            }
            if ui.button("Kosongkan not").clicked() {
                p.patterns[p.current].lanes[i] = Lane::default();
                *changed = true;
            }
        });
        let pattern = &mut p.patterns[p.current];
        // Juga berlaku setelah pindah pattern dengan piano roll terbuka.
        *changed |= pattern.lanes[i].steps_to_notes();
        *changed |= piano.toolbar(
            ui,
            &mut pattern.lanes[i],
            pattern.length,
            step,
            &mut self.note_clipboard,
        );
        let out = piano.show(
            ui,
            &mut pattern.lanes[i],
            pattern.length,
            step,
            &mut self.note_clipboard,
        );
        *changed |= out.changed;
        if let Some(pitch) = out.preview {
            *action = Some(Action::Preview(i, pitch));
        }
        if close {
            for pattern in &mut p.patterns {
                pattern.lanes[i].notes_to_steps();
            }
            *changed = true;
            self.piano = None;
        }
    }

    fn channels(
        &mut self,
        ui: &mut egui::Ui,
        step: Option<usize>,
        action: &mut Option<Action>,
        changed: &mut bool,
    ) {
        let mut remove = None;
        let p = &mut self.project;
        let pattern = &mut p.patterns[p.current];
        let length = pattern.length;
        egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
            egui::Grid::new("rack").spacing([6.0, 6.0]).show(ui, |ui| {
                for title in ["Instrumen", "M", "S", "Vol", "Pan", "Nada", "Mix", "Roll"] {
                    ui.weak(title);
                }
                ui.end_row();
                let rows = p.channels.iter_mut().zip(&mut pattern.lanes);
                for (i, (c, lane)) in rows.enumerate() {
                    ui.horizontal(|ui| {
                        let name = egui::Button::new(&c.name).truncate();
                        if ui.add_sized([100.0, 24.0], name).clicked() {
                            *action = Some(Action::Preview(i, ROOT));
                        }
                        let Instrument::Plugin(s) = &c.instrument else {
                            return;
                        };
                        let broken = self.broken.contains(&s.id);
                        let icon = if broken { "⚠" } else { "🎛" };
                        if ui.button(icon).on_hover_text("Plugin VST3").clicked() {
                            *action = Some(Action::OpenPlugin(s.id));
                        }
                    });
                    *changed |= ui.toggle_value(&mut c.mute, "M").changed();
                    *changed |= ui.toggle_value(&mut c.solo, "S").changed();
                    let vol = DragValue::new(&mut c.volume).range(0.0..=1.0).speed(0.01);
                    *changed |= ui.add(vol.fixed_decimals(2)).changed();
                    let pan = DragValue::new(&mut c.pan).range(-1.0..=1.0).speed(0.01);
                    *changed |= ui.add(pan.fixed_decimals(2)).changed();
                    let pitch = DragValue::new(&mut c.pitch).range(-24.0..=24.0).speed(0.1);
                    *changed |= ui.add(pitch.fixed_decimals(0)).changed();
                    let route = DragValue::new(&mut c.route).range(0..=INSERTS).speed(0.05);
                    *changed |= ui
                        .add(route)
                        .on_hover_text("Track mixer (0 = master)")
                        .changed();
                    if ui.button("🎹").on_hover_text("Piano roll").clicked() {
                        self.piano = Some(PianoRoll::new(i));
                    }
                    ui.horizontal(|ui| {
                        if lane.notes.is_empty() {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            for (s, on) in lane.steps.iter_mut().take(length).enumerate() {
                                if s > 0 && s % 4 == 0 {
                                    ui.add_space(5.0);
                                }
                                *changed |= step_button(ui, on, s, step == Some(s));
                            }
                        } else if note_preview(ui, lane, length, step) {
                            self.piano = Some(PianoRoll::new(i));
                        }
                    });
                    if ui
                        .small_button("✖")
                        .on_hover_text("Hapus channel")
                        .clicked()
                    {
                        remove = Some(i);
                    }
                    ui.end_row();
                }
            });
        });
        if let Some(i) = remove {
            p.remove_channel(i);
            *changed = true;
        }
    }
}

/// Menu pilih plugin, dengan pindai ulang dan tambah folder.
pub fn plugin_menu(
    ui: &mut egui::Ui,
    label: &str,
    plugins: &[PluginFile],
    action: &mut Option<Action>,
    pick: impl Fn(PluginFile) -> Action,
) {
    ui.menu_button(label, |ui| {
        if ui.button("Pindai ulang").clicked() {
            *action = Some(Action::RescanPlugins);
        }
        if ui.button("Tambah folder…").clicked() {
            *action = Some(Action::AddPluginFolder);
        }
        ui.separator();
        if plugins.is_empty() {
            ui.weak("Tidak ada plugin VST3.");
        }
        egui::ScrollArea::vertical()
            .max_height(320.0)
            .show(ui, |ui| {
                for p in plugins {
                    let hint = p.path.to_string_lossy();
                    if ui.button(&p.name).on_hover_text(hint).clicked() {
                        *action = Some(pick(p.clone()));
                        ui.close();
                    }
                }
            });
    });
}

fn synth_controls(ui: &mut egui::Ui, s: &mut Synth) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt("wave")
        .width(80.0)
        .selected_text(s.wave.label())
        .show_ui(ui, |ui| {
            for w in Wave::ALL {
                changed |= ui.selectable_value(&mut s.wave, w, w.label()).changed();
            }
        });
    let mut knob = |ui: &mut egui::Ui, label: &str, v: &mut f32, min: f32, max: f32| {
        ui.label(label);
        let speed = (max - min) / 300.0;
        changed |= ui
            .add(DragValue::new(v).range(min..=max).speed(speed))
            .changed();
    };
    knob(ui, "Cutoff", &mut s.cutoff, 50.0, 18_000.0);
    knob(ui, "A", &mut s.attack, 0.001, 2.0);
    knob(ui, "D", &mut s.decay, 0.001, 2.0);
    knob(ui, "S", &mut s.sustain, 0.0, 1.0);
    knob(ui, "R", &mut s.release, 0.002, 3.0);
    changed
}

/// Gambaran mini isi piano roll; `true` bila diklik.
fn note_preview(ui: &mut egui::Ui, lane: &Lane, length: usize, step: Option<usize>) -> bool {
    // Selebar deretan tombol step.
    let width = length as f32 * 23.0 - 3.0 + ((length - 1) / 4) as f32 * 5.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::click());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, Color32::from_gray(45));
    let low = lane.notes.iter().map(|n| n.pitch).min().unwrap_or(ROOT);
    let high = lane.notes.iter().map(|n| n.pitch).max().unwrap_or(ROOT);
    let span = (high - low).max(1) as f32;
    let unit = width / length as f32;
    for n in lane.notes.iter().filter(|n| n.start < length) {
        let x = rect.left() + n.start as f32 * unit;
        let y = rect.bottom() - 5.0 - (n.pitch - low) as f32 / span * 20.0;
        let end = x + n.len.min(length - n.start) as f32 * unit - 1.0;
        painter.line_segment(
            [egui::pos2(x, y), egui::pos2(end, y)],
            Stroke::new(3.0, Color32::from_rgb(150, 220, 120)),
        );
    }
    if let Some(s) = step {
        let x = rect.left() + s as f32 * unit;
        painter.vline(x, rect.y_range(), Stroke::new(2.0, Color32::LIGHT_GREEN));
    }
    response.on_hover_text("Buka piano roll").clicked()
}

fn step_button(ui: &mut egui::Ui, on: &mut bool, index: usize, playing: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(20.0, 28.0), Sense::click());
    if response.clicked() {
        *on = !*on;
    }
    // Warna selang-seling per ketukan.
    let fill = match (*on, (index / 4).is_multiple_of(2)) {
        (true, _) => Color32::from_rgb(255, 160, 60),
        (false, true) => Color32::from_gray(70),
        (false, false) => Color32::from_rgb(90, 55, 55),
    };
    ui.painter().rect_filled(rect, 3.0, fill);
    if playing {
        ui.painter().rect_stroke(
            rect,
            3.0,
            Stroke::new(2.0, Color32::LIGHT_GREEN),
            egui::StrokeKind::Inside,
        );
    }
    response.clicked()
}
