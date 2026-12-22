//! Same-source comparisons only. No temporal interpolation or rescaling of clocks.
use anyhow::{Context, Result, ensure};
use rimescope_core::Scene;
use std::path::Path;

pub fn label(id: &str) -> &str {
    id.get(..12).unwrap_or(id)
}

#[test]
fn model_free_is_explicit_and_not_a_fake_digest() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("scope-reference-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let file = dir.join("manifest.json");
    let mut doc =
        serde_json::json!({"gaussians":0,"result":{"source":"0".repeat(64),"map_sha256":null}});
    std::fs::write(&file, doc.to_string())?;
    assert!(identity(&dir).is_err());
    doc["result"]["reference_mode"] = serde_json::json!("calibrated-pair-no-gaussians");
    std::fs::write(&file, doc.to_string())?;
    let id = identity(&dir)?;
    assert_eq!(label(&id.1), "model-free");
    doc["result"]["map_sha256"] = serde_json::json!("1".repeat(64));
    std::fs::write(&file, doc.to_string())?;
    assert!(identity(&dir).is_err());
    std::fs::remove_file(file)?;
    std::fs::remove_dir(dir)?;
    Ok(())
}
pub fn identity(path: &Path) -> Result<(String, String)> {
    let meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path.join("manifest.json"))?)?;
    let hash = |key: &str| -> Result<String> {
        let s = meta["result"][key]
            .as_str()
            .context("missing comparison identity")?;
        ensure!(
            s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()),
            "invalid {key}"
        );
        Ok(s.to_owned())
    };
    let model = if meta["result"]["reference_mode"] == "calibrated-pair-no-gaussians" {
        ensure!(
            meta["gaussians"] == 0
                && meta["result"]
                    .get("map_sha256")
                    .is_some_and(serde_json::Value::is_null),
            "ambiguous reference"
        );
        "model-free".to_owned()
    } else {
        hash("map_sha256")?
    };
    Ok((hash("source")?, model))
}
fn aligned(a: &Scene, b: &Scene, visual_only: bool) -> bool {
    a.clock == "panorama-pts-end-v1"
        && a.clock == b.clock
        && (1..=180).contains(&a.frames.len())
        && a.frames.len() == b.frames.len()
        && a.frames
            .iter()
            .zip(&b.frames)
            .all(|(x, y)| x.index == y.index && x.timing.is_some() && x.timing == y.timing)
        && !a.erp.centers.is_empty()
        && a.erp.centers.keys().eq(b.erp.centers.keys())
        && (visual_only || (a.erp.centers == b.erp.centers && a.erp.axes == b.erp.axes))
}
fn validate(a: &(String, String), b: &(String, String), research: bool) -> Result<()> {
    ensure!(a.0 == b.0, "source mismatch");
    ensure!(
        research || a.1 == b.1,
        "different models require --research"
    );
    Ok(())
}

#[test]
fn research_only_relaxes_model_identity() {
    let a = ("src".into(), "one".into());
    let b = ("src".into(), "two".into());
    assert!(validate(&a, &b, false).is_err());
    assert!(validate(&a, &b, true).is_ok());
    assert!(validate(&a, &("other".into(), "one".into()), true).is_err());
}

