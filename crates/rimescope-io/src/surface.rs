//! Read one camera's depth and correspondence candidates on demand.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

pub struct Sequence {
    root: PathBuf,
    width: usize,
    views: BTreeMap<usize, Value>,
}
pub struct Surface {
    pub samples: Vec<[f32; 3]>,
    targets: Vec<[u32; 4]>,
}
impl Surface {
    pub fn lookup(&self, index: u32) -> Option<[u32; 3]> {
        let i = self.targets.binary_search_by_key(&index, |t| t[0]).ok()?;
        let [_, prev, next, peer] = self.targets[i];
        Some([prev, next, peer])
    }
}
fn read(path: &Path, size: usize, hash: &Value) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    fs::File::open(path)?
        .take(size as u64 + 1)
        .read_to_end(&mut data)?;
    ensure!(
        data.len() == size && hash == &format!("{:x}", Sha256::digest(&data)),
        "invalid length or digest for {}",
        path.display()
    );
    Ok(data)
}
fn decode(map: &[u8], links: &[u8]) -> Result<Surface> {
    ensure!(
        map.len().is_multiple_of(12) && links.len().is_multiple_of(16),
        "partial map record"
    );
    let mut samples = Vec::with_capacity(map.len() / 12);
    let mut ids = Vec::with_capacity(links.len() / 16);
    let mut iter = links.as_chunks::<16>().0.iter();
    for (i, b) in map.as_chunks::<12>().0.iter().enumerate() {
        let s = b.as_chunks::<4>().0;
        let [d, g, k] = [s[0], s[1], s[2]].map(f32::from_le_bytes);
        ensure!(
            d.is_finite()
                && d >= 0.
                && g.is_finite()
                && g >= 0.
                && (0. ..=10.).contains(&k)
                && k.fract() == 0.
                && k != 6.,
            "invalid sample"
        );
        if k == 10. {
            let a = iter.next().context("missing target")?.as_chunks::<4>().0;
            let row = [a[0], a[1], a[2], a[3]].map(u32::from_le_bytes);
            let valid = |p: u32| (p as usize) < map.len() / 12;
            ensure!(
                d > 0.
                    && row[0] as usize == i
                    && valid(row[1])
                    && valid(row[2])
                    && (valid(row[3]) || row[3] == u32::MAX),
                "bad correspondence"
            );
            ids.push(row);
        }
        samples.push([d, g, k]);
    }
    ensure!(iter.next().is_none(), "extra target");
    Ok(Surface {
        samples,
        targets: ids,
    })
}
impl Sequence {
    pub fn open(root: &Path, audit: &Value, frames: &[u64], width: u32) -> Result<Self> {
        let m: Value =
            serde_json::from_reader(fs::File::open(root.join("surface.json"))?.take(1 << 20))?;
        ensure!(
            audit["split"] == "training"
                && m["protocol"] == "temporal-surface-v1"
                && m["width"] == width
                && (16..=2048).contains(&width)
                && m["targets"] == true
                && m["capture_sha256"]
                    .as_str()
                    .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                && m["capture_sha256"] == audit["capture_sha256"]
                && m["channels"]
                    == serde_json::json!(["range_model_units", "cost_margin", "status"]),
            "wrong capture or surface protocol"
        );
        let mut views = BTreeMap::new();
        for v in m["views"].as_array().context("surface views")? {
            let i = frames
                .binary_search(&v["frame"].as_u64().context("frame")?)
                .ok()
                .context("frame not in panels")?;
            let eye = v["eye"].as_u64().context("eye")?;
            ensure!(
                eye <= 1
                    && i > 0
                    && i + 1 < frames.len()
                    && v["previous"] == frames[i - 1]
                    && v["next"] == frames[i + 1]
                    && views.insert(2 * i + eye as usize, v.clone()).is_none(),
                "bad or duplicate surface frame"
            );
        }
        ensure!(
            !views.is_empty() && views.keys().all(|idx| views.contains_key(&(idx ^ 1))),
            "incomplete camera pairs"
        );
        Ok(Self {
            root: root.into(),
            width: width as usize,
            views,
        })
    }
    pub fn first(&self) -> usize {
        self.views.keys().next().copied().unwrap_or(0) / 2
    }
    pub fn load(&self, row: usize) -> Result<Option<Surface>> {
        let Some(v) = self.views.get(&row) else {
            return Ok(None);
        };
        let count = usize::try_from(v["counts"][10].as_u64().context("missing support count")?)?;
        let n = self.width * self.width;
        ensure!(count <= n, "support exceeds image");
        let base = self.root.join(format!("{}-{}", v["frame"], row % 2));
        let map = read(&base.with_extension("f32"), 12 * n, &v["map_sha256"])?;
        let targets = read(
            &base.with_extension("targets"),
            16 * count,
            &v["targets_sha256"],
        )?;
        Ok(Some(decode(&map, &targets)?))
    }
}
#[test]
fn never_infer_a_peer_or_accept_shifted_pixels() {
    let map = [1f32, 8., 10., 0., 0., 7.]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    let refs = |i: u32, p: u32| {
        [i, 1, 0, p]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>()
    };
    let valid = decode(&map, &refs(0, u32::MAX)).unwrap();
    assert_eq!(valid.lookup(0), Some([1, 0, u32::MAX]));
    assert_eq!(valid.lookup(1), None);
    assert!(decode(&map, &refs(1, 1)).is_err());
    assert!(decode(&map, &refs(0, 2)).is_err());
    assert!(decode(&map, &[]).is_err());
    assert!(decode(&map[1..], &[]).is_err());
}
