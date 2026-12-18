use anyhow::{Context, Result};
use eframe::egui::{self, Color32};
use rimescope_io::{
    movie::{Movie, Pair, Picture},
    tags::{self, Field, Mapping},
};
use std::{
    fs::File,
    path::Path,
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, Instant},
};
#[path = "seek.rs"]
mod seek;
type Batch = Vec<Picture>;
struct Player {
    audit: Option<seek::Audit>,
    graphs: crate::graphs::Graphs,
    raw: bool,
    streams: std::collections::BTreeSet<usize>,
    movie: Arc<Movie>,
    file: File,
    rx: Receiver<Result<Batch>>,
    pending: Option<Batch>,
    textures: Vec<egui::TextureHandle>,
    playing: bool,
    step: bool,
    origin: Option<(Instant, i64)>,
    us: i64,
    seek: f64,
    track: usize,
    packet: Option<usize>,
    fields: Vec<Field>,
    map: Mapping,
    summary: String,
    job: Option<Receiver<String>>,
    status: String,
}
impl Player {
    fn jump(&mut self) {
        let movie = self.movie.clone();
        let t = self.seek.min(self.movie.last_us.max(0) as f64 / 1e6);
        let (tx, rx) = mpsc::sync_channel(3);
        self.rx = rx;
        self.pending = None;
        self.origin = None;
        self.step = true;
        self.status = format!("Seeking {t:.3} s");
        thread::spawn(move || {
            let run = || -> Result<()> {
                let mut pair = Pair::start(&movie, t)?;
                while let Some(batch) = pair.read()? {
                    if tx.send(Ok(batch)).is_err() {
                        break;
                    }
                }
                Ok(())
            };
            if let Err(e) = run() {
                let _ = tx.send(Err(e));
            }
        });
    }
    fn tick(&mut self, ctx: &egui::Context) {
        if let Some(job) = &self.job {
            match job.try_recv() {
                Ok(s) => {
                    self.summary = s;
                    self.job = None
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.summary = "Worker stopped".into();
                    self.job = None
                }
                _ => ctx.request_repaint_after(Duration::from_millis(80)),
            }
        }
        if !self.playing && !self.step {
            return;
        }
        if self.pending.is_none() {
            match self.rx.try_recv() {
                Ok(Ok(p)) => self.pending = Some(p),
                Ok(Err(e)) => {
                    self.status = format!("{e:#}");
                    self.playing = false;
                    self.step = false;
                    return;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.status = "End of video".into();
                    self.playing = false;
                    self.step = false;
                    return;
                }
                _ => {
                    ctx.request_repaint_after(Duration::from_millis(8));
                    return;
                }
            }
        }
        let Some(batch) = self.pending.as_ref() else {
            return;
        };
        let t = batch[0].us;
        let (start, base) = *self.origin.get_or_insert((Instant::now(), t));
        let delay = Duration::from_micros(t.saturating_sub(base).max(0) as u64)
            .saturating_sub(start.elapsed());
        if !self.step && !delay.is_zero() {
            ctx.request_repaint_after(delay);
            return;
        }
        self.us = t;
        self.step = false;
        self.status = format!(
            "Display PTS (us)  {:?}",
            batch.iter().map(|p| p.us).collect::<Vec<_>>()
        );
        for (i, p) in batch.iter().enumerate() {
            let image = egui::ColorImage::from_rgb([512, 512], &p.rgb);
            if let Some(tex) = self.textures.get_mut(i) {
                tex.set(image, Default::default())
            } else {
                self.textures
                    .push(ctx.load_texture(format!("eye{i}"), image, Default::default()))
            }
        }
        if let Some(audit) = &mut self.audit {
            audit.rendered(ctx, batch);
        }
        self.pending = None;
        ctx.request_repaint();
    }
    fn inspect(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.raw, false, "Sensor plots");
            if !self.streams.is_empty() {
                ui.selectable_value(&mut self.raw, true, "Raw metadata");
            }
            if self.raw {
                for &i in &self.streams {
                    ui.selectable_value(&mut self.track, i, format!("Stream {i}"));
                }
            }
        });
        if !self.raw {
            self.graphs.draw(ui, self.us as f64 / 1000.);
            return;
        }
        let packets = &self.movie.packets;
        // Packet PTS is often rounded to milliseconds. Keep the tolerance visible in the UI.
        let end = packets.partition_point(|p| p.us <= self.us.saturating_add(500));
        let id = (0..end).rev().find(|&i| packets[i].track == self.track);
        if self.packet != id {
            self.packet = id;
            self.fields.clear();
            if let Some(i) = id {
                match tags::read(&mut self.file, &packets[i]) {
                    Ok(f) => self.fields = f,
                    Err(e) => self.summary = e.to_string(),
                }
            }
        }
        if let Some(i) = id {
            let p = &packets[i];
            ui.monospace(format!(
                "Packet {} us   byte {}   {} B    packet - video = {} us",
                p.us,
                p.pos,
                p.size,
                p.us.saturating_sub(self.us)
            ));
        }
        ui.horizontal_wrapped(|ui| {
            for (label, v) in [
                ("Data", &mut self.map.data),
                ("Link", &mut self.map.link),
                ("Base", &mut self.map.base),
                ("Offsets", &mut self.map.offsets),
            ] {
                ui.label(label);
                ui.add(egui::TextEdit::singleline(v).desired_width(58.));
            }
            if ui.button("Analyze track").clicked() && self.job.is_none() {
                let movie = self.movie.clone();
                let track = self.track;
                let map = self.map.clone();
                self.task(move || {
                    let prefix = format!(
                        "Stream {track}  {} / {} / {} / {}",
                        map.data, map.link, map.base, map.offsets
                    );
                    Ok(format!(
                        "{prefix}\n{}",
                        tags::summary(&movie, track, &map).unwrap_or_else(|e| e.to_string())
                    ))
                });
            }
        });
        ui.monospace(&self.summary);
        ui.columns(2, |cols| {
            egui::ScrollArea::both()
                .id_salt("fields")
                .max_height(300.)
                .show(&mut cols[0], |ui| {
                    ui.monospace("Tag     type   bytes x count   first raw sample");
                    for f in &self.fields {
                        if ui
                            .selectable_label(
                                f.tag == self.map.data,
                                egui::RichText::new(format!(
                                    "{}    {}    {:3} x {:3}   {}",
                                    f.tag,
                                    f.typ as char,
                                    f.width,
                                    f.count,
                                    f.text()
                                ))
                                .monospace(),
                            )
                            .on_hover_text(format!("{} @{}", f.path, f.pos))
                            .clicked()
                        {
                            self.map.data = f.tag.clone();
                        }
                    }
                });
            egui::ScrollArea::both()
                .id_salt("samples")
                .max_height(300.)
                .show(&mut cols[1], |ui| {
                    if self.map.data.is_empty() {
                        ui.label(
                            "Pick a data tag. Leave Link empty for a clock in the same group.",
                        );
                        return;
                    }
                    match self.map.map(&self.fields) {
                        Ok((data, times)) => {
                            ui.monospace("time (ticks)    delta   decoded values");
                            let mut last = None;
                            for (i, t) in times.into_iter().enumerate() {
                                let dt = last.map_or(0, |p| t.saturating_sub(p));
                                last = Some(t);
                                ui.monospace(format!(
                                    "{t:12}  {dt:6}   {}",
                                    data.sample(i).unwrap_or_default()
                                ));
                            }
                        }
                        Err(e) => {
                            ui.label(format!("Raw only: {e}"));
                            for f in self.fields.iter().filter(|f| f.tag == self.map.data) {
                                for i in 0..f.count.min(512) {
                                    if let Some(s) = f.sample(i) {
                                        ui.monospace(s);
                                    }
                                }
                            }
                        }
                    }
                });
        });
    }
    fn task(&mut self, f: impl FnOnce() -> Result<String> + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        self.job = Some(rx);
        self.summary = "Analyzing...".into();
        thread::spawn(move || {
            let _ = tx.send(f().unwrap_or_else(|e| format!("{e:#}")));
        });
    }
}
impl eframe::App for Player {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        if let Some(audit) = &mut self.audit {
            ui.disable();
            if audit.advance(ui.ctx(), &self.status) {
                self.seek = audit.seek();
                self.jump();
            }
        }
        self.tick(ui.ctx());
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui
                    .button(if self.playing { "Pause" } else { "Play" })
                    .clicked()
                    || ui.input(|i| i.key_pressed(egui::Key::Space))
                        && !ui.ctx().egui_wants_keyboard_input()
                {
                    self.playing = !self.playing;
                    self.origin = None;
                }
                if ui.button("Next frame").clicked() {
                    self.step = true;
                    self.playing = false;
                    self.origin = None
                }
                if ui.button("Restart").clicked() {
                    self.seek = 0.;
                    self.jump();
                }
                ui.monospace(format!(
                    "{:.6} / {:.3} s",
                    self.us as f64 / 1e6,
                    self.movie.duration
                ));
                ui.colored_label(Color32::LIGHT_BLUE, &self.status);
                if self.movie.short_tail {
                    ui.colored_label(
                        Color32::YELLOW,
                        "Short or corrupt tail · common video range only",
                    );
                }
            });
            ui.horizontal(|ui| {
                let mut t = if ui.input(|i| i.pointer.primary_down()) {
                    self.seek
                } else {
                    self.us as f64 / 1e6
                };
                let w = (ui.available_width() - 260.).max(100.);
                ui.spacing_mut().slider_width = w;
                let r = ui.add_sized(
                    [w, 24.],
                    egui::Slider::new(&mut t, 0.0..=self.movie.duration)
                        .show_value(false)
                        .smart_aim(false),
                );
                if r.dragged() || r.changed() {
                    self.seek = t;
                    self.playing = false;
                }
                let go = r.drag_stopped() || r.clicked();
                ui.add(
                    egui::DragValue::new(&mut self.seek)
                        .range(0.0..=self.movie.duration)
                        .speed(0.01)
                        .fixed_decimals(3)
                        .suffix(" s"),
                );
                if ui.button("Seek").clicked() || go {
                    self.jump()
                }
            });
            let n = self.movie.video.len();
            let size = (ui.available_width() / n as f32 - 12.)
                .clamp(120., (ui.ctx().content_rect().height() * 0.41).max(140.));
            ui.columns(n, |cols| {
                for (i, col) in cols.iter_mut().enumerate() {
                    col.vertical_centered(|ui| {
                        ui.label(format!("Video {}   track {}", i, self.movie.video[i].1));
                        if let Some(t) = self.textures.get(i) {
                            ui.image((t.id(), egui::vec2(size, size)));
                        } else {
                            ui.allocate_space(egui::vec2(size, size));
                        }
                    });
                }
            });
            ui.separator();
            self.inspect(ui);
        });
    }
}
pub fn run(path: &Path, config: Vec<String>) -> Result<()> {
    let auditing = (1..=2).contains(&config.len()) && config[0] == "--audit-seeks";
    let movie = Arc::new(rimescope_io::movie::open_indexed(path, auditing)?);
    let success = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let audit = auditing
        .then(|| seek::Audit::new(&movie, success.clone(), config.get(1).map(Path::new)))
        .transpose()?;
    let track = movie.packets.last().map_or(0, |p| p.track);
    let map = match config.as_slice() {
        [_] | [_, _] if auditing => Mapping::default(),
        [] => Mapping::default(),
        [data, link, base, offsets] => Mapping {
            data: data.clone(),
            link: if link == "-" {
                String::new()
            } else {
                link.clone()
            },
            base: if base == "-" {
                String::new()
            } else {
                base.clone()
            },
            offsets: offsets.clone(),
        },
        _ => anyhow::bail!("video FILE [DATA LINK BASE OFFSETS]"),
    };
    let mut p = Player {
        audit,
        graphs: crate::graphs::Graphs::open(movie.clone()),
        raw: !movie.packets.is_empty() && !config.is_empty(),
        streams: movie.packets.iter().map(|p| p.track).collect(),
        movie,
        file: File::open(path)?,
        rx: mpsc::channel().1,
        pending: None,
        textures: vec![],
        playing: false,
        step: true,
        origin: None,
        us: 0,
        seek: 0.,
        track,
        packet: None,
        fields: vec![],
        map,
        summary: String::new(),
        job: None,
        status: String::new(),
    };
    if let Some(a) = &p.audit {
        p.seek = a.seek();
    }
    p.jump();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(rimescope_rerun::window::icon()?)
            .with_inner_size([1280., 900.]),
        ..Default::default()
    };
    eframe::run_native(
        "RimeScope",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.set_theme(egui::Theme::Dark);
            Ok(Box::new(p))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
    .context("native viewer")?;
    anyhow::ensure!(
        !auditing || success.load(std::sync::atomic::Ordering::Acquire),
        "incomplete seek audit"
    );
    Ok(())
}
