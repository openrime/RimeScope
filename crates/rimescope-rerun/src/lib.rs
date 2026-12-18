use anyhow::Result;
use rerun as rr;
use rimescope_core::Scene;

fn log(rec: &rr::RecordingStream, scene: &Scene) -> Result<()> {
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
        rec.log_static("world/model", &splats)?;
    }
    if !scene.cameras.is_empty() || !scene.colors.is_empty() {
        if !scene.landmarks.is_empty() {
            rec.log_static(
                "world/points",
                &rr::Points3D::new(scene.landmarks.iter().copied())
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
            &rr::Points3D::new(scene.cameras.iter().map(|c| c.center))
                .with_colors([rr::Color::from_rgb(60, 162, 188)]),
        )?;
        for c in &scene.cameras {
            rec.set_time_sequence("image_id", i64::from(c.id));
            rec.log(
                "world/current",
                &rr::Transform3D::from_translation_mat3x3(c.center, c.axes),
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
            &rr::Points3D::new(scene.landmarks.iter().copied()),
        )?;
    }
    if !scene.poses.is_empty() {
        let path: Vec<_> = scene.poses.iter().map(|p| p.position).collect();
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
                    p.position,
                    rr::Quaternion::from_xyzw(p.xyzw),
                ),
            )?;
            rec.log(
                "world/position",
                &rr::Points3D::new([p.position]).with_colors([rr::Color::from_rgb(255, 110, 0)]),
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
            if let Some(c) = scene.erp.centers.get(&f.index) {
                rec.log(
                    "world/erp_center",
                    &rr::Points3D::new([c.map(|x| x as f32)])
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
