use anyhow::{Context, Result, ensure};
use rerun::{
    self as rr,
    blueprint::{
        Blueprint, BlueprintPanel, ContainerLike, Horizontal, SelectionPanel, Spatial2DView,
        Spatial3DView, Tabs, TimePanel, TimeSeriesView, Vertical, components::PanelState,
    },
};
use rimescope_core::{
    Scene,
    signals::{Signals, angles, correction, sample},
};

const APP: &str = "RimeScope Geometry";
#[path = "motion.rs"]
mod motion;
type Cameras = Vec<(String, &'static str)>;
fn layout() -> (Blueprint, Cameras) {
    let image = |label: &str, path: &str| -> ContainerLike {
        Spatial2DView::new(label)
            .with_origin(path.to_string())
            .into()
    };
    let plot = |label: &str, path: &str| -> ContainerLike {
        TimeSeriesView::new(label)
            .with_origin(path.to_string())
            .into()
    };
    let eyes = Horizontal::new([image("Front", "/front"), image("Rear", "/rear")]);
    let film = Vertical::new([eyes.into(), image("Panorama + predicted landmarks", "/erp")]);
    let mut paths = vec![];
    let mut tracked = |label: &str, root: &str, entity: &'static str| {
        let view: ContainerLike = Spatial3DView::new(label)
            .with_origin(root.to_string())
            .into();
        if let ContainerLike::View(v) = &view {
            paths.push((v.blueprint_path().to_string(), entity));
        }
        view
    };
    let maps = Vertical::new([
        Tabs::new([
            tracked("SLAM · Top", "/slam", "/slam/top"),
            tracked("Oblique", "/slam", "/slam/oblique"),
            tracked("Follow", "/slam", "/slam/follow"),
        ])
        .into(),
        tracked("3DGS · Virtual output", "/model", "/model/camera"),
    ]);
    let visual = Horizontal::new([film.into(), maps.into()]).with_column_shares(vec![0.56, 0.44]);
    let imu = Horizontal::new([
        plot("Gyro (deg/s)", "/gyro"),
        plot("Accel (m/s²)", "/accel"),
        plot("Exposure (ms)", "/shutter"),
    ]);
    let pose = Horizontal::new([
        Tabs::new([
            plot("Roll · deg", "/paired/roll"),
            plot("CurQ · deg", "/current"),
            plot("CurQ · Quaternion", "/cur_q"),
        ])
        .into(),
        Tabs::new([
            plot("Pitch · deg", "/paired/pitch"),
            plot("TarQ · deg", "/target"),
            plot("TarQ · Quaternion", "/tar_q"),
        ])
        .into(),
        Tabs::new([
            plot("Yaw · deg", "/paired/yaw"),
            plot("Correction (deg)", "/delta"),
        ])
        .into(),
    ]);
    (
        Blueprint::new(
            Vertical::new([visual.into(), imu.into(), pose.into()])
                .with_row_shares(vec![0.64, 0.18, 0.18]),
        )
        .with_auto_layout(false)
        .with_auto_views(false)
        .with_time_panel(
            TimePanel::new()
                .with_timeline("video")
                .with_loop_mode(rr::blueprint::components::LoopMode::All)
                .with_state(PanelState::Collapsed),
        )
        .with_selection_panel(SelectionPanel::new().with_state(PanelState::Collapsed))
        .with_blueprint_panel(BlueprintPanel::new().with_state(PanelState::Collapsed)),
        paths,
    )
}
fn column(
    rec: &rr::RecordingStream,
    path: &str,
    ts: &rr::TimeColumn,
    v: impl Iterator<Item = f64>,
) -> Result<()> {
    let color = match path.rsplit('/').next() {
        Some("CurQ") => rr::Color::from_rgb(69, 198, 252),
        Some("TarQ") => rr::Color::from_rgb(255, 171, 57),
        Some("X" | "roll") => rr::Color::from_rgb(210, 79, 62),
        Some("Y" | "pitch") => rr::Color::from_rgb(24, 157, 114),
        Some("Z" | "yaw") => rr::Color::from_rgb(58, 118, 222),
        Some("norm" | "W") => rr::Color::from_rgb(159, 100, 212),
        _ => rr::Color::from_rgb(223, 137, 36),
    };
    rec.log_static(path, &rr::SeriesLines::new().with_colors([color]))?;
    rec.send_columns(
        path,
        [ts.clone()],
        rr::Scalars::new(v).columns_of_unit_batches()?,
    )?;
    Ok(())
}
fn paired_branch(current: &[[f64; 3]], target: &[[f64; 3]]) -> [f64; 3] {
    match (current.first(), target.first()) {
        (Some(a), Some(b)) => std::array::from_fn(|i| {
            if i == 1 {
                0.
            } else {
                360. * ((a[i] - b[i]) / 360.).round()
            }
        }),
        _ => [0.; 3],
    }
}
#[test]
fn preserve_pose_difference() {
    assert_eq!(
        paired_branch(&[[95., -24., -179.]], &[[90., 0., 176.]]),
        [0., 0., -360.]
    );
}
fn unwrap_angles(a: &mut [[f64; 3]]) {
    for i in 1..a.len() {
        for k in [0, 2] {
            let delta = a[i][k] - a[i - 1][k];
            a[i][k] -= 360. * (delta / 360.).round();
        }
    }
}
fn log(rec: &rr::RecordingStream, s: &Scene, v: Signals, keys: bool) -> Result<()> {
    configure(rec, s)?;
    let first = s.frames.first().and_then(|f| f.timing).context("clock")?;
    let time = |us: i64, origin: i64| -> Result<i64> {
        let ns = us
            .checked_sub(origin)
            .and_then(|n| n.checked_mul(1000))
            .context("time overflow")?;
        ensure!(ns.abs_diff(0) < 60_000_000_000, "unexpected time range");
        Ok(ns)
    };
    let timeline = |values: Vec<i64>| rr::TimeColumn::new_duration_nanos("video", values);
    let imu = timeline(
        v.imu
            .iter()
            .map(|r| time(r.0, first[2]))
            .collect::<Result<_>>()?,
    );
    for (k, name) in ["X", "Y", "Z"].iter().enumerate() {
        column(
            rec,
            &format!("gyro/{name}"),
            &imu,
            v.imu.iter().map(|r| r.1[k]),
        )?;
        column(
            rec,
            &format!("accel/{name}"),
            &imu,
            v.imu.iter().map(|r| r.2[k]),
        )?;
    }
    column(
        rec,
        "accel/norm",
        &imu,
        v.imu.iter().map(|r| r.2[0].hypot(r.2[1]).hypot(r.2[2])),
    )?;
    let cur = timeline(
        v.current
            .iter()
            .map(|r| time(r.0, first[3]))
            .collect::<Result<_>>()?,
    );
    let mut current = v.current.iter().map(|r| angles(r.1)).collect::<Vec<_>>();
    let mut target = v.frames.iter().map(|r| angles(r.1)).collect::<Vec<_>>();
    unwrap_angles(&mut current);
    unwrap_angles(&mut target);
    let frames = timeline(
        s.frames
            .iter()
            .map(|f| time(f.timing.context("no key")?[4], first[4]))
            .collect::<Result<_>>()?,
    );
    // Align the branch cut once. Do not remove a physical pose difference.
    let branch = paired_branch(&current, &target);
    for (k, name) in ["roll", "pitch", "yaw"].iter().enumerate() {
        column(
            rec,
            &format!("paired/{name}/CurQ"),
            &cur,
            current.iter().map(|r| r[k]),
        )?;
        column(
            rec,
            &format!("paired/{name}/TarQ"),
            &frames,
            target.iter().map(|r| r[k] + branch[k]),
        )?;
        column(
            rec,
            &format!("current/{name}"),
            &cur,
            current.iter().map(|r| r[k]),
        )?;
        column(
            rec,
            &format!("target/{name}"),
            &frames,
            target.iter().map(|r| r[k]),
        )?;
    }
    column(rec, "shutter/ms", &frames, v.frames.iter().map(|r| r.2))?;
    for (k, name) in ["W", "X", "Y", "Z"].iter().enumerate() {
        column(
            rec,
            &format!("cur_q/{name}"),
            &cur,
            v.current.iter().map(|r| r.1[k]),
        )?;
        column(
            rec,
            &format!("tar_q/{name}"),
            &frames,
            v.frames.iter().map(|r| r.1[k]),
        )?;
    }
    let delta = s
        .frames
        .iter()
        .zip(&v.frames)
        .map(|(f, r)| -> Result<f64> {
            let clock = f.timing.context("no clock")?;
            Ok(correction(
                sample(&v.current, clock[3]).context("no current sample")?,
                r.1,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    column(rec, "delta/angle", &frames, delta.into_iter())?;
    let splats = rr::GaussianSplats3D::from_ply_file_contents(
        s.gaussians.as_deref().context("model missing")?,
        None,
    )?;
    let origin = crate::Origin::new(s);
    origin.record(rec)?;
    rec.log_static(
        "model/gaussians",
        &rr::Transform3D::from_translation(origin.point([0.; 3])),
    )?;
    rec.log_static("model/gaussians", &splats)?;
    let mut motion = motion::Playback::new(rec, s, &v.gps)?;
    let mut shown = 0;
    for (f, images) in s.frames.iter().zip(v.images) {
        let center = s.erp.centers.get(&f.index);

        let clock = f.timing.context("missing clock")?;
        let ns = time(clock[0], first[0])?;
        rec.set_duration_secs("video", ns as f64 * 1e-9);
        rec.set_time_sequence("frame", f.index);
        motion.frame(
            rec,
            clock[0],
            s.erp.output(f.index).map(|&c| origin.point(c)),
        )?;
        if center.is_some() {
            let p = s
                .poses
                .iter()
                .find(|p| Some(p.ns) == clock[0].checked_mul(1000))
                .context("missing pose")?;
            rec.log(
                "slam/camera",
                &rr::Transform3D::from_translation_rotation(
                    origin.point(p.position),
                    rr::Quaternion::from_xyzw(p.xyzw.map(|x| x as f32)),
                ),
            )?;
        } else {
            rec.log("slam/camera", &rr::Clear::flat())?;
        }
        if keys && center.is_none() {
            continue;
        }
        for (name, bytes) in ["front", "rear", "erp"].iter().zip(images) {
            rec.log(
                *name,
                &rr::EncodedImage::from_file_contents(bytes).with_media_type("image/jpeg"),
            )?;
        }
        let points = s
            .erp
            .pixels(f.index, &s.landmarks)
            .into_iter()
            .map(|uv| uv.map(|x| x * 1280. / 480.));
        rec.log(
            "erp/predicted",
            &rr::Points2D::new(points)
                .with_radii([rr::Radius::new_ui_points(0.8)])
                .with_colors([rr::Color::from_rgb(32, 235, 190)]),
        )?;
        shown += 1;
    }
    println!(
        "Geometry: {shown} displayed frames and {} pose keys",
        s.erp.centers.len()
    );
    Ok(())
}
pub fn view(
    source: &std::path::Path,
    s: &Scene,
    v: Signals,
    keys: bool,
    out: Option<&std::path::Path>,
) -> Result<()> {
    let builder = rr::RecordingStreamBuilder::new(APP);
    if let Some(path) = out {
        ensure!(!path.exists(), "refusing to overwrite recording");
        let rec = builder.save(path)?;
        log(&rec, s, v, keys)?;
        rec.flush_blocking()?;
        return Ok(());
    }
    let (rec, storage) = builder.memory()?;
    log(&rec, s, v, keys)?;
    rec.flush_blocking()?;
    crate::window::show(storage.take(), source)
}
// Rerun 0.47 has no high-level camera setter on Spatial3DView.
// Add the official EyeControls3D archetype to that view before activation.
fn configure(rec: &rr::RecordingStream, s: &Scene) -> Result<()> {
    use rr::external::{
        re_log_msg::LogMsg,
        re_sdk_types::blueprint::{
            archetypes::{EyeControls3D, LineGrid3D},
            components::Eye3DKind,
        },
    };
    let (blueprint, paths) = layout();
    let (tmp, buf) = rr::RecordingStreamBuilder::new(APP).memory()?;
    blueprint.send(&tmp, Default::default())?;
    tmp.flush_blocking()?;
    let mut messages = buf.take();
    let Some(LogMsg::BlueprintActivationCommand(command)) = messages.pop() else {
        anyhow::bail!("missing layout activation")
    };
    messages.retain(|m| m.store_id().is_blueprint());
    let (camera, extra) = rr::RecordingStreamBuilder::new(APP)
        .recording_id(command.blueprint_id.recording_id().clone())
        .blueprint()
        .memory()?;
    let pos = *s
        .erp
        .centers
        .values()
        .nth(s.erp.centers.len() / 2)
        .context("no ERP midpoint")?;
    let origin = crate::Origin::new(s);
    let pos = origin.offset(pos);
    let look: [f32; 3] = std::array::from_fn(|i| (pos[i] + s.erp.axes[2][i]) as f32);
    camera.set_time_sequence("blueprint", 0);
    let (up, level) = reference_plane(
        s.erp.axes[1],
        s.erp.centers.values().map(|&p| origin.offset(p)),
    )?;
    for (model_path, entity) in paths {
        let slam = entity.starts_with("/slam/");
        camera.log(
            format!("{model_path}/LineGrid3D"),
            &LineGrid3D::new()
                .with_visible(slam)
                .with_spacing(1.0f32)
                .with_plane(rr::components::Plane3D::new(up, level)),
        )?;
        camera.log(
            format!("{model_path}/EyeControls3D"),
            &EyeControls3D::new()
                .with_kind(Eye3DKind::FirstPerson)
                .with_tracking_entity(entity)
                .with_position(pos.map(|x| x as f32))
                .with_look_target(look)
                .with_eye_up(s.erp.axes[1].map(|x| -x as f32)),
        )?;
    }
    camera.flush_blocking()?;
    messages.extend(
        extra
            .take()
            .into_iter()
            .filter(|m| matches!(m, LogMsg::ArrowMsg(..))),
    );
    rec.send_blueprint(messages, command);
    Ok(())
}

#[test]
fn unwrap_boundary_preserves_pitch() {
    let mut a = [[179., 10., -179.], [-179., 11., 179.]];
    unwrap_angles(&mut a);
    assert_eq!(a[1], [181., 11., -181.]);
}

// The ERP down vector is -world_up. Elevation is illustrative, not a survey.
fn reference_plane(
    down: [f64; 3],
    centers: impl Iterator<Item = [f64; 3]>,
) -> Result<([f32; 3], f32)> {
    let n = down[0].hypot(down[1]).hypot(down[2]);
    ensure!(n.is_finite() && n > 1e-8, "invalid gravity axis");
    let up = down.map(|v| -v / n);
    let lowest = centers
        .map(|c| up[0] * c[0] + up[1] * c[1] + up[2] * c[2])
        .reduce(f64::min)
        .context("no cameras")?;
    Ok((up.map(|v| v as f32), (lowest - 1.) as f32))
}
#[test]
fn grid_is_horizontal_below_tilted_camera_path() -> Result<()> {
    let (up, d) = reference_plane([0., 4., 3.], [[0., 0., 0.], [1., 0.8, 0.6]].into_iter())?;
    assert_eq!(up, [0., -0.8, -0.6]);
    assert!((d + 2.).abs() < 1e-6);
    assert!((up[1] * 0.6 - up[2] * 0.8).abs() < 1e-6);
    Ok(())
}
