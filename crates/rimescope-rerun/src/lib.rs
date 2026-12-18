use anyhow::Result;
use rerun as rr;
use rimescope_core::Scene;

fn log(rec: &rr::RecordingStream, scene: &Scene) -> Result<()> {
    if let Some(bytes) = &scene.gaussians {
        let splats = rr::GaussianSplats3D::from_ply_file_contents(bytes, None)?;
        rec.log_static("world/model", &splats)?;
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
            if let Some(f) = scene.frames.iter().find(|f| {
                f.timing
                    .is_some_and(|v| v[0].checked_mul(1000) == Some(p.ns))
            }) {
                rec.set_time_sequence("frame", f.index);
            } else {
                rec.disable_timeline("frame");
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
        if let Some(t) = f.timing {
            rec.set_time_sequence(
                "source_ns",
                t[0].checked_mul(1000)
                    .ok_or_else(|| anyhow::anyhow!("time overflow"))?,
            );
        }
        if let Some(rgb) = scene.preview.get(idx) {
            rec.log("preview", &rr::Image::from_rgb24(rgb.clone(), [480, 240]))?;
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
pub fn view(scene: &Scene, output: Option<&std::path::Path>) -> Result<()> {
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
    let token = re_viewer::MainThreadToken::i_promise_i_am_on_the_main_thread();
    rr::native_viewer::show(token, storage.take()).map_err(|e| anyhow::anyhow!("{e}"))
}
