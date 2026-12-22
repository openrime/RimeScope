use super::*;
use rimescope_core::Residual;
fn uv(r: &csv::StringRecord) -> Result<[f32; 2]> {
    let p: [f32; 2] = [r[4].parse()?, r[5].parse()?];
    ensure!(p.iter().all(|v| v.is_finite()), "invalid pixel");
    Ok(p)
}
pub(super) fn read(path: &Path, m: &serde_json::Value, mut s: Scene) -> Result<Scene> {
    ensure!(s.clock == "panorama-pts-end-v1", "unknown capture clock");
    s.poses = trajectory(&path.join("trajectories/optimized.tum"))?;
    s.landmarks = points(&path.join("geometry/landmarks.ply"))?;
    let mut times = BTreeMap::new();
    for r in rows(
        &path.join("timestamps.csv"),
        "frame,eye0_pts_us,eye1_pts_us,imu_center_us,curq_center_us,tarq_key_us",
    )? {
        let index = r[0].parse()?;
        let t = [
            r[1].parse::<i64>()?,
            r[2].parse()?,
            r[3].parse()?,
            r[4].parse()?,
            r[5].parse()?,
        ];
        ensure!(
            times.insert(index, t).is_none()
                && s.frames
                    .last()
                    .is_none_or(|p| p.index < index && p.timing.is_some_and(|v| v[0] < t[0])),
            "unordered frame or time"
        );
        s.frames.push(Frame {
            index,
            timing: Some(t),
            pair: None,
            views: vec![],
            metrics: vec![],
        });
    }
    ensure!(
        m["frames"] == times.len() && !times.is_empty(),
        "frame count"
    );
    if let Some(size) = m.get("preview_size") {
        let [w, h]: [u32; 2] = serde_json::from_value(size.clone())?;
        let sizes: [[u32; 2]; 2] = serde_json::from_value(m["sensor_sizes"].clone())?;
        ensure!(
            (1..=2048).contains(&w)
                && (1..=2048).contains(&h)
                && sizes.iter().flatten().all(|v| *v > 0)
                && times.len() <= 384,
            "preview dimensions"
        );
        s.eye_scale = Some(sizes.map(|[x, y]| [w as f32 / x as f32, h as f32 / y as f32]));
        let mut remaining = 256 * 1024 * 1024_u64;
        for i in 0..times.len() {
            let mut read = |eye: usize| -> Result<Vec<u8>> {
                let p = path.join(format!("eye{eye}/{i:04}.jpg"));
                let len = fs::metadata(&p)?.len();
                remaining = remaining
                    .checked_sub(len)
                    .context("preview budget exceeded")?;
                let data = fs::read(p)?;
                ensure!(data.starts_with(&[255, 216]), "invalid stereo preview");
                Ok(data)
            };
            s.eye_jpeg.push([read(0)?, read(1)?]);
        }
    }
    if let Some(count) = m.get("held_endpoints") {
        let mut reader = csv::Reader::from_path(path.join("geometry/heldout.csv"))?;
        let base = "frame,eye,track,u_px,v_px,pred_u_px,pred_v_px,row_delta_us,x,y,z,parallax_deg,error_deg,first_row,support,source_pts_us";
        let header = reader.headers()?;
        ensure!(
            header.iter().eq(base.split(','))
                || header.iter().eq(base.split(',').chain(["incidence_deg"])),
            "invalid held endpoint header"
        );
        let data = reader.records().collect::<Result<Vec<_>, _>>()?;
        ensure!(
            count.as_u64() == Some(data.len() as u64),
            "incorrect holdout count"
        );
        let mut unique = std::collections::BTreeSet::new();
        for row in data {
            let h = endpoint(&row)?;
            ensure!(
                unique.insert((h.eye, h.track))
                    && times.get(&h.frame).map(|t| t[h.eye as usize]) == Some(row[15].parse()?),
                "duplicate or unsynchronized endpoint"
            );
            s.held.push(h);
        }
    }
    let count = m["observations"]
        .as_u64()
        .context("missing observation count")?;
    if count == 0 {
        return Ok(s);
    }
    let a = rows(
        &path.join("geometry/observations.csv"),
        "frame,eye,landmark_id,observation_index,u_px,v_px,source_pts_us",
    )?;
    let b = rows(
        &path.join("geometry/predictions.csv"),
        "frame,eye,landmark_id,observation_index,u_px,v_px,row_delta_us",
    )?;
    ensure!(
        a.len() == b.len() && a.len() as u64 == count,
        "observation count"
    );
    let mut seen = std::collections::BTreeSet::new();
    for (i, (r, p)) in a.iter().zip(b.iter()).enumerate() {
        let frame = r[0].parse()?;
        let eye = r[1].parse::<u8>()?;
        let landmark = r[2].parse::<usize>()?;
        let key = (frame, eye, landmark, r[3].parse::<usize>()?);
        let dt = p[6].parse::<f64>()?;
        ensure!(
            dt.is_finite()
                && eye < 2
                && landmark < s.landmarks.len()
                && seen.insert(key)
                && r.iter().take(4).eq(p.iter().take(4))
                && times.get(&frame).map(|v| v[eye as usize]) == Some(r[6].parse()?),
            "invalid observation key or PTS on line {}",
            i + 2
        );
        s.observations
            .entry((frame, eye))
            .or_default()
            .push(Residual {
                landmark,
                observed: uv(r)?,
                prediction: uv(p)?,
                row_delta_us: dt,
            });
    }
    Ok(s)
}

