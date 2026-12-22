use anyhow::{Result, ensure};
use rimescope_core::Scene;
use serde_json::{Value, json};

// Inspect a near-horizontal static edge crossing the ROI center.
// Two flanking strips give independent edge positions. Reject ambiguous flat regions.
fn edge(y: &[f64], x: usize) -> (f64, f64, f64) {
    let mut values: Vec<_> = (2..238)
        .map(|j| {
            let g = (x..x + 8)
                .map(|i| y[(j + 2) * 480 + i] - y[(j - 2) * 480 + i])
                .sum::<f64>()
                / 8.;
            (g, j)
        })
        .collect();
    values.sort_by(|a, b| b.0.abs().total_cmp(&a.0.abs()));
    let (v, i) = values[0];
    let second = values
        .iter()
        .find(|(_, j)| j.abs_diff(i) > 5)
        .map_or(0., |p| p.0.abs());
    (v, i as f64, second / v.abs().max(1.))
}
fn stats(rgb: &[u8]) -> Value {
    let y: Vec<_> = rgb
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| 0.299 * p[0] as f64 + 0.587 * p[1] as f64 + 0.114 * p[2] as f64)
        .collect();
    let l = edge(&y, 230);
    let r = edge(&y, 242);
    let valid = l.0.abs().min(r.0.abs()) >= 12. && l.0 * r.0 > 0. && (l.1 - r.1).abs() < 48.;
    // Extrapolate both sides to the seam to avoid scoring a straight slope as a break.
    let outer_l = edge(&y, 218);
    let outer_r = edge(&y, 254);
    let continuous = |a: (f64, f64, f64), b: (f64, f64, f64)| {
        a.0 * b.0 > 0. && b.0.abs() >= 12. && (a.1 - b.1).abs() <= 12.
    };
    let corrected = (valid && continuous(l, outer_l) && continuous(r, outer_r))
        .then_some((r.1 - l.1) - 0.5 * ((l.1 - outer_l.1) + (outer_r.1 - r.1)));
    let mut sum = 0.;
    for row in y.as_chunks::<480>().0 {
        sum += row.windows(2).map(|p| (p[0] - p[1]).abs()).sum::<f64>();
    }
    json!({"edge_step_px":corrected,"raw_strip_delta_px":valid.then_some(r.1-l.1),"secondary_edge_ratio":valid.then_some((l.2+r.2)/2.),"luma":y.iter().sum::<f64>()/y.len() as f64,"horizontal_detail":sum/(479.*240.)})
}
pub fn report(
    [a, b]: &[Scene; 2],
    models: &[String; 2],
    crop: [usize; 2],
    first: i64,
    last: i64,
) -> Result<Value> {
    ensure!(
        a.preview.len() == a.frames.len()
            && b.preview.len() == a.frames.len()
            && b.frames.len() == a.frames.len(),
        "unpaired previews"
    );
    let mut rows = vec![];
    let mut prev = None;
    for (i, f) in a
        .frames
        .iter()
        .enumerate()
        .filter(|(_, f)| (first..=last).contains(&f.index))
    {
        let x = &a.preview[i];
        let y = &b.preview[i];
        ensure!(
            x.len() == 480 * 240 * 3 && y.len() == x.len(),
            "ROI dimensions"
        );
        let delta = x
            .iter()
            .zip(y)
            .map(|(u, v)| u.abs_diff(*v) as f64)
            .sum::<f64>()
            / x.len() as f64;
        let mut pair = [stats(x), stats(y)];
        if let Some((j, old)) = prev
            && f.index == j + 1
        {
            let old: [Value; 2] = old;
            for k in 0..2 {
                for (field, diff) in [
                    ("edge_step_px", "edge_change_px"),
                    ("luma", "brightness_change"),
                ] {
                    if let (Some(u), Some(v)) = (pair[k][field].as_f64(), old[k][field].as_f64()) {
                        pair[k][diff] = json!((u - v).abs());
                    }
                }
            }
        }
        prev = Some((f.index, pair.clone()));
        rows.push(json!({"frame":f.index,"rgb_mae":delta,"metrics":pair,"diagnostics":[f.metrics,b.frames[i].metrics]}));
    }
    ensure!(!rows.is_empty(), "empty evaluation interval");
    Ok(json!({"models":models,"crop":crop,"rows":rows}))
}
pub fn errors(s: &Scene) -> Value {
    let mut groups = vec![];
    for eye in 0..2 {
        let mut d: Vec<_> = s
            .observations
            .iter()
            .filter(|((_, e), _)| *e == eye)
            .flat_map(|(_, v)| v.iter().map(|o| o.error()))
            .collect();
        if d.is_empty() {
            continue;
        }
        d.sort_by(f32::total_cmp);
        groups.push(json!({"eye":eye,"count":d.len(),"p50_px":d[(d.len()-1)/2],"p95_px":d[(d.len()-1)*95/100],"max_px":d.last()}));
    }
    json!(groups)
}
#[test]
fn edge_shift_and_flat_region() {
    let mut p = vec![0; 480 * 240 * 3];
    assert!(stats(&p)["edge_step_px"].is_null());
    for j in 0..240 {
        for i in 0..480 {
            if j >= 100 + usize::from(i >= 240) * 5 {
                p[(j * 480 + i) * 3..(j * 480 + i) * 3 + 3].fill(255);
            }
        }
    }
    assert_eq!(stats(&p)["edge_step_px"], 5.);
    for j in 0..240 {
        for i in 0..480 {
            p[(j * 480 + i) * 3..(j * 480 + i) * 3 + 3].fill(if j >= 60 + i / 4 { 255 } else { 0 });
        }
    }
    assert_eq!(stats(&p)["edge_step_px"], 0.);
}