pub fn pair(
    paths: [&Path; 2],
    root: &Path,
    crop: Option<[usize; 2]>,
    research: bool,
) -> Result<([Scene; 2], [String; 2])> {
    read_pair(paths, root, crop, research, false)
}
/// For visual inspection only. Quantitative callers must use pair.
pub fn visual_pair(
    paths: [&Path; 2],
    root: &Path,
    crop: Option<[usize; 2]>,
) -> Result<([Scene; 2], [String; 2])> {
    read_pair(paths, root, crop, true, true)
}
fn camera_digest(s: &Scene, w: usize, h: usize) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"erp-global-camera-v1");
    hash.update((w as u64).to_le_bytes());
    hash.update((h as u64).to_le_bytes());
    hash.update(serde_json::to_vec(&(&s.clock, s.erp.axes))?);
    for f in &s.frames {
        let center = s.erp.output(f.index).context("missing output sample")?;
        hash.update(serde_json::to_vec(&(f.index, f.timing, center))?);
    }
    Ok(format!("{:x}", hash.finalize()))
}
pub(crate) fn camera_table(path: &Path, scene: &Scene) -> Result<Vec<[f64; 3]>> {
    let meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path.join("manifest.json"))?)?;
    let erp: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path.join("geometry/erp.json"))?)?;
    let raw = meta["result"].get("output_camera").map(|m| &m["centers"]);
    let native = meta["result"].get("frame_centers");
    let mut table = None;
    for field in [raw, native, erp.get("frame_centers")]
        .into_iter()
        .flatten()
    {
        let rows: Vec<[f64; 3]> = serde_json::from_value(field.clone())?;
        if let Some(existing) = &table {
            ensure!(existing == &rows, "conflicting frame centers");
        } else {
            table = Some(rows);
        }
    }
    let Some(centers) = table else {
        return scene
            .frames
            .iter()
            .map(|f| {
                scene
                    .erp
                    .centers
                    .get(&f.index)
                    .copied()
                    .context("missing per-frame camera center, use visual review")
            })
            .collect();
    };
    ensure!(
        scene.frames.len() == centers.len(),
        "incomplete frame centers"
    );
    for (f, p) in scene.frames.iter().zip(&centers) {
        if let Some(k) = scene.erp.centers.get(&f.index) {
            ensure!(
                k.iter().zip(p).all(|(a, b)| (a - b).abs() < 1e-8),
                "key center mismatch"
            );
        }
    }
    Ok(centers)
}
fn read_pair(
    paths: [&Path; 2],
    root: &Path,
    crop: Option<[usize; 2]>,
    research: bool,
    visual_only: bool,
) -> Result<([Scene; 2], [String; 2])> {
    let ids = identity(paths[0])?;
    let other = identity(paths[1])?;
    validate(&ids, &other, research)?;
    println!("A={} B={}", ids.1, other.1);
    let mut scenes = [crate::load(paths[0])?, crate::load(paths[1])?];
    ensure!(
        aligned(&scenes[0], &scenes[1], visual_only),
        "clock, frame or camera mismatch"
    );
    if !visual_only {
        let l = camera_table(paths[0], &scenes[0])?;
        let r = camera_table(paths[1], &scenes[1])?;
        ensure!(l == r, "non-key or key output camera mismatch");
    }
    let mut size = None;
    for (scene, dir) in scenes.iter_mut().zip(paths) {
        let path = crate::verify_video(dir, root)?;
        let movie = crate::movie::open(&path)?;
        ensure!(movie.video.len() == 1, "expected a single ERP track");
        let [w, h] = movie.dimensions[0];
        ensure!(
            w > 0 && w == h.saturating_mul(2) && size.is_none_or(|old| old == [w, h]),
            "ERP dimensions differ or invalid"
        );
        size = Some([w, h]);
        if !visual_only {
            scene.erp.camera_digest = Some(camera_digest(scene, w, h)?);
        }
        if let Some([x, y]) = crop {
            ensure!(
                x.saturating_add(480) <= w
                    && y.saturating_add(240) <= h
                    && x % 2 == 0
                    && y % 2 == 0,
                "crop must be even and in bounds"
            );
        }
        let mut decoder = crate::movie::Decoder::start_region(
            &movie.path,
            movie.video[0].0,
            0.,
            480,
            240,
            Some(scene.frames.len() + 1),
            crop,
        )?;
        let mut pts = vec![];
        while let Some(pic) = decoder.next_picture()? {
            pts.push(pic.us);
            scene.preview.push(pic.rgb);
        }
        scene.video_ns = crate::timing::check(scene, &pts, 1, 1000000)?;
    }
    ensure!(
        scenes[0].video_ns == scenes[1].video_ns,
        "display timestamps differ"
    );
    println!(
        "A/B source={} model={} frames={} crop={crop:?}",
        ids.0,
        ids.1,
        scenes[0].frames.len()
    );
    Ok((scenes, [ids.1, other.1]))
}

