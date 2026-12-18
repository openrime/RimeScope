//! Pixel-center coordinates, right/down/forward camera axes.
use std::f64::consts::{PI, TAU};
#[derive(Clone, Copy)]
pub enum Model {
    Pinhole,
    FisheyeMei {
        xi: f64,
        radial: [f64; 2],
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
fn distort([x, y]: [f64; 2], [a, b]: [f64; 2], [p, q]: [f64; 2]) -> [f64; 2] {
    let r = x * x + y * y;
    let k = 1. + r * (a + b * r);
    [
        x * k + 2. * p * x * y + q * (r + 2. * x * x),
        y * k + p * (r + 2. * y * y) + 2. * q * x * y,
    ]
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
                distort([x / (z + xi), y / (z + xi)], radial, tangential)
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
                let mut uv = [x, y];
                for _ in 0..32 {
                    let [a, b] = distort(uv, radial, tangential);
                    uv[0] += x - a;
                    uv[1] += y - b;
                }
                let r = uv[0] * uv[0] + uv[1] * uv[1];
                let k = (xi + (1. + (1. - xi * xi) * r).sqrt()) / (1. + r);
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
    pub axes: [[f64; 3]; 3],
    pub centers: std::collections::BTreeMap<i64, [f64; 3]>,
}
impl Panorama {
    pub fn pixels(&self, frame: i64, points: &[[f32; 3]]) -> Vec<[f32; 2]> {
        let Some(c) = self.centers.get(&frame) else {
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
                    .map(|a| (0..3).map(|i| a[i] * (p[i] as f64 - c[i])).sum());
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
            radial: [0.01, 0.001],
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
                radial: [0.; 2],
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
