use anyhow::Result;
use rerun as rr;
use rimescope_core::Scene;

#[derive(Clone, Copy)]
struct Origin([f64; 3]);
impl Origin {
    fn new(s: &Scene) -> Self {
        Self(
            s.poses
                .first()
                .map(|p| p.position)
                .or_else(|| s.cameras.first().map(|p| p.center))
                .or_else(|| s.landmarks.first().copied())
                .unwrap_or_default(),
        )
    }
    fn offset(self, p: [f64; 3]) -> [f64; 3] {
        std::array::from_fn(|i| p[i] - self.0[i])
    }
    fn point(self, p: [f64; 3]) -> [f32; 3] {
        self.offset(p).map(|x| x as f32)
    }
    fn record(self, rec: &rr::RecordingStream) -> Result<()> {
        rec.log_static(
            "metadata/display_origin",
            &rr::TextDocument::new(format!("World origin: {:?}", self.0)),
        )?;
        Ok(())
    }
}
fn log(rec: &rr::RecordingStream, scene: &Scene) -> Result<()> {
    let origin = Origin::new(scene);
    origin.record(rec)?;
    if !scene.observations.is_empty() || scene.eye_scale.is_some() {
        use rr::blueprint::{
            Blueprint, Horizontal, Spatial2DView, Spatial3DView, TimePanel, TimeSeriesView,
            Vertical,
        };
        let stereo = Horizontal::new([
            Spatial2DView::new("Front · measured / predicted")
                .with_origin("/eye0")
                .into(),
            Spatial2DView::new("Rear · measured / predicted")
                .with_origin("/eye1")
                .into(),
        ]);
        let plots = Horizontal::new([
            Spatial3DView::new("SLAM").with_origin("/world").into(),
            TimeSeriesView::new("In-sample residuals · sensor px")
                .with_origin("/error_px")
                .into(),
        ]);
        Blueprint::new(Vertical::new([stereo.into(), plots.into()]))
            .with_auto_views(false)
            .with_time_panel(TimePanel::new().with_timeline("frame"))
            .send(rec, Default::default())?;
    }
    if let Some(bytes) = &scene.gaussians {
        let splats = rr::GaussianSplats3D::from_ply_file_contents(bytes, None)?;
        rec.log_static(
            "world/model",
            &rr::Transform3D::from_translation(origin.point([0.; 3])),
        )?;
        rec.log_static("world/model", &splats)?;
    }
    if !scene.cameras.is_empty() || !scene.colors.is_empty() {
        if !scene.landmarks.is_empty() {
            rec.log_static(
                "world/points",
                &rr::Points3D::new(scene.landmarks.iter().map(|&p| origin.point(p)))
                    .with_colors(
                        scene
                            .colors
                            .iter()
                            .map(|&[r, g, b]| rr::Color::from_rgb(r, g, b)),
                    )
                    .with_radii([rr::Radius::new_ui_points(2.)]),
            )?;
        }
        if scene.cameras.is_empty() {
            return Ok(());
        }
        rec.log_static(
            "world/centers",
            &rr::Points3D::new(scene.cameras.iter().map(|c| origin.point(c.center)))
                .with_colors([rr::Color::from_rgb(60, 162, 188)]),
        )?;
        for c in &scene.cameras {
            rec.set_time_sequence("image_id", i64::from(c.id));
            rec.log(
                "world/current",
                &rr::Transform3D::from_translation_mat3x3(
                    origin.point(c.center),
                    c.axes.map(|v| v.map(|x| x as f32)),
                ),
            )?;
            rec.log(
                "world/current/axis",
                &rr::Arrows3D::from_vectors([[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]])
                    .with_colors([
                        rr::Color::from_rgb(248, 87, 60),
                        rr::Color::from_rgb(40, 184, 116),
                        rr::Color::from_rgb(50, 116, 225),
                    ]),
            )?;
            rec.log(
                "world/current/label",
                &rr::Points3D::new([[0., 0., 0.]])
                    .with_labels([format!("{} · {} · {}", c.id, c.name, c.model)])
                    .with_show_labels(true),
            )?;
        }
        return Ok(());
    }
    if !scene.landmarks.is_empty() {
        rec.log_static(
            "world/landmarks",
            &rr::Points3D::new(scene.landmarks.iter().map(|&p| origin.point(p))),
        )?;
    }
    if !scene.poses.is_empty() {
        let path: Vec<_> = scene
            .poses
            .iter()
            .map(|p| origin.point(p.position))
            .collect();
        rec.log_static("world/trajectory", &rr::Points3D::new(path))?;
        for p in &scene.poses {
            rec.set_time_sequence("source_ns", p.ns);
            if let Some((idx, f)) = scene.frames.iter().enumerate().find(|(_, f)| {
                f.timing
                    .is_some_and(|v| v[0].checked_mul(1000) == Some(p.ns))
            }) {
                rec.set_time_sequence("frame", f.index);
                if let Some(ns) = scene.video_ns.get(idx) {
                    rec.set_duration_secs("video", *ns as f64 / 1e9);
                }
            } else {
                rec.disable_timeline("frame");
                rec.disable_timeline("video");
            }
            rec.log(
                "world/camera",
                &rr::Transform3D::from_translation_rotation(
                    origin.point(p.position),
                    rr::Quaternion::from_xyzw(p.xyzw.map(|x| x as f32)),
                ),
            )?;
            rec.log(
                "world/position",
                &rr::Points3D::new([origin.point(p.position)])
                    .with_colors([rr::Color::from_rgb(255, 110, 0)]),
            )?;
        }
    }
    for (idx, f) in scene.frames.iter().enumerate() {
        rec.set_time_sequence("frame", f.index);
        if let Some(ns) = scene.video_ns.get(idx) {
            rec.set_duration_secs("video", *ns as f64 / 1e9);
        }
        if let Some(t) = f.timing {
            rec.set_time_sequence(
                "source_ns",
                t[0].checked_mul(1000)
                    .ok_or_else(|| anyhow::anyhow!("time overflow"))?,
            );
            for (name, value) in ["eye1", "imu_center", "curq_center", "tarq_key"]
                .into_iter()
                .zip(&t[1..])
            {
                rec.log(
                    format!("timing/{name}_minus_eye0_us"),
                    &rr::Scalars::new([(i128::from(*value) - i128::from(t[0])) as f64]),
                )?;
            }
            if let Some(ns) = scene.video_ns.get(idx) {
                let origin = scene.frames[0]
                    .timing
                    .ok_or_else(|| anyhow::anyhow!("missing time origin"))?[0];
                let drift = i128::from(*ns) - (i128::from(t[0]) - i128::from(origin)) * 1000;
                rec.log(
                    "timing/video_minus_source_us",
                    &rr::Scalars::new([drift as f64 / 1000.0]),
                )?;
            }
        }
        if !scene.observations.is_empty() || scene.eye_scale.is_some() {
            for eye in 0..2 {
                let group = format!("eye{eye}");
                if let Some(images) = scene.eye_jpeg.get(idx) {
                    rec.log(
                        format!("{group}/image"),
                        &rr::EncodedImage::from_file_contents(images[eye as usize].clone())
                            .with_media_type("image/jpeg"),
                    )?;
                }
                let scale = scene.eye_scale.map_or([1., 1.], |k| k[eye as usize]);
                let map =
                    |p: [f32; 2]| -> [f32; 2] { std::array::from_fn(|i| (p[i] + 0.5) * scale[i]) };
                let obs = scene
                    .observations
                    .get(&(f.index, eye))
                    .map_or(&[][..], Vec::as_slice);
                rec.log(
                    format!("{group}/measured"),
                    &rr::Points2D::new(obs.iter().map(|v| map(v.observed)))
                        .with_colors([rr::Color::from_rgb(22, 210, 112)]),
                )?;
                rec.log(
                    format!("{group}/predicted"),
                    &rr::Points2D::new(obs.iter().map(|v| map(v.prediction)))
                        .with_colors([rr::Color::from_rgb(65, 128, 255)]),
                )?;
                rec.log(
                    format!("{group}/residual"),
                    &rr::LineStrips2D::new(
                        obs.iter().map(|v| vec![map(v.observed), map(v.prediction)]),
                    )
                    .with_colors([rr::Color::from_rgb(255, 65, 48)]),
                )?;
                if !obs.is_empty() {
                    let mut errors: Vec<_> = obs.iter().map(|v| v.error()).collect();
                    errors.sort_by(f32::total_cmp);
                    for (name, p) in [("p50", 50), ("p95", 95), ("max", 100)] {
                        rec.log(
                            format!("error_px/{group}/{name}"),
                            &rr::Scalars::new([errors[(errors.len() - 1) * p / 100] as f64]),
                        )?;
                    }
                }
            }
        }
        if let Some(rgb) = scene.preview.get(idx) {
            rec.log("preview", &rr::Image::from_rgb24(rgb.clone(), [480, 240]))?;
        }
        if !scene.erp.centers.is_empty() {
            let points = scene.erp.pixels(f.index, &scene.landmarks);
            rec.log(
                "preview/predicted",
                &rr::Points2D::new(points)
                    .with_colors([rr::Color::from_rgb(40, 245, 210)])
                    .with_radii([rr::Radius::new_ui_points(1.1)]),
            )?;
            if let Some(c) = scene.erp.output(f.index) {
                rec.log(
                    "world/erp_center",
                    &rr::Points3D::new([origin.point(*c)])
                        .with_colors([rr::Color::from_rgb(40, 245, 210)]),
                )?;
            } else {
                rec.log("world/erp_center", &rr::Clear::flat())?;
            }
        }
        for (name, v) in &f.metrics {
            rec.log(format!("metrics/{name}"), &rr::Scalars::new([*v]))?;
        }
        if let Some(pair) = f.pair {
            rec.log(
                "exposures",
                &rr::TextLog::new(format!("pair={pair:?}, views={:?}", f.views)),
            )?;
        }
    }
    Ok(())
}
fn ranked(points: &[rimescope_core::HeldPoint]) -> Vec<&rimescope_core::HeldPoint> {
    let (mut scored, mut missing): (Vec<_>, Vec<_>) =
        points.iter().partition(|h| h.error_deg.is_some());
    scored.sort_by(|a, b| {
        b.error_deg
            .unwrap_or_default()
            .total_cmp(&a.error_deg.unwrap_or_default())
            .then_with(|| (a.frame, a.eye, a.track).cmp(&(b.frame, b.eye, b.track)))
    });
    missing.sort_by_key(|p| (p.frame, p.eye, p.track));
    scored.truncate(100);
    scored.extend(missing.into_iter().take(100));
    scored
}
#[test]
fn ranks_before_truncation_and_keeps_untriangulated_separate() {
    let mut held: Vec<_> = (0..110)
        .map(|i| rimescope_core::HeldPoint {
            frame: 0,
            eye: 0,
            track: i,
            observed: [0.; 2],
            predicted: None,
            xyz: None,
            parallax_deg: None,
            error_deg: Some(i as f64),
            incidence_deg: None,
            first_row: 0.,
            support: 1,
            row_delta_us: 0.,
        })
        .collect();
    held[1].error_deg = None;
    let r = ranked(&held);
    assert_eq!(
        (r.len(), r[0].track, r[99].track, r[100].track),
        (101, 109, 10, 1)
    );
}
pub fn held_view(
    source: &std::path::Path,
    scene: &Scene,
    output: Option<&std::path::Path>,
) -> Result<()> {
    use rr::blueprint::{Blueprint, Horizontal, Spatial2DView, Spatial3DView, TimePanel, Vertical};
    let builder = rr::RecordingStreamBuilder::new("RimeScope held endpoints");
    let (rec, storage) = if let Some(path) = output {
        anyhow::ensure!(!path.exists(), "refusing to overwrite recording");
        (builder.save(path)?, None)
    } else {
        let (rec, store) = builder.memory()?;
        (rec, Some(store))
    };
    let eyes = Horizontal::new([
        Spatial2DView::new("Eye 0").with_origin("/eye0").into(),
        Spatial2DView::new("Eye 1").with_origin("/eye1").into(),
    ]);
    Blueprint::new(Vertical::new([
        eyes.into(),
        Spatial3DView::new("Held point and camera · model units")
            .with_origin("/world")
            .into(),
    ]))
    .with_auto_views(false)
    .with_time_panel(TimePanel::new().with_timeline("rank"))
    .send(&rec, Default::default())?;
    let origin = Origin::new(scene);
    origin.record(&rec)?;
    rec.log_static(
        "world/map",
        &rr::Points3D::new(scene.landmarks.iter().map(|&v| origin.point(v)))
            .with_radii([rr::Radius::new_ui_points(1.)])
            .with_colors([rr::Color::from_rgb(112, 136, 150)]),
    )?;
    rec.log_static(
        "world/path",
        &rr::Points3D::new(scene.poses.iter().map(|p| origin.point(p.position)))
            .with_colors([rr::Color::from_rgb(122, 211, 244)]),
    )?;
    let orange = rr::Color::from_rgb(250, 114, 35);
    let green = rr::Color::from_rgb(60, 232, 142);
    let rows = ranked(&scene.held);
    let limit = rows.len();
    println!("Showing {limit} of {} held endpoints", scene.held.len());
    for (rank, h) in rows.into_iter().enumerate() {
        let idx = scene
            .frames
            .binary_search_by_key(&h.frame, |f| f.index)
            .map_err(|_| anyhow::anyhow!("missing frame"))?;
        let ns = scene.frames[idx]
            .timing
            .and_then(|t| t[0].checked_mul(1000))
            .ok_or_else(|| anyhow::anyhow!("missing frame time"))?;
        rec.set_time_sequence("rank", rank as i64 + 1);
        let label = format!(
            "{} · frame {} · eye {} · track {} · {}",
            rank + 1,
            h.frame,
            h.eye,
            h.track,
            h.error_deg
                .map_or("untriangulated".into(), |v| format!("{v:.2}°"))
        );
        println!(
            "{label} xy={:?} px={:?} parallax_deg={:?} row_us={:.1} support={}",
            h.observed,
            h.pixel_error(),
            h.parallax_deg,
            h.row_delta_us,
            h.support
        );
        if let Ok(i) = scene.poses.binary_search_by_key(&ns, |p| p.ns) {
            rec.log(
                "world/front",
                &rr::Points3D::new([origin.point(scene.poses[i].position)])
                    .with_colors([green])
                    .with_labels(["Front pose"])
                    .with_show_labels(true),
            )?;
        } else {
            rec.log("world/front", &rr::Clear::flat())?;
        }
        if let Some(p) = h.xyz {
            rec.log(
                "world/held",
                &rr::Points3D::new([origin.point(p)])
                    .with_radii([rr::Radius::new_ui_points(6.)])
                    .with_colors([orange])
                    .with_labels([label.clone()])
                    .with_show_labels(true),
            )?;
        } else {
            rec.log("world/held", &rr::Clear::flat())?;
        }
        for eye in 0..2 {
            if let Some(images) = scene.eye_jpeg.get(idx) {
                rec.log(
                    format!("eye{eye}/image"),
                    &rr::EncodedImage::from_file_contents(images[eye].clone())
                        .with_media_type("image/jpeg"),
                )?;
            }
            let series = format!("eye{eye}/held");
            if eye != usize::from(h.eye) {
                for name in ["observed", "prediction"] {
                    rec.log(format!("{series}/{name}"), &rr::Clear::flat())?;
                }
                continue;
            }
            let scale = scene.eye_scale.map_or([1., 1.], |k| k[eye]);
            let pixel = |p: [f32; 2]| [(p[0] + 0.5) * scale[0], (p[1] + 0.5) * scale[1]];
            let uv = pixel(h.observed);
            rec.log(
                format!("{series}/observed"),
                &rr::Points2D::new([uv])
                    .with_radii([rr::Radius::new_ui_points(5.)])
                    .with_colors([green])
                    .with_labels([label.clone()])
                    .with_show_labels(true),
            )?;
            if let Some(p) = h.predicted {
                rec.log(
                    format!("{series}/prediction"),
                    &rr::Arrows2D::from_vectors([[pixel(p)[0] - uv[0], pixel(p)[1] - uv[1]]])
                        .with_origins([uv])
                        .with_colors([orange]),
                )?;
            } else {
                rec.log(format!("{series}/prediction"), &rr::Clear::flat())?;
            }
        }
    }
    rec.flush_blocking()?;
    if let Some(store) = storage {
        window::show(store.take(), source)?;
    }
    Ok(())
}
pub fn view(
    source: &std::path::Path,
    scene: &Scene,
    output: Option<&std::path::Path>,
) -> Result<()> {
    let builder = rr::RecordingStreamBuilder::new("RimeScope");
    if let Some(path) = output {
        anyhow::ensure!(!path.exists(), "refusing to overwrite recording");
        let rec = builder.save(path)?;
        log(&rec, scene)?;
        rec.flush_blocking()?;
        return Ok(());
    }
    let (rec, storage) = builder.memory()?;
    log(&rec, scene)?;
    rec.flush_blocking()?;
    window::show(storage.take(), source)
}
pub mod compare;
pub mod geometry;
pub mod window;

#[test]
fn shared_origin_preserves_relative_centimeters() {
    let scene = Scene {
        landmarks: vec![[500000., 0., 0.], [500000.01, 0., 0.]],
        ..Default::default()
    };
    let o = Origin::new(&scene);
    assert_eq!(o.point(scene.landmarks[0]), [0.; 3]);
    assert_eq!(o.point(scene.landmarks[1])[0], 0.01);
}
