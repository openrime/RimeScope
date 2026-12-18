use anyhow::{Context, Result};
fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1).peekable();
    let root = if args.next_if(|v| v == "--media-root").is_some() {
        Some(args.next().context("missing trusted media root")?)
    } else {
        None
    };
    let path = std::path::PathBuf::from(
        args.next()
            .context("usage: rimescope [--media-root DIR] INPUT [NEW.rrd]")?,
    );
    let mut scene = rimescope_io::load(&path)?;
    if let Some(root) = root {
        let video = rimescope_io::verify_video(&path, root.as_ref())?;
        rimescope_io::media::preview(&mut scene, &video)?;
    }
    let output = args.next().map(std::path::PathBuf::from);
    anyhow::ensure!(args.next().is_none(), "too many arguments");
    rimescope_rerun::view(&scene, output.as_deref())
}
