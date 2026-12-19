use eframe::egui;
use rimescope_io::runner::depth::Layer;
struct View {
    layer: Layer,
    low: f32,
    high: f32,
    mix: f32,
    texture: Option<egui::TextureHandle>,
}
impl eframe::App for View {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        ui.heading(&self.layer.info);
        let changed = ui
            .add(egui::Slider::new(&mut self.mix, 0.0..=1.0).text("Depth opacity"))
            .changed();
        ui.label(format!(
            "Blue to red · {:.4} to {:.4} · original image at 0%",
            self.low, self.high
        ));
        if changed || self.texture.is_none() {
            let mut rgb = self.layer.rgb.clone();
            for (px, d) in rgb
                .as_chunks_mut::<3>()
                .0
                .iter_mut()
                .zip(&self.layer.values)
            {
                let x = ((d - self.low) / (self.high - self.low).max(f32::EPSILON)).clamp(0., 1.);
                for (v, c) in px.iter_mut().zip([x, 1. - (2. * x - 1.).abs(), 1. - x]) {
                    *v = (*v as f32 * (1. - self.mix) + 255. * c * self.mix).round() as u8;
                }
            }
            let image = egui::ColorImage::from_rgb(self.layer.size, &rgb);
            self.texture = Some(ui.ctx().load_texture("depth", image, Default::default()));
        }
        if let Some(t) = &self.texture {
            let size = t.resolution_vec2();
            let scale = (ui.available_width() / size.x)
                .min(ui.available_height() / size.y)
                .max(0.01);
            let response = ui.image((t.id(), size * scale));
            if let Some(p) = response.hover_pos() {
                let d = (p - response.rect.min) / scale;
                if d.x < size.x && d.y < size.y {
                    response.on_hover_text(format!(
                        "({}, {})  {:.5}",
                        d.x as usize,
                        d.y as usize,
                        self.layer.values[d.y as usize * self.layer.size[0] + d.x as usize]
                    ));
                }
            }
        }
    }
}
pub fn show(path: &std::path::Path) -> anyhow::Result<()> {
    let layer = rimescope_io::runner::depth::read(path)?;
    let low = layer.values.iter().copied().fold(f32::INFINITY, f32::min);
    let high = layer.values.iter().copied().fold(0., f32::max);
    eframe::run_native(
        "RimeScope · Depth",
        Default::default(),
        Box::new(move |_| {
            Ok(Box::new(View {
                layer,
                low,
                high,
                mix: 0.5,
                texture: None,
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
