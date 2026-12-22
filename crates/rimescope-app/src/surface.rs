use super::*;
use rimescope_io::surface::{Sequence, Surface};

#[derive(Default)]
pub(super) struct Probe {
    sequence: Option<Sequence>,
    active: Option<usize>,
    map: Option<Surface>,
    overlay: Option<egui::TextureHandle>,
    tint: bool,
    // Origin plus its two temporal targets and optional opposite camera.
    focus: Option<[(usize, u32); 4]>,
}
impl Probe {
    pub fn new(sequence: Option<Sequence>) -> Self {
        Self {
            sequence,
            tint: true,
            ..Default::default()
        }
    }
    pub fn controls(&mut self, ui: &mut egui::Ui, idx: &mut usize, eye: &mut usize, n: u32) {
        let Some(seq) = &self.sequence else { return };
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.tint, "Depth support");
            ui.label("Green: consistent · orange: possible occlusion · pink: cycle error");
            if let Some(targets) = self.focus {
                for ((row, p), label) in
                    targets
                        .into_iter()
                        .zip(["Origin", "Earlier", "Later", "Peer projection"])
                {
                    if ui
                        .add_enabled(p != u32::MAX, egui::Button::new(label))
                        .clicked()
                    {
                        *idx = row / 2;
                        *eye = row % 2;
                    }
                }
            } else {
                ui.label("Click near a green pixel to follow its projections.");
            }
        });
        let row = *idx * 2 + *eye;
        if self.active != Some(row) {
            self.active = None;
            self.map = None;
            self.overlay = None;
            match seq.load(row) {
                Ok(map) => {
                    self.active = Some(row);
                    self.map = map;
                }
                Err(e) => {
                    ui.colored_label(egui::Color32::LIGHT_RED, e.to_string());
                    return;
                }
            }
        }
        if let Some(map) = &self.map {
            if self.tint && self.overlay.is_none() {
                let mut rgba = Vec::with_capacity(map.samples.len() * 4);
                for s in &map.samples {
                    rgba.extend_from_slice(&match s[2] as u8 {
                        10 => [42, 255, 163, 180],
                        8 => [255, 158, 20, 180],
                        9 => [255, 60, 119, 185],
                        _ => [0; 4],
                    });
                }
                self.overlay = Some(ui.ctx().load_texture(
                    "Support",
                    egui::ColorImage::from_rgba_unmultiplied([n as usize; 2], &rgba),
                    egui::TextureOptions::NEAREST,
                ));
            }
        } else {
            ui.label("No surface data for this frame");
        }
    }
    pub fn paint(&mut self, ui: &egui::Ui, r: &egui::Response, row: usize, n: u32) {
        if self.sequence.is_none() {
            return;
        }
        if self.tint
            && let Some(tex) = &self.overlay
        {
            ui.painter().image(
                tex.id(),
                r.rect,
                egui::Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., 1.)),
                egui::Color32::WHITE,
            );
        }
        if r.clicked()
            && let Some(p) = r.interact_pointer_pos()
            && let Some(map) = &self.map
        {
            let xy = (p - r.rect.min) * (n as f32 / r.rect.width());
            let mut best = 26;
            self.focus = None;
            for u in (xy.x as u32).saturating_sub(5)..=(xy.x as u32 + 5).min(n - 1) {
                for v in (xy.y as u32).saturating_sub(5)..=(xy.y as u32 + 5).min(n - 1) {
                    let d = u.abs_diff(xy.x as u32).pow(2) + v.abs_diff(xy.y as u32).pow(2);
                    if d < best
                        && let Some([a, b, c]) = map.lookup(v * n + u)
                    {
                        best = d;
                        self.focus =
                            Some([(row, v * n + u), (row - 2, a), (row + 2, b), (row ^ 1, c)]);
                    }
                }
            }
            ui.ctx().request_repaint();
        }
        if let Some(targets) = self.focus {
            for (t, p) in targets {
                if t == row && p != u32::MAX {
                    let pos = r.rect.min
                        + egui::vec2((p % n) as f32 + 0.5, (p / n) as f32 + 0.5)
                            * (r.rect.width() / n as f32);
                    ui.painter().circle_stroke(
                        pos,
                        7.,
                        egui::Stroke::new(2., egui::Color32::YELLOW),
                    );
                }
            }
        }
    }
    pub fn hint(&self, x: u32, y: u32, n: u32) -> String {
        if x < n
            && y < n
            && let Some(map) = &self.map
        {
            let [d, g, s] = map.samples[(n * y + x) as usize];
            let state = [
                "outside",
                "flat",
                "boundary",
                "appearance",
                "ambiguous",
                "inconsistent",
                "unchecked",
                "no reverse",
                "possible occlusion",
                "cycle error",
                "consistent",
            ][s as usize];
            if d > 0. {
                return format!(" · {state} · range {d:.3} model units · margin {g:.1}");
            }
            return format!(" · {state}");
        }
        String::new()
    }
}
