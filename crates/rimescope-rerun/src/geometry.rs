use anyhow::{Context, Result, ensure};
use rerun::{
    self as rr,
    blueprint::{
        Blueprint, BlueprintPanel, ContainerLike, Horizontal, SelectionPanel, Spatial2DView,
        Spatial3DView, TimePanel, TimeSeriesView, Vertical, components::PanelState,
    },
};
use rimescope_core::{
    Scene,
    signals::{Signals, angles, correction, sample},
};

const APP: &str = "RimeScope Geometry";
fn layout() -> (Blueprint, String) {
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
    let model: ContainerLike = Spatial3DView::new("3DGS | reconstructed scene")
        .with_origin("/model")
        .into();
    let path = match &model {
        ContainerLike::View(v) => v.blueprint_path().to_string(),
        _ => unreachable!(),
    };
    let maps = Vertical::new([
        Spatial3DView::new("SLAM | track and landmarks")
            .with_origin("/slam")
            .into(),
        model,
    ]);
    let visual = Horizontal::new([film.into(), maps.into()]).with_column_shares(vec![0.56, 0.44]);
    let imu = Horizontal::new([
        plot("Gyro (deg/s)", "/gyro"),
        plot("Accel (m/s²)", "/accel"),
        plot("Exposure (ms)", "/shutter"),
    ]);
    let pose = Horizontal::new([
        plot("CurQ (deg)", "/current"),
        plot("TarQ (deg)", "/target"),
        plot("Correction (deg)", "/delta"),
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
                .with_state(PanelState::Collapsed),
        )
        .with_selection_panel(SelectionPanel::new().with_state(PanelState::Collapsed))
        .with_blueprint_panel(BlueprintPanel::new().with_state(PanelState::Collapsed)),
        path,
    )
}
fn column(
    rec: &rr::RecordingStream,
    path: &str,
    ts: &rr::TimeColumn,
    v: impl Iterator<Item = f64>,
) -> Result<()> {
    let color = match path.rsplit('/').next() {
        Some("X" | "roll") => rr::Color::from_rgb(210, 79, 62),
        Some("Y" | "pitch") => rr::Color::from_rgb(24, 157, 114),
        Some("Z" | "yaw") => rr::Color::from_rgb(58, 118, 222),
        Some("norm") => rr::Color::from_rgb(159, 100, 212),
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
    for (k, name) in ["roll", "pitch", "yaw"].iter().enumerate() {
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
    rec.log_static("model/gaussians", &splats)?;
    rec.log_static(
        "slam/map",
        &rr::Points3D::new(s.landmarks.iter().copied())
            .with_radii([rr::Radius::new_ui_points(1.)])
            .with_colors([rr::Color::from_rgb(145, 167, 181)]),
    )?;
    let track = s.poses.iter().map(|p| p.position).collect::<Vec<_>>();
    rec.log_static(
        "slam/path",
        &rr::LineStrips3D::new([track]).with_colors([rr::Color::from_rgb(118, 148, 190)]),
    )?;
    let mut past = vec![];
    let mut shown = 0;
    for (f, images) in s.frames.iter().zip(v.images) {
        let center = s.erp.centers.get(&f.index);
        if keys && center.is_none() {
            continue;
        }
        let clock = f.timing.context("missing clock")?;
        let ns = time(clock[0], first[0])?;
        rec.set_duration_secs("video", ns as f64 * 1e-9);
        rec.set_time_sequence("frame", f.index);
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
        if let Some(c) = center {
            let p = s
                .poses
                .iter()
                .find(|p| Some(p.ns) == clock[0].checked_mul(1000))
                .context("missing camera")?;
            past.push(p.position);
            let mid = c.map(|x| x as f32);
            let rear = std::array::from_fn::<_, 3, _>(|i| 2. * mid[i] - p.position[i]);
            let z = std::array::from_fn::<_, 3, _>(|i| p.position[i] - mid[i]);
            let tip = |k: f32| std::array::from_fn::<_, 3, _>(|i| mid[i] + k * z[i]);
            rec.log(
                "slam/camera",
                &rr::Transform3D::from_translation_rotation(
                    p.position,
                    rr::Quaternion::from_xyzw(p.xyzw),
                ),
            )?;
            rec.log(
                "slam/eyes",
                &rr::Points3D::new([p.position, rear])
                    .with_colors([
                        rr::Color::from_rgb(255, 150, 50),
                        rr::Color::from_rgb(80, 200, 255),
                    ])
                    .with_radii([rr::Radius::new_ui_points(4.)]),
            )?;
            rec.log(
                "slam/axes",
                &rr::LineStrips3D::new([[p.position, tip(4.)], [rear, tip(-4.)]]).with_colors([
                    rr::Color::from_rgb(255, 150, 50),
                    rr::Color::from_rgb(80, 200, 255),
                ]),
            )?;
            rec.log(
                "model/position",
                &rr::Points3D::new([mid])
                    .with_radii([rr::Radius::new_ui_points(4.)])
                    .with_colors([rr::Color::from_rgb(255, 160, 45)]),
            )?;
            if past.len() > 1 {
                rec.log(
                    "slam/traveled",
                    &rr::LineStrips3D::new([past.clone()])
                        .with_colors([rr::Color::from_rgb(80, 241, 189)])
                        .with_radii([rr::Radius::new_ui_points(2.)]),
                )?;
            }
        } else {
            for path in ["slam/eyes", "slam/axes", "slam/camera", "model/position"] {
                rec.log(path, &rr::Clear::flat())?;
            }
        }
        shown += 1;
    }
    println!(
        "Geometry: {shown} displayed frames and {} pose keys",
        past.len()
    );
    Ok(())
}
pub fn view(s: &Scene, v: Signals, keys: bool, out: Option<&std::path::Path>) -> Result<()> {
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
    let token = re_viewer::MainThreadToken::i_promise_i_am_on_the_main_thread();
    let runtime = tokio::runtime::Runtime::new()?;
    let (tx, rx) = re_log_channel::log_channel(re_log_channel::LogSource::Sdk);
    for m in storage.take() {
        tx.send(m.into())
            .map_err(|_| anyhow::anyhow!("viewer disconnected"))?;
    }
    drop(tx);
    re_viewer::run_native_app(
        token,
        Box::new(move |cc| {
            let opts = re_viewer::StartupOptions {
                persist_state: false,
                check_for_updates_on_startup: Some(false),
                ..Default::default()
            };
            let mut app = re_viewer::App::new(
                token,
                re_build_info::cargo_build_info!(),
                re_viewer::AppEnvironment::Custom("RimeScope".into()),
                opts,
                cc,
                None,
                re_viewer::AsyncRuntimeHandle::new_native(runtime.handle().clone()),
            );
            if app.agent_panel_open() {
                app.toggle_agent_panel();
            }
            app.add_log_receiver(rx);
            Ok(Box::new(app))
        }),
        None,
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
// Rerun 0.47 has no high-level camera setter on Spatial3DView.
// Add the official EyeControls3D archetype to that view before activation.
fn configure(rec: &rr::RecordingStream, s: &Scene) -> Result<()> {
    use rr::external::{
        re_log_msg::LogMsg,
        re_sdk_types::blueprint::{archetypes::EyeControls3D, components::Eye3DKind},
    };
    let (blueprint, model_path) = layout();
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
    let look: [f32; 3] = std::array::from_fn(|i| (pos[i] + s.erp.axes[2][i]) as f32);
    camera.set_time_sequence("blueprint", 0);
    camera.log(
        format!("{model_path}/EyeControls3D"),
        &EyeControls3D::new()
            .with_kind(Eye3DKind::FirstPerson)
            .with_position(pos.map(|x| x as f32))
            .with_look_target(look)
            .with_eye_up(s.erp.axes[1].map(|x| -x as f32)),
    )?;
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
