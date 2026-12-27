//! Bilah permainan langsung: MIDI keyboard, keyboard PC, dan rekam not.
use daw_core::midi::{self, Event};
use eframe::egui::{self, Key};
use midir::{MidiInput, MidiInputConnection};

use crate::player::LiveSender;
use crate::rack::Rack;

/// Tuts PC sebagai piano (tata letak seperti FL Studio), dihitung dari C4.
const KEYS: [(Key, u8); 29] = [
    (Key::Z, 0),
    (Key::S, 1),
    (Key::X, 2),
    (Key::D, 3),
    (Key::C, 4),
    (Key::V, 5),
    (Key::G, 6),
    (Key::B, 7),
    (Key::H, 8),
    (Key::N, 9),
    (Key::J, 10),
    (Key::M, 11),
    (Key::Q, 12),
    (Key::Num2, 13),
    (Key::W, 14),
    (Key::Num3, 15),
    (Key::E, 16),
    (Key::R, 17),
    (Key::Num5, 18),
    (Key::T, 19),
    (Key::Num6, 20),
    (Key::Y, 21),
    (Key::Num7, 22),
    (Key::U, 23),
    (Key::I, 24),
    (Key::Num9, 25),
    (Key::O, 26),
    (Key::Num0, 27),
    (Key::P, 28),
];

pub struct Live {
    ports: Vec<String>,
    connection: Option<(String, MidiInputConnection<()>)>,
    keyboard: bool,
    octave: u8,
    /// Tuts PC yang sedang ditahan beserta nadanya.
    down: Vec<(Key, u8)>,
}

fn client() -> Result<MidiInput, String> {
    MidiInput::new("Rooty Loops").map_err(|e| e.to_string())
}

fn port_names() -> Result<Vec<String>, String> {
    let input = client()?;
    Ok(input
        .ports()
        .iter()
        .filter_map(|p| input.port_name(p).ok())
        .collect())
}

impl Live {
    pub fn new() -> Self {
        Self {
            ports: port_names().unwrap_or_default(),
            connection: None,
            keyboard: false,
            octave: 4,
            down: Vec::new(),
        }
    }

    pub fn midi_connected(&self) -> bool {
        self.connection.is_some()
    }

    fn connect(&mut self, name: &str, sender: LiveSender) -> Result<(), String> {
        self.connection = None;
        let input = client()?;
        let port = input
            .ports()
            .into_iter()
            .find(|p| input.port_name(p).is_ok_and(|n| n == name))
            .ok_or("perangkat tidak ditemukan")?;
        // Pesan diteruskan langsung ke thread audio, tanpa menunggu GUI.
        let connection = input
            .connect(
                &port,
                "rooty-loops-in",
                move |_, message, _| match midi::parse(message) {
                    Some(Event::On { pitch, velocity }) => sender.on(pitch, velocity),
                    Some(Event::Off { pitch }) => sender.off(pitch),
                    Some(Event::AllOff) => sender.all_off(),
                    None => {}
                },
                (),
            )
            .map_err(|e| e.to_string())?;
        self.connection = Some((name.into(), connection));
        Ok(())
    }

    /// Baca tuts PC. Dipanggil tiap frame.
    pub fn keyboard(&mut self, ctx: &egui::Context, sender: &LiveSender) {
        let typing = ctx.egui_wants_keyboard_input();
        let (events, focused) = ctx.input(|i| (i.events.clone(), i.focused));
        if !focused || typing || !self.keyboard {
            self.release(sender);
            return;
        }
        for event in events {
            let egui::Event::Key {
                key,
                physical_key,
                pressed,
                repeat,
                modifiers,
            } = event
            else {
                continue;
            };
            let key = physical_key.unwrap_or(key);
            if !pressed {
                if let Some(i) = self.down.iter().position(|d| d.0 == key) {
                    sender.off(self.down.swap_remove(i).1);
                }
            } else if !repeat
                && !modifiers.command
                && !modifiers.alt
                && let Some(&(_, offset)) = KEYS.iter().find(|k| k.0 == key)
            {
                let pitch = self.octave * 12 + offset;
                self.down.push((key, pitch));
                sender.on(pitch, 100);
            }
        }
    }

    pub fn release(&mut self, sender: &LiveSender) {
        for (_, pitch) in self.down.drain(..) {
            sender.off(pitch);
        }
    }

    /// `true` bila tombol Rekam ditekan.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        rack: &mut Rack,
        sender: Option<&LiveSender>,
        recording: bool,
        can_record: bool,
        status: &mut String,
    ) -> bool {
        let mut record = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("Mainkan:");
            let channels = &rack.project.channels;
            let current = rack.target_channel();
            let name = channels.get(current).map_or("-", |c| &c.name);
            let mut chosen = current;
            let locked = rack.piano_channel().is_some();
            ui.add_enabled_ui(!locked, |ui| {
                egui::ComboBox::from_id_salt("live_channel")
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        for (i, c) in channels.iter().enumerate() {
                            ui.selectable_value(&mut chosen, i, &c.name);
                        }
                    });
            });
            if !locked {
                rack.live_channel = chosen;
            }
            ui.separator();
            ui.label("MIDI:");
            let mut pick = None;
            let selected = self.connection.as_ref().map_or("tidak ada", |c| &c.0);
            egui::ComboBox::from_id_salt("midi_port")
                .selected_text(selected)
                .width(160.0)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(self.connection.is_none(), "tidak ada")
                        .clicked()
                    {
                        pick = Some(None);
                    }
                    for p in &self.ports {
                        if ui.selectable_label(selected == p, p).clicked() {
                            pick = Some(Some(p.clone()));
                        }
                    }
                });
            if ui
                .button("↻")
                .on_hover_text("Cari perangkat MIDI")
                .clicked()
            {
                match port_names() {
                    Ok(ports) => {
                        *status = format!("{} perangkat MIDI ditemukan.", ports.len());
                        self.ports = ports;
                    }
                    Err(e) => *status = format!("MIDI tidak tersedia: {e}"),
                }
            }
            match (pick, sender) {
                (Some(None), _) => {
                    self.connection = None;
                    if let Some(s) = sender {
                        s.all_off();
                    }
                }
                (Some(Some(port)), Some(s)) => {
                    if let Err(e) = self.connect(&port, s.clone()) {
                        *status = format!("Gagal membuka MIDI: {e}");
                    }
                }
                _ => {}
            }
            ui.separator();
            ui.toggle_value(&mut self.keyboard, "Keyboard PC")
                .on_hover_text("Baris Z-M dan Q-P menjadi tuts piano");
            ui.label("Oktaf");
            ui.add(egui::DragValue::new(&mut self.octave).range(1..=7));
            ui.separator();
            ui.add_enabled_ui(can_record && sender.is_some(), |ui| {
                let label = if recording {
                    "■ Selesai rekam"
                } else {
                    "● Rekam not"
                };
                record = ui
                    .button(label)
                    .on_hover_text("Rekam permainan ke pattern aktif (di Rack atau Mixer)")
                    .clicked();
            });
        });
        record
    }
}
