//! A deterministic two-eye protocol fixture. CPU fitting only. Never decode media here.
use anyhow::{Context, Result, bail, ensure};
use image::{GrayImage, Rgb, RgbImage};
use rimescope_io::runner::{
    digest,
    panorama::{self, Window},
    stages::{self, Request},
};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::AtomicBool,
    time::Instant,
};
const W: u32 = 128;
const CLOCK: &str = "generated-us-v1";
fn put(p: &Path, v: &Value) -> Result<String> {
    fs::write(p, serde_json::to_vec(v)?)?;
    digest(p)
}
fn read(p: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(p)?)?)
}
fn stripe(x: u32, center: f64, sigma: f64) -> f64 {
    (-0.5 * ((x as f64 + 0.5 - center) / sigma).powi(2)).exp()
}
fn sample(x: u32, y: u32, center: f64, sigma: f64) -> u8 {
    let wall = 34. + (y / 16 % 2) as f64 * 12.;
    (wall + (210. - wall) * stripe(x, center, sigma)).round() as u8
}
fn generated(t: u32, eye: u32) -> GrayImage {
    let c = 41. + t as f64 * 7. + eye as f64 * 9.;
    GrayImage::from_fn(W, W, |x, y| image::Luma([sample(x, y, c, 1.6)]))
}
fn generate(dir: &Path) -> Result<()> {
    fs::create_dir(dir)?;
    let mut train = Vec::new();
    for t in [0, 2] {
        for eye in 0..2 {
            train.extend(generated(t, eye).into_raw());
        }
    }
    fs::write(dir.join("input.gray"), train)?;
    let mut held = generated(1, 0).into_raw();
    held.extend(generated(1, 1).into_raw());
    fs::write(dir.join("labels.gray"), held)?;
    Ok(())
}
fn capture(input: &Path, out: &Path, settings: &[PathBuf]) -> Result<()> {
    ensure!(
        settings == [Path::new("0"), Path::new("2"), Path::new("1")],
        "this fixture requires first=0, keys=2, steps=1"
    );
    let pixels = fs::read(input)?;
    ensure!(
        pixels.len() == (4 * W * W) as usize,
        "select the generated two-view training input"
    );
    let packet = out.join("packet");
    fs::create_dir(&packet)?;
    fs::write(packet.join("pixels.bin"), pixels)?;
    fs::write(packet.join("initial.bin"), [0u8; 4])?;
    fs::write(packet.join("views.bin"), [0, 0, 0, 1, 2, 0, 2, 1])?;
    put(
        &packet.join("train.json"),
        &json!({"frames":[0,2],"eyes":2,"steps":1}),
    )?;
    let cap = put(
        &out.join("capture.json"),
        &json!({"fixture":"stripe-v1","clock":CLOCK,"source":digest(input)?,"frames":3,"width":W}),
    )?;
    let mut files = json!({});
    for f in [
        "capture.json",
        "packet/train.json",
        "packet/pixels.bin",
        "packet/views.bin",
        "packet/initial.bin",
    ] {
        files[f] = digest(&out.join(f))?.into();
    }
    put(
        &out.join("stage.json"),
        &json!({"protocol":"capture-v1","split":"paired-odd-v1","files":files,"first":0,"keys":2,"steps":1,"capture_sha256":cap}),
    )?;
    Ok(())
}
fn train(frozen: &Path, out: &Path, preset: &str) -> Result<()> {
    let start = Instant::now();
    let sigma = match preset {
        "fixed" => 6.0,
        "fine" => 1.8,
        _ => bail!("expected fixed or fine"),
    };
    let input = fs::read(frozen.join("packet/pixels.bin"))?;
    ensure!(
        input.len() == (4 * W * W) as usize,
        "bad training dimensions"
    );
    let mut centers = vec![];
    for view in input.as_chunks::<{ (W * W) as usize }>().0 {
        let (mut sum, mut mass) = (0., 0.);
        for (x, &v) in view.iter().enumerate() {
            let weight = f64::from(v.saturating_sub(48));
            sum += weight * ((x % W as usize) as f64 + 0.5);
            mass += weight;
        }
        ensure!(mass > 0., "empty training view");
        centers.push(sum / mass);
    }
    let dir = out.join("training");
    fs::create_dir(&dir)?;
    fs::copy(frozen.join("capture.json"), dir.join("capture.json"))?;
    let cap = digest(&dir.join("capture.json"))?;
    let model = put(
        &dir.join("trained.bin"),
        &json!({"centers":centers,"sigma":sigma,"capture":cap}),
    )?;
    let mut ply = "ply\nformat binary_little_endian 1.0\nelement vertex 1\n".to_owned();
    for k in [
        "x", "y", "z", "opacity", "f_dc_0", "f_dc_1", "f_dc_2", "scale_0", "scale_1", "scale_2",
        "rot_0", "rot_1", "rot_2", "rot_3",
    ] {
        ply += &format!("property float {k}\n");
    }
    ply += "end_header\n";
    let mut bytes = ply.into_bytes();
    for z in [
        0f32,
        0.,
        1.55,
        4.,
        1.,
        0.,
        0.,
        (sigma as f32 / 128.).ln(),
        -1.,
        -4.,
        1.,
        0.,
        0.,
        0.,
    ] {
        bytes.extend(z.to_le_bytes())
    }
    fs::write(dir.join("scene.ply"), bytes)?;
    let report = put(
        &dir.join("report.json"),
        &json!({"trained_sha256":model,"capture_sha256":cap,"resumable":false,"preview_sha256":digest(&dir.join("scene.ply"))?}),
    )?;
    put(
        &out.join("stage.json"),
        &json!({"protocol":"train-v1","variant":preset,"model_sha256":model,"capture_sha256":cap,"report_sha256":report,"frozen_sha256":digest(&frozen.join("stage.json"))?,"steps":1,"stage_seconds":{"train":start.elapsed().as_secs_f64()}}),
    )?;
    Ok(())
}
fn fit(dir: &Path) -> Result<([f64; 4], f64)> {
    let t = read(&dir.join("trained.bin"))?;
    let report = read(&dir.join("report.json"))?;
    ensure!(
        t["capture"] == digest(&dir.join("capture.json"))?
            && report["trained_sha256"] == digest(&dir.join("trained.bin"))?
            && report["preview_sha256"] == digest(&dir.join("scene.ply"))?,
        "model input mismatch"
    );
    let c: [f64; 4] = serde_json::from_value(t["centers"].clone())?;
    let s = t["sigma"].as_f64().context("scale")?;
    ensure!(
        s > 0. && s <= 32. && c.iter().all(|x| (0.0..W as f64).contains(x)),
        "invalid fit"
    );
    Ok((c, s))
}
fn predict(model: &Path, out: &Path) -> Result<()> {
    let start = Instant::now();
    let (centers, sigma) = fit(model)?;
    let cap = read(&model.join("capture.json"))?;
    let bundle = out.join("bundle");
    for folder in ["geometry", "gaussian", "trajectories", "diagnostics"] {
        fs::create_dir_all(bundle.join(folder))?;
    }
    let video = bundle.join("sphere.mp4");
    let mut rgb = Vec::new();
    let mut held = Vec::new();
    for t in 0..3 {
        for y in 0..W {
            for x in 0..2 * W {
                let k = (x / W) as usize;
                let u = centers[k] + (centers[2 + k] - centers[k]) * 0.5 * t as f64;
                let v = sample(x % W, y, u, sigma);
                rgb.extend([v, v, v]);
            }
        }
        if t == 1 {
            for k in 0..2 {
                let u = (centers[k] + centers[k + 2]) / 2.;
                for y in 0..W {
                    for x in 0..W {
                        held.push(sample(x, y, u, sigma))
                    }
                }
            }
        }
    }
    fs::write(out.join("prediction.gray"), held)?;
    let mut cmd = Command::new("ffmpeg")
        .args([
            "-n", "-v", "error", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", "256x128", "-r", "5",
            "-i", "pipe:0", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-threads", "1",
        ])
        .arg(&video)
        .stdin(Stdio::piped())
        .spawn()
        .context("FFmpeg with libx264 required")?;
    let write = cmd.stdin.take().context("FFmpeg stdin")?.write_all(&rgb);
    let status = cmd.wait()?;
    write?;
    ensure!(status.success(), "encoding failed");
    fs::copy(model.join("scene.ply"), bundle.join("gaussian/scene.ply"))?;
    fs::write(
        bundle.join("geometry/landmarks.ply"),
        "ply\nformat ascii 1.0\nelement vertex 1\nproperty double x\nproperty double y\nproperty double z\nend_header\n0 0 1.55\n",
    )?;
    fs::write(
        bundle.join("trajectories/optimized.tum"),
        "0 0 0 0 0 0 0 1\n0.4 0.1 0 0 0 0 0 1\n",
    )?;
    fs::write(
        bundle.join("timestamps.csv"),
        "frame,eye0_pts_us,eye1_pts_us,imu_center_us,curq_center_us,tarq_key_us\n0,0,0,0,0,0\n1,200000,200000,200000,200000,200000\n2,400000,400000,400000,400000,400000\n",
    )?;
    fs::write(
        bundle.join("diagnostics/quality.csv"),
        "frame,selection,normal_x,normal_y,normal_z,seam,support,detail_weight,motion_px,candidate_count,luma_change\n0,synthetic,0,0,1,,,,,0,\n1,synthetic,0,0,1,,,,,0,\n2,synthetic,0,0,1,,,,,0,\n",
    )?;
    fs::write(
        bundle.join("diagnostics/exposure.csv"),
        "frame,eye0_frame,eye1_frame\n",
    )?;
    fs::write(
        bundle.join("diagnostics/seam.csv"),
        "frame,candidate_index,source_frame,eye,weight\n",
    )?;
    let loc = json!([[0, 0, 0], [0.05, 0, 0], [0.1, 0, 0]]);
    put(
        &bundle.join("geometry/erp.json"),
        &json!({"version":1,"model":"Equirectangular","readout_us":0,"world_axes_right_down_forward":[[1,0,0],[0,1,0],[0,0,1]],"frame_centers":loc,"keys":[{"frame":0,"center":loc[0]},{"frame":2,"center":loc[2]}]}),
    )?;
    let id = digest(&model.join("capture.json"))?;
    let map = digest(&model.join("trained.bin"))?;
    let preview = digest(&model.join("scene.ply"))?;
    let manifest = put(
        &bundle.join("manifest.json"),
        &json!({"version":1,"clock":CLOCK,"frames":3,"candidates":0,"gaussians":1,"media":{"path":"sphere.mp4","size":fs::metadata(&video)?.len(),"sha256":digest(&video)?},"result":{"uses_source_rgb":false,"source":cap["source"],"capture_sha256":id,"map_sha256":map,"preview_sha256":preview,"frame_centers":loc}}),
    )?;
    put(
        &out.join("run.json"),
        &json!({"protocol":"panorama-run-v1","stage":"predict","source":cap["source"],"model_sha256":map,"preview_sha256":preview,"manifest_sha256":manifest,"capture_sha256":id,"clock":CLOCK,"frames":3,"keys":2,"first":0,"steps":1,"gaussians":1,"uses_source_rgb":false,"stage_seconds":{"model_only":start.elapsed().as_secs_f64()},"fixture":"analytical stripe, no physical depth","pixels_sha256":digest(&out.join("prediction.gray"))?}),
    )?;
    Ok(())
}

