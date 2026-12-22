use eframe::egui::{self, Color32, Pos2, Stroke};
use rimescope_io::sensors::Sensors;
use std::{
    sync::Arc,
    sync::mpsc::{self, Receiver},
};
pub struct Graphs {
    movie: Arc<rimescope_io::movie::Movie>,
    pending: Option<Receiver<anyhow::Result<Sensors>>>,
    data: Option<Sensors>,
    error: String,
    degrees: bool,
}
impl Graphs {
    pub fn open(movie: Arc<rimescope_io::movie::Movie>) -> Self {
        Self::read(movie, None)
    }
    fn read(source: Arc<rimescope_io::movie::Movie>, profile: Option<std::path::PathBuf>) -> Self {
        let movie = source.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(rimescope_io::sensors::movie_profile(
                &movie,
                profile.as_deref(),
            ));
        });
        Self {
            movie: source,
            pending: Some(rx),
            data: None,
            error: String::new(),
            degrees: true,
        }
    }
    pub fn draw(&mut self, ui: &mut egui::Ui, ms: f64) {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(Ok(d)) => self.data = Some(d),
                Ok(Err(e)) => self.error = format!("{e:#}"),
                Err(mpsc::TryRecvError::Empty) => {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(100));
                    ui.spinner();
                    ui.label("Reading sensors...");
                    return;
                }
                Err(_) => self.error = "Sensor reader stopped".into(),
            }
            self.pending = None;
        }
        if ui
            .button("Import sensor profile for this extension")
            .clicked()
            && let Some(file) = rfd::FileDialog::new()
                .add_filter("Sensor profile", &["json"])
                .pick_file()
        {
            match rimescope_io::sensors::install_profile(&self.movie.path, &file) {
                Ok(saved) => {
                    *self = Self::read(self.movie.clone(), Some(saved));
                    ui.ctx().request_repaint();
                    return;
                }
                Err(err) => self.error = format!("{err:#}"),
            }
        }
        if !self.error.is_empty() {
            ui.colored_label(Color32::LIGHT_RED, &self.error);
        }
        let Some(s) = &self.data else {
            return;
        };

        ui.collapsing("Channel timing (before sorting)", |ui| {
            if let Some(channels) = s.timing["channels"].as_array() {
                for row in channels {
                    ui.monospace(format!(
                        "{}  n={}  gaps={}  duplicate={}  reverse={}  max={} ms",
                        row["channel"],
                        row["samples"],
                        row["gap_count"],
                        row["duplicates"],
                        row["backwards"],
                        row["positive_dt_ms"]["max"]
                    ))
                    .on_hover_text(row.to_string());
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(&s.camera).on_hover_text(s.summary());
            ui.selectable_value(&mut self.degrees, true, "Degrees (roll/pitch/yaw)");
            ui.selectable_value(&mut self.degrees, false, "Quaternion WXYZ");
            for (n, c) in ["X", "Y", "Z", "W"].iter().zip(colors()) {
                ui.colored_label(c, *n);
            }
            ui.label("±2 s · nearest sample");
        });
        let missing = s
            .data
            .iter()
            .filter(|d| d.points.is_empty())
            .map(|d| d.name.as_str())
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            ui.weak(format!("No decoded samples: {}", missing.join(", ")));
        }
        let n = if ui.available_width() > 850. { 3 } else { 2 };
        let series = s
            .data
            .iter()
            .filter(|d| !d.points.is_empty())
            .collect::<Vec<_>>();
        for row in series.chunks(n) {
            ui.columns(n, |cols| {
                for (ui, d) in cols.iter_mut().zip(row) {
                    plot(ui, d, ms, self.degrees);
                }
            });
        }
    }
}
fn plot(ui: &mut egui::Ui, d: &rimescope_io::sensors::Series, ms: f64, degrees: bool) {
    let p = &d.points;
    let gps = d.channels == 2;
    let start = p.partition_point(|r| r[0] < ms - 2000.);
    let end = p.partition_point(|r| r[0] <= ms + 2000.);
    let window = &p[start..end];
    let euler = degrees && d.channels == 4;
    let nc = if euler { 3 } else { d.channels };
    let convert = |r: &[f64; 5]| {
        if !euler {
            return *r;
        }
        let q = [r[1], r[2], r[3], r[4]];
        let norm = q.iter().map(|v| v * v).sum::<f64>().sqrt();
        let [x, y, z] = rimescope_core::signals::angles(q.map(|v| v / norm));
        [r[0], x, y, z, 0.]
    };
    let near = window
        .iter()
        .min_by(|a, b| (a[0] - ms).abs().total_cmp(&(b[0] - ms).abs()))
        .map(convert);
    ui.horizontal_wrapped(|ui| {
        ui.strong(&d.name)
            .on_hover_text(format!("{} samples", p.len()));
        if let Some(a) = near {
            ui.small(format!(
                "{:.*?}  Δ{:+.1} ms",
                if gps { 6 } else { 3 },
                &a[1..=nc],
                a[0] - ms
            ));
        } else {
            ui.weak("No local samples");
        }
    });
    let (b, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 85.), egui::Sense::hover());
    let paint = ui.painter_at(b);
    paint.rect_filled(b, 3., Color32::from_rgb(21, 25, 31));
    if gps {
        let k = p[0][1].to_radians().cos();
        let xy = |r: &[f64; 5]| egui::vec2(((r[2] - p[0][2]) * k) as f32, (p[0][1] - r[1]) as f32);
        let mut bounds = egui::Rect::NOTHING;
        for r in p {
            bounds.extend_with(xy(r).to_pos2())
        }
        let scale = ((b.width() - 10.) / bounds.width().max(1e-7))
            .min((b.height() - 10.) / bounds.height().max(1e-7));
        let pos = |r: &[f64; 5]| b.center() + (xy(r) - bounds.center().to_vec2()) * scale;
        for w in p.windows(2) {
            if w[1][0] - w[0][0] < 2500. {
                paint.line_segment(
                    [pos(&w[0]), pos(&w[1])],
                    Stroke::new(1.5, Color32::LIGHT_BLUE),
                );
            }
        }
        if let Some(r) = near {
            paint.circle_filled(pos(&r), 4., Color32::YELLOW);
        }
        return;
    }
    let rows = window.iter().map(convert).collect::<Vec<_>>();
    let range = rows
        .iter()
        .flat_map(|r| &r[1..=nc])
        .fold(1e-6f64, |a, b| a.max(b.abs()));
    let zero = if nc == 1 {
        b.bottom() - 3.
    } else {
        b.center().y
    };
    let scale = (zero - b.top() - 3.) / range as f32;
    paint.hline(b.x_range(), zero, Stroke::new(1., Color32::DARK_GRAY));
    for i in 1..=nc {
        let c = colors()[if nc == 4 { (i + 2) % 4 } else { i - 1 }];
        let pos = |r: &[f64; 5]| {
            Pos2::new(
                b.center().x + ((r[0] - ms) / 4000.) as f32 * b.width(),
                zero - r[i] as f32 * scale,
            )
        };
        let mut line = vec![];
        for (j, r) in rows.iter().enumerate() {
            if j > 0
                && (r[0] - rows[j - 1][0] > 150. || euler && (r[i] - rows[j - 1][i]).abs() > 180.)
            {
                paint.add(egui::Shape::line(
                    std::mem::take(&mut line),
                    Stroke::new(1.2, c),
                ));
            }
            line.push(pos(r))
        }
        paint.add(egui::Shape::line(line, Stroke::new(1.2, c)));
        if let Some(r) = near {
            paint.circle_filled(pos(&r), 2., c);
        }
    }
    paint.vline(b.center().x, b.y_range(), Stroke::new(1., Color32::WHITE));
}
fn colors() -> [Color32; 4] {
    [
        Color32::LIGHT_RED,
        Color32::LIGHT_GREEN,
        Color32::LIGHT_BLUE,
        Color32::GOLD,
    ]
}
