mod graphs;
mod player;
use anyhow::{Context, Result};
fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1).peekable();
    let geometry = args.next_if(|a| a == "geometry").is_some();
    let keys = args.next_if(|v| v == "--keys").is_some();
    let root = if args.next_if(|v| v == "--media-root").is_some() {
        Some(args.next().context("missing trusted media root")?)
    } else {
        None
    };
    let path = std::path::PathBuf::from(
        args.next()
            .context("usage: rimescope [--media-root DIR] INPUT [NEW.rrd]")?,
    );
    if path == std::path::Path::new("video") {
        return player::run(
            args.next().context("video FILE")?.as_ref(),
            args.map(|v| v.to_string_lossy().into_owned()).collect(),
        );
    }
    let mut scene = rimescope_io::load(&path)?;
    if geometry {
        let v = rimescope_io::replay::replay(&path, &scene)?;
        let out = args.next().map(std::path::PathBuf::from);
        anyhow::ensure!(
            args.next().is_none() && root.is_none(),
            "geometry [--keys] BUNDLE [NEW.rrd]"
        );
        return rimescope_rerun::geometry::view(&path, &scene, v, keys, out.as_deref());
    }
    if let Some(root) = root {
        let video = rimescope_io::verify_video(&path, root.as_ref())?;
        rimescope_io::media::preview(&mut scene, &video)?;
    }
    if keys {
        anyhow::ensure!(
            !scene.erp.centers.is_empty(),
            "no ERP cameras in this bundle"
        );
        let mut keep = vec![];
        scene.frames.retain(|f| {
            let key = scene.erp.centers.contains_key(&f.index);
            keep.push(key);
            key
        });
        let mut i = 0;
        scene.preview.retain(|_| {
            i += 1;
            keep[i - 1]
        });
        let mut j = 0;
        scene.video_ns.retain(|_| {
            j += 1;
            keep[j - 1]
        });
        println!(
            "ERP keys={} landmarks={}",
            scene.frames.len(),
            scene.landmarks.len()
        );
    }
    let output = args.next().map(std::path::PathBuf::from);
    anyhow::ensure!(args.next().is_none(), "too many arguments");
    rimescope_rerun::view(&path, &scene, output.as_deref())
}
