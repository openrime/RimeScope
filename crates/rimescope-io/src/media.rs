//! Read packet ranges from ffprobe without loading the movie into memory.
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::Path,
    process::{Command, Stdio},
};

fn walk(bytes: &[u8], prefix: &str, depth: usize, keys: &mut BTreeMap<String, u64>) -> Result<()> {
    ensure!(depth < 16, "nesting limit");
    let mut rest = bytes;
    while !rest.is_empty() {
        ensure!(rest.len() >= 8, "truncated KLV header");
        let tag = std::str::from_utf8(&rest[..4])?;
        ensure!(
            tag.bytes().all(|b| b.is_ascii_graphic() || b == b' '),
            "invalid key"
        );
        let count = u16::from_be_bytes([rest[6], rest[7]]) as usize;
        let size = rest[5] as usize * count;
        let end = 8 + size.next_multiple_of(4);
        ensure!(end <= rest.len(), "truncated value");
        let key = format!("{prefix}/{tag}");
        if rest[4] == 0 {
            walk(&rest[8..8 + size], &key, depth + 1, keys)?;
        } else {
            *keys.entry(key).or_default() += count as u64;
        }
        rest = &rest[end..];
    }
    Ok(())
}

pub fn inspect(path: &Path) -> Result<()> {
    let path = path.canonicalize()?;
    let mut file = File::open(&path)?;
    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=index,id,codec_tag_string,codec_name,width,height,time_base,has_b_frames",
            "-of",
            "json",
        ])
        .arg(&path)
        .output()
        .context("ffprobe required on PATH")?;
    ensure!(
        probe.status.success(),
        "{}",
        String::from_utf8_lossy(&probe.stderr)
    );
    let data: serde_json::Value = serde_json::from_slice(&probe.stdout)?;
    let mut ids = Vec::new();
    for s in data["streams"].as_array().context("streams")? {
        println!("{s}");
        if s["codec_tag_string"] == "gpmd" {
            ids.push(s["index"].as_u64().context("stream index")?);
        }
    }
    if ids.is_empty() {
        return Ok(());
    }
    let mut child = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "packet=stream_index,size,pos",
            "-of",
            "compact=p=0:nk=0",
        ])
        .arg(path)
        .stdout(Stdio::piped())
        .spawn()?;
    let result = (|| -> Result<()> {
        let mut counts = BTreeMap::new();
        let mut packets = BTreeMap::new();
        let mut errors = 0;
        for line in BufReader::new(child.stdout.take().context("probe pipe")?).lines() {
            let line = line?;
            let number = |key: &str| {
                line.split('|')
                    .find_map(|p| p.strip_prefix(key))
                    .and_then(|s| s.parse::<u64>().ok())
            };
            let Some(i) = number("stream_index=") else {
                continue;
            };
            if !ids.contains(&i) {
                continue;
            }
            let pos = number("pos=").context("missing packet offset")?;
            let size = number("size=").context("missing packet size")?;
            ensure!(size <= 16 * 1024 * 1024, "metadata packet exceeds limit");
            file.seek(SeekFrom::Start(pos))?;
            let mut bytes = vec![0; size as usize];
            file.read_exact(&mut bytes)?;
            *packets.entry(i).or_insert(0u64) += 1;
            let mut fields = BTreeMap::new();
            if let Err(e) = walk(&bytes, &i.to_string(), 0, &mut fields) {
                eprintln!("stream {i} byte {pos}: {e}");
                errors += 1;
                continue;
            }
            for (key, samples) in fields {
                let row = counts.entry(key).or_insert((0u64, 0u64));
                row.0 += 1;
                row.1 += samples;
            }
        }
        println!("packets={packets:?} malformed={errors}");
        for (key, (pk, samples)) in counts {
            println!("{key} packets={pk} repeats={samples}");
        }
        ensure!(errors == 0, "malformed metadata");
        Ok(())
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    result?;
    ensure!(status.success(), "packet inspection failed");
    Ok(())
}
#[test]
fn nested_packet_and_short_data() {
    let b = b"DEVC\0\x01\0\x0cTESTB\x01\0\x02\x01\x02\0\0";
    let mut keys = BTreeMap::new();
    assert!(walk(b, "0", 0, &mut keys).is_ok());
    assert_eq!(keys["0/DEVC/TEST"], 2);
    assert!(walk(&b[..19], "0", 0, &mut keys).is_err());
}
/// Decode a bounded short clip in presentation order, including reordered frames.
/// The recording stores the preview only when explicitly requested.
pub fn preview(scene: &mut rimescope_core::Scene, path: &Path) -> Result<()> {
    let video_ns = crate::timing::audit(scene, path)?;
    let mut pictures = Vec::new();
    let count = scene.frames.len();
    ensure!(
        (1..=180).contains(&count),
        "preview limited to 1..180 frames"
    );
    let mut child=Command::new("ffmpeg").args(["-nostdin","-v","error","-xerror","-i"]).arg(path)
 .args(["-map","0:v:0","-an","-fps_mode","passthrough","-vf","scale=480:240:force_original_aspect_ratio=decrease,pad=480:240:(ow-iw)/2:(oh-ih)/2,setsar=1","-frames:v",&(count+1).to_string(),"-pix_fmt","rgb24","-f","rawvideo","pipe:1"])
 .stdout(Stdio::piped()).spawn().context("FFmpeg 5.1+ with the source decoder required")?;
    let read = (|| -> Result<()> {
        let mut pipe = child.stdout.take().context("ffmpeg stdout")?;
        for frame in &scene.frames {
            let mut rgb = vec![0; 480 * 240 * 3];
            pipe.read_exact(&mut rgb)
                .with_context(|| format!("missing picture at frame {}", frame.index))?;
            pictures.push(rgb);
        }
        ensure!(pipe.read(&mut [0])? == 0, "extra frames in video");
        Ok(())
    })();
    if read.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    read?;
    ensure!(status.success(), "ffmpeg decode failed");
    scene.video_ns = video_ns;
    scene.preview = pictures;
    Ok(())
}