// Endpoint metrics stay separate from training residuals and include missing fits.
pub fn endpoint_summary(s: &Scene) -> Value {
    endpoint_groups(s, false)
}

fn incidence(angle: Option<f64>) -> &'static str {
    match angle {
        None => "unknown",
        Some(a) if a < 60. => "[0,60)",
        Some(a) if a < 75. => "[60,75)",
        Some(a) if a < 85. => "[75,85)",
        Some(a) if a < 90. => "[85,90)",
        Some(a) if a < 94. => "[90,94)",
        _ => "[94,180]",
    }
}

fn endpoint_groups(s: &Scene, split: bool) -> Value {
    let stats = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        if v.is_empty() {
            return json!({"count":0,"reason":"no valid samples"});
        }
        json!({"count":v.len(),"p50":v[(v.len()-1)/2],"p95":v[(v.len()-1)*95/100]})
    };
    let mut groups = vec![];
    for eye in 0..2 {
        for bottom in [false, true] {
            let bins: &[&str] = if split {
                &[
                    "[0,60)", "[60,75)", "[75,85)", "[85,90)", "[90,94)", "[94,180]", "unknown",
                ]
            } else {
                &["all"]
            };
            for &bin in bins {
                let rows: Vec<_> = s
                    .held
                    .iter()
                    .filter(|h| {
                        h.eye == eye
                            && (h.first_row >= 0.75) == bottom
                            && (!split || incidence(h.incidence_deg) == bin)
                    })
                    .collect();
                let scored = rows.iter().filter(|h| h.error_deg.is_some()).count();
                groups.push(json!({
                "incidence_deg":bin, "missing":rows.len()-scored,
                "scored_fraction":(!rows.is_empty()).then(||scored as f64 / rows.len() as f64),
                "eye":eye,"first_sensor_row":if bottom{"bottom 25%"}else{"upper 75%"},
                "eligible":rows.len(),
                "angle_deg":stats(rows.iter().filter_map(|p|p.error_deg).collect()),
                "parallax_deg":stats(rows.iter().filter_map(|p|p.parallax_deg).collect()),
                "residual_px":stats(rows.iter().filter_map(|p|p.pixel_error().map(f64::from)).collect())
            }));
            }
        }
    }
    Value::Array(groups)
}
pub fn report_endpoints(dir: &std::path::Path, out: &std::path::Path) -> Result<()> {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;
    use std::fs;
    let s = crate::load(dir)?;
    ensure!(!s.held.is_empty(), "no held endpoints");
    let manifest: Value = serde_json::from_slice(&fs::read(dir.join("manifest.json"))?)?;
    let digest = |name: &str| -> Result<String> {
        Ok(format!("{:x}", Sha256::digest(fs::read(dir.join(name))?)))
    };
    let groups = endpoint_summary(&s);
    let bins = endpoint_groups(&s, true);
    let mut md = String::from(
        "# Held endpoint review\n\nEach row groups endpoints by eye and initial sensor row. Missing triangulations are excluded from angle quantiles. Distances use model units.\n\nIncidence uses the final observed ray. Quantiles use floor((n-1)*p). Counts describe sampled features only.\n\n|Eye|Region|Incidence deg|Eligible|Scored|Fraction|P50 deg|P95 deg|P95 px|Parallax P50 deg|\n|---|---|---|---:|---:|---:|---:|---:|---:|---:|\n",
    );
    let show = |v: &Value| {
        v.as_f64()
            .map_or_else(|| "n/a".to_owned(), |n| format!("{n:.4}"))
    };
    for row in [&groups, &bins]
        .into_iter()
        .filter_map(Value::as_array)
        .flatten()
    {
        writeln!(
            &mut md,
            "|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|",
            row["eye"],
            row["first_sensor_row"].as_str().unwrap_or_default(),
            row["incidence_deg"].as_str().unwrap_or_default(),
            row["eligible"],
            row["angle_deg"]["count"],
            show(&row["scored_fraction"]),
            show(&row["angle_deg"]["p50"]),
            show(&row["angle_deg"]["p95"]),
            show(&row["residual_px"]["p95"]),
            show(&row["parallax_deg"]["p50"])
        )?;
    }
    let data = json!({"version":1,"kind":"held_endpoints","capture_sha256":manifest["capture_sha256"],"source":manifest["source"],
        "clock":s.clock,"manifest_sha256":digest("manifest.json")?,"observations_sha256":digest("geometry/heldout.csv")?,
        "quantile":"lower index floor((n-1)*p)","units":"model","frames":s.frames.len(),"endpoints":s.held.len(),
        "training_residuals":errors(&s),"held_endpoint_groups":groups,"incidence_groups":bins,
        "image_evaluation":{"status":"unverified","reason":"no independent image reference supplied"}});
    fs::create_dir(out)?;
    fs::write(out.join("metrics.json"), serde_json::to_vec_pretty(&data)?)?;
    let table = md
        .lines()
        .filter(|line| line.starts_with('|') && !line.starts_with("|---"))
        .enumerate()
        .map(|(i, line)| {
            let tag = if i == 0 { "th" } else { "td" };
            let fields = line
                .trim_matches('|')
                .split('|')
                .map(|v| format!("<{tag}>{v}</{tag}>"))
                .collect::<String>();
            format!("<tr>{fields}</tr>")
        })
        .collect::<String>();
    let html = format!(
        "<!doctype html><meta charset=utf-8><title>Held endpoint review</title><style>body{{margin:4vw;font:16px system-ui;color:#163440}}table{{border-collapse:collapse}}td,th{{padding:.8rem;border-bottom:1px solid #cbd9de;text-align:right;font-variant-numeric:tabular-nums}}th{{background:#164454;color:white}}</style><h1>Held endpoint review</h1><p>Grouped by eye, first sensor row and final ray incidence. Quantiles use floor((n-1)*p). Scored counts exclude unavailable triangulations.</p><table>{table}</table><p>See metrics.json for input fingerprints and valid counts.</p>"
    );
    fs::write(out.join("report.md"), md)?;
    fs::write(out.join("report.html"), html)?;
    Ok(())
}
#[test]
fn missing_geometry_does_not_score_as_zero() {
    let mut scene = Scene::default();
    scene.held.push(rimescope_core::HeldPoint {
        eye: 1,
        track: 7,
        frame: 1,
        observed: [0., 0.],
        predicted: None,
        xyz: None,
        parallax_deg: None,
        error_deg: None,
        incidence_deg: None,
        first_row: 0.75,
        support: 3,
        row_delta_us: 0.,
    });
    let groups = endpoint_summary(&scene);
    assert_eq!(groups[3]["eligible"], 1);
    assert_eq!(groups[3]["angle_deg"]["count"], 0);
    assert!(groups[3]["angle_deg"].get("p95").is_none());
    for (angle, expected) in [
        (None, 6),
        (Some(0.), 0),
        (Some(60.), 1),
        (Some(75.), 2),
        (Some(85.), 3),
        (Some(90.), 4),
        (Some(94.), 5),
        (Some(180.), 5),
    ] {
        for eye in 0..2 {
            scene.held[0].eye = eye;
            scene.held[0].incidence_deg = angle;
            let bins = endpoint_groups(&scene, true);
            let row = &bins[7 * (2 * eye as usize + 1) + expected];
            assert_eq!(row["eligible"], 1);
            assert_eq!(row["missing"], 1);
            assert_eq!(row["scored_fraction"], 0.0);
            assert_eq!(
                bins.as_array()
                    .unwrap()
                    .iter()
                    .map(|r| r["eligible"].as_u64().unwrap())
                    .sum::<u64>(),
                1
            );
        }
    }
}
