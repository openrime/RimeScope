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

#[path = "depth.rs"]
pub mod depth;
#[path = "panorama.rs"]
pub mod panorama;
#[path = "stages.rs"]
pub mod stages;
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Provider {
    Panorama,
    Depth,
    Colmap,
    Brush,
    Stella,
}
pub const REGISTRY: [(Provider, &str); 5] = [
    (Provider::Panorama, "Panorama · external"),
    (Provider::Depth, "Depth · external"),
    (Provider::Stella, "stella_vslam · monocular"),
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
    pub camera: String,
    pub gpu: bool,
    pub params: String,
    pub timeout: u64,
}
pub fn digest(path: &Path) -> Result<String> {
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
// Keep the handle in the caller. Windows closes the whole process tree on
// cancellation, timeout or abrupt host exit, including nested training tools.
#[cfg(windows)]
mod child_job {
    use anyhow::{Context, Result};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::*;
    pub fn new() -> Result<OwnedHandle> {
        // SAFETY: null attributes and name create an unnamed non-inheritable job.
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw.is_null() {
            return Err(std::io::Error::last_os_error()).context("create runner job");
        }
        // SAFETY: the successful CreateJobObjectW call transferred a new handle to us.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the structure and size correspond to the requested information class.
        if unsafe {
            SetInformationJobObject(
                raw,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&info) as u32,
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error()).context("configure runner job");
        }
        Ok(handle)
    }
    pub fn attach(job: &OwnedHandle, child: &mut std::process::Child) -> Result<()> {
        // SAFETY: both owners remain alive throughout the call.
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
            let error = std::io::Error::last_os_error();
            if child.try_wait()?.is_some() {
                return Ok(());
            }
            let _ = child.kill();
            child.wait()?;
            return Err(error).context("isolate provider subprocesses");
        }
        Ok(())
    }
}
fn execute(
    cmd: &mut Command,
    dir: &Path,
    timeout: u64,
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
    let started = Instant::now();
    #[cfg(windows)]
    let job = child_job::new()?;
    let mut child = cmd
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out)
        .spawn()?;
    #[cfg(windows)]
    child_job::attach(&job, &mut child)?;
    let mut buf = [0; 8192];
    loop {
        if stop.load(Ordering::Acquire) || started.elapsed().as_secs() >= timeout {
            #[cfg(windows)]
            drop(job);
            #[cfg(unix)]
            let _ = Command::new("/bin/kill")
                .args(["-KILL", "--", &format!("-{}", child.id())])
                .status();
            let _ = child.kill();
            child.wait()?;
            anyhow::bail!(if stop.load(Ordering::Acquire) {
                "cancelled"
            } else {
                "timeout"
            });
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
        ensure!(
            matches!(
                self.camera.as_str(),
                "PINHOLE" | "OPENCV_FISHEYE" | "SIMPLE_RADIAL"
            ) && (1..=86400).contains(&self.timeout),
            "camera or timeout"
        );
        if !self.params.is_empty() {
            let values = self
                .params
                .split(',')
                .map(str::parse::<f64>)
                .collect::<Result<Vec<_>, _>>()?;
            ensure!(
                values.len()
                    == if self.camera == "OPENCV_FISHEYE" {
                        8
                    } else {
                        4
                    }
                    && values.iter().all(|v| v.is_finite())
                    && values[0] > 0.
                    && (self.camera == "SIMPLE_RADIAL" || values[1] > 0.),
                "invalid calibration"
            );
        }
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
        let mut report = json!({"version":1,"images":files.len(),"input_sha256":format!("{:x}",h.finalize()),"params":self.params,"camera":self.camera,"gpu":self.gpu,"timeout_s":self.timeout,"quality":self.quality,"steps":self.steps,"resolution":self.resolution,"colmap_sha256":digest(&colmap)?,"brush_sha256":brush.as_ref().map(|p|digest(p)).transpose()?});
        fs::write(
            root.join("inputs.json"),
            serde_json::to_vec_pretty(&report)?,
        )?;
        let task = (|| -> Result<PathBuf> {
            let start = Instant::now();
            let mut command = Command::new(colmap);
            command.arg("automatic_reconstructor");
            if !self.params.is_empty() {
                command.arg("--camera_params").arg(&self.params);
            }
            execute(
                command.args([
                    "--workspace_path",
                    ".",
                    "--image_path",
                    "images",
                    "--data_type",
                    "video",
                    "--camera_model",
                    &self.camera,
                    "--single_camera",
                    "1",
                    "--dense",
                    "0",
                    "--use_gpu",
                    if self.gpu { "1" } else { "0" },
                    "--quality",
                    &self.quality,
                ]),
                &root,
                self.timeout,
                stop,
                &mut notify,
            )?;
            let sparse = root.join("sparse/0");
            ensure!(
                sparse.is_dir(),
                "COLMAP produced no sparse model. Check matches and intrinsics in run.log"
            );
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
                    self.timeout,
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
        })();
        if let Err(e) = &task {
            let _ = fs::write(root.join("failure.txt"), e.to_string());
        }
        task
    }
}
#[test]
fn cancelled_work_does_not_launch() {
    let stop = AtomicBool::new(true);
    let mut cmd = Command::new("unused");
    assert!(
        execute(&mut cmd, Path::new("."), 60, &stop, &mut |_| {})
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
        .env("RIMESCOPE_TEST_CHILD", "tree");
    let mut running = false;
    let outcome = execute(&mut cmd, &dir, 60, &stop, &mut |s| {
        if s.contains("child_ready") {
            running = true;
            stop.store(true, Ordering::Release);
        }
    });
    std::thread::sleep(Duration::from_millis(850));
    ensure!(
        !dir.join("late-write").exists(),
        "descendant survived cancellation"
    );
    fs::remove_file(dir.join("run.log"))?;
    fs::remove_dir(dir)?;
    ensure!(
        running && outcome.is_err_and(|e| e.to_string() == "cancelled"),
        "worker never cancelled"
    );
    Ok(())
}
#[test]
fn sleeping_child() -> Result<()> {
    match std::env::var("RIMESCOPE_TEST_CHILD").as_deref() {
        Ok("tree") => {
            let mut child = Command::new(std::env::current_exe()?)
                .args(["--exact", "runner::sleeping_child", "--nocapture"])
                .env("RIMESCOPE_TEST_CHILD", "leaf")
                .spawn()?;
            child.wait()?;
        }
        Ok("leaf") => {
            eprintln!("child_ready");
            std::thread::sleep(Duration::from_millis(650));
            fs::write("late-write", "unexpected")?;
        }
        Ok("1") => std::thread::sleep(Duration::from_secs(10)),
        _ => {}
    }
    Ok(())
}
/// Single optical centre only. The user supplies the calibrated YAML and executable.
/// Keep vocabulary and native SLAM dependencies out of the host process.
pub fn stella(
    files: [PathBuf; 4],
    timeout: u64,
    stop: &AtomicBool,
    mut log: impl FnMut(String),
) -> Result<PathBuf> {
    let [exe, movie, config, output] = files;
    let exe = validate_bin(&exe)?;
    let movie = movie.canonicalize()?;
    let config = config.canonicalize()?;
    ensure!(
        movie.is_file() && config.is_file() && (1..=86400).contains(&timeout),
        "need video, YAML and timeout"
    );
    let streams = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v",
            "-show_entries",
            "stream=index,nb_frames",
            "-of",
            "csv=p=0",
        ])
        .arg(&movie)
        .output()?;
    ensure!(
        streams.status.success()
            && String::from_utf8_lossy(&streams.stdout)
                .lines()
                .filter(|s| !s.trim().is_empty())
                .count()
                == 1,
        "provide one calibrated video stream or an ERP"
    );
    fs::create_dir(&output)?;
    let root = std::path::absolute(output)?;
    let frame_count = std::str::from_utf8(&streams.stdout)?
        .trim()
        .split(',')
        .nth(1)
        .and_then(|n| n.parse::<u64>().ok())
        .filter(|n| *n > 0);
    let mut meta = json!({"version":1,"frames":frame_count,"provider":"stella_vslam","time_origin":"video_start","input_sha256":digest(&movie)?,"config_sha256":digest(&config)?,"exe_sha256":digest(&exe)?,"timeout_s":timeout});
    fs::write(root.join("inputs.json"), serde_json::to_vec_pretty(&meta)?)?;
    let start = Instant::now();
    let result = (|| -> Result<PathBuf> {
        execute(
            Command::new(exe)
                .arg("-m")
                .arg(&movie)
                .arg("-c")
                .arg(config)
                .args([
                    "--start-timestamp",
                    "0",
                    "--without-vocab",
                    "--viewer",
                    "none",
                    "--auto-term",
                    "--no-sleep",
                    "--eval-log-dir",
                    ".",
                    "--map-db-out",
                    "map.msg",
                ]),
            &root,
            timeout,
            stop,
            &mut log,
        )?;
        let pose = root.join("frame_trajectory.txt");
        let pts = crate::trajectory(&pose)?;
        ensure!(pts.len() > 1, "insufficient TUM poses");
        let map = root.join("map.msg");
        ensure!(
            map.metadata()?.len() <= 268435456,
            "map exceeds import limit"
        );
        let points = landmarks(&fs::read(map)?)?;
        fs::copy(pose, root.join("trajectory.tum"))?;
        let mut ply = io::BufWriter::new(File::create(root.join("points.ply"))?);
        use std::io::Write;
        writeln!(
            ply,
            "ply\nformat ascii 1.0\nelement vertex {}\nproperty double x\nproperty double y\nproperty double z\nend_header",
            points.len()
        )?;
        for [x, y, z] in &points {
            writeln!(ply, "{x} {y} {z}")?;
        }
        ply.flush()?;
        meta["poses"] = json!(pts.len());
        meta["first_pose_ns"] = json!(pts[0].ns);
        meta["last_pose_ns"] = json!(pts[pts.len() - 1].ns);
        meta["pose_fraction"] = json!(frame_count.map(|n| pts.len() as f64 / n as f64));
        log(format!(
            "{} poses / {} input frames, {} map points",
            pts.len(),
            frame_count.map_or_else(|| "unknown".into(), |n| n.to_string()),
            points.len()
        ));
        meta["points"] = json!(points.len());
        meta["seconds"] = json!(start.elapsed().as_secs_f64());
        meta["artifact"] = json!("trajectory.tum");
        fs::write(root.join("run.json"), serde_json::to_vec_pretty(&meta)?)?;
        Ok(root.clone())
    })();
    if let Err(e) = &result {
        let _ = fs::write(root.join("failure.txt"), e.to_string());
    }
    result
}
fn landmarks(bytes: &[u8]) -> Result<Vec<[f64; 3]>> {
    let value: serde_json::Value = rmp_serde::from_slice(bytes)?;
    let data = value["landmarks"]
        .as_object()
        .context("expected MessagePack landmarks")?;
    ensure!(!data.is_empty(), "empty landmark map");
    let mut points = vec![];
    for p in data.values() {
        let v: [f64; 3] = serde_json::from_value(p["pos_w"].clone())?;
        ensure!(
            v.iter()
                .all(|v| v.is_finite() && v.abs() <= f32::MAX as f64),
            "invalid position"
        );
        points.push(v);
    }
    Ok(points)
}
#[test]
fn messagepack_positions() -> Result<()> {
    let b = rmp_serde::to_vec_named(&json!({"landmarks":{"9":{"pos_w":[1.,2.,3.]}}}))?;
    assert_eq!(landmarks(&b)?, vec![[1., 2., 3.]]);
    assert!(landmarks(&b[..3]).is_err());
    Ok(())
}
#[test]
fn timeout_child() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("scope-timeout-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.args(["--exact", "runner::sleeping_child", "--nocapture"])
        .env("RIMESCOPE_TEST_CHILD", "1");
    let r = execute(&mut cmd, &dir, 1, &AtomicBool::new(false), &mut |_| {});
    fs::remove_file(dir.join("run.log"))?;
    fs::remove_dir(dir)?;
    assert!(r.is_err_and(|e| e.to_string() == "timeout"));
    Ok(())
}
