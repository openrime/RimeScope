//! Index only immediate child folders. Never execute an artifact or a manifest command.
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{io::Read, path::Path};
fn failure(path: &Path) -> Option<String> {
    let mut data = Vec::new();
    std::fs::File::open(path.join("failure.txt"))
        .ok()?
        .take(4096)
        .read_to_end(&mut data)
        .ok()?;
    Some(String::from_utf8_lossy(&data).chars().take(240).collect())
}
pub fn entry(path: &Path) -> Result<Value> {
    let name = path.file_name().and_then(|v| v.to_str()).unwrap_or("?");
    for (file, kind) in [
        ("run.json", "runner"),
        ("manifest.json", "bundle"),
        ("inputs.json", "incomplete"),
        ("scores.json", "training"),
        ("result.json", "render"),
    ] {
        let f = path.join(file);
        if !f.is_file() {
            continue;
        }
        ensure!(f.metadata()?.len() < 16 * 1024 * 1024, "oversized record");
        let r: Value = serde_json::from_reader(std::fs::File::open(f)?)?;
        ensure!(r.is_object(), "invalid record");
        let get = |key: &str| r.get(key).unwrap_or(&r["result"][key]);
        let source = r
            .get("input_sha256")
            .or_else(|| r.get("source"))
            .unwrap_or(&r["result"]["source"]);
        let rate = r["images"]
            .as_f64()
            .filter(|n| *n > 0.)
            .and_then(|n| r["registered"].as_f64().map(|v| v / n));
        let failure = failure(path);
        let kind = match kind {
            _ if failure.is_some() => "failed",
            "runner" if r["provider"] == "depth" => "depth",
            "runner" if r["provider"] == "stella_vslam" => "trajectory",
            "runner" if r["artifact"] != "model.ply" => "sfm",
            "bundle" if r["kind"] == "slam" => "capture",
            "bundle" if r["media"].is_null() || r["result"]["map_sha256"].is_null() => "metadata",
            other => other,
        };
        return Ok(
            json!({"name":name,"kind":kind,"source":source,"version":r["version"],"clock":r["clock"],"frames":r["frames"],"poses":r["poses"],"pose_fraction":r["pose_fraction"],"points":r["points"],"model":r.get("model_sha256").unwrap_or(get("map_sha256")),"steps":get("steps"),"resolution":r.get("resolution").unwrap_or(&r["size"]),"quality":r["quality"],"camera":r["camera"],"gpu":r["gpu"],"registration":rate,"sfm_ms":r["sfm_ms"],"training_ms":r["training_ms"],"seconds":r.get("training_seconds").unwrap_or(&r["seconds"]),"psnr":r["psnr"],"failure":failure}),
        );
    }
    if let Some(reason) = failure(path) {
        return Ok(json!({"name":name,"kind":"failed","failure":reason}));
    }
    anyhow::bail!("no record")
}
pub fn index(root: &Path) -> Result<Vec<Value>> {
    let mut out = vec![];
    for d in std::fs::read_dir(root)? {
        let d = d?;
        if !d.file_type()?.is_dir() {
            continue;
        }
        match entry(&d.path()){
 Ok(row)=>out.push(row),
 Err(e) if e.to_string()!="no record"=>out.push(json!({"name":d.file_name().to_string_lossy(),"kind":"invalid","failure":e.to_string()})),
 _=>()
 }
    }
    out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(out)
}
pub fn compare(a: &Value, b: &Value) -> Result<&'static str> {
    let source = a["source"].as_str().unwrap_or_default();
    ensure!(
        source.len() == 64
            && source.bytes().all(|c| c.is_ascii_hexdigit())
            && a["source"] == b["source"],
        "different or unknown sources"
    );
    ensure!(a["kind"] == b["kind"], "different run types");
    match a["kind"].as_str() {
        Some("bundle") => {
            ensure!(
                a["clock"] == "panorama-pts-end-v1"
                    && a["clock"] == b["clock"]
                    && a["frames"].as_u64().is_some_and(|n| n > 0)
                    && a["frames"] == b["frames"],
                "incompatible frame counts or clocks"
            );
            Ok("compare")
        }
        Some("runner") => Ok("models"),
        _ => anyhow::bail!("select completed replayable runs"),
    }
}
#[test]
fn index_rejects_incompatible_sources() -> Result<()> {
    let a = json!({"kind":"runner","source":"b".repeat(64)});
    assert_eq!(compare(&a, &a)?, "models");
    assert!(compare(&a, &json!({"kind":"runner","source":"c".repeat(64)})).is_err());
    assert!(compare(&Value::Null, &Value::Null).is_err());
    let root = std::env::temp_dir().join(format!("scope-ledger-{}", std::process::id()));
    std::fs::create_dir(&root)?;
    for (file, record, expected) in [
        ("run.json", json!({"provider":"stella_vslam"}), "trajectory"),
        ("run.json", json!({"artifact":"sparse/0"}), "sfm"),
        ("manifest.json", json!({"kind":"slam"}), "capture"),
        ("manifest.json", json!({"version":1}), "metadata"),
    ] {
        let dir = root.join(expected);
        std::fs::create_dir(&dir)?;
        std::fs::write(dir.join(file), record.to_string())?;
        let row = entry(&dir)?;
        assert_eq!(row["kind"], expected);
        assert!(compare(&row, &row).is_err());
    }
    std::fs::write(root.join("failure.txt"), "camera rejected")?;
    assert_eq!(entry(&root)?["failure"], "camera rejected");
    std::fs::remove_dir_all(root)?;
    let b =
        json!({"source":"a".repeat(64),"kind":"bundle","clock":"panorama-pts-end-v1","frames":173});
    assert_eq!(compare(&b, &b)?, "compare");
    let mut c = b.clone();
    c["frames"] = json!(137);
    assert!(compare(&b, &c).is_err());
    Ok(())
}
