//! Optional camera-fixed diagnostics. Each eye uses row-major valid, class and
//! training-policy bytes. A policy is never evidence of a held-out sample being used.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{fs, path::Path};
pub struct Support {
    n: usize,
    data: Vec<u8>,
    held: bool,
}
impl Support {
    pub fn load(root: &Path, s: &Value) -> Result<Option<Self>> {
        let Some(rec) = s.get("support") else {
            return Ok(None);
        };
        let n = s["width"].as_u64().context("width")?;
        ensure!(
            (16..=2048).contains(&n)
                && rec["protocol"] == "support-v1"
                && s["protocol"] == "sensor-audit-v1"
                && s["capture_sha256"].is_string()
                && s["model"].is_string()
                && matches!(s["split"].as_str(), Some("training" | "paired-odd-v1"))
                && [
                    "model",
                    "width",
                    "pose_model",
                    "capture_sha256",
                    "reference_sha256",
                    "split",
                    "supervision_sha256"
                ]
                .iter()
                .all(|&k| rec.get(k).is_some() && rec[k] == s[k]),
            "support identity mismatch"
        );
        let p = root.join("support.bin").canonicalize()?;
        ensure!(
            p.starts_with(root.canonicalize()?)
                && p.is_file()
                && p.metadata()?.len() == 6 * n * n
                && rec["sha256"] == crate::runner::digest(&p)?,
            "invalid support file"
        );
        let data = fs::read(p)?;
        ensure!(
            data.len() == (6 * n * n) as usize
                && data
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .all(|t| matches!(t, [0, 255, 255] | [1, 0..=2 | 255, 0 | 1 | 255])),
            "invalid support encoding"
        );
        Ok(Some(Self {
            n: n as usize,
            data,
            held: s["split"] != "training",
        }))
    }
    pub fn hint(&self, eye: usize, x: u32, y: u32) -> Result<String> {
        let (x, y) = (x as usize, y as usize);
        ensure!(eye < 2 && x < self.n && y < self.n, "pixel outside view");
        let [valid, c, w] = self.data.as_chunks::<3>().0[(eye * self.n + y) * self.n + x];
        if valid == 0 {
            return Ok("Outside valid sensor area".into());
        }
        let region = match c {
            0 => "background candidate",
            1 => "uncertain",
            2 => "rig candidate",
            _ => "class unknown",
        };
        let weight = match w {
            0 => "0",
            1 => "1",
            _ => "unknown",
        };
        let split = if self.held {
            "held out · no training sample"
        } else {
            "training"
        };
        Ok(format!(
            "Valid · {split} · {region} · training policy here {weight}"
        ))
    }
}
#[test]
fn held_pixels_never_become_training_observations() -> Result<()> {
    let map = Support {
        n: 1,
        data: vec![1, 2, 0, 0, 255, 255],
        held: true,
    };
    assert!(
        map.hint(0, 0, 0)?
            .contains("no training sample · rig candidate · training policy here 0")
    );
    assert!(map.hint(1, 0, 0)?.starts_with("Outside"));
    assert!(map.hint(1, 1, 0).is_err());
    Ok(())
}

#[test]
fn tampered_class_or_identity_is_rejected() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("support-test-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let path = dir.join("support.bin");
    fs::write(&path, [1, 2, 1].repeat(512))?;
    let mut s = serde_json::json!({"protocol":"sensor-audit-v1","pose_model":"test","width":16,"split":"paired-odd-v1","capture_sha256":"capture","reference_sha256":"ref","supervision_sha256":"mask","model":"a"});
    assert!(Support::load(&dir, &s)?.is_none());
    let mut layer = s.clone();
    layer["protocol"] = "support-v1".into();
    layer["sha256"] = crate::runner::digest(&path)?.into();
    s["support"] = layer;
    assert!(Support::load(&dir, &s)?.is_some());
    s["model"] = "b".into();
    assert!(Support::load(&dir, &s).is_err());
    s["model"] = "a".into();
    fs::write(&path, [1, 0, 1].repeat(512))?;
    assert!(Support::load(&dir, &s).is_err());
    fs::remove_dir_all(dir)?;
    Ok(())
}
