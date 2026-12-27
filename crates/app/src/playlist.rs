//! Playlist: menyusun pattern menjadi lagu.
//! Klik kiri = taruh pattern terpilih / pilih blok, klik kanan = hapus.
use daw_core::project::{BAR, MAX_BARS, TRACKS};
use eframe::egui::{
    self, Align2, Color32, DragValue, FontId, PointerButton, Pos2, Rect, Sense, Stroke, Vec2,
};

use crate::rack::{Action, Rack};

const BAR_W: f32 = 56.0;
const TRACK_H: f32 = 34.0;
const HEAD_W: f32 = 64.0;
const RULER_H: f32 = 20.0;

fn color(pattern: usize) -> Color32 {
    // Rasio emas membuat warna pattern berurutan tetap berbeda jauh.
    let hue = (0.08 + pattern as f32 * 0.618) % 1.0;
    egui::ecolor::Hsva::new(hue, 0.65, 0.75, 1.0).into()
}

pub fn show(ui: &mut egui::Ui, rack: &mut Rack, step: Option<usize>) -> Option<Action> {
    let mut action = None;
    let mut changed = false;
    let p = &mut rack.project;
    ui.horizontal_wrapped(|ui| {
        let label = if step.is_some() {
            "■ Stop"
        } else {
            "▶ Putar lagu"
        };
        if ui.button(label).clicked() {
            action = Some(Action::PlayStop);
        }
        ui.label("BPM");
        let bpm = DragValue::new(&mut p.bpm).range(40.0..=260.0).speed(0.5);
        changed |= ui.add(bpm).changed();
        ui.label("Master");
        let master = DragValue::new(&mut p.mixer[0].volume)
            .range(0.0..=1.0)
            .speed(0.01);
        changed |= ui.add(master.fixed_decimals(2)).changed();
        ui.separator();
        if ui.button("Render lagu ke editor").clicked() {
            action = Some(Action::RenderSong);
        }
        let seconds = p.song_steps() as f32 * 15.0 / p.bpm;
        ui.label(format!(
            "Durasi {}:{:02}",
            seconds as u32 / 60,
            seconds as u32 % 60
        ));
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("Taruh:");
        for i in 0..p.patterns.len() {
            let text = egui::RichText::new(&p.patterns[i].name).color(color(i));
            if ui.selectable_label(p.current == i, text).clicked() && p.current != i {
                p.current = i;
                changed = true;
            }
        }
        ui.separator();
        ui.weak("klik: taruh / pilih · klik kanan: hapus");
    });
    ui.separator();

    let song_bars = p.song_steps() / BAR;
    let bars = (song_bars + 8).clamp(32, MAX_BARS);
    // Drag dipakai untuk menghapus beruntun, bukan menggeser layar.
    let source = egui::scroll_area::ScrollSource {
        drag: egui::scroll_area::DragScroll::Never,
        ..Default::default()
    };
    let area = egui::ScrollArea::both()
        .auto_shrink(false)
        .scroll_source(source);
    area.show(ui, |ui| {
        let size = Vec2::new(
            HEAD_W + bars as f32 * BAR_W,
            RULER_H + TRACKS as f32 * TRACK_H,
        );
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let origin = rect.min + Vec2::new(HEAD_W, RULER_H);
        let head_left = ui.clip_rect().left();

        let (pressed, erasing, pos) = ui.input(|i| {
            (
                i.pointer.button_pressed(PointerButton::Primary),
                i.pointer.button_down(PointerButton::Secondary),
                i.pointer.interact_pos(),
            )
        });
        if let Some(pos) = pos.filter(|_| response.contains_pointer())
            && pos.x >= origin.x.max(head_left + HEAD_W)
            && pos.y >= origin.y
        {
            let bar = ((pos.x - origin.x) / BAR_W) as usize;
            let track = ((pos.y - origin.y) / TRACK_H) as usize;
            if track < TRACKS && bar < bars {
                let hit = p.block_at(track, bar);
                if erasing {
                    if let Some(i) = hit {
                        p.playlist.remove(i);
                        changed = true;
                    }
                } else if pressed {
                    match hit {
                        Some(i) => p.current = p.playlist[i].pattern,
                        None => p.place(track, bar),
                    }
                    changed = true;
                }
            }
        }

        let painter = ui.painter_at(ui.clip_rect().intersect(rect));
        let font = FontId::proportional(11.0);
        for t in 0..TRACKS {
            let row = Rect::from_min_size(
                Pos2::new(origin.x, origin.y + t as f32 * TRACK_H),
                Vec2::new(bars as f32 * BAR_W, TRACK_H - 1.0),
            );
            let gray = if t % 2 == 0 { 42 } else { 36 };
            painter.rect_filled(row, 0.0, Color32::from_gray(gray));
        }
        for bar in 0..=bars {
            let x = origin.x + bar as f32 * BAR_W;
            let gray = if bar % 4 == 0 { 100 } else { 60 };
            painter.vline(
                x,
                rect.y_range(),
                Stroke::new(1.0, Color32::from_gray(gray)),
            );
            if bar % 4 == 0 && bar < bars {
                painter.text(
                    Pos2::new(x + 3.0, rect.top() + 3.0),
                    Align2::LEFT_TOP,
                    (bar + 1).to_string(),
                    font.clone(),
                    Color32::from_gray(170),
                );
            }
        }
        for b in &p.playlist {
            let block = Rect::from_min_size(
                origin + Vec2::new(b.bar as f32 * BAR_W, b.track as f32 * TRACK_H),
                Vec2::new(p.bars(b.pattern) as f32 * BAR_W, TRACK_H - 1.0),
            )
            .shrink(1.0);
            painter.rect_filled(block, 4.0, color(b.pattern));
            if b.pattern == p.current {
                painter.rect_stroke(
                    block,
                    4.0,
                    Stroke::new(1.5, Color32::WHITE),
                    egui::StrokeKind::Inside,
                );
            }
            painter.with_clip_rect(block).text(
                block.left_center() + Vec2::new(4.0, 0.0),
                Align2::LEFT_CENTER,
                &p.patterns[b.pattern].name,
                font.clone(),
                Color32::BLACK,
            );
        }
        if let Some(s) = step {
            let x = origin.x + s as f32 / BAR as f32 * BAR_W;
            painter.vline(x, rect.y_range(), Stroke::new(2.0, Color32::LIGHT_GREEN));
        }
        // Nama track menempel di kiri saat digeser.
        for t in 0..TRACKS {
            let head = Rect::from_min_size(
                Pos2::new(head_left, origin.y + t as f32 * TRACK_H),
                Vec2::new(HEAD_W - 2.0, TRACK_H - 1.0),
            );
            painter.rect_filled(head, 2.0, Color32::from_gray(55));
            painter.text(
                head.center(),
                Align2::CENTER_CENTER,
                format!("Track {}", t + 1),
                font.clone(),
                Color32::from_gray(210),
            );
        }
    });
    if changed {
        rack.touch();
    }
    action
}
