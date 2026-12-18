# RimeScope

Rust tools for inspecting local research recordings. This first slice uses the native Rerun viewer. Rustup selects the repository toolchain.

```sh
cargo build --locked
cargo run --locked --bin rimescope-cli -- inspect movie.mp4
cargo run --locked --bin rimescope-cli -- bundle/ /trusted/media
cargo run --locked --bin rimescope -- path.tum
cargo run --locked --bin rimescope -- model.ply
cargo run --locked --bin rimescope -- --media-root /trusted/media bundle/
cargo run --locked --bin rimescope -- bundle/ new.rrd
```

Use trusted local input. The CLI streams packet ranges from ffprobe and counts GPMF fields, including repeated keys. It reports structural errors without interpreting vendor units or clocks. Build it separately with `cargo build --locked -p rimescope-app --bin rimescope-cli --no-default-features`.

The desktop accepts a TUM trajectory (seconds, xyz, quaternion xyzw), a Gaussian PLY, or a v1 short capture directory. A new output path saves an RRD instead of opening a window. Set the viewer timeline to frame for recorded frame IDs or source_ns for timestamped trajectories. Separate clocks must be aligned before comparing runs.

The initial directory reader expects manifest.json, diagnostics/{quality,exposure,seam}.csv and, for captures with a model, timestamps.csv, trajectories/optimized.tum, geometry/landmarks.ply and gaussian/scene.ply. Each candidate is associated with a source frame, camera index, and weight. Missing measurements stay absent.

Video access is opt-in. A supplied media root authorizes relative references resolved beneath that directory after length and SHA-256 checks. FFmpeg 5.1+ decodes the first video track in display order. The preview requires exactly one picture per diagnostics row, up to 180 frames, resized to fit 480 by 240. It is a short-clip preview, with no timestamp-based long-file seeking yet. Only the explicit media option adds preview frames to saved recordings.

Run `cargo test --locked --workspace` to check the readers and data model.

## Short-clip clock audit

Run `rimescope-cli BUNDLE MEDIA_ROOT` before playback. This verifies the media digest and uses ffprobe to inspect decoded presentation timestamps, including B frames. With a source clock the audit matches each TUM pose to an exact eye-0 timestamp. It subtracts each clock's first timestamp and rejects relative drift over 1 ms, duplicate or decreasing timestamps, and picture-count discrepancies. This is a short ERP export consistency check. A constant shift or the wrong image at an otherwise valid timestamp requires separate content checks. No IMU or camera offsets are reapplied.

Select the **video** timeline for elapsed-time playback. The **timing** plots show eye-1, IMU center, CurQ center and TarQ key relative to eye-0 in microseconds, plus relative video drift. Legacy recordings use display order only and omit source-clock plots. The CLI probes video only with a media root. Desktop preview currently incurs a second decode for RGB generation.
