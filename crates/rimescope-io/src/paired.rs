//! Local two-preset execution. Resume never obtains a command or input path from disk.
use super::super::panorama;
use super::{
    Request, Review, Window, check, digest, folder, frozen, read, reopen, run, save, trained,
    validate_bin,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

pub struct Pair {
    pub provider: PathBuf,
    pub recording: PathBuf,
    pub root: PathBuf,
    pub window: Window,
    pub presets: [String; 2],
    pub timeout: u64,
}

fn record(path: &Path, value: &Value) -> Result<()> {
    let mut file = fs::File::create_new(path)?;
    file.write_all(&serde_json::to_vec_pretty(value)?)?;
    file.sync_all()?;
    Ok(())
}
fn fresh(root: &Path, id: &str) -> Result<String> {
    for n in 1..=1000 {
        let name = format!("{id}-{n:03}");
        if !root.join(&name).try_exists()? {
            return Ok(name);
        }
    }
    anyhow::bail!("too many attempts for {id}")
}
fn stage(
    root: &Path,
    id: &str,
    manifest: &str,
    stop: &AtomicBool,
    notify: &mut impl FnMut(String),
    build: impl FnOnce(PathBuf, &mut dyn FnMut(String)) -> Result<PathBuf>,
) -> Result<String> {
    ensure!(!stop.load(Ordering::Acquire), "cancelled before {id}");
    let marker = root.join(format!("{id}.json"));
    if marker.try_exists()? {
        let receipt = read(marker)?;
        let name = receipt["directory"].as_str().context("invalid receipt")?;
        ensure!(
            name.starts_with(&format!("{id}-")) && !name.contains('/'),
            "unexpected stage directory"
        );
        let dir = folder(root, name)?;
        check(&dir, &receipt, manifest, "sha256")?;
        notify(format!("Reuse {id} · {name}"));
        return Ok(name.to_owned());
    }
    let name = fresh(root, id)?;
    notify(format!("Run {id} · {name}"));
    let path = root.join(&name);
    build(path.clone(), notify).with_context(|| {
        format!("{id} failed · inspect {name} and resume with the same settings")
    })?;
    let sha = digest(&path.join(manifest))?;
    record(&marker, &json!({"directory":name,"sha256":sha}))?;
    Ok(name)
}
impl Pair {
    pub fn execute(
        &self,
        resume: bool,
        stop: &AtomicBool,
        mut notify: impl FnMut(String),
    ) -> Result<Review> {
        let exe = validate_bin(&self.provider)?;
        let input = self.recording.canonicalize()?;
        let w = self.window;
        ensure!(
            input.is_file() && w.keys > 1 && w.steps > 0 && (1..=86400).contains(&self.timeout),
            "invalid recording, window or timeout"
        );
        ensure!(
            self.presets[0] != self.presets[1]
                && self.presets.iter().all(|s| super::valid_preset(s)),
            "choose two different valid presets"
        );
        ensure!(
            resume || !self.root.try_exists()?,
            "select a new experiment directory or resume"
        );
        notify("Checking recording and provider fingerprints…".into());
        let request = json!({"protocol":"paired-workflow-v1","provider_sha256":digest(&exe)?,"recording_sha256":digest(&input)?,"first":w.first,"keys":w.keys,"steps":w.steps,"presets":self.presets});
        ensure!(!stop.load(Ordering::Acquire), "cancelled before capture");
        let root = &self.root;
        let spec = root.join("workflow.json");
        if resume {
            ensure!(
                read(spec)? == request,
                "recording, provider, window, budget or presets changed"
            );
        } else {
            fs::create_dir(root)?;
            record(&spec, &request)?;
        }
        // Serialize writers. The OS releases the lock even on an abrupt process exit.
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(root.join("workflow.json"))?;
        lock.try_lock().context("experiment already in use")?;
        if root.join("experiment.json").exists() {
            notify("Rechecking completed experiment…".into());
            return reopen(root);
        }
        let capture = stage(
            root,
            "capture",
            "stage.json",
            stop,
            &mut notify,
            |out, log| {
                run(
                    [exe.clone(), input.clone(), out],
                    Request::Capture(w),
                    self.timeout,
                    stop,
                    log,
                )
            },
        )?;
        let dir = root.join(&capture);
        let cap = frozen(&dir)?;
        ensure!(
            cap["first"] == w.first && cap["keys"] == w.keys && cap["steps"] == w.steps,
            "capture window changed"
        );
        let frozen_id = digest(&dir.join("stage.json"))?;
        let mut paths = vec![capture];
        // Both predictions must be sealed before any audit is started.
        for (idx, arm) in ["a", "b"].iter().enumerate() {
            let preset = &self.presets[idx];
            let train = stage(
                root,
                &format!("train-{arm}"),
                "stage.json",
                stop,
                &mut notify,
                |out, log| {
                    run(
                        [exe.clone(), dir.clone(), out],
                        Request::Train(preset.clone()),
                        self.timeout,
                        stop,
                        log,
                    )
                },
            )?;
            let model = root.join(&train);
            let fit = trained(&model, &cap, &frozen_id)?;
            ensure!(
                fit["variant"] == *preset,
                "unexpected training preset for {arm}"
            );
            let pred = stage(
                root,
                &format!("predict-{arm}"),
                "run.json",
                stop,
                &mut notify,
                |out, log| {
                    panorama::run(
                        [exe.clone(), model.join("training"), out],
                        None,
                        self.timeout,
                        stop,
                        log,
                    )
                },
            )?;
            let result = panorama::inspect(&root.join(&pred))?;
            super::same_prediction(&result, &fit, &cap)?;
            paths.extend([train, pred, String::new()]);
        }
        for (idx, arm) in ["a", "b"].iter().enumerate() {
            let model = root.join(&paths[1 + idx * 3]);
            let audit = stage(
                root,
                &format!("audit-{arm}"),
                "stage.json",
                stop,
                &mut notify,
                |out, log| {
                    run(
                        [exe.clone(), dir.clone(), out],
                        Request::Audit {
                            trained: model,
                            labels: input.clone(),
                        },
                        self.timeout,
                        stop,
                        log,
                    )
                },
            )?;
            paths[3 + idx * 3] = audit;
        }
        ensure!(
            !stop.load(Ordering::Acquire),
            "cancelled before final verification"
        );
        let a = root.join(&paths[3]);
        let b = root.join(&paths[6]);
        let report = root.join(fresh(root, "report")?);
        super::compare_to(&a, &b, Some(&report))?;
        let result = save(root, &paths)?;
        notify(format!("Comparison saved in {}", report.display()));
        Ok(result)
    }
}
pub fn settings(root: &Path) -> Result<(Window, [String; 2])> {
    let rec = read(root.join("workflow.json"))?;
    let num =
        |s: &str| -> Result<u32> { Ok(rec[s].as_u64().context("invalid window")?.try_into()?) };
    let w = Window {
        first: num("first")?,
        keys: num("keys")?,
        steps: num("steps")?,
    };
    let presets: [String; 2] = serde_json::from_value(rec["presets"].clone())?;
    ensure!(
        rec["protocol"] == "paired-workflow-v1"
            && w.keys >= 2
            && w.steps > 0
            && presets[0] != presets[1]
            && presets.iter().all(|s| super::valid_preset(s)),
        "invalid paired experiment settings"
    );
    Ok((w, presets))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restored_settings_cannot_inject_commands() -> Result<()> {
        let root = std::env::temp_dir().join(format!("settings-{}", std::process::id()));
        fs::create_dir(&root)?;
        let path = root.join("workflow.json");
        let mut v = json!({"protocol":"paired-workflow-v1","presets":["base","test"],"first":44,"keys":5,"steps":20});
        record(&path, &v)?;
        let (w, names) = settings(&root)?;
        assert_eq!((w.first, w.keys, w.steps), (44, 5, 20));
        assert_eq!(names, ["base", "test"]);
        v["presets"][0] = "--unexpected".into();
        fs::write(&path, serde_json::to_vec(&v)?)?;
        assert!(settings(&root).is_err());
        fs::remove_dir_all(root)?;
        Ok(())
    }
    #[test]
    fn retry_preserves_failed_attempts_and_rechecks_completed_work() -> Result<()> {
        let root = std::env::temp_dir().join(format!("workflow-{}", std::process::id()));
        fs::create_dir(&root)?;
        let stop = AtomicBool::new(false);
        let run = || {
            stage(
                &root,
                "capture",
                "stage.json",
                &stop,
                &mut |_| {},
                |dir, _| {
                    fs::create_dir(&dir)?;
                    ensure!(!dir.ends_with("capture-001"), "interrupted");
                    fs::write(dir.join("stage.json"), "{}")?;
                    Ok(dir)
                },
            )
        };
        assert!(run().is_err());
        assert!(root.join("capture-001").is_dir());
        assert_eq!(run()?, "capture-002");
        assert_eq!(run()?, "capture-002");
        fs::write(root.join("capture-002/stage.json"), "changed")?;
        assert!(run().is_err());
        assert!(!root.join("capture-003").exists());
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
