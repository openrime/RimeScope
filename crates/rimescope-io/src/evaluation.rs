//! TUM poses use camera-to-world transforms. Use ordered one-to-one timestamp pairing.
use anyhow::{Result, ensure};
use rimescope_core::Pose;
use serde_json::{Value, json};
type V = [f64; 3];
type Q = [f64; 4];
fn mul([a, b, c, d]: Q, [x, y, z, w]: Q) -> Q {
    [
        d * x + a * w + b * z - c * y,
        d * y - a * z + b * w + c * x,
        d * z + a * y - b * x + c * w,
        d * w - a * x - b * y - c * z,
    ]
}
fn inverse([x, y, z, w]: Q) -> Q {
    [-x, -y, -z, w]
}
fn rotate(q: Q, [x, y, z]: V) -> V {
    let [u, v, w, _] = mul(mul(q, [x, y, z, 0.]), inverse(q));
    [u, v, w]
}
fn sub(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] - b[i])
}
fn norm2(a: V) -> f64 {
    a.iter().map(|x| x * x).sum()
}
fn relative(a: &Pose, b: &Pose) -> (V, Q) {
    let q = inverse(a.xyzw);
    (rotate(q, sub(b.position, a.position)), mul(q, b.xyzw))
}
pub fn trajectory(reference: &[Pose], candidate: &[Pose]) -> Result<Value> {
    timed(reference, candidate, 0)
}
fn fit(pairs: &[(&Pose, &Pose)]) -> Result<Value> {
    use nalgebra::{Matrix3, Vector3 as Vec3};
    let n = pairs.len() as f64;
    let xyz = |p: &Pose| Vec3::from(p.position);
    let a = pairs.iter().map(|p| xyz(p.0)).sum::<Vec3<f64>>() / n;
    let b = pairs.iter().map(|p| xyz(p.1)).sum::<Vec3<f64>>() / n;
    let x: Vec<_> = pairs.iter().map(|p| (xyz(p.0) - a, xyz(p.1) - b)).collect();
    let h = x
        .iter()
        .map(|(u, v)| u * v.transpose())
        .sum::<Matrix3<f64>>();
    let s = h.svd(true, true);
    if s.singular_values[1] <= 1e-10 * s.singular_values[0].max(1e-10) {
        return Ok(json!({"status":"degenerate geometry"}));
    }
    let (Some(u), Some(v)) = (s.u, s.v_t) else {
        anyhow::bail!("SVD")
    };
    let r = u * Matrix3::from_diagonal(&Vec3::new(1., 1., (u * v).determinant().signum())) * v;
    let k = x.iter().map(|(a, b)| a.dot(&(r * b))).sum::<f64>()
        / x.iter().map(|(_, b)| b.norm_squared()).sum::<f64>();
    let rmse = |scale: f64| {
        (x.iter()
            .map(|(a, b)| (a - r * b * scale).norm_squared())
            .sum::<f64>()
            / n)
            .sqrt()
    };
    let mut drift = vec![];
    for chunk in x.chunks(x.len().div_ceil(4).max(2)) {
        if chunk.len() < 2 {
            continue;
        }
        let (start, end) = (chunk[0], chunk[chunk.len() - 1]);
        drift.push(((end.0 - start.0) - r * (end.1 - start.1)).norm());
    }
    Ok(
        json!({"status":"ok","se3_rmse":rmse(1.),"sim3_rmse":rmse(k),"candidate_to_reference_scale":k,"segment_endpoint_drift":drift}),
    )
}
type Pair<'a> = (&'a Pose, &'a Pose);
fn interpolate(a: &Pose, b: &Pose, t: f64) -> Pose {
    use nalgebra::{Quaternion, UnitQuaternion};
    let q = |p: &Pose| {
        let [x, y, z, w] = p.xyzw;
        UnitQuaternion::new_normalize(Quaternion::new(w, x, y, z))
    };
    let rot = q(a).slerp(&q(b), t);
    Pose {
        ns: 0,
        position: std::array::from_fn(|i| a.position[i] + t * (b.position[i] - a.position[i])),
        xyzw: rot.coords.into(),
    }
}
#[derive(Default)]
struct ErrorSum {
    n: usize,
    d: f64,
    ang: f64,
}
impl ErrorSum {
    fn push(&mut self, start: Pair, end: Pair) {
        let (a, q) = relative(start.0, end.0);
        let (b, r) = relative(start.1, end.1);
        self.d += norm2(sub(a, b));
        let [x, y, z, t] = mul(inverse(q), r);
        self.ang += (2. * x.hypot(y).hypot(z).atan2(t.abs()))
            .to_degrees()
            .powi(2);
        self.n += 1;
    }
    fn report(&self) -> Value {
        if self.n == 0 {
            return json!({"count":0,"translation":null,"rotation_deg":null,"reason":"no continuous interval"});
        }
        json!({"count":self.n,"translation":(self.d/self.n as f64).sqrt(),"rotation_deg":(self.ang/self.n as f64).sqrt()})
    }
}
fn interval_errors(segment: &[Pair], axis: &[f64], delta: f64, out: &mut ErrorSum) {
    let mut j = 1;
    for (i, &start) in segment.iter().enumerate() {
        let target = axis[i] + delta;
        j = j.max(i + 1);
        while j < axis.len() && axis[j] < target {
            j += 1
        }
        if j == axis.len() {
            break;
        }
        let t = (target - axis[j - 1]) / (axis[j] - axis[j - 1]);
        let (a, b) = segment[j - 1];
        let (c, d) = segment[j];
        out.push(start, (&interpolate(a, c, t), &interpolate(b, d, t)));
    }
}
pub const DEFAULT_GAP_NS: u64 = 500_000_000;
pub fn timed(reference: &[Pose], candidate: &[Pose], tolerance_ns: u64) -> Result<Value> {
    with_gap(reference, candidate, tolerance_ns, DEFAULT_GAP_NS)
}
pub fn with_gap(
    reference: &[Pose],
    candidate: &[Pose],
    tolerance_ns: u64,
    max_gap_ns: u64,
) -> Result<Value> {
    ensure!(max_gap_ns > 0, "continuity threshold must be positive");
    ensure!(
        [reference, candidate]
            .iter()
            .all(|p| p.windows(2).all(|v| v[0].ns < v[1].ns)),
        "timestamps must strictly increase"
    );
    // Mutual nearest neighbours prevent approximate boundary samples stealing exact matches.
    fn nearest(v: &[Pose], t: i64) -> Option<usize> {
        let k = v.partition_point(|p| p.ns < t);
        [k.checked_sub(1), (k < v.len()).then_some(k)]
            .into_iter()
            .flatten()
            .min_by_key(|&i| (v[i].ns.abs_diff(t), i))
    }
    let mut pairs = Vec::new();
    for (i, p) in reference.iter().enumerate() {
        if let Some(j) = nearest(candidate, p.ns) {
            let q = &candidate[j];
            if p.ns.abs_diff(q.ns) <= tolerance_ns && nearest(reference, q.ns) == Some(i) {
                pairs.push((p, q));
            }
        }
    }
    let n = pairs.len();
    ensure!(n >= 2, "need two matched timestamps");
    let dt = |a: Pair, b: Pair| a.0.ns.abs_diff(b.0.ns).max(a.1.ns.abs_diff(b.1.ns));
    let duration = reference[0].ns.abs_diff(reference[reference.len() - 1].ns);
    let mut valid = 0u64;
    let mut segments = vec![];
    let mut steps = [1, 5, 10, 30].map(|d| (d, ErrorSum::default()));
    let mut intervals = [1., 5., 10.].map(|d| (d, ErrorSum::default(), ErrorSum::default()));
    let mut gap_count = 0;
    let mut longest = 0;
    for pair in pairs.windows(2) {
        let gap = dt(pair[0], pair[1]);
        if gap > max_gap_ns {
            gap_count += 1;
            longest = longest.max(gap)
        }
    }
    for run in pairs.chunk_by(|&a, &b| dt(a, b) <= max_gap_ns) {
        if run.len() < 2 {
            continue;
        }
        let first = run[0];
        let last = run[run.len() - 1];
        valid += last.0.ns.abs_diff(first.0.ns);
        let seconds: Vec<_> = run
            .iter()
            .map(|p| p.0.ns.abs_diff(first.0.ns) as f64 * 1e-9)
            .collect();
        let mut arc = vec![0.];
        let mut cand = 0.;
        for w in run.windows(2) {
            arc.push(arc[arc.len() - 1] + norm2(sub(w[0].0.position, w[1].0.position)).sqrt());
            cand += norm2(sub(w[0].1.position, w[1].1.position)).sqrt();
        }
        let length = arc[arc.len() - 1];
        let endpoint = norm2(sub(
            relative(first.0, last.0).0,
            relative(first.1, last.1).0,
        ))
        .sqrt();
        segments.push(json!({"start_ns":first.0.ns,"end_ns":last.0.ns,"matches":run.len(),"reference_length":length,"candidate_length":cand,"scale_drift":(length>1e-12).then(||cand/length-1.),"endpoint_drift":endpoint}));
        for (step, sum) in &mut steps {
            for w in run.windows(*step + 1) {
                sum.push(w[0], w[*step])
            }
        }
        for (delta, time, dist) in &mut intervals {
            interval_errors(run, &seconds, *delta, time);
            interval_errors(run, &arc, *delta, dist);
        }
    }
    let multi: Vec<_> = steps
        .iter()
        .filter(|(step, _)| *step < n)
        .map(|(step, err)| {
            let mut v = err.report();
            v["matched_steps"] = json!(step);
            v
        })
        .collect();
    let fixed: Vec<_> = intervals
        .iter()
        .map(|(d, t, x)| json!({"delta":d,"seconds":t.report(),"reference_arc":x.report()}))
        .collect();
    let (a, b) = pairs[0];
    let ate = pairs
        .iter()
        .map(|p| norm2(sub(relative(a, p.0).0, relative(b, p.1).0)))
        .sum::<f64>();
    let mut fit = fit(&pairs)?;
    if gap_count > 0
        && let Some(obj) = fit.as_object_mut()
    {
        obj.remove("segment_endpoint_drift");
    }
    Ok(json!({
        "pairing":"mutual-nearest-earlier-tie","matches":n,"reference":reference.len(),"candidate":candidate.len(),
        "alignment":"first matched SE3, no scale fit","interval":"continuous matched poses","ate_rmse_units":(ate/n as f64).sqrt(),
        "rpe_rmse_units":multi[0]["translation"],"rpe_rmse_deg":multi[0]["rotation_deg"],"rpe":multi,"fit":fit,
        "coverage":[n as f64/reference.len() as f64,n as f64/candidate.len() as f64],"tolerance_ns":tolerance_ns,
        "max_delta_ns":pairs.iter().map(|p|p.0.ns.abs_diff(p.1.ns)).max(),
        "gap_threshold_ns":max_gap_ns,"time_coverage":valid as f64/duration as f64,"valid_s":valid as f64*1e-9,
        "unknown_s":(duration-valid) as f64*1e-9,"gap_count":gap_count,"max_gap_s":longest as f64*1e-9,
        "segments":segments,"rpe_intervals":fixed,"distance_unit":"model units"
    }))
}

