//! Horizontal registration for short windows. Scale is never fitted.
pub type Fix = (i64, f64, f64, i32, i32, i32);
pub struct Overlay {
    pub points: Vec<(i64, [f32; 3])>,
    pub yaw: f64,
    pub rms: f64,
    pub gps_m: f64,
    pub slam_units: f64,
}
type P = [f64; 2];
fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}
fn length(p: P) -> f64 {
    p[0].hypot(p[1])
}
fn mean(a: &[P]) -> P {
    std::array::from_fn(|k| a.iter().map(|p| p[k]).sum::<f64>() / a.len() as f64)
}
fn distance(a: &[P]) -> f64 {
    a.windows(2).map(|p| length(sub(p[1], p[0]))).sum()
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

pub fn register(
    rows: &[(i64, Fix, [f64; 3])],
    [right, down, forward]: [[f64; 3]; 3],
) -> Option<Overlay> {
    if rows.len() < 3 {
        return None;
    }
    let lat = rows[0].1.1.to_radians();
    let lon = rows[0].1.2;
    let w = (1. - 0.00669437999014 * lat.sin().powi(2)).sqrt();
    let east = 6378137. * lat.cos() / w;
    let north = 6378137. * (1. - 0.00669437999014) / w.powi(3);
    let mut gps = vec![];
    let mut slam = vec![];
    let mut height = 0.;
    for &(_, (_, a, b, fix, _, ms), pos) in rows {
        if !(2..=3).contains(&fix)
            || !(0..86400000).contains(&ms)
            || !(a.abs() <= 90. && b.abs() <= 180.)
            || (a == 0. && b == 0.)
        {
            return None;
        }
        gps.push([
            ((b - lon + 180.).rem_euclid(360.) - 180.).to_radians() * east,
            (a.to_radians() - lat) * north,
        ]);
        slam.push([dot(pos, right), dot(pos, forward)]);
        height += dot(pos, down);
    }
    height /= rows.len() as f64;
    for (p, t) in gps.windows(2).zip(rows.windows(2)) {
        let dt = t[1].0.checked_sub(t[0].0)?;
        if dt <= 0 || length(sub(p[1], p[0])) > 60. * dt as f64 / 1e6 {
            return None;
        }
    }
    let g = mean(&gps);
    let s = mean(&slam);
    let mut a = 0.;
    let mut b = 0.;
    for (&p, &q) in gps.iter().zip(&slam) {
        let [x, y] = sub(p, g);
        let [u, v] = sub(q, s);
        a += x * u + y * v;
        b += x * v - y * u;
    }
    let count = rows.len() as f64;
    if a.hypot(b) < count * 0.25 || length(sub(*gps.last()?, gps[0])) < 2. {
        return None;
    }
    let yaw = b.atan2(a);
    let (sn, cs) = yaw.sin_cos();
    let mut err = 0.;
    let mut points = vec![];
    for ((&p, &q), r) in gps.iter().zip(&slam).zip(rows) {
        let [x, y] = sub(p, g);
        let xy = [s[0] + cs * x - sn * y, s[1] + sn * x + cs * y];
        err += length(sub(xy, q)).powi(2);
        let v = std::array::from_fn(|i| {
            (xy[0] * right[i] + xy[1] * forward[i] + height * down[i]) as f32
        });
        points.push((r.0, v));
    }
    Some(Overlay {
        points,
        yaw: yaw.to_degrees(),
        rms: (err / count).sqrt(),
        gps_m: distance(&gps),
        slam_units: distance(&slam),
    })
}
#[test]
fn preserves_metric_mismatch_and_rejects_bad_fixes() {
    let axes = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    let mut rows: Vec<_> = (0..4)
        .map(|i| {
            (
                i * 1000000,
                (i, 0., 1. + i as f64 * 0.00001, 3, 0, i as i32 * 1000),
                [0., 0., 2. * i as f64],
            )
        })
        .collect();
    let fit = register(&rows, axes).unwrap();
    assert!((fit.yaw - 90.).abs() < 1e-5);
    assert!((fit.gps_m - 3.3396).abs() < 0.001 && fit.rms > 0.9);
    assert!((fit.points[3].1[2] - fit.points[0].1[2] - 3.3396).abs() < 0.001);
    rows[2].1.3 = 0;
    assert!(register(&rows, axes).is_none());
    rows[2].1.3 = 3;
    rows[2].1.2 = -1.;
    assert!(register(&rows, axes).is_none());
}
