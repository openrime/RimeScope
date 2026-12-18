use eframe::egui::{self, Color32, Pos2, Stroke};
use rimescope_io::sensors::Sensors;
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver},
};
pub struct Graphs {
    pending: Option<Receiver<anyhow::Result<Sensors>>>,
    data: Option<Sensors>,
    error: String,
}
impl Graphs {
    pub fn open(path: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(rimescope_io::sensors::load(&path));
        });
        Self {
            pending: Some(rx),
            data: None,
            error: String::new(),
        }
    }
    pub fn draw(&mut self, ui: &mut egui::Ui, ms: f64) {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(Ok(d)) => self.data = Some(d),
                Ok(Err(e)) => self.error = format!("{e:#}"),
                Err(mpsc::TryRecvError::Empty) => {
                    ui.spinner();
                    ui.label("Reading sensors...");
                    return;
                }
                Err(_) => self.error = "Sensor reader stopped".into(),
            }
            self.pending = None;
        }
        let Some(s) = &self.data else {
            ui.label(&self.error);
            return;
        };
        ui.label(s.summary());
        ui.horizontal(|ui| {
            for (n, c) in ["X", "Y", "Z"].iter().zip(colors()) {
                ui.colored_label(c, *n);
            }
            ui.label("Video cursor  |  4 seconds  |  nearest sample and offset");
        });
        for d in &s.data {
            ui.push_id(&d.name, |ui| {
                let p = &d.points;
                let start = p.partition_point(|r| r[0] < ms - 2000.);
                let end = p.partition_point(|r| r[0] <= ms + 2000.);
                let rows = &p[start..end];
                let Some(close) = rows
                    .iter()
                    .min_by(|a, b| (a[0] - ms).abs().total_cmp(&(b[0] - ms).abs()))
                else {
                    ui.label(format!("{}  No samples", d.name));
                    return;
                };
                ui.monospace(format!(
                    "{}  {:.4?}   dt {:+.3} ms",
                    d.name,
                    &close[1..=d.channels],
                    close[0] - ms
                ));
                let (box_, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 77.),
                    egui::Sense::hover(),
                );
                let paint = ui.painter_at(box_);
                paint.rect_filled(box_, 3., Color32::from_rgb(21, 25, 31));
                let range = rows
                    .iter()
                    .flat_map(|r| &r[1..=d.channels])
                    .fold(1e-6f64, |a, b| a.max(b.abs()));
                let zero = if d.channels == 1 {
                    box_.bottom() - 3.
                } else {
                    box_.center().y
                };
                let scale = (zero - box_.top() - 3.) / range as f32;
                paint.hline(box_.x_range(), zero, Stroke::new(1., Color32::DARK_GRAY));
                for (i, color) in colors().into_iter().take(d.channels).enumerate() {
                    let pts = rows
                        .iter()
                        .map(|row| {
                            Pos2::new(
                                box_.center().x + ((row[0] - ms) / 4000.) as f32 * box_.width(),
                                zero - row[i + 1] as f32 * scale,
                            )
                        })
                        .collect();
                    paint.add(egui::Shape::line(pts, Stroke::new(1.25, color)));
                }
                paint.vline(
                    box_.center().x,
                    box_.y_range(),
                    Stroke::new(1., Color32::WHITE),
                );
            });
        }
    }
}
fn colors() -> [Color32; 3] {
    [
        Color32::LIGHT_RED,
        Color32::LIGHT_GREEN,
        Color32::LIGHT_BLUE,
    ]
}
