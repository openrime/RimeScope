mod cloud;
mod colmap;
pub mod footprint;
pub mod media;
mod slam;
pub mod timing;
use anyhow::{Context, Result, ensure};
use rimescope_core::{Frame, Pose, Scene};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, BufRead, BufReader},
    path::Path,
};

pub fn trajectory(file: &Path) -> Result<Vec<Pose>> {
    let mut poses = Vec::new();
    for line in BufReader::new(File::open(file)?).lines() {
        let l = line?;
        let mut cols = l.split_whitespace();
        let Some(time) = cols.next() else { continue };
        if time.starts_with('#') {
            continue;
        }
        let (sec, frac) = time.split_once('.').unwrap_or((time, ""));
        ensure!(
            frac.len() <= 32 && frac.bytes().all(|b| b.is_ascii_digit()),
            "invalid timestamp"
        );
        // TUM exporters can emit sub-nanosecond decimals. Keep epoch seconds exact.
        let nanos = format!("{:0<9}", &frac[..frac.len().min(9)]).parse::<i128>()?
            + i128::from(frac.as_bytes().get(9).is_some_and(|c| *c >= b'5'));
        let ns = i64::try_from(
            sec.parse::<i128>()?
                .checked_mul(1_000_000_000)
                .and_then(|s| s.checked_add(if time.starts_with('-') { -1 } else { 1 } * nanos))
                .context("invalid timestamp")?,
        )?;
        let v = cols.map(str::parse::<f64>).collect::<Result<Vec<_>, _>>()?;
        ensure!(
            v.len() == 7
                && v.iter().all(|x| x.is_finite())
                && poses.last().is_none_or(|p: &Pose| p.ns < ns),
            "invalid TUM pose or order"
        );
        let norm = v[3..].iter().map(|x| x * x).sum::<f64>().sqrt();
        ensure!(norm.is_finite() && norm > 1e-6, "invalid rotation");
        poses.push(Pose {
            ns,
            position: [v[0], v[1], v[2]],
            xyzw: std::array::from_fn(|i| v[3 + i] / norm),
        });
    }
    ensure!(!poses.is_empty(), "empty trajectory");
    Ok(poses)
}
fn rows(path: &Path, header: &str) -> Result<Vec<csv::StringRecord>> {
    let mut file = csv::Reader::from_path(path)?;
    ensure!(
        file.headers()?.iter().eq(header.split(',')),
        "wrong header in {}",
        path.display()
    );
    Ok(file.records().collect::<Result<_, _>>()?)
}
fn points(file: &Path) -> Result<Vec<[f64; 3]>> {
    let mut lines = BufReader::new(File::open(file)?).lines();
    let mut next = || -> Result<String> { Ok(lines.next().context("truncated points")??) };
    ensure!(
        next()? == "ply" && next()? == "format ascii 1.0",
        "expected ascii PLY"
    );
    let n = next()?
        .strip_prefix("element vertex ")
        .context("vertex count")?
        .parse::<usize>()?;
    for axis in ["x", "y", "z"] {
        ensure!(next()? == format!("property double {axis}"));
    }
    ensure!(next()? == "end_header");
    let mut out = Vec::new();
    for _ in 0..n {
        let xyz = next()?
            .split_whitespace()
            .map(str::parse::<f64>)
            .collect::<Result<Vec<_>, _>>()?;
        ensure!(xyz.len() == 3 && xyz.iter().all(|x| x.is_finite()));
        out.push([xyz[0], xyz[1], xyz[2]]);
    }
    Ok(out)
}