#[test]
fn precision_and_continuity() -> Result<()> {
    let pose = |ms: i64, x: f64| Pose {
        ns: ms * 1_000_000,
        position: [x, 0., 0.],
        xyzw: [0., 0., 0., 1.],
    };
    for offset in [0., 500000.] {
        let seq = |error: f64| {
            [0, 100, 5100, 5200].map(|ms| {
                pose(
                    ms,
                    offset + ms as f64 / 100. + if ms == 100 { error } else { 0. },
                )
            })
        };
        let v = timed(&seq(0.), &seq(0.01), 0)?;
        assert!((v["ate_rmse_units"].as_f64().unwrap() - 0.005).abs() < 1e-10);
        assert_eq!(v["coverage"], json!([1., 1.]));
        assert_eq!(v["max_gap_s"], 5.);
        assert_eq!(v["gap_count"], 1);
        assert!((v["time_coverage"].as_f64().unwrap() - 0.2 / 5.2).abs() < 1e-10);
        assert_eq!(v["rpe"][0]["count"], 2);
        assert_eq!(v["rpe_intervals"][0]["seconds"]["count"], 0);
        assert_eq!(v["rpe_intervals"][0]["reference_arc"]["count"], 2);
    }
    let a = [pose(0, 0.), pose(2000, 4.)];
    let b = [pose(0, 0.), pose(2000, 8.)];
    let v = with_gap(&a, &b, 0, 2_000_000_000)?;
    assert_eq!(v["segments"][0]["scale_drift"], 1.);
    assert_eq!(v["rpe_intervals"][0]["seconds"]["translation"], 2.);
    assert_eq!(v["rpe_intervals"][0]["reference_arc"]["translation"], 1.);
    Ok(())
}
#[test]
fn known_scale_rotation_and_time() -> Result<()> {
    let a: Vec<_> = (0..9)
        .map(|i| Pose {
            ns: i * 100,
            position: [i as f64, (i * i) as f64, 0.],
            xyzw: [0., 0., 0., 1.],
        })
        .collect();
    let b: Vec<_> = a
        .iter()
        .skip(1)
        .map(|p| Pose {
            ns: p.ns + 5,
            position: [-2. * p.position[1] + 1., 2. * p.position[0], 4.],
            xyzw: p.xyzw,
        })
        .collect();
    assert!(trajectory(&a, &b).is_err());
    let r = timed(&a, &b, 5)?;
    assert_eq!(r["matches"], 8);
    assert!(r["fit"]["sim3_rmse"].as_f64().is_some_and(|v| v < 1e-6));
    assert!(
        r["fit"]["candidate_to_reference_scale"]
            .as_f64()
            .is_some_and(|v| (v - 0.5).abs() < 1e-6)
    );
    assert_eq!(
        timed(&a[..2], &a[..2], 0)?["fit"]["status"],
        "degenerate geometry"
    );
    Ok(())
}

