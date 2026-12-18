use anyhow::{Context, Result, ensure};
use rimescope_core::{
    Scene,
    signals::{Q, Signals, sample},
};
use std::{fs, path::Path};
fn check(q: Q) -> Result<Q> {
    ensure!(
        (q.iter().map(|v| v * v).sum::<f64>() - 1.).abs() < 1e-5,
        "nonunit quaternion"
    );
    Ok(q)
}
pub fn replay(root: &Path, s: &Scene) -> Result<Signals> {
    let root = root.canonicalize()?;
    let read = |p: &str, limit: u64| -> Result<Vec<u8>> {
        let f = root.join("replay").join(p).canonicalize()?;
        ensure!(
            f.starts_with(&root) && f.is_file() && fs::metadata(&f)?.len() <= limit,
            "invalid replay asset {p}"
        );
        Ok(fs::read(f)?)
    };
    let mut j: serde_json::Value = serde_json::from_slice(&read("sensors.json", 32 << 20)?)?;
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("manifest.json"))?)?;
    ensure!(
        j["version"] == 1
            && j["source"].is_string()
            && j["source"] == manifest["result"]["source"]
            && s.clock == "panorama-pts-end-v1",
        "source or clock mismatch"
    );
    let gps: Vec<rimescope_core::gps::Fix> = if j.get("gps_arrivals").is_some() {
        serde_json::from_value(j["gps_arrivals"].take())?
    } else {
        vec![]
    };
    ensure!(
        gps.len() <= s.frames.len()
            && gps
                .windows(2)
                .all(|w| w[0].0 < w[1].0 && (w[0].4, w[0].5) != (w[1].4, w[1].5))
            && gps.iter().all(|r| s.frames.iter().any(|f| f.index == r.0)),
        "invalid GPS arrival frame sequence"
    );
    let mut v = Signals {
        gps,
        frames: vec![],
        current: serde_json::from_value(j["current_wxyz"].take())?,
        imu: serde_json::from_value(j["gyro_dps_accel_mps2"].take())?,
        images: vec![],
    };
    let rows = j["frames"].as_array().context("frame data")?;
    ensure!(
        rows.len() == s.frames.len() && (1..=180).contains(&rows.len()),
        "frame count mismatch"
    );
    ensure!(
        !v.imu.is_empty()
            && v.imu.windows(2).all(|a| a[0].0 < a[1].0)
            && v.current.windows(2).all(|a| a[0].0 < a[1].0),
        "unordered sensors"
    );
    for &(_, q) in &v.current {
        check(q)?;
    }
    let mut bytes = 0;
    for (i, (r, f)) in rows.iter().zip(&s.frames).enumerate() {
        let clock = f.timing.context("missing frame times")?;
        ensure!(
            r["frame"] == f.index && sample(&v.current, clock[3]).is_some(),
            "invalid frame or missing pose at {}",
            f.index
        );
        let exposure = r["exposure_ms"].as_f64().context("missing exposure")?;
        ensure!(exposure > 0., "invalid exposure");
        v.frames.push((
            f.index,
            check(serde_json::from_value(r["target_wxyz"].clone())?)?,
            exposure,
        ));
        let mut images = [vec![], vec![], vec![]];
        for (k, name) in ["front", "rear", "erp"].iter().enumerate() {
            let jpeg = read(&format!("{name}/{i:04}.jpg"), 4 << 20)?;
            bytes += jpeg.len();
            ensure!(
                bytes <= 512 << 20 && jpeg.starts_with(&[255, 216]) && jpeg.ends_with(&[255, 217]),
                "invalid JPEG or preview budget exceeded"
            );
            images[k] = jpeg;
        }
        v.images.push(images);
    }
    eprintln!(
        "matched {} frames, {} IMU, {} orientations, {} JPEG bytes",
        rows.len(),
        v.imu.len(),
        v.current.len(),
        bytes
    );
    Ok(v)
}
