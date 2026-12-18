//! Standard little-endian COLMAP sparse reconstruction files.
use super::*;
use std::io::{Read, Seek, SeekFrom};

struct Input {
    file: BufReader<File>,
    len: u64,
}
impl Input {
    fn open(path: &Path) -> Result<Self> {
        let file = File::open(path).with_context(|| path.display().to_string())?;
        Ok(Self {
            len: file.metadata()?.len(),
            file: BufReader::new(file),
        })
    }
    fn bytes<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut b = [0; N];
        self.file.read_exact(&mut b)?;
        Ok(b)
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.bytes()?))
    }
    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.bytes()?))
    }
    fn real(&mut self) -> Result<f64> {
        let x = f64::from_le_bytes(self.bytes()?);
        ensure!(
            x.is_finite() && x.abs() <= f32::MAX as f64,
            "invalid number"
        );
        Ok(x)
    }
    fn count(&mut self, limit: u64) -> Result<u64> {
        let n = self.u64()?;
        ensure!(n <= limit, "model count exceeds {limit}");
        Ok(n)
    }
    fn skip(&mut self, width: u64) -> Result<()> {
        let n = self.u64()?;
        let end = self
            .file
            .stream_position()?
            .checked_add(n.checked_mul(width).context("invalid array size")?)
            .context("offset overflow")?;
        ensure!(end <= self.len, "truncated observation table");
        self.file.seek(SeekFrom::Start(end))?;
        Ok(())
    }
    fn done(&mut self) -> Result<()> {
        ensure!(
            self.file.stream_position()? == self.len,
            "unexpected trailing bytes"
        );
        Ok(())
    }
}
const MODELS: [(&str, usize); 12] = [
    ("SIMPLE_PINHOLE", 3),
    ("PINHOLE", 4),
    ("SIMPLE_RADIAL", 4),
    ("RADIAL", 5),
    ("OPENCV", 8),
    ("OPENCV_FISHEYE", 8),
    ("FULL_OPENCV", 12),
    ("FOV", 5),
    ("SIMPLE_RADIAL_FISHEYE", 4),
    ("RADIAL_FISHEYE", 5),
    ("THIN_PRISM_FISHEYE", 12),
    ("RAD_TAN_THIN_PRISM_FISHEYE", 16),
];
pub(super) fn load(path: &Path) -> Result<Scene> {
    let mut models = HashMap::new();
    let mut f = Input::open(&path.join("cameras.bin"))?;
    for _ in 0..f.count(100_000)? {
        let id = f.u32()?;
        let model = f.u32()?;
        let &(label, n) = MODELS
            .get(model as usize)
            .with_context(|| format!("unsupported camera model {model}"))?;
        ensure!(f.u64()? > 0 && f.u64()? > 0, "invalid image dimensions");
        for _ in 0..n {
            f.real()?;
        }
        ensure!(
            models.insert(id, label.to_owned()).is_none(),
            "duplicate camera"
        )
    }
    f.done()?;
    let mut s = Scene {
        clock: "image_id".into(),
        ..Default::default()
    };
    let mut f = Input::open(&path.join("images.bin"))?;
    for _ in 0..f.count(1_000_000)? {
        let id = f.u32()?;
        let mut transform = [0.; 7];
        for v in &mut transform {
            *v = f.real()?
        }
        let camera_id = f.u32()?;
        let mut name = vec![];
        (&mut f.file).take(8193).read_until(0, &mut name)?;
        ensure!(name.pop() == Some(0), "unterminated image name");
        let name = String::from_utf8(name)?;
        s.cameras
            .push(pose(id, transform, camera_id, name, &models)?);
        f.skip(24)?;
    }
    f.done()?;
    s.cameras.sort_by_key(|c| c.id);
    ensure!(
        !s.cameras.is_empty() && s.cameras.windows(2).all(|p| p[0].id != p[1].id),
        "missing or duplicate image ID"
    );
    let mut f = Input::open(&path.join("points3D.bin"))?;
    let mut ids = HashSet::new();
    for _ in 0..f.count(10_000_000)? {
        ensure!(ids.insert(f.u64()?), "duplicate point ID");
        s.landmarks
            .push([f.real()? as f32, f.real()? as f32, f.real()? as f32]);
        s.colors.push(f.bytes()?);
        f.real()?;
        f.skip(8)?;
    }
    f.done()?;
    Ok(s)
}
#[test]
fn known_model_and_truncation() -> Result<()> {
    let d = std::env::temp_dir().join(format!("scope-model-{}", std::process::id()));
    std::fs::create_dir(&d)?;
    let mut cameras = 1u64.to_le_bytes().to_vec();
    cameras.extend(7u32.to_le_bytes());
    cameras.extend(1u32.to_le_bytes());
    for n in [640u64, 480] {
        cameras.extend(n.to_le_bytes())
    }
    for x in [500f64, 500., 320., 240.] {
        cameras.extend(x.to_le_bytes())
    }
    std::fs::write(d.join("cameras.bin"), cameras)?;
    let mut images = 1u64.to_le_bytes().to_vec();
    images.extend(9u32.to_le_bytes());
    for x in [1f64, 0., 0., 0., -2., 0., 4.] {
        images.extend(x.to_le_bytes())
    }
    images.extend(7u32.to_le_bytes());
    images.extend(b"left.jpg\0");
    images.extend(0u64.to_le_bytes());
    std::fs::write(d.join("images.bin"), images)?;
    let mut points = 1u64.to_le_bytes().to_vec();
    points.extend(89u64.to_le_bytes());
    for x in [1f64, 2., 3.] {
        points.extend(x.to_le_bytes())
    }
    points.extend([33, 60, 81]);
    points.extend(1f64.to_le_bytes());
    points.extend(0u64.to_le_bytes());
    std::fs::write(d.join("points3D.bin"), &points)?;
    let scene = load(&d)?;
    assert_eq!(scene.cameras[0].center, [2., 0., -4.]);
    assert_eq!(scene.colors, [[33, 60, 81]]);
    assert_eq!(scene.landmarks, [[1., 2., 3.]]);
    points.pop();
    std::fs::write(d.join("points3D.bin"), points)?;
    assert!(load(&d).is_err());
    for name in ["cameras.bin", "images.bin", "points3D.bin"] {
        std::fs::remove_file(d.join(name))?
    }
    std::fs::remove_dir(d)?;
    Ok(())
}
