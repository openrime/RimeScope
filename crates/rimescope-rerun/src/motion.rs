//! Display cameras only. Never feed interpolated samples into reprojection or measurements.
use anyhow::{Context, Result, ensure};
use rerun as rr;
use rimescope_core::Scene;
type V = [f32; 3];
type Axes = [V; 3];
fn add(a: V, b: V, k: f32) -> V {
    std::array::from_fn(|i| a[i] + b[i] * k)
}
fn norm(a: V) -> f32 {
    a[0].hypot(a[1]).hypot(a[2])
}

#[derive(Clone, Copy)]
struct Key {
    us: i64,
    mid: V,
    front: V,
}
fn sample(keys: &[Key], us: i64) -> Option<Key> {
    match keys.binary_search_by_key(&us, |p| p.us) {
        Ok(i) => Some(keys[i]),
        Err(i) => {
            let a = keys.get(i.checked_sub(1)?)?;
            let b = keys.get(i)?;
            let span = b.us.checked_sub(a.us)?;
            if !(1..=200_000).contains(&span) {
                return None;
            }
            let t = (us - a.us) as f32 / span as f32;
            let mix = |a, b| add(a, add(b, a, -1.), t);
            Some(Key {
                us,
                mid: mix(a.mid, b.mid),
                front: mix(a.front, b.front),
            })
        }
    }
}

fn camera(pos: V, axes: Axes) -> rr::Transform3D {
    rr::Transform3D::from_translation_mat3x3(pos, axes)
}

pub(super) struct Playback {
    keys: Vec<Key>,
    axes: Axes,
    oblique: Axes,
    past: Vec<V>,
}
impl Playback {
    pub(super) fn new(rec: &rr::RecordingStream, s: &Scene) -> Result<Self> {
        let mut keys = vec![];
        for f in &s.frames {
            if let Some(mid) = s.erp.centers.get(&f.index) {
                let us = f.timing.context("missing camera clock")?[0];
                let p = s
                    .poses
                    .iter()
                    .find(|p| Some(p.ns) == us.checked_mul(1000))
                    .context("missing camera pose")?;
                keys.push(Key {
                    us,
                    mid: mid.map(|x| x as f32),
                    front: p.position,
                });
            }
        }
        ensure!(
            keys.windows(2).all(|w| w[0].us < w[1].us),
            "non-monotonic pose times"
        );
        let start = keys.first().context("empty route")?.front;
        let end = keys.last().context("empty route")?.front;
        let focus = add(start, add(end, start, -1.), 0.5);
        let radius = keys
            .iter()
            .map(|p| norm(add(p.front, focus, -1.)))
            .fold(3., f32::max);
        let axes = s.erp.axes.map(|v| v.map(|x| x as f32));
        let [right, down, forward] = axes;
        let top = [forward, right, down];
        let oblique = [
            forward,
            add(right.map(|x| x * 0.6), down, -0.8),
            add(down.map(|x| x * 0.6), right, 0.8),
        ];
        // Virtual RDF viewpoints, independent of the physical fisheye intrinsics.
        for path in ["slam/top", "slam/oblique", "slam/follow", "model/camera"] {
            rec.log_static(
                path,
                &rr::Pinhole::from_focal_length_and_resolution([640., 640.], [1280., 640.])
                    .with_image_plane_distance(0.001),
            )?;
        }
        for (path, basis) in [("slam/top", top), ("slam/oblique", oblique)] {
            rec.log_static(path, &camera(add(focus, basis[2], -1.55 * radius), basis))?;
        }
        rec.log_static(
            "slam/map",
            &rr::Points3D::new(s.landmarks.iter().copied())
                .with_radii([rr::Radius::new_ui_points(1.)])
                .with_colors([rr::Color::from_rgb(127, 155, 173)]),
        )?;
        rec.log_static(
            "slam/path",
            &rr::LineStrips3D::new([keys.iter().map(|k| k.front).collect::<Vec<_>>()])
                .with_radii([rr::Radius::new_ui_points(2.)])
                .with_colors([rr::Color::from_rgb(84, 108, 148)]),
        )?;
        rec.log_static(
            "slam/ends",
            &rr::Points3D::new([start, end])
                .with_labels(["Start", "End"])
                .with_show_labels(true)
                .with_radii([rr::Radius::new_ui_points(4.)])
                .with_colors([
                    rr::Color::from_rgb(10, 167, 146),
                    rr::Color::from_rgb(81, 94, 195),
                ]),
        )?;
        Ok(Self {
            axes,
            keys,
            oblique,
            past: vec![],
        })
    }
    pub(super) fn frame(&mut self, rec: &rr::RecordingStream, us: i64) -> Result<()> {
        let Some(p) = sample(&self.keys, us) else {
            for path in ["slam/eyes", "slam/heading", "model/camera", "slam/follow"] {
                rec.log(path, &rr::Clear::flat())?;
            }
            self.past.clear();
            rec.log("slam/traveled", &rr::Clear::flat())?;
            return Ok(());
        };
        rec.log("model/camera", &camera(p.mid, self.axes))?;
        rec.log(
            "slam/follow",
            &camera(add(p.mid, self.oblique[2], -5.), self.oblique),
        )?;
        let z = add(p.front, p.mid, -1.);
        let rear = add(p.mid, z, -1.);
        let orange = rr::Color::from_rgb(249, 105, 24);
        rec.log(
            "slam/eyes",
            &rr::Points3D::new([rear, p.front])
                .with_radii([rr::Radius::new_ui_points(5.)])
                .with_colors([rr::Color::from_rgb(47, 134, 245), orange]),
        )?;
        rec.log(
            "slam/heading",
            &rr::Arrows3D::from_vectors([z.map(|x| x * 1.2 / norm(z).max(0.01))])
                .with_origins([p.mid])
                .with_radii([rr::Radius::new_ui_points(2.5)])
                .with_colors([orange]),
        )?;
        self.past.push(p.front);
        if self.past.len() > 1 {
            rec.log(
                "slam/traveled",
                &rr::LineStrips3D::new([self.past.clone()])
                    .with_colors([rr::Color::from_rgb(0, 189, 154)])
                    .with_radii([rr::Radius::new_ui_points(3.)]),
            )?;
        }
        Ok(())
    }
}

#[test]
fn display_only_interpolates_short_bracketed_gaps() {
    let key = |us, x| Key {
        us,
        mid: [x, 0., 0.],
        front: [x, 0., 0.13],
    };
    let k = [key(0, 0.), key(133333, 2.), key(400000, 4.)];
    assert_eq!(sample(&k, 133333).unwrap().mid, k[1].mid);
    assert!((sample(&k, 33333).unwrap().front[0] - 0.5).abs() < 1e-4);
    for us in [-1, 300000, 400001] {
        assert!(sample(&k, us).is_none());
    }
}
