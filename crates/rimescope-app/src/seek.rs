//! Opt-in diagnostic. Drive the ordinary player, wait for the rendered viewport
//! before advancing, and never write camera imagery to disk.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) struct Audit {
    targets: Vec<(i64, u64)>,
    index: usize,
    started: Instant,
    displayed: Option<([i64; 2], Receiver<()>)>,
    success: Arc<AtomicBool>,
}
impl Audit {
    pub(super) fn new(movie: &Movie, success: Arc<AtomicBool>) -> Result<Self> {
        anyhow::ensure!(
            movie.video.len() == 2 && movie.pts_us.len() >= 23,
            "expected a dual recording with indexed PTS"
        );
        let times = &movie.pts_us;
        let mut seed = 87u32;
        let mut ids = vec![0, times.len() / 2, times.len() - 1];
        while ids.len() < 23 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let i = seed as usize % times.len();
            if !ids.contains(&i) {
                ids.push(i)
            }
        }
        let targets = ids
            .into_iter()
            .map(|i| {
                let adjacent = if i + 1 < times.len() { i + 1 } else { i - 1 };
                (times[i], times[i].abs_diff(times[adjacent]))
            })
            .collect();
        println!("target_us,front_us,rear_us,interval_us,render_ms");
        Ok(Self {
            targets,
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
        println!(
            "{target},{},{},{dt},{}",
            pts[0],
            pts[1],
            self.started.elapsed().as_millis()
        );
        if pts.iter().any(|p| p.abs_diff(target) > dt) {
            eprintln!("outside frame tolerance");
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
