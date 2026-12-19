//! Same-source comparisons only. No temporal interpolation or rescaling of clocks.
use anyhow::{Context, Result, ensure};
use rimescope_core::Scene;
use std::path::Path;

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
    Ok((hash("source")?, hash("map_sha256")?))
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
