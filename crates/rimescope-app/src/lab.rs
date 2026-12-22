use anyhow::{Context, Result};
use eframe::egui;
use rimescope_io::runner::{Job, Provider, REGISTRY};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
type Task = thread::JoinHandle<Result<PathBuf>>;
#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Full,
    Pair,
    Capture,
    Train,
    Predict,
    Audit,
}
struct Lab {
    checking: Option<thread::JoinHandle<Result<rimescope_io::runner::stages::Review>>>,
    review: Option<rimescope_io::runner::stages::Review>,
    tracks: String,
    phase: Phase,
    preset: String,
    alternative: String,
    pairing: bool,
    frozen: String,
    model: String,
    audit_pair: [String; 2],
    trained: String,
    labels: String,
    first: u32,
    keys: u32,
    budget: u32,
    shelf: crate::shelf::Shelf,
    provider: Provider,
    gpu: bool,
    params: String,
    camera: String,
    timeout: u64,
    paths: [String; 4],
    steps: u32,
    res: u32,
    quality: String,
    stop: Arc<AtomicBool>,
    worker: Option<Task>,
    rx: Option<mpsc::Receiver<String>>,
    lines: std::collections::VecDeque<String>,
    artifact: Option<PathBuf>,
    report: String,
    tolerance_ms: f64,
    reference: String,
    candidate: String,
}
impl Drop for Lab {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
        if self.pairing
            && let Some(h) = self.checking.take()
        {
            let _ = h.join();
        }
    }
}
fn select(ui: &mut egui::Ui, label: &str, s: &mut String, folder: bool) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(egui::TextEdit::singleline(s).desired_width(490.));
        if ui.button("Browse").clicked() {
            let picker = rfd::FileDialog::new();
            if let Some(path) = if folder {
                picker.pick_folder()
            } else {
                picker.pick_file()
            } {
                *s = path.to_string_lossy().into_owned();
            }
        }
    });
}
fn replay(p: &Path) -> Result<()> {
    let mut cmd = std::process::Command::new(std::env::current_exe()?);
    if p.file_name().is_some_and(|n| n == "bundle")
        && let Some(root) = p.parent()
        && root.join("run.json").is_file()
        && p.join("manifest.json").is_file()
    {
        // The viewer verifies the video against the selected local run directory.
        cmd.arg("--media-root").arg(root);
    }
    cmd.arg(p).spawn()?;
    Ok(())
}
impl Lab {
    fn clear_outputs(&mut self) {
        self.frozen.clear();
        self.model.clear();
        self.trained.clear();
        self.labels.clear();
        self.artifact = None;
        self.audit_pair = Default::default();
        self.report.clear();
    }
    fn restore_pair(&mut self, dir: &Path) -> Result<()> {
        let (window, presets) = rimescope_io::runner::stages::paired::settings(dir)?;
        self.clear_outputs();
        self.review = None;
        self.paths[1] = dir.display().to_string();
        self.first = window.first;
        self.keys = window.keys;
        self.budget = window.steps;
        [self.preset, self.alternative] = presets;
        Ok(())
    }
    fn start_pair(&mut self, resume: bool) {
        let task = rimescope_io::runner::stages::paired::Pair {
            provider: PathBuf::from(&self.paths[2]),
            recording: PathBuf::from(&self.paths[0]),
            root: PathBuf::from(&self.paths[1]),
            window: rimescope_io::runner::panorama::Window {
                first: self.first,
                keys: self.keys,
                steps: self.budget,
            },
            presets: [self.preset.clone(), self.alternative.clone()],
            timeout: self.timeout,
        };
        self.review = None;
        self.clear_outputs();
        self.lines.clear();
        self.pairing = true;
        self.stop = Arc::default();
        let stop = self.stop.clone();
        let (tx, rx) = mpsc::sync_channel(128);
        self.rx = Some(rx);
        self.checking = Some(thread::spawn(move || {
            task.execute(resume, &stop, |s| {
                let _ = tx.try_send(s);
            })
        }));
    }
    fn archive_ui(&mut self, ui: &mut egui::Ui) {
        if ui
            .add_enabled(
                self.checking.is_none() && self.worker.is_none(),
                egui::Button::new("Open A/B experiment…"),
            )
            .clicked()
            && let Some(root) = rfd::FileDialog::new().pick_folder()
        {
            self.review = None;
            self.clear_outputs();
            self.checking = Some(thread::spawn(move || {
                rimescope_io::runner::stages::reopen(&root)
            }));
        }
        if let Some(job) = &self.checking {
            if self.pairing {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Paired run · see stage progress below");
                    if ui.button("Cancel paired run").clicked() {
                        self.stop.store(true, Ordering::Release);
                    }
                });
            } else {
                ui.label("Verifying both models, movies and scores…");
            }
            ui.ctx().request_repaint_after(Duration::from_millis(100));
            if job.is_finished()
                && let Some(job) = self.checking.take()
            {
                self.pairing = false;
                match job
                    .join()
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("verification worker terminated")))
                {
                    Ok(value) => {
                        self.review = Some(value);
                        self.paths[1].clear();
                    }
                    Err(e) => self.lines.push_back(format!("Experiment: {e:#}")),
                }
            }
        }
        if let Some(value) = &self.review {
            ui.label(format!("Frozen input · {}", value.frozen.display()));
            for (name, [train, pred, audit]) in ["A", "B"].into_iter().zip(&value.arms) {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(format!(
                        "{name} · {}",
                        train.file_name().unwrap_or_default().to_string_lossy()
                    ));
                    for (text, dir) in [
                        ("Model replay", pred.join("bundle")),
                        ("Sensor residuals", audit.join("eye-held")),
                    ] {
                        if ui.button(text).clicked()
                            && let Err(e) = replay(&dir)
                        {
                            self.lines.push_back(format!("{e:#}"));
                        }
                    }
                });
            }
            if ui.button("Compare sensor pixels A / B").clicked()
                && let Err(e) = std::env::current_exe().and_then(|exe| {
                    std::process::Command::new(exe)
                        .arg(value.arms[0][2].join("eye-held"))
                        .arg("--peer")
                        .arg(value.arms[1][2].join("eye-held"))
                        .spawn()
                })
            {
                self.lines.push_back(e.to_string());
            }
            ui.collapsing("Verified A/B scores", |ui| {
                ui.monospace(&value.report);
            });
            if ui.button("Use these audits for report export").clicked() {
                self.provider = Provider::Panorama;
                self.audit_pair = std::array::from_fn(|k| value.arms[k][2].display().to_string());
                self.report.clone_from(&value.report);
            }
        }
    }
    fn start(&mut self) {
        let [images, output, colmap, brush] = self.paths.clone().map(PathBuf::from);
        let panorama = self.provider == Provider::Panorama;
        let phase = self.phase;
        let images = if panorama {
            match phase {
                Phase::Train | Phase::Audit => PathBuf::from(&self.frozen),
                Phase::Predict => PathBuf::from(&self.model),
                _ => images,
            }
        } else {
            images
        };
        let preset = self.preset.clone();
        let trained = PathBuf::from(&self.trained);
        let labels = PathBuf::from(&self.labels);
        let window = (phase != Phase::Predict).then_some(rimescope_io::runner::panorama::Window {
            first: self.first,
            keys: self.keys,
            steps: self.budget,
        });
        let depth = self.provider == Provider::Depth;
        let stella = self.provider == Provider::Stella;
        let files = [
            colmap.clone(),
            images.clone(),
            brush.clone(),
            output.clone(),
        ];
        let job = Job {
            camera: self.camera.clone(),
            gpu: self.gpu,
            params: self.params.clone(),
            timeout: self.timeout,
            images,
            output,
            colmap,
            brush: (self.provider == Provider::Brush).then_some(brush),
            steps: self.steps,
            resolution: self.res,
            quality: self.quality.clone(),
        };
        let (tx, rx) = mpsc::sync_channel(128);
        self.stop = Arc::new(AtomicBool::new(false));
        let stop = self.stop.clone();
        self.lines.clear();
        self.artifact = None;
        self.rx = Some(rx);
        self.worker = Some(thread::spawn(move || {
            if panorama {
                use rimescope_io::runner::stages::{self, Request};
                let stage = match phase {
                    Phase::Capture => Some(Request::Capture(window.context("missing window")?)),
                    Phase::Train => Some(Request::Train(preset)),
                    Phase::Audit => Some(Request::Audit { trained, labels }),
                    _ => None,
                };
                if let Some(request) = stage {
                    return stages::run(
                        [job.colmap, job.images, job.output],
                        request,
                        job.timeout,
                        &stop,
                        |s| {
                            let _ = tx.try_send(s);
                        },
                    );
                }
                return rimescope_io::runner::panorama::run(
                    [job.colmap, job.images, job.output],
                    window,
                    job.timeout,
                    &stop,
                    |s| {
                        let _ = tx.try_send(s);
                    },
                );
            }
            if depth {
                return rimescope_io::runner::depth::run(
                    &files[0],
                    &files[1],
                    &files[3],
                    job.timeout,
                    &stop,
                    |s| {
                        let _ = tx.try_send(s);
                    },
                );
            }
            if stella {
                return rimescope_io::runner::stella(files, job.timeout, &stop, |s| {
                    let _ = tx.try_send(s);
                });
            }
            job.run(&stop, |text| {
                let _ = tx.try_send(text);
            })
        }));
    }
    fn evaluate(&self) -> Result<String> {
        let b = rimescope_io::load(Path::new(&self.candidate))?;
        let mut report = format!(
            "{} poses · {} landmarks\nResiduals (in-sample) {}",
            b.poses.len(),
            b.landmarks.len(),
            rimescope_io::metrics::errors(&b)
        );
        if !b.held.is_empty() {
            let groups = rimescope_io::metrics::endpoint_summary(&b);
            for g in groups.as_array().into_iter().flatten() {
                report.push_str(&format!(
                    "\nHeld · eye {} · {} · scored {}/{} · P95 {}",
                    g["eye"],
                    g["first_sensor_row"].as_str().unwrap_or_default(),
                    g["angle_deg"]["count"],
                    g["eligible"],
                    g["angle_deg"]["p95"]
                        .as_f64()
                        .map_or("n/a".into(), |v| format!("{v:.2}°"))
                ));
            }
        }
        if !self.reference.is_empty() {
            let a = rimescope_io::load(Path::new(&self.reference))?;
            anyhow::ensure!(a.clock == b.clock, "clock mismatch");
            report.push_str(&format!(
                "\n{}",
                serde_json::to_string_pretty(&rimescope_io::evaluation::timed(
                    &a.poses,
                    &b.poses,
                    (self.tolerance_ms * 1e6).round() as u64
                )?)?
            ));
        }
        Ok(report)
    }
}
impl eframe::App for Lab {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        egui::ScrollArea::vertical().id_salt("lab").show(ui,|ui|{
        ui.spacing_mut().item_spacing=egui::vec2(9.,8.);
        ui.spacing_mut().button_padding=egui::vec2(9.,5.);
        ui.add_space(8.);
        ui.heading(concat!("RimeScope ", env!("CARGO_PKG_VERSION"), "   /   Local research"));
        self.archive_ui(ui);
        self.shelf.monitor(ui);
        ui.collapsing("Experiments · index and compare", |ui| self.shelf.ui(ui));
        ui.horizontal_wrapped(|ui| {
            if ui.button("Open video").clicked()
                && let Some(f) = rfd::FileDialog::new().pick_file()
            {
                let result = (|| -> Result<()> {
                    let mut cmd = std::process::Command::new(std::env::current_exe()?);
                    cmd.arg("video").arg(f);
                    if !self.tracks.trim().is_empty() {
                        let ids = self
                            .tracks
                            .trim()
                            .split(',')
                            .map(str::parse::<usize>)
                            .collect::<Result<Vec<_>, _>>()?;
                        anyhow::ensure!(
                            (1..=2).contains(&ids.len()) && (ids.len() == 1 || ids[0] != ids[1]),
                            "choose 1 or 2 distinct stream numbers"
                        );
                        cmd.arg("--tracks").arg(self.tracks.trim());
                    }
                    self.shelf.watch(&mut cmd)?;
                    Ok(())
                })();
                if let Err(e) = result {
                    self.report = e.to_string()
                }
            }
            ui.label("Streams");
            ui.add(
                egui::TextEdit::singleline(&mut self.tracks)
                    .desired_width(64.)
                    .hint_text("0,1"),
            );
            if ui.button("Trajectory / PLY / RRD").clicked()
                && let Some(p) = rfd::FileDialog::new().pick_file()
                && let Err(e) = replay(&p)
            {
                self.report = e.to_string()
            }
            if ui.button("Open bundle").clicked()
                && let Some(p) = rfd::FileDialog::new().pick_folder()
                && let Err(e) = replay(&p)
            {
                self.report = e.to_string()
            }
            if ui.button("Geometry").clicked()
                && let Some(p) = rfd::FileDialog::new().pick_folder()
                && let Err(e) = std::env::current_exe().and_then(|exe| {
                    self.shelf.watch(std::process::Command::new(exe).arg("geometry").arg(p))
                })
            {
                self.report = e.to_string()
            }
        });
        ui.label("Ordered images or one calibrated video · local executables only · no upload");
        ui.separator();
        ui.heading("Reconstruction");
        ui.add_enabled_ui(self.worker.is_none()&&self.checking.is_none(), |ui| {
            ui.horizontal(|ui| {
                for (id, label) in REGISTRY {
                    ui.selectable_value(&mut self.provider, id, label);
                }
            });
            ui.add(
                egui::DragValue::new(&mut self.timeout)
                    .range(1..=86400)
                    .prefix("Timeout per process (s) "),
            );
            if self.provider == Provider::Brush{
                ui.label("Brush trains a static 3D Gaussian scene from registered photos. Orbit the result to inspect appearance. For camera poses and sparse points, open sparse/0 from the same run.");
            }
            if self.provider == Provider::Panorama {
                ui.horizontal(|ui|{
                    for (phase,label) in [(Phase::Full,"Single run"),(Phase::Pair,"Paired A/B"),(Phase::Capture,"1 Capture"),(Phase::Train,"2 Train"),(Phase::Predict,"3 Predict"),(Phase::Audit,"4 Audit")]{ui.selectable_value(&mut self.phase,phase,label);}
                });
                if matches!(self.phase,Phase::Train|Phase::Audit){
                    let before=self.frozen.clone();
                    select(ui,"Frozen capture",&mut self.frozen,true);
                    if before!=self.frozen{self.audit_pair=Default::default();self.report.clear();self.labels.clear();self.trained.clear(); self.model.clear(); self.artifact=None;}
                    if self.phase==Phase::Train{
                        ui.horizontal(|ui|{ui.label("Provider preset");ui.text_edit_singleline(&mut self.preset);});
                    }else{
                        select(ui,"Training run",&mut self.trained,true);
                        select(ui,"Labels or recording",&mut self.labels,false);
                    }
                }else if self.phase==Phase::Predict {
                    select(ui,"Model folder",&mut self.model,true);
                } else {
                    let old=(self.paths[0].clone(),self.first,self.keys,self.budget);
                    select(ui,"Recording",&mut self.paths[0],false);
                    ui.horizontal(|ui|{
                        ui.add(egui::DragValue::new(&mut self.first).prefix("First frame "));
                        ui.add(egui::DragValue::new(&mut self.keys).range(2..=10000).prefix("Keys "));
                        ui.add(egui::DragValue::new(&mut self.budget).range(1..=1000000).prefix("Steps "));
                    });
                    if old!=(self.paths[0].clone(),self.first,self.keys,self.budget){self.clear_outputs();}
                    if self.phase==Phase::Pair{
                     ui.label("Freeze one capture, train both presets, predict both models, then score held-out views.");
                     ui.horizontal_wrapped(|ui|{
                         ui.label("Preset A");
                         ui.add(egui::TextEdit::singleline(&mut self.preset).desired_width(140.));
                         ui.label("Preset B");
                         ui.add(egui::TextEdit::singleline(&mut self.alternative).desired_width(140.));
                     });
                    }
                }
            } else if self.provider == Provider::Stella {
                select(ui, "Single video", &mut self.paths[0], false)
            } else if self.provider==Provider::Depth {select(ui,"Depth request JSON",&mut self.paths[0],false)
            } else {
                select(ui, "Image folder", &mut self.paths[0], true)
            }
            ui.horizontal(|ui| {
                let pair=self.provider==Provider::Panorama&&self.phase==Phase::Pair;
                ui.label(if pair {"Experiment folder"} else {"New run folder"});
                ui.add(egui::TextEdit::singleline(&mut self.paths[1]).desired_width(490.));
                if pair && ui.button("Existing…").clicked()
                    && let Some(p)=rfd::FileDialog::new().pick_folder()
                    && let Err(e)=self.restore_pair(&p){
                    self.lines.push_back(format!("Cannot resume: {e:#}"));
                }
                if ui.button("Choose parent").clicked()
                    && let Some(dir) = rfd::FileDialog::new().pick_folder()
                {
                    let name = format!(
                        "run-{}",
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs()
                    );
                    self.paths[1] = dir.join(name).to_string_lossy().into_owned();
                }
            });
            if self.provider==Provider::Panorama {
                select(ui,"Trusted provider executable",&mut self.paths[2],false);
                if self.phase==Phase::Pair{
                   let ready=self.paths[0..3].iter().all(|s|!s.trim().is_empty())&&!self.preset.is_empty()&&!self.alternative.is_empty()&&self.alternative!=self.preset;
                   let existing=Path::new(&self.paths[1]).join("workflow.json").is_file();
                   ui.label("Choose parent for a new experiment. Existing… restores window and presets. Reselect the original recording and provider to resume.");
                   ui.horizontal(|ui|{
                     if ui.add_enabled(ready&&!existing,egui::Button::new("Run and save A/B")).clicked(){self.start_pair(false);}
                     if ui.add_enabled(ready&&existing,egui::Button::new("Resume verified stages")).clicked(){self.start_pair(true);}
                   });
                   return;
                }
                ui.label("Each stage needs a new folder. Only Audit uses separate reference labels.");
                if ui.button("Run selected stage").clicked(){self.start()}
                return;
            }
            if self.provider==Provider::Depth{
                select(ui,"Depth executable",&mut self.paths[2],false);
                if ui.button("Infer and inspect depth").clicked(){self.start()}
                return;
            }
            if self.provider == Provider::Stella {
                select(ui, "run_video_slam", &mut self.paths[2], false);
                select(ui, "Calibrated YAML", &mut self.paths[3], false);
                if ui.button("Run and open map").clicked() {
                    self.start()
                }
                return;
            }
            ui.horizontal(|ui| {
                for id in ["PINHOLE", "SIMPLE_RADIAL", "OPENCV_FISHEYE"] {
                    ui.selectable_value(&mut self.camera, id.into(), id);
                }
                ui.checkbox(&mut self.gpu, "COLMAP GPU");
            });
            ui.horizontal(|ui| {
                ui.label("Intrinsics (optional CSV)");
                ui.text_edit_singleline(&mut self.params);
            });
            select(ui, "COLMAP executable", &mut self.paths[2], false);
            ui.horizontal(|ui| {
                ui.label("SfM quality");
                for name in ["low", "medium", "high"] {
                    ui.selectable_value(&mut self.quality, name.into(), name);
                }
            });
            if self.provider == Provider::Brush {
                select(ui, "Brush executable", &mut self.paths[3], false);
                ui.horizontal(|ui| {
                    ui.label("Training steps");
                    ui.add(egui::DragValue::new(&mut self.steps).range(1..=1000000));
                    ui.label("Max resolution");
                    ui.add(egui::DragValue::new(&mut self.res).range(128..=8192));
                });
            }
            if ui.button("Run and open result").clicked() {
                self.start();
            }
        });
        if let Some(rx) = &self.rx {
            for line in rx.try_iter() {
                for l in line.lines() {
                    self.lines.push_back(l.to_owned());
                    if self.lines.len() > 120 {
                        self.lines.pop_front();
                    }
                }
            }
        }
        if let Some(h) = &self.worker {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
            if ui.button("Cancel task").clicked() {
                self.stop.store(true, Ordering::Release);
            }
            if h.is_finished()
                && let Some(handle) = self.worker.take()
            {
                match handle
                    .join()
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("worker terminated")))
                {
                    Ok(p) => {
                        self.lines.push_back(format!("Ready {}", p.display()));
                        if p.ends_with("stage.json") {
                            if let Some(dir)=p.parent(){
                                if dir.join("packet").is_dir(){
                                    self.frozen=dir.display().to_string();self.audit_pair=Default::default();self.report.clear();
                                    self.trained.clear();
                                    self.model.clear();
                                    self.labels=self.paths[0].clone();
                                    self.phase=Phase::Train;
                                }else{
                                    self.trained=dir.display().to_string();
                                    self.model=dir.join("training").display().to_string();self.phase=Phase::Predict;
                                }
                                self.paths[1].clear();
                            }
                        }else {
                            if self.provider==Provider::Panorama {
                                self.paths[1].clear();
                                if self.phase==Phase::Predict && !self.frozen.is_empty()&&Path::new(&self.trained).join("training")==Path::new(&self.model) {self.phase=Phase::Audit;}
                            }
                            if p.ends_with("eye-held")&&let Some(dir)=p.parent()&&dir.join("stage.json").is_file(){
                                let idx=usize::from(!self.audit_pair[0].is_empty());
                                self.audit_pair[idx]=dir.display().to_string();self.report.clear();
                            }
                            if let Err(e)=replay(&p){self.lines.push_back(e.to_string());}
                        }
                        self.artifact = Some(p);
                    }
                    Err(e) => self.lines.push_back(format!("{e:#}")),
                }
            }
        }
        if self.provider==Provider::Panorama && self.worker.is_none() && self.checking.is_none(){
            let prior=self.audit_pair.clone();
            ui.collapsing("Audit folders", |ui|{select(ui,"Audit A",&mut self.audit_pair[0],true);select(ui,"Audit B",&mut self.audit_pair[1],true);});
            if prior!=self.audit_pair{self.report.clear();}
            ui.horizontal_wrapped(|ui| {
                if ui.button("Compare saved audits").clicked(){self.report= rimescope_io::runner::stages::compare(Path::new(&self.audit_pair[0]),Path::new(&self.audit_pair[1])).unwrap_or_else(|e|format!("{e:#}"));}
                if ui.button("Export comparison…").clicked() && let Some(dir)=rfd::FileDialog::new().pick_folder(){
                    let dst=dir.join("comparison");
                    self.report=rimescope_io::runner::stages::compare_to(Path::new(&self.audit_pair[0]),Path::new(&self.audit_pair[1]),Some(&dst)).map(|t|format!("Saved {}\n{t}",dst.display())).unwrap_or_else(|e|format!("{e:#}"));
                }
                if ui.button("Inspect saved run").clicked() && let Some(dir)=rfd::FileDialog::new().pick_folder() {
                    let (tx,rx)=mpsc::sync_channel(2);
                    self.rx=Some(rx);
                    self.lines.clear();
                    self.artifact=None;
                    self.worker=Some(thread::spawn(move||{
                        let info=rimescope_io::runner::panorama::inspect(&dir)?;
                        let _=tx.send(serde_json::to_string_pretty(&info)?);
                        Ok(dir.join("bundle"))
                    }));
                }
                if let Some(root)=self.artifact.as_deref().and_then(Path::parent) {
                    for (title,sub) in [("Training views","eye-packet"),("Held-out views","eye-held")] {
                        let dir=root.join(sub);
                        if dir.join("scores.json").is_file() && ui.button(title).clicked() && let Err(e)=replay(&dir){
                            self.lines.push_back(e.to_string());
                        }
                    }
                    for (title,sub) in [("Use final model","training"),("Use midpoint","training/midpoint")] {
                        let dir=root.join(sub);
                        if dir.is_dir() && ui.button(title).clicked() {
                            self.phase=Phase::Predict;
                            self.model=dir.display().to_string();
                            self.paths[1].clear();
                        }
                    }
                }
            });
        }
        if let Some(p) = &self.artifact
            && !p.ends_with("stage.json") && ui.button("Reopen").clicked()
            && let Err(e) = replay(p)
        {
            self.lines.push_back(e.to_string());
        }
        egui::ScrollArea::vertical()
            .max_height(180.)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for line in &self.lines {
                    ui.monospace(line);
                }
            });
        ui.separator();
        ui.heading("Trajectory and geometry");
        ui.add(
            egui::DragValue::new(&mut self.tolerance_ms)
                .range(0.0..=1000.)
                .prefix("Pose pairing tolerance (ms) "),
        );
        ui.label("Select TUM files or paste capture directories. Leave reference empty for residuals only.");
        select(ui, "Reference", &mut self.reference, false);
        select(ui, "Candidate", &mut self.candidate, false);
        if ui.button("Evaluate matched poses").clicked() {
            self.report = self.evaluate().unwrap_or_else(|e| format!("{e:#}"));
        }
        if ui
            .button("Compare Brush runs from reference and candidate folders")
            .clicked()
        {
            let a = Path::new(&self.reference);
            let b = Path::new(&self.candidate);
            self.report = (|| -> Result<String> {
                let labels = rimescope_io::runner::compare_runs([a, b])?;
                std::process::Command::new(std::env::current_exe()?)
                    .arg("models")
                    .arg(a)
                    .arg(b)
                    .spawn()?;
                Ok(labels.join(" vs "))
            })()
            .unwrap_or_else(|e| format!("{e:#}"));
        }
        ui.monospace(&self.report);
        });
    }
}
pub fn show(args: impl Iterator<Item = std::ffi::OsString>) -> Result<()> {
    let mut paths = std::array::from_fn(|_| String::new());
    for (p, x) in paths.iter_mut().zip(args) {
        *p = x.to_string_lossy().to_string();
    }
    let provider = if paths[3].is_empty() {
        Provider::Colmap
    } else {
        Provider::Brush
    };
    let lab = Lab {
        checking: None,
        review: None,
        tracks: String::new(),
        phase: Phase::Full,
        preset: "fixed".into(),
        alternative: String::new(),
        pairing: false,
        frozen: String::new(),
        model: String::new(),
        audit_pair: Default::default(),
        trained: String::new(),
        labels: String::new(),
        first: 0,
        keys: 32,
        budget: 512,
        shelf: Default::default(),
        paths,
        provider,
        gpu: false,
        params: String::new(),
        camera: "PINHOLE".into(),
        timeout: 3600,
        quality: "low".into(),
        steps: 1000,
        res: 512,
        stop: Arc::default(),
        worker: None,
        rx: None,
        lines: Default::default(),
        artifact: None,
        tolerance_ms: 0.,
        reference: String::new(),
        candidate: String::new(),
        report: String::new(),
    };
    let opt = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1050., 820.])
            .with_icon(rimescope_rerun::window::icon()?),
        ..Default::default()
    };
    eframe::run_native(
        concat!("RimeScope Lab ", env!("CARGO_PKG_VERSION")),
        opt,
        Box::new(move |cc| {
            cc.egui_ctx.set_theme(egui::Theme::Dark);
            Ok(Box::new(lab))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
    .context("research window")
}
