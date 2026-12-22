use crate::{
    movie::Movie,
    tags::{Field, Mapping, read},
};
use anyhow::{Context, Result, ensure};
use std::{fs::File, path::Path};
use telemetry_parser::tags_impl::{GroupId, TagId, TagValue};
#[derive(Default)]
pub struct Series {
    pub name: String,
    pub points: Vec<[f64; 5]>,
    pub channels: usize,
    sources: std::collections::BTreeMap<&'static str, usize>,
    rejected: usize,
}
impl Series {
    fn quality(&self) -> serde_json::Value {
        let mut duplicate = 0usize;
        let mut backwards = 0usize;
        let mut intervals = Vec::with_capacity(self.points.len());
        for w in self.points.windows(2) {
            let dt = w[1][0] - w[0][0];
            if dt < 0. {
                backwards += 1
            } else if dt == 0. {
                duplicate += 1
            } else {
                intervals.push(dt)
            }
        }
        intervals.sort_unstable_by(f64::total_cmp);
        let quantile = |q: usize| {
            intervals
                .get(intervals.len().saturating_sub(1) * q / 100)
                .copied()
        };
        let limit = quantile(50).map(|dt| dt * 3.);
        let gaps = limit.map(|t| intervals.iter().filter(|&&v| v > t).count());
        serde_json::json!({"channel":self.name,"samples":self.points.len(),"rejected":self.rejected,"clock_counts":self.sources,
            "duplicates":duplicate,"backwards":backwards,"gap_count":gaps,"gap_threshold_ms":limit,
            "positive_dt_ms":{"p50":quantile(50),"p95":quantile(95),"max":intervals.last()}})
    }
    fn add(&mut self, t: f64, v: &[f64]) {
        self.push(t, v, "parser")
    }
    fn push(&mut self, t: f64, v: &[f64], clock: &'static str) {
        self.rejected += 1;

        if v.len() != self.channels || !t.is_finite() || !v.iter().all(|n| n.is_finite()) {
            return;
        }
        let mut p = [t, 0., 0., 0., 0.];
        p[1..=v.len()].copy_from_slice(v);
        if self.channels == 4 {
            let norm = v.iter().map(|x| x * x).sum::<f64>().sqrt();
            if !(0.8..=1.2).contains(&norm) {
                return;
            }
        }
        self.rejected -= 1;
        *self.sources.entry(clock).or_default() += 1;
        self.points.push(p)
    }
    fn gps(&mut self, t: f64, lat: f64, lon: f64, source: &'static str) {
        if lat.abs() <= 90. && lon.abs() <= 180. {
            self.push(t, &[lat, lon], source)
        }
    }
}
pub struct Sensors {
    pub camera: String,
    pub data: [Series; 6],
    pub timing: serde_json::Value,
}
impl Sensors {
    fn new(camera: String) -> Self {
        Self {
            camera,
            timing: serde_json::Value::Null,
            data: [
                ("Gyro deg/s", 3),
                ("ACCL m/s²", 3),
                ("Exposure ms", 1),
                ("CurQ", 4),
                ("TarQ", 4),
                ("GPS", 2),
            ]
            .map(|(n, channels)| Series {
                name: n.into(),
                channels,
                ..Default::default()
            }),
        }
    }
    fn finish(mut self) -> Self {
        self.timing = serde_json::json!({"version":1,"order":"decoder output before display sorting","channels":self.data.iter().map(Series::quality).collect::<Vec<_>>()});
        for d in &mut self.data {
            d.points.sort_by(|a, b| a[0].total_cmp(&b[0]));
        }
        self
    }
    pub fn summary(&self) -> String {
        self.data.iter().fold(self.camera.clone(), |s, d| {
            format!("{s}   {}: {}", d.name, d.points.len())
        })
    }
}
fn valid_profile(v: &serde_json::Value) -> bool {
    v.is_object()
        && (v.get("version").is_none() || v["version"] == 1)
        && [
            "current",
            "target",
            "gyro",
            "accel",
            "gps9",
            "exposure_seconds",
        ]
        .iter()
        .any(|k| v.get(*k).is_some())
        && [
            "current",
            "target",
            "gyro",
            "accel",
            "gps9",
            "exposure_seconds",
            "link",
            "offsets_us",
        ]
        .iter()
        .all(|k| {
            v.get(*k)
                .is_none_or(|f| f.as_str().is_some_and(|s| s.len() == 4 && s.is_ascii()))
        })
        && v.get("bases_us").is_none_or(|f| {
            f.as_array().is_some_and(|arr| {
                !arr.is_empty()
                    && arr
                        .iter()
                        .all(|f| f.as_str().is_some_and(|s| s.len() == 4 && s.is_ascii()))
            })
        })
        && v.get("exposure_byte").is_none_or(serde_json::Value::is_u64)
}
#[test]
fn reject_unknown_version() {
    assert!(!valid_profile(
        &serde_json::json!({"gyro":"RATE","current":"bad"})
    ));
    assert!(valid_profile(
        &serde_json::json!({"gyro":"RATE","version":1})
    ));
    assert!(!valid_profile(
        &serde_json::json!({"gyro":"RATE","version":2})
    ));
}
fn extension(path: &Path) -> Result<String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    ensure!(
        !ext.is_empty() && ext.bytes().all(|c| c.is_ascii_alphanumeric()),
        "expected a media file extension"
    );
    Ok(format!("{ext}.json"))
}
fn user_profiles() -> Option<std::path::PathBuf> {
    let get = |k: &str| {
        std::env::var_os(k)
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let root = if cfg!(windows) {
        get("APPDATA")
    } else {
        get("XDG_CONFIG_HOME").or_else(|| get("HOME").map(|p| p.join(".config")))
    };
    root.map(|p| p.join("RimeScope/profiles"))
}
fn read_profile(path: &Path) -> Result<serde_json::Value> {
    let v: serde_json::Value = serde_json::from_reader(
        File::open(path).with_context(|| format!("Open profile {}", path.display()))?,
    )
    .with_context(|| format!("Parse profile {}", path.display()))?;
    ensure!(
        valid_profile(&v),
        "Invalid or unsupported sensor profile {}",
        path.display()
    );
    Ok(v)
}
pub fn install_profile(media: &Path, file: &Path) -> Result<std::path::PathBuf> {
    install_into(
        media,
        file,
        &user_profiles().context("User profile directory unavailable")?,
    )
}
fn install_into(media: &Path, file: &Path, dir: &Path) -> Result<std::path::PathBuf> {
    let value = read_profile(file)?;
    let target = dir.join(extension(media)?);
    std::fs::create_dir_all(dir)?;
    if target.try_exists()? {
        ensure!(
            read_profile(&target)? == value,
            "A different profile exists at {}",
            target.display()
        );
    } else {
        serde_json::to_writer_pretty(File::create_new(&target)?, &value)?;
    }
    Ok(target)
}
fn profile(path: &Path, explicit: Option<&Path>) -> Result<Option<serde_json::Value>> {
    if let Some(file) = explicit {
        return read_profile(file).map(Some);
    }
    if let Some(file) = std::env::var_os("RIMESCOPE_PROFILE") {
        return read_profile(Path::new(&file)).map(Some);
    }
    let Ok(name) = extension(path) else {
        return Ok(None);
    };
    for dir in [
        user_profiles(),
        Some(std::env::current_exe()?.with_file_name("profiles")),
    ]
    .into_iter()
    .flatten()
    {
        let file = dir.join(&name);
        if file.try_exists()? {
            return read_profile(&file).map(Some);
        }
    }
    Ok(None)
}
pub fn load(path: &Path) -> Result<Sensors> {
    load_profile(path, None)
}
pub fn load_profile(path: &Path, explicit: Option<&Path>) -> Result<Sensors> {
    if let Some(p) = profile(path, explicit)? {
        return mapped(&crate::movie::open(path)?, &p);
    }
    external(path)
}
pub fn load_movie(movie: &Movie) -> Result<Sensors> {
    movie_profile(movie, None)
}
pub fn movie_profile(movie: &Movie, explicit: Option<&Path>) -> Result<Sensors> {
    if let Some(p) = profile(&movie.path, explicit)? {
        return mapped(movie, &p);
    }
    external(&movie.path)
}
fn sample_times(fields: &[Field], tag: &str, profile: &serde_json::Value) -> Option<Vec<i64>> {
    for base in profile["bases_us"].as_array()? {
        for link in ["", profile["link"].as_str().unwrap_or_default()] {
            let m = Mapping {
                data: tag.into(),
                link: link.into(),
                base: base.as_str()?.into(),
                offsets: profile["offsets_us"].as_str()?.into(),
            };
            if let Ok((_, times)) = m.map(fields) {
                return Some(times);
            }
        }
    }
    None
}
fn scalar(bytes: &[u8]) -> Option<f64> {
    Some(f32::from_be_bytes(bytes.get(..4)?.try_into().ok()?) as f64)
}
fn mapped(movie: &Movie, p: &serde_json::Value) -> Result<Sensors> {
    let mut file = File::open(&movie.path)?;
    let mut out = Sensors::new("GPMF · mapped".into());
    let mut bad = 0;
    let mut empty_fields = 0;
    let mut gps_clock = None;
    for packet in &movie.packets {
        let Ok(fields) = read(&mut file, packet) else {
            bad += 1;
            continue;
        };
        let ms = packet.us as f64 / 1000.;
        for (idx, key) in [
            "gyro",
            "accel",
            "exposure_seconds",
            "current",
            "target",
            "gps9",
        ]
        .into_iter()
        .enumerate()
        {
            let Some(tag) = p[key].as_str() else { continue };
            let Some(f) = fields.iter().find(|f| f.tag == tag) else {
                continue;
            };
            let d = &mut out.data[idx];
            if idx == 2 {
                if let Some(x) = f
                    .bytes
                    .get(p["exposure_byte"].as_u64().unwrap_or_default() as usize..)
                    .and_then(scalar)
                    && x > 0.
                {
                    d.push(ms, &[x * 1000.], "packet_pts")
                }
                continue;
            }
            if idx == 5 {
                if f.typ == b'l' && f.width == 36 {
                    for r in f.bytes.as_chunks::<36>().0 {
                        let val =
                            |i: usize| i32::from_be_bytes([r[i], r[i + 1], r[i + 2], r[i + 3]]);
                        let stamp = (val(20), val(24));
                        if matches!(val(32), 2 | 3) && (stamp == (0, 0) || gps_clock != Some(stamp))
                        {
                            d.gps(ms, val(0) as f64 / 1e7, val(4) as f64 / 1e7, "packet_pts");
                            gps_clock = Some(stamp)
                        }
                    }
                }
                continue;
            }
            if f.typ != b'f' || f.width != d.channels * 4 {
                bad += 1;
                continue;
            }
            let times = if f.count > 1 || idx < 2 {
                sample_times(&fields, tag, p)
            } else {
                None
            };
            if times.is_none() && f.count > 1 {
                bad += 1;
                continue;
            }
            if f.count == 0 {
                empty_fields += 1;
            }
            for (i, row) in f.bytes.chunks_exact(f.width).enumerate() {
                let mut v = [0.; 4];
                for (x, b) in v.iter_mut().zip(row.as_chunks::<4>().0) {
                    *x = scalar(b).context("short float")?;
                    if idx == 0 {
                        *x = x.to_degrees()
                    }
                }
                let t = times
                    .as_ref()
                    .and_then(|a| a.get(i))
                    .map_or(ms, |u| *u as f64 / 1000.);
                d.push(
                    t,
                    &v[..d.channels],
                    if times.as_ref().and_then(|a| a.get(i)).is_some() {
                        "mapped"
                    } else {
                        "estimated_pts"
                    },
                )
            }
        }
    }
    let estimated: usize = out
        .data
        .iter()
        .filter_map(|d| d.sources.get("estimated_pts"))
        .sum();
    out.camera.push_str(&format!(
        " · profile {} · {estimated} PTS-estimated motion samples · GPS/exposure use packet PTS · {empty_fields} empty motion fields",
        if p.get("version").is_some() {
            "v1"
        } else {
            "legacy"
        }
    ));
    if bad > 0 {
        out.camera
            .push_str(&format!(" · {bad} bad packets/fields skipped"))
    }
    Ok(out.finish())
}
fn external(path: &Path) -> Result<Sensors> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    let input=telemetry_parser::Input::from_stream(&mut f,len,path,|_|{},Default::default()).context("No supported telemetry. For custom GPMF select a JSON profile or set RIMESCOPE_PROFILE.")?;
    let mut out = Sensors::new(format!(
        "{} {}",
        input.camera_type(),
        input.camera_model().map_or("", String::as_str)
    ));
    let data = &mut out.data;
    match telemetry_parser::util::normalized_imu(&input, None) {
        Ok(rows) => {
            for row in rows {
                if let Some(v) = row.gyro {
                    data[0].add(row.timestamp_ms, &v)
                }
                if let Some(v) = row.accl {
                    data[1].add(row.timestamp_ms, &v)
                }
            }
        }
        Err(e) => out.camera.push_str(&format!(" · IMU: {e}")),
    }
    let mut gps_start = None;
    for packet in input.samples.iter().flatten() {
        let Some(tags) = &packet.tag_map else {
            continue;
        };
        let get = |g, t| tags.get(&g)?.get(&t).map(|v| &v.value);
        if let Some(TagValue::Vec_TimeScalar_f64(values)) = get(GroupId::Exposure, TagId::Data)
            && input.camera_type().starts_with("Insta360")
        {
            for s in values.get() {
                if s.v > 0. {
                    data[2].add(s.t * 1000., &[s.v * 1000.])
                }
            }
        }
        if let Some(TagValue::u32x2(r)) = get(GroupId::Exposure, TagId::ShutterSpeed) {
            let (n, d) = *r.get();
            if n > 0 && d > 0 {
                data[2].add(packet.timestamp_ms, &[1000. * n as f64 / d as f64])
            }
        }
        if let Some(TagValue::Vec_TimeQuaternion_f64(values)) =
            get(GroupId::Quaternion, TagId::Data)
            && input.camera_type().starts_with("DJI")
        {
            data[3].name = "DJI attitude".into();
            for s in values.get() {
                let v = &s.v;
                data[3].add(s.t, &[v.w, v.x, v.y, v.z])
            }
        }
        if let Some(TagValue::Vec_GpsData(values)) = get(GroupId::GPS, TagId::Data) {
            for s in values.get() {
                if s.is_acquired && s.unix_timestamp.is_finite() {
                    let t = *gps_start.get_or_insert(s.unix_timestamp);
                    data[5].name = "GPS (estimated time)".into();
                    data[5].gps(
                        (s.unix_timestamp - t) * 1000.,
                        s.lat,
                        s.lon,
                        "relative_gps_estimate",
                    )
                }
            }
        }
    }
    Ok(out.finish())
}
#[test]
fn invalid_data_is_not_a_fix_or_pose() {
    let mut s = Sensors::new("test".into());
    s.data[5].gps(0., 91., 10., "parser");
    s.data[5].gps(0., 1., f64::NAN, "parser");
    s.data[3].add(0., &[0.; 4]);
    assert!(s.data.iter().all(|d| d.points.is_empty()));
    s.data[5].gps(1., 47., -122., "parser");
    s.data[3].add(0., &[1., 0., 0., 0.]);
    assert_eq!(s.data[5].points[0][2], -122.);
    assert_eq!(s.data[3].points.len(), 1);
}
#[test]
fn nonuniform_profile_and_malformed_column() {
    let mut fields = Vec::new();
    for (tag, values) in [
        ("DATA", vec![0i32, 0, 0]),
        ("TIME", vec![100]),
        ("DIFF", vec![1, 6, 8]),
    ] {
        fields.push(Field {
            path: "/a".into(),
            tag: tag.into(),
            typ: b'l',
            width: 4,
            count: values.len(),
            pos: 0,
            bytes: values.into_iter().flat_map(i32::to_be_bytes).collect(),
        })
    }
    let profile = serde_json::json!({"bases_us":["TIME"],"offsets_us":"DIFF"});
    assert_eq!(
        sample_times(&fields, "DATA", &profile),
        Some(vec![101, 106, 108])
    );
    fields[2].bytes.truncate(4);
    assert_eq!(sample_times(&fields, "DATA", &profile), None);
}
#[test]
fn clock_prefixed_device_and_damaged_tail() -> Result<()> {
    use std::io::Write;
    let path = std::env::temp_dir().join(format!(
        "sensor-fixture-{}-{}.bin",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    let mut file = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)?;
    let mut payload = vec![];
    for (tag, kind, w, values) in [
        (
            "RATE",
            b'f',
            12,
            vec![1f32.to_bits(), 0, 0, 0, 1f32.to_bits(), 0],
        ),
        ("ORIG", b'L', 4, vec![1500]),
        ("DIFF", b'L', 4, vec![0, 1001]),
        ("POSE", b'f', 16, vec![1f32.to_bits(), 0, 0, 0]),
        ("GOAL", b'f', 16, vec![0, 1f32.to_bits(), 0, 0]),
        ("TIME", b'f', 4, vec![0.002f32.to_bits()]),
        (
            "GPS9",
            b'l',
            36,
            vec![470000000, (-1220000000i32) as u32, 0, 0, 0, 0, 120, 0, 3],
        ),
    ] {
        payload.extend_from_slice(tag.as_bytes());
        payload.extend([kind, w, 0, (values.len() * 4 / w as usize) as u8]);
        payload.extend(values.into_iter().flat_map(u32::to_be_bytes))
    }
    file.write_all(&1500u64.to_le_bytes())?;
    file.write_all(b"DEVC")?;
    file.write_all(&[0, 4, 0, (payload.len() / 4) as u8])?;
    file.write_all(&payload)?;
    drop(file);
    let packet = crate::movie::Packet {
        track: 4,
        us: 3200,
        pos: 0,
        size: payload.len() + 16,
    };
    let mut bad = packet.clone();
    bad.size -= 1;
    let movie = Movie {
        path: path.clone(),
        video: vec![],
        dimensions: vec![],
        pts_us: vec![],
        duration: 1.,
        short_tail: false,
        last_us: 0,
        reordered: false,
        keyframes: vec![],
        packets: vec![bad, packet],
    };
    let profile = serde_json::json!({"gyro":"RATE","bases_us":["ORIG"],"offsets_us":"DIFF","current":"POSE","target":"GOAL","gps9":"GPS9","exposure_seconds":"TIME"});
    let result = mapped(&movie, &profile);
    std::fs::remove_file(path)?;
    let s = result?;
    assert!(s.camera.contains("1 bad"));
    assert_eq!(s.data[0].points[1][0], 2.501);
    assert!((s.data[0].points[0][1] - 57.29578).abs() < 1e-4);
    assert!((s.data[2].points[0][1] - 2.).abs() < 1e-5);
    assert_eq!(s.data[3].points[0], [3.2, 1., 0., 0., 0.]);
    assert_eq!(s.data[4].points[0], [3.2, 0., 1., 0., 0.]);
    assert_eq!(s.data[5].points[0][2], -122.);
    Ok(())
}

#[test]
fn acquisition_order_survives_display_sort() {
    let mut s = Sensors::new(String::new());
    for t in [0., 1., 1., 0., 1., 2., 20.] {
        s.data[2].push(t, &[1.], "packet_pts");
    }
    let s = s.finish();
    let m = &s.timing["channels"][2];
    assert_eq!(m["backwards"], 1);
    assert_eq!(m["duplicates"], 1);
    assert_eq!(m["gap_count"], 1);
    assert_eq!(m["clock_counts"]["packet_pts"], 7);
    assert_eq!(m["positive_dt_ms"]["max"], 18.);
    assert_eq!(s.data[2].points[1][0], 0.);
}

#[test]
fn profile_import_is_idempotent_and_preserves_conflicts() -> Result<()> {
    let tmp = std::env::temp_dir().join(format!(
        "profile-import-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    std::fs::create_dir(&tmp)?;
    let media = Path::new("test.SAMPLE");
    let candidate = tmp.join("candidate.json");
    let profiles = tmp.join("profiles");
    assert!(profile(media, Some(&candidate)).is_err());
    std::fs::write(&candidate, r#"{"gyro":"RATE","version":1}"#)?;
    let out = install_into(media, &candidate, &profiles)?;
    assert_eq!(out, profiles.join("sample.json"));
    let bytes = std::fs::read(&out)?;
    assert_eq!(install_into(media, &candidate, &profiles)?, out);
    std::fs::write(&candidate, r#"{"gyro":"TURN","version":1}"#)?;
    assert!(install_into(media, &candidate, &profiles).is_err());
    assert_eq!(std::fs::read(&out)?, bytes);
    std::fs::remove_file(&candidate)?;
    std::fs::remove_file(&out)?;
    std::fs::remove_dir(&profiles)?;
    std::fs::remove_dir(&tmp)?;
    Ok(())
}