fn metric(a: &[u8], b: &[u8]) -> Value {
    let n = a.len() as f64;
    let (mut l1, mut mse) = (0., 0.);
    for (&x, &y) in a.iter().zip(b) {
        let d = f64::from(x) - f64::from(y);
        l1 += d.abs();
        mse += d * d;
    }
    json!({"pixels":a.len(),"psnr_db":(mse>0.).then(||10.*(255.*255.*n/mse).log10()),"l1_255":l1/n})
}
fn audit(frozen: &Path, out: &Path, trained: &Path, labels: &Path) -> Result<()> {
    let start = Instant::now();
    let predicted = labels.parent().context("labels beside prediction")?;

    let mut rec = read(&trained.join("stage.json"))?;
    let (centers, sigma) = fit(&trained.join("training"))?;
    let (result, reference) = if labels.ends_with("input.gray") {
        let cap = read(&frozen.join("capture.json"))?;
        ensure!(digest(labels)? == cap["source"], "unexpected source");
        let mut held = Vec::new();
        for k in 0..2 {
            let u = (centers[k] + centers[k + 2]) / 2.;
            for y in 0..W {
                for x in 0..W {
                    held.push(sample(x, y, u, sigma));
                }
            }
        }
        (held, predicted.join("labels.gray"))
    } else {
        let run = read(&predicted.join("run.json"))?;
        let file = predicted.join("prediction.gray");
        ensure!(
            run["pixels_sha256"] == digest(&file)?
                && run["model_sha256"] == rec["model_sha256"]
                && run["capture_sha256"] == digest(&frozen.join("capture.json"))?,
            "changed prediction identity"
        );
        (fs::read(file)?, labels.to_owned())
    };
    let truth = fs::read(&reference)?;
    let n = (W * W) as usize;
    ensure!(
        truth.len() == n * 2 && result.len() == n * 2,
        "invalid reference length"
    );
    let dir = out.join("eye-held");
    fs::create_dir(&dir)?;

    let mut views = vec![];
    let mut eyes = vec![];
    let mut layers = vec![];
    for eye in 0..2 {
        let u = (centers[eye] + centers[eye + 2]) / 2.;
        let rows = eye * n..(eye + 1) * n;
        let m = metric(&truth[rows.clone()], &result[rows]);
        let panel = format!("1-{eye}.png");
        let img = RgbImage::from_fn(4 * W, W, |x, y| {
            let j = eye * n + (y * W + x % W) as usize;
            let a = truth[j];
            let b = result[j];
            match x / W {
                0 => Rgb([a; 3]),
                1 => Rgb([b; 3]),
                2 => Rgb([a.abs_diff(b).saturating_mul(4); 3]),
                _ => Rgb([0, (stripe(x % W, u, sigma) * 255.) as u8, 0]),
            }
        });
        img.save(dir.join(&panel))?;
        views.push(json!({"frame":1,"eye":eye,"panel":panel,"panel_sha256":digest(&dir.join(&panel))?,"metrics":m}));
        eyes.push(m);
        let mut bytes = 0u32.to_le_bytes().to_vec();
        for v in [
            u as f32,
            64.,
            1.55,
            1. / (sigma * sigma) as f32,
            0.,
            1. / 4096.,
            0.95,
        ] {
            bytes.extend(v.to_le_bytes())
        }
        let f = dir.join(format!("1-{eye}.splat"));
        fs::write(&f, bytes)?;
        layers.push(json!({"eye":eye,"sha256":digest(&f)?}));
    }
    let mut scores = json!({"protocol":"sensor-audit-v1","capture_sha256":rec["capture_sha256"],"model":rec["model_sha256"],"pose_model":CLOCK,"reference_sha256":digest(&reference)?,"split":"paired-odd-v1","width":W,"views":views,"eyes":eyes,"overall":metric(&truth,&result),"fixture":"known single stripe; no measured depth"});
    let mut layer = json!({"protocol":"footprint-v1","frame":1,"views":layers});
    for k in [
        "capture_sha256",
        "model",
        "pose_model",
        "reference_sha256",
        "width",
    ] {
        layer[k] = scores[k].clone();
    }
    scores["footprints"] = layer;
    rec["protocol"] = "audit-v1".into();
    rec["overall"] = scores["overall"].clone();
    rec["scores_sha256"] = put(&dir.join("scores.json"), &scores)?.into();
    rec["stage_seconds"]["audit"] = start.elapsed().as_secs_f64().into();
    put(&out.join("stage.json"), &rec)?;
    Ok(())
}
fn exercise(root: &Path) -> Result<()> {
    generate(root)?;
    let exe = std::env::current_exe()?;
    let stop = AtomicBool::new(false);
    let frozen = root.join("frozen");
    let input = root.join("input.gray");
    let labels = root.join("labels.gray");
    let run = |from: &Path, to: PathBuf, r| {
        stages::run([exe.clone(), from.to_owned(), to], r, 90, &stop, |s| {
            eprintln!("{s}")
        })
    };
    run(
        &input,
        frozen.clone(),
        Request::Capture(Window {
            first: 0,
            keys: 2,
            steps: 1,
        }),
    )?;
    let before = digest(&frozen.join("stage.json"))?;
    for key in ["fixed", "fine"] {
        run(&frozen, root.join(key), Request::Train(key.into()))?;
    }
    let hidden = root.join("sealed");
    fs::create_dir(&hidden)?;
    // Keep the exact input paths missing until both model-only predictions are frozen.
    for (j, file) in [&input, &labels, &frozen].iter().enumerate() {
        fs::rename(file, hidden.join(j.to_string()))?;
    }
    for key in ["fixed", "fine"] {
        let model = root.join(key).join("training");
        let prediction = root.join(format!("{key}-predict"));
        panorama::run(
            [exe.clone(), model, prediction.clone()],
            None,
            90,
            &stop,
            |s| eprintln!("{s}"),
        )?;
        panorama::inspect(&prediction)?;
    }
    for (j, file) in [&input, &labels, &frozen].iter().enumerate() {
        fs::rename(hidden.join(j.to_string()), file)?;
    }
    let mut audits = vec![];
    for key in ["fixed", "fine"] {
        let reference = root.join(format!("{key}-predict/labels.gray"));
        fs::copy(&labels, &reference)?;
        let output = root.join(format!("{key}-audit"));
        run(
            &frozen,
            output.clone(),
            Request::Audit {
                trained: root.join(key),
                labels: reference,
            },
        )?;
        audits.push(output);
    }
    ensure!(before == digest(&frozen.join("stage.json"))?);
    let paths = [
        "frozen",
        "fixed",
        "fixed-predict",
        "fixed-audit",
        "fine",
        "fine-predict",
        "fine-audit",
    ]
    .map(str::to_owned);
    let mut swapped = paths.clone();
    swapped.swap(2, 5);
    ensure!(
        stages::save(root, &swapped).is_err(),
        "accepted swapped models"
    );
    stages::save(root, &paths)?;
    stages::reopen(root)?;
    let comparison = root.join("comparison");
    println!(
        "{}",
        stages::compare_to(&audits[0], &audits[1], Some(&comparison))?
    );
    let table = read(&comparison.join("comparison.json"))?;
    ensure!(
        table["regions"][0]["psnr_db"]["delta"]
            .as_f64()
            .is_some_and(|x| x > 0.),
        "expected sharper control"
    );
    ensure!(
        run(
            &frozen,
            root.join("expected-rejection"),
            Request::Audit {
                trained: root.join("fixed"),
                labels: root.join("fine-predict/labels.gray")
            }
        )
        .is_err(),
        "mixed predictions accepted"
    );
    Ok(())
}
fn main() -> Result<()> {
    let args = std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    let cmd = args
        .first()
        .and_then(|x| x.to_str())
        .context("use exercise NEW_DIRECTORY")?;
    match (cmd, &args[1..]) {
        ("generate", [dir]) => generate(dir),
        ("exercise", [dir]) => exercise(dir),
        ("capture-v1", [src, out, args @ ..]) => capture(src, out, args),
        ("train-v1", [input, out, preset]) => train(input, out, preset.to_str().context("preset")?),
        ("predict-v1", [model, out]) => predict(model, out),
        ("audit-v1", [input, out, run, labels]) => audit(input, out, run, labels),
        _ => bail!("use exercise NEW_DIRECTORY or generate NEW_DIRECTORY"),
    }
}
#[test]
fn foreground_fit_preserves_an_independent_label() {
    let a = generated(0, 0);
    let b = generated(2, 0);
    let held = generated(1, 0);
    assert_ne!(a, held);
    assert_ne!(b, held);
    let ref_score = metric(held.as_raw(), held.as_raw());
    assert!(ref_score["psnr_db"].is_null());
    assert_eq!(ref_score["pixels"], W * W);
}
