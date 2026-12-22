//! Optional calibrated observation overlays, expressed at panel pixel centers.
use super::*;
use egui::{Color32, Pos2, Rect, Stroke};
use std::collections::BTreeSet;

#[derive(Clone, Copy)]
struct Link {
    frame: u64,
    eye: usize,
    id: u64,
    held: bool,
    uv: [f32; 2],
    projected: Option<[f32; 2]>,
    xyz: Option<[f64; 3]>,
    dt: f64,
}
impl Link {
    fn residual(self) -> Option<f32> {
        self.projected
            .map(|[x, y]| (x - self.uv[0]).hypot(y - self.uv[1]))
    }
}
#[derive(Default)]
pub(super) struct Links {
    rows: Vec<Link>,
    selected: Option<Link>,
    held_only: bool,
    orbit: [f32; 2],
    map: bool,
    show: bool,
}
impl Links {
    pub fn load(path: &Path, data: &Value, frames: &[u64], width: u32) -> Result<Self> {
        ensure!(
            fs::metadata(path)?.len() <= 64 * 1024 * 1024,
            "links too large"
        );
        let v: Value = serde_json::from_reader(fs::File::open(path)?)?;
        Self::parse(&v, data, frames, width)
    }
    fn parse(v: &Value, data: &Value, frames: &[u64], width: u32) -> Result<Self> {
        ensure!(
            v["protocol"] == "sensor-links-v1"
                && v["width"] == width
                && data["split"] == "training"
                && v["capture_sha256"]
                    .as_str()
                    .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                && v["capture_sha256"] == data["capture_sha256"],
            "wrong sensor links, capture or split"
        );
        let mut rows = Vec::new();
        let mut seen = BTreeSet::new();
        for r in v["records"].as_array().context("missing link records")? {
            type Record = (
                u64,
                usize,
                u64,
                bool,
                [f32; 2],
                Option<[f32; 2]>,
                Option<[f64; 3]>,
                f64,
            );
            let (frame, eye, id, held, uv, projected, xyz, dt): Record =
                serde_json::from_value(r.clone())?;
            ensure!(
                eye < 2
                    && frames.binary_search(&frame).is_ok()
                    && seen.insert((frame, eye, id, held))
                    && uv.iter().all(|&x| x >= -0.5 && x < width as f32 - 0.5)
                    && projected
                        .iter()
                        .flatten()
                        .all(|x| x.is_finite() && x.abs() < 1e7)
                    && xyz
                        .iter()
                        .flatten()
                        .all(|v| v.is_finite() && v.abs() < 1e100)
                    && dt.is_finite(),
                "unbound or invalid observation"
            );
            rows.push(Link {
                frame,
                eye,
                id,
                held,
                uv,
                projected,
                xyz,
                dt,
            });
        }
        rows.sort_by(|a, b| {
            b.residual()
                .unwrap_or(-1.)
                .total_cmp(&a.residual().unwrap_or(-1.))
        });
        Ok(Self {
            rows,
            show: true,
            ..Default::default()
        })
    }
    fn belongs(&self, r: &Link, frame: u64, eye: usize) -> bool {
        r.frame == frame && r.eye == eye && (!self.held_only || r.held)
    }
    fn pick(&self, frame: u64, eye: usize, uv: [f32; 2], radius: f32) -> Option<Link> {
        let distance = |r: &Link| (r.uv[0] - uv[0]).hypot(r.uv[1] - uv[1]);
        self.rows
            .iter()
            .filter(|r| self.belongs(r, frame, eye) && distance(r) <= radius)
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
            .copied()
    }
    pub fn controls(&mut self, ui: &mut egui::Ui, frames: &[u64], index: &mut usize, eye: usize) {
        if self.rows.is_empty() {
            return;
        }
        let f = frames[*index];
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.show, "Reprojections");
            ui.checkbox(&mut self.map, "3D points");
            if ui
                .checkbox(&mut self.held_only, "Held tracks only")
                .changed()
            {
                self.selected = None;
            }
            let mut cur = self.rows.iter().filter(|r| self.belongs(r, f, eye));
            let n = cur.clone().count();
            let missing = cur.clone().filter(|r| r.projected.is_none()).count();
            ui.label(format!("{n} links · {missing} unprojected"));
            if ui.button("Largest residual").clicked() {
                self.selected = cur.find(|r| r.projected.is_some()).copied();
            }
            if let Some(s) = self.selected
                && s.eye == eye
                && !s.held
            {
                let hits = self
                    .rows
                    .iter()
                    .filter(|r| r.eye == eye && r.id == s.id && !r.held);
                if ui.button("Previous track view").clicked()
                    && let Some(r) = hits.clone().filter(|r| r.frame < f).max_by_key(|r| r.frame)
                    && let Ok(i) = frames.binary_search(&r.frame)
                {
                    *index = i;
                    self.selected = Some(*r);
                }
                if ui.button("Next track view").clicked()
                    && let Some(r) = hits.filter(|r| r.frame > f).min_by_key(|r| r.frame)
                    && let Ok(i) = frames.binary_search(&r.frame)
                {
                    *index = i;
                    self.selected = Some(*r);
                }
            }
        });
        if let Some(r) = self
            .selected
            .filter(|r| self.belongs(r, frames[*index], eye))
        {
            let xyz = r.xyz.map_or_else(
                || "untriangulated".into(),
                |[x, y, z]| format!("XYZ {x:.3}, {y:.3}, {z:.3}"),
            );
            let error = r
                .residual()
                .map_or_else(|| "no prediction".into(), |v| format!("{v:.2} px"));
            ui.monospace(format!(
                "{} {} · ({:.1}, {:.1}) · {error} · {xyz} · row {:+.0} µs",
                if r.held { "held track" } else { "map point" },
                r.id,
                r.uv[0],
                r.uv[1],
                r.dt
            ));
        } else {
            ui.label(
                "Click an observation · cyan measured · orange projected · magenta unavailable",
            );
        }
    }
    pub fn map_window(&mut self, ctx: &egui::Context, frame: u64, eye: usize) {
        if !self.map {
            return;
        }
        let mut open = true;
        egui::Window::new("Observation map")
            .open(&mut open)
            .default_size([290., 300.])
            .show(ctx, |ui| {
                ui.label("Drag to rotate · click a point to locate its pixel");
                let (rect, response) = ui.allocate_exact_size(
                    ui.available_size().max(egui::vec2(90., 90.)),
                    egui::Sense::click_and_drag(),
                );
                let delta = response.drag_motion();
                self.orbit[0] += delta.x * 0.01;
                self.orbit[1] += delta.y * 0.01;
                let (sy, cy) = self.orbit[0].sin_cos();
                let (sx, cx) = self.orbit[1].sin_cos();
                let mut dots: Vec<_> = self
                    .rows
                    .iter()
                    .filter(|r| self.belongs(r, frame, eye))
                    .filter_map(|r| {
                        let [x, y, z] = r.xyz?;
                        let u = cy as f64 * x + sy as f64 * z;
                        let v = cx as f64 * y - sx as f64 * (cy as f64 * z - sy as f64 * x);
                        let depth = sx as f64 * y + cx as f64 * (cy as f64 * z - sy as f64 * x);
                        Some((*r, u, v, depth))
                    })
                    .collect();
                if dots.is_empty() {
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "No triangulated points",
                        egui::FontId::default(),
                        Color32::GRAY,
                    );
                    return;
                }
                dots.sort_by(|a, b| b.3.total_cmp(&a.3));
                let extent = dots
                    .iter()
                    .fold(1e-8_f64, |a, d| a.max(d.1.abs()).max(d.2.abs()));
                let project = |x: f64, y: f64| {
                    rect.center()
                        + egui::vec2((x / extent) as f32, (y / extent) as f32)
                            * rect.width().min(rect.height())
                            * 0.46
                };
                let mut best = 9.;
                let mut highlight = None;
                for (r, u, v, _) in dots {
                    let p = project(u, v);
                    if response.clicked()
                        && let Some(cursor) = response.interact_pointer_pos()
                        && p.distance(cursor) <= best
                    {
                        self.selected = Some(r);
                        best = p.distance(cursor);
                    }
                    let hit = self
                        .selected
                        .is_some_and(|s| s.eye == r.eye && s.id == r.id && s.held == r.held);
                    if hit {
                        highlight = Some(p);
                    }
                    ui.painter().circle_filled(
                        p,
                        2.,
                        if r.held {
                            Color32::ORANGE
                        } else {
                            Color32::CYAN
                        },
                    );
                }
                if let Some(p) = highlight {
                    ui.painter()
                        .circle_stroke(p, 6., Stroke::new(2., Color32::WHITE));
                }
            });
        self.map = open;
    }
    pub fn paint(
        &mut self,
        ui: &egui::Ui,
        rect: Rect,
        frame: u64,
        eye: usize,
        width: u32,
        click: Option<Pos2>,
    ) {
        if !self.show {
            return;
        }
        let k = rect.width() / width as f32;
        if let Some(p) = click {
            let xy = (p - rect.min) / k;
            self.selected = self.pick(frame, eye, [xy.x - 0.5, xy.y - 0.5], 8. / k);
        }
        let paint = ui.painter_at(rect);
        let to_screen = |a: [f32; 2]| rect.min + egui::vec2(a[0] + 0.5, a[1] + 0.5) * k;
        for r in self.rows.iter().filter(|r| self.belongs(r, frame, eye)) {
            let sel = self
                .selected
                .is_some_and(|s| r.eye == s.eye && r.id == s.id && r.held == s.held);
            let p = to_screen(r.uv);
            if let Some(q) = r.projected {
                paint.line_segment(
                    [p, to_screen(q)],
                    Stroke::new(if sel { 2. } else { 0.8 }, Color32::ORANGE),
                );
                paint.circle_filled(p, if sel { 3. } else { 1.6 }, Color32::CYAN);
            } else {
                paint.circle_filled(p, 2., Color32::MAGENTA);
            }
            if sel {
                paint.circle_stroke(p, 7., Stroke::new(1.5, Color32::WHITE));
            }
        }
    }
}
#[test]
fn bind_and_pick_with_reused_ids() -> Result<()> {
    let h = "a".repeat(64);
    let data = serde_json::json!({"split":"training","capture_sha256":h});
    let mut v = serde_json::json!({"protocol":"sensor-links-v1","capture_sha256":h,"width":64,
      "records":[[2,0,7,false,[4,6],[7,10],[1,2,3],-23],[2,1,7,true,[4,6],null,null,1],[2,0,7,true,[9,7],null,null,5]]});
    let mut links = Links::parse(&v, &data, &[2], 64)?;
    assert_eq!(
        links.pick(2, 0, [4., 6.], 2.).and_then(Link::residual),
        Some(5.)
    );
    assert!(
        links
            .pick(2, 1, [4., 6.], 2.)
            .is_some_and(|l| l.xyz.is_none())
    );
    links.held_only = true;
    assert!(links.pick(2, 0, [4., 6.], 2.).is_none());
    assert!(Links::parse(&v, &data, &[3], 64).is_err());
    v["capture_sha256"] = serde_json::json!("b".repeat(64));
    assert!(Links::parse(&v, &data, &[2], 64).is_err());
    Ok(())
}
