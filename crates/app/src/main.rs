mod automation_view;
mod live;
mod mixer_view;
mod piano;
mod player;
mod playlist;
mod rack;
mod recorder;
mod vst;
mod waveform;

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use daw_core::mixer::TRACK_COUNT;
use daw_core::plugin::Slot;
use daw_core::project::{Channel, Instrument};
use daw_core::{Clip, Editor, Mode, Project, decode, engine, file, wav};
use eframe::egui::{self, Key, Modifiers};
use live::Live;
use player::Player;
use rack::{Action, Rack};
use recorder::Recorder;
use vst::{Kind, PluginFile, Vst};

#[derive(Clone, Copy)]
enum Cmd {
    New,
    Open,
    Record,
    Save,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    Delete,
    Trim,
    Silence,
    FadeIn,
    FadeOut,
    Normalize,
    Reverse,
    Louder,
    Quieter,
    SelectAll,
    Fit,
    PlayStop,
}

const APP_ICON_PNG: &[u8] = include_bytes!("../../../assets/icon.png");

struct App {
    editor: Editor,
    view: waveform::View,
    sel: Range<usize>,
    player: Result<Player, String>,
    looping: bool,
    name: String,
    dirty: bool,
    status: String,
    /// Aksi yang menunggu konfirmasi karena ada perubahan belum disimpan.
    pending: Option<Pending>,
    allow_close: bool,
    recorder: Option<Recorder>,
    rack: Rack,
    tab: Tab,
    /// File proyek yang sedang dibuka.
    project_path: Option<PathBuf>,
    /// Mode sequencer terakhir, dipakai Spasi di tab Mixer.
    mode: Mode,
    /// Level meter mixer.
    levels: [f32; TRACK_COUNT],
    live: Live,
    /// Sedang merekam not ke pattern.
    note_record: bool,
    /// Ikon aplikasi untuk ditampilkan di bar atas.
    logo: Option<egui::TextureHandle>,
    /// Harus setelah `player`, agar thread audio berhenti lebih dulu.
    vst: Vst,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Editor,
    Rack,
    Playlist,
    Mixer,
    Automation,
}

#[derive(Clone, Copy, PartialEq)]
enum Pending {
    Render(usize),
    RenderSong,
    NewProject,
    OpenProject,
    New,
    Open,
    Close,
}

impl App {
    fn new(file: Option<PathBuf>) -> Self {
        let mut rack = Rack::new();
        let player = Player::new(Arc::new(rack.project.clone()));
        let vst = Vst::new(player.as_ref().map_or(48_000, |p| p.rate));
        rack.plugins = vst.files.clone();
        let mut app = Self {
            editor: Editor::new(Clip::demo(48_000)),
            view: Default::default(),
            sel: 0..0,
            player,
            vst,
            looping: false,
            name: "demo".into(),
            dirty: false,
            status: "Demo dimuat. Spasi = putar/stop.".into(),
            pending: None,
            allow_close: false,
            recorder: None,
            rack,
            tab: Tab::Editor,
            project_path: None,
            mode: Mode::Pattern,
            levels: [0.0; TRACK_COUNT],
            live: Live::new(),
            note_record: false,
            logo: None,
        };
        if let Err(e) = &app.player {
            app.status = format!("Audio tidak aktif: {e}");
        }
        if let Some(path) = file {
            if path.extension().is_some_and(|e| e == "rdaw") {
                app.load_project(&path);
                app.tab = Tab::Playlist;
            } else {
                app.load(&path);
            }
        }
        app
    }

    fn load(&mut self, path: &Path) {
        match decode::load(path) {
            Ok(clip) => {
                self.stop();
                self.editor.load(clip);
                self.view.fit();
                self.sel = 0..0;
                self.dirty = false;
                self.name = path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into();
                self.status = format!("Dibuka: {}", path.display());
            }
            Err(e) => self.status = format!("Gagal membuka: {e}"),
        }
    }