pub fn load(path: &Path) -> Result<Scene> {
    if (path.join("images.txt").is_file() || path.join("images.bin").is_file())
        && !path.join("manifest.json").exists()
    {
        return colmap::load(path);
    }
    let mut scene = Scene::default();
    if path.join("trajectory.tum").is_file()
        && path.join("points.ply").is_file()
        && path.join("run.json").is_file()
        && !path.join("manifest.json").exists()
    {
        scene.poses = trajectory(&path.join("trajectory.tum"))?;
        scene.landmarks = points(&path.join("points.ply"))?;
        return Ok(scene);
    }
    if path.is_file() {
        match path.extension().and_then(|s| s.to_str()) {
            Some("tum") => scene.poses = trajectory(path)?,
            Some("ply") => return cloud::load(path),
            _ => anyhow::bail!("expected bundle directory, Gaussian PLY or TUM"),
        }
        return Ok(scene);
    }
    let meta: serde_json::Value = serde_json::from_reader(File::open(path.join("manifest.json"))?)?;
    ensure!(meta["version"] == 1, "unsupported bundle version");
    scene.clock = meta["clock"].as_str().context("missing clock")?.to_owned();
    if meta["kind"] == "slam" {
        return slam::read(path, &meta, scene);
    }
    let mut frames = BTreeMap::new();
    let mut expected = BTreeMap::new();
    for row in rows(
        &path.join("diagnostics/quality.csv"),
        "frame,selection,normal_x,normal_y,normal_z,seam,support,detail_weight,motion_px,candidate_count,luma_change",
    )? {
        let index = row[0].parse::<i64>()?;
        let mut metrics = Vec::new();
        for (i, key) in [
            (5, "seam"),
            (6, "support"),
            (7, "detail_weight"),
            (8, "motion_px"),
            (10, "luma_change"),
        ] {
            if !row[i].is_empty() {
                let v = row[i].parse::<f64>()?;
                ensure!(v.is_finite());
                metrics.push((key.to_owned(), v));
            }
        }
        if !row[9].is_empty() {
            expected.insert(index, row[9].parse::<usize>()?);
        }
        ensure!(
            frames
                .insert(
                    index,
                    Frame {
                        index,
                        timing: None,
                        pair: None,
                        views: vec![],
                        metrics
                    }
                )
                .is_none(),
            "duplicate frame"
        );
    }
    ensure!(
        !frames.is_empty() && meta["frames"] == frames.len(),
        "frame count mismatch"
    );
    for row in rows(
        &path.join("diagnostics/exposure.csv"),
        "frame,eye0_frame,eye1_frame",
    )? {
        let frame = frames
            .get_mut(&row[0].parse::<i64>()?)
            .context("unknown exposure")?;
        ensure!(
            frame
                .pair
                .replace([row[1].parse()?, row[2].parse()?])
                .is_none(),
            "duplicate pair"
        );
    }
    let mut count = 0usize;
    for row in rows(
        &path.join("diagnostics/seam.csv"),
        "frame,candidate_index,source_frame,eye,weight",
    )? {
        let f = frames
            .get_mut(&row[0].parse::<i64>()?)
            .context("unknown frame")?;
        let eye = row[3].parse::<u8>()?;
        let weight = row[4].parse::<f64>()?;
        ensure!(
            expected.contains_key(&f.index)
                && f.views.len() == row[1].parse::<usize>()?
                && eye < 2
                && weight.is_finite(),
            "invalid candidate"
        );
        f.views.push((row[2].parse()?, eye, weight));
        count += 1;
    }
    ensure!(
        meta["candidates"] == count && expected.iter().all(|(i, n)| frames[i].views.len() == *n),
        "inconsistent candidates"
    );
    let has_model = meta["gaussians"].as_u64().context("missing count")? > 0;
    let reference = meta["result"]["reference_mode"] == "calibrated-pair-no-gaussians";
    if reference {
        compare::identity(path)?;
    }
    if has_model || reference {
        let t = rows(
            &path.join("timestamps.csv"),
            "frame,eye0_pts_us,eye1_pts_us,imu_center_us,curq_center_us,tarq_key_us",
        )?;
        ensure!(t.len() == frames.len());
        for row in t {
            let frame = frames
                .get_mut(&row[0].parse::<i64>()?)
                .context("unknown timestamp")?;
            ensure!(
                frame
                    .timing
                    .replace([
                        row[1].parse()?,
                        row[2].parse()?,
                        row[3].parse()?,
                        row[4].parse()?,
                        row[5].parse()?
                    ])
                    .is_none(),
                "duplicate time"
            );
        }
        scene.poses = trajectory(&path.join("trajectories/optimized.tum"))?;
        scene.landmarks = points(&path.join("geometry/landmarks.ply"))?;
        if has_model {
            let ply = fs::read(path.join("gaussian/scene.ply"))?;
            if let Some(expected) = meta["result"].get("preview_sha256") {
                ensure!(
                    *expected == format!("{:x}", Sha256::digest(&ply)),
                    "model preview digest mismatch"
                );
            }
            scene.gaussians = Some(ply);
        }
    }
    scene.frames = frames.into_values().collect();
    read_panorama(path, &mut scene)?;
    if !scene.erp.centers.is_empty() {
        let data: serde_json::Value =
            serde_json::from_reader(File::open(path.join("geometry/erp.json"))?)?;
        if data.get("frame_centers").is_some()
            || meta["result"].get("output_camera").is_some()
            || meta["result"].get("frame_centers").is_some()
        {
            let centers = compare::camera_table(path, &scene)?;
            scene.erp.frame_centers = scene.frames.iter().map(|f| f.index).zip(centers).collect();
        }
    }
    Ok(scene)
}

/// External references are read only after the caller selects a trusted media root.
pub fn verify_video(path: &Path, root: &Path) -> Result<std::path::PathBuf> {
    let meta: serde_json::Value = serde_json::from_reader(File::open(path.join("manifest.json"))?)?;
    let media = &meta["media"];
    let relative = Path::new(media["path"].as_str().context("no media")?);
    ensure!(relative.is_relative(), "absolute media path");
    let source = path.join(relative).canonicalize()?;
    ensure!(
        source.starts_with(root.canonicalize()?) && source.is_file(),
        "outside media root"
    );
    let mut f = File::open(&source)?;
    let mut sha = Sha256::new();
    ensure!(
        media["size"] == io::copy(&mut f, &mut sha)?
            && media["sha256"] == format!("{:x}", sha.finalize()),
        "media mismatch"
    );
    Ok(source)
}

