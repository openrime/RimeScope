use anyhow::{Context, Result, ensure};
use rimescope_core::Scene;
use std::{path::Path, process::Command};

/// Probe decoded pictures, not packet order (B frames). Limit even a malformed input.
pub fn audit(scene: &Scene, video: &Path) -> Result<Vec<i64>> {
    let count = scene.frames.len();
    ensure!(
        (1..=180).contains(&count),
        "expected a short clip (1..180 pictures)"
    );
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-read_intervals",
            "%+#212",
            "-show_entries",
            "stream=time_base:frame=pts",
            "-of",
            "json",
        ])
        .arg(video)
        .output()
        .context("ffprobe required for presentation timestamps")?;
    ensure!(
        output.status.success() && output.stderr.is_empty(),
        "video probe failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let doc: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    let (num, den) = doc["streams"][0]["time_base"]
        .as_str()
        .and_then(|s| s.split_once('/'))
        .context("missing time base")?;
    let pts = doc["frames"]
        .as_array()
        .context("no pictures")?
        .iter()
        .map(|v| v["pts"].as_i64().context("missing decoded PTS"))
        .collect::<Result<Vec<_>>>()?;
    check(scene, &pts, num.parse()?, den.parse()?)
}
pub(crate) fn check(scene: &Scene, pts: &[i64], num: i32, den: i32) -> Result<Vec<i64>> {
    let count = scene.frames.len();
    let video_ns = relative_ns(pts, num, den)?;
    ensure!(
        video_ns.len() == count,
        "{} pictures for {count} diagnostics",
        video_ns.len()
    );
    if scene.clock == "legacy-unspecified" {
        ensure!(
            scene.frames.iter().all(|f| f.timing.is_none()),
            "legacy clock has source timestamps"
        );
        println!("alignment=display-order-only pictures={count} source_clock=unknown");
    } else {
        ensure!(
            scene.clock == "panorama-pts-end-v1",
            "unsupported source clock"
        );
        let source = scene
            .frames
            .iter()
            .map(|f| f.timing.map(|t| t[0]).context("missing source clock"))
            .collect::<Result<Vec<_>>>()?;
        let worst = compare(&source, &video_ns)?;
        for p in &scene.poses {
            ensure!(
                p.ns % 1000 == 0 && source.binary_search(&(p.ns / 1000)).is_ok(),
                "unmatched pose {} ns",
                p.ns
            );
        }
        println!(
            "alignment=relative-pts pictures={count} poses={} max_delta_ns={worst}",
            scene.poses.len()
        );
    }
    Ok(video_ns)
}

fn relative_ns(pts: &[i64], num: i32, den: i32) -> Result<Vec<i64>> {
    ensure!(num > 0 && den > 0, "invalid time base");
    let first = i128::from(*pts.first().context("empty PTS")?);
    let den = i128::from(den);
    let ns = pts
        .iter()
        .map(|&p| {
            let ticks = i128::from(p) - first;
            i64::try_from((ticks * i128::from(num) * 1_000_000_000 + den / 2) / den)
        })
        .collect::<Result<Vec<_>, _>>()?;
    ensure!(
        ns.windows(2).all(|w| w[0] < w[1]),
        "non-increasing video PTS"
    );
    Ok(ns)
}

fn compare(source_us: &[i64], video_ns: &[i64]) -> Result<u64> {
    ensure!(source_us.len() == video_ns.len(), "picture count mismatch");
    let source_ns = relative_ns(source_us, 1, 1_000_000)?;
    let mut worst = 0;
    for (i, (s, v)) in source_ns.iter().zip(video_ns).enumerate() {
        let delta = s.abs_diff(*v);
        // Short ERP exports use a separate clock origin. Never adjust the input IMU clock.
        ensure!(
            delta <= 1_000_000,
            "picture {i} differs by {delta} ns from source (limit 1 ms)"
        );
        worst = worst.max(delta);
    }
    Ok(worst)
}

#[test]
fn shifted_origin_and_fractional_rate() -> Result<()> {
    let ns = relative_ns(&[-512, 0, 512], 1, 15360)?;
    assert_eq!(ns, [0, 33_333_333, 66_666_667]);
    assert_eq!(compare(&[241200326, 241233659, 241266992], &ns)?, 667);
    Ok(())
}

#[test]
fn reject_equal_length_bad_timing() {
    assert!(compare(&[0, 33333, 66667], &[0, 34000000, 100000000]).is_err());
    assert!(relative_ns(&[0, 1, 1], 1, 30).is_err());
    assert!(relative_ns(&[0, 2, 1], 1, 30).is_err());
    assert!(relative_ns(&[0, 1], 1, 0).is_err());
    assert!(relative_ns(&[i64::MIN, i64::MAX], 1, 1).is_err());
}
