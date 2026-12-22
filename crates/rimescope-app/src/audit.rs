//! Inspect precomputed four-column sensor panels without loading an entire run into memory.
use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[path = "links.rs"]
mod links;
#[path = "surface.rs"]
mod surface;
struct Audit {
    probe: surface::Probe,
    links: links::Links,
    path: PathBuf,
    data: Value,
    frames: Vec<u64>,
    width: u32,
    index: usize,
    eye: usize,
    zoom: bool,
    current: Option<(usize, egui::TextureHandle)>,
}
fn parse(data: &Value) -> Result<(Vec<u64>, u32)> {
    let width = u32::try_from(data["width"].as_u64().context("width")?)?;
    let views = data["views"].as_array().context("views")?;
    ensure!(
        data["protocol"] == "sensor-audit-v1"
            && (16..=2048).contains(&width)
            && (2..=8192).contains(&views.len())
            && views.len().is_multiple_of(2),
        "invalid sensor audit"
    );
    let mut ids = Vec::new();
    for pair in views.as_chunks::<2>().0 {
        let frame = pair[0]["frame"].as_u64().context("missing frame")?;
        ensure!(ids.last().is_none_or(|x| *x < frame), "unordered frames");
        for (eye, v) in pair.iter().enumerate() {
            ensure!(
                v["eye"] == eye
                    && v["frame"] == frame
                    && v["panel"] == format!("{frame}-{eye}.png"),
                "mismatched eye, time or panel name"
            );
        }
        ids.push(frame);
    }
    Ok((ids, width))
}
impl Audit {
    fn load(&mut self, ctx: &egui::Context, row: usize) -> Result<()> {
        if self.current.as_ref().is_some_and(|(id, _)| *id == row) {
            return Ok(());
        }
        let path = self
            .path
            .join(format!("{}-{}.png", self.frames[self.index], self.eye));
        let reader = image::ImageReader::open(&path)?.with_guessed_format()?;
        ensure!(
            reader.into_dimensions()? == (4 * self.width, self.width),
            "bad sensor panel size"
        );
        let rgb = image::open(path)?.into_rgb8();
        let size = [4 * self.width as usize, self.width as usize];
        self.current = Some((
            row,
            ctx.load_texture(
                "Sensor",
                egui::ColorImage::from_rgb(size, rgb.as_raw()),
                egui::TextureOptions::LINEAR,
            ),
        ));
        Ok(())
    }
}
impl eframe::App for Audit {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        ui.heading("Sensor reconstruction");
        ui.horizontal_wrapped(|ui| {
            ui.label(self.data["split"].as_str().unwrap_or("unspecified"));
            if let Some(pose) = self.data["pose_model"].as_str() {
                ui.monospace(pose);
            }
            if let Some(scale) = self.data["foreground_footprint"].as_f64()
                && scale != 1.0
            {
                ui.colored_label(
                    egui::Color32::YELLOW,
                    format!("Diagnostic footprint ×{scale:.2}"),
                );
            }
            ui.separator();
            ui.selectable_value(&mut self.eye, 0, "Eye 0");
            ui.selectable_value(&mut self.eye, 1, "Eye 1");
            ui.checkbox(&mut self.zoom, "Native pixels");
            if ui.button("Previous").clicked() {
                self.index = self.index.saturating_sub(1);
            }
            if ui.button("Next").clicked() {
                self.index = (self.index + 1).min(self.frames.len() - 1);
            }
            ui.add(egui::Slider::new(&mut self.index, 0..=self.frames.len() - 1).show_value(false));
        });
        self.links
            .controls(ui, &self.frames, &mut self.index, self.eye);
        self.probe
            .controls(ui, &mut self.index, &mut self.eye, self.width);
        self.links
            .map_window(ui.ctx(), self.frames[self.index], self.eye);
        let row = 2 * self.index + self.eye;
        let m = &self.data["views"][row]["metrics"];
        let metric = |k: &str| {
            m[k].as_f64()
                .map_or_else(|| "n/a".to_string(), |x| format!("{x:.2}"))
        };
        ui.monospace(format!(
            "Frame {}    PSNR {} dB    L1 {} / 255    Median depth {} / {} px",
            self.frames[self.index],
            metric("psnr_db"),
            metric("l1_255"),
            m["median_depth_pixels"],
            m["pixels"]
        ));
        if let Err(e) = self.load(ui.ctx(), row) {
            ui.colored_label(egui::Color32::LIGHT_RED, e.to_string());
            return;
        }
        if let Some((_, tex)) = &self.current {
            let size = if self.zoom {
                self.width as f32
            } else {
                ((ui.available_width() - 20.) * 0.5)
                    .min((ui.available_height() - 72.) * 0.5)
                    .max(30.)
            };
            egui::ScrollArea::both().show(ui, |ui| {
                egui::Grid::new("audit").show(ui, |ui| {
                    for (col, title) in [
                        "Reference",
                        "Model prediction",
                        "Absolute RGB error × 4",
                        "Red: inverse range · green: opacity · blue: missing median",
                    ]
                    .iter()
                    .enumerate()
                    {
                        ui.vertical(|ui| {
                            ui.label(*title);
                            let uv = egui::Rect::from_min_max(
                                egui::pos2(col as f32 * 0.25, 0.),
                                egui::pos2((col + 1) as f32 * 0.25, 1.),
                            );
                            let r = ui.add(
                                egui::Image::new((tex.id(), egui::vec2(size, size)))
                                    .uv(uv)
                                    .sense(egui::Sense::click()),
                            );
                            if col == 0 {
                                self.probe.paint(ui, &r, row, self.width);
                            }
                            self.links.paint(
                                ui,
                                r.rect,
                                self.frames[self.index],
                                self.eye,
                                self.width,
                                r.clicked().then(|| r.interact_pointer_pos()).flatten(),
                            );
                            if let Some(p) = r.hover_pos() {
                                let xy = (p - r.rect.min) * (self.width as f32 / size);
                                r.on_hover_text(format!(
                                    "x {}   y {}{}",
                                    xy.x as u32,
                                    xy.y as u32,
                                    self.probe.hint(xy.x as u32, xy.y as u32, self.width)
                                ));
                            }
                        });
                        if col % 2 == 1 {
                            ui.end_row();
                        }
                    }
                });
            });
        }
    }
}
pub fn show(path: &Path, explicit: Option<PathBuf>, surface: Option<PathBuf>) -> Result<()> {
    let data: Value = serde_json::from_reader(fs::File::open(path.join("scores.json"))?)?;
    let (frames, width) = parse(&data)?;
    let links = match explicit.or_else(|| {
        path.join("links.json")
            .is_file()
            .then(|| path.join("links.json"))
    }) {
        Some(file) => links::Links::load(&file, &data, &frames, width)?,
        None => links::Links::default(),
    };
    let seq = surface
        .map(|p| rimescope_io::surface::Sequence::open(&p, &data, &frames, width))
        .transpose()?;
    let index = seq.as_ref().map_or(0, |s| s.first());
    let view = Audit {
        probe: surface::Probe::new(seq),
        links,
        data,
        path: path.to_owned(),
        frames,
        width,
        index,
        eye: 0,
        zoom: false,
        current: None,
    };
    eframe::run_native(
        "RimeScope · Sensor audit",
        Default::default(),
        Box::new(move |_| Ok(Box::new(view))),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
#[test]
fn validates_pair_identity_before_image_io() {
    use serde_json::json;
    let mut record = json!({"protocol":"sensor-audit-v1","width":32,"views":[
        {"eye":0,"frame":44,"panel":"44-0.png"},{"eye":1,"frame":44,"panel":"44-1.png"}]});
    assert!(parse(&record).is_ok());
    record["views"][1]["frame"] = json!(45);
    assert!(parse(&record).is_err());
    record["views"][1]["frame"] = json!(44);
    record["views"][1]["panel"] = json!("../elsewhere.png");
    assert!(parse(&record).is_err());
}
