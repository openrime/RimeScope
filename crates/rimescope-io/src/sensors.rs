use anyhow::{Context, Result, ensure};
use std::{fs::File, path::Path};
use telemetry_parser::tags_impl::{GroupId, TagId, TagValue};
#[derive(Default)]
pub struct Series {
    pub name: String,
    pub points: Vec<[f64; 4]>,
    pub channels: usize,
}
impl Series {
    fn add(&mut self, t: f64, v: [f64; 3]) -> Result<()> {
        ensure!(
            t.is_finite() && v.iter().all(|x| x.is_finite()),
            "invalid sample"
        );
        self.points.push([t, v[0], v[1], v[2]]);
        Ok(())
    }
}
pub struct Sensors {
    pub camera: String,
    pub data: [Series; 3],
}
impl Sensors {
    pub fn summary(&self) -> String {
        self.data.iter().fold(self.camera.clone(), |s, d| {
            format!("{s}   {}: {}", d.name, d.points.len())
        })
    }
}
pub fn load(path: &Path) -> Result<Sensors> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    let input = telemetry_parser::Input::from_stream(&mut f, len, path, |_| {}, Default::default())
        .context("telemetry-parser could not identify the recording")?;
    let mut data = ["Gyro (deg/s)", "Accel (m/s²)", "Exposure (ms)"].map(|s| Series {
        name: s.into(),
        channels: 3,
        ..Default::default()
    });
    data[2].channels = 1;
    for row in telemetry_parser::util::normalized_imu(&input, None)? {
        if let Some(v) = row.gyro {
            data[0].add(row.timestamp_ms, v)?
        }
        if let Some(v) = row.accl {
            data[1].add(row.timestamp_ms, v)?
        }
    }
    for packet in input.samples.iter().flatten() {
        if let Some(item) = packet
            .tag_map
            .as_ref()
            .and_then(|g| g.get(&GroupId::Exposure))
            .and_then(|x| x.get(&TagId::Data))
            && let TagValue::Vec_TimeScalar_f64(values) = &item.value
        {
            // The Insta360 parser emits seconds for both time and shutter duration.
            if input.camera_type().starts_with("Insta360") {
                for sample in values.get() {
                    if sample.v > 0. && sample.v.is_finite() {
                        data[2].add(sample.t * 1000., [sample.v * 1000., 0., 0.])?
                    }
                }
            }
        }
    }
    for s in &mut data {
        s.points.sort_by(|a, b| a[0].total_cmp(&b[0]));
        if let (Some(first), Some(last)) = (s.points.first(), s.points.last()) {
            eprintln!(
                "{} n={} first={first:?} last={last:?}",
                s.name,
                s.points.len()
            );
        }
    }
    Ok(Sensors {
        camera: format!(
            "{} {}",
            input.camera_type(),
            input.camera_model().map_or("", String::as_str)
        ),
        data,
    })
}
