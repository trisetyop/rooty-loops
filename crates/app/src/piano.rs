//! Piano roll: gambar, ubah panjang (resize), potong (slice), pilih, copas, dan template chord.
use daw_core::project::{Lane, Note, ROOT, VELOCITY};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, Event, FontId, Key, KeyboardShortcut, Modifiers,
    PointerButton, Pos2, Rect, Sense, Stroke, Vec2,
};

const LOW: u8 = 24;
const HIGH: u8 = 96;
/// Lebar minimum satu step; melebar bila layar cukup.
const MIN_CELL_W: f32 = 24.0;
const CELL_H: f32 = 16.0;
const KEYS_W: f32 = 48.0;
/// Lebar area tarik tepi kiri/kanan not untuk mengubah panjang.
const HANDLE_W: f32 = 7.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Draw,
    Slice,
    Select,
}

impl Tool {
    fn label(self) -> &'static str {
        match self {
            Tool::Draw => "✏ Gambar",
            Tool::Slice => "✂ Potong",
            Tool::Select => "☐ Pilih",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Chord {
    Single,
    Major,
    Minor,
    Dim,
    Aug,
    Sus2,
    Sus4,
    Fifth,
    Maj7,
    Min7,
    Dom7,
    Dim7,
    Add9,
}

impl Chord {
    pub const ALL: [Chord; 13] = [
        Chord::Single,
        Chord::Major,
        Chord::Minor,
        Chord::Dim,
        Chord::Aug,
        Chord::Sus2,
        Chord::Sus4,
        Chord::Fifth,
        Chord::Maj7,
        Chord::Min7,
        Chord::Dom7,
        Chord::Dim7,
        Chord::Add9,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Chord::Single => "Not tunggal",
            Chord::Major => "Major",
            Chord::Minor => "Minor",
            Chord::Dim => "Dim",
            Chord::Aug => "Aug",
            Chord::Sus2 => "Sus2",
            Chord::Sus4 => "Sus4",
            Chord::Fifth => "Power (5th)",
            Chord::Maj7 => "Maj7",
            Chord::Min7 => "Min7",
            Chord::Dom7 => "Dom7",
            Chord::Dim7 => "Dim7",
            Chord::Add9 => "Add9",
        }
    }

    pub fn intervals(self) -> &'static [u8] {
        match self {
            Chord::Single => &[0],
            Chord::Major => &[0, 4, 7],
            Chord::Minor => &[0, 3, 7],
            Chord::Dim => &[0, 3, 6],
            Chord::Aug => &[0, 4, 8],
            Chord::Sus2 => &[0, 2, 7],
            Chord::Sus4 => &[0, 5, 7],
            Chord::Fifth => &[0, 7],
            Chord::Maj7 => &[0, 4, 7, 11],
            Chord::Min7 => &[0, 3, 7, 10],
            Chord::Dom7 => &[0, 4, 7, 10],
            Chord::Dim7 => &[0, 3, 6, 9],
            Chord::Add9 => &[0, 4, 7, 14],
        }
    }
}

#[derive(Clone)]
enum Drag {
    /// Mengubah ujung kanan not (dipakai saat menggambar not baru/chord atau menarik tepi kanan).
    ResizeEnd { notes: Vec<Note> },
    /// Mengubah ujung kiri not.
    ResizeStart { note: Note },
    /// Memindah satu atau beberapa not sekaligus.
    Move {
        anchor: Note,
        grab: usize,
        notes: Vec<Note>,
    },
    /// Kotak seleksi (marquee).
    Marquee { origin: Pos2, current: Pos2 },
}

pub struct PianoRoll {
    pub channel: usize,
    pub tool: Tool,
    pub chord: Chord,
    drag: Option<Drag>,
    /// Not yang tidak ikut ditarik, sebagaimana adanya saat drag dimulai.
    base: Vec<Note>,
    /// Pojok kiri atas grid dan lebar satu step, agar tes bisa mengarahkan mouse.
    #[cfg(test)]
    grid: (Pos2, f32),
    length: usize,
    scroll_to: bool,
    selected: Vec<Note>,
}

