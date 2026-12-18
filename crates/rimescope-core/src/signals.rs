//! Camera coordinates are expressed as normalized scalar-first quaternions.
pub type Q = [f64; 4];
pub struct Signals {
    pub gps: Vec<crate::gps::Fix>,
    pub frames: Vec<(i64, Q, f64)>,
    pub current: Vec<(i64, Q)>,
    pub imu: Vec<(i64, [f64; 3], [f64; 3])>,
    pub images: Vec<[Vec<u8>; 3]>,
}
pub fn sample(q: &[(i64, Q)], us: i64) -> Option<Q> {
    match q.binary_search_by_key(&us, |v| v.0) {
        Ok(i) => Some(q[i].1),
        Err(i) => {
            let &(a, x) = q.get(i.checked_sub(1)?)?;
            let &(b, mut y) = q.get(i)?;
            let span = b.checked_sub(a)?;
            if !(1..=5000).contains(&span) {
                return None;
            }
            if x.iter().zip(y).map(|(l, r)| l * r).sum::<f64>() < 0. {
                y = y.map(|v| -v)
            }
            let t = (us - a) as f64 / span as f64;
            let v: Q = std::array::from_fn(|j| x[j] * (1. - t) + y[j] * t);
            let n = v.iter().map(|c| c * c).sum::<f64>().sqrt();
            (n > 1e-8).then(|| v.map(|c| c / n))
        }
    }
}
/// Intrinsic ZYX, returned as roll, pitch, yaw in degrees.
pub fn angles([w, x, y, z]: Q) -> [f64; 3] {
    [
        (2. * (w * x + y * z)).atan2(1. - 2. * (x * x + y * y)),
        (2. * (w * y - z * x)).clamp(-1., 1.).asin(),
        (2. * (w * z + x * y)).atan2(1. - 2. * (z * z + y * y)),
    ]
    .map(f64::to_degrees)
}
pub fn correction(a: Q, b: Q) -> f64 {
    2. * a
        .iter()
        .zip(b)
        .map(|(x, y)| x * y)
        .sum::<f64>()
        .abs()
        .min(1.)
        .acos()
        .to_degrees()
}
#[test]
fn orientation_sign_and_gaps() {
    let q = [1., 0., 0., 0.];
    let h = std::f64::consts::FRAC_1_SQRT_2;
    assert_eq!(sample(&[(0, q), (1000, [-1., 0., 0., 0.])], 500), Some(q));
    assert!(sample(&[(0, q), (7000, q)], 500).is_none());
    assert!(sample(&[(0, q)], -1).is_none());
    assert!((correction(q, [h, 0., 0., h]) - 90.).abs() < 1e-6);
    assert!((angles([h, 0., 0., h])[2] - 90.).abs() < 1e-6);
}
