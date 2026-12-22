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
    support: Option<rimescope_io::support::Support>,
    peer: Option<Peer>,
    raw: Option<image::RgbImage>,
    layer: Option<rimescope_io::footprint::Layer>,
    picked: Option<(usize, String)>,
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
fn panel(root: &Path, data: &Value, row: usize, width: u32) -> Result<image::RgbImage> {
    let view = &data["views"][row];
    let path = root
        .join(view["panel"].as_str().context("missing panel")?)
        .canonicalize()?;
    ensure!(
        path.starts_with(root.canonicalize()?) && path.is_file(),
        "panel outside audit"
    );
    if let Some(hash) = view.get("panel_sha256") {
        ensure!(
            *hash == rimescope_io::runner::digest(&path)?,
            "changed sensor panel"
        );
    }
    let reader = image::ImageReader::open(&path)?.with_guessed_format()?;
    ensure!(
        reader.into_dimensions()? == (4 * width, width),
        "bad sensor panel size"
    );
    Ok(image::open(path)?.into_rgb8())
}
fn values(img: &image::RgbImage, x: u32, y: u32, n: u32) -> String {
    let p = |k: u32| img.get_pixel(x + k * n, y).0;
    let [z, a, missing] = p(3);
    let state = if missing == 255 {
        "no median"
    } else if z > 0 {
        "median encoded"
    } else {
        "unknown"
    };
    format!(
        "RGB {:?} → {:?} · opacity {a}/255 · {state} (inverse range {z}/255)",
        p(0),
        p(1)
    )
}
struct Peer {
    root: PathBuf,
    data: Value,
    support: Option<rimescope_io::support::Support>,
    layer: Option<rimescope_io::footprint::Layer>,
}
impl Peer {
    fn open(root: PathBuf, first: &Value) -> Result<Self> {
        let data: Value = serde_json::from_reader(fs::File::open(root.join("scores.json"))?)?;
        let (frames, _) = parse(&data)?;
        rimescope_io::runner::stages::measure(first, &data)?;
        let layer = rimescope_io::footprint::Layer::load(&root, &data, &frames)?;
        let support = rimescope_io::support::Support::load(&root, &data)?;
        Ok(Self {
            root,
            data,
            support,
            layer,
        })
    }
}
fn info(
    layer: Option<&rimescope_io::footprint::Layer>,
    support: Option<&rimescope_io::support::Support>,
    frame: u64,
    eye: usize,
    x: u32,
    y: u32,
) -> String {
    let policy = support
        .and_then(|v| v.hint(eye, x, y).ok())
        .unwrap_or_else(|| "Support unavailable".into());
    let axes = layer
        .map(|l| l.hint(frame, eye, x, y))
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| " · no projection at this frame".into());
    format!("{policy}{axes}")
}
impl Audit {
    fn load(&mut self, ctx: &egui::Context, row: usize) -> Result<()> {
        if self.current.as_ref().is_some_and(|(id, _)| *id == row) {
            return Ok(());
        }
        let rgb = panel(&self.path, &self.data, row, self.width)?;
        let size = [4 * self.width as usize, self.width as usize];
        self.current = Some((
            row,
            ctx.load_texture(
                "Sensor",
                egui::ColorImage::from_rgb(size, rgb.as_raw()),
                egui::TextureOptions::LINEAR,
            ),
        ));
        self.raw = Some(rgb);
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
        if self.picked.as_ref().is_some_and(|(r, _)| *r != row) {
            self.picked = None;
        }
        if let Some(layer) = &self.layer
            && ui
                .button(format!("Inspect projected axes at frame {}", layer.frame))
                .clicked()
            && let Some(j) = self.frames.iter().position(|&f| f == layer.frame)
        {
            self.index = j;
            self.picked = None;
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("Compare same pixel…").clicked()
                && let Some(dir) = rfd::FileDialog::new().pick_folder()
            {
                self.peer = None;
                self.picked = None;
                match Peer::open(dir, &self.data) {
                    Ok(peer) => self.peer = Some(peer),
                    Err(e) => self.picked = Some((row, format!("Cannot compare: {e:#}"))),
                }
            }
            if let Some(v) = &self.peer {
                ui.label(format!("B · {}", v.root.display()));
                if ui.button("Detach").clicked() {
                    self.peer = None;
                    self.picked = None;
                }
            } else if self.data["fixture"].is_string() {
                ui.label("Synthetic control · no physical depth");
            }
        });
        if let Some((_, hint)) = &self.picked {
            ui.monospace(hint);
        }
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
                                if r.clicked()
                                    && let Some(img) = &self.raw
                                {
                                    let (x, y) = (
                                        (xy.x as u32).min(self.width - 1),
                                        (xy.y as u32).min(self.width - 1),
                                    );
                                    let f = self.frames[self.index];
                                    let mut hint = format!(
                                        "({x},{y}) A {}\n{}",
                                        values(img, x, y, self.width),
                                        info(
                                            self.layer.as_ref(),
                                            self.support.as_ref(),
                                            f,
                                            self.eye,
                                            x,
                                            y
                                        )
                                    );
                                    if let Some(p) = &self.peer {
                                        match panel(&p.root, &p.data, row, self.width) {
                                            Ok(other)
                                                if other.get_pixel(x, y) == img.get_pixel(x, y) =>
                                            {
                                                hint += &format!(
                                                    "\nB {}\n{}",
                                                    values(&other, x, y, self.width),
                                                    info(
                                                        p.layer.as_ref(),
                                                        p.support.as_ref(),
                                                        f,
                                                        self.eye,
                                                        x,
                                                        y
                                                    )
                                                )
                                            }
                                            Ok(_) => hint += "\nB reference pixel differs",
                                            Err(e) => {
                                                hint += &format!("\nB panel unavailable: {e:#}")
                                            }
                                        }
                                    }
                                    self.picked = Some((row, hint));
                                }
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
pub fn show(
    path: &Path,
    explicit: Option<PathBuf>,
    surface: Option<PathBuf>,
    peer: Option<PathBuf>,
) -> Result<()> {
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
    let layer = rimescope_io::footprint::Layer::load(path, &data, &frames)?;
    let view = Audit {
        support: rimescope_io::support::Support::load(path, &data)?,
        peer: peer.map(|p| Peer::open(p, &data)).transpose()?,
        raw: None,
        layer,
        picked: None,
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
