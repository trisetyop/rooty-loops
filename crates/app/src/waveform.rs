//! Widget waveform: seleksi dengan drag, zoom/geser dengan scroll.
use std::ops::Range;

use daw_core::Clip;
use daw_core::peaks::Peaks;
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};

#[derive(Default)]
pub struct View {
    /// Frame paling kiri yang tampak.
    pub start: f64,
    /// Frame per titik layar. 0 = belum diatur (paskan ke lebar).
    pub zoom: f64,
    anchor: usize,
    /// Cache puncak beserta revisi editor saat dibuat.
    peaks: Option<(u64, Peaks)>,
}

impl View {
    pub fn fit(&mut self) {
        self.zoom = 0.0;
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        clip: &Clip,
        revision: u64,
        sel: &mut Range<usize>,
        playhead: Option<usize>,
    ) {
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let width = rect.width().max(1.0) as f64;
        let len = clip.len() as f64;
        let fit = (len / width).max(0.01);
        if self.zoom <= 0.0 {
            self.zoom = fit;
            self.start = 0.0;
        }

        if response.hovered() {
            let (scroll, pinch, pointer) = ui.input(|i| {
                (
                    i.smooth_scroll_delta(),
                    i.zoom_delta(),
                    i.pointer.hover_pos(),
                )
            });
            let x = pointer.map_or(0.0, |p| (p.x - rect.left()) as f64);
            let under = self.start + x * self.zoom;
            // Scroll vertikal / pinch = zoom di posisi kursor; horizontal = geser.
            let factor = pinch as f64 * (scroll.y as f64 * 0.005).exp();
            if factor != 1.0 {
                self.zoom = (self.zoom / factor).clamp(0.02, fit.max(0.02));
                self.start = under - x * self.zoom;
            }
            self.start -= scroll.x as f64 * self.zoom;
        }
        self.start = self.start.clamp(0.0, (len - width * self.zoom).max(0.0));

        let frame_at = |p: Pos2| {
            (self.start + (p.x - rect.left()) as f64 * self.zoom)
                .round()
                .clamp(0.0, len) as usize
        };
        if response.drag_started()
            && let Some(p) = ui.input(|i| i.pointer.press_origin())
        {
            self.anchor = frame_at(p);
        }
        if let Some(p) = response.interact_pointer_pos() {
            let here = frame_at(p);
            if response.dragged() {
                *sel = self.anchor.min(here)..self.anchor.max(here);
            } else if response.clicked() {
                *sel = here..here;
            }
        }

        if self.peaks.as_ref().is_none_or(|(r, _)| *r != revision) {
            self.peaks = Some((revision, Peaks::new(&clip.channels)));
        }
        let peaks = &self.peaks.as_ref().unwrap().1;

        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 4.0, Color32::from_rgb(24, 27, 31));
        let x_of = |f: usize| rect.left() + ((f as f64 - self.start) / self.zoom) as f32;
        if sel.start < sel.end {
            let area = Rect::from_x_y_ranges(x_of(sel.start)..=x_of(sel.end), rect.y_range());
            painter.rect_filled(area, 0.0, Color32::from_rgb(52, 70, 96));
        }

        let lane = rect.height() / clip.channels.len() as f32;
        let wave = Stroke::new(1.0, Color32::from_rgb(255, 160, 60));
        for (c, data) in clip.channels.iter().enumerate() {
            let mid = rect.top() + lane * (c as f32 + 0.5);
            let amp = lane * 0.46;
            painter.hline(
                rect.x_range(),
                mid,
                Stroke::new(1.0, Color32::from_gray(60)),
            );
            for px in 0..rect.width() as usize {
                let a = (self.start + px as f64 * self.zoom) as usize;
                if a >= data.len() {
                    break;
                }
                // Sertakan 1 sampel tetangga agar garis tersambung saat zoom dekat.
                let b = (self.start + (px + 1) as f64 * self.zoom).ceil() as usize + 1;
                let (lo, hi) = peaks.range(c, data, a..b.min(data.len()));
                let x = rect.left() + px as f32 + 0.5;
                let top = mid - hi.clamp(-1.0, 1.0) * amp;
                let bottom = mid - lo.clamp(-1.0, 1.0) * amp;
                painter.line_segment(
                    [Pos2::new(x, top), Pos2::new(x, bottom.max(top + 1.0))],
                    wave,
                );
            }
        }

        let cursor = Stroke::new(1.0, Color32::WHITE);
        if sel.start == sel.end {
            painter.vline(x_of(sel.start), rect.y_range(), cursor);
        }
        if let Some(p) = playhead {
            painter.vline(
                x_of(p),
                rect.y_range(),
                Stroke::new(2.0, Color32::LIGHT_GREEN),
            );
        }
        painter.text(
            rect.left_top() + Vec2::new(8.0, 6.0),
            egui::Align2::LEFT_TOP,
            "drag: pilih · scroll: zoom · shift+scroll: geser",
            egui::FontId::proportional(11.0),
            Color32::from_gray(130),
        );
    }
}