pub struct Response {
    pub changed: bool,
    /// Nada yang perlu dibunyikan.
    pub preview: Option<u8>,
}

/// Penamaan ala FL Studio: nada 60 = C5.
fn name(pitch: u8) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    format!("{}{}", NAMES[pitch as usize % 12], pitch / 12)
}

fn note_rect(left: f32, top: f32, cell_w: f32, n: &Note, steps: usize) -> Rect {
    let row_y = top + (HIGH - n.pitch) as f32 * CELL_H;
    Rect::from_min_size(
        Pos2::new(left + n.start as f32 * cell_w, row_y),
        Vec2::new(
            n.len.min(steps.saturating_sub(n.start)) as f32 * cell_w,
            CELL_H,
        ),
    )
}

impl PianoRoll {
    pub fn new(channel: usize) -> Self {
        Self {
            channel,
            tool: Tool::Draw,
            chord: Chord::Single,
            drag: None,
            base: Vec::new(),
            #[cfg(test)]
            grid: (Pos2::ZERO, 0.0),
            length: 2,
            scroll_to: true,
            selected: Vec::new(),
        }
    }

    /// Catat not lain sebelum `dragged` mulai ditarik.
    fn keep_base(&mut self, lane: &Lane, dragged: &[Note]) {
        self.base = lane.notes.clone();
        self.base.retain(|n| !dragged.contains(n));
    }

    /// Susun ulang lane dari posisi awal, jadi not yang hanya dilewati kembali
    /// utuh. Yang benar-benar tertimpa di posisi akhir tetap tergantikan.
    fn place(&self, lane: &mut Lane, dragged: &[Note]) {
        lane.notes = self.base.clone();
        for &n in dragged {
            lane.add_note(n);
        }
    }

    /// Baris tombol alat, template chord, dan aksi copas.
    pub fn toolbar(
        &mut self,
        ui: &mut egui::Ui,
        lane: &mut Lane,
        steps: usize,
        playing: Option<usize>,
        clipboard: &mut Vec<Note>,
    ) -> bool {
        let mut changed = false;
        self.prune_selection(lane);
        ui.horizontal_wrapped(|ui| {
            for t in [Tool::Draw, Tool::Slice, Tool::Select] {
                if ui.selectable_label(self.tool == t, t.label()).clicked() {
                    self.tool = t;
                    self.drag = None;
                }
            }
            ui.separator();
            ui.label("Chord:");
            egui::ComboBox::from_id_salt("chord_template")
                .width(96.0)
                .selected_text(self.chord.label())
                .show_ui(ui, |ui| {
                    for c in Chord::ALL {
                        ui.selectable_value(&mut self.chord, c, c.label());
                    }
                });
            ui.separator();
            let has_sel = !self.selected.is_empty();
            let has_notes = !lane.notes.is_empty();
            if ui
                .add_enabled(has_notes, egui::Button::new("Pilih semua"))
                .on_hover_text("Ctrl+A")
                .clicked()
            {
                self.selected = lane.notes.clone();
            }
            if ui
                .add_enabled(has_notes, egui::Button::new("Salin"))
                .on_hover_text("Salin not terpilih (atau semua bila belum memilih) · Ctrl+C")
                .clicked()
            {
                self.copy_notes(lane, clipboard);
                ui.ctx().copy_text("[not Rooty Loops]".into());
            }
            if ui
                .add_enabled(has_sel, egui::Button::new("Potong"))
                .on_hover_text("Cut not terpilih · Ctrl+X")
                .clicked()
            {
                self.cut_notes(lane, clipboard);
                ui.ctx().copy_text("[not Rooty Loops]".into());
                changed = true;
            }
            if ui
                .add_enabled(!clipboard.is_empty(), egui::Button::new("Tempel"))
                .on_hover_text("Paste not · Ctrl+V")
                .clicked()
            {
                changed |= self.paste_notes(lane, steps, playing, clipboard);
            }
            if ui
                .add_enabled(has_sel, egui::Button::new("Hapus"))
                .on_hover_text("Hapus not terpilih · Delete")
                .clicked()
            {
                self.delete_selected(lane);
                changed = true;
            }
        });
        changed
    }

