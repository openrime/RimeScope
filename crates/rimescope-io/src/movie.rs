use anyhow::{Context, Result, ensure};
use std::{
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
};

#[derive(Debug)]
pub struct Movie {
    pub path: PathBuf,
    pub video: Vec<(usize, String)>,
    pub packets: Vec<Packet>,
    pub pts_us: Vec<i64>,
    pub dimensions: Vec<[usize; 2]>,
    pub duration: f64,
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
pub fn open(path: &Path) -> Result<Movie> {
    open_indexed(path, false)
}
pub fn open_indexed(path: &Path, index: bool) -> Result<Movie> {
    let mut pts_us = vec![];
    let path = path.canonicalize()?;
    let probe=Command::new("ffprobe").args(["-v","error","-show_entries","stream=index,id,codec_type,codec_tag_string,codec_name,width,height:format=start_time,duration","-of","json"]).arg(&path).output().context("Install FFmpeg and ffprobe on PATH")?;
    ensure!(
        probe.status.success(),
        "{}",
        String::from_utf8_lossy(&probe.stderr)
    );
    let data: serde_json::Value = serde_json::from_slice(&probe.stdout)?;
    let mut video = vec![];
    let mut dimensions = vec![];
    let mut meta = vec![];
    for s in data["streams"].as_array().context("no streams")? {
        let i = s["index"].as_u64().context("stream index")? as usize;
        if s["codec_type"] == "video" && video.len() < 2 {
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
    let sec = |key: &str| {
        data["format"][key]
            .as_str()
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(0.)
    };
    let start = sec("start_time");
    let mut duration = sec("duration");
    let mut packets = vec![];
    if index || !meta.is_empty() || duration <= 0. {
        let mut child = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-show_entries",
                "packet=stream_index,pts_time,size,pos",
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
                if i == video[0].0 {
                    if index {
                        ensure!(pts_us.len() < 2_000_000, "PTS limit");
                        pts_us.push(((t - start) * 1e6).round() as i64);
                    }
                    duration = duration.max(t - start)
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
        if read.is_err() {
            let _ = child.kill();
        }
        let status = child.wait()?;
        read?;
        ensure!(status.success(), "packet index failed");
    }
    packets.sort_by_key(|p| p.us);
    ensure!(duration.is_finite() && duration > 0., "missing duration");
    pts_us.sort_unstable();
    pts_us.dedup();
    Ok(Movie {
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
}
impl Pair {
    pub fn start(m: &Movie, start: f64) -> Result<Self> {
        Ok(Self {
            decoders: m
                .video
                .iter()
                .map(|v| Decoder::start(&m.path, v.0, start, 512, 512, None))
                .collect::<Result<_>>()?,
        })
    }
    pub fn read(&mut self) -> Result<Option<Vec<Picture>>> {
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
        Ok(Some(out))
    }
}
