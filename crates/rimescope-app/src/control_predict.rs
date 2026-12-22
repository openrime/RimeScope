//! Independent, fixed-size CPU splats for the generated control only.
use super::{F, H, W};
use anyhow::{Context, Result, ensure};
use image::{Rgb, RgbImage};
use nalgebra::{Matrix2x3, Matrix3, Quaternion, UnitQuaternion, Vector2, Vector3};
use ply_rs_bw::{
    parser::{Parser, Reader},
    ply::{DefaultElement, Encoding, Property, PropertyType},
};
use serde_json::json;
use std::{fs, io::BufReader, path::Path};
type V = Vector3<f64>;
struct Splat {
    xyz: V,
    basis: Matrix3<f64>,
    rgb: V,
    alpha: f64,
}
fn read(path: &Path) -> Result<Vec<Splat>> {
    let mut stream = BufReader::new(fs::File::open(path)?);
    let parser = Parser::<DefaultElement>::new();
    let header = parser.read_header(&mut Reader::new(&mut stream))?;
    let v = header.elements.get("vertex").context("no splats")?;
    ensure!(
        header.elements.len() == 1
            && header.encoding == Encoding::BinaryLittleEndian
            && (1..=100000).contains(&v.count)
            && v.properties.len() <= 80
            && v.properties
                .values()
                .all(|p| matches!(p.data_type, PropertyType::Scalar(_))),
        "expected a small binary Gaussian PLY"
    );
    let mut splats = Vec::with_capacity(v.count);
    for _ in 0..v.count {
        let row = parser.read_little_endian_element(&mut stream, v)?;
        let get = |key: &str| -> Result<f64> {
            match row.get(key) {
                Some(Property::Float(x)) if x.is_finite() => Ok(f64::from(*x)),
                _ => anyhow::bail!("bad property {key}"),
            }
        };
        let xyz = V::new(get("x")?, get("y")?, get("z")?);
        let q = Quaternion::new(get("rot_0")?, get("rot_1")?, get("rot_2")?, get("rot_3")?);
        let scale = V::new(get("scale_0")?, get("scale_1")?, get("scale_2")?).map(f64::exp);
        ensure!(
            q.norm() > 1e-8 && scale.iter().all(|s| s.is_finite() && *s > 0.),
            "invalid shape"
        );
        let basis = UnitQuaternion::new_normalize(q)
            .to_rotation_matrix()
            .into_inner()
            * Matrix3::from_diagonal(&scale);
        let rgb = V::new(get("f_dc_0")?, get("f_dc_1")?, get("f_dc_2")?)
            .map(|x| (0.5 + x * 0.28209479177387814).clamp(0., 1.));
        splats.push(Splat {
            xyz,
            basis,
            rgb,
            alpha: 1. / (1. + (-get("opacity")?).exp()),
        });
    }
    Ok(splats)
}
fn render(splats: &[Splat], rot: Matrix3<f64>, eye: V) -> (RgbImage, usize) {
    let mut order: Vec<_> = splats
        .iter()
        .map(|s| (rot * (s.xyz - eye), s))
        .filter(|(p, _)| p.z > 1e-4)
        .collect();
    order.sort_by(|a, b| a.0.z.total_cmp(&b.0.z));
    let mut pixels = vec![(V::zeros(), 1.); (W * H) as usize];
    for (p, s) in order {
        let f = F / p.z;
        let u = p.x * f + W as f64 * 0.5;
        let v = p.y * f + H as f64 * 0.5;
        let jac = Matrix2x3::new(f, 0., -f * p.x / p.z, 0., f, -f * p.y / p.z) * rot * s.basis;
        let cov = jac * jac.transpose() + nalgebra::Matrix2::identity() * 0.3;
        let Some(inv) = cov.try_inverse() else {
            continue;
        };
        let (dx, dy) = (3. * cov[(0, 0)].sqrt(), 3. * cov[(1, 1)].sqrt());
        for y in (v - dy).floor() as u32..((v + dy).ceil() as u32).min(H) {
            for x in (u - dx).floor() as u32..((u + dx).ceil() as u32).min(W) {
                let d = Vector2::new(x as f64 + 0.5 - u, y as f64 + 0.5 - v);
                let m = d.dot(&(inv * d));
                if m > 9. {
                    continue;
                }
                let a = (s.alpha * (-0.5 * m).exp()).min(0.99);
                let (color, t) = &mut pixels[(y * W + x) as usize];
                *color += s.rgb * (*t * a);
                *t *= 1. - a;
            }
        }
    }
    let support = pixels.iter().filter(|(_, t)| *t <= 0.5).count();
    let img = RgbImage::from_fn(W, H, |x, y| {
        Rgb(pixels[(y * W + x) as usize]
            .0
            .map(|x| (255. * x).round() as u8)
            .into())
    });
    (img, support)
}
pub(super) fn predict(root: &Path, out: &Path) -> Result<()> {
    let scene = rimescope_io::load(&root.join("run/sparse/0"))?;
    let centers = (0..25).map(super::center).map(V::from).collect::<Vec<_>>();
    let mut pairs = Vec::new();
    let mut sum = Matrix3::zeros();
    for (i, center) in centers.iter().enumerate() {
        if i % 6 == 3 {
            continue;
        }
        let c = scene
            .cameras
            .iter()
            .find(|c| c.name == format!("{i:03}.png"))
            .context("missing training camera")?;
        sum += Matrix3::from_fn(|r, k| c.axes[r][k]);
        pairs.push((*center, V::from(c.center)));
    }
    ensure!(scene.cameras.len() == 21, "unexpected registered images");
    // All synthetic cameras are parallel. Fit the common world-to-camera
    // orientation from training cameras and scale/translation from their centers.
    let rot = UnitQuaternion::from_matrix(&(sum / 21.))
        .to_rotation_matrix()
        .into_inner();
    let mean = |p: Vec<V>| p.iter().sum::<V>() / p.len() as f64;
    let a = mean(pairs.iter().map(|p| p.0).collect());
    let b = mean(pairs.iter().map(|p| p.1).collect());
    let scale = pairs
        .iter()
        .map(|(x, y)| (rot * (y - b)).dot(&(x - a)))
        .sum::<f64>()
        / pairs
            .iter()
            .map(|(x, _)| (x - a).norm_squared())
            .sum::<f64>();
    ensure!(scale > 0. && scale.is_finite(), "invalid scene alignment");
    let eye = |p: V| b + rot.transpose() * (p - a) * scale;
    let rms = (pairs
        .iter()
        .map(|(x, y)| (eye(*x) - y).norm_squared())
        .sum::<f64>()
        / 21.)
        .sqrt()
        / scale;
    let splats = read(&root.join("run/model.ply"))?;
    fs::create_dir(out)?;
    let mut rows = Vec::new();
    for i in [3, 9, 15, 21] {
        let (image, support) = render(&splats, rot, eye(centers[i]));
        image.save(out.join(format!("{i:03}.png")))?;
        let label = image::open(root.join(format!("validation/{i:03}.png")))?.to_rgb8();
        ensure!(label.dimensions() == (W, H), "bad label size");
        let mse = image
            .as_raw()
            .iter()
            .zip(label.as_raw())
            .map(|(x, y)| (f64::from(*x) - f64::from(*y)).powi(2))
            .sum::<f64>()
            / f64::from(W * H * 3);
        rows.push(json!({"frame":i,"psnr_db":(mse>0.).then(||10.*(65025./mse).log10()),"exact":mse==0.,"opacity_ge_half":support,"pixels":W*H}));
    }
    fs::write(
        out.join("report.json"),
        serde_json::to_vec_pretty(
            &json!({"renderer":"cpu-dc-v1","registered_rms_scene_units":rms,"splats":splats.len(),"front":rows}),
        )?,
    )?;
    Ok(())
}
#[test]
fn near_red_at_center_occludes_blue() {
    let make = |z, c| Splat {
        xyz: V::new(0., 0., z),
        basis: Matrix3::identity() * 0.03,
        rgb: c,
        alpha: 1.,
    };
    let (img, n) = render(
        &[make(2., V::z()), make(1., V::x())],
        Matrix3::identity(),
        V::zeros(),
    );
    assert!(n > 0 && n < (W * H) as usize);
    let c = img.get_pixel(W / 2, H / 2);
    assert!(c[0] > 240 && c[2] < 10);
    assert_eq!(img.get_pixel(0, 0).0, [0; 3]);
}
