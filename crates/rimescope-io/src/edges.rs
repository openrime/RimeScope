//! Edge positions are local to the 480x240 crop. Coordinates follow the reference only.
use anyhow::{Context, Result, ensure};
use rimescope_core::Scene;
use serde_json::{Value, json};
type Edge = (f64, f64, f64);
fn sample(rgb: &[u8], [x, y, m]: [f64; 3]) -> Option<Edge> {
    if rgb.len() != 480 * 240 * 3
        || !(32.0..448.).contains(&x)
        || !(45.0..195.).contains(&y)
        || m.abs() > 1.
    {
        return None;
    }
    let mut sides = [(0., 0., 0.); 2];
    for (s, sign) in sides.iter_mut().zip([-1., 1.]) {
        let mut points = vec![];
        for j in 5..=24 {
            let dx = sign * j as f64;
            let l = |dy: f64| {
                let i = ((y + dx * m + dy).round() as usize * 480 + (x + dx).round() as usize) * 3;
                0.299 * rgb[i] as f64 + 0.587 * rgb[i + 1] as f64 + 0.114 * rgb[i + 2] as f64
            };
            let (d, g) = (-16..=16)
                .map(|d| {
                    let d = d as f64;
                    (d, l(d + 1.) - l(d - 1.))
                })
                .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))?;
            if g.abs() >= 12. {
                points.push((dx, d, g, l(d + 3.)))
            }
        }
        if points.len() < 12 {
            return None;
        }
        let n = points.len() as f64;
        let mean = |f: fn(&(f64, f64, f64, f64)) -> f64| points.iter().map(f).sum::<f64>() / n;
        let (a, b) = (mean(|p| p.0), mean(|p| p.1));
        let slope = (mean(|p| p.0 * p.1) - a * b) / (mean(|p| p.0 * p.0) - a * a);
        if slope.abs() > 0.5
            || points
                .iter()
                .filter(|p| (p.1 - b - slope * (p.0 - a)).abs() < 2.)
                .count()
                < 12
        {
            return None;
        }
        *s = (b - slope * a, mean(|p| p.2), mean(|p| p.3));
    }
    let [l, r] = sides;
    (l.1 * r.1 > 80.).then_some((
        (r.0 - l.0) / (1. + m * m).sqrt(),
        (l.2 + r.2) / 2.,
        (l.1.abs() + r.1.abs()) / 2.,
    ))
}
fn dist(mut v: Vec<f64>) -> Value {
    if v.is_empty() {
        return Value::Null;
    }
    v.sort_by(f64::total_cmp);
    json!({"n":v.len(),"p50":v[(v.len()-1)/2],"p95":v[(v.len()-1)*95/100]})
}
pub fn score(pair: &[Scene; 2], ann: &Value, source: &str, crop: [usize; 2]) -> Result<Value> {
    ensure!(
        ann["source"] == source
            && ann["crop"] == json!(crop)
            && ann["version"] == 2
            && pair[0].erp.camera_digest.is_some()
            && pair[0].erp.camera_digest == pair[1].erp.camera_digest
            && ann["output_camera_sha256"].as_str() == pair[0].erp.camera_digest.as_deref(),
        "annotation identity"
    );
    let frames = ann["frames"].as_object().context("missing annotations")?;
    ensure!(
        frames
            .keys()
            .all(|f| pair[0].frames.iter().any(|row| row.index.to_string() == *f)),
        "annotation outside this window"
    );
    ensure!(
        frames.values().all(|v| v["visible"].is_boolean()),
        "missing visibility"
    );
    let occluded = frames
        .values()
        .filter(|v| v["visible"] == false && v["reason"] == "occluded")
        .count();
    let visible = frames.values().filter(|v| v["visible"] == true).count();
    let mut rows = vec![];
    let mut prev = None;
    let mut run = [0; 2];
    let mut longest = run;
    let mut bins = std::collections::BTreeMap::<String, [Vec<f64>; 2]>::new();
    let mut brightness: [Vec<f64>; 2] = Default::default();
    for (i, f) in pair[0].frames.iter().enumerate() {
        let frame = f.index;
        let a = &ann["frames"][frame.to_string()];
        let mut metrics = [Value::Null, Value::Null];
        if a["visible"] == true {
            let line =
                serde_json::from_value::<[f64; 3]>(a["line"].clone()).context("line x,y,slope")?;
            let hits = pair
                .each_ref()
                .map(|s| s.preview.get(i).and_then(|b| sample(b, line)));
            if let [Some(l), Some(r)] = hits {
                let key = format!("{}:{}", a["label"], a["pitch"]);
                if !prev
                    .as_ref()
                    .is_some_and(|(last, _, tag): &(i64, [f64; 2], String)| {
                        *last + 1 == frame && tag == &key
                    })
                {
                    run = [0; 2];
                }
                let lum = [l.1, r.1];
                for (k, (step, _, contrast)) in [l, r].into_iter().enumerate() {
                    for bin in ["all", &key] {
                        bins.entry(bin.into()).or_default()[k].push(step.abs());
                    }
                    let flicker =
                        prev.as_ref()
                            .and_then(|(j, old, tag): &(i64, [f64; 2], String)| {
                                (*j + 1 == frame && tag == &key).then_some((lum[k] - old[k]).abs())
                            });
                    if let Some(v) = flicker {
                        brightness[k].push(v)
                    }
                    run[k] = if step.abs() > 3. { run[k] + 1 } else { 0 };
                    longest[k] = longest[k].max(run[k]);
                    metrics[k] =
                        json!({"normal_px":step,"contrast":contrast,"aligned_luma_delta":flicker});
                }
                prev = Some((frame, lum, key));
            }
        }
        if metrics[0].is_null() {
            prev = None;
            run = [0; 2]
        }
        rows.push(json!({"frame":frame,"annotation":a,"metrics":metrics}));
    }
    let counts = bins.get("all").map_or(0, |v| v[0].len());
    let stats = bins
        .into_iter()
        .map(|(k, v)| (k, v.map(dist)))
        .collect::<std::collections::BTreeMap<_, _>>();
    Ok(
        json!({"source":source,"crop":crop,"paired":counts,"total":rows.len(),"visible":visible,"occluded":occluded,"excluded":frames.len()-visible-occluded,"unmarked":rows.len()-frames.len(),"unpaired_visible":visible-counts,"longest_over_3":longest,"absolute_px":stats,"luma_change":brightness.map(dist),"rows":rows}),
    )
}
#[test]
fn slope_step_missing_and_occlusion() {
    let mut p = vec![0; 480 * 240 * 3];
    assert!(sample(&p, [240., 120., 0.]).is_none());
    for gap in [0, 7] {
        for (i, v) in p.chunks_mut(3).enumerate() {
            let x = i % 480;
            v.fill(if i / 480 >= 60 + x / 4 + gap * usize::from(x >= 240) {
                220
            } else {
                0
            })
        }
        let Some((d, ..)) = sample(&p, [240., 120., 0.25]) else {
            panic!()
        };
        assert!((d - gap as f64 / 1.0625_f64.sqrt()).abs() < 1.);
        for v in p.chunks_mut(1440) {
            v[720..].fill(0);
        }
        assert!(sample(&p, [240., 120., 0.25]).is_none());
    }
}

#[test]
fn visibility_counts_preserve_unknown_rejections() -> Result<()> {
    let mut scene = Scene::default();
    for index in 1..=4 {
        scene.frames.push(rimescope_core::Frame {
            index,
            timing: None,
            pair: None,
            views: vec![],
            metrics: vec![],
        });
    }
    scene.erp.camera_digest = Some("cam".into());
    let mut other = Scene::default();
    other.erp.camera_digest = Some("cam".into());
    let doc = json!({"source":"s","crop":[0,0],"version":2,"output_camera_sha256":"cam","frames":{"1":{"visible":false},"2":{"visible":false,"reason":"occluded"},"3":{"visible":true,"line":[120,100,0]}}});
    let pair = [scene, other];
    let mut wrong = doc.clone();
    wrong["output_camera_sha256"] = json!("wrong");
    assert!(score(&pair, &wrong, "s", [0, 0]).is_err());
    let r = score(&pair, &doc, "s", [0, 0])?;
    for field in [
        "excluded",
        "occluded",
        "visible",
        "unmarked",
        "unpaired_visible",
    ] {
        assert_eq!(r[field], 1);
    }
    assert_eq!(r["paired"], 0);
    Ok(())
}
