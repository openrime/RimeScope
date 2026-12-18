use crate::movie::{Movie, Packet};
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};
#[derive(Debug)]
pub struct Field {
    pub path: String,
    pub tag: String,
    pub typ: u8,
    pub width: usize,
    pub count: usize,
    pub pos: u64,
    pub bytes: Vec<u8>,
}
impl Field {
    pub fn text(&self) -> String {
        if matches!(self.typ, b'c' | b'F') {
            String::from_utf8_lossy(&self.bytes)
                .trim_end_matches('\0')
                .to_string()
        } else {
            self.sample(0)
                .unwrap_or_else(|| format!("{:02x?}", &self.bytes[..self.bytes.len().min(12)]))
        }
    }
    fn width(&self) -> Option<usize> {
        Some(match self.typ {
            b'b' | b'B' => 1,
            b's' | b'S' => 2,
            b'l' | b'L' | b'f' => 4,
            b'j' | b'J' | b'd' => 8,
            _ => return None,
        })
    }
    pub fn sample(&self, i: usize) -> Option<String> {
        let n = self.width()?;
        if i >= self.count || self.width == 0 || !self.width.is_multiple_of(n) {
            return None;
        }
        let row = &self.bytes[i * self.width..(i + 1) * self.width];
        let mut cols = vec![];
        for c in row.chunks_exact(n) {
            cols.push(match self.typ {
                b'f' => format!("{:.6}", f32::from_be_bytes(c.try_into().ok()?)),
                b'd' => format!("{:.8}", f64::from_be_bytes(c.try_into().ok()?)),
                _ => integer(c, self.typ)?.to_string(),
            })
        }
        Some(cols.join("  "))
    }
    fn times(&self) -> Result<Vec<i64>> {
        ensure!(
            Some(self.width) == self.width(),
            "expected scalar time column"
        );
        self.bytes
            .chunks_exact(self.width)
            .map(|b| integer(b, self.typ).context("non-integer or overflowing time"))
            .collect()
    }
}
fn integer(b: &[u8], typ: u8) -> Option<i64> {
    Some(match typ {
        b'b' => b[0] as i8 as i64,
        b'B' => b[0] as i64,
        b's' => i16::from_be_bytes(b.try_into().ok()?) as i64,
        b'S' => u16::from_be_bytes(b.try_into().ok()?) as i64,
        b'l' => i32::from_be_bytes(b.try_into().ok()?) as i64,
        b'L' => u32::from_be_bytes(b.try_into().ok()?) as i64,
        b'j' => i64::from_be_bytes(b.try_into().ok()?),
        b'J' => i64::try_from(u64::from_be_bytes(b.try_into().ok()?)).ok()?,
        _ => return None,
    })
}
fn fields(
    mut b: &[u8],
    prefix: &str,
    mut pos: u64,
    depth: usize,
    out: &mut Vec<Field>,
) -> Result<()> {
    ensure!(depth < 16, "nesting limit");
    let mut index = 0;
    while !b.is_empty() {
        ensure!(b.len() >= 8, "short header at {pos}");
        let tag = std::str::from_utf8(&b[..4])?;
        ensure!(
            tag.bytes().all(|c| c.is_ascii_graphic() || c == b' '),
            "bad key at {pos}"
        );
        let width = b[5] as usize;
        let count = u16::from_be_bytes([b[6], b[7]]) as usize;
        let len = width * count;
        let end = 8 + len.next_multiple_of(4);
        ensure!(
            b.len() >= end && out.len() < 65536,
            "bad length or field limit at {pos}"
        );
        if b[4] == 0 {
            fields(
                &b[8..8 + len],
                &format!("{prefix}/{tag}[{index}]"),
                pos + 8,
                depth + 1,
                out,
            )?
        } else {
            out.push(Field {
                path: prefix.to_owned(),
                tag: tag.to_owned(),
                typ: b[4],
                width,
                count,
                pos,
                bytes: b[8..8 + len].to_vec(),
            })
        }
        index += 1;
        b = &b[end..];
        pos += end as u64;
    }
    Ok(())
}
pub fn read(f: &mut File, p: &Packet) -> Result<Vec<Field>> {
    f.seek(SeekFrom::Start(p.pos))?;
    let mut b = vec![0; p.size];
    f.read_exact(&mut b)?;
    let mut out = vec![];
    fields(&b, "", p.pos, 0, &mut out)?;
    Ok(out)
}
#[derive(Default, Clone)]
pub struct Mapping {
    pub data: String,
    pub link: String,
    pub base: String,
    pub offsets: String,
}
fn one<'a>(mut it: impl Iterator<Item = &'a Field>) -> Result<&'a Field> {
    let f = it.next().context("missing field")?;
    ensure!(it.next().is_none(), "ambiguous field");
    Ok(f)
}
impl Mapping {
    pub fn map<'a>(&self, fields: &'a [Field]) -> Result<(&'a Field, Vec<i64>)> {
        let data = one(fields.iter().filter(|f| f.tag == self.data))?;
        let group = if self.link.is_empty() {
            &data.path
        } else {
            let root = data.path.split('/').nth(1);
            &one(fields.iter().filter(|f| {
                f.path.split('/').nth(1) == root && f.tag == self.link && f.text() == self.data
            }))?
            .path
        };
        let col = |s: &str| one(fields.iter().filter(|f| &f.path == group && f.tag == s))?.times();
        let base = if self.base.is_empty() {
            0
        } else {
            let a = col(&self.base)?;
            ensure!(a.len() == 1, "base requires one value");
            a[0]
        };
        let times = rimescope_core::sample_times(base, &col(&self.offsets)?, data.count)
            .context("sample count mismatch or overflow")?;
        Ok((data, times))
    }
}
pub fn summary(movie: &Movie, track: usize, m: &Mapping) -> Result<String> {
    let mut f = File::open(&movie.path)?;
    let mut steps = vec![];
    let mut missing = 0;
    let mut bad = 0;
    let mut first = vec![];
    let mut n = 0;
    let mut prev: Option<i64> = None;
    for p in movie.packets.iter().filter(|p| p.track == track) {
        let fields = read(&mut f, p)?;
        if !fields.iter().any(|v| v.tag == m.data) {
            missing += 1;
            continue;
        }
        let Ok((_, ts)) = m.map(&fields) else {
            bad += 1;
            prev = None;
            continue;
        };
        for t in ts {
            if first.len() < 4 {
                first.push(t)
            }
            if let Some(last) = prev {
                ensure!(steps.len() < 8_000_000, "analysis sample limit");
                steps.push(t.checked_sub(last).context("delta overflow")?)
            }
            prev = Some(t);
            n += 1
        }
    }
    ensure!(
        !steps.is_empty(),
        "no usable intervals, missing={missing} invalid={bad}"
    );
    steps.sort_unstable();
    let p50 = steps[steps.len() / 2];
    Ok(format!(
        "Decoded  samples={n} first={first:?} missing={missing} invalid={bad}\ndt ticks P50={p50} P95={} max={} backwards={} duplicates={} gaps(>2xP50)={}",
        steps[steps.len() * 95 / 100],
        steps[steps.len() - 1],
        steps.partition_point(|x| *x < 0),
        steps.iter().filter(|x| **x == 0).count(),
        steps.iter().filter(|x| **x > p50.saturating_mul(2)).count()
    ))
}
pub fn brand(path: &Path) -> Result<String> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    let v = telemetry_parser::Input::from_stream(&mut f, len, path, |_| {}, Default::default())?;
    Ok(format!(
        "telemetry-parser: {} {:?}, packets={}   {}",
        v.camera_type(),
        v.camera_model(),
        v.samples.as_ref().map_or(0, Vec::len),
        match telemetry_parser::util::normalized_imu(&v, None) {
            Ok(rows) => format!(
                "Normalized IMU rows={} gyro={} accel={}",
                rows.len(),
                rows.iter().filter(|r| r.gyro.is_some()).count(),
                rows.iter().filter(|r| r.accl.is_some()).count()
            ),
            Err(e) => format!("IMU unavailable: {e}"),
        }
    ))
}
#[test]
fn associated_times() -> Result<()> {
    let mut v = vec![];
    fields(b"DATAf\x04\0\x02\0\0\0\0\0\0\0\0", "/root/a", 0, 0, &mut v)?;
    fields(
        b"LINKF\x04\0\x01DATABASEl\x04\0\x01\0\0\0\x02OFFSs\x02\0\x02\xff\xff\0\x04",
        "/root/b",
        0,
        0,
        &mut v,
    )?;
    let m = Mapping {
        data: "DATA".into(),
        base: "BASE".into(),
        link: "LINK".into(),
        offsets: "OFFS".into(),
    };
    assert_eq!(m.map(&v)?.1, [1, 6]);
    v[0].count = 1;
    assert!(m.map(&v).is_err());
    Ok(())
}