    fn prune_selection(&mut self, lane: &Lane) {
        self.selected.retain(|s| lane.notes.contains(s));
    }

    fn copy_notes(&self, lane: &Lane, clipboard: &mut Vec<Note>) {
        let source: Vec<Note> = if self.selected.is_empty() {
            lane.notes.clone()
        } else {
            self.selected.clone()
        };
        if source.is_empty() {
            return;
        }
        let min_start = source.iter().map(|n| n.start).min().unwrap_or(0);
        *clipboard = source
            .into_iter()
            .map(|n| Note {
                start: n.start - min_start,
                ..n
            })
            .collect();
    }

    fn cut_notes(&mut self, lane: &mut Lane, clipboard: &mut Vec<Note>) {
        if self.selected.is_empty() {
            return;
        }
        self.copy_notes(lane, clipboard);
        self.delete_selected(lane);
    }

    fn delete_selected(&mut self, lane: &mut Lane) {
        lane.notes.retain(|n| !self.selected.contains(n));
        self.selected.clear();
    }

    fn paste_notes(
        &mut self,
        lane: &mut Lane,
        steps: usize,
        playing: Option<usize>,
        clipboard: &[Note],
    ) -> bool {
        if clipboard.is_empty() || steps == 0 {
            return false;
        }
        let offset = if let Some(s) = playing {
            s
        } else if let Some(end) = lane.notes.iter().map(|n| n.start + n.len).max() {
            if end < steps { end } else { 0 }
        } else {
            0
        };
        let mut pasted = Vec::new();
        for n in clipboard {
            let start = offset + n.start;
            if start >= steps {
                continue;
            }
            let len = n.len.min(steps - start).max(1);
            let note = Note { start, len, ..*n };
            lane.add_note(note);
            pasted.push(note);
        }
        if pasted.is_empty() {
            return false;
        }
        self.selected = pasted;
        true
    }

