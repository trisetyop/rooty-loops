//! Tab Mixer: fader, meter, dan efek per track.
use daw_core::Mode;
use daw_core::mixer::{Fx, TRACK_COUNT};
use daw_core::plugin::MAX_INSERT_PLUGINS;
use eframe::egui::{self, Color32, DragValue, Sense, Slider, Vec2};

use crate::rack::{Action, Rack, plugin_menu};

const FADER_H: f32 = 130.0;

pub fn show(
    ui: &mut egui::Ui,
    rack: &mut Rack,
    levels: &[f32; TRACK_COUNT],
    playing: bool,
) -> Option<Action> {
    let mut action = None;
    let mut changed = false;
    ui.horizontal(|ui| {
        if playing {
            if ui.button("■ Stop").clicked() {
                action = Some(Action::PlayStop);
            }
        } else {
            if ui.button("▶ Putar pattern").clicked() {
                action = Some(Action::Play(Mode::Pattern));
            }
            if ui.button("▶ Putar lagu").clicked() {
                action = Some(Action::Play(Mode::Song));
            }
        }
        ui.weak("Arahkan instrumen ke insert lewat kolom Mix di Channel Rack.");
    });
    ui.separator();

    let selected = &mut rack.mix_selected;
    let project = &mut rack.project;
    egui::ScrollArea::horizontal()
        .id_salt("strips")
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                for (i, t) in project.mixer.iter_mut().enumerate() {
                    ui.group(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width(92.0);
                            let name = egui::Button::selectable(*selected == i, &t.name).truncate();
                            if ui.add_sized([92.0, 20.0], name).clicked() {
                                *selected = i;
                            }
                            ui.horizontal(|ui| {
                                meter(ui, levels[i]);
                                ui.spacing_mut().slider_width = FADER_H;
                                let fader = Slider::new(&mut t.volume, 0.0..=1.25)
                                    .vertical()
                                    .show_value(false);
                                changed |= ui.add(fader).changed();
                            });
                            ui.label(match t.volume {
                                v if v > 0.0 => format!("{:+.1} dB", 20.0 * v.log10()),
                                _ => "-∞ dB".into(),
                            });
                            let pan = DragValue::new(&mut t.pan)
                                .range(-1.0..=1.0)
                                .speed(0.01)
                                .prefix("Pan ");
                            changed |= ui.add(pan.fixed_decimals(2)).changed();
                            changed |= ui.toggle_value(&mut t.mute, "Mute").changed();
                            if i == 0 {
                                changed |= ui.checkbox(&mut t.limiter, "Limiter").changed();
                            }
                        });
                    });
                }
            });
        });
    ui.separator();

    let track = &mut project.mixer[*selected];
    ui.horizontal(|ui| {
        ui.strong("Efek pada");
        let name = egui::TextEdit::singleline(&mut track.name).desired_width(110.0);
        changed |= ui.add(name).changed();
    });
    let index = *selected;
    let mut remove = None;
    ui.horizontal_wrapped(|ui| {
        ui.label("VST3");
        for (i, s) in track.plugins.iter_mut().enumerate() {
            ui.group(|ui| {
                let mark = if rack.broken.contains(&s.id) {
                    "⚠ "
                } else {
                    ""
                };
                if ui.button(format!("{mark}{}", s.name)).clicked() {
                    action = Some(Action::OpenPlugin(s.id));
                }
                let mut on = !s.bypass;
                if ui.checkbox(&mut on, "Aktif").changed() {
                    s.bypass = !on;
                    changed = true;
                }
                if ui.small_button("✖").clicked() {
                    remove = Some(i);
                }
            });
        }
        if track.plugins.len() < MAX_INSERT_PLUGINS {
            plugin_menu(ui, "+ Efek", &rack.plugins, &mut action, |p| {
                Action::AddEffect(index, p)
            });
        }
    });
    if let Some(i) = remove {
        track.plugins.remove(i);
        changed = true;
    }
    egui::ScrollArea::both()
        .id_salt("fx")
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.horizontal_top(|ui| changed |= effects(ui, &mut track.fx));
        });
    if changed {
        rack.touch();
    }
    action
}

fn meter(ui: &mut egui::Ui, level: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(10.0, FADER_H), Sense::hover());
    ui.painter().rect_filled(rect, 2.0, Color32::from_gray(20));
    // Skala dB: -48 dB di bawah, 0 dB di atas.
    let height = ((20.0 * level.max(1e-6).log10() + 48.0) / 48.0).clamp(0.0, 1.0);
    let mut bar = rect;
    bar.set_top(rect.bottom() - height * rect.height());
    let color = if level >= 0.98 {
        Color32::from_rgb(230, 80, 60)
    } else {
        Color32::from_rgb(120, 210, 100)
    };
    ui.painter().rect_filled(bar, 2.0, color);
}

fn effect(ui: &mut egui::Ui, title: &str, on: &mut bool, body: impl FnOnce(&mut egui::Ui)) -> bool {
    let mut toggled = false;
    ui.group(|ui| {
        ui.vertical(|ui| {
            ui.set_width(200.0);
            toggled = ui.checkbox(on, title).changed();
            ui.add_enabled_ui(*on, |ui| {
                ui.spacing_mut().slider_width = 80.0;
                body(ui);
            });
        });
    });
    toggled
}

fn effects(ui: &mut egui::Ui, f: &mut Fx) -> bool {
    let mut changed = false;
    let mut knob = |ui: &mut egui::Ui, label: &str, v: &mut f32, min: f32, max: f32| {
        let slider = Slider::new(v, min..=max).text(label).max_decimals(2);
        changed |= ui.add(slider).changed();
    };
    let mut toggled = false;
    let mut steps = f.delay_steps as f32;

    toggled |= effect(ui, "EQ", &mut f.eq_on, |ui| {
        knob(ui, "Low dB", &mut f.low_db, -18.0, 18.0);
        knob(ui, "Mid dB", &mut f.mid_db, -18.0, 18.0);
        knob(ui, "Mid Hz", &mut f.mid_hz, 100.0, 8000.0);
        knob(ui, "High dB", &mut f.high_db, -18.0, 18.0);
    });
    toggled |= effect(ui, "Compressor", &mut f.comp_on, |ui| {
        knob(ui, "Ambang dB", &mut f.threshold_db, -60.0, 0.0);
        knob(ui, "Rasio", &mut f.ratio, 1.0, 20.0);
        knob(ui, "Attack ms", &mut f.attack_ms, 0.1, 200.0);
        knob(ui, "Release ms", &mut f.release_ms, 5.0, 1000.0);
        knob(ui, "Makeup dB", &mut f.makeup_db, 0.0, 24.0);
    });
    toggled |= effect(ui, "Delay", &mut f.delay_on, |ui| {
        knob(ui, "Step", &mut steps, 1.0, 16.0);
        knob(ui, "Feedback", &mut f.feedback, 0.0, 0.9);
        knob(ui, "Mix", &mut f.delay_mix, 0.0, 1.0);
    });
    toggled |= effect(ui, "Reverb", &mut f.reverb_on, |ui| {
        knob(ui, "Ruang", &mut f.size, 0.0, 1.0);
        knob(ui, "Redam", &mut f.damp, 0.0, 1.0);
        knob(ui, "Mix", &mut f.reverb_mix, 0.0, 1.0);
    });
    f.delay_steps = steps.round() as u32;
    changed || toggled
}
