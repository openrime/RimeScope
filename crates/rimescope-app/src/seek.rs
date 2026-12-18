//! Opt-in diagnostic. Drive the ordinary player, wait for the rendered viewport
//! before advancing, and never write camera imagery to disk.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) struct Audit {
    reference: Vec<Reference>,
    targets: Vec<(i64, u64)>,
    index: usize,
    started: Instant,
    displayed: Option<([i64; 2], Receiver<()>)>,
    success: Arc<AtomicBool>,
}
impl Audit {
    pub(super) fn new(
        movie: &Movie,
        success: Arc<AtomicBool>,
        bundle: Option<&Path>,
    ) -> Result<Self> {
        anyhow::ensure!(
            movie.video.len() == 2 && movie.pts_us.len() >= 23,
            "expected a dual recording with indexed PTS"
        );
        let (scene, data) = if let Some(path) = bundle {
            let s = rimescope_io::load(path)?;
            let v = rimescope_io::replay::replay(path, &s)?;
            (Some(s), Some(v))
        } else {
            (None, None)
        };
        let times = if let Some(s) = &scene {
            s.frames
                .iter()
                .map(|f| f.timing.map(|t| t[0]).context("source time"))
                .collect::<Result<Vec<_>>>()?
        } else {
            movie.pts_us.clone()
        };
        anyhow::ensure!(
            times.len() >= 23 && times.windows(2).all(|w| w[0] < w[1]),
            "need at least 23 ordered frames"
        );
        let mut reference = vec![];
        let mut seed = 87u32;
        let mut ids = vec![0, times.len() / 2, times.len() - 1];
        while ids.len() < 23 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let i = seed as usize % times.len();
            if !ids.contains(&i) {
                ids.push(i)
            }
        }
        if let (Some(s), Some(v)) = (scene, data) {
            for &i in &ids {
                reference.push(Reference::new(&s, &v, i)?);
            }
        }
        let targets = ids
            .into_iter()
            .map(|i| {
                let adjacent = if i + 1 < times.len() { i + 1 } else { i - 1 };
                (times[i], times[i].abs_diff(times[adjacent]))
            })
            .collect();
        println!(
            "target_us,front_us,rear_us,interval_us,render_ms{}",
            if reference.is_empty() {
                ""
            } else {
                ",frame,rear_target_us,imu_center_us,curq_center_us,tarq_key_us,correction_deg,front_mae,rear_mae"
            }
        );
        Ok(Self {
            targets,
            reference,
            index: 0,
            started: Instant::now(),
            displayed: None,
            success,
        })
    }
    pub(super) fn seek(&self) -> f64 {
        self.targets[self.index].0.saturating_sub(10).max(0) as f64 / 1e6
    }
    pub(super) fn rendered(&mut self, ctx: &egui::Context, batch: &Batch) {
        if let Some(r) = self.reference.get_mut(self.index) {
            for (k, p) in batch.iter().enumerate() {
                r.mae[k] = difference(&r.images[k], &p.rgb);
            }
        }
        let (tx, rx) = mpsc::channel();
        self.displayed = Some(([batch[0].us, batch[1].us], rx));
        ctx.request_screenshot(move |image| {
            if !image.pixels().is_empty() {
                let _ = tx.send(());
            }
        });
    }
    pub(super) fn advance(&mut self, ctx: &egui::Context, status: &str) -> bool {
        ctx.request_repaint_after(Duration::from_millis(10));
        if self.started.elapsed() > Duration::from_secs(20) {
            eprintln!("seek timeout: {status}");
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return false;
        }
        let Some((pts, rx)) = &self.displayed else {
            return false;
        };
        if rx.try_recv().is_err() {
            return false;
        }
        let (target, dt) = self.targets[self.index];
        let mut columns = String::new();
        let bad = if let Some(r) = self.reference.get(self.index) {
            let [front, rear, imu, cur, tar] = r.clock;
            columns = format!(
                ",{},{rear},{imu},{cur},{tar},{:.5},{:.3},{:.3}",
                r.frame, r.angle, r.mae[0], r.mae[1]
            );
            pts[0].abs_diff(front) > 2
                || pts[1].abs_diff(rear) > 2
                || r.mae.iter().any(|&x| x > 12.)
        } else {
            false
        };
        println!(
            "{target},{},{},{dt},{}{columns}",
            pts[0],
            pts[1],
            self.started.elapsed().as_millis()
        );
        if bad || pts.iter().any(|p| p.abs_diff(target) > dt) {
            eprintln!("frame, query or image mismatch");
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return false;
        }
        self.index += 1;
        self.displayed = None;
        if self.index == self.targets.len() {
            self.success.store(true, Ordering::Release);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return false;
        }
        self.started = Instant::now();
        true
    }
}
struct Reference {
    frame: i64,
    clock: [i64; 5],
    angle: f64,
    images: [Vec<u8>; 2],
    mae: [f64; 2],
}
impl Reference {
    fn new(
        s: &rimescope_core::Scene,
        v: &rimescope_core::signals::Signals,
        i: usize,
    ) -> Result<Self> {
        let clock = s.frames[i].timing.context("missing timing")?;
        let cur = rimescope_core::signals::sample(&v.current, clock[3])
            .context("unavailable orientation")?;
        let angle = rimescope_core::signals::correction(cur, v.frames[i].1);
        let imu = v.imu.partition_point(|p| p.0 < clock[2]);
        anyhow::ensure!(
            v.imu.get(imu).is_some_and(
                |p| p.0 == clock[2] || (imu > 0 && p.0.abs_diff(v.imu[imu - 1].0) <= 5000)
            ),
            "uncovered IMU query"
        );
        let mut images = [vec![], vec![]];
        for (k, ref_image) in images.iter_mut().enumerate() {
            let decoder =
                image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(&v.images[i][k]))?;
            anyhow::ensure!(
                image::ImageDecoder::dimensions(&decoder) == (640, 640),
                "expected 640 square preview"
            );
            *ref_image = image::DynamicImage::from_decoder(decoder)?
                .resize_exact(512, 512, image::imageops::FilterType::Triangle)
                .into_rgb8()
                .into_raw();
        }
        Ok(Self {
            frame: s.frames[i].index,
            clock,
            angle,
            images,
            mae: [0.; 2],
        })
    }
}
fn difference(a: &[u8], b: &[u8]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return f64::INFINITY;
    }
    a.iter()
        .zip(b)
        .map(|(x, y)| u64::from(x.abs_diff(*y)))
        .sum::<u64>() as f64
        / a.len() as f64
}
#[test]
fn mismatched_pixels_are_detected() {
    assert_eq!(difference(&[10, 20], &[20, 40]), 15.);
    assert!(difference(&[1], &[]).is_infinite());
}
