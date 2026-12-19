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
struct PlaybackAudit {
    success: Arc<std::sync::atomic::AtomicBool>,
    start: Instant,
    first: Option<Instant>,
    count: usize,
    previous: i64,
    stage: u8,
}
struct Player {
    resume_us: Option<i64>,
    playback: Option<PlaybackAudit>,
    crop: Option<[usize; 2]>,
    serial: Arc<std::sync::Mutex<()>>,
    latest: Arc<std::sync::atomic::AtomicUsize>,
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
    bookmark_job: Option<Receiver<Result<Option<i64>>>>,
    bookmark_note: String,
    status: String,
}
impl Player {
    fn jump(&mut self) {
        self.seek_pair(None)
    }
    fn seek_pair(&mut self, recover_after: Option<i64>) {
        self.resume_us = None;
        let serial = self.serial.clone();
        let latest = self.latest.clone();
        let id = latest.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let crop = self.crop;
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
                let _guard = serial
                    .lock()
                    .map_err(|_| anyhow::anyhow!("decoder worker failed"))?;
                if latest.load(std::sync::atomic::Ordering::Relaxed) != id {
                    return Ok(());
                }
                let mut pair = if let Some(us) = recover_after {
                    let (pair, batch) = Pair::recover(&movie, us, crop)?;
                    if tx.send(Ok(batch)).is_err() {
                        return Ok(());
                    }
                    pair
                } else {
                    Pair::region(&movie, t, crop)?
                };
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
    fn bookmark_io(&mut self, path: std::path::PathBuf, save: bool) {
        let (tx, rx) = mpsc::channel();
        let movie = self.movie.clone();
        let us = self.us;
        self.playing = false;
        self.bookmark_note = "Checking video identity…".into();
        self.bookmark_job = Some(rx);
        thread::spawn(move || {
            let result = if save {
                movie.bookmark(&path, us).map(|_| None)
            } else {
                movie.restore(&path).map(Some)
            };
            let _ = tx.send(result);
        });
    }
    fn tick(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.bookmark_job {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(75))
                }
                result => {
                    self.bookmark_job = None;
                    self.bookmark_note = match result {
                        Ok(Ok(Some(t))) => {
                            self.playing = false;
                            self.seek = (t - 10).max(0) as f64 / 1e6;
                            self.jump();
                            format!("Bookmark target {:.6} s", t as f64 / 1e6)
                        }
                        Ok(Ok(None)) => "Bookmark saved".into(),
                        Ok(Err(e)) => format!("Bookmark: {e:#}"),
                        Err(_) => "Bookmark worker stopped".into(),
                    };
                }
            }
        }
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
                    let after = self.us.max((self.seek * 1e6).round() as i64);
                    self.resume_us = self
                        .movie
                        .keyframes
                        .iter()
                        .copied()
                        .find(|&k| k > after + 20 && k <= self.movie.last_us);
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
        if let Some(a) = &mut self.playback {
            let first = *a.first.get_or_insert_with(Instant::now);
            if a.stage == 0 {
                if t <= a.previous {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    return;
                }
                a.previous = t;
                a.count += 1;
                if a.count == 90 {
                    println!(
                        "90 displayed textures, last_us={t}, fps={:.3}, first_upload_ms={}",
                        89. / first.elapsed().as_secs_f64(),
                        first.duration_since(a.start).as_millis()
                    );
                    self.playing = false;
                    a.stage = 1;
                }
            } else if a.stage == 2 && t == a.previous {
                a.stage = 3;
            } else if a.stage == 4 && self.movie.pts_us.get(90) == Some(&t) {
                println!("Crop PTS preserved, next picture at {t} us");
                let success = a.success.clone();
                let handle = ctx.clone();
                ctx.request_screenshot(move |image| {
                    success.store(
                        !image.pixels().is_empty(),
                        std::sync::atomic::Ordering::Release,
                    );
                    handle.send_viewport_cmd(egui::ViewportCommand::Close);
                });
                a.stage = 5;
            } else if matches!(a.stage, 2 | 4) {
                eprintln!("audit unexpected PTS {t} at stage {}", a.stage);
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
        }
        self.us = t;
        self.step = false;
        self.status = format!(
            "Display PTS (us)  {:?}",
            batch.iter().map(|p| p.us).collect::<Vec<_>>()
        );
        if batch.iter().all(Picture::near_white) {
            self.status.push_str(" | Near-white decoded image");
        }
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
        if let Some(a) = &mut self.playback {
            ui.disable();
            ui.ctx().request_repaint_after(Duration::from_millis(20));
            if a.start.elapsed() > Duration::from_secs(90) {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            if a.stage == 1 {
                a.stage = 2;
                self.crop = Some([0, 0]);
                self.seek = (self.us - 10).max(0) as f64 / 1e6;
                self.jump()
            } else if a.stage == 3 {
                a.stage = 4;
                self.step = true;
                self.origin = None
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
                if let Some(us) = self.resume_us
                    && ui
                        .button(format!("Find valid pair from {:.3} s", us as f64 / 1e6))
                        .clicked()
                {
                    self.seek = us as f64 / 1e6;
                    self.seek_pair(Some(us - 1))
                }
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
            let bounds: [usize; 2] = std::array::from_fn(|i| {
                self.movie
                    .dimensions
                    .iter()
                    .map(|d| d[i])
                    .min()
                    .unwrap_or(0)
            });
            if self.audit.is_none() && !self.playing && bounds.iter().all(|v| *v >= 512) {
                ui.horizontal(|ui| {
                    let mut native = self.crop.is_some();
                    let mut changed = ui.checkbox(&mut native, "Source crop · 512 px").changed();
                    let mut xy = self.crop.unwrap_or(bounds.map(|v| (v - 512) / 2));
                    if native {
                        for i in 0..2 {
                            changed |= ui
                                .add(
                                    egui::DragValue::new(&mut xy[i])
                                        .range(0..=bounds[i] - 512)
                                        .prefix(["X ", "Y "][i]),
                                )
                                .changed();
                        }
                    }
                    if changed {
                        self.crop = native.then_some(xy);
                        self.seek = (self.us - 10).max(0) as f64 / 1e6;
                        self.jump();
                    }
                });
            }
            ui.horizontal(|ui| {
                ui.add_enabled_ui(self.bookmark_job.is_none(), |ui| {
                    ui.horizontal(|ui| {
                        if self.movie.video.len() == 2 && ui.button("Swap eyes").clicked() {
                            let m = Arc::make_mut(&mut self.movie);
                            m.video.reverse();
                            m.dimensions.reverse();
                            self.textures.clear();
                            self.seek = self.us as f64 / 1e6;
                            self.jump();
                        }
                        if ui.button("Save bookmark").clicked()
                            && let Some(out) = rfd::FileDialog::new()
                                .set_file_name("frame.json")
                                .save_file()
                        {
                            self.bookmark_io(out, true);
                        }
                        if ui.button("Load bookmark").clicked()
                            && let Some(file) = rfd::FileDialog::new().pick_file()
                        {
                            self.bookmark_io(file, false);
                        }
                    })
                });
                ui.label(&self.bookmark_note);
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
    let begin = Instant::now();
    let playback = config == ["--audit-playback"];
    let auditing = (1..=2).contains(&config.len()) && config[0] == "--audit-seeks";
    let selection = if let [flag, list] = config.as_slice()
        && flag == "--tracks"
    {
        list.split(',')
            .map(str::parse)
            .collect::<Result<Vec<usize>, _>>()?
    } else {
        vec![]
    };
    let movie = Arc::new(rimescope_io::movie::open_tracks(
        path,
        auditing || playback,
        &selection,
    )?);
    let config = if !selection.is_empty() {
        vec![]
    } else {
        config
    };
    let success = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let audit = auditing
        .then(|| seek::Audit::new(&movie, success.clone(), config.get(1).map(Path::new)))
        .transpose()?;
    let track = movie.packets.last().map_or(0, |p| p.track);
    let map = match config.as_slice() {
        [_] | [_, _] if auditing || playback => Mapping::default(),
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
        resume_us: None,
        playback: playback.then(|| PlaybackAudit {
            success: success.clone(),
            start: begin,
            first: None,
            count: 0,
            previous: i64::MIN,
            stage: 0,
        }),
        crop: None,
        serial: Default::default(),
        latest: Default::default(),
        audit,
        graphs: crate::graphs::Graphs::open(movie.clone()),
        raw: !playback && !movie.packets.is_empty() && !config.is_empty(),
        streams: movie.packets.iter().map(|p| p.track).collect(),
        movie,
        file: File::open(path)?,
        rx: mpsc::channel().1,
        pending: None,
        textures: vec![],
        playing: playback,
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
        bookmark_job: None,
        bookmark_note: String::new(),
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
        !(auditing || playback) || success.load(std::sync::atomic::Ordering::Acquire),
        "incomplete playback or seek audit"
    );
    Ok(())
}
