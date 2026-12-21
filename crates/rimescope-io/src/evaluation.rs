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
    let q = inverse(a.xyzw.map(f64::from));
    (
        rotate(q, sub(b.position.map(f64::from), a.position.map(f64::from))),
        mul(q, b.xyzw.map(f64::from)),
    )
}
pub fn trajectory(reference: &[Pose], candidate: &[Pose]) -> Result<Value> {
    timed(reference, candidate, 0)
}
fn fit(pairs: &[(&Pose, &Pose)]) -> Result<Value> {
    use nalgebra::{Matrix3, Vector3 as Vec3};
    let n = pairs.len() as f64;
    let xyz = |p: &Pose| Vec3::from(p.position.map(f64::from));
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
pub fn timed(reference: &[Pose], candidate: &[Pose], tolerance_ns: u64) -> Result<Value> {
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
    let mut multi = vec![];
    for step in [1, 5, 10, 30].into_iter().filter(|&s| s < n) {
        let mut d = 0.;
        let mut ang = 0.;
        for w in pairs.windows(step + 1) {
            let (a, q) = relative(w[0].0, w[step].0);
            let (b, r) = relative(w[0].1, w[step].1);
            d += norm2(sub(a, b));
            let [x, y, z, t] = mul(inverse(q), r);
            ang += (2. * x.hypot(y).hypot(z).atan2(t.abs()))
                .to_degrees()
                .powi(2);
        }
        multi.push(json!({"matched_steps":step,"translation":(d/(n-step) as f64).sqrt(),"rotation_deg":(ang/(n-step) as f64).sqrt()}));
    }
    let (a, b) = pairs[0];
    let ate = pairs
        .iter()
        .map(|p| norm2(sub(relative(a, p.0).0, relative(b, p.1).0)))
        .sum::<f64>();
    Ok(
        json!({"pairing":"mutual-nearest-earlier-tie","matches":n,"reference":reference.len(),"candidate":candidate.len(),"alignment":"first matched SE3, no scale fit","interval":"adjacent matched poses","ate_rmse_units":(ate/n as f64).sqrt(),"rpe_rmse_units":multi[0]["translation"],"rpe_rmse_deg":multi[0]["rotation_deg"],"rpe":multi,"fit":fit(&pairs)?,"coverage":[n as f64/reference.len() as f64,n as f64/candidate.len() as f64],"tolerance_ns":tolerance_ns,"max_delta_ns":pairs.iter().map(|p|p.0.ns.abs_diff(p.1.ns)).max()}),
    )
}
#[test]
fn known_scale_rotation_and_time() -> Result<()> {
    let a: Vec<_> = (0..9)
        .map(|i| Pose {
            ns: i * 100,
            position: [i as f32, (i * i) as f32, 0.],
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
    let p = |i: i64, x: f32| Pose {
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
        position: [ns as f32, 0., 0.],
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
