//! Index only immediate child folders. Never execute an artifact or a manifest command.
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::path::Path;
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
        let failure = if kind == "incomplete" {
            std::fs::read_to_string(path.join("failure.txt"))
                .ok()
                .map(|s| s.chars().take(240).collect::<String>())
        } else {
            None
        };
        return Ok(
            json!({"name":name,"kind":kind,"source":source,"version":r["version"],"model":r.get("model_sha256").unwrap_or(get("map_sha256")),"steps":get("steps"),"resolution":r.get("resolution").unwrap_or(&r["size"]),"quality":r["quality"],"camera":r["camera"],"gpu":r["gpu"],"registration":rate,"sfm_ms":r["sfm_ms"],"training_ms":r["training_ms"],"seconds":r.get("training_seconds").unwrap_or(&r["seconds"]),"psnr":r["psnr"],"failure":failure}),
        );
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
        Some("bundle") => Ok("compare"),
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
    Ok(())
}
