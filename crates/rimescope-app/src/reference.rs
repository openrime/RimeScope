//! Generated ERP sequence and an explicitly rectilinear COLMAP / Brush control.
use anyhow::{Context, Result, ensure};
use image::{Rgb, RgbImage};
use serde_json::json;
use std::f64::consts::PI;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};
#[path = "control_predict.rs"]
mod control_predict;
fn center(i: usize) -> [f64; 3] {
    let f = i as f64 / 24.;
    [
        1.6 * f - 0.8,
        0.12 * (f * PI * 2.).sin(),
        0.3 * (f * PI).sin(),
    ]
}
const W: u32 = 640;
const H: u32 = 480;
const F: f64 = 340.;
const PAN: u32 = 2048;

fn texture(u: f64, v: f64, side: u32) -> [u8; 3] {
    // Stable cells of several sizes give features at different scales.
    let mut color = [24u8; 3];
    for scale in [3., 9., 22.] {
        let a = (u * scale).floor() as i32 as u32;
        let b = (v * scale).floor() as i32 as u32;
        let mut k = a.wrapping_mul(0x9e3779b9) ^ b.wrapping_mul(0x85ebca6b) ^ side;
        for c in &mut color {
            k = (k ^ (k >> 15)).wrapping_mul(0x7feb352d);
            *c += (k % 76) as u8;
        }
    }
    color
}
fn trace([x, y, z]: [f64; 3], [u, v, w]: [f64; 3]) -> Rgb<u8> {
    let mut t = f64::INFINITY;
    let mut rgb = [0; 3];
    for (axis, extent, o, d) in [(0, 3., x, u), (1, 2., y, v), (2, 5., z, w)] {
        if d.abs() < 1e-9 {
            continue;
        }
        let dist = (extent * d.signum() - o) / d;
        if dist < t {
            t = dist;
            let p = [x + t * u, y + t * v, z + t * w];
            rgb = texture(p[(axis + 1) % 3], p[(axis + 2) % 3], axis as u32);
        }
    }
    if w > 0. {
        for (depth, limit) in [(3.4, 1.4), (2.6, 0.65)] {
            let d = (depth - z) / w;
            let (px, py) = (x + d * u, y + d * v);
            if d < t && px.abs() < limit && py.abs() < 0.84 {
                t = d;
                rgb = texture(px, py, depth.to_bits() as u32);
            }
        }
        let rail = (1.55 - z) / w;
        if rail < t
            && ((y + rail * v - 0.32).abs() < 0.018
                || ((x + rail * u).abs() - 0.76).abs() < 0.014 && y + rail * v > 0.32)
        {
            return Rgb([246, 48, 26]);
        }
    }
    Rgb(rgb)
}
fn frame(eye: [f64; 3]) -> RgbImage {
    let angles: Vec<_> = (0..PAN)
        .map(|x| ((2. * (x as f64 + 0.5) / PAN as f64 - 1.) * PI).sin_cos())
        .collect();
    RgbImage::from_fn(PAN, PAN / 2, |x, y| {
        let (sy, cy) = ((2. * (y as f64 + 0.5) / PAN as f64 - 0.5) * PI).sin_cos();
        let (sx, cx) = angles[x as usize];
        trace(eye, [sx * cy, sy, cx * cy])
    })
}
fn crop(erp: &RgbImage, rear: bool) -> RgbImage {
    RgbImage::from_fn(W, H, |x, y| {
        let u = (x as f64 + 0.5 - W as f64 / 2.) / F;
        let v = (y as f64 + 0.5 - H as f64 / 2.) / F;
        let theta = u.atan() + if rear { PI } else { 0. };
        let phi = (v / (1. + u * u).sqrt()).atan();
        let a = ((theta / (2. * PI) + 0.5).rem_euclid(1.) * PAN as f64) as u32 % PAN;
        let b = ((phi / PI + 0.5) * (PAN / 2) as f64) as u32;
        *erp.get_pixel(a, b)
    })
}
fn generate(dir: &Path) -> Result<PathBuf> {
    fs::create_dir(dir)?;
    let train = dir.join("train");
    for sub in ["train", "validation", "erp"] {
        fs::create_dir(dir.join(sub))?;
    }
    let mut rows = Vec::new();
    for i in 0..25 {
        let p = center(i);
        let image = frame(p);
        image.save(dir.join(format!("erp/{i:03}.png")))?;
        let held = i % 6 == 3;
        let front = crop(&image, false);
        if held {
            front.save(dir.join(format!("validation/{i:03}.png")))?;
            crop(&image, true).save(dir.join(format!("validation/{i:03}-rear.png")))?;
        } else {
            front.save(train.join(format!("{i:03}.png")))?;
        }
        rows.push(json!({"frame":i,"center":p,"held":held,"front_rail_center_y":H as f64/2.+F*(0.32-p[1])/(1.55-p[2])}));
    }
    fs::write(
        dir.join("truth.json"),
        serde_json::to_vec_pretty(
            &json!({"version":1,"projection":"single-front-pinhole-from-erp","intrinsics":[F,F,W/2,H/2],"axes":"right-down-forward","frames":rows}),
        )?,
    )?;
    Ok(train)
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if args.first().is_some_and(|s| s == Path::new("--predict")) {
        ensure!(args.len() == 3, "--predict EXPERIMENT NEW_FOLDER");
        return control_predict::predict(&args[1], &args[2]);
    }
    ensure!(
        matches!(args.len(), 1 | 3),
        "panorama-reference NEW_FOLDER [COLMAP BRUSH]"
    );
    let root = args.first().context("missing folder")?;
    let images = generate(root)?;
    if args.len() == 3 {
        let job = rimescope_io::runner::Job {
            images,
            output: root.join("run"),
            colmap: args[1].clone(),
            brush: Some(args[2].clone()),
            steps: 512,
            resolution: 640,
            params: "340,340,320,240".into(),
            quality: "low".into(),
            camera: "PINHOLE".into(),
            gpu: false,
            timeout: 600,
        };
        let model = job.run(&AtomicBool::new(false), |msg| println!("{msg}"))?;
        println!("Open {}", model.display());
    }
    Ok(())
}
#[test]
fn generated_rail_projects_on_front_only() {
    assert_eq!(trace([0.; 3], [0., 0.32, 1.55]), Rgb([246, 48, 26]));
    assert_ne!(trace([0.; 3], [0., 0.32, -1.55]), Rgb([246, 48, 26]));
}
