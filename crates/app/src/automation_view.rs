//! Tab Automasi: menggambar perubahan parameter sepanjang lagu.
use daw_core::automation::{Automation, Point, Target};
use daw_core::project::{BAR, Instrument, MAX_BARS, Project};
use eframe::egui::{self, Align2, Color32, FontId, PointerButton, Pos2, Rect, Sense, Stroke, Vec2};

use crate::rack::{Action, Rack};

const BAR_W: f32 = 56.0;
/// Jarak klik untuk mengenai titik.
const GRAB: f32 = 9.0;

fn label(p: &Project, target: Target) -> String {
    let track = |t: usize| p.mixer[t].name.as_str();
    match target {
        Target::Volume(t) => format!("Volume {}", track(t)),
        Target::Pan(t) => format!("Pan {}", track(t)),
        Target::DelayMix(t) => format!("Delay {}", track(t)),
        Target::ReverbMix(t) => format!("Reverb {}", track(t)),
        Target::Cutoff(c) => format!("Cutoff {}", p.channels[c].name),
    }
}

/// Nilai parameter saat ini dalam skala 0..=1, sebagai titik awal.
fn current(p: &Project, target: Target) -> f32 {
    let x = match target {
        Target::Volume(t) => p.mixer[t].volume / 1.25,
        Target::Pan(t) => (p.mixer[t].pan + 1.0) / 2.0,
        Target::DelayMix(t) => p.mixer[t].fx.delay_mix,
        Target::ReverbMix(t) => p.mixer[t].fx.reverb_mix,
        Target::Cutoff(c) => match &p.channels[c].instrument {
            Instrument::Synth(s) => (s.cutoff / 50.0).ln() / 360f32.ln(),
            Instrument::Sampler(_) | Instrument::Plugin(_) => 1.0,
        },
    };
    x.clamp(0.0, 1.0)
}

fn describe(target: Target, x: f32) -> String {
    let v = target.scale(x);
    match target {
        Target::Cutoff(_) => format!("{v:.0} Hz"),
        _ => format!("{v:.2}"),
    }
}

fn add_menu(ui: &mut egui::Ui, p: &Project) -> Option<Target> {
    let mut picked = None;
    ui.menu_button("+ Automasi", |ui| {
        egui::ScrollArea::vertical()
            .max_height(320.0)
            .show(ui, |ui| {
                let mut item = |ui: &mut egui::Ui, t: Target| {
                    let exists = p.automation.iter().any(|a| a.target == t);
                    if ui
                        .add_enabled(!exists, egui::Button::new(label(p, t)))
                        .clicked()
                    {
                        picked = Some(t);
                        ui.close();
                    }
                };
                for (i, c) in p.channels.iter().enumerate() {
                    if matches!(c.instrument, Instrument::Synth(_)) {
                        item(ui, Target::Cutoff(i));
                    }
                }
                for (t, track) in p.mixer.iter().enumerate() {
                    ui.menu_button(&track.name, |ui| {
                        item(ui, Target::Volume(t));
                        item(ui, Target::Pan(t));
                        item(ui, Target::DelayMix(t));
                        item(ui, Target::ReverbMix(t));
                    });
                }
            });
    });
    picked
}

