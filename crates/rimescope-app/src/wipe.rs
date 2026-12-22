use eframe::egui;
use rimescope_core::Scene;
type Mark = (i64, usize, [usize; 2]);
fn save(
    path: &std::path::Path,
    labels: &[String; 2],
    source: &str,
    marks: &[Mark],
) -> anyhow::Result<()> {
    use std::io::Write;
    let mut out = std::io::BufWriter::new(std::fs::File::create_new(path)?);
    writeln!(out, "source,frame,side,model,x_px,y_px")?;
    for (frame, side, [x, y]) in marks {
        writeln!(
            out,
            "{source},{frame},{},{},{x},{y}",
            ["A", "B"][*side],
            labels[*side]
        )?;
    }
    out.flush()?;
    Ok(())
}
fn lines(marks: &[Mark], source: &str, crop: [usize; 2]) -> anyhow::Result<serde_json::Value> {
    let mut groups = std::collections::BTreeMap::<i64, Vec<[usize; 2]>>::new();
    for &(f, side, p) in marks {
        anyhow::ensure!(side == 0, "Mark both endpoints on reference A only");
        groups.entry(f).or_default().push(p);
    }
    anyhow::ensure!(!groups.is_empty(), "No marks");
    let mut frames = serde_json::Map::new();
    for (f, pts) in groups {
        let [[x, y], [u, v]] = pts[..] else {
            anyhow::bail!("Frame {f} requires two marks")
        };
        let slope = (v as f64 - y as f64) / (u as f64 - x as f64);
        let cx = (x + u) as f64 / 2. - crop[0] as f64;
        let cy = (y + v) as f64 / 2. - crop[1] as f64;
        anyhow::ensure!(
            u.abs_diff(x) >= 12
                && slope.abs() <= 1.
                && (32.0..448.).contains(&cx)
                && (45.0..195.).contains(&cy),
            "Frame {f} outside scoring limits"
        );
        frames.insert(f.to_string(),serde_json::json!({"line":[cx,cy,slope],"label":"manual","pitch":"unknown","visible":true}));
    }
    Ok(serde_json::json!({"version":1,"source":source,"crop":crop,"frames":frames}))
}
#[test]
fn annotation_needs_two_reference_points() -> anyhow::Result<()> {
    let mut m = [(1, 0, [110, 120]), (1, 0, [150, 130])];
    let data = lines(&m, "s", [20, 30])?;
    assert_eq!(
        data["frames"]["1"]["line"],
        serde_json::json!([110., 95., 0.25])
    );
    m[1].1 = 1;
    assert!(lines(&m, "s", [20, 30]).is_err());
    Ok(())
}
#[path = "annotations.rs"]
mod annotations;
struct Wipe {
    annotations: annotations::Annotations,
    visual: bool,
    source: String,
    marks: Vec<Mark>,
    status: String,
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
        let a = &self.scenes[0];
        let n = a.frames.len();
        ui.heading(format!(
            "A {}    B {}   ·   {}",
            rimescope_io::compare::label(&self.labels[0]),
            rimescope_io::compare::label(&self.labels[1]),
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
            if ui.button("Prev").clicked() {
                self.playing = false;
                self.i = self.i.saturating_sub(1);
            }
            if ui.button("Next").clicked() {
                self.playing = false;
                self.i = (self.i + 1).min(n - 1);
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
        let frame = a.frames[i].index;
        if self.visual {
            ui.colored_label(
                egui::Color32::YELLOW,
                "Visual only · camera poses may differ · measurements disabled",
            );
        } else if let Some(crop) = self.crop {
            if !self.playing {
                self.annotate(ui, frame, crop);
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(format!(
                    "Right-click a static edge · {} marks",
                    self.marks.len()
                ));
                if ui.button("Undo").clicked() {
                    self.marks.pop();
                }
                if ui.button("Save CSV").clicked()
                    && let Some(p) = rfd::FileDialog::new()
                        .set_file_name("edges.csv")
                        .save_file()
                {
                    self.status = save(&p, &self.labels, &self.source, &self.marks)
                        .map_or_else(|e| e.to_string(), |_| "Saved".into());
                }
                if ui
                    .button("Save reference lines")
                    .on_hover_text("Select A and mark two endpoints per frame")
                    .clicked()
                    && let Some(p) = rfd::FileDialog::new()
                        .set_file_name("lines.json")
                        .save_file()
                {
                    self.status = (|| -> anyhow::Result<()> {
                        let id = self.scenes[0].erp.camera_digest.as_deref().ok_or_else(|| {
                            anyhow::anyhow!("Use a camera-verified comparison to save annotations")
                        })?;
                        let doc = self
                            .annotations
                            .document(&self.marks, &self.source, crop, id)?;
                        serde_json::to_writer_pretty(std::fs::File::create_new(p)?, &doc)?;
                        Ok(())
                    })()
                    .map_or_else(|e| e.to_string(), |_| "Saved lines".into())
                }
                ui.label(&self.status);
            });
        }
        let [a, b] = &self.scenes;
        let mut pixels = b.preview[i].clone();
        for (l, r) in pixels
            .as_chunks_mut::<1440>()
            .0
            .iter_mut()
            .zip(a.preview[i].as_chunks::<1440>().0)
        {
            l[..self.x * 3].copy_from_slice(&r[..self.x * 3]);
        }
        let img = egui::ColorImage::from_rgb([480, 240], &pixels);
        let opt = egui::TextureOptions::NEAREST;
        let tex = if let Some(mut tex) = self.tex.take() {
            tex.set(img, opt);
            tex
        } else {
            ui.ctx().load_texture("wipe", img, opt)
        };
        let width = ui.available_width().min(ui.available_height() * 2.).max(1.);
        let response = ui.add(
            egui::Image::new((tex.id(), egui::vec2(width, width / 2.)))
                .sense(egui::Sense::click_and_drag()),
        );
        if !self.visual
            && let Some([x, y]) = self.crop
        {
            if let Some(v) = self.annotations.saved.get(&frame)
                && v["visible"] == true
                && let Ok([cx, cy, m]) = serde_json::from_value::<[f32; 3]>(v["line"].clone())
            {
                let pt =
                    |dx: f32| response.rect.min + egui::vec2(cx + dx, cy + m * dx) * (width / 480.);
                ui.painter().line_segment(
                    [pt(-24.), pt(24.)],
                    egui::Stroke::new(1.5, egui::Color32::GREEN),
                );
            }
            if response.secondary_clicked()
                && let Some(p) = response.interact_pointer_pos()
            {
                self.playing = false;
                let d = (p - response.rect.min) * (480. / width);
                let u = (d.x as usize).min(479);
                self.marks.push((
                    frame,
                    usize::from(u >= self.x),
                    [x + u, y + (d.y as usize).min(239)],
                ));
            }
            for &(f, side, [u, v]) in &self.marks {
                if f == frame && side == usize::from(u - x >= self.x) {
                    let pt = response.rect.min
                        + egui::vec2((u - x) as f32 + 0.5, (v - y) as f32 + 0.5) * (width / 480.);
                    ui.painter().circle_stroke(
                        pt,
                        4.,
                        egui::Stroke::new(1.5, egui::Color32::YELLOW),
                    );
                }
            }
        }
        if (response.clicked() || response.dragged_by(egui::PointerButton::Primary))
            && let Some(p) = response.interact_pointer_pos()
        {
            self.x = (((p.x - response.rect.left()) / width).clamp(0., 1.) * 480.) as usize;
        }
        self.tex = Some(tex);
    }
}
pub fn show(
    scenes: [Scene; 2],
    labels: [String; 2],
    crop: Option<[usize; 2]>,
    source: String,
    visual: bool,
) -> anyhow::Result<()> {
    eframe::run_native(
        "RimeScope · Wipe",
        Default::default(),
        Box::new(move |cc| {
            cc.egui_ctx.set_theme(egui::Theme::Dark);
            Ok(Box::new(Wipe {
                scenes,
                visual,
                annotations: Default::default(),
                labels,
                crop,
                i: 0,
                x: 240,
                playing: false,
                last: std::time::Instant::now(),
                tex: None,
                source,
                marks: vec![],
                status: String::new(),
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
