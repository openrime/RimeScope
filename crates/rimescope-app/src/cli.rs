use anyhow::{Context, Result};
fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let path = std::path::PathBuf::from(
        args.next()
            .context("usage: rimescope-cli INPUT [MEDIA_ROOT]")?,
    );
    if path == std::path::Path::new("inspect") {
        return rimescope_io::media::inspect(args.next().context("inspect FILE")?.as_ref());
    }
    let s = rimescope_io::load(&path)?;
    if let Some(root) = args.next() {
        let video = rimescope_io::verify_video(&path, root.as_ref())?;
        rimescope_io::timing::audit(&s, &video)?;
    }
    println!(
        "clock={} frames={} candidates={} poses={} landmarks={} model_bytes={}",
        s.clock,
        s.frames.len(),
        s.frames.iter().map(|f| f.views.len()).sum::<usize>(),
        s.poses.len(),
        s.landmarks.len(),
        s.gaussians.as_ref().map_or(0, Vec::len)
    );
    Ok(())
}