    fn shortcuts(
        &mut self,
        ctx: &egui::Context,
        lane: &mut Lane,
        steps: usize,
        playing: Option<usize>,
        clipboard: &mut Vec<Note>,
    ) -> bool {
        if ctx.egui_wants_keyboard_input() {
            return false;
        }
        const CTRL: Modifiers = Modifiers::COMMAND;
        let mut changed = false;
        let mut mark_clip = false;
        ctx.input_mut(|i| {
            if i.consume_shortcut(&KeyboardShortcut::new(CTRL, Key::A)) {
                self.selected = lane.notes.clone();
            }
            if (i.consume_shortcut(&KeyboardShortcut::new(Modifiers::NONE, Key::Delete))
                || i.consume_shortcut(&KeyboardShortcut::new(Modifiers::NONE, Key::Backspace)))
                && !self.selected.is_empty()
            {
                self.delete_selected(lane);
                changed = true;
            }
            if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::NONE, Key::Escape)) {
                self.selected.clear();
            }
            // Ctrl+C / Ctrl+X / Ctrl+V dikirim egui sebagai event clipboard.
            let mut copy = false;
            let mut cut = false;
            let mut paste = false;
            for event in &i.events {
                match event {
                    Event::Copy => copy = true,
                    Event::Cut => cut = true,
                    Event::Paste(_) => paste = true,
                    _ => {}
                }
            }
            if copy {
                self.copy_notes(lane, clipboard);
                mark_clip = true;
            }
            if cut && !self.selected.is_empty() {
                self.cut_notes(lane, clipboard);
                mark_clip = true;
                changed = true;
            }
            if paste {
                changed |= self.paste_notes(lane, steps, playing, clipboard);
            }
        });
        if mark_clip {
            ctx.copy_text("[not Rooty Loops]".into());
        }
        changed
    }

    /// Potong not tepat di `cut_step` (harus berada di dalam not dan > `note.start`).
    fn slice_at(&mut self, lane: &mut Lane, cut_step: usize, pitch: u8) -> bool {
        let Some(i) = lane
            .notes
            .iter()
            .position(|n| n.pitch == pitch && cut_step > n.start && cut_step < n.start + n.len)
        else {
            return false;
        };
        let n = lane.notes.remove(i);
        let first = Note {
            len: cut_step - n.start,
            ..n
        };
        let second = Note {
            start: cut_step,
            len: (n.start + n.len) - cut_step,
            ..n
        };
        lane.notes.push(first);
        lane.notes.push(second);
        self.selected.retain(|s| *s != n);
        true
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        lane: &mut Lane,
        steps: usize,
        playing: Option<usize>,
        clipboard: &mut Vec<Note>,
    ) -> Response {
        let mut out = Response {
            changed: false,
            preview: None,
        };
        self.prune_selection(lane);
        if self.shortcuts(ui.ctx(), lane, steps, playing, clipboard) {
            // Isi lane berubah di tengah drag: posisi awal tidak berlaku lagi.
            self.drag = None;
            out.changed = true;
        }

        let rows = (HIGH - LOW + 1) as usize;
        let mut area = egui::ScrollArea::both().auto_shrink(false);
        if std::mem::take(&mut self.scroll_to) {
            // Mulai dengan not (atau C5) di tengah layar.
            let middle = lane
                .notes
                .first()
                .map_or(ROOT, |n| n.pitch)
                .clamp(LOW, HIGH);
            let y = (HIGH - middle) as f32 * CELL_H - ui.available_height() / 2.0;
            area = area.vertical_scroll_offset(y.max(0.0));
        }
        // Drag dipakai untuk menggambar not, bukan menggeser layar.
        area = area.scroll_source(egui::scroll_area::ScrollSource {
            drag: egui::scroll_area::DragScroll::Never,
            ..Default::default()
        });
        let cell_w = ((ui.available_width() - KEYS_W - 16.0) / steps as f32).max(MIN_CELL_W);
        area.show(ui, |ui| {
            let size = Vec2::new(KEYS_W + steps as f32 * cell_w, rows as f32 * CELL_H);
            let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
            let left = rect.left() + KEYS_W;
            #[cfg(test)]
            {
                self.grid = (Pos2::new(left, rect.top()), cell_w);
            }
            let cell = |p: Pos2| {
                let step = ((p.x - left) / cell_w).floor().max(0.0) as usize;
                let row = ((p.y - rect.top()) / CELL_H).floor().max(0.0) as usize;
                (step.min(steps - 1), HIGH - row.min(rows - 1) as u8)
            };
            // Step batas terdekat untuk memotong not.
            let snap_step = |p: Pos2| {
                let s = ((p.x - left) / cell_w).round().max(0.0) as usize;
                s.min(steps - 1)
            };

            let (pressed, secondary_down, down, shift, pos, hover_pos) = ui.input(|i| {
                (
                    i.pointer.button_pressed(PointerButton::Primary),
                    i.pointer.button_down(PointerButton::Secondary),
                    i.pointer.button_down(PointerButton::Primary),
                    i.modifiers.shift,
                    i.pointer.interact_pos(),
                    i.pointer.hover_pos(),
                )
            });

            // Indikasi kursor saat hover di atas tepi not (untuk resize) atau mode potong.
            let mut slice_preview: Option<(usize, u8)> = None;
            if let Some(hp) = hover_pos.filter(|_| response.contains_pointer()) {
                let on_keys = hp.x < ui.clip_rect().left() + KEYS_W;
                if !on_keys {
                    let (step, pitch) = cell(hp);
                    match self.tool {
                        Tool::Draw => {
                            if let Some(i) = lane.note_at(step, pitch) {
                                let n = lane.notes[i];
                                let r = note_rect(left, rect.top(), cell_w, &n, steps);
                                let hw = HANDLE_W.min(r.width() * 0.35);
                                if hp.x >= r.right() - hw || (n.len >= 2 && hp.x <= r.left() + hw) {
                                    ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                                }
                            }
                        }
                        Tool::Slice => {
                            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
                            let cut = snap_step(hp);
                            if lane
                                .notes
                                .iter()
                                .any(|n| n.pitch == pitch && cut > n.start && cut < n.start + n.len)
                            {
                                slice_preview = Some((cut, pitch));
                            }
                        }
                        Tool::Select => {
                            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
                        }
                    }
                }
            }

            if let Some(pos) = pos.filter(|_| response.contains_pointer()) {
                let (step, pitch) = cell(pos);
                let on_keys = pos.x < ui.clip_rect().left() + KEYS_W;
                if pressed && on_keys {
                    out.preview = Some(pitch);
                } else if pressed {
                    match self.tool {
                        Tool::Slice => {
                            let cut = snap_step(pos);
                            if self.slice_at(lane, cut, pitch) {
                                out.changed = true;
                                out.preview = Some(pitch);
                            }
                        }
                        Tool::Select => {
                            if let Some(i) = lane.note_at(step, pitch) {
                                let note = lane.notes[i];
                                if shift {
                                    if self.selected.contains(&note) {
                                        self.selected.retain(|s| *s != note);
                                    } else {
                                        self.selected.push(note);
                                    }
                                } else {
                                    if !self.selected.contains(&note) {
                                        self.selected = vec![note];
                                    }
                                    let grab = step - note.start;
                                    let dragged = self.selected.clone();
                                    self.keep_base(lane, &dragged);
                                    self.drag = Some(Drag::Move {
                                        anchor: note,
                                        grab,
                                        notes: dragged,
                                    });
                                }
                                out.preview = Some(pitch);
                            } else {
                                if !shift {
                                    self.selected.clear();
                                }
                                self.drag = Some(Drag::Marquee {
                                    origin: pos,
                                    current: pos,
                                });
                            }
                        }
                        Tool::Draw => {
                            if let Some(i) = lane.note_at(step, pitch) {
                                let note = lane.notes[i];
                                if shift {
                                    if self.selected.contains(&note) {
                                        self.selected.retain(|s| *s != note);
                                    } else {
                                        self.selected.push(note);
                                    }
                                    out.preview = Some(pitch);
                                } else {
                                    let r = note_rect(left, rect.top(), cell_w, &note, steps);
                                    let hw = HANDLE_W.min(r.width() * 0.35);
                                    self.length = note.len;
                                    if pos.x >= r.right() - hw {
                                        self.selected = vec![note];
                                        self.keep_base(lane, &[note]);
                                        self.drag = Some(Drag::ResizeEnd { notes: vec![note] });
                                    } else if note.len >= 2 && pos.x <= r.left() + hw {
                                        self.selected = vec![note];
                                        self.keep_base(lane, &[note]);
                                        self.drag = Some(Drag::ResizeStart { note });
                                    } else {
                                        let group = if self.selected.contains(&note) {
                                            self.selected.clone()
                                        } else {
                                            self.selected = vec![note];
                                            vec![note]
                                        };
                                        let grab = step - note.start;
                                        self.keep_base(lane, &group);
                                        self.drag = Some(Drag::Move {
                                            anchor: note,
                                            grab,
                                            notes: group,
                                        });
                                    }
                                    out.preview = Some(pitch);
                                }
                            } else {
                                let len = self.length.min(steps - step).max(1);
                                let mut created = Vec::new();
                                self.keep_base(lane, &[]);
                                for &interval in self.chord.intervals() {
                                    let p = pitch.saturating_add(interval);
                                    if p <= HIGH {
                                        let n = Note {
                                            start: step,
                                            len,
                                            pitch: p,
                                            velocity: VELOCITY,
                                        };
                                        lane.add_note(n);
                                        created.push(n);
                                    }
                                }
                                self.selected = created.clone();
                                self.drag = Some(Drag::ResizeEnd { notes: created });
                                out.changed = true;
                                out.preview = Some(pitch);
                            }
                        }
                    }
                } else if secondary_down
                    && !on_keys
                    && let Some(i) = lane.note_at(step, pitch)
                {
                    let removed = lane.notes.remove(i);
                    self.selected.retain(|s| *s != removed);
                    out.changed = true;
                }
            }

            if !down {
                if let Some(Drag::Marquee { origin, current }) = self.drag.take() {
                    let sel_rect = Rect::from_two_pos(origin, current);
                    for n in &lane.notes {
                        let nr = note_rect(left, rect.top(), cell_w, n, steps);
                        if sel_rect.intersects(nr) && !self.selected.contains(n) {
                            self.selected.push(*n);
                        }
                    }
                } else {
                    self.drag = None;
                }
            }

            if let (Some(drag), Some(pos)) = (self.drag.clone(), pos) {
                let (step, pitch) = cell(pos);
                match drag {
                    Drag::ResizeEnd { notes } if response.dragged() => {
                        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                        let Some(first) = notes.first() else { return };
                        let new_len = step.saturating_sub(first.start) + 1;
                        let max_len = steps.saturating_sub(first.start).max(1);
                        let new_len = new_len.clamp(1, max_len);
                        if new_len != first.len {
                            let mut updated = Vec::with_capacity(notes.len());
                            for old in &notes {
                                updated.push(Note {
                                    len: new_len.min(steps.saturating_sub(old.start)).max(1),
                                    ..*old
                                });
                            }
                            self.place(lane, &updated);
                            self.length = new_len;
                            self.selected = updated.clone();
                            self.drag = Some(Drag::ResizeEnd { notes: updated });
                            out.changed = true;
                        }
                    }
                    Drag::ResizeStart { note } if response.dragged() => {
                        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                        let end = note.start + note.len;
                        let new_start = step.min(end.saturating_sub(1));
                        let new_len = (end - new_start).max(1);
                        if new_start != note.start || new_len != note.len {
                            let updated = Note {
                                start: new_start,
                                len: new_len,
                                ..note
                            };
                            self.place(lane, &[updated]);
                            self.length = new_len;
                            self.selected = vec![updated];
                            self.drag = Some(Drag::ResizeStart { note: updated });
                            out.changed = true;
                        }
                    }
                    Drag::Move {
                        anchor,
                        grab,
                        notes,
                    } => {
                        let target_start = step.saturating_sub(grab);
                        let mut dx = target_start as isize - anchor.start as isize;
                        let mut dy = pitch as isize - anchor.pitch as isize;
                        // Batasi pergeseran agar semua not dalam grup tetap di dalam grid.
                        for n in &notes {
                            if (n.start as isize + dx) < 0 {
                                dx = -(n.start as isize);
                            }
                            let max_start = steps.saturating_sub(n.len) as isize;
                            if n.start as isize + dx > max_start {
                                dx = max_start - n.start as isize;
                            }
                            if (n.pitch as isize + dy) < LOW as isize {
                                dy = LOW as isize - n.pitch as isize;
                            }
                            if (n.pitch as isize + dy) > HIGH as isize {
                                dy = HIGH as isize - n.pitch as isize;
                            }
                        }
                        if dx != 0 || dy != 0 {
                            let mut moved_group = Vec::with_capacity(notes.len());
                            for old in &notes {
                                let moved = Note {
                                    start: (old.start as isize + dx) as usize,
                                    pitch: (old.pitch as isize + dy) as u8,
                                    ..*old
                                };
                                moved_group.push(moved);
                            }
                            self.place(lane, &moved_group);
                            let new_anchor = Note {
                                start: (anchor.start as isize + dx) as usize,
                                pitch: (anchor.pitch as isize + dy) as u8,
                                ..anchor
                            };
                            if dy != 0 {
                                out.preview = Some(new_anchor.pitch);
                            }
                            self.selected = moved_group.clone();
                            self.drag = Some(Drag::Move {
                                anchor: new_anchor,
                                grab,
                                notes: moved_group,
                            });
                            out.changed = true;
                        }
                    }
                    Drag::Marquee { origin, .. } => {
                        self.drag = Some(Drag::Marquee {
                            origin,
                            current: pos,
                        });
                    }
                    _ => {}
                }
            }

            let painter = ui.painter_at(ui.clip_rect().intersect(rect));
            let row_y = |p: u8| rect.top() + (HIGH - p) as f32 * CELL_H;
            for p in LOW..=HIGH {
                let black = matches!(p % 12, 1 | 3 | 6 | 8 | 10);
                let row = Rect::from_min_size(
                    Pos2::new(left, row_y(p)),
                    Vec2::new(steps as f32 * cell_w, CELL_H),
                );
                let fill = Color32::from_gray(if black { 30 } else { 42 });
                painter.rect_filled(row.shrink2(Vec2::new(0.0, 0.5)), 0.0, fill);
            }
            for s in 0..=steps {
                let x = left + s as f32 * cell_w;
                let gray = if s % 16 == 0 {
                    150
                } else if s % 4 == 0 {
                    90
                } else {
                    55
                };
                painter.vline(
                    x,
                    rect.y_range(),
                    Stroke::new(1.0, Color32::from_gray(gray)),
                );
            }
            for n in lane.notes.iter().filter(|n| n.start < steps) {
                let note = note_rect(left, rect.top(), cell_w, n, steps).shrink(1.0);
                let is_sel = self.selected.contains(n);
                // Makin keras, makin terang.
                let light = 0.35 + 0.65 * n.velocity as f32 / 127.0;
                let base = if is_sel {
                    Color32::from_rgb(255, 196, 70)
                } else {
                    Color32::from_rgb(150, 220, 120)
                };
                let color = base.gamma_multiply(light.min(1.0));
                painter.rect_filled(note, 3.0, color);
                if is_sel {
                    painter.rect_stroke(
                        note,
                        3.0,
                        Stroke::new(1.5, Color32::WHITE),
                        egui::StrokeKind::Inside,
                    );
                }
                // Tanda kecil di tepi kanan not sebagai pegangan resize.
                let rx = note.right() - 3.0;
                if note.width() > 10.0 {
                    painter.vline(
                        rx,
                        egui::Rangef::new(note.top() + 3.0, note.bottom() - 3.0),
                        Stroke::new(1.0, Color32::from_black_alpha(90)),
                    );
                }
            }
            if let Some((cut, pitch)) = slice_preview {
                let x = left + cut as f32 * cell_w;
                let y0 = row_y(pitch);
                painter.vline(
                    x,
                    y0..=y0 + CELL_H,
                    Stroke::new(2.0, Color32::from_rgb(255, 110, 80)),
                );
            }
            if let Some(Drag::Marquee { origin, current }) = &self.drag {
                let m = Rect::from_two_pos(*origin, *current);
                painter.rect_filled(m, 0.0, Color32::from_rgba_unmultiplied(255, 200, 80, 40));
                painter.rect_stroke(
                    m,
                    0.0,
                    Stroke::new(1.0, Color32::from_rgb(255, 200, 80)),
                    egui::StrokeKind::Inside,
                );
            }
            if let Some(s) = playing {
                let x = left + s as f32 * cell_w;
                painter.vline(x, rect.y_range(), Stroke::new(2.0, Color32::LIGHT_GREEN));
            }
            // Tuts tetap menempel di kiri saat digeser horizontal.
            let keys_left = ui.clip_rect().left();
            for p in LOW..=HIGH {
                let black = matches!(p % 12, 1 | 3 | 6 | 8 | 10);
                let key =
                    Rect::from_min_size(Pos2::new(keys_left, row_y(p)), Vec2::new(KEYS_W, CELL_H));
                let (fill, text) = if black {
                    (Color32::from_gray(20), Color32::from_gray(160))
                } else {
                    (Color32::from_gray(210), Color32::from_gray(30))
                };
                painter.rect_filled(key.shrink2(Vec2::new(0.0, 0.5)), 2.0, fill);
                painter.text(
                    key.right_center() - Vec2::new(4.0, 0.0),
                    Align2::RIGHT_CENTER,
                    name(p),
                    FontId::proportional(11.0),
                    text,
                );
            }
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{RawInput, pos2, vec2};

    const STEPS: usize = 16;

    struct Screen {
        ctx: egui::Context,
        roll: PianoRoll,
        lane: Lane,
        clipboard: Vec<Note>,
    }

    fn note(start: usize, len: usize) -> Note {
        Note {
            start,
            len,
            pitch: ROOT,
            velocity: VELOCITY,
        }
    }

    impl Screen {
        fn new(notes: &[Note]) -> Self {
            let lane = Lane {
                notes: notes.to_vec(),
                ..Default::default()
            };
            let mut screen = Screen {
                ctx: egui::Context::default(),
                roll: PianoRoll::new(0),
                lane,
                clipboard: Vec::new(),
            };
            // Dua frame agar ukuran dan posisi scroll mapan.
            screen.frame(Vec::new());
            screen.frame(Vec::new());
            screen
        }

        fn frame(&mut self, events: Vec<Event>) {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 600.0))),
                events,
                ..Default::default()
            };
            let (roll, lane, clipboard) = (&mut self.roll, &mut self.lane, &mut self.clipboard);
            let mut output = self.ctx.run_ui(input, |ui| {
                roll.show(ui, lane, STEPS, None, clipboard);
            });
            // Tidak ada renderer di tes, jadi tekstur dibuang.
            output.textures_delta.clear();
        }

        /// Titik di dalam sel `step` pada baris C5; `x` = posisi 0..1 dalam sel.
        fn at(&self, step: usize, x: f32) -> Pos2 {
            let (origin, cell_w) = self.roll.grid;
            pos2(
                origin.x + (step as f32 + x) * cell_w,
                origin.y + ((HIGH - ROOT) as f32 + 0.5) * CELL_H,
            )
        }

        fn drag(&mut self, from: Pos2, through: &[Pos2]) {
            let button = |pos, pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            self.frame(vec![Event::PointerMoved(from)]);
            self.frame(vec![button(from, true)]);
            let mut last = from;
            for &p in through {
                self.frame(vec![Event::PointerMoved(p)]);
                last = p;
            }
            self.frame(vec![button(last, false)]);
            self.frame(Vec::new());
        }

        fn notes(&self) -> Vec<(usize, usize)> {
            let mut v: Vec<_> = self.lane.notes.iter().map(|n| (n.start, n.len)).collect();
            v.sort_unstable();
            v
        }
    }

    #[test]
    fn moving_across_a_note_keeps_it() {
        let mut s = Screen::new(&[note(0, 2), note(6, 3)]);
        let through = [s.at(3, 0.5), s.at(6, 0.5), s.at(9, 0.5), s.at(12, 0.5)];
        s.drag(s.at(0, 0.5), &through);
        assert_eq!(s.notes(), [(6, 3), (12, 2)]);
    }

    #[test]
    fn dropping_on_a_note_replaces_it() {
        let mut s = Screen::new(&[note(0, 2), note(6, 2)]);
        let through = [s.at(3, 0.5), s.at(6, 0.5)];
        s.drag(s.at(0, 0.5), &through);
        assert_eq!(s.notes(), [(6, 2)]);
    }

    #[test]
    fn resizing_over_a_note_and_back_keeps_it() {
        let mut s = Screen::new(&[note(0, 2), note(4, 2)]);
        // Tarik tepi kanan not pertama melewati not kedua, lalu kembali.
        let through = [s.at(5, 0.5), s.at(9, 0.5), s.at(2, 0.5)];
        s.drag(s.at(1, 0.9), &through);
        assert_eq!(s.notes(), [(0, 3), (4, 2)]);
    }

    #[test]
    fn drawing_long_and_shortening_keeps_the_next_note() {
        let mut s = Screen::new(&[note(8, 2)]);
        let through = [s.at(10, 0.5), s.at(5, 0.5)];
        s.drag(s.at(3, 0.5), &through);
        assert_eq!(s.notes(), [(3, 3), (8, 2)]);
    }
}
