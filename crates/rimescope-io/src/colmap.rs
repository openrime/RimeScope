//! COLMAP sparse text export. IDs are not timestamps or contiguous indices.
#[path = "colmap_binary.rs"]
mod binary;
use anyhow::{Context, Result, ensure};
use rimescope_core::{IndexedCamera, Scene};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};

fn number(s: &str) -> Result<f64> {
    let x = s.parse::<f64>()?;
    ensure!(
        x.is_finite() && x.abs() <= f32::MAX as f64,
        "nonfinite or out of range"
    );
    Ok(x)
}
fn lines(path: &Path) -> Result<impl Iterator<Item = std::io::Result<String>>> {
    Ok(
        BufReader::new(File::open(path).with_context(|| path.display().to_string())?)
            .lines()
            .filter(|s| !s.as_ref().is_ok_and(|l| l.trim_start().starts_with('#'))),
    )
}
fn camera(row: &str, models: &HashMap<u32, String>) -> Result<IndexedCamera> {
    let mut fields = row.split_whitespace();
    let id = fields.next().context("image id")?.parse::<u32>()?;
    let mut values = [0.; 7];
    for v in &mut values {
        *v = number(fields.next().context("image transform")?)?;
    }

    let camera = fields.next().context("camera id")?.parse::<u32>()?;

    let name = fields.collect::<Vec<_>>().join(" ");
    pose(id, values, camera, name, models)
}
fn pose(
    id: u32,
    values: [f64; 7],
    camera: u32,
    name: String,
    models: &HashMap<u32, String>,
) -> Result<IndexedCamera> {
    let [w, x, y, z, tx, ty, tz] = values;
    let model = models.get(&camera).context("unknown camera")?.clone();
    ensure!(!name.is_empty(), "image name missing");
    let n = w * w + x * x + y * y + z * z;
    ensure!((n - 1.).abs() < 0.001, "non-unit rotation");
    // Rows of world-to-camera R are the world vectors of the camera axes.
    let s = 2. / n;
    let axes = [
        [
            1. - s * (y * y + z * z),
            s * (x * y - w * z),
            s * (x * z + w * y),
        ],
        [
            s * (x * y + w * z),
            1. - s * (x * x + z * z),
            s * (y * z - w * x),
        ],
        [
            s * (x * z - w * y),
            s * (y * z + w * x),
            1. - s * (x * x + y * y),
        ],
    ];
    let center: [f32; 3] =
        std::array::from_fn(|k| -(axes[0][k] * tx + axes[1][k] * ty + axes[2][k] * tz) as f32);
    ensure!(
        center.iter().all(|x| x.is_finite()),
        "camera center overflow"
    );
    Ok(IndexedCamera {
        id,
        name,
        model,
        center,
        axes: axes.map(|v| v.map(|x| x as f32)),
    })
}
pub fn load(path: &Path) -> Result<Scene> {
    if path.join("images.bin").is_file() {
        return binary::load(path);
    }
    let mut models = HashMap::new();
    for line in lines(&path.join("cameras.txt"))? {
        let row = line?;
        let f = row.split_whitespace().collect::<Vec<_>>();
        if f.is_empty() {
            continue;
        }
        ensure!(
            f.len() >= 5 && f[2].parse::<u32>()? > 0 && f[3].parse::<u32>()? > 0,
            "bad camera"
        );
        for x in &f[4..] {
            number(x)?;
        }
        ensure!(
            models
                .insert(f[0].parse::<u32>()?, f[1].to_string())
                .is_none(),
            "duplicate camera"
        );
    }
    let mut scene = Scene {
        clock: "image_id".into(),
        ..Default::default()
    };
    let image_file = path.join("images.txt");
    let mut images = lines(&image_file)?;
    while let Some(line) = images.next() {
        let row = line?;
        if row.trim().is_empty() {
            continue;
        }
        let c = camera(&row, &models)?;
        let observations = images.next().context("missing POINTS2D line")??;
        let mut f = observations.split_whitespace();
        while let Some(x) = f.next() {
            number(x)?;
            number(f.next().context("missing y")?)?;
            let point = f.next().context("missing point id")?;
            if point != "-1" {
                point.parse::<u64>()?;
            }
        }
        scene.cameras.push(c);
    }
    scene.cameras.sort_by_key(|c| c.id);
    ensure!(
        !scene.cameras.is_empty() && scene.cameras.windows(2).all(|w| w[0].id != w[1].id),
        "missing or duplicate image ID"
    );
    let mut ids = HashSet::new();
    for line in lines(&path.join("points3D.txt"))? {
        let row = line?;
        let f = row.split_whitespace().collect::<Vec<_>>();
        if f.is_empty() {
            continue;
        }
        ensure!(
            f.len() >= 8 && f.len().is_multiple_of(2) && ids.insert(f[0].parse::<u64>()?),
            "invalid point row"
        );
        number(f[7])?;
        scene.landmarks.push([
            number(f[1])? as f32,
            number(f[2])? as f32,
            number(f[3])? as f32,
        ]);
        scene
            .colors
            .push([f[4].parse()?, f[5].parse()?, f[6].parse()?]);
    }
    Ok(scene)
}
#[test]
fn inverse_pose_and_sparse_ids() -> Result<()> {
    let s = load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/colmap"))?;
    assert_eq!(s.clock, "image_id");
    assert_eq!(s.colors, [[17, 80, 210], [230, 60, 40], [64, 210, 100]]);
    assert_eq!(s.cameras[0].id, 7);
    let c = &s.cameras[1];
    assert_eq!(c.name, "view two.jpg");
    assert_eq!(c.id, 41);
    assert!(
        (c.center[0] + 2.).abs() < 1e-5 && (c.center[1] - 1.).abs() < 1e-5 && c.center[2] == -3.
    );
    assert!((c.axes[0][1] + 1.).abs() < 1e-6);
    assert!(s.poses.is_empty());
    assert!(camera("1 0 0 0 0 1 2 3 5 a", &HashMap::from([(5, String::new())])).is_err());
    Ok(())
}
