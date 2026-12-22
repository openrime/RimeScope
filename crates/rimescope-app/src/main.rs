mod audit;
mod depth;
mod graphs;
mod lab;
mod player;
mod shelf;
mod wipe;
use anyhow::{Context, Result};
fn main() -> Result<()> {
    if matches!(
        std::env::args_os()
            .nth(1)
            .as_deref()
            .and_then(|s| s.to_str()),
        Some("--version" | "-V")
    ) {
        println!("rimescope {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let mut args = std::env::args_os().skip(1).peekable();
    if args.peek().is_none() {
        return lab::show(args);
    }
    if args.next_if(|a| a == "held").is_some() {
        let path =
            std::path::PathBuf::from(args.next().context(
                "held BUNDLE [--bottom] [--track ID] [--pixel FRAME EYE X Y] [OUTPUT.rrd]",
            )?);
        let mut scene = rimescope_io::load(&path)?;
        if args.next_if(|a| a == "--bottom").is_some() {
            scene.held.retain(|h| h.first_row >= 0.75);
        }
        if args.next_if(|a| a == "--track").is_some() {
            let id: u32 = args
                .next()
                .context("expected track ID")?
                .to_string_lossy()
                .parse()?;
            scene.held.retain(|h| h.track == id);
        }
        if args.next_if(|a| a == "--pixel").is_some() {
            let mut next = || {
                args.next()
                    .map(|v| v.to_string_lossy().into_owned())
                    .context("expected frame, eye and sensor x/y")
            };
            let frame: i64 = next()?.parse()?;
            let eye: u8 = next()?.parse()?;
            let x: f32 = next()?.parse()?;
            let y: f32 = next()?.parse()?;
            anyhow::ensure!(
                x.is_finite() && y.is_finite() && eye < 2,
                "invalid pixel query"
            );
            scene.held.retain(|h| h.frame == frame && h.eye == eye);
            let distance =
                |h: &rimescope_core::HeldPoint| (h.observed[0] - x).hypot(h.observed[1] - y);
            scene
                .held
                .sort_by(|a, b| distance(a).total_cmp(&distance(b)));
            scene.held.truncate(1);
        }
        anyhow::ensure!(!scene.held.is_empty(), "no matching held endpoints");
        let out = args.next().map(std::path::PathBuf::from);
        anyhow::ensure!(args.next().is_none(), "unexpected option");
        return rimescope_rerun::held_view(&path, &scene, out.as_deref());
    }
    if args.next_if(|a| a == "models").is_some() {
        let a = std::path::PathBuf::from(args.next().context("models RUN_A RUN_B")?);
        let b = std::path::PathBuf::from(args.next().context("missing second run")?);
        anyhow::ensure!(args.next().is_none(), "unexpected argument");
        let labels = rimescope_io::runner::compare_runs([&a, &b])?;
        return rimescope_rerun::compare::models([a, b], labels);
    }
    if args.next_if(|a| a == "lab").is_some() {
        return lab::show(args);
    }
    if args.next_if(|a| a == "compare").is_some() {
        let research = args.next_if(|v| v == "--research").is_some();
        let visual = args.next_if(|v| v == "--visual-only").is_some();
        let wipe = args.next_if(|v| v == "--wipe").is_some();
        let mut path = || {
            args.next()
                .map(std::path::PathBuf::from)
                .context("compare ROOT A B [X Y]")
        };
        let root = path()?;
        let a = path()?;
        let b = path()?;
        let crop = match (args.next(), args.next(), args.next()) {
            (None, None, None) => None,
            (Some(x), Some(y), None) => {
                Some([x.to_string_lossy().parse()?, y.to_string_lossy().parse()?])
            }
            _ => anyhow::bail!("compare ROOT A B [X Y]"),
        };
        anyhow::ensure!(
            !visual || (research && wipe),
            "--visual-only requires --research and --wipe"
        );
        let (scenes, models) = if visual {
            rimescope_io::compare::visual_pair([&a, &b], &root, crop)?
        } else {
            rimescope_io::compare::pair([&a, &b], &root, crop, research)?
        };
        if wipe {
            return wipe::show(
                scenes,
                models,
                crop,
                rimescope_io::compare::identity(&a)?.0,
                visual,
            );
        }
        return rimescope_rerun::compare::show(&a, scenes, crop, models);
    }
    let geometry = args.next_if(|a| a == "geometry").is_some();
    let keys = args.next_if(|v| v == "--keys").is_some();
    let root = if args.next_if(|v| v == "--media-root").is_some() {
        Some(args.next().context("missing trusted media root")?)
    } else {
        None
    };
    let types = ["rimv", "lrp", "insv", "osv", "mp4", "mov"];
    let path = if let Some(file) = args.next() {
        std::path::PathBuf::from(file)
    } else if let Some(file) = rfd::FileDialog::new()
        .add_filter("Camera recording", &types)
        .add_filter("Rerun recording", &["rrd"])
        .pick_file()
    {
        file
    } else {
        return Ok(());
    };
    if path
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("rrd"))
    {
        return rimescope_rerun::window::reopen(&path);
    }
    if path.is_file()
        && path
            .extension()
            .is_some_and(|x| types.iter().any(|t| x.eq_ignore_ascii_case(t)))
    {
        return player::run(&path, vec![]);
    }
    if path == std::path::Path::new("video") {
        return player::run(
            args.next().context("video FILE")?.as_ref(),
            args.map(|v| v.to_string_lossy().into_owned()).collect(),
        );
    }
    if path.join("scores.json").is_file() && !path.join("manifest.json").is_file() {
        let links = if args.next_if(|a| a == "--links").is_some() {
            Some(std::path::PathBuf::from(
                args.next().context("expected observation links")?,
            ))
        } else {
            None
        };
        let surface = if args.next_if(|a| a == "--surface").is_some() {
            Some(std::path::PathBuf::from(
                args.next().context("expected surface directory")?,
            ))
        } else {
            None
        };
        let peer = if args.next_if(|a| a == "--peer").is_some() {
            Some(std::path::PathBuf::from(
                args.next().context("expected comparison directory")?,
            ))
        } else {
            None
        };
        anyhow::ensure!(args.next().is_none(), "unexpected sensor audit argument");
        return audit::show(&path, links, surface, peer);
    }
    if path.join("depth.json").is_file() && path.join("run.json").is_file() {
        return depth::show(&path);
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
