use anyhow::{Context, Result};
use rerun::{
    self as rr,
    blueprint::{
        Blueprint, Horizontal, Spatial2DView, TimePanel, TimeSeriesView, Vertical,
        components::{LoopMode, PanelState},
    },
};
use rimescope_core::Scene;
use std::path::Path;

pub fn show(
    source: &Path,
    [a, b]: [Scene; 2],
    crop: Option<[usize; 2]>,
    models: [String; 2],
) -> Result<()> {
    let (rec, storage) = rr::RecordingStreamBuilder::new("RimeScope A/B").memory()?;
    let mode = crop.map_or_else(|| "preview".into(), |[x, y]| format!("1:1 crop at {x},{y}"));
    let image = |label: &str, path: &str| Spatial2DView::new(label).with_origin(path.to_owned());
    let pair = Horizontal::new([
        image(&format!("A · {}", &models[0][..12]), "/a").into(),
        image(&format!("B · {}", &models[1][..12]), "/b").into(),
    ]);
    let plots = Horizontal::new([
        image("Absolute RGB difference × 8", "/diff").into(),
        TimeSeriesView::new("Mean absolute RGB difference (0–255)")
            .with_origin("/error")
            .into(),
    ]);
    let stack = Spatial2DView::new(format!("Locked A above B · {mode}")).with_origin("/locked");
    let layout = rr::blueprint::Tabs::new([
        Vertical::new([pair.into(), plots.into()]).into(),
        stack.into(),
    ]);
    Blueprint::new(layout)
        .with_blueprint_panel(
            rr::blueprint::BlueprintPanel::new().with_state(PanelState::Collapsed),
        )
        .with_selection_panel(
            rr::blueprint::SelectionPanel::new().with_state(PanelState::Collapsed),
        )
        .with_auto_views(false)
        .with_auto_layout(false)
        .with_time_panel(
            TimePanel::new()
                .with_timeline("video")
                .with_loop_mode(LoopMode::All)
                .with_state(PanelState::Collapsed),
        )
        .send(&rec, Default::default())?;
    for (((f, ns), mut x), y) in a
        .frames
        .iter()
        .zip(a.video_ns)
        .zip(a.preview)
        .zip(b.preview)
    {
        rec.set_time_sequence("frame", f.index);
        rec.set_duration_secs("video", ns as f64 * 1e-9);
        rec.set_time_sequence("source_us", f.timing.context("clock")?[0]);
        let mut sum = 0u64;
        let diff = x
            .iter()
            .zip(&y)
            .map(|(a, b)| {
                let d = a.abs_diff(*b);
                sum += u64::from(d);
                d.saturating_mul(8)
            })
            .collect::<Vec<_>>();
        rec.log(
            "error/rgb",
            &rr::Scalars::new([sum as f64 / x.len() as f64]),
        )?;
        rec.log("a", &rr::Image::from_rgb24(x.clone(), [480, 240]))?;
        rec.log("b", &rr::Image::from_rgb24(y.clone(), [480, 240]))?;
        rec.log("diff", &rr::Image::from_rgb24(diff, [480, 240]))?;
        x.extend(y);
        rec.log("locked", &rr::Image::from_rgb24(x, [480, 480]))?;
    }
    rec.flush_blocking()?;
    crate::window::show(storage.take(), source)
}
pub fn models(dirs: [std::path::PathBuf; 2], labels: [String; 2]) -> Result<()> {
    let (rec, storage) =
        rr::RecordingStreamBuilder::new("RimeScope · Independent camera views").memory()?;
    let a = rr::blueprint::Spatial3DView::new(format!("A · {}", labels[0])).with_origin("/a");
    let b = rr::blueprint::Spatial3DView::new(format!("B · {}", labels[1])).with_origin("/b");
    Blueprint::new(Horizontal::new([a.into(), b.into()]))
        .with_auto_views(false)
        .send(&rec, Default::default())?;
    for (path, dir) in ["a", "b"].into_iter().zip(&dirs) {
        let bytes = std::fs::read(dir.join("model.ply"))?;
        rec.log_static(
            path,
            &rr::GaussianSplats3D::from_ply_file_contents(&bytes, None)?,
        )?;
    }
    rec.flush_blocking()?;
    crate::window::show(storage.take(), &dirs[0])
}