    fn open_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Audio", decode::EXTENSIONS)
            .pick_file()
        {
            self.load(&path);
        }
    }

    fn save_dialog(&mut self) {
        let dialog = rfd::FileDialog::new()
            .add_filter("WAV", &["wav"])
            .set_file_name(format!("{}-edit.wav", self.name));
        if let Some(path) = dialog.save_file() {
            match wav::save(&path, self.editor.clip()) {
                Ok(()) => {
                    self.dirty = false;
                    self.status = format!("Disimpan: {}", path.display());
                }
                Err(e) => self.status = format!("Gagal menyimpan: {e}"),
            }
        }
    }

    fn new_document(&mut self) {
        self.stop();
        self.editor.load(Clip::new(48_000, vec![Vec::new()]));
        self.view.fit();
        self.sel = 0..0;
        self.dirty = false;
        self.name = "baru".into();
        self.status = "Dokumen kosong. Tekan Rekam atau Buka.".into();
    }

    fn toggle_record(&mut self) {
        let Some(recorder) = self.recorder.take() else {
            self.stop();
            match Recorder::start() {
                Ok(r) => self.recorder = Some(r),
                Err(e) => self.status = format!("Gagal merekam: {e}"),
            }
            return;
        };
        let take = recorder.finish();
        if take.is_empty() {
            self.status = "Tidak ada suara yang terekam.".into();
            return;
        }
        let was_empty = self.editor.clip().is_empty();
        self.sel = self.editor.insert(self.sel.clone(), &take);
        if was_empty {
            self.view.fit();
        }
        self.dirty = true;
        self.status = "Rekaman disisipkan.".into();
    }

    /// Rack mengulang pattern, Playlist memutar lagu, Mixer memakai yang terakhir.
    fn play_sequence(&mut self) {
        let mode = match self.tab {
            Tab::Playlist | Tab::Automation => Mode::Song,
            Tab::Mixer => self.mode,
            _ => Mode::Pattern,
        };
        self.mode = mode;
        self.sync_project();
        if let Ok(p) = &self.player {
            if p.step().is_some() {
                p.stop();
            } else if mode == Mode::Song && self.rack.project.playlist.is_empty() {
                self.status = "Playlist masih kosong. Klik kotak untuk menaruh pattern.".into();
            } else {
                p.start_sequence(mode);
            }
        }
    }

    fn set_project(&mut self, project: Project, path: Option<PathBuf>) {
        self.stop();
        for id in self.vst.unload_all() {
            if let Ok(p) = &self.player {
                p.remove_plugin(id);
            }
        }
        self.rack.replace(project);
        self.project_path = path;
        self.sync_project();
    }

    fn load_project(&mut self, path: &Path) {
        match file::load(path) {
            Ok(project) => {
                self.set_project(project, Some(path.to_owned()));
                self.status = match self.vst.failed.values().next() {
                    Some(e) => format!(
                        "Proyek dibuka, {} plugin tidak dimuat: {e}",
                        self.vst.failed.len()
                    ),
                    None => format!("Proyek dibuka: {}", path.display()),
                };
            }
            Err(e) => self.status = format!("Gagal membuka proyek: {e}"),
        }
    }

    fn open_project_dialog(&mut self) {
        let dialog = rfd::FileDialog::new().add_filter("Proyek Rooty Loops", &["rdaw"]);
        if let Some(path) = dialog.pick_file() {
            self.load_project(&path);
        }
    }

    fn save_project(&mut self, save_as: bool) {
        let known = self.project_path.clone().filter(|_| !save_as);
        let Some(mut path) = known.or_else(|| {
            rfd::FileDialog::new()
                .add_filter("Proyek Rooty Loops", &["rdaw"])
                .set_file_name("lagu.rdaw")
                .save_file()
        }) else {
            return;
        };
        if path.extension().is_none() {
            path.set_extension("rdaw");
        }
        let saved = self
            .vst
            .capture(&mut self.rack.project)
            .and_then(|()| file::save(&path, &self.rack.project));
        match saved {
            Ok(()) => {
                self.rack.dirty = false;
                self.status = format!("Proyek disimpan: {}", path.display());
                self.project_path = Some(path);
            }
            Err(e) => self.status = format!("Gagal menyimpan proyek: {e}"),
        }
    }

    fn new_project(&mut self) {
        self.set_project(Project::empty(), None);
        self.status = "Proyek baru.".into();
    }

    fn render_song(&mut self) {
        if self.rack.project.playlist.is_empty() {
            self.status = "Playlist masih kosong.".into();
            return;
        }
        self.stop();
        let clip = self.render_with(Mode::Song, 1);
        self.show_render(clip, "lagu".into());
    }

    fn render_pattern(&mut self, loops: usize) {
        self.stop();
        let clip = self.render_with(Mode::Pattern, loops);
        let name = self.rack.project.pattern().name.clone();
        self.show_render(clip, name);
    }

    fn render_with(&mut self, mode: Mode, loops: usize) -> Clip {
        self.sync_project();
        let project = Arc::new(self.rack.project.clone());
        let rate = self.vst.rate();
        self.vst
            .render_offline(|p| engine::render_with(project, rate, mode, loops, p))
    }

    /// Muat plugin yang dipilih lalu tambahkan sebagai instrumen atau insert.
    fn add_plugin(&mut self, file: PluginFile, track: Option<usize>) {
        let slot = Slot {
            id: self.vst.next_id(&self.rack.project),
            name: file.name.clone(),
            path: file.path.to_string_lossy().into(),
            bypass: false,
            state: Default::default(),
        };
        let kind = match track {
            Some(_) => Kind::Effect,
            None => Kind::Instrument,
        };
        let processor = match self.vst.load(&slot, kind) {
            Ok(p) => p,
            Err(e) => {
                self.status = format!("Gagal memuat plugin: {e}");
                return;
            }
        };
        if let Ok(p) = &self.player {
            p.add_plugin(slot.id, processor);
        }
        self.vst.selected = Some(slot.id);
        self.status = format!("Plugin dimuat: {}", slot.name);
        match track {
            Some(t) => self.rack.project.mixer[t].plugins.push(slot),
            None => {
                let mut channel = Channel::new(file.name, Instrument::Plugin(slot));
                channel.route = 0;
                self.rack.project.add_channel(channel);
                self.rack.live_channel = self.rack.project.channels.len() - 1;
            }
        }
        self.rack.touch();
    }

    fn show_render(&mut self, clip: Clip, name: String) {
        self.editor.load(clip);
        self.view.fit();
        self.sel = 0..0;
        self.dirty = true;
        self.name = name;
        self.status = "Hasil render siap. Tekan Simpan untuk ekspor WAV.".into();
        self.tab = Tab::Editor;
    }

    fn add_channel(&mut self, name: String, sample: Clip) {
        self.rack
            .project
            .add_channel(Channel::sampler(name, sample));
        self.rack.touch();
    }

    fn rack_action(&mut self, action: Action) {
        match action {
            Action::PlayStop => self.play_sequence(),
            Action::Play(mode) => {
                self.mode = mode;
                self.play_sequence();
            }
            Action::Preview(i, pitch) => {
                // Kirim dulu perubahan agar channel/synth terbaru yang berbunyi.
                self.sync_project();
                if let Ok(p) = &self.player {
                    p.preview(i, pitch);
                }
            }
            Action::AddFile => {
                let dialog = rfd::FileDialog::new().add_filter("Audio", decode::EXTENSIONS);
                if let Some(path) = dialog.pick_file() {
                    match decode::load(&path) {
                        Ok(clip) => {
                            let name = path.file_stem().unwrap_or_default();
                            self.add_channel(name.to_string_lossy().into(), clip);
                        }
                        Err(e) => self.status = format!("Gagal membuka: {e}"),
                    }
                }
            }
            Action::AddFromEditor => {
                // Seleksi di editor, atau seluruh clip bila tidak ada seleksi.
                let range = self.editor.clip().clamp(self.target());
                if range.is_empty() {
                    self.status = "Editor masih kosong.".into();
                    return;
                }
                let clip = self.editor.clip();
                let data = clip
                    .channels
                    .iter()
                    .map(|c| c[range.clone()].to_vec())
                    .collect();
                let sample = Clip::new(clip.sample_rate, data);
                self.add_channel(self.name.clone(), sample);
            }
            Action::Render(loops) if self.dirty => self.pending = Some(Pending::Render(loops)),
            Action::Render(loops) => self.render_pattern(loops),
            Action::RenderSong if self.dirty => self.pending = Some(Pending::RenderSong),
            Action::RenderSong => self.render_song(),
            Action::AddInstrument(file) => self.add_plugin(file, None),
            Action::AddEffect(track, file) => self.add_plugin(file, Some(track)),
            Action::OpenPlugin(id) => {
                if let Some(e) = self.vst.failed.get(&id) {
                    self.status = e.clone();
                }
                self.vst.selected = Some(id);
            }
            Action::RescanPlugins => {
                self.vst.rescan();
                self.rack.plugins = self.vst.files.clone();
                self.rack.changed = true;
                self.status = format!("{} plugin ditemukan.", self.rack.plugins.len());
            }
            Action::AddPluginFolder => {
                if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                    if let Err(e) = self.vst.add_folder(folder) {
                        self.status = format!("Folder tidak tersimpan: {e}");
                    }
                    self.rack.plugins = self.vst.files.clone();
                    self.rack.changed = true;
                }
            }
        }
    }

    fn stop(&mut self) {
        if let Ok(p) = &self.player {
            self.live.release(&p.live);
        }
        if let Ok(p) = &self.player {
            p.stop();
        }
    }

    /// Tanpa seleksi, efek berlaku ke seluruh clip.
    fn target(&self) -> Range<usize> {
        if self.sel.is_empty() {
            0..self.editor.clip().len()
        } else {
            self.sel.clone()
        }
    }

    fn run(&mut self, cmd: Cmd) {
        // Saat merekam, hanya Rekam/Spasi (stop) yang berlaku.
        if self.recorder.is_some() {
            if matches!(cmd, Cmd::Record | Cmd::PlayStop) {
                self.toggle_record();
            }
            return;
        }
        match cmd {
            Cmd::Record => self.toggle_record(),
            Cmd::New if self.dirty => self.pending = Some(Pending::New),
            Cmd::New => self.new_document(),
            Cmd::Open if self.dirty => self.pending = Some(Pending::Open),
            Cmd::Open => self.open_dialog(),
            Cmd::Save => self.save_dialog(),
            Cmd::SelectAll => self.sel = 0..self.editor.clip().len(),
            Cmd::Fit => self.view.fit(),
            Cmd::Copy => self.editor.copy(self.sel.clone()),
            Cmd::PlayStop => {
                if let Ok(p) = &self.player {
                    if p.position().is_some() {
                        p.stop();
                    } else {
                        let len = self.editor.clip().len();
                        let range = if !self.sel.is_empty() {
                            self.sel.clone()
                        } else if self.sel.start < len {
                            self.sel.start..len
                        } else {
                            0..len
                        };
                        p.play(Arc::new(self.editor.clip().clone()), range, self.looping);
                    }
                }
            }
            edit => self.edit(edit),
        }
    }

    fn edit(&mut self, cmd: Cmd) {
        self.stop();
        let sel = self.sel.clone();
        let target = self.target();
        let e = &mut self.editor;
        let noop = match cmd {
            Cmd::Undo => !e.can_undo(),
            Cmd::Redo => !e.can_redo(),
            Cmd::Cut | Cmd::Delete | Cmd::Trim => sel.is_empty(),
            Cmd::Paste => !e.has_clipboard(),
            _ => target.is_empty(),
        };
        if noop {
            return;
        }
        match cmd {
            Cmd::Undo => e.undo(),
            Cmd::Redo => e.redo(),
            Cmd::Cut => {
                e.cut(sel.clone());
                self.sel = sel.start..sel.start;
            }
            Cmd::Delete => {
                e.delete(sel.clone());
                self.sel = sel.start..sel.start;
            }
            Cmd::Paste => {
                if let Some(r) = e.paste(sel) {
                    self.sel = r;
                }
            }
            Cmd::Trim => {
                e.trim(sel.clone());
                self.sel = 0..sel.len();
                self.view.fit();
            }
            Cmd::Silence => e.silence(target),
            Cmd::FadeIn => e.fade_in(target),
            Cmd::FadeOut => e.fade_out(target),
            Cmd::Normalize => e.normalize(target),
            Cmd::Reverse => e.reverse(target),
            Cmd::Louder => e.gain_db(target, 3.0),
            Cmd::Quieter => e.gain_db(target, -3.0),
            _ => {}
        }
        self.sel = self.editor.clip().clamp(self.sel.clone());
        self.dirty = true;
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Event, KeyboardShortcut};
        const CTRL: Modifiers = Modifiers::COMMAND;
        let keys = [
            (CTRL | Modifiers::SHIFT, Key::Z, Cmd::Redo),
            (CTRL, Key::Z, Cmd::Undo),
            (CTRL, Key::Y, Cmd::Redo),
            (CTRL, Key::N, Cmd::New),
            (CTRL, Key::O, Cmd::Open),
            (Modifiers::NONE, Key::R, Cmd::Record),
            (CTRL, Key::S, Cmd::Save),
            (CTRL, Key::A, Cmd::SelectAll),
            (CTRL, Key::T, Cmd::Trim),
            (Modifiers::NONE, Key::Delete, Cmd::Delete),
            (Modifiers::NONE, Key::Space, Cmd::PlayStop),
        ];
        let mut cmds = Vec::new();
        if self.tab != Tab::Editor {
            // Di rack dan playlist: Spasi serta pintasan proyek.
            if ctx.egui_wants_keyboard_input() {
                return;
            }
            let pressed = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
            if pressed(Modifiers::NONE, Key::Space) {
                self.play_sequence();
            } else if pressed(CTRL | Modifiers::SHIFT, Key::S) {
                self.save_project(true);
            } else if pressed(CTRL, Key::S) {
                self.save_project(false);
            } else if pressed(CTRL, Key::O) {
                self.project_command(Pending::OpenProject);
            } else if pressed(CTRL, Key::N) {
                self.project_command(Pending::NewProject);
            }
            return;
        }
        ctx.input_mut(|i| {
            for (m, k, cmd) in keys {
                if i.consume_shortcut(&KeyboardShortcut::new(m, k)) {
                    cmds.push(cmd);
                }
            }
            // Ctrl+X/C/V dikirim egui sebagai event clipboard, bukan tombol.
            for event in &i.events {
                match event {
                    Event::Cut => cmds.push(Cmd::Cut),
                    Event::Copy => cmds.push(Cmd::Copy),
                    Event::Paste(_) => cmds.push(Cmd::Paste),
                    _ => {}
                }
            }
        });
        for cmd in cmds {
            self.run(cmd);
            if matches!(cmd, Cmd::Cut | Cmd::Copy) {
                Self::mark_clipboard(ctx);
            }
        }
    }

    /// egui hanya mengirim event Paste (Ctrl+V) bila clipboard sistem berisi teks,
    /// jadi isi penanda setiap kali audio disalin.
    fn mark_clipboard(ctx: &egui::Context) {
        ctx.copy_text("[audio Rooty Loops]".into());
    }

    fn sync_project(&mut self) {
        if !std::mem::take(&mut self.rack.changed) {
            return;
        }
        let (added, removed, errors) = self.vst.reconcile(&self.rack.project);
        self.rack.broken = self.vst.failed.keys().copied().collect();
        if let Some(e) = errors.first() {
            self.status = format!("Plugin tidak dimuat: {e}");
        }
        if let Ok(p) = &self.player {
            removed.into_iter().for_each(|id| p.remove_plugin(id));
            added.into_iter().for_each(|(id, x)| p.add_plugin(id, x));
            p.set_project(Arc::new(self.rack.project.clone()));
        }
    }

    /// Jalankan "baru"/"buka" proyek, dengan konfirmasi bila ada perubahan.
    fn project_command(&mut self, command: Pending) {
        if self.rack.dirty {
            self.pending = Some(command);
        } else if command == Pending::NewProject {
            self.new_project();
        } else {
            self.open_project_dialog();
        }
    }

    fn live_bar(&mut self, ui: &mut egui::Ui, playing: bool) {
        // Rekaman berakhir bila pemutaran berhenti.
        if self.note_record && !playing {
            self.set_note_record(false);
        }
        self.rack.visible = self.tab == Tab::Rack;
        let can_record = matches!(self.tab, Tab::Rack | Tab::Mixer);
        let sender = self.player.as_ref().ok().map(|p| p.live.clone());
        let pressed = egui::Panel::top("live")
            .show(ui, |ui| {
                self.live.show(
                    ui,
                    &mut self.rack,
                    sender.as_ref(),
                    self.note_record,
                    can_record,
                    &mut self.status,
                )
            })
            .inner;
        if let Some(s) = &sender {
            s.set_channel(self.rack.target_channel());
            if self.pending.is_none() {
                self.live.keyboard(ui.ctx(), s);
            }
        }
        if pressed {
            self.set_note_record(!self.note_record);
        }
        let recorded: Vec<_> = match &self.player {
            Ok(p) => p.take_recorded().collect(),
            Err(_) => Vec::new(),
        };
        for r in recorded {
            self.rack.add_recorded(r);
        }
        // Not MIDI tidak memicu gambar ulang, jadi periksa berkala.
        if self.live.midi_connected() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    fn set_note_record(&mut self, on: bool) {
        self.note_record = on;
        self.sync_project();
        let Ok(p) = &self.player else { return };
        p.set_recording(on);
        if on {
            // Rekaman selalu di atas pattern aktif yang diulang.
            if p.step().is_none() || self.mode != Mode::Pattern {
                self.mode = Mode::Pattern;
                p.start_sequence(Mode::Pattern);
            }
            self.status = "Merekam: mainkan MIDI atau keyboard PC.".into();
        } else {
            self.status = "Rekaman not selesai.".into();
        }
    }

    fn confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.pending else { return };
        egui::Modal::new(egui::Id::unique("confirm")).show(ctx, |ui| {
            ui.label(match pending {
                Pending::NewProject | Pending::OpenProject => {
                    "Proyek belum disimpan. Buang perubahan?"
                }
                Pending::Close => {
                    "Ada proyek atau audio yang belum disimpan. Tutup dan buang perubahan?"
                }
                _ => "Audio di editor belum disimpan. Buang perubahan?",
            });
            ui.horizontal(|ui| {
                if ui.button("Buang").clicked() {
                    self.pending = None;
                    match pending {
                        Pending::New => self.new_document(),
                        Pending::Render(loops) => self.render_pattern(loops),
                        Pending::RenderSong => self.render_song(),
                        Pending::NewProject => self.new_project(),
                        Pending::OpenProject => self.open_project_dialog(),
                        Pending::Open => self.open_dialog(),
                        Pending::Close => {
                            self.allow_close = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    }
                }
                if ui.button("Batal").clicked() {
                    self.pending = None;
                }
            });
        });
    }

    fn time(&self, frame: usize) -> String {
        let s = frame as f64 / self.editor.clip().sample_rate as f64;
        format!("{:02}:{:06.3}", s as u64 / 60, s % 60.0)
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.viewport().close_requested())
            && (self.dirty || self.rack.dirty)
            && !self.allow_close
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.pending = Some(Pending::Close);
        }
        if self.pending.is_none() {
            self.shortcuts(&ctx);
        }
        self.confirm_dialog(&ctx);
        if self.vst.service() {
            self.rack.dirty = true;
        }
        if self.tab != Tab::Editor && self.vst.panel(&ctx, &mut self.status) {
            self.rack.dirty = true;
        }
        // Jendela plugin butuh dilayani terus selama terbuka.
        if self.vst.window_open() {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }

        if let Some(r) = &mut self.recorder {
            r.poll();
            let stopped = r.error().map(|e| format!("Rekaman berhenti: {e}"));
            if stopped.is_some() || r.is_full() {
                self.toggle_record();
                if let Some(message) = stopped {
                    self.status = message;
                }
            }
            ctx.request_repaint();
        }
        let recording = self.recorder.as_ref().map(|r| (r.seconds(), r.level()));

        let mut cmd = None;
        let mut button = |ui: &mut egui::Ui, label: &str, c: Cmd| {
            if ui.button(label).clicked() {
                cmd = Some(c);
            }
        };
        let playhead = self.player.as_ref().ok().and_then(Player::position);
        let mut tab = self.tab;
        egui::Panel::top("tabs").show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(logo) = &self.logo {
                    ui.add(egui::Image::new(logo).fit_to_exact_size(egui::vec2(20.0, 20.0)));
                }
                ui.strong("Rooty Loops");
                ui.separator();
                ui.add_enabled_ui(recording.is_none(), |ui| {
                    ui.selectable_value(&mut tab, Tab::Editor, "Editor suara");
                    ui.selectable_value(&mut tab, Tab::Rack, "Channel Rack");
                    ui.selectable_value(&mut tab, Tab::Playlist, "Playlist");
                    ui.selectable_value(&mut tab, Tab::Mixer, "Mixer");
                    ui.selectable_value(&mut tab, Tab::Automation, "Automasi");
                    ui.separator();
                    if ui.button("Proyek baru").clicked() {
                        self.project_command(Pending::NewProject);
                    }
                    if ui.button("Buka proyek").clicked() {
                        self.project_command(Pending::OpenProject);
                    }
                    if ui.button("Simpan proyek").clicked() {
                        self.save_project(false);
                    }
                    if ui.button("Simpan sebagai").clicked() {
                        self.save_project(true);
                    }
                });
                let name = self.project_path.as_deref().and_then(Path::file_name);
                ui.weak(format!(
                    "{}{}",
                    name.map_or("belum disimpan".into(), |n| n.to_string_lossy()),
                    if self.rack.dirty { " *" } else { "" }
                ));
            });
        });
        if tab != self.tab {
            // Pindah ke/dari Mixer tidak menghentikan musik.
            if tab == Tab::Editor
                || (tab == Tab::Rack && self.mode == Mode::Song)
                || (matches!(tab, Tab::Playlist | Tab::Automation) && self.mode == Mode::Pattern)
                || self.tab == Tab::Editor
            {
                self.stop();
            }
            self.tab = tab;
        }
        if self.tab != Tab::Editor {
            let step = self.player.as_ref().ok().and_then(Player::step);
            egui::Panel::bottom("rack_status").show(ui, |ui| ui.label(&self.status));
            self.live_bar(ui, step.is_some());
            let peaks = self.player.as_ref().map(Player::take_peaks);
            for (level, peak) in self.levels.iter_mut().zip(peaks.unwrap_or_default()) {
                *level = peak.max(*level * 0.85);
            }
            let action = egui::CentralPanel::default()
                .show(ui, |ui| match self.tab {
                    Tab::Playlist => playlist::show(ui, &mut self.rack, step),
                    Tab::Automation => automation_view::show(ui, &mut self.rack, step),
                    Tab::Mixer => {
                        mixer_view::show(ui, &mut self.rack, &self.levels, step.is_some())
                    }
                    _ => self.rack.show(ui, step),
                })
                .inner;
            if let Some(a) = action {
                self.rack_action(a);
            }
            self.sync_project();
            // Meter tetap bergerak selama ekor efek belum hilang.
            if step.is_some() || self.levels.iter().any(|&l| l > 1e-3) {
                ctx.request_repaint();
            }
            return;
        }
        egui::Panel::top("toolbar").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                button(ui, "Baru", Cmd::New);
                button(ui, "Buka", Cmd::Open);
                button(ui, "Simpan", Cmd::Save);
                ui.separator();
                button(
                    ui,
                    if playhead.is_some() {
                        "■ Stop"
                    } else {
                        "▶ Putar"
                    },
                    Cmd::PlayStop,
                );
                ui.toggle_value(&mut self.looping, "Loop");
                let label = if recording.is_some() {
                    "■ Selesai"
                } else {
                    "● Rekam"
                };
                button(ui, label, Cmd::Record);
                if let Some((seconds, level)) = recording {
                    ui.add(
                        egui::ProgressBar::new(level)
                            .desired_width(120.0)
                            .fill(egui::Color32::from_rgb(200, 60, 60)),
                    );
                    ui.label(format!("{seconds:.1} dtk"));
                }
                ui.separator();
                button(ui, "Undo", Cmd::Undo);
                button(ui, "Redo", Cmd::Redo);
                button(ui, "Semua", Cmd::SelectAll);
                button(ui, "Paskan", Cmd::Fit);
            });
            ui.horizontal_wrapped(|ui| {
                button(ui, "Cut", Cmd::Cut);
                button(ui, "Copy", Cmd::Copy);
                button(ui, "Paste", Cmd::Paste);
                button(ui, "Hapus", Cmd::Delete);
                button(ui, "Trim", Cmd::Trim);
                ui.separator();
                button(ui, "Hening", Cmd::Silence);
                button(ui, "Fade in", Cmd::FadeIn);
                button(ui, "Fade out", Cmd::FadeOut);
                button(ui, "Normalize", Cmd::Normalize);
                button(ui, "Reverse", Cmd::Reverse);
                button(ui, "+3 dB", Cmd::Louder);
                button(ui, "-3 dB", Cmd::Quieter);
            });
        });
        egui::Panel::bottom("status").show(ui, |ui| {
            let clip = self.editor.clip();
            ui.label(format!(
                "{}{}  |  {} Hz, {} ch  |  panjang {}  |  seleksi {} – {}  |  {}",
                self.name,
                if self.dirty { " *" } else { "" },
                clip.sample_rate,
                clip.channels.len(),
                self.time(clip.len()),
                self.time(self.sel.start),
                self.time(self.sel.end),
                self.status,
            ));
        });
        egui::CentralPanel::default().show(ui, |ui| {
            self.view.show(
                ui,
                self.editor.clip(),
                self.editor.revision(),
                &mut self.sel,
                playhead,
            );
        });
        if let Some(c) = cmd {
            self.run(c);
            if matches!(c, Cmd::Cut | Cmd::Copy) {
                Self::mark_clipboard(&ctx);
            }
        }
        if playhead.is_some() {
            ctx.request_repaint();
        }
    }
}

fn main() -> eframe::Result {
    let file = std::env::args_os().nth(1).map(PathBuf::from);
    let icon = eframe::icon_data::from_png_bytes(APP_ICON_PNG).ok();
    let mut viewport = egui::ViewportBuilder::default().with_inner_size([1100.0, 560.0]);
    if let Some(icon) = icon.clone() {
        viewport = viewport.with_icon(Arc::new(icon));
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Rooty Loops",
        options,
        Box::new(|cc| {
            cc.egui_ctx.set_theme(egui::Theme::Dark);
            let mut app = App::new(file);
            if let Some(icon) = icon {
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [icon.width as usize, icon.height as usize],
                    &icon.rgba,
                );
                app.logo = Some(cc.egui_ctx.load_texture(
                    "rooty-loops-logo",
                    image,
                    egui::TextureOptions::LINEAR,
                ));
            }
            Ok(Box::new(app))
        }),
    )
}
