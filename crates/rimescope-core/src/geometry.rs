//! Pixel-center coordinates, right/down/forward camera axes.
use std::f64::consts::{PI, TAU};
#[derive(Clone, Copy)]
pub enum Model {
    Pinhole,
    FisheyeMei {
        xi: f64,
        radial: [f64; 5],
        tangential: [f64; 2],
    },
    KannalaBrandt {
        coeff: [f64; 4],
        max_theta: f64,
    },
    Equirectangular,
}
#[derive(Clone, Copy)]
pub struct Camera {
    pub model: Model,
    pub size: [u32; 2],
    pub focal: [f64; 2],
    pub principal: [f64; 2],
    pub readout_us: f64,
}
fn unit([x, y, z]: [f64; 3]) -> Option<[f64; 3]> {
    let n = x.hypot(y).hypot(z);
    (n > 1e-12 && n.is_finite()).then_some([x / n, y / n, z / n])
}
fn distort([x, y]: [f64; 2], [a, b, c, d, e]: [f64; 5], [p, q]: [f64; 2]) -> ([f64; 2], [f64; 3]) {
    let r = x * x + y * y;
    let k = 1. + r * (a + r * (b + r * (c + r * (d + r * e))));
    let g = 2. * (a + r * (2. * b + r * (3. * c + r * (4. * d + r * 5. * e))));
    let xy = x * y * g + 2. * (p * x + q * y);
    (
        [
            x * k + 2. * p * x * y + q * (r + 2. * x * x),
            y * k + p * (r + 2. * y * y) + 2. * q * x * y,
        ],
        [
            k + x * x * g + 2. * p * y + 6. * q * x,
            xy,
            k + y * y * g + 6. * p * y + 2. * q * x,
        ],
    )
}
fn regular([a, b, c]: [f64; 3]) -> bool {
    let det = a * c - b * b;
    a > 0. && det.is_finite() && det > 1e-12
}
fn undistort(target: [f64; 2], radial: [f64; 5], tangential: [f64; 2]) -> Option<[f64; 2]> {
    // Start on the optical axis. Only accept steps that lower the residual
    // and keep the distortion Jacobian positive definite.
    let mut uv = [0.; 2];
    for _ in 0..32 {
        let ([x, y], j @ [a, b, c]) = distort(uv, radial, tangential);
        if !regular(j) {
            return None;
        }
        let (dx, dy) = (x - target[0], y - target[1]);
        let residual = dx.hypot(dy);
        if residual < 1e-12 {
            return Some(uv);
        }
        let det = a * c - b * b;
        uv = (0..16).find_map(|i| {
            let s = 0.5f64.powi(i) / det;
            let trial = [uv[0] - s * (c * dx - b * dy), uv[1] - s * (a * dy - b * dx)];
            let ([u, v], jac) = distort(trial, radial, tangential);
            (regular(jac) && (u - target[0]).hypot(v - target[1]) < residual).then_some(trial)
        })?;
    }
    None
}
fn poly(t: f64, [a, b, c, d]: [f64; 4]) -> f64 {
    let u = t * t;
    t * (1. + u * (a + u * (b + u * (c + u * d))))
}
impl Camera {
    pub fn valid_pixel(&self, p: [f64; 2]) -> bool {
        p.iter()
            .zip(self.size)
            .all(|(&v, n)| v >= -0.5 && v < n as f64 - 0.5)
    }
    pub fn row_offset_us(&self, row: f64) -> Option<f64> {
        if !self.readout_us.is_finite()
            || matches!(self.model, Model::Equirectangular)
            || !self.valid_pixel([0., row])
        {
            return None;
        }
        Some(((row + 0.5) / self.size[1] as f64 - 0.5) * self.readout_us)
    }
    pub fn project(&self, ray: [f64; 3]) -> Option<[f64; 2]> {
        if !matches!(self.model, Model::Equirectangular)
            && self.focal.iter().any(|f| !f.is_finite() || *f <= 0.)
        {
            return None;
        }
        let [x, y, z] = unit(ray)?;
        let v = match self.model {
            Model::Equirectangular => {
                let p = [
                    (x.atan2(z) / TAU + 0.5).rem_euclid(1.) * self.size[0] as f64 - 0.5,
                    (y.asin() / PI + 0.5) * self.size[1] as f64 - 0.5,
                ];
                return self.valid_pixel(p).then_some(p);
            }
            Model::Pinhole => {
                if z <= 0. {
                    return None;
                }
                [x / z, y / z]
            }
            Model::FisheyeMei {
                xi,
                radial,
                tangential,
            } => {
                if z + xi <= 1e-10 || 1. + xi * z <= 0. {
                    return None;
                }
                let (uv, j) = distort([x / (z + xi), y / (z + xi)], radial, tangential);
                if !regular(j) {
                    return None;
                }
                uv
            }
            Model::KannalaBrandt { coeff, max_theta } => {
                let r = x.hypot(y);
                let t = r.atan2(z);
                if t > max_theta || t >= PI {
                    return None;
                }
                let k = if r > 1e-12 { poly(t, coeff) / r } else { 1. };
                [x * k, y * k]
            }
        };
        let p = std::array::from_fn(|i| self.principal[i] + v[i] * self.focal[i]);
        self.valid_pixel(p).then_some(p)
    }
    pub fn unproject(&self, p: [f64; 2]) -> Option<[f64; 3]> {
        if !self.valid_pixel(p)
            || (!matches!(self.model, Model::Equirectangular)
                && self.focal.iter().any(|f| !f.is_finite() || *f <= 0.))
        {
            return None;
        }
        let [x, y]: [f64; 2] = std::array::from_fn(|i| (p[i] - self.principal[i]) / self.focal[i]);
        let ray = match self.model {
            Model::Equirectangular => {
                let a = ((p[0] + 0.5) / self.size[0] as f64 - 0.5) * TAU;
                let b = ((p[1] + 0.5) / self.size[1] as f64 - 0.5) * PI;
                [a.sin() * b.cos(), b.sin(), a.cos() * b.cos()]
            }
            Model::Pinhole => [x, y, 1.],
            Model::FisheyeMei {
                xi,
                radial,
                tangential,
            } => {
                let uv = undistort([x, y], radial, tangential)?;
                let r = uv[0] * uv[0] + uv[1] * uv[1];
                let disc = 1. + (1. - xi * xi) * r;
                if !disc.is_finite() || disc <= 0. {
                    return None;
                }
                let k = (xi + disc.sqrt()) / (1. + r);
                [k * uv[0], k * uv[1], k - xi]
            }
            Model::KannalaBrandt { coeff, max_theta } => {
                let r = x.hypot(y);
                if r < 1e-12 {
                    return Some([0., 0., 1.]);
                }
                let (mut l, mut h) = (0., max_theta);
                for _ in 0..48 {
                    let t = (l + h) * 0.5;
                    if poly(t, coeff) < r { l = t } else { h = t }
                }
                [x * l.sin() / r, y * l.sin() / r, l.cos()]
            }
        };
        let ray = unit(ray)?;
        let uv = self.project(ray)?;
        ((uv[0] - p[0]).hypot(uv[1] - p[1]) < 1e-5).then_some(ray)
    }
}
#[derive(Default)]
pub struct Panorama {
    /// Dense output samples, kept separate from sparse capture keys.
    pub frame_centers: std::collections::BTreeMap<i64, [f64; 3]>,
    pub rear: std::collections::BTreeMap<i64, [f64; 3]>,
    pub baseline_source: Option<String>,
    pub camera_digest: Option<String>,
    pub axes: [[f64; 3]; 3],
    pub centers: std::collections::BTreeMap<i64, [f64; 3]>,
}
impl Panorama {
    pub fn output(&self, frame: i64) -> Option<&[f64; 3]> {
        self.frame_centers
            .get(&frame)
            .or_else(|| self.centers.get(&frame))
    }
    pub fn pixels(&self, frame: i64, points: &[[f64; 3]]) -> Vec<[f32; 2]> {
        let Some(c) = self.output(frame) else {
            return vec![];
        };
        let camera = Camera {
            model: Model::Equirectangular,
            size: [480, 240],
            focal: [1.; 2],
            principal: [0.; 2],
            readout_us: 0.,
        };
        points
            .iter()
            .filter_map(|p| {
                let ray = self
                    .axes
                    .map(|a| (0..3).map(|i| a[i] * (p[i] - c[i])).sum());
                camera.project(ray).map(|uv| uv.map(|v| (v + 0.5) as f32))
            })
            .collect()
    }
}
#[test]
fn camera_roundtrip() {
    for model in [
        Model::Pinhole,
        Model::FisheyeMei {
            xi: 1.2,
            radial: [0.01, 0.001, 0., 0., 0.],
            tangential: [0.001, -0.001],
        },
        Model::KannalaBrandt {
            coeff: [0.01, 0.002, 0., 0.],
            max_theta: 1.9,
        },
        Model::Equirectangular,
    ] {
        let c = Camera {
            model,
            size: [1024, 512],
            focal: [220., 220.],
            principal: [511.5, 255.5],
            readout_us: 15360.,
        };
        for v in [[0., 0., 1.], [0.8, -0.5, 1.], [-0.4, 0.4, 1.]] {
            let r = unit(v).unwrap();
            let p = c.project(v).unwrap();
            let back = c.unproject(p).unwrap();
            assert!((0..3).all(|i| (r[i] - back[i]).abs() < 1e-7))
        }
        assert!(c.project([0.; 3]).is_none());
        assert!(c.unproject([-10., 0.]).is_none());
        if matches!(model, Model::Equirectangular) {
            assert!(c.row_offset_us(0.).is_none());
            assert_eq!(c.project([0., 0., -1.]), Some([-0.5, 255.5]));
        } else {
            assert_eq!(c.row_offset_us(0.), Some(-7665.));
            assert_eq!(c.row_offset_us(511.), Some(7665.));
        }
    }
}
#[test]
fn no_stale_overlay() {
    let p = Panorama {
        axes: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        centers: [(4, [1., 0., 0.])].into(),
        ..Default::default()
    };
    let xyz = [[1., 0., 2.], [2., 0., 0.]];
    assert_eq!(p.pixels(4, &xyz), [[240., 120.], [360., 120.]]);
    assert!(p.pixels(5, &xyz).is_empty());
}
#[test]
fn analytical_rays_and_readout() {
    let mut c = Camera {
        size: [800, 400],
        focal: [100., 100.],
        principal: [399.5, 199.5],
        readout_us: 15360.,
        model: Model::Pinhole,
    };
    for (model, x) in [
        (Model::Pinhole, 100.),
        (
            Model::FisheyeMei {
                xi: 1.,
                radial: [0.; 5],
                tangential: [0.; 2],
            },
            100. * (2f64.sqrt() - 1.),
        ),
        (
            Model::KannalaBrandt {
                coeff: [0.; 4],
                max_theta: 1.7,
            },
            25. * PI,
        ),
        (Model::Equirectangular, 100.),
    ] {
        c.model = model;
        let Some([u, v]) = c.project([1., 0., 1.]) else {
            panic!("missing projection")
        };
        assert!((u - 399.5 - x).abs() < 1e-7 && (v - 199.5).abs() < 1e-7);
        assert_eq!(c.project([0.; 3]), None);
    }
    c.model = Model::Pinhole;
    assert_eq!(c.row_offset_us(99.5), Some(-3840.));
    assert_eq!(c.row_offset_us(299.5), Some(3840.));
    assert_eq!(c.project([1., 1., -1.]), None);
    c.focal[0] = 0.;
    assert_eq!(c.project([0., 0., 1.]), None);
}
#[test]
fn mei_fifth_order_and_invalid_branches() {
    let mut camera = Camera {
        size: [2048, 2048],
        focal: [400.; 2],
        principal: [1023.5; 2],
        readout_us: 0.,
        model: Model::FisheyeMei {
            xi: 1.2,
            radial: [0.2, 0., 0., 0., 0.5],
            tangential: [0., 0.],
        },
    };
    let angle = 104f64.to_radians();
    let ray = [angle.sin(), 0., angle.cos()];
    let p = camera.project(ray).unwrap();
    let r = ray[0] / (1.2 + ray[2]);
    assert!((p[0] - 1023.5 - 400. * r * (1. + 0.2 * r * r + 0.5 * r.powi(10))).abs() < 1e-8);
    let back = camera.unproject(p).unwrap();
    assert!((back[2] - ray[2]).abs() < 1e-10);
    camera.model = Model::FisheyeMei {
        xi: 2.,
        radial: [0.; 5],
        tangential: [0.; 2],
    };
    assert!(camera.unproject([1423.5, 1023.5]).is_none());
    camera.model = Model::FisheyeMei {
        xi: 1.,
        radial: [-0.5, 0., 0., 0., 0.],
        tangential: [0.; 2],
    };
    assert!(camera.project([1., 0., 0.]).is_none());
}
