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
