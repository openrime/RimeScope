//! One aligned pair of 8-bit luma ERP frames. Longitudes wrap, latitude does not.
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{fs, path::Path};

#[derive(Clone, Copy, Default)]
struct Band {
    area: f64,
    se: f64,
    valid: f64,
    abs: f64,
    gt: [f64; 2],
    windows: f64,
    ssim: f64,
}
impl Band {
    fn report(self) -> Value {
        let mse = self.se / self.valid;
        json!({"coverage":self.valid/self.area,"mae":self.abs/self.valid,
            "ws_psnr_db":(mse>0.).then(||10.*(255.*255./mse).log10()),
            "identical":self.valid>0. && self.se==0.,
            "ws_ssim":self.ssim/self.windows,
            "share_gt_10":self.gt[0]/self.valid,"share_gt_20":self.gt[1]/self.valid})
    }
}
#[derive(Default, Clone, Copy)]
struct Moments([i64; 6]);
impl Moments {
    fn add(&mut self, other: Self, sign: i64) {
        for (v, d) in self.0.iter_mut().zip(other.0) {
            *v += sign * d;
        }
    }
    fn ssim(self) -> Option<f64> {
        if self.0[0] != 121 {
            return None;
        }
        let [_, x, y, xx, yy, xy] = self.0.map(|v| v as f64 / 121.);
        Some(
            (2. * x * y + 6.5025) * (2. * (xy - x * y) + 58.5225)
                / ((x * x + y * y + 6.5025) * (xx + yy - x * x - y * y + 58.5225)),
        )
    }
}
pub fn files(
    width: usize,
    reference: &Path,
    candidate: &Path,
    mask: Option<&Path>,
) -> Result<Value> {
    let support = mask.map(|p| read_frame(width, p)).transpose()?;
    score(
        width,
        &read_frame(width, reference)?,
        &read_frame(width, candidate)?,
        support.as_deref(),
    )
}
fn read_frame(width: usize, path: &Path) -> Result<Vec<u8>> {
    ensure!(
        (24..=16384).contains(&width) && width.is_multiple_of(2),
        "expected an even ERP width"
    );

    let n = width * width / 2;
    ensure!(
        fs::metadata(path)?.len() == n as u64,
        "expected a single 2:1 raw grayscale frame"
    );
    let data = fs::read(path)?;
    ensure!(data.len() == n, "truncated frame");
    Ok(data)
}
fn score(w: usize, a: &[u8], b: &[u8], mask: Option<&[u8]>) -> Result<Value> {
    let h = w / 2;
    let supported = |i| mask.is_none_or(|m| m[i] != 0);
    let mut bands = [Band::default(); 4];
    let mut columns = vec![Moments::default(); w];
    let row = |j: usize, sign: i64, cols: &mut [Moments]| {
        for (x, col) in cols.iter_mut().enumerate() {
            let i = j * w + x;
            if supported(i) {
                let (u, v) = (i64::from(a[i]), i64::from(b[i]));
                col.add(Moments([1, u, v, u * u, v * v, u * v]), sign);
            }
        }
    };
    for j in 0..5 {
        row(j, 1, &mut columns);
    }
    for y in 0..h {
        if y >= 6 {
            row(y - 6, -1, &mut columns);
        }
        if y + 5 < h {
            row(y + 5, 1, &mut columns);
        }
        let lat = (0.5 - (y as f64 + 0.5) / h as f64).abs();
        let weight = (lat * std::f64::consts::PI).cos();
        let k = if lat < 1. / 6. {
            1
        } else if lat < 1. / 3. {
            2
        } else {
            3
        };
        let mut window = Moments::default();
        for j in 0..11 {
            window.add(columns[(w + j - 5) % w], 1);
        }
        for x in 0..w {
            let i = y * w + x;
            let diff = f64::from(a[i].abs_diff(b[i]));
            let similarity = window.ssim();
            for idx in [0, k] {
                let band = &mut bands[idx];
                band.area += weight;
                if supported(i) {
                    band.valid += weight;
                    band.abs += weight * diff;
                    band.se += weight * diff * diff;
                    if diff > 10. {
                        band.gt[0] += weight;
                    }
                    if diff > 20. {
                        band.gt[1] += weight;
                    }
                }
                if let Some(s) = similarity {
                    band.ssim += weight * s;
                    band.windows += weight;
                }
            }
            window.add(columns[(w + x - 5) % w], -1);
            window.add(columns[(x + 6) % w], 1);
        }
    }
    ensure!(bands[0].valid > 0., "empty common support");
    Ok(
        json!({"protocol":"erp-gray8-box11-v1","width":w,"height":h,"all":bands[0].report(),
        "latitude_0_30":bands[1].report(),"latitude_30_60":bands[2].report(),"latitude_60_90":bands[3].report()}),
    )
}
#[test]
fn erp_area_mask_and_periodic_windows() -> Result<()> {
    let a = vec![100; 64 * 32];
    let mut b = a.clone();
    b[0] = 120;
    let pole = score(64, &a, &b, None)?;
    b[0] = 100;
    b[1024] = 120;
    let middle = score(64, &a, &b, None)?;
    assert!(middle["all"]["mae"].as_f64() < Some(1.));
    assert!(pole["all"]["mae"].as_f64() < middle["all"]["mae"].as_f64());
    assert_eq!(middle["all"]["share_gt_20"], 0.);
    assert!(middle["all"]["share_gt_10"].as_f64() > Some(0.));
    b.swap(1024, 1056);
    let mid = score(64, &a, &b, None)?;
    assert!(
        (mid["all"]["ws_ssim"].as_f64().unwrap() - middle["all"]["ws_ssim"].as_f64().unwrap())
            .abs()
            < 1e-12
    );
    let mut mask = vec![1; a.len()];
    mask[1056] = 0;
    let matched = score(64, &a, &b, Some(&mask))?;
    assert_eq!(matched["all"]["identical"], true);
    assert_eq!(matched["all"]["ws_ssim"], 1.);
    mask.fill(0);
    assert!(score(64, &a, &b, Some(&mask)).is_err());
    Ok(())
}
// Fixed optical center, right/down/forward axes. Output pixels sample the input
// on rotated rays. Latitude clamps at the pole, longitude is periodic.
fn warp(src: &[u8], width: usize, axis: usize, degrees: f64) -> Vec<u8> {
    let height = width / 2;
    let unit = std::f64::consts::PI / height as f64;
    let (s, c) = degrees.to_radians().sin_cos();
    let i = (axis + 1) % 3;
    let j = (axis + 2) % 3;
    let lon: Vec<_> = (0..width)
        .map(|x| ((x as f64 + 0.5 - height as f64) * unit).sin_cos())
        .collect();
    let mut out = Vec::with_capacity(src.len());
    for y in 0..height {
        let (sy, cy) = ((y as f64 + 0.5 - height as f64 * 0.5) * unit).sin_cos();
        for &(sx, cx) in &lon {
            let mut d = [cy * sx, sy, cy * cx];
            (d[i], d[j]) = (c * d[i] - s * d[j], s * d[i] + c * d[j]);
            let u = (d[0].atan2(d[2]) / unit + height as f64 - 0.5).rem_euclid(width as f64);
            let v = (d[1].atan2(d[0].hypot(d[2])) / unit + height as f64 * 0.5 - 0.5)
                .clamp(0., (height - 1) as f64);
            let x0 = (u as usize) % width;
            let x1 = (x0 + 1) % width;
            let y0 = v as usize;
            let row = |y: usize| {
                f64::from(src[y * width + x0]) * (1. - u.fract())
                    + f64::from(src[y * width + x1]) * u.fract()
            };
            out.push(
                (row(y0) * (1. - v.fract()) + row((y0 + 1).min(height - 1)) * v.fract()).round()
                    as u8,
            );
        }
    }
    out
}

