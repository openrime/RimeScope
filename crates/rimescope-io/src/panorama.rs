//! A trusted local executable produces data. Imported records never specify commands.
use super::{digest, execute, validate_bin};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::AtomicBool,
};

#[derive(Clone, Copy, Debug)]
pub struct Window {
    pub first: u32,
    pub keys: u32,
    pub steps: u32,
}

fn verify_record(run: &Value, meta: &Value, expected: Option<Window>) -> Result<()> {
    let result = &meta["result"];
    let stage = if expected.is_some() {
        "reconstruct"
    } else {
        "predict"
    };
    ensure!(
        run["protocol"] == "panorama-run-v1"
            && run["stage"] == stage
            && run["frames"] == meta["frames"]
            && run["gaussians"] == meta["gaussians"]
            && run["clock"].is_string()
            && run["clock"] == meta["clock"]
            && result["uses_source_rgb"] == false
            && run["uses_source_rgb"] == false,
        "unexpected prediction protocol, dimensions, or source image usage"
    );
    for (key, field) in [
        ("source", "source"),
        ("capture_sha256", "capture_sha256"),
        ("model_sha256", "map_sha256"),
        ("preview_sha256", "preview_sha256"),
    ] {
        ensure!(
            run[key]
                .as_str()
                .is_some_and(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
                && run[key] == result[field],
            "invalid {key}"
        );
    }
    if let Some(w) = expected {
        ensure!(
            run["first"] == w.first && run["keys"] == w.keys && run["steps"] == w.steps,
            "provider changed the requested window or budget"
        );
    }
    Ok(())
}

pub fn inspect(root: &Path) -> Result<Value> {
    ensure!(
        !root.join("failure.json").exists()
            && root
                .join("run.json")
                .canonicalize()?
                .starts_with(root.canonicalize()?),
        "invalid or failed run"
    );
    let report: Value = serde_json::from_reader(fs::File::open(root.join("run.json"))?)?;
    let expected = if report["stage"] == "reconstruct" {
        let n = |k: &str| -> Result<u32> {
            Ok(report[k]
                .as_u64()
                .context("missing run setting")?
                .try_into()?)
        };
        Some(Window {
            first: n("first")?,
            keys: n("keys")?,
            steps: n("steps")?,
        })
    } else {
        None
    };
    verify(root, &report, expected)?;
    Ok(report)
}

fn verify(root: &Path, report: &Value, expected: Option<Window>) -> Result<PathBuf> {
    let bundle = root.join("bundle");
    let file = bundle.join("manifest.json");
    ensure!(
        report["manifest_sha256"] == digest(&file)?,
        "changed manifest"
    );
    let meta: Value = serde_json::from_reader(fs::File::open(file)?)?;
    verify_record(report, &meta, expected)?;
    let scene = crate::load(&bundle)?;
    ensure!(
        scene.gaussians.is_some()
            && scene
                .frames
                .iter()
                .all(|f| f.pair.is_none() && f.views.is_empty())
            && report["first"] == scene.frames.first().context("empty render")?.index,
        "missing display model, wrong first frame or mixed sensor views"
    );
    super::super::compare::camera_table(&bundle, &scene)?;
    crate::verify_video(&bundle, root)?;
    if !report["sensor_scores"].is_null() {
        for (split, folder) in [("training", "eye-packet"), ("paired-odd-v1", "eye-held")] {
            let file = root.join(folder).join("scores.json");
            let meta = &report["sensor_scores"][split];
            ensure!(meta["sha256"] == digest(&file)?, "changed sensor scores");
            let data: Value = serde_json::from_reader(fs::File::open(file)?)?;
            ensure!(
                data["protocol"] == "sensor-audit-v1"
                    && data["model"] == report["model_sha256"]
                    && data["capture_sha256"] == report["capture_sha256"]
                    && data["split"] == split
                    && data["overall"] == meta["overall"],
                "sensor evaluation does not belong to this model and camera"
            );
        }
    }
    Ok(bundle)
}

pub fn run(
    paths: [PathBuf; 3],
    window: Option<Window>,
    timeout: u64,
    stop: &AtomicBool,
    mut notify: impl FnMut(String),
) -> Result<PathBuf> {
    let [bin, input, output] = paths;
    let mut cmd = Command::new(validate_bin(&bin)?);
    let input = input.canonicalize()?;
    ensure!((1..=86400).contains(&timeout), "invalid timeout");
    if let Some(w) = window {
        ensure!(
            input.is_file() && w.keys > 1 && w.steps > 0,
            "expected a recording and positive budget"
        );
        cmd.arg("reconstruct-v1");
    } else {
        ensure!(input.is_dir(), "select a model folder");
        cmd.arg("predict-v1");
    }
    fs::create_dir(&output).context("choose a new run folder")?;
    let output = output.canonicalize()?;
    cmd.arg(input).arg(&output);
    if let Some(w) = window {
        cmd.args([w.first.to_string(), w.keys.to_string(), w.steps.to_string()]);
    }
    let result = execute(&mut cmd, &output, timeout, stop, &mut notify).and_then(|()| {
        let report = serde_json::from_reader(fs::File::open(output.join("run.json"))?)?;
        verify(&output, &report, window)
    });
    if let Err(e) = &result {
        fs::write(
            output.join("failure.json"),
            serde_json::to_vec(&serde_json::json!({"error":format!("{e:#}")}))?,
        )?;
    }
    result
}

#[test]
fn rejects_mixed_outputs_and_different_cameras() -> Result<()> {
    use serde_json::json;
    let h = "a".repeat(64);
    let run = json!({"protocol":"panorama-run-v1","stage":"predict","uses_source_rgb":false,"source":h,"capture_sha256":h,"model_sha256":h,"preview_sha256":h,"clock":"a","frames":3,"gaussians":1});
    let meta = json!({"clock":"a","frames":3,"gaussians":1,"result":{"uses_source_rgb":false,"source":h,"capture_sha256":h,"map_sha256":h,"preview_sha256":h}});
    verify_record(&run, &meta, None)?;
    for k in [
        "source",
        "capture_sha256",
        "preview_sha256",
        "map_sha256",
        "uses_source_rgb",
    ] {
        let mut changed = meta.clone();
        changed["result"][k] = json!(true);
        assert!(verify_record(&run, &changed, None).is_err());
    }
    Ok(())
}
