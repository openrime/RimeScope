//! Protocol for user-selected depth tools. Only local, explicit launches.
use super::{digest, execute, validate_bin};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};
pub struct Layer {
    pub size: [usize; 2],
    pub rgb: Vec<u8>,
    pub values: Vec<f32>,
    pub info: String,
}
fn checked_json(path: &Path) -> Result<Value> {
    ensure!(
        path.metadata()?.len() <= 1024 * 1024,
        "Depth metadata too large"
    );
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
fn shape(v: &Value) -> Result<[usize; 2]> {
    let dim = |k: &str| {
        v[k].as_u64()
            .filter(|n| (1..=8192).contains(n))
            .context("Invalid dimensions")
    };
    let (w, h) = (dim("width")?, dim("height")?);
    ensure!(
        w * h <= 16_777_216
            && v["version"] == 1
            && v["source"]
                .as_str()
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            && v["frame"].is_i64()
            && v["pts_us"].is_i64(),
        "Invalid frame or source"
    );
    Ok([w as usize, h as usize])
}
pub fn read(root: &Path) -> Result<Layer> {
    let m = checked_json(&root.join("depth.json"))?;
    let record = checked_json(&root.join("inputs.json"))?;
    let size = shape(&m)?;
    for k in [
        "request_sha256",
        "source",
        "width",
        "height",
        "frame",
        "pts_us",
    ] {
        ensure!(m[k] == record[k], "Depth identity mismatch: {k}");
    }
    let unit = m["unit"].as_str().context("missing units")?;
    ensure!(
        matches!(unit, "relative" | "m" | "inverse"),
        "unknown units"
    );
    let n = size[0] * size[1];
    let read = |name: &str, len: usize, key: &str| -> Result<Vec<u8>> {
        let p = root.join(name);
        ensure!(
            p.metadata()?.len() == len as u64 && digest(&p)? == m[key],
            "Invalid length or SHA-256 for {name}"
        );
        Ok(fs::read(p)?)
    };
    let rgb = read("frame.rgb", 3 * n, "rgb_sha256")?;
    let buf = read("depth.f32", 4 * n, "depth_sha256")?;
    let values: Vec<_> = buf
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&b| f32::from_le_bytes(b))
        .collect();
    ensure!(
        values.iter().all(|x| x.is_finite() && *x > 0.),
        "Invalid depth values"
    );
    let model = m["model"]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("missing model")?;
    Ok(Layer {
        size,
        rgb,
        values,
        info: format!(
            "{model} · frame {} · {} us · {unit}",
            m["frame"], m["pts_us"]
        ),
    })
}
pub fn run(
    exe: &Path,
    request: &Path,
    output: &Path,
    timeout: u64,
    stop: &AtomicBool,
    mut notify: impl FnMut(String),
) -> Result<PathBuf> {
    let exe = validate_bin(exe)?;
    let request = request.canonicalize()?;
    let r = checked_json(&request)?;
    shape(&r)?;
    ensure!((1..=86400).contains(&timeout), "invalid timeout");
    let meta = json!({"provider":"depth","version":1,"request_sha256":digest(&request)?,"exe_sha256":digest(&exe)?,"source":r["source"],"frame":r["frame"],"pts_us":r["pts_us"],"width":r["width"],"height":r["height"]});
    fs::create_dir(output)?;
    let root = std::path::absolute(output)?;
    let work = (|| -> Result<()> {
        fs::write(root.join("inputs.json"), serde_json::to_vec_pretty(&meta)?)?;
        execute(
            std::process::Command::new(exe)
                .arg("--depth-request")
                .arg(&request),
            &root,
            timeout,
            stop,
            &mut notify,
        )?;
        ensure!(
            digest(&request)? == meta["request_sha256"],
            "request changed during execution"
        );
        let layer = read(&root)?;
        notify(layer.info);
        let mut complete = meta;
        complete["artifact"] = json!("depth.json");
        fs::write(root.join("run.json"), serde_json::to_vec_pretty(&complete)?)?;
        Ok(())
    })();
    if let Err(e) = &work {
        let _ = fs::write(root.join("failure.txt"), format!("{e:#}"));
    }
    work?;
    Ok(root)
}
#[test]
fn reject_wrong_depth_identity_and_pixels() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("depth-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let p = dir.join("depth.f32");
    let rgb = dir.join("frame.rgb");
    fs::write(&p, 1f32.to_le_bytes())?;
    fs::write(&rgb, [0u8; 3])?;
    let mut m = json!({"source":"a".repeat(64),"version":1,"width":1,"height":1,"pts_us":123,"frame":7,"unit":"relative","model":"test","request_sha256":"b".repeat(64),"rgb_sha256":digest(&rgb)?,"depth_sha256":digest(&p)?});
    fs::write(dir.join("inputs.json"), m.to_string())?;
    let save = |v: &Value| fs::write(dir.join("depth.json"), v.to_string());
    save(&m)?;
    assert_eq!(read(&dir)?.values, [1.]);
    for key in ["pts_us", "frame", "width"] {
        let mut v = m.clone();
        v[key] = json!(2);
        save(&v)?;
        assert!(read(&dir).is_err());
    }
    fs::write(&p, f32::NAN.to_le_bytes())?;
    m["depth_sha256"] = json!(digest(&p)?);
    save(&m)?;
    assert!(read(&dir).is_err());
    fs::remove_dir_all(dir)?;
    Ok(())
}

// Opt-in hardware test. Keep the provider, input data and diagnostics outside the repository.
#[test]
#[ignore = "requires an external depth provider with streamed progress and a local request"]
fn cancel_after_depth_progress() -> Result<()> {
    use std::sync::atomic::Ordering;
    let exe = std::env::var("RIMESCOPE_DEPTH_EXE")?;
    let request = std::env::var("RIMESCOPE_DEPTH_REQUEST")?;
    let output = PathBuf::from(std::env::var("RIMESCOPE_DEPTH_NEW_OUTPUT")?);
    let stop = AtomicBool::new(false);
    let result = run(
        Path::new(&exe),
        Path::new(&request),
        &output,
        120,
        &stop,
        |line| {
            if !line.starts_with("Running ") {
                eprintln!("Cancelling at provider output: {line}");
                stop.store(true, Ordering::Release);
            }
        },
    );
    ensure!(
        stop.load(Ordering::Acquire) && result.is_err_and(|e| e.to_string() == "cancelled"),
        "expected cancellation after provider output"
    );
    ensure!(
        !output.join("run.json").exists()
            && fs::read_to_string(output.join("failure.txt"))? == "cancelled",
        "cancelled work must not be published"
    );
    Ok(())
}