#[test]
fn timestamp_precision_and_bad_rotation() -> Result<()> {
    let p = std::env::temp_dir().join(format!("test-{}.tum", std::process::id()));
    fs::write(&p, "1700000000.123456789 1 2 3 0 0 0 1\n")?;
    assert_eq!(trajectory(&p)?[0].ns, 1700000000123456789);
    fs::write(
        &p,
        "-0.0000000005 0 0 0 0 0 0 1\n5.23333333333333 0 0 0 0 0 0 1\n1700000000.99999999999 0 0 0 0 0 0 1\n",
    )?;
    assert_eq!(
        trajectory(&p)?.iter().map(|p| p.ns).collect::<Vec<_>>(),
        [-1, 5233333333, 1700000001000000000]
    );
    fs::write(&p, "1.0 0 0 0 0 0 0 1\n1.0000000001 0 0 0 0 0 0 1\n")?;
    assert!(trajectory(&p).is_err());
    fs::write(&p, "0 1 2 3 0 0 0 0\n")?;
    assert!(trajectory(&p).is_err());
    fs::remove_file(p)?;
    Ok(())
}
pub mod movie;
pub mod tags;
fn read_panorama(path: &Path, scene: &mut Scene) -> Result<()> {
    let file = path.join("geometry/erp.json");
    if !file.try_exists()? {
        return Ok(());
    }
    let j: serde_json::Value = serde_json::from_reader(File::open(file)?)?;
    ensure!(
        j["version"] == 1 && j["model"] == "Equirectangular" && j["readout_us"] == 0,
        "expected global ERP camera v1"
    );
    let axes: [[f64; 3]; 3] = serde_json::from_value(j["world_axes_right_down_forward"].clone())?;
    for i in 0..3 {
        for k in 0..3 {
            let dot = axes[i].iter().zip(axes[k]).map(|(a, b)| a * b).sum::<f64>();
            ensure!(
                (dot - if i == k { 1. } else { 0. }).abs() < 1e-5,
                "invalid camera axes"
            );
        }
    }
    let [a, b, c] = axes;
    ensure!(
        (0..3)
            .map(|i| c[i] * (a[(i + 1) % 3] * b[(i + 2) % 3] - a[(i + 2) % 3] * b[(i + 1) % 3]))
            .sum::<f64>()
            > 0.99999,
        "reflected axes"
    );
    scene.erp.axes = axes;
    for k in j["keys"].as_array().context("missing ERP keyframes")? {
        let i = k["frame"].as_i64().context("frame ID")?;
        let ns = scene
            .frames
            .iter()
            .find(|f| f.index == i)
            .and_then(|f| f.timing)
            .and_then(|t| t[0].checked_mul(1000))
            .context("missing source time")?;
        ensure!(
            scene.poses.binary_search_by_key(&ns, |p| p.ns).is_ok(),
            "missing pose"
        );
        if let Some(rig) = j.get("rig") {
            ensure!(
                rig["version"] == 1 && rig["space"] == "world" && rig["unit"] == "model",
                "unsupported optical-center convention"
            );
            let baseline = rig["baseline"].as_f64().context("missing baseline")?;
            let source = rig["baseline_source"]
                .as_str()
                .filter(|x| !x.is_empty())
                .context("missing baseline provenance")?;
            let front: [f64; 3] = serde_json::from_value(k["physical"]["front"].clone())?;
            let rear: [f64; 3] = serde_json::from_value(k["physical"]["rear"].clone())?;
            let pose = scene
                .poses
                .binary_search_by_key(&ns, |p| p.ns)
                .map_err(|_| anyhow::anyhow!("missing front pose"))?;
            let distance = |a: [f64; 3], b: [f64; 3]| {
                a.iter()
                    .zip(b)
                    .map(|(x, y)| (x - y).powi(2))
                    .sum::<f64>()
                    .sqrt()
            };
            ensure!(
                distance(front, scene.poses[pose].position) < 1e-7
                    && baseline > 0.
                    && (distance(front, rear) - baseline).abs() < 1e-7,
                "invalid physical camera centers at frame {i}"
            );
            scene.erp.baseline_source = Some(source.to_owned());
            scene.erp.rear.insert(i, rear);
        }
        let center: [f64; 3] = serde_json::from_value(k["center"].clone())?;
        ensure!(
            scene.erp.centers.insert(i, center).is_none(),
            "duplicate ERP keyframe"
        );
    }
    ensure!(!scene.erp.centers.is_empty(), "empty camera track");
    Ok(())
}
pub mod compare;
pub mod edges;
pub mod erp;
pub mod evaluation;
pub mod ledger;
pub mod metrics;
pub mod replay;
pub mod runner;
pub mod runs;
pub mod sensors;
pub mod surface;

pub mod support;
