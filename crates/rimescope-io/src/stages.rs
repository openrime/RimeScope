//! Stage files contain identities, never executable commands.
use super::{digest, execute, panorama::Window, validate_bin};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::AtomicBool,
};
#[path = "paired.rs"]
pub mod paired;
fn valid_preset(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !s.starts_with('-')
}
pub enum Request {
    Capture(Window),
    Train(String),
    Audit { trained: PathBuf, labels: PathBuf },
}
fn read(file: PathBuf) -> Result<Value> {
    ensure!(
        !file
            .parent()
            .context("no parent")?
            .join("failure.json")
            .exists(),
        "failed stage"
    );
    ensure!(
        file.canonicalize()?
            .starts_with(file.parent().context("no parent")?.canonicalize()?)
            && file.is_file()
            && fs::metadata(&file)?.len() < 32 * 1024 * 1024,
        "untrusted stage file"
    );
    Ok(serde_json::from_reader(fs::File::open(file)?)?)
}
fn check(dir: &Path, record: &Value, name: &str, field: &str) -> Result<()> {
    ensure!(
        dir.join(name)
            .canonicalize()?
            .starts_with(dir.canonicalize()?)
            && record[field] == digest(&dir.join(name))?,
        "artifact mismatch {name}"
    );
    Ok(())
}
fn frozen(dir: &Path) -> Result<Value> {
    let rec = read(dir.join("stage.json"))?;
    ensure!(
        rec["protocol"] == "capture-v1"
            && rec["split"] == "paired-odd-v1"
            && rec["capture_sha256"] == rec["files"]["capture.json"],
        "wrong capture record"
    );
    for name in [
        "capture.json",
        "packet/train.json",
        "packet/views.bin",
        "packet/initial.bin",
        "packet/pixels.bin",
    ] {
        check(dir, &rec["files"], name, name)?;
    }
    Ok(rec)
}
fn trained(dir: &Path, cap: &Value, id: &str) -> Result<Value> {
    let rec = read(dir.join("stage.json"))?;
    ensure!(
        rec["protocol"] == "train-v1"
            && rec["capture_sha256"] == cap["capture_sha256"]
            && rec["frozen_sha256"] == id
            && rec["steps"] == cap["steps"],
        "model not from selected capture"
    );
    check(dir, &rec, "training/trained.bin", "model_sha256")?;
    check(dir, &rec, "training/report.json", "report_sha256")?;
    check(dir, &rec, "training/capture.json", "capture_sha256")?;
    let report = read(dir.join("training/report.json"))?;
    if report["preview_sha256"].is_string() {
        check(dir, &report, "training/scene.ply", "preview_sha256")?;
    }
    ensure!(
        [
            ("trained_sha256", "model_sha256"),
            ("capture_sha256", "capture_sha256")
        ]
        .iter()
        .all(|&(a, b)| report.get(a).is_none_or(|v| v == &rec[b])),
        "training report binding mismatch"
    );
    Ok(rec)
}
pub fn run(
    paths: [PathBuf; 3],
    req: Request,
    timeout: u64,
    stop: &AtomicBool,
    mut notify: impl FnMut(String),
) -> Result<PathBuf> {
    let [bin, input, out] = paths;
    let input = input.canonicalize()?;
    ensure!(
        (1..=86400).contains(&timeout) && !stop.load(std::sync::atomic::Ordering::Acquire),
        "cancelled or invalid timeout"
    );
    let mut cmd = Command::new(validate_bin(&bin)?);
    let mut args = vec![];
    let mut key = String::new();
    let mut cap = Value::Null;
    let mut fit = Value::Null;
    if !matches!(req, Request::Capture(_)) {
        cap = frozen(&input)?;
        key = digest(&input.join("stage.json"))?;
    }
    let name = match &req {
        Request::Capture(w) => {
            ensure!(
                input.is_file() && w.keys > 1 && w.steps > 0,
                "invalid window"
            );
            args.extend([w.first, w.keys, w.steps].map(|n| PathBuf::from(n.to_string())));
            "capture-v1"
        }
        Request::Train(v) => {
            ensure!(valid_preset(v), "invalid preset");
            args.push(v.into());
            "train-v1"
        }
        Request::Audit {
            trained: dir,
            labels,
        } => {
            fit = trained(dir, &cap, &key)?;
            args.extend([dir.canonicalize()?, labels.canonicalize()?]);
            "audit-v1"
        }
    };
    fs::create_dir(&out).context("choose a new stage directory")?;
    let out = out.canonicalize()?;
    cmd.arg(name).arg(input).arg(&out).args(args);
    let result = execute(&mut cmd, &out, timeout, stop, &mut notify).and_then(|()| {
        let record = out.join("stage.json");
        match req {
            Request::Capture(w) => {
                let c = frozen(&out)?;
                ensure!(
                    c["first"] == w.first && c["keys"] == w.keys && c["steps"] == w.steps,
                    "capture window mismatch"
                );
            }
            Request::Train(v) => {
                let t = trained(&out, &cap, &key)?;
                ensure!(t["variant"] == v, "wrong preset");
            }
            Request::Audit { .. } => {
                let rec = read(record.clone())?;
                ensure!(
                    rec["protocol"] == name
                        && [
                            "model_sha256",
                            "capture_sha256",
                            "frozen_sha256",
                            "report_sha256"
                        ]
                        .iter()
                        .all(|&k| rec[k] == fit[k]),
                    "audit mismatch"
                );
                check(&out, &rec, "eye-held/scores.json", "scores_sha256")?;
                let scores = read(out.join("eye-held/scores.json"))?;
                ensure!(
                    scores["model"] == fit["model_sha256"]
                        && scores["capture_sha256"] == cap["capture_sha256"]
                        && scores["split"] == "paired-odd-v1"
                        && scores["overall"] == rec["overall"],
                    "incorrect score binding"
                );
                return Ok(out.join("eye-held"));
            }
        }
        Ok(record)
    });
    if let Err(e) = &result {
        fs::write(
            out.join("failure.json"),
            serde_json::to_vec(&serde_json::json!({"error":format!("{e:#}")}))?,
        )?;
    }
    result
}
#[test]
fn mismatched_artifact_is_rejected() -> Result<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let name = "Cargo.toml";
    let r = serde_json::json!({"key":digest(&dir.join(name))?});
    check(dir, &r, name, "key")?;
    assert!(check(dir, &Value::Null, name, "key").is_err());
    Ok(())
}