#[test]
fn rejects_shifted_clock_and_different_pose_keys() {
    let scene = || {
        let mut s = Scene {
            clock: "panorama-pts-end-v1".into(),
            ..Default::default()
        };
        s.frames.push(rimescope_core::Frame {
            index: 7,
            timing: Some([1; 5]),
            pair: None,
            views: vec![],
            metrics: vec![],
        });
        s.erp.centers.insert(7, [0.; 3]);
        s
    };
    let a = scene();
    let mut b = scene();
    assert!(aligned(&a, &b, false));
    b.erp.centers.insert(7, [1., 2., 3.]);
    assert!(!aligned(&a, &b, false));
    assert!(aligned(&a, &b, true));
    b.frames[0].timing = Some([2; 5]);
    assert!(!aligned(&a, &b, true));
    assert!(!aligned(&a, &b, false));
    b = scene();
    b.erp.centers.clear();
    assert!(!aligned(&a, &b, true));
    assert!(!aligned(&a, &b, false));
}

#[test]
fn reject_inconsistent_camera_evidence() -> Result<()> {
    let d = std::env::temp_dir().join(format!("rimescope-p0-camera-{}", std::process::id()));
    std::fs::create_dir(&d)?;
    std::fs::create_dir(d.join("geometry"))?;
    let mut s = Scene::default();
    for i in 0..2 {
        s.frames.push(rimescope_core::Frame {
            index: i,
            timing: None,
            pair: None,
            views: vec![],
            metrics: vec![],
        });
    }
    s.erp.centers.insert(0, [0.; 3]);
    let erp = d.join("geometry/erp.json");
    let file = d.join("manifest.json");
    std::fs::write(
        &file,
        r#"{"result":{"output_camera":{"centers":[[0,0,0],[1,0,0]]}}}"#,
    )?;
    std::fs::write(&erp, r#"{"frame_centers":[[0,0,0],[1,0,0]]}"#)?;
    assert_eq!(camera_table(&d, &s)?.len(), 2);
    std::fs::write(&erp, r#"{"frame_centers":[[0,0,0],[2,0,0]]}"#)?;
    assert!(camera_table(&d, &s).is_err());
    std::fs::write(&file, r#"{"result":{}}"#)?;
    std::fs::write(&erp, r#"{"frame_centers":[[0,0,0]]}"#)?;
    assert!(camera_table(&d, &s).is_err());
    std::fs::write(&erp, "{}")?;
    assert!(camera_table(&d, &s).is_err());
    std::fs::write(&file, r#"{"result":{"frame_centers":[[0,0,0],[1,0,0]]}}"#)?;
    assert_eq!(camera_table(&d, &s)?.len(), 2);
    s.erp.centers.insert(0, [0., 1., 0.]);
    assert!(camera_table(&d, &s).is_err());
    std::fs::remove_file(erp)?;
    std::fs::remove_file(file)?;
    std::fs::remove_dir(d.join("geometry"))?;
    std::fs::remove_dir(d)?;
    Ok(())
}

#[test]
fn annotations_follow_non_key_views() -> Result<()> {
    let mut s = Scene::default();
    s.frames.push(rimescope_core::Frame {
        index: 1,
        timing: Some([0; 5]),
        pair: None,
        views: vec![],
        metrics: vec![],
    });
    s.erp.frame_centers.insert(1, [0.; 3]);
    let key = camera_digest(&s, 100, 50)?;
    assert_ne!(key, camera_digest(&s, 200, 100)?);
    s.erp.frame_centers.insert(1, [0., 0., 0.001]);
    assert_ne!(key, camera_digest(&s, 100, 50)?);
    Ok(())
}
