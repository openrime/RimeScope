use eframe::egui;
use rimescope_io::ledger;
use std::path::PathBuf;
#[derive(Default)]
pub struct Shelf {
    root: PathBuf,
    rows: Vec<serde_json::Value>,
    filter: String,
    visual_only: bool,
    picked: [Option<usize>; 2],
    status: String,
    viewers: Vec<std::thread::JoinHandle<anyhow::Result<()>>>,
}
impl Shelf {
    pub fn monitor(&mut self, ui: &mut egui::Ui) {
        let mut i = 0;
        while i < self.viewers.len() {
            if self.viewers[i].is_finished() {
                let result = self.viewers.swap_remove(i).join();
                self.status = match result {
                    Ok(Ok(())) => "Viewer closed".to_owned(),
                    Ok(Err(e)) => format!("{e:#}"),
                    Err(_) => "Viewer monitor stopped".to_owned(),
                };
            } else {
                i += 1;
            }
        }
        if !self.viewers.is_empty() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(400));
        }
        if !self.status.is_empty() {
            ui.label(&self.status);
        }
    }
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("Index local folder").clicked()
                && let Some(dir) = rfd::FileDialog::new().pick_folder()
            {
                self.root = dir;
                self.picked = [None, None];
                self.rows.clear();
                match ledger::index(&self.root) {
                    Ok(v) => {
                        self.rows = v;
                        self.status = format!("{} records", self.rows.len())
                    }
                    Err(e) => self.status = e.to_string(),
                }
            }
            ui.label("Filter");
            ui.text_edit_singleline(&mut self.filter);
            ui.checkbox(
                &mut self.visual_only,
                "ERP visual only (allow different poses)",
            );
            if ui.button("Compare A / B").clicked() {
                self.status = match self.launch() {
                    Ok(()) => "Opening comparison".into(),
                    Err(e) => e.to_string(),
                };
            }
        });

        egui::ScrollArea::vertical()
            .id_salt("records")
            .max_height(230.)
            .show(ui, |ui| {
                for (i, r) in self.rows.iter().enumerate() {
                    if !r
                        .to_string()
                        .to_lowercase()
                        .contains(&self.filter.to_lowercase())
                    {
                        continue;
                    }
                    ui.horizontal(|ui| {
                        for k in 0..2 {
                            ui.add_enabled_ui(
                                matches!(r["kind"].as_str(), Some("runner" | "bundle")),
                                |ui| {
                                    ui.selectable_value(
                                        &mut self.picked[k],
                                        Some(i),
                                        ["A", "B"][k],
                                    );
                                },
                            );
                        }
                        ui.collapsing(
                            {
                                let mut title = format!(
                                    "{}  ·  {}",
                                    r["name"].as_str().unwrap_or("?"),
                                    match r["kind"].as_str() {
                                        Some("runner") => "Brush · Gaussian model",
                                        Some("sfm") => "COLMAP · sparse map",
                                        Some("trajectory") => "SLAM · trajectory + map",
                                        Some("bundle") => "ERP replay",
                                        Some("capture") => "SLAM capture",
                                        Some(other) => other,
                                        None => "unknown",
                                    }
                                );
                                for (key, unit) in [
                                    ("steps", "steps"),
                                    ("resolution", "px"),
                                    ("frames", "frames"),
                                    ("poses", "poses"),
                                    ("points", "points"),
                                ] {
                                    if let Some(n) = r[key].as_u64() {
                                        title.push_str(&format!("  ·  {n} {unit}"));
                                    }
                                }
                                if let Some(fraction) = r["pose_fraction"].as_f64() {
                                    title
                                        .push_str(&format!("  ·  {:.1}% tracked", fraction * 100.));
                                }
                                if let Some(msg) = r["failure"].as_str() {
                                    title.push_str(&format!("  ·  {msg}"));
                                }
                                title
                            },
                            |ui| {
                                ui.monospace(format!("{r:#}"));
                            },
                        );
                    });
                }
            });
    }
    pub fn watch(&mut self, cmd: &mut std::process::Command) -> std::io::Result<()> {
        use std::io::Read;
        let mut child = cmd.stderr(std::process::Stdio::piped()).spawn()?;
        self.viewers.push(std::thread::spawn(move || {
            let mut tail = Vec::new();
            if let Some(mut pipe) = child.stderr.take() {
                let mut buf = [0; 4096];
                loop {
                    let n = pipe.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    tail.extend_from_slice(&buf[..n]);
                    if tail.len() > 8192 {
                        tail.drain(..tail.len() - 8192);
                    }
                }
            }
            let status = child.wait()?;
            anyhow::ensure!(
                status.success(),
                "Viewer {status}: {}",
                String::from_utf8_lossy(&tail).trim()
            );
            Ok(())
        }));
        Ok(())
    }
    fn launch(&mut self) -> anyhow::Result<()> {
        let [Some(i), Some(j)] = self.picked else {
            anyhow::bail!("Pick A and B")
        };
        anyhow::ensure!(i != j, "choose distinct results");
        let a = &self.rows[i];
        let b = &self.rows[j];
        let kind = ledger::compare(a, b)?;

        let mut cmd = std::process::Command::new(std::env::current_exe()?);
        cmd.arg(kind);
        if kind == "compare" {
            cmd.arg("--research");
            if self.visual_only {
                cmd.arg("--visual-only");
            }
            cmd.arg("--wipe").arg(&self.root);
        }
        for r in [a, b] {
            cmd.arg(self.root.join(r["name"].as_str().unwrap_or_default()));
        }
        self.watch(&mut cmd)?;
        Ok(())
    }
}
