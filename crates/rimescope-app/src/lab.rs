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
struct Lab {
    tracks: String,
    predict: bool,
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
    fn start(&mut self) {
        let [images, output, colmap, brush] = self.paths.clone().map(PathBuf::from);
        let panorama = self.provider == Provider::Panorama;
        let window = (!self.predict).then_some(rimescope_io::runner::panorama::Window {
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
        ui.heading("RimeScope   /   Local research");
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
        ui.add_enabled_ui(self.worker.is_none(), |ui| {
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
                    ui.selectable_value(&mut self.predict,false,"Reconstruct from video");
                    ui.selectable_value(&mut self.predict,true,"Predict from saved model");
                });
                if self.predict {
                    select(ui,"Model folder",&mut self.paths[0],true);
                } else {
                    select(ui,"Recording",&mut self.paths[0],false);
                    ui.horizontal(|ui|{
                        ui.add(egui::DragValue::new(&mut self.first).prefix("First frame "));
                        ui.add(egui::DragValue::new(&mut self.keys).range(2..=10000).prefix("Keys "));
                        ui.add(egui::DragValue::new(&mut self.budget).range(1..=1000000).prefix("Steps "));
                    });
                }
            } else if self.provider == Provider::Stella {
                select(ui, "Single video", &mut self.paths[0], false)
            } else if self.provider==Provider::Depth {select(ui,"Depth request JSON",&mut self.paths[0],false)
            } else {
                select(ui, "Image folder", &mut self.paths[0], true)
            }
            ui.horizontal(|ui| {
                ui.label("New run folder");
                ui.add(egui::TextEdit::singleline(&mut self.paths[1]).desired_width(490.));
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
                ui.label("Local panorama-run-v1 provider · model-only output · no automatic holdout claim");
                if ui.button("Run and open panorama").clicked(){self.start()}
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
                        if let Err(e) = replay(&p) {
                            self.lines.push_back(e.to_string());
                        }
                        self.artifact = Some(p);
                    }
                    Err(e) => self.lines.push_back(format!("{e:#}")),
                }
            }
        }
        if self.provider==Provider::Panorama && self.worker.is_none() {
            ui.horizontal_wrapped(|ui| {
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
                            self.predict=true;
                            self.paths[0]=dir.display().to_string();
                            self.paths[1].clear();
                        }
                    }
                }
            });
        }
        if let Some(p) = &self.artifact
            && ui.button("Reopen").clicked()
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
        tracks: String::new(),
        predict: false,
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
        "RimeScope Lab",
        opt,
        Box::new(move |cc| {
            cc.egui_ctx.set_theme(egui::Theme::Dark);
            Ok(Box::new(lab))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
    .context("research window")
}