pub fn show(ui: &mut egui::Ui, rack: &mut Rack, step: Option<usize>) -> Option<Action> {
    let mut action = None;
    let mut changed = false;
    let selected = &mut rack.auto_selected;
    let dragging = &mut rack.auto_drag;
    let p = &mut rack.project;
    *selected = (*selected).min(p.automation.len().saturating_sub(1));

    ui.horizontal_wrapped(|ui| {
        let text = if step.is_some() {
            "■ Stop"
        } else {
            "▶ Putar lagu"
        };
        if ui.button(text).clicked() {
            action = Some(Action::PlayStop);
        }
        if let Some(target) = add_menu(ui, p) {
            // Efek yang diautomasi ikut dinyalakan.
            match target {
                Target::DelayMix(t) => p.mixer[t].fx.delay_on = true,
                Target::ReverbMix(t) => p.mixer[t].fx.reverb_on = true,
                _ => {}
            }
            let value = current(p, target);
            p.automation.push(Automation {
                target,
                points: vec![Point { step: 0, value }],
            });
            *selected = p.automation.len() - 1;
            changed = true;
        }
        ui.separator();
        for i in 0..p.automation.len() {
            let name = label(p, p.automation[i].target);
            if ui.selectable_label(*selected == i, name).clicked() {
                *selected = i;
            }
        }
        if !p.automation.is_empty() && ui.button("✖ Hapus").clicked() {
            p.automation.remove(*selected);
            *selected = 0;
            changed = true;
        }
    });
    ui.weak("klik: tambah titik · tarik: geser · klik kanan: hapus · berlaku saat memutar lagu");
    ui.separator();

    let song_bars = p.song_steps() / BAR;
    let bars = (song_bars + 4).clamp(16, MAX_BARS);
    if p.automation.is_empty() {
        ui.label("Belum ada automasi. Tekan \"+ Automasi\" dan pilih parameternya.");
    } else {
        let lane = &mut p.automation[*selected];
        let source = egui::scroll_area::ScrollSource {
            drag: egui::scroll_area::DragScroll::Never,
            ..Default::default()
        };
        egui::ScrollArea::horizontal()
            .auto_shrink(false)
            .scroll_source(source)
            .show(ui, |ui| {
                let size = Vec2::new(
                    bars as f32 * BAR_W,
                    (ui.available_height() - 16.0).max(120.0),
                );
                let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
                let plot = rect.shrink2(Vec2::new(6.0, 10.0));
                let step_w = BAR_W / BAR as f32;
                let at = |pt: Point| {
                    Pos2::new(
                        plot.left() + pt.step as f32 * step_w,
                        plot.bottom() - pt.value * plot.height(),
                    )
                };
                let point_at = |pos: Pos2| Point {
                    step: (((pos.x - plot.left()) / step_w).round().max(0.0) as usize)
                        .min(bars * BAR),
                    value: ((plot.bottom() - pos.y) / plot.height()).clamp(0.0, 1.0),
                };
                let (pressed, secondary, down, pos) = ui.input(|i| {
                    (
                        i.pointer.button_pressed(PointerButton::Primary),
                        i.pointer.button_pressed(PointerButton::Secondary),
                        i.pointer.button_down(PointerButton::Primary),
                        i.pointer.interact_pos(),
                    )
                });
                if !down {
                    *dragging = None;
                }
                if let Some(pos) = pos {
                    let hit = lane
                        .points
                        .iter()
                        .position(|&pt| at(pt).distance(pos) <= GRAB);
                    if response.contains_pointer() && pressed {
                        let i = hit.unwrap_or_else(|| {
                            changed = true;
                            lane.set(point_at(pos))
                        });
                        *dragging = Some(i);
                    } else if response.contains_pointer()
                        && secondary
                        && lane.points.len() > 1
                        && let Some(i) = hit
                    {
                        lane.points.remove(i);
                        changed = true;
                    }
                    if let Some(i) = dragging.filter(|&i| i < lane.points.len()) {
                        let mut moved = point_at(pos);
                        // Tidak boleh melewati titik tetangga.
                        let low = i.checked_sub(1).map_or(0, |j| lane.points[j].step + 1);
                        let high = lane.points.get(i + 1).map_or(bars * BAR, |n| n.step - 1);
                        moved.step = moved.step.clamp(low, high.max(low));
                        if moved != lane.points[i] {
                            lane.points[i] = moved;
                            changed = true;
                        }
                    }
                }

                let painter = ui.painter_at(ui.clip_rect().intersect(rect));
                let font = FontId::proportional(11.0);
                painter.rect_filled(rect, 4.0, Color32::from_gray(30));
                for bar in 0..=bars {
                    let x = plot.left() + bar as f32 * BAR_W;
                    let gray = if bar % 4 == 0 { 90 } else { 52 };
                    painter.vline(
                        x,
                        rect.y_range(),
                        Stroke::new(1.0, Color32::from_gray(gray)),
                    );
                    if bar % 4 == 0 {
                        painter.text(
                            Pos2::new(x + 3.0, rect.top() + 2.0),
                            Align2::LEFT_TOP,
                            (bar + 1).to_string(),
                            font.clone(),
                            Color32::from_gray(150),
                        );
                    }
                }
                let color = Color32::from_rgb(120, 200, 255);
                let line = Stroke::new(2.0, color);
                if let (Some(&first), Some(&last)) = (lane.points.first(), lane.points.last()) {
                    painter.line_segment([Pos2::new(plot.left(), at(first).y), at(first)], line);
                    painter.line_segment([at(last), Pos2::new(plot.right(), at(last).y)], line);
                }
                for w in lane.points.windows(2) {
                    painter.line_segment([at(w[0]), at(w[1])], line);
                }
                for &pt in &lane.points {
                    painter.circle_filled(at(pt), 4.5, color);
                }
                if let Some(s) = step {
                    let x = plot.left() + s as f32 * step_w;
                    painter.vline(x, rect.y_range(), Stroke::new(2.0, Color32::LIGHT_GREEN));
                }
                if let Some(pos) = response.hover_pos() {
                    let pt = point_at(pos);
                    painter.text(
                        Rect::from_min_size(pos, Vec2::ZERO).min + Vec2::new(12.0, -12.0),
                        Align2::LEFT_BOTTOM,
                        describe(lane.target, pt.value),
                        font,
                        Color32::WHITE,
                    );
                }
            });
    }
    if changed {
        rack.touch();
    }
    action
}
