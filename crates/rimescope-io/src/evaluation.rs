//! TUM poses use camera-to-world transforms. Match exact timestamps only.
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
    let pairs: Vec<_> = reference
        .iter()
        .filter_map(|a| {
            candidate
                .binary_search_by_key(&a.ns, |p| p.ns)
                .ok()
                .map(|i| (a, &candidate[i]))
        })
        .collect();
    let n = pairs.len();
    ensure!(n >= 2, "need two exact timestamp matches");
    let (a0, b0) = pairs[0];
    let mut ate = 0.;
    let mut rpe = 0.;
    let mut ang = 0.;
    for &(a, b) in &pairs {
        ate += norm2(sub(relative(a0, a).0, relative(b0, b).0));
    }
    for w in pairs.windows(2) {
        let (a, q) = relative(w[0].0, w[1].0);
        let (b, r) = relative(w[0].1, w[1].1);
        rpe += norm2(sub(a, b));
        let [x, y, z, d] = mul(inverse(q), r);
        ang += (2. * (x.hypot(y).hypot(z)).atan2(d.abs()))
            .to_degrees()
            .powi(2);
    }
    let m = (n - 1) as f64;
    Ok(
        json!({"matches":n,"reference":reference.len(),"candidate":candidate.len(),"alignment":"first matched SE3, no scale fit","interval":"adjacent exact matches","ate_rmse_units":(ate/n as f64).sqrt(),"rpe_rmse_units":(rpe/m).sqrt(),"rpe_rmse_deg":(ang/m).sqrt()}),
    )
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
