use eframe::egui;
use rimescope_core::Scene;
struct Wipe {
    scenes: [Scene; 2],
    labels: [String; 2],
    crop: Option<[usize; 2]>,
    i: usize,
    x: usize,
    playing: bool,
    last: std::time::Instant,
    tex: Option<egui::TextureHandle>,
}
impl eframe::App for Wipe {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let [a, b] = &self.scenes;
        let n = a.frames.len();
        ui.heading(format!(
            "A {}    B {}   ·   {}",
            &self.labels[0][..12],
            &self.labels[1][..12],
            if self.labels[0] == self.labels[1] {
                "same model"
            } else {
                "different models"
            }
        ));
        ui.label(self.crop.map_or("Scaled preview".to_owned(), |[x, y]| {
            format!("Source ROI ({x}, {y}) 480 × 240")
        }));
        ui.horizontal(|ui| {
            if ui
                .button(if self.playing { "Pause" } else { "Play" })
                .clicked()
            {
                self.playing = !self.playing;
                self.last = std::time::Instant::now();
            }
            if ui.button("A").clicked() {
                self.x = 480;
            }
            if ui.button("B").clicked() {
                self.x = 0;
            }
            if ui.button("Split").clicked() {
                self.x = 240;
            }
            ui.add(egui::Slider::new(&mut self.x, 0..=480).text("Wipe"));
            ui.add(egui::Slider::new(&mut self.i, 0..=n - 1).text("Index"));
        });
        if self.playing {
            let dt = if self.i + 1 < n {
                a.video_ns[self.i + 1] - a.video_ns[self.i]
            } else {
                33_333_333
            };
            if self.last.elapsed().as_nanos() >= dt.max(1) as u128 {
                self.i = (self.i + 1) % n;
                self.last = std::time::Instant::now();
            }
            ui.ctx().request_repaint();
        }
        let i = self.i;
        ui.label(format!(
            "Source frame {}   ·   {:.3} s",
            a.frames[i].index,
            a.video_ns[i] as f64 * 1e-9
        ));
        let mut pixels = b.preview[i].clone();
        for (l, r) in pixels
            .chunks_exact_mut(1440)
            .zip(a.preview[i].chunks_exact(1440))
        {
            l[..self.x * 3].copy_from_slice(&r[..self.x * 3]);
        }
        let img = egui::ColorImage::from_rgb([480, 240], &pixels);
        let opt = egui::TextureOptions::NEAREST;
        let tex = ui.ctx().load_texture("wipe", img, opt);
        let width = ui.available_width().min(ui.available_height() * 2.).max(1.);
        let response = ui.add(
            egui::Image::new((tex.id(), egui::vec2(width, width / 2.)))
                .sense(egui::Sense::click_and_drag()),
        );
        if let Some(p) = response.interact_pointer_pos() {
            self.x = (((p.x - response.rect.left()) / width).clamp(0., 1.) * 480.) as usize;
        }
        self.tex = Some(tex);
    }
}
pub fn show(
    scenes: [Scene; 2],
    labels: [String; 2],
    crop: Option<[usize; 2]>,
) -> anyhow::Result<()> {
    eframe::run_native(
        "RimeScope · Wipe",
        Default::default(),
        Box::new(move |_| {
            Ok(Box::new(Wipe {
                scenes,
                labels,
                crop,
                i: 0,
                x: 240,
                playing: false,
                last: std::time::Instant::now(),
                tex: None,
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