#[test]
fn frozen_files_and_split_cannot_be_exchanged() -> Result<()> {
    let dir = std::env::temp_dir().join(format!(
        "stage-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    fs::create_dir(&dir)?;
    fs::create_dir(dir.join("packet"))?;
    let mut v = serde_json::json!({"protocol":"capture-v1","split":"paired-odd-v1","files":{}});
    for name in [
        "capture.json",
        "packet/train.json",
        "packet/views.bin",
        "packet/initial.bin",
        "packet/pixels.bin",
    ] {
        let file = dir.join(name);
        fs::write(&file, name)?;
        v["files"][name] = Value::String(digest(&file)?);
    }
    v["capture_sha256"] = v["files"]["capture.json"].clone();
    let stage = dir.join("stage.json");
    fs::write(&stage, serde_json::to_vec(&v)?)?;
    frozen(&dir)?;
    v["split"] = Value::String("other".into());
    fs::write(&stage, serde_json::to_vec(&v)?)?;
    assert!(frozen(&dir).is_err());
    v["split"] = Value::String("paired-odd-v1".into());
    fs::write(&stage, serde_json::to_vec(&v)?)?;
    fs::write(dir.join("packet/views.bin"), "wrong camera")?;
    assert!(frozen(&dir).is_err());
    fs::remove_dir_all(dir)?;
    Ok(())
}

/// Compare saved audits without invoking the provider or reopening the source.
pub fn compare_to(a: &Path, b: &Path, out: Option<&Path>) -> Result<String> {
    fn scores(root: &Path) -> Result<(Value, Value)> {
        let rec = read(root.join("stage.json"))?;
        check(root, &rec, "eye-held/scores.json", "scores_sha256")?;
        let s = read(root.join("eye-held/scores.json"))?;
        ensure!(
            rec["protocol"] == "audit-v1"
                && s["protocol"] == "sensor-audit-v1"
                && s["split"] == "paired-odd-v1"
                && s["model"] == rec["model_sha256"]
                && s["capture_sha256"] == rec["capture_sha256"]
                && s["overall"] == rec["overall"],
            "unbound sensor results"
        );
        Ok((rec, s))
    }
    let (ra, sa) = scores(a)?;
    let (rb, sb) = scores(b)?;
    ensure!(
        ra["frozen_sha256"].is_string() && ra["frozen_sha256"] == rb["frozen_sha256"],
        "different frozen experiment"
    );
    let (mut text, rows) = measure(&sa, &sb)?;
    for (id, x) in [("A", &ra), ("B", &rb)] {
        let num = |path: &str| {
            x.pointer(path)
                .and_then(Value::as_f64)
                .map_or_else(|| "unavailable".into(), |n| n.to_string())
        };
        text.push_str(&format!(
            "\n{id} · steps {} · allocated buffer bytes {} · audit seconds {}",
            num("/steps"),
            num("/buffers_bytes"),
            num("/stage_seconds/audit")
        ));
    }
    if let Some(dir) = out {
        let report = serde_json::json!({"protocol":"audit-comparison-v1","a":ra,"b":rb,"pose":sa["pose_model"],"ssim_method":sa["ssim_method"],"reference":sa["reference_sha256"],"split":sa["split"],"views":sa["views"].as_array().map(Vec::len),"regions":rows});
        fs::create_dir(dir).context("choose an unused report directory")?;
        fs::write(
            dir.join("comparison.json"),
            serde_json::to_vec_pretty(&report)?,
        )?;
        let body = format!(
            "## Held-out comparison\n\n    {}\n",
            text.replace('\n', "\n    ")
        );
        fs::write(dir.join("comparison.md"), body)?;
        fs::write(
            dir.join("index.html"),
            format!(
                "<!doctype html><meta charset=utf-8><title>Held-out comparison</title><style>body{{margin:4%;font:16px system-ui}}pre{{line-height:2;white-space:pre-wrap;overflow-wrap:anywhere}}</style><h1>Held-out comparison</h1><pre>{}</pre>",
                escape(&text)
            ),
        )?;
    }
    Ok(text)
}
pub fn measure(a: &Value, b: &Value) -> Result<(String, Value)> {
    ensure!(
        [
            "reference_sha256",
            "capture_sha256",
            "pose_model",
            "split",
            "width"
        ]
        .iter()
        .all(|&k| !a[k].is_null() && a[k] == b[k])
            && a["supervision_sha256"] == b["supervision_sha256"],
        "incompatible cameras, labels or strata"
    );
    let va = a["views"].as_array().context("views")?;
    let vb = b["views"].as_array().context("views")?;
    ensure!(
        !va.is_empty()
            && va
                .windows(2)
                .all(|p| (p[0]["frame"].as_u64(), p[0]["eye"].as_u64())
                    < (p[1]["frame"].as_u64(), p[1]["eye"].as_u64()))
            && va.len() == vb.len()
            && va.iter().zip(vb).all(|(a, b)| a["frame"].is_u64()
                && a["eye"].is_u64()
                && a["frame"] == b["frame"]
                && a["eye"] == b["eye"]
                && a["metrics"]["pixels"].is_u64()
                && a["metrics"]["pixels"] == b["metrics"]["pixels"]),
        "different view support"
    );
    let mut lines = vec![format!(
        "{} views · A {} · B {}",
        va.len(),
        a["model"],
        b["model"]
    )];
    let mut rows = Vec::new();
    for k in [
        "overall",
        "outer_ring",
        "lower_quarter",
        "reference_edges",
        "eyes/0",
        "eyes/1",
    ] {
        let path = format!("/{k}");
        let (Some(left), Some(right)) = (
            a.pointer(&path).filter(|x| !x.is_null()),
            b.pointer(&path).filter(|x| !x.is_null()),
        ) else {
            lines.push(format!("{k} unavailable (region missing)"));
            rows.push(serde_json::json!({"region":k,"reason":"region missing"}));
            continue;
        };
        ensure!(
            left["pixels"].as_u64().is_some_and(|n| n > 0) && left["pixels"] == right["pixels"],
            "different {k} support"
        );
        let mut line = format!("{k} {} px", left["pixels"]);
        let mut row = serde_json::json!({"region":k,"pixels":left["pixels"]});
        for (metric, label) in [("psnr_db", "PSNR"), ("l1_255", "L1"), ("ssim", "SSIM")] {
            let (Some(x), Some(y)) = (left[metric].as_f64(), right[metric].as_f64()) else {
                let reason = format!("no finite {label} pair");
                line.push_str(&format!(" · {reason}"));
                row[metric] = serde_json::json!({"reason":reason});
                continue;
            };
            if metric == "ssim" {
                ensure!(
                    a["ssim_method"].is_string()
                        && a["ssim_method"] == b["ssim_method"]
                        && left["ssim_windows"].as_u64().is_some_and(|n| n > 0)
                        && left["ssim_windows"] == right["ssim_windows"],
                    "incompatible SSIM windows"
                );
                row["ssim_windows"] = left["ssim_windows"].clone();
                line.push_str(&format!(" · {} windows", left["ssim_windows"]));
            }
            row[metric] = serde_json::json!({"a":x,"b":y,"delta":y-x});
            line.push_str(&format!(" · {label} {x:.5} → {y:.5} ({:+.5})", y - x));
        }
        rows.push(row);
        lines.push(line);
    }
    Ok((lines.join("\n"), Value::Array(rows)))
}
#[cfg(test)]
fn compare_scores(a: &Value, b: &Value) -> Result<String> {
    Ok(measure(a, b)?.0)
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn compare(a: &Path, b: &Path) -> Result<String> {
    compare_to(a, b, None)
}
#[test]
fn compare_requires_same_reference_and_view() {
    let a = serde_json::json!({"width":64,"capture_sha256":"c","reference_sha256":"r","split":"test","pose_model":"p","views":[{"frame":1,"eye":0,"metrics":{"pixels":1}}],"overall":{"pixels":1,"psnr_db":12.0}});
    let mut duplicate = a.clone();
    duplicate["views"] = serde_json::json!([a["views"][0], a["views"][0]]);
    assert!(measure(&duplicate, &duplicate).is_err());
    let mut b = a.clone();
    b["overall"]["ssim"] = Value::from(0.9);
    let mut c = b.clone();
    c["ssim_method"] = Value::from("unknown");
    assert!(measure(&b, &c).is_err());
    assert_eq!(escape("<&>"), "&lt;&amp;&gt;");
    b["overall"]["psnr_db"] = Value::Null;
    assert!(compare_scores(&a, &b).is_ok_and(|x| x.contains("no finite")));
    b["views"][0]["eye"] = Value::from(1);
    assert!(compare_scores(&a, &b).is_err());
    b = a.clone();
    b["reference_sha256"] = Value::from("other");
    assert!(compare_scores(&a, &b).is_err());
}

#[test]
#[ignore = "requires a trusted stage provider and a frozen local capture"]
fn cancel_and_retry_frozen_training() -> Result<()> {
    let arg = |k| {
        std::env::var_os(k)
            .map(PathBuf::from)
            .context("missing test input")
    };
    let exe = arg("SCOPE_TEST_RUNNER")?;
    let frozen_dir = arg("SCOPE_TEST_FROZEN")?;
    let output = arg("SCOPE_TEST_DEST")?;
    let preset = std::env::var("SCOPE_TEST_PRESET")?;
    let manifest = frozen_dir.join("stage.json");
    let hash = digest(&manifest)?;
    fs::create_dir(&output)?;
    let stop = AtomicBool::new(false);
    let cancelled = output.join("cancelled");
    let outcome = run(
        [exe.clone(), frozen_dir.clone(), cancelled.clone()],
        Request::Train(preset.clone()),
        120,
        &stop,
        |line| {
            if !line.starts_with("Running ") && !line.trim().is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(700));
                stop.store(true, std::sync::atomic::Ordering::Release);
            }
        },
    );
    ensure!(
        outcome.is_err_and(|e| e.to_string() == "cancelled")
            && cancelled.join("failure.json").is_file()
            && !cancelled.join("stage.json").exists(),
        "expected incomplete cancelled run"
    );
    ensure!(hash == digest(&manifest)?, "capture changed");
    let stopped_bytes = fs::metadata(cancelled.join("run.log"))?.len();
    let retry = output.join("retry");
    run(
        [exe, frozen_dir.clone(), retry.clone()],
        Request::Train(preset),
        120,
        &AtomicBool::new(false),
        |_| {},
    )?;
    trained(&retry, &frozen(&frozen_dir)?, &hash)?;
    ensure!(hash == digest(&manifest)?, "retry changed capture");
    ensure!(
        fs::metadata(cancelled.join("run.log"))?.len() == stopped_bytes
            && !cancelled.join("training/trained.bin").exists(),
        "cancelled descendant continued to write"
    );
    Ok(())
}

/// Disconnected review. Only relative artifact folders are accepted. No executable
/// or provider arguments are ever restored from the experiment directory.
#[derive(Debug)]
pub struct Review {
    pub frozen: PathBuf,
    pub arms: [[PathBuf; 3]; 2],
    pub report: String,
}
fn folder(root: &Path, key: &str) -> Result<PathBuf> {
    let path = Path::new(key);
    ensure!(
        !key.is_empty()
            && !key.contains(['\\', ':'])
            && path
                .components()
                .all(|p| matches!(p, std::path::Component::Normal(_))),
        "expected a relative artifact directory"
    );
    let dir = root.join(path);
    ensure!(
        dir.is_dir()
            && dir.canonicalize()?.starts_with(root.canonicalize()?)
            && !dir.join("failure.json").exists(),
        "invalid or failed stage {key}"
    );
    Ok(dir)
}
fn review(root: &Path, doc: &Value) -> Result<Review> {
    ensure!(doc["protocol"] == "experiment-v1", "unknown experiment");
    let frozen_dir = folder(
        root,
        doc["frozen"].as_str().context("missing frozen stage")?,
    )?;
    let cap = frozen(&frozen_dir)?;
    let id = digest(&frozen_dir.join("stage.json"))?;
    ensure!(doc["frozen_sha256"] == id, "frozen identity changed");
    let arm = |index: usize| -> Result<[PathBuf; 3]> {
        let row = &doc["arms"][index];
        let get = |key: &str| folder(root, row[key].as_str().context("missing arm path")?);
        let train = get("train")?;
        let predict = get("predict")?;
        let audit = get("audit")?;
        let fit = trained(&train, &cap, &id)?;
        check_path(&predict, "run.json")?;
        check_path(&train, "stage.json")?;
        check_path(&audit, "stage.json")?;
        ensure!(
            row["run_sha256"] == digest(&predict.join("run.json"))?
                && row["train_sha256"] == digest(&train.join("stage.json"))?
                && row["audit_sha256"] == digest(&audit.join("stage.json"))?,
            "changed stage record"
        );
        let run = super::panorama::inspect(&predict)?;
        let score = read(audit.join("stage.json"))?;
        same_prediction(&run, &fit, &cap)?;
        ensure!(
            [
                "model_sha256",
                "capture_sha256",
                "report_sha256",
                "frozen_sha256",
                "steps"
            ]
            .iter()
            .all(|&k| score[k] == fit[k]),
            "audit from different training"
        );
        verify_panels(&audit)?;
        Ok([train, predict, audit])
    };
    ensure!(
        doc["arms"].as_array().is_some_and(|v| v.len() == 2),
        "expected two arms"
    );
    let arms = [arm(0).context("arm A")?, arm(1).context("arm B")?];
    let context = describe(&frozen_dir, &cap, &arms)?;
    let report = format!("{context}\n{}", compare(&arms[0][2], &arms[1][2])?);
    Ok(Review {
        frozen: frozen_dir,
        arms,
        report,
    })
}
pub fn reopen(root: &Path) -> Result<Review> {
    review(root, &read(root.join("experiment.json"))?)
}
pub fn save(root: &Path, paths: &[String]) -> Result<Review> {
    use serde_json::json;
    use std::io::Write;
    ensure!(
        paths.len() == 7,
        "expected frozen, train A, prediction A, audit A, train B, prediction B, audit B"
    );
    let hash = |idx: usize, file: &str| -> Result<String> {
        let dir = folder(root, &paths[idx])?;
        check_path(&dir, file)?;
        digest(&dir.join(file))
    };
    let arm = |n| -> Result<Value> {
        Ok(
            json!({"train":paths[n],"predict":paths[n+1],"audit":paths[n+2],"train_sha256":hash(n,"stage.json")?,"run_sha256":hash(n+1,"run.json")?,"audit_sha256":hash(n+2,"stage.json")?}),
        )
    };
    let doc = json!({"protocol":"experiment-v1","frozen":paths[0],"frozen_sha256":hash(0,"stage.json")?,"arms":[arm(1)?,arm(4)?]});
    let result = review(root, &doc)?;
    let bytes = serde_json::to_vec_pretty(&doc)?;
    fs::File::create_new(root.join("experiment.json"))?.write_all(&bytes)?;
    Ok(result)
}
fn check_path(dir: &Path, name: &str) -> Result<()> {
    ensure!(
        dir.join(name)
            .canonicalize()?
            .starts_with(dir.canonicalize()?)
            && dir.join(name).is_file(),
        "invalid stage file"
    );
    Ok(())
}
#[test]
fn experiment_rejects_parent_and_failed_stages() -> Result<()> {
    let root = std::env::temp_dir().join(format!("review-{}", std::process::id()));
    fs::create_dir(&root)?;
    fs::create_dir(root.join("fit"))?;
    assert!(folder(&root, "../fit").is_err());
    assert!(folder(&root, "fit").is_ok());
    fs::write(root.join("fit/failure.json"), "{}")?;
    assert!(folder(&root, "fit").is_err());
    fs::remove_dir_all(root)?;
    Ok(())
}

fn same_prediction(run: &Value, fit: &Value, cap: &Value) -> Result<()> {
    ensure!(
        run["stage"] == "predict"
            && ["model_sha256", "capture_sha256", "steps"]
                .iter()
                .all(|&k| run[k] == fit[k])
            && ["source", "clock"]
                .iter()
                .all(|&k| cap[k].is_null() || cap[k] == run[k])
            && run["first"] == cap["first"]
            && run["keys"] == cap["keys"],
        "prediction from different training or window"
    );
    Ok(())
}

fn verify_panels(audit: &Path) -> Result<()> {
    let dir = folder(audit, "eye-held")?;
    let meta = read(audit.join("stage.json"))?;
    check(audit, &meta, "eye-held/scores.json", "scores_sha256")?;
    let scores = read(dir.join("scores.json"))?;
    let mut frames = Vec::new();
    let rows = scores["views"].as_array().context("missing sensor views")?;
    ensure!(
        (2..=8192).contains(&rows.len()) && rows.len().is_multiple_of(2),
        "invalid sensor view count"
    );
    for pair in rows.as_chunks::<2>().0 {
        let frame = pair[0]["frame"].as_u64().context("invalid frame")?;
        ensure!(frames.last().is_none_or(|&f| f < frame), "unordered views");
        frames.push(frame);
        for (eye, view) in pair.iter().enumerate() {
            let file = format!("{frame}-{eye}.png");
            ensure!(
                view["frame"] == frame && view["eye"] == eye && view["panel"] == file,
                "wrong panel identity {file}"
            );
            check_path(&dir, &file).with_context(|| format!("missing or invalid panel {file}"))?;
            if view.get("panel_sha256").is_some() {
                check(&dir, view, &file, "panel_sha256")?;
            }
        }
    }
    crate::support::Support::load(&dir, &scores)?;
    crate::footprint::Layer::load(&dir, &scores, &frames)?;
    Ok(())
}
#[test]
fn missing_and_changed_diagnostic_images_fail_closed() -> Result<()> {
    use serde_json::json;
    let root = std::env::temp_dir().join(format!("panels-{}", std::process::id()));
    fs::create_dir(&root)?;
    let dir = root.join("eye-held");
    fs::create_dir(&dir)?;
    let path = dir.join("1-0.png");
    fs::write(&path, "fixture")?;
    let scores = json!({"views":[{"frame":1,"eye":0,"panel":"1-0.png","panel_sha256":digest(&path)?},{"frame":1,"eye":1,"panel":"1-1.png"}]});
    let file = dir.join("scores.json");
    fs::write(&file, serde_json::to_vec(&scores)?)?;
    fs::write(
        root.join("stage.json"),
        serde_json::to_vec(&json!({"scores_sha256":digest(&file)?}))?,
    )?;
    assert!(verify_panels(&root).is_err());
    fs::write(dir.join("1-1.png"), "legacy")?;
    verify_panels(&root)?;
    fs::write(&path, "changed")?;
    assert!(verify_panels(&root).is_err());
    fs::remove_dir_all(root)?;
    Ok(())
}

fn describe(dir: &Path, cap: &Value, arms: &[[PathBuf; 3]; 2]) -> Result<String> {
    let packet = read(dir.join("packet/train.json"))?;
    let val = |v: &Value| match v {
        Value::String(s) if s.len() < 128 => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => "unknown".into(),
    };
    let mut lines = vec![
        format!(
            "First {} · keys {} · steps {} · split {} · clock {}",
            val(&cap["first"]),
            val(&cap["keys"]),
            val(&cap["steps"]),
            val(&cap["split"]),
            val(&cap["clock"])
        ),
        format!(
            "Initializer {} · seed {} · order seed {} · initial data {}",
            val(&packet["initializer"]),
            val(&packet["seed"]),
            val(&packet["order_seed"]),
            val(&cap["files"]["packet/initial.bin"])
        ),
    ];
    for (name, arm) in ["A", "B"].into_iter().zip(arms) {
        let fit = read(arm[0].join("stage.json"))?;
        lines.push(format!(
            "{name} preset {} · training time {} s",
            val(&fit["variant"]),
            val(&fit["stage_seconds"]["train"])
        ));
    }
    Ok(lines.join("\n"))
}