/// Round-trip floor for the specified rotation. An optional independently
/// predicted image must already be in the rotated frame, in the same units.
pub fn rotation(
    width: usize,
    input: &Path,
    axis: &str,
    angle: f64,
    predicted: Option<&Path>,
) -> Result<Value> {
    let index = match axis {
        "pitch" => 0,
        "yaw" => 1,
        "roll" => 2,
        _ => anyhow::bail!("expected pitch, yaw or roll"),
    };
    ensure!(
        angle.is_finite() && angle.abs() <= 360.,
        "invalid rotation angle"
    );
    let image = read_frame(width, input)?;
    let rotated = warp(&image, width, index, angle);
    let back = warp(&rotated, width, index, -angle);
    let floor = score(width, &image, &back, None)?;
    let candidate = if let Some(path) = predicted {
        let other = read_frame(width, path)?;
        Some(json!({"forward":score(width,&rotated,&other,None)?,
            "roundtrip":score(width,&image,&warp(&other,width,index,-angle),None)?}))
    } else {
        None
    };
    Ok(
        json!({"protocol":"erp-so3-gray8-v1","axis":axis,"angle_deg":angle,"width":width,"resampling":floor,"candidate":candidate}),
    )
}

#[test]
fn integer_yaw_wraps_and_full_turn_is_lossless() {
    let input: Vec<u8> = (0..64 * 32).map(|i| (i % 251) as u8).collect();
    for axis in 0..3 {
        for angle in [0., 360., -360.] {
            assert_eq!(warp(&input, 64, axis, angle), input);
        }
        assert_eq!(warp(&vec![17; 64 * 32], 64, axis, 30.), vec![17; 64 * 32]);
    }
    let out = warp(&input, 64, 1, 90.);
    assert_eq!(out[63], input[15]);
    assert_eq!(warp(&out, 64, 1, -90.), input);
    assert_ne!(warp(&input, 64, 0, 45.), input);
}
