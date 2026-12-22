//! Distinguish Gaussian attributes before treating vertices as ordinary points.
use anyhow::{Context, Result, ensure};
use ply_rs_bw::{
    parser::{Parser, Reader},
    ply::{DefaultElement, Encoding, Property, PropertyType},
};
use rimescope_core::Scene;
use std::{fs, io::BufRead, path::Path};
pub fn load(path: &Path) -> Result<Scene> {
    let mut input = std::io::BufReader::new(fs::File::open(path)?);
    let mut s = Scene::default();
    if !points(&mut input, &mut s)? {
        s.gaussians = Some(fs::read(path)?);
    }
    Ok(s)
}
fn points(input: &mut impl BufRead, s: &mut Scene) -> Result<bool> {
    let parser = Parser::<DefaultElement>::new();
    let header = parser.read_header(&mut Reader::new(&mut *input))?;
    let v = header.elements.get("vertex").context("missing vertex")?;
    let has = |key: &str| v.properties.contains_key(key);
    let required = [
        "opacity", "f_dc_0", "f_dc_1", "f_dc_2", "scale_0", "scale_1", "scale_2", "rot_0", "rot_1",
        "rot_2", "rot_3",
    ];
    if required.iter().any(|k| has(k)) {
        ensure!(
            required.iter().all(|k| has(k)) && ["x", "y", "z"].iter().all(|k| has(k)),
            "incomplete Gaussian properties"
        );
        return Ok(false);
    }
    ensure!(
        header.elements.len() == 1
            && (1..=5_000_000).contains(&v.count)
            && v.properties.len() <= 64
            && v.properties
                .values()
                .all(|p| matches!(p.data_type, PropertyType::Scalar(_))),
        "expected a bounded vertex-only point cloud"
    );
    let rgb = ["red", "green", "blue"];
    let color = rgb.iter().any(|k| has(k));
    let mut line = String::new();
    for _ in 0..v.count {
        let row = match header.encoding {
            Encoding::Ascii => {
                line.clear();
                ensure!(input.read_line(&mut line)? > 0, "truncated point cloud");
                parser.read_ascii_element(line.trim_end(), v)?
            }
            Encoding::BinaryLittleEndian => parser.read_little_endian_element(input, v)?,
            Encoding::BinaryBigEndian => parser.read_big_endian_element(input, v)?,
        };
        let axis = |key: &str| -> Result<f64> {
            let x = match row.get(key) {
                Some(Property::Double(x)) => *x,
                Some(Property::Float(x)) => f64::from(*x),
                _ => anyhow::bail!("expected float or double {key}"),
            };
            ensure!(x.is_finite(), "invalid coordinate");
            Ok(x)
        };
        s.landmarks.push([axis("x")?, axis("y")?, axis("z")?]);
        if color {
            let channel = |key: &str| -> Result<u8> {
                match row.get(key) {
                    Some(Property::UChar(x)) => Ok(*x),
                    _ => anyhow::bail!("expected uchar {key}"),
                }
            };
            s.colors
                .push([channel("red")?, channel("green")?, channel("blue")?]);
        }
    }
    Ok(true)
}
#[test]
fn binary_rgb_and_invalid_gaussian() -> Result<()> {
    let mut raw=b"ply\nformat binary_little_endian 1.0\nelement vertex 1\nproperty float x\nproperty float y\nproperty float z\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nend_header\n".to_vec();
    for x in [1f32, -2., 3.] {
        raw.extend(x.to_le_bytes());
    }
    raw.extend([24, 100, 120]);
    let mut s = Scene::default();
    assert!(points(&mut raw.as_slice(), &mut s)?);
    assert_eq!(s.landmarks, [[1., -2., 3.]]);
    assert_eq!(s.colors, [[24, 100, 120]]);
    raw.pop();
    assert!(points(&mut raw.as_slice(), &mut s).is_err());
    let mut bad =
        &b"ply\nformat ascii 1.0\nelement vertex 1\nproperty float f_dc_0\nend_header\n1\n"[..];
    assert!(points(&mut bad, &mut s).is_err());
    Ok(())
}

#[test]
fn double_precision_cloud() -> Result<()> {
    let mut s = Scene::default();
    let mut raw=&b"ply\nformat ascii 1.0\nelement vertex 1\nproperty double x\nproperty double y\nproperty double z\nend_header\n500000.01 0 0\n"[..];
    assert!(points(&mut raw, &mut s)?);
    assert_eq!(s.landmarks[0][0], 500000.01);
    Ok(())
}
