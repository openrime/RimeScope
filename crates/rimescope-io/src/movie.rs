use anyhow::{Context, Result, ensure};
use std::{
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
};

#[derive(Debug, Clone)]
pub struct Movie {
    pub path: PathBuf,
    pub video: Vec<(usize, String)>,
    pub packets: Vec<Packet>,
    pub pts_us: Vec<i64>,
    pub dimensions: Vec<[usize; 2]>,
    pub duration: f64,
    pub short_tail: bool,
    pub last_us: i64,
    pub keyframes: Vec<i64>,
    pub reordered: bool,
}
#[derive(Clone, Debug)]
pub struct Packet {
    pub track: usize,
    pub us: i64,
    pub pos: u64,
    pub size: usize,
}
fn val<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    line.split('|').find_map(|s| s.strip_prefix(name))
}
fn check_runtime(version: &str, decoders: &str, required: &[&str]) -> Result<()> {
    let tag = version
        .split_whitespace()
        .nth(2)
        .context("missing FFmpeg version")?;
    if let Some((major, minor)) = tag.trim_start_matches('n').split_once('.')
        && let Ok(major) = major.parse::<u32>()
    {
        let minor = minor
            .chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse::<u32>()
            .unwrap_or(0);
        ensure!(
            (major, minor) >= (5, 1),
            "FFmpeg 5.1+ required, found {tag}"
        );
    }
    for codec in required {
        ensure!(
            decoders
                .lines()
                .any(|l| l.split_whitespace().nth(1) == Some(codec)),
            "FFmpeg is missing a {codec} decoder. Install a build with {codec} support."
        );
    }
    Ok(())
}
fn runtime(data: &serde_json::Value) -> Result<()> {
    let codecs = data["streams"]
        .as_array()
        .context("missing streams")?
        .iter()
        .filter(|s| s["codec_type"] == "video")
        .take(2)
        .filter_map(|s| s["codec_name"].as_str())
        .filter(|s| matches!(*s, "hevc" | "h264"))
        .collect::<Vec<_>>();
    let out = Command::new("ffmpeg")
        .arg("-decoders")
        .output()
        .context("Install FFmpeg 5.1+ on PATH")?;
    ensure!(out.status.success(), "Could not query FFmpeg decoders");
    check_runtime(
        &String::from_utf8_lossy(&out.stderr),
        &String::from_utf8_lossy(&out.stdout),
        &codecs,
    )
}
#[test]
fn decoder_failures() {
    assert!(check_runtime("ffmpeg version 4.4", " V..... h264", &["h264"]).is_err());
    assert!(check_runtime("ffmpeg version 5.1", " V..... h264", &["hevc"]).is_err());
    assert!(check_runtime("ffmpeg version N-123", " V..... hevc", &["hevc"]).is_ok());
}
pub fn open(path: &Path) -> Result<Movie> {
    open_indexed(path, false)
}
pub fn open_indexed(path: &Path, index: bool) -> Result<Movie> {
    open_tracks(path, index, &[])
}
pub fn open_tracks(path: &Path, index: bool, selection: &[usize]) -> Result<Movie> {
    ensure!(
        selection.len() <= 2 && (selection.len() < 2 || selection[0] != selection[1]),
        "select one or two distinct stream indices"
    );
    let mut pts_us = vec![];
    let path = path.canonicalize()?;
    let probe=Command::new("ffprobe").args(["-v","error","-show_entries","stream=index,id,has_b_frames,codec_type,codec_tag_string,codec_name,width,height:format=start_time,duration","-of","json"]).arg(&path).output().context("Install FFmpeg and ffprobe on PATH")?;
    ensure!(
        probe.status.success(),
        "{}",
        String::from_utf8_lossy(&probe.stderr)
    );
    let data: serde_json::Value = serde_json::from_slice(&probe.stdout)?;
    runtime(&data)?;
    let mut reordered = false;
    let mut keyframes = Vec::new();
    let mut video = vec![];
    let mut dimensions = vec![];
    let mut meta = vec![];
    for s in data["streams"].as_array().context("no streams")? {
        let i = s["index"].as_u64().context("stream index")? as usize;
        if s["codec_type"] == "video"
            && video.len() < 2
            && (selection.is_empty() || selection.contains(&i))
        {
            reordered |= s["has_b_frames"].as_u64().unwrap_or_default() > 0;
            dimensions.push([
                s["width"].as_u64().unwrap_or_default() as usize,
                s["height"].as_u64().unwrap_or_default() as usize,
            ]);
            video.push((
                i,
                format!(
                    "{} {} {}x{}",
                    s["id"].as_str().unwrap_or("?"),
                    s["codec_name"].as_str().unwrap_or("?"),
                    s["width"],
                    s["height"]
                ),
            ))
        }
        if s["codec_tag_string"] == "gpmd" {
            meta.push(i)
        }
    }
    ensure!(!video.is_empty(), "no video tracks");
    if !selection.is_empty() {
        ensure!(video.len() == selection.len(), "missing selected stream");
        if video[0].0 != selection[0] {
            video.reverse();
            dimensions.reverse();
        }
    }
    let sec = |key: &str| {
        data["format"][key]
            .as_str()
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(0.)
    };
    let start = sec("start_time");
    let mut duration = sec("duration");
    let mut packets = vec![];
    let length = path.metadata()?.len();
    let mut ends = vec![0f64; video.len()];
    let mut last_pts = vec![i64::MIN; video.len()];
    let mut short_tail = false;
    {
        let mut child = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-show_entries",
                "packet=stream_index,pts_time,duration_time,size,pos,flags",
                "-of",
                "compact=p=0:nk=0",
            ])
            .arg(&path)
            .stdout(Stdio::piped())
            .spawn()?;
        let read = (|| -> Result<()> {
            for row in BufReader::new(child.stdout.take().context("packet pipe")?).lines() {
                let row = row?;
                let Some(i) = val(&row, "stream_index=").and_then(|s| s.parse::<usize>().ok())
                else {
                    continue;
                };
                let Some(t) = val(&row, "pts_time=").and_then(|s| s.parse::<f64>().ok()) else {
                    continue;
                };
                if !t.is_finite() {
                    continue;
                }
                let Some(pos) = val(&row, "pos=").and_then(|s| s.parse::<u64>().ok()) else {
                    continue;
                };
                let Some(bytes) = val(&row, "size=").and_then(|s| s.parse::<u64>().ok()) else {
                    continue;
                };
                if bytes == 0
                    || pos.checked_add(bytes).is_none_or(|end| end > length)
                    || val(&row, "flags=").is_some_and(|f| f.contains('C'))
                {
                    if video.iter().any(|v| v.0 == i) {
                        short_tail = true;
                        break;
                    }
                    continue;
                }
                if let Some(j) = video.iter().position(|v| v.0 == i) {
                    let dt = val(&row, "duration_time=")
                        .and_then(|s| s.parse::<f64>().ok())
                        .filter(|n| n.is_finite() && *n > 0. && *n <= 1.)
                        .unwrap_or(0.);
                    ends[j] = ends[j].max(t - start + dt);
                    last_pts[j] = last_pts[j].max(((t - start) * 1e6).round() as i64);
                }
                if i == video[0].0 && val(&row, "flags=").is_some_and(|f| f.contains('K')) {
                    ensure!(keyframes.len() < 2_000_000, "keyframe limit");
                    keyframes.push(((t - start) * 1e6).round() as i64);
                }
                if i == video[0].0 && index {
                    ensure!(pts_us.len() < 2_000_000, "PTS limit");
                    pts_us.push(((t - start) * 1e6).round() as i64);
                }
                if meta.contains(&i) {
                    let size = val(&row, "size=").context("missing size")?.parse()?;
                    ensure!(
                        size <= 16 * 1024 * 1024 && packets.len() < 2_000_000,
                        "metadata limit"
                    );
                    packets.push(Packet {
                        track: i,
                        us: ((t - start) * 1e6).round() as i64,
                        pos: val(&row, "pos=").context("packet not seekable")?.parse()?,
                        size,
                    });
                }
            }
            Ok(())
        })();
        if read.is_err() || short_tail {
            let _ = child.kill();
        }
        let status = child.wait()?;
        read?;
        ensure!(status.success() || short_tail, "packet index failed");
        let common = ends.into_iter().fold(f64::INFINITY, f64::min);
        if common > 0. {
            short_tail |= duration - common > 0.15;
            duration = common;
            packets.retain(|p| (p.us as f64) < duration * 1e6);
            pts_us.retain(|p| (*p as f64) < duration * 1e6)
        } else {
            anyhow::bail!("No complete pair of video packets")
        }
    }
    packets.sort_by_key(|p| p.us);
    ensure!(duration.is_finite() && duration > 0., "missing duration");
    pts_us.sort_unstable();
    pts_us.dedup();
    keyframes.sort_unstable();
    Ok(Movie {
        keyframes,
        reordered,
        last_us: last_pts.into_iter().min().context("missing video PTS")?,
        short_tail,
        pts_us,
        path,
        video,
        dimensions,
        packets,
        duration,
    })
}
pub struct Picture {
    pub us: i64,
    pub rgb: Vec<u8>,
}
impl Picture {
    pub fn near_white(&self) -> bool {
        !self.rgb.is_empty() && self.rgb.iter().step_by(31).all(|&x| x >= 250)
    }
}
pub struct Decoder {
    child: Child,
    pipe: ChildStdout,
    times: Receiver<i64>,
    bytes: usize,
}
impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Decoder {
    pub fn start(
        path: &Path,
        index: usize,
        start: f64,
        w: usize,
        h: usize,
        limit: Option<usize>,
    ) -> Result<Self> {
        Self::start_region(path, index, start, w, h, limit, None)
    }
    pub(crate) fn start_region(
        path: &Path,
        index: usize,
        start: f64,
        w: usize,
        h: usize,
        limit: Option<usize>,
        crop: Option<[usize; 2]>,
    ) -> Result<Self> {
        ensure!(
            start.is_finite() && start >= 0. && w > 0 && h > 0 && w <= 4096 && h <= 4096,
            "invalid preview"
        );
        let filter = if let Some([x, y]) = crop {
            format!("crop={w}:{h}:{x}:{y}:exact=1,setsar=1,settb=1/1000000,showinfo")
        } else {
            format!(
                "scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,settb=1/1000000,showinfo"
            )
        };
        let mut cmd = Command::new("ffmpeg");
        cmd.args([
            "-hide_banner",
            "-nostats",
            "-nostdin",
            "-xerror",
            "-threads",
            "4",
            "-copyts",
            "-start_at_zero",
        ]);
        if start > 0. {
            cmd.args(["-ss", &format!("{start:.6}")]);
        }
        cmd.arg("-i").arg(path).args([
            "-map",
            &format!("0:{index}"),
            "-an",
            "-fps_mode",
            "passthrough",
            "-vf",
            &filter,
        ]);
        if let Some(n) = limit {
            cmd.args(["-frames:v", &n.to_string()]);
        }
        let mut child = cmd
            .args(["-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("FFmpeg 5.1+ decoder required on PATH")?;
        let pipe = child.stdout.take().context("video pipe")?;
        let err = child.stderr.take().context("timestamp pipe")?;
        let (tx, times) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                if line.contains("showinfo")
                    && let Some((_, s)) = line.split_once(" pts:")
                    && let Some(t) = s.split_whitespace().next().and_then(|v| v.parse().ok())
                {
                    if tx.send(t).is_err() {
                        break;
                    }
                } else if line.to_lowercase().contains("error") {
                    eprintln!("{line}")
                }
            }
        });
        Ok(Self {
            child,
            pipe,
            times,
            bytes: w * h * 3,
        })
    }
    pub fn next_picture(&mut self) -> Result<Option<Picture>> {
        let mut rgb = vec![0; self.bytes];
        if self.pipe.read(&mut rgb[..1])? == 0 {
            ensure!(
                self.child.wait()?.success(),
                "FFmpeg decoding failed, check stream and decoder support"
            );
            return Ok(None);
        }
        self.pipe.read_exact(&mut rgb[1..])?;
        let us = self
            .times
            .recv_timeout(std::time::Duration::from_secs(5))
            .context("missing display timestamp")?;
        Ok(Some(Picture { us, rgb }))
    }
}
pub struct Pair {
    decoders: Vec<Decoder>,
    start_us: i64,
    limit: Option<i64>,
    last: Option<i64>,
}
impl Pair {
    /// Explicit recovery only. Never use this path for normal playback or audits.
    pub fn recover(
        m: &Movie,
        after: i64,
        crop: Option<[usize; 2]>,
    ) -> Result<(Self, Vec<Picture>)> {
        let mut error = None;
        for &us in m
            .keyframes
            .iter()
            .filter(|&&k| k > after && k <= m.last_us)
            .take(4)
        {
            let mut pair = Self::region(m, (us - 10).max(0) as f64 / 1e6, crop)?;
            match pair.read() {
                Ok(Some(batch)) if batch[0].us.abs_diff(us) <= 5000 => return Ok((pair, batch)),
                Err(e) => error = Some(e),
                _ => {}
            }
        }
        Err(error.unwrap_or_else(|| {
            anyhow::anyhow!("No decodable keyframe pair in the next four groups")
        }))
    }
    pub fn start(m: &Movie, start: f64) -> Result<Self> {
        Self::region(m, start, None)
    }
    pub fn region(m: &Movie, start: f64, crop: Option<[usize; 2]>) -> Result<Self> {
        if let Some([x, y]) = crop {
            ensure!(
                m.dimensions
                    .iter()
                    .all(|[w, h]| x.saturating_add(512) <= *w && y.saturating_add(512) <= *h),
                "invalid 512x512 region"
            );
        }
        ensure!(start.is_finite() && start >= 0., "invalid seek");
        // In fragmented recordings a keyframe DTS can precede the requested display
        // time even though its PTS is later. Decode through the reorder window.
        let seek = if m.reordered {
            (start - 0.5).max(0.)
        } else {
            start
        };
        Ok(Self {
            start_us: (start * 1e6).round() as i64,
            limit: m.short_tail.then_some(m.last_us),
            last: None,
            decoders: m
                .video
                .iter()
                .map(|v| Decoder::start_region(&m.path, v.0, seek, 512, 512, None, crop))
                .collect::<Result<_>>()?,
        })
    }
    pub fn read(&mut self) -> Result<Option<Vec<Picture>>> {
        loop {
            if self
                .last
                .zip(self.limit)
                .is_some_and(|(last, limit)| last >= limit)
            {
                return Ok(None);
            }
            let mut out = vec![];
            for d in &mut self.decoders {
                if let Some(p) = d.next_picture()? {
                    out.push(p)
                }
            }
            if out.is_empty() {
                return Ok(None);
            }
            ensure!(
                out.len() == self.decoders.len(),
                "video tracks ended at different frames"
            );
            if out.len() == 2 {
                ensure!(
                    out[0].us.abs_diff(out[1].us) <= 5000,
                    "eyes differ by more than 5 ms: {} vs {}",
                    out[0].us,
                    out[1].us
                )
            }
            self.last = Some(out[0].us);
            if out[0].us >= self.start_us {
                return Ok(Some(out));
            }
        }
    }
}
fn media_id(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    std::io::copy(&mut std::fs::File::open(path)?, &mut h)?;
    Ok(format!("{:x}", h.finalize()))
}
impl Movie {
    pub fn bookmark(&self, out: &Path, us: i64) -> Result<()> {
        ensure!((0..=self.last_us).contains(&us), "timestamp out of range");
        let v = serde_json::json!({"version":1,"source":media_id(&self.path)?,"us":us,"tracks":self.video.iter().map(|v|v.0).collect::<Vec<_>>()});
        serde_json::to_writer(std::fs::File::create_new(out)?, &v)?;
        Ok(())
    }
    pub fn restore(&self, file: &Path) -> Result<i64> {
        ensure!(file.metadata()?.len() < 4096, "oversized bookmark");
        let v: serde_json::Value = serde_json::from_reader(std::fs::File::open(file)?)?;
        let us = v["us"].as_i64().context("missing timestamp")?;
        ensure!(
            v["version"] == 1
                && (0..=self.last_us).contains(&us)
                && v["tracks"]
                    == serde_json::json!(self.video.iter().map(|v| v.0).collect::<Vec<_>>())
                && v["source"] == media_id(&self.path)?,
            "bookmark source, track order or time mismatch"
        );
        Ok(us)
    }
}
#[test]
fn roundtrip_bookmark() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("book-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let path = dir.join("video");
    std::fs::write(&path, b"original")?;
    let mut m = Movie {
        path: path.clone(),
        video: vec![(0, "left".into()), (1, "right".into())],
        packets: vec![],
        pts_us: vec![],
        dimensions: vec![],
        duration: 1.,
        short_tail: false,
        last_us: 900000,
        keyframes: vec![],
        reordered: false,
    };
    let file = dir.join("mark.json");
    m.bookmark(&file, 400001)?;
    assert_eq!(m.restore(&file)?, 400001);
    m.video.reverse();
    assert!(m.restore(&file).is_err());
    m.video.reverse();
    std::fs::write(&path, b"modified")?;
    assert!(m.restore(&file).is_err());
    std::fs::remove_file(file)?;
    std::fs::remove_file(path)?;
    std::fs::remove_dir(dir)?;
    Ok(())
}