fn endpoint(r: &csv::StringRecord) -> Result<rimescope_core::HeldPoint> {
    ensure!(matches!(r.len(), 16 | 17), "invalid endpoint record");
    let num = |i: usize| -> Result<f64> {
        let x = r[i].parse::<f64>()?;
        ensure!(x.is_finite(), "invalid coordinate");
        Ok(x)
    };
    let uv = |i| -> Result<[f32; 2]> {
        let p = [num(i)? as f32, num(i + 1)? as f32];
        ensure!(p.iter().all(|x| x.is_finite()), "invalid pixel");
        Ok(p)
    };
    let mut h = rimescope_core::HeldPoint {
        frame: r[0].parse()?,
        eye: r[1].parse()?,
        track: r[2].parse()?,
        observed: uv(3)?,
        predicted: None,
        xyz: None,
        row_delta_us: num(7)?,
        parallax_deg: None,
        error_deg: None,
        incidence_deg: if r.get(16).is_some_and(|s| !s.is_empty()) {
            let angle = num(16)?;
            ensure!((0.0..=180.).contains(&angle), "invalid incidence angle");
            Some(angle)
        } else {
            None
        },
        first_row: num(13)?,
        support: r[14].parse()?,
    };
    ensure!(
        h.eye < 2 && h.support >= 3 && (0.0..=1.0).contains(&h.first_row),
        "invalid holdout record"
    );
    if (8..=12).any(|i| !r[i].is_empty()) {
        h.xyz = Some([num(8)?, num(9)?, num(10)?]);
        let p = num(11)?;
        let e = num(12)?;
        ensure!(
            (0.0..=180.).contains(&p) && (0.0..=180.).contains(&e),
            "invalid endpoint angles"
        );
        h.parallax_deg = Some(p);
        h.error_deg = Some(e);
    }
    if !r[5].is_empty() || !r[6].is_empty() {
        ensure!(h.xyz.is_some(), "prediction without geometry");
        h.predicted = Some(uv(5)?);
    }
    Ok(h)
}

#[test]
fn holdout_is_distinct_from_training() -> Result<()> {
    let record = |s: &str| csv::StringRecord::from(s.split(',').collect::<Vec<_>>());
    let point = endpoint(&record("12,1,7,3,4,6,8,0,1,2,3,4,5,0.9,3,400"))?;
    assert_eq!(point.pixel_error(), Some(5.));
    assert_eq!(point.incidence_deg, None);
    let base = "12,1,7,3,4,,,0,,,,,,0.9,3,400,";
    for bad in ["NaN", "-0.01", "181", "inf"] {
        assert!(endpoint(&record(&format!("{base}{bad}"))).is_err());
    }
    assert_eq!(
        endpoint(&record(&format!("{base}90")))?.incidence_deg,
        Some(90.)
    );
    assert_eq!(point.xyz, Some([1., 2., 3.]));
    assert!(endpoint(&record("12,1,7,3,4,6,8,0,,,,,,0.9,3,400")).is_err());
    assert!(
        endpoint(&record("12,1,7,3,4,,,0,,,,,,0.9,3,400"))?
            .xyz
            .is_none()
    );
    Ok(())
}
