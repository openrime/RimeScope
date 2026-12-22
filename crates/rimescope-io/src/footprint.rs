//! Bounded, optional projection diagnostics. These are reconstructed weights, not renderer traces.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

struct Splat {
    id: u32,
    v: [f32; 7],
}
pub struct Layer {
    pub frame: u64,
    eyes: [Vec<Splat>; 2],
}
impl Layer {
    pub fn load(dir: &Path, doc: &Value, frames: &[u64]) -> Result<Option<Self>> {
        let Some(layer) = doc.get("footprints") else {
            return Ok(None);
        };
        let frame = layer["frame"]
            .as_u64()
            .context("missing projection frame")?;
        ensure!(
            layer["protocol"] == "footprint-v1"
                && frames.contains(&frame)
                && [
                    "model",
                    "width",
                    "capture_sha256",
                    "pose_model",
                    "reference_sha256"
                ]
                .iter()
                .all(|&k| layer.get(k).is_some() && layer[k] == doc[k])
                && layer["model"].is_string()
                && layer["capture_sha256"].is_string(),
            "projection identity mismatch"
        );
        let mut eyes: [Vec<Splat>; 2] = Default::default();
        for (eye, rows) in eyes.iter_mut().enumerate() {
            let key = &layer["views"][eye];
            let file = dir.join(format!("{frame}-{eye}.splat")).canonicalize()?;
            ensure!(
                file.starts_with(dir.canonicalize()?)
                    && file.is_file()
                    && (32..=16_000_000).contains(&fs::metadata(&file)?.len()),
                "invalid projection size or path"
            );
            let data = fs::read(file)?;
            ensure!(
                key["eye"] == eye
                    && key["sha256"] == format!("{:x}", Sha256::digest(&data))
                    && data.len().is_multiple_of(32),
                "projection file mismatch"
            );
            for b in data.as_chunks::<32>().0 {
                let id = u32::from_le_bytes(b[..4].try_into()?);
                let mut v = [0.; 7];
                for (j, x) in b[4..].as_chunks::<4>().0.iter().enumerate() {
                    v[j] = f32::from_le_bytes(*x);
                }
                ensure!(
                    v.iter().all(|x| x.is_finite())
                        && v[2] > 0.
                        && v[3] > 0.
                        && v[5] > 0.
                        && v[3] * v[5] > v[4] * v[4]
                        && (0.0..=1.).contains(&v[6])
                        && rows.last().is_none_or(|s| s.id < id),
                    "invalid projected covariance or ID"
                );
                rows.push(Splat { id, v });
            }
            rows.sort_by(|a, b| a.v[2].total_cmp(&b.v[2]));
        }
        Ok(Some(Self { frame, eyes }))
    }
    pub fn hint(&self, frame: u64, eye: usize, x: u32, y: u32) -> String {
        if self.frame != frame || eye > 1 {
            return String::new();
        }
        let mut best = Vec::with_capacity(4);
        let mut trans = 1.;
        for s in &self.eyes[eye] {
            let [u, v, r, a, b, c, o] = s.v;
            let dx = u - x as f32 - 0.5;
            let dy = v - y as f32 - 0.5;
            let sigma = 0.5 * (a * dx * dx + 2. * b * dx * dy + c * dy * dy);
            if !(0.0..=5.55).contains(&sigma) {
                continue;
            }
            let alpha = (o * (-sigma).exp()).min(0.999);
            if alpha < 1. / 255. {
                continue;
            }
            let weight = alpha * trans;
            trans *= 1. - alpha;
            // Match the renderer: it stops before accumulating this sample.
            if trans <= 1e-4 {
                break;
            }
            let diff = (a - c).hypot(2. * b);
            let major = ((a + c + diff) / (2. * (a * c - b * b))).sqrt();
            let minor = (2. / (a + c + diff)).sqrt();
            best.push((weight, s.id, r, major, minor));
            best.sort_by(|a, b| b.0.total_cmp(&a.0));
            best.truncate(3);
        }
        let mut label = String::from("\nProjected contributors (estimated)");
        if best.is_empty() {
            label.push_str(" · none");
        }
        for (w, id, r, m, n) in best {
            label += &format!("\n#{id}  {w:.3}  σ {m:.2} × {n:.2} px  range {r:.3}");
        }
        label
    }
}
#[test]
fn nearer_splat_attenuates_far_surface() {
    let rows = [0, 1].map(|id| Splat {
        id,
        v: [2.5, 3.5, id as f32 + 1., 0.25, 0., 1., 0.75],
    });
    let layer = Layer {
        frame: 2,
        eyes: [rows.into(), vec![]],
    };
    let hint = layer.hint(2, 0, 2, 3);
    assert!(
        hint.contains("#0  0.750") && hint.contains("#1  0.188") && hint.contains("2.00 × 1.00")
    );
    assert!(layer.hint(1, 0, 2, 3).is_empty());
}
#[test]
fn wrong_model_is_rejected() {
    let d = serde_json::json!({"model":"other","footprints":{"protocol":"footprint-v1","frame":3,"model":"a"}});
    assert!(Layer::load(Path::new("."), &d, &[3]).is_err());
}
