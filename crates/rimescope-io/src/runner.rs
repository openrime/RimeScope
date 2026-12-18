//! Local, typed process adapters. Never interpret an executable or shell command from a bundle.
use anyhow::{Context, Result, ensure};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Provider {
    Colmap,
    Brush,
}
pub const REGISTRY: [(Provider, &str); 2] = [
    (Provider::Colmap, "COLMAP · sparse SfM"),
    (Provider::Brush, "Brush · Gaussian training"),
];
#[derive(Clone)]
pub struct Job {
    pub images: PathBuf,
    pub output: PathBuf,
    pub colmap: PathBuf,
    pub brush: Option<PathBuf>,
    pub steps: u32,
    pub resolution: u32,
    pub quality: String,
}
fn digest(path: &Path) -> Result<String> {
    let mut h = Sha256::new();
    io::copy(&mut File::open(path)?, &mut h)?;
    Ok(format!("{:x}", h.finalize()))
}
fn validate_bin(p: &Path) -> Result<PathBuf> {
    ensure!(p.is_file(), "Choose a local executable: {}", p.display());
    #[cfg(windows)]
    ensure!(
        p.extension().is_some_and(|s| s.eq_ignore_ascii_case("exe")),
        "only native executables are supported"
    );
    Ok(fs::canonicalize(p)?)
}
fn execute(
    cmd: &mut Command,
    dir: &Path,
    stop: &AtomicBool,
    notify: &mut impl FnMut(String),
) -> Result<()> {
    ensure!(!stop.load(Ordering::Acquire), "cancelled");
    let path = dir.join("run.log");
    let out = File::options().append(true).create(true).open(&path)?;
    let mut reader = File::open(path)?;
    io::Seek::seek(&mut reader, io::SeekFrom::End(0))?;
    notify(format!("Running {cmd:?}"));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out)
        .spawn()?;
    let mut buf = [0; 8192];
    loop {
        if stop.load(Ordering::Acquire) {
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                let _ = Command::new(
                    PathBuf::from(
                        std::env::var_os("SystemRoot").unwrap_or_else(|| "C:/Windows".into()),
                    )
                    .join("System32/taskkill.exe"),
                )
                .args(["/PID", &child.id().to_string(), "/T", "/F"])
                .creation_flags(0x08000000)
                .output();
            }
            #[cfg(unix)]
            let _ = Command::new("/bin/kill")
                .args(["-KILL", "--", &format!("-{}", child.id())])
                .status();
            let _ = child.kill();
            child.wait()?;
            anyhow::bail!("cancelled");
        }
        let status = child.try_wait()?;
        if let Ok(n) = reader.read(&mut buf)
            && n > 0
        {
            notify(String::from_utf8_lossy(&buf[..n]).into_owned());
            continue;
        }
        if let Some(s) = status {
            ensure!(s.success(), "process failed ({s}), see run.log");
            break;
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    Ok(())
}
impl Job {
    pub fn run(&self, stop: &AtomicBool, mut notify: impl FnMut(String)) -> Result<PathBuf> {
        ensure!(
            matches!(self.quality.as_str(), "low" | "medium" | "high")
                && (1..=1_000_000).contains(&self.steps)
                && (128..=8192).contains(&self.resolution),
            "invalid settings"
        );
        let colmap = validate_bin(&self.colmap)?;
        let brush = self.brush.as_deref().map(validate_bin).transpose()?;
        let mut files = vec![];
        for entry in fs::read_dir(&self.images)? {
            let entry = entry?;
            if entry.file_type()?.is_file()
                && entry.path().extension().is_some_and(|s| {
                    ["jpg", "jpeg", "png"]
                        .iter()
                        .any(|v| s.eq_ignore_ascii_case(v))
                })
            {
                files.push(entry.path());
            }
        }
        files.sort();
        ensure!(files.len() >= 3, "select at least three images");
        fs::create_dir(&self.output).context("new run directory required")?;
        let root = std::path::absolute(&self.output)?;
        let images = root.join("images");
        fs::create_dir(&images)?;
        let mut h = Sha256::new();
        for p in &files {
            ensure!(!stop.load(Ordering::Acquire), "cancelled");
            let name = p
                .file_name()
                .and_then(|v| v.to_str())
                .context("invalid filename")?;
            let dst = images.join(name);
            fs::copy(p, &dst)?;
            h.update((name.len() as u64).to_le_bytes());
            h.update(name.as_bytes());
            h.update(digest(&dst)?);
        }
        let mut report = json!({"version":1,"images":files.len(),"input_sha256":format!("{:x}",h.finalize()),"quality":self.quality,"steps":self.steps,"resolution":self.resolution,"colmap_sha256":digest(&colmap)?,"brush_sha256":brush.as_ref().map(|p|digest(p)).transpose()?});
        fs::write(
            root.join("inputs.json"),
            serde_json::to_vec_pretty(&report)?,
        )?;
        let start = Instant::now();
        execute(
            Command::new(colmap).args([
                "automatic_reconstructor",
                "--workspace_path",
                ".",
                "--image_path",
                "images",
                "--data_type",
                "video",
                "--camera_model",
                "PINHOLE",
                "--single_camera",
                "1",
                "--dense",
                "0",
                "--use_gpu",
                "0",
                "--quality",
                &self.quality,
            ]),
            &root,
            stop,
            &mut notify,
        )?;
        let sparse = root.join("sparse/0");
        let scene = crate::load(&sparse)?;
        ensure!(
            !scene.cameras.is_empty() && !scene.landmarks.is_empty(),
            "no reconstruction"
        );
        report["registered"] = json!(scene.cameras.len());
        report["points"] = json!(scene.landmarks.len());
        report["sfm_ms"] = json!(start.elapsed().as_millis());
        notify(format!(
            "Registered {} cameras · {} points",
            scene.cameras.len(),
            scene.landmarks.len()
        ));
        let artifact = if let Some(exe) = brush {
            let start = Instant::now();
            execute(
                Command::new(exe)
                    .arg(".")
                    .args([
                        "--total-steps",
                        &self.steps.to_string(),
                        "--export-every",
                        &self.steps.to_string(),
                        "--max-resolution",
                        &self.resolution.to_string(),
                        "--export-path",
                    ])
                    .arg(&root)
                    .args(["--export-name", "model.ply"]),
                &root,
                stop,
                &mut notify,
            )?;
            let model = root.join("model.ply");
            ensure!(
                crate::load(&model)?.gaussians.is_some(),
                "expected Gaussian PLY"
            );
            report["training_ms"] = json!(start.elapsed().as_millis());
            report["model_sha256"] = json!(digest(&model)?);
            model
        } else {
            sparse
        };
        report["artifact"] = json!(artifact.strip_prefix(&root)?);
        fs::write(root.join("run.json"), serde_json::to_vec_pretty(&report)?)?;
        notify(report.to_string());
        Ok(artifact)
    }
}
#[test]
fn cancelled_work_does_not_launch() {
    let stop = AtomicBool::new(true);
    let mut cmd = Command::new("unused");
    assert!(
        execute(&mut cmd, Path::new("."), &stop, &mut |_| {})
            .is_err_and(|e| e.to_string() == "cancelled")
    );
}
/// Side-by-side inspection only. Independent SfM coordinates need not agree.
pub fn compare_runs(paths: [&Path; 2]) -> Result<[String; 2]> {
    let mut labels = [String::new(), String::new()];
    let mut source = None;
    for (i, path) in paths.iter().enumerate() {
        let r: serde_json::Value = serde_json::from_reader(File::open(path.join("run.json"))?)?;
        let hash = r["input_sha256"].as_str().context("missing input digest")?;
        ensure!(
            hash.len() == 64
                && hash.bytes().all(|x| x.is_ascii_hexdigit())
                && source.as_deref().is_none_or(|s| s == hash),
            "unmatched source images"
        );
        source = Some(hash.to_owned());
        let actual = digest(&path.join("model.ply"))?;
        ensure!(
            r["version"] == 1 && r["model_sha256"] == actual,
            "invalid model or run"
        );
        labels[i] = format!(
            "{} steps · {} px · {} views · {}",
            r["steps"],
            r["resolution"],
            r["registered"],
            &actual[..10]
        );
    }
    Ok(labels)
}

#[test]
fn cancel_running_process() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("scope-cancel-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let stop = AtomicBool::new(false);
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.args(["--exact", "runner::sleeping_child", "--nocapture"])
        .env("RIMESCOPE_TEST_CHILD", "1");
    let mut running = false;
    let outcome = execute(&mut cmd, &dir, &stop, &mut |s| {
        if s.contains("child_ready") {
            running = true;
            stop.store(true, Ordering::Release);
        }
    });
    fs::remove_file(dir.join("run.log"))?;
    fs::remove_dir(dir)?;
    ensure!(
        running && outcome.is_err_and(|e| e.to_string() == "cancelled"),
        "worker never cancelled"
    );
    Ok(())
}
#[test]
fn sleeping_child() {
    if std::env::var_os("RIMESCOPE_TEST_CHILD").is_some() {
        eprintln!("child_ready");
        std::thread::sleep(Duration::from_secs(10));
    }
}
