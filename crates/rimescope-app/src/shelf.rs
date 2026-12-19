use eframe::egui;
use rimescope_io::ledger;
use std::path::PathBuf;
#[derive(Default)]
pub struct Shelf {
    root: PathBuf,
    rows: Vec<serde_json::Value>,
    filter: String,
    picked: [Option<usize>; 2],
    status: String,
}
impl Shelf {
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
            if ui.button("Compare A / B").clicked() {
                self.status = match self.launch() {
                    Ok(()) => "Opening comparison".into(),
                    Err(e) => e.to_string(),
                };
            }
        });
        ui.label(&self.status);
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
                            ui.selectable_value(&mut self.picked[k], Some(i), ["A", "B"][k]);
                        }
                        ui.collapsing(
                            format!(
                                "{}  ·  {}  ·  {} steps  ·  {} px",
                                r["name"], r["kind"], r["steps"], r["resolution"]
                            ),
                            |ui| {
                                ui.monospace(format!("{r:#}"));
                            },
                        );
                    });
                }
            });
    }
    fn launch(&self) -> anyhow::Result<()> {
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
            cmd.arg("--research").arg("--wipe").arg(&self.root);
        }
        for r in [a, b] {
            cmd.arg(self.root.join(r["name"].as_str().unwrap_or_default()));
        }
        cmd.spawn()?;
        Ok(())
    }
}
