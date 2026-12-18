use anyhow::Result;
use rimescope_io::{load, verify_video};
use std::fs;
#[test]
fn relocated_bundle_and_invalid_references() -> Result<()> {
    let root = std::env::temp_dir().join(format!(
        "scope-bundle-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    fs::create_dir(&root)?;
    let d = root.join("source");
    let data = d.join("diagnostics");
    fs::create_dir_all(&data)?;
    let manifest = serde_json::json!({"version":1,"clock":"legacy-unspecified","frames":1,"gaussians":0,"candidates":0,"media":{"path":"../video","size":3,"sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"}});
    fs::write(d.join("manifest.json"), manifest.to_string())?;
    fs::write(
        data.join("quality.csv"),
        "frame,selection,normal_x,normal_y,normal_z,seam,support,detail_weight,motion_px,candidate_count,luma_change\n19,,,,,,,,,0,\n",
    )?;
    fs::write(data.join("exposure.csv"), "frame,eye0_frame,eye1_frame\n")?;
    fs::write(
        data.join("seam.csv"),
        "frame,candidate_index,source_frame,eye,weight\n",
    )?;
    let moved = root.join("moved");
    fs::rename(d, &moved)?;
    let s = load(&moved)?;
    assert_eq!(s.frames[0].index, 19);
    assert!(s.frames[0].timing.is_none() && s.gaussians.is_none() && s.frames[0].views.is_empty());
    assert_eq!(s.clock, "legacy-unspecified");
    assert!(verify_video(&moved, &root).is_err());
    fs::write(root.join("video"), b"abc")?;
    assert!(verify_video(&moved, &root).is_ok());
    assert!(verify_video(&moved, &moved).is_err());
    fs::write(root.join("video"), b"xyz")?;
    assert!(verify_video(&moved, &root).is_err());
    let mut m = manifest;
    m["version"] = serde_json::json!(999);
    fs::write(moved.join("manifest.json"), m.to_string())?;
    assert!(load(&moved).is_err());
    fs::remove_dir_all(root)?;
    Ok(())
}
