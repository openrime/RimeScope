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