#[test]
fn scale_error_survives_alignment() -> Result<()> {
    let p = |i: i64, x: f64| Pose {
        ns: i,
        position: [x, 0., 0.],
        xyzw: [0., 0., 0., 1.],
    };
    let a = [p(0, 0.), p(1, 1.)];
    let b = [p(0, 3.), p(1, 5.)];
    assert_eq!(trajectory(&a, &b)?["rpe_rmse_units"], 1.);
    assert!(trajectory(&a, &b[..1]).is_err());
    let mut c = [p(0, 2.), p(1, 2.)];
    for item in &mut c {
        item.xyzw = [0., 0., 0.70710677, 0.70710677];
    }
    c[1].position[1] = 1.;
    assert!(
        trajectory(&a, &c)?["ate_rmse_units"]
            .as_f64()
            .is_some_and(|v| v < 1e-6)
    );
    Ok(())
}

#[test]
fn exact_pairs_win_and_ties_prefer_earlier() -> Result<()> {
    let p = |ns: i64| Pose {
        ns,
        position: [ns as f64, 0., 0.],
        xyzw: [0., 0., 0., 1.],
    };
    let a = [100, 200, 300, 400].map(p);
    let b = [91, 100, 200, 291, 300, 400].map(p);
    let out = timed(&a, &b, 10)?;
    assert_eq!(out["matches"], 4);
    assert_eq!(out["max_delta_ns"], 0);
    assert_eq!(out["ate_rmse_units"], 0.);
    assert_eq!(out["coverage"], json!([1.0, 4.0 / 6.0]));
    let c = [100, 110, 200].map(p);
    assert_eq!(timed(&c, &[91, 100, 200].map(p), 10)?["max_delta_ns"], 0);
    let mut tied = [105, 200].map(p);
    tied[0].position = c[0].position;
    assert_eq!(timed(&c, &tied, 5)?["ate_rmse_units"], 0.);
    assert!(timed(&c, &tied, 4).is_err());
    assert!(timed(&c, &[], 5).is_err());
    Ok(())
}
