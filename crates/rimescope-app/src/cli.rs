use anyhow::{Context, Result};
fn main() -> Result<()> {
    if matches!(
        std::env::args_os()
            .nth(1)
            .as_deref()
            .and_then(|s| s.to_str()),
        Some("--version" | "-V")
    ) {
        println!("rimescope-cli {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let mut args = std::env::args_os().skip(1);
    let path = std::path::PathBuf::from(
        args.next()
            .context("usage: rimescope-cli INPUT [MEDIA_ROOT]")?,
    );
    if path == std::path::Path::new("footprint") || path == std::path::Path::new("pixel") {
        let dir = std::path::PathBuf::from(args.next().context("audit directory")?);
        let mut number = || {
            Ok::<_, anyhow::Error>(
                args.next()
                    .context("frame eye x y")?
                    .to_string_lossy()
                    .parse::<u32>()?,
            )
        };
        let frame = number()? as u64;
        let eye = number()? as usize;
        let x = number()?;
        let y = number()?;
        let doc: serde_json::Value =
            serde_json::from_reader(std::fs::File::open(dir.join("scores.json"))?)?;
        let frames = doc["views"]
            .as_array()
            .context("views")?
            .iter()
            .filter_map(|v| v["frame"].as_u64())
            .collect::<Vec<_>>();
        if path == std::path::Path::new("pixel") {
            anyhow::ensure!(frames.contains(&frame), "frame missing");
            let layer =
                rimescope_io::support::Support::load(&dir, &doc)?.context("no support map")?;
            println!(
                "frame {frame}, eye {eye}, ({x},{y}) · {}",
                layer.hint(eye, x, y)?
            );
            if let Some(s) = rimescope_io::footprint::Layer::load(&dir, &doc, &frames)? {
                println!("{}", s.hint(frame, eye, x, y));
            }
            return Ok(());
        }
        let layer = rimescope_io::footprint::Layer::load(&dir, &doc, &frames)?
            .context("no attached layer")?;
        anyhow::ensure!(
            frame == layer.frame
                && eye < 2
                && u64::from(x.max(y)) < doc["width"].as_u64().context("width")?,
            "outside projected view"
        );
        println!("{}", layer.hint(frame, eye, x, y));
        return Ok(());
    }
    if path == std::path::Path::new("pair") || path == std::path::Path::new("resume-pair") {
        use rimescope_io::runner::{panorama::Window, stages::paired::Pair};
        let args = args.collect::<Vec<_>>();
        let [exe, input, root, first, keys, steps, left, right] = args.as_slice() else {
            anyhow::bail!("pair PROVIDER RECORDING NEW_FOLDER FIRST KEYS STEPS PRESET_A PRESET_B")
        };
        let run = Pair {
            provider: exe.into(),
            recording: input.into(),
            root: root.into(),
            window: Window {
                first: first.to_string_lossy().parse()?,
                keys: keys.to_string_lossy().parse()?,
                steps: steps.to_string_lossy().parse()?,
            },
            presets: [left, right].map(|s| s.to_string_lossy().into_owned()),
            timeout: 3600,
        };
        let review = run.execute(
            path == std::path::Path::new("resume-pair"),
            &std::sync::atomic::AtomicBool::new(false),
            |s| eprintln!("{s}"),
        )?;
        println!("{}", review.report);
        return Ok(());
    }
    if path == std::path::Path::new("experiment") {
        use rimescope_io::runner::stages;
        let root = std::path::PathBuf::from(args.next().context("experiment root")?);
        let paths = args
            .map(|a| {
                a.into_string()
                    .map_err(|_| anyhow::anyhow!("non-Unicode path"))
            })
            .collect::<Result<Vec<_>>>()?;
        let result = if paths.is_empty() {
            stages::reopen(&root)?
        } else {
            stages::save(&root, &paths)?
        };
        println!("{}", result.report);
        return Ok(());
    }
    if path == std::path::Path::new("stage-compare") {
        let a = args.next().context("audit A")?;
        let b = args.next().context("audit B")?;
        println!(
            "{}",
            rimescope_io::runner::stages::compare_to(
                std::path::Path::new(&a),
                std::path::Path::new(&b),
                args.next().as_deref().map(std::path::Path::new)
            )?
        );
        return Ok(());
    }
    if path == std::path::Path::new("stage") {
        use rimescope_io::runner::{
            panorama::Window,
            stages::{self, Request},
        };
        let args = args.map(std::path::PathBuf::from).collect::<Vec<_>>();
        let [kind, exe, input, out, rest @ ..] = args.as_slice() else {
            anyhow::bail!("stage KIND PROVIDER INPUT OUTPUT OPTIONS")
        };
        let req = match (kind.to_str(), rest) {
            (Some("capture"), [f, k, b]) => Request::Capture(Window {
                first: f.to_string_lossy().parse()?,
                keys: k.to_string_lossy().parse()?,
                steps: b.to_string_lossy().parse()?,
            }),
            (Some("train"), [v]) => Request::Train(v.to_string_lossy().into_owned()),
            (Some("audit"), [t, l]) => Request::Audit {
                trained: t.clone(),
                labels: l.clone(),
            },
            _ => anyhow::bail!("capture FIRST KEYS STEPS | train PRESET | audit TRAIN_RUN LABELS"),
        };
        let dir = stages::run(
            [exe.clone(), input.clone(), out.clone()],
            req,
            3600,
            &std::sync::atomic::AtomicBool::new(false),
            |s| eprintln!("{s}"),
        )?;
        println!("{}", dir.display());
        return Ok(());
    }
    if path == std::path::Path::new("panorama") {
        use rimescope_io::runner::panorama::{self, Window};
        let args = args.map(std::path::PathBuf::from).collect::<Vec<_>>();
        if let [run] = args.as_slice() {
            println!(
                "{}",
                serde_json::to_string_pretty(&panorama::inspect(run)?)?
            );
            return Ok(());
        }
        anyhow::ensure!(
            matches!(args.len(), 3 | 6),
            "panorama RUN | PROVIDER MODEL_DIR NEW_RUN | PROVIDER RECORDING NEW_RUN FIRST KEYS STEPS"
        );
        let window = if args.len() == 6 {
            let n = |i: usize| args[i].to_string_lossy().parse::<u32>();
            Some(Window {
                first: n(3)?,
                keys: n(4)?,
                steps: n(5)?,
            })
        } else {
            None
        };
        let bundle = panorama::run(
            [args[0].clone(), args[1].clone(), args[2].clone()],
            window,
            3600,
            &std::sync::atomic::AtomicBool::new(false),
            |s| eprintln!("{s}"),
        )?;
        println!("{}", bundle.display());
        return Ok(());
    }
    if path == std::path::Path::new("erp-rotation") {
        let mut values = args.collect::<Vec<_>>();
        anyhow::ensure!(
            (4..=5).contains(&values.len()),
            "erp-rotation WIDTH INPUT.gray AXIS DEGREES [PREDICTED.gray]"
        );
        let predicted = if values.len() == 5 {
            values.pop().map(std::path::PathBuf::from)
        } else {
            None
        };
        let report = rimescope_io::erp::rotation(
            values[0].to_string_lossy().parse()?,
            values[1].as_ref(),
            &values[2].to_string_lossy(),
            values[3].to_string_lossy().parse()?,
            predicted.as_deref(),
        )?;
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    if path == std::path::Path::new("erp-quality") {
        let width = args
            .next()
            .context("expected ERP width")?
            .to_string_lossy()
            .parse()?;
        let reference = args.next().context("expected reference gray8")?;
        let candidate = args.next().context("expected candidate gray8")?;
        let mask = args.next().map(std::path::PathBuf::from);
        anyhow::ensure!(args.next().is_none(), "unexpected argument");
        let report = rimescope_io::erp::files(
            width,
            reference.as_ref(),
            candidate.as_ref(),
            mask.as_deref(),
        )?;
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    if path == std::path::Path::new("paired-runs") {
        let base = args
            .next()
            .context("paired-runs BASE.json CANDIDATE.json")?;
        let other = args.next().context("missing candidate record")?;
        anyhow::ensure!(args.next().is_none(), "unexpected run argument");
        let report = rimescope_io::runs::files(base.as_ref(), other.as_ref())?;
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    if path == std::path::Path::new("held-report") {
        let dir = args.next().context("held-report BUNDLE NEW_DIRECTORY")?;
        let out = args.next().context("expected report directory")?;
        anyhow::ensure!(args.next().is_none(), "unexpected report argument");
        return rimescope_io::metrics::report_endpoints(dir.as_ref(), out.as_ref());
    }
    if path == std::path::Path::new("ledger") {
        let dir = args.next().context("ledger ROOT")?;
        println!(
            "{}",
            serde_json::to_string_pretty(&rimescope_io::ledger::index(dir.as_ref())?)?
        );
        return Ok(());
    }
    if path == std::path::Path::new("evaluate") || path == std::path::Path::new("evaluate-timed") {
        let a = rimescope_io::load(args.next().context("reference")?.as_ref())?;
        let b = rimescope_io::load(args.next().context("candidate")?.as_ref())?;
        anyhow::ensure!(a.clock == b.clock, "clock mismatch");
        let tolerance = if path.ends_with("evaluate-timed") {
            args.next()
                .context("tolerance ns")?
                .to_string_lossy()
                .parse()?
        } else {
            0
        };
        let mut args = args.peekable();
        let gap = if args.next_if(|arg| arg == "--gap-ns").is_some() {
            args.next()
                .context("gap threshold ns")?
                .to_string_lossy()
                .parse()?
        } else {
            rimescope_io::evaluation::DEFAULT_GAP_NS
        };
        anyhow::ensure!(args.len() <= 1, "unexpected evaluation arguments");
        let report = rimescope_io::evaluation::with_gap(&a.poses, &b.poses, tolerance, gap)?;
        println!("{report}");
        if let Some(out) = args.next() {
            std::io::Write::write_all(
                &mut std::fs::File::create_new(out)?,
                report.to_string().as_bytes(),
            )?;
        }
        return Ok(());
    }
    if path == std::path::Path::new("depth") {
        let [exe, request, output]: [std::path::PathBuf; 3] = args
            .map(std::path::PathBuf::from)
            .collect::<Vec<_>>()
            .try_into()
            .map_err(|_| anyhow::anyhow!("depth EXE REQUEST OUTPUT"))?;
        let result = rimescope_io::runner::depth::run(
            &exe,
            &request,
            &output,
            3600,
            &std::sync::atomic::AtomicBool::new(false),
            |s| println!("{s}"),
        )?;
        println!("Ready {}", result.display());
        return Ok(());
    }
    if path == std::path::Path::new("stella") {
        let f: Vec<_> = args.map(std::path::PathBuf::from).collect();
        let p = rimescope_io::runner::stella(
            f.try_into()
                .map_err(|_| anyhow::anyhow!("stella EXE VIDEO YAML OUTPUT"))?,
            3600,
            &std::sync::atomic::AtomicBool::new(false),
            |s| println!("{s}"),
        )?;
        println!("Ready {}", p.display());
        return Ok(());
    }
    if path == std::path::Path::new("batch") {
        let file = args.next().context("batch JSON")?;
        let rows: Vec<serde_json::Value> = serde_json::from_reader(std::fs::File::open(file)?)?;
        anyhow::ensure!(!rows.is_empty() && rows.len() <= 64, "batch size");
        let mut failed = 0;
        for r in rows {
            let job = rimescope_io::runner::Job {
                images: r["images"].as_str().context("images")?.into(),
                output: r["output"].as_str().context("output")?.into(),
                colmap: r["colmap"].as_str().context("colmap")?.into(),
                brush: r["brush"].as_str().map(Into::into),
                camera: r["camera"].as_str().unwrap_or("PINHOLE").into(),
                params: r["params"].as_str().unwrap_or_default().to_owned(),
                gpu: r["gpu"].as_bool().unwrap_or(false),
                timeout: r["timeout_s"].as_u64().unwrap_or(3600),
                quality: r["quality"].as_str().unwrap_or("low").into(),
                steps: r["steps"].as_u64().unwrap_or(1000).try_into()?,
                resolution: r["resolution"].as_u64().unwrap_or(512).try_into()?,
            };
            if let Err(e) = job.run(&std::sync::atomic::AtomicBool::new(false), |s| {
                println!("{s}")
            }) {
                failed += 1;
                eprintln!("{}: {e}", job.output.display());
            }
        }
        anyhow::ensure!(failed == 0, "{failed} failed runs");
        return Ok(());
    }
    if path == std::path::Path::new("run") {
        let mut next = || {
            args.next()
                .map(std::path::PathBuf::from)
                .context("run IMAGES NEW_DIR COLMAP [BRUSH STEPS RESOLUTION]")
        };
        let images = next()?;
        let output = next()?;
        let colmap = next()?;
        let brush = args.next().map(std::path::PathBuf::from);
        let (steps, resolution) = if brush.is_some() {
            (
                args.next().context("steps")?.to_string_lossy().parse()?,
                args.next()
                    .context("resolution")?
                    .to_string_lossy()
                    .parse()?,
            )
        } else {
            (1, 512)
        };
        anyhow::ensure!(args.next().is_none(), "extra arguments");
        let job = rimescope_io::runner::Job {
            images,
            output,
            colmap,
            brush,
            steps,
            resolution,
            camera: "PINHOLE".into(),
            gpu: false,
            params: String::new(),
            timeout: 3600,
            quality: "low".into(),
        };
        let out = job.run(&std::sync::atomic::AtomicBool::new(false), |s| {
            println!("{s}")
        })?;
        println!("Ready {}", out.display());
        return Ok(());
    }
    if path == std::path::Path::new("edges") {
        let a: Vec<_> = args.map(std::path::PathBuf::from).collect();
        anyhow::ensure!(a.len() == 5, "edges ROOT A B ANNOTATIONS NEW_JSON");
        let ann: serde_json::Value = serde_json::from_slice(&std::fs::read(&a[3])?)?;
        let crop = serde_json::from_value(ann["crop"].clone())?;
        let (pair, models) = rimescope_io::compare::pair([&a[1], &a[2]], &a[0], Some(crop), true)?;
        let mut report = rimescope_io::edges::score(
            &pair,
            &ann,
            &rimescope_io::compare::identity(&a[1])?.0,
            crop,
        )?;
        report["models"] = serde_json::json!(models);
        serde_json::to_writer(std::fs::File::create_new(&a[4])?, &report)?;
        return Ok(());
    }
    if path == std::path::Path::new("score") {
        let a: Vec<_> = args.map(std::path::PathBuf::from).collect();
        anyhow::ensure!(a.len() == 8, "score ROOT A B X Y FIRST LAST NEW_JSON");
        let crop = [
            a[3].to_string_lossy().parse()?,
            a[4].to_string_lossy().parse()?,
        ];
        let (pair, models) = rimescope_io::compare::pair([&a[1], &a[2]], &a[0], Some(crop), true)?;
        let score = rimescope_io::metrics::report(
            &pair,
            &models,
            crop,
            a[5].to_string_lossy().parse()?,
            a[6].to_string_lossy().parse()?,
        )?;
        std::fs::File::create_new(&a[7])
            .and_then(|mut f| std::io::Write::write_all(&mut f, score.to_string().as_bytes()))?;
        return Ok(());
    }
    if path == std::path::Path::new("recover") {
        let movie =
            rimescope_io::movie::open(args.next().context("recover FILE AFTER_US")?.as_ref())?;
        let t = args
            .next()
            .context("expected microseconds")?
            .to_string_lossy()
            .parse::<i64>()?;
        let (_, pictures) = rimescope_io::movie::Pair::recover(&movie, t, None)?;
        println!(
            "recovered display PTS (us) {:?}",
            pictures.iter().map(|p| p.us).collect::<Vec<_>>()
        );
        return Ok(());
    }
    if path == std::path::Path::new("decode") {
        let movie = rimescope_io::movie::open(args.next().context("decode FILE")?.as_ref())?;
        let mut pair = rimescope_io::movie::Pair::start(&movie, 0.)?;
        let mut white = None;
        let mut count = 0;
        let mut last = None;
        while let Some(f) = pair.read()? {
            anyhow::ensure!(last.is_none_or(|v| v < f[0].us), "non-increasing PTS");
            if f.iter().all(|p| p.near_white()) {
                white.get_or_insert(f[0].us);
            } else if let Some(begin) = white.take() {
                println!("near-white [{begin}, {}) us", f[0].us);
            }
            last = Some(f[0].us);
            count += 1;
        }
        anyhow::ensure!(
            last.is_some_and(|t| t.abs_diff(movie.last_us) <= 5000),
            "last picture {last:?} vs indexed {}",
            movie.last_us
        );
        if let Some(begin) = white {
            println!("near-white from {begin} us to EOF")
        }
        println!(
            "{count} frames, last={last:?}, shortened={}",
            movie.short_tail
        );
        return Ok(());
    }
    if path == std::path::Path::new("probe") {
        let movie =
            rimescope_io::movie::open(args.next().context("probe FILE [seconds...]")?.as_ref())?;
        println!(
            "tracks={:?} duration={} packets={}",
            movie.video,
            movie.duration,
            movie.packets.len()
        );
        for a in args {
            let start = a.to_string_lossy().parse::<f64>()?;
            let mut decoder = rimescope_io::movie::Pair::start(&movie, start)?;
            let mut prev = None;
            for i in 0..3 {
                let frames = decoder.read()?.context("end of video")?;
                let t = frames[0].us;
                anyhow::ensure!(
                    prev.is_none_or(|p| p < t)
                        && ((i > 0) || (t as f64 - start * 1e6).abs() < 100000.),
                    "unexpected seek PTS {t}"
                );
                prev = Some(t);
                println!(
                    "{start}s +{i}: {:?}",
                    frames
                        .iter()
                        .map(|p| (p.us, p.rgb.iter().map(|v| *v as u64).sum::<u64>()))
                        .collect::<Vec<_>>()
                );
            }
        }
        return Ok(());
    }
    if path == std::path::Path::new("brand") || path == std::path::Path::new("sensor-quality") {
        let file = args.next().context("expected media file")?;
        let profile = match args.next() {
            Some(opt) if opt == "--profile" => Some(std::path::PathBuf::from(
                args.next().context("expected --profile JSON")?,
            )),
            None => None,
            _ => anyhow::bail!("expected --profile JSON"),
        };
        anyhow::ensure!(args.next().is_none(), "unexpected profile arguments");
        let data = rimescope_io::sensors::load_profile(file.as_ref(), profile.as_deref())?;
        if path.ends_with("brand") {
            println!("{}", data.summary())
        } else {
            println!("{}", serde_json::to_string_pretty(&data.timing)?)
        }
        return Ok(());
    }
    if path == std::path::Path::new("map") {
        let movie = rimescope_io::movie::open(
            args.next()
                .context("map FILE STREAM DATA LINK BASE OFFSETS")?
                .as_ref(),
        )?;
        let mut next = || {
            args.next()
                .context("missing mapping argument")
                .map(|v| v.to_string_lossy().into_owned())
        };
        let track = next()?.parse()?;
        let m = rimescope_io::tags::Mapping {
            data: next()?,
            link: next()?.replace("-", ""),
            base: next()?.replace("-", ""),
            offsets: next()?,
        };
        println!("{}", rimescope_io::tags::summary(&movie, track, &m)?);
        return Ok(());
    }
    if path == std::path::Path::new("inspect") {
        return rimescope_io::media::inspect(args.next().context("inspect FILE")?.as_ref());
    }
    let s = rimescope_io::load(&path)?;
    if !s.observations.is_empty() {
        println!("residuals={}", rimescope_io::metrics::errors(&s));
    }
    if let Some(root) = args.next() {
        let video = rimescope_io::verify_video(&path, root.as_ref())?;
        rimescope_io::timing::audit(&s, &video)?;
    }
    println!(
        "clock={} images={} frames={} candidates={} poses={} landmarks={} model_bytes={}",
        s.clock,
        s.cameras.len(),
        s.frames.len(),
        s.frames.iter().map(|f| f.views.len()).sum::<usize>(),
        s.poses.len(),
        s.landmarks.len(),
        s.gaussians.as_ref().map_or(0, Vec::len)
    );
    Ok(())
}
