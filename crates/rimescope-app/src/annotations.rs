use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeMap;
type Records = BTreeMap<i64, Value>;

#[derive(Default)]
pub(super) struct Annotations {
    pub(super) saved: Records,
    label: String,
    pitch: String,
    current: Option<i64>,
}

fn parse(
    doc: &Value,
    source: &str,
    crop: [usize; 2],
    scene: &rimescope_core::Scene,
) -> Result<Records> {
    ensure!(
        doc["source"] == source
            && doc["crop"] == json!(crop)
            && doc["version"] == 2
            && scene.erp.camera_digest.is_some()
            && doc["output_camera_sha256"].as_str() == scene.erp.camera_digest.as_deref(),
        "Unbound or mismatched annotations. Verify the source, camera and crop before re-annotating."
    );
    let mut out = Records::new();
    for (key, v) in doc["frames"].as_object().context("Missing frames")? {
        let i = key.parse::<i64>()?;
        ensure!(
            key == &i.to_string() && scene.frames.iter().any(|f| f.index == i),
            "Unknown frame {key}"
        );
        ensure!(
            v["label"].is_string() && v["pitch"].is_string(),
            "Missing classification at {i}"
        );
        if v["visible"].as_bool().context("Missing visibility")? {
            let [x, y, m]: [f64; 3] = serde_json::from_value(v["line"].clone())?;
            ensure!(
                (32.0..448.).contains(&x) && (45.0..195.).contains(&y) && m.abs() <= 1.,
                "Invalid line at {i}"
            );
        }
        out.insert(i, v.clone());
    }
    ensure!(!out.is_empty(), "No annotations");
    Ok(out)
}
impl Annotations {
    fn classify(
        &self,
        frame: i64,
        marks: &[super::Mark],
        crop: [usize; 2],
        visible: bool,
    ) -> Result<Value> {
        let label = self.label.trim();
        ensure!(!label.is_empty(), "Enter an entity name");
        let mut value = if visible {
            let local: Vec<_> = marks.iter().filter(|m| m.0 == frame).copied().collect();
            let mut row = super::lines(&local, "", crop)?["frames"][frame.to_string()].take();
            row["endpoints"] = json!([local[0].2, local[1].2]);
            row
        } else {
            json!({"visible":false,"reason":"occluded"})
        };
        value["label"] = json!(label);
        value["pitch"] = json!(self.pitch);
        Ok(value)
    }
    pub(super) fn document(
        &self,
        marks: &[super::Mark],
        source: &str,
        crop: [usize; 2],
        digest: &str,
    ) -> Result<Value> {
        let mut frames = self.saved.clone();
        for &(f, _, _) in marks {
            ensure!(
                Some(f) == self.current,
                "Apply or undo marks on frame {f} first"
            );
            frames.insert(f, self.classify(f, marks, crop, true)?);
        }
        ensure!(!frames.is_empty(), "No annotations");
        Ok(
            json!({"version":2,"output_camera_sha256":digest,"source":source,"crop":crop,"frames":frames}),
        )
    }
}
impl super::Wipe {
    pub(super) fn annotate(&mut self, ui: &mut eframe::egui::Ui, frame: i64, crop: [usize; 2]) {
        let a = &mut self.annotations;
        if a.current != Some(frame) {
            a.current = Some(frame);
            if let Some(v) = a.saved.get(&frame) {
                a.label = v["label"].as_str().unwrap_or_default().to_string();
                a.pitch = v["pitch"].as_str().unwrap_or_default().to_string();
            } else {
                if a.label.is_empty() {
                    a.label = "manual".to_owned();
                }
                a.pitch = "unknown".to_owned();
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Entity");
            ui.add(eframe::egui::TextEdit::singleline(&mut a.label).desired_width(100.));
            for p in ["level", "down", "recovery", "unknown"] {
                ui.selectable_value(&mut a.pitch, p.to_owned(), p);
            }
            let pending = self.marks.iter().any(|m| m.0 == frame);
            if ui.button("Apply").clicked() {
                let result = if !pending && let Some(old) = a.saved.get(&frame) {
                    let mut v = old.clone();
                    v["label"] = json!(a.label.trim());
                    v["pitch"] = json!(a.pitch);
                    if a.label.trim().is_empty() {
                        Err(anyhow::anyhow!("Enter an entity name"))
                    } else {
                        Ok(v)
                    }
                } else {
                    a.classify(frame, &self.marks, crop, true)
                };
                match result {
                    Ok(v) => {
                        a.saved.insert(frame, v);
                        self.marks.retain(|m| m.0 != frame);
                        self.status = format!("Applied {frame}");
                    }
                    Err(e) => self.status = e.to_string(),
                }
            }
            if ui.button("Occluded").clicked() {
                match a.classify(frame, &[], crop, false) {
                    Ok(v) => {
                        a.saved.insert(frame, v);
                        self.marks.retain(|m| m.0 != frame);
                        self.status = format!("Excluded {frame}");
                    }
                    Err(e) => self.status = e.to_string(),
                }
            }
            if ui.button("Clear frame").clicked() {
                a.saved.remove(&frame);
                self.marks.retain(|m| m.0 != frame);
                self.status.clear();
            }
            if ui
                .add_enabled(
                    a.saved.is_empty() && self.marks.is_empty(),
                    eframe::egui::Button::new("Load lines"),
                )
                .clicked()
                && let Some(path) = rfd::FileDialog::new().pick_file()
            {
                self.status = (|| -> Result<String> {
                    ensure!(
                        path.metadata()?.len() < 4 * 1024 * 1024,
                        "Annotation file too large"
                    );
                    let doc = serde_json::from_reader(std::fs::File::open(path)?)?;
                    a.saved = parse(&doc, &self.source, crop, &self.scenes[0])?;
                    a.current = None;
                    Ok(format!("Loaded {} frames", a.saved.len()))
                })()
                .unwrap_or_else(|e| e.to_string())
            }
            ui.label(format!(
                "{} stored · {}",
                a.saved.len(),
                match a.saved.get(&frame) {
                    Some(v) if v["visible"] == true => "visible",
                    Some(v) if v["reason"] == "occluded" => "occluded",
                    Some(_) => "excluded",
                    None => "unmarked",
                }
            ));
        });
    }
}
#[test]
fn roundtrip_and_reject_wrong_window() -> Result<()> {
    let mut scene = rimescope_core::Scene::default();
    for index in 1..=2 {
        scene.frames.push(rimescope_core::Frame {
            index,
            timing: None,
            pair: None,
            views: vec![],
            metrics: vec![],
        });
    }
    let mut a = Annotations {
        label: "rail".into(),
        pitch: "down".into(),
        current: Some(1),
        ..Default::default()
    };
    a.saved.insert(2, a.classify(2, &[], [0, 0], false)?);
    scene.erp.camera_digest = Some("cam".into());
    let doc = a.document(
        &[(1, 0, [100, 110]), (1, 0, [140, 110])],
        "a",
        [0, 0],
        "cam",
    )?;
    a.saved = parse(&doc, "a", [0, 0], &scene)?;
    assert_eq!(a.document(&[], "a", [0, 0], "cam")?, doc);
    assert_eq!(a.saved[&1]["pitch"], "down");
    assert_eq!(a.saved[&2]["visible"], false);
    assert!(parse(&doc, "b", [0, 0], &scene).is_err());
    assert!(parse(&doc, "a", [2, 0], &scene).is_err());
    scene.frames.pop();
    assert!(parse(&doc, "a", [0, 0], &scene).is_err());
    Ok(())
}
