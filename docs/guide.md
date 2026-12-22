# RimeScope reference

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

Select the **video** timeline for elapsed-time playback. The **timing** plots show eye-1, IMU center, CurQ center and TarQ key relative to eye-0 in microseconds, plus relative video drift. Legacy recordings use display order only and omit source-clock plots. The CLI probes video only with a media root. Desktop preview takes microsecond display timestamps and RGB from one FFmpeg decode per stream. The standalone CLI probes the original rational time base, so their rounding can differ by one microsecond.

## Video and telemetry

Use FFmpeg and ffprobe 5.1+ on PATH. Open a trusted local file with `rimescope video FILE` for indexed playback of the first one or two video streams. Each stream has a persistent decoder and a bounded preview queue. Seeking restarts decoding at the requested time. Two streams are expected to be synchronized to within 5 ms. A preview is 512 square with aspect-preserving padding. No audio is played. Opening large files may take time to index metadata.

Use Play, Pause, Next frame or Seek. Select a gpmd stream and click a field to see its raw samples. The inspector accepts four case-sensitive field names, also available as `rimescope video FILE DATA LINK BASE OFFSETS`. For a clock in the data group leave Link blank (CLI dash). Otherwise Link names a sibling field whose text matches Data within the same device and packet. Leave Base blank for absolute timestamps. The scalar time columns must be integers in the same units. Analyze track reports the raw tick distribution. Missing and ambiguous fields are reported separately from decoded samples. Sensor plots load in a background worker. Select Raw metadata for per-packet inspection.

CLI checks:

- `rimescope-cli probe FILE 0 4 1` checks three frames at each seek.
- `rimescope-cli map FILE STREAM DATA LINK BASE OFFSETS` analyzes a numeric stream index.
- `rimescope-cli brand FILE` reports per-channel sample counts.

## Panoramic predictions

Use `rimescope --keys --media-root ROOT BUNDLE` with an optional geometry/erp.json sidecar in the bundle. Version 1 uses model Equirectangular, readout_us zero, world_axes_right_down_forward (three orthonormal world vectors) and keys (absolute frame and world center). Keyframes must correspond to exact trajectory timestamps. Omit --keys for full playback. The preview/predicted points are unfiltered landmark projections with no occlusion test. Frames without an explicit camera have no predictions. The core also provides pinhole, unified Mei and Kannala-Brandt projections for calibrated rays. These models are not automatically assigned to raw video tracks.

## Geometry workspace

Open a trusted local bundle with `rimescope geometry --keys BUNDLE` for camera keyframes or `rimescope geometry BUNDLE` for all pictures. Append a new RRD path to save the recording. The original bundle command still exposes detailed diagnostics. Use the video timeline for sensor plots. Geometry replay loops on the video timeline.

A version 1 replay extension has JPEG sequences replay/front, replay/rear (640 square) and replay/erp (1280 by 640) numbered 0000.jpg onwards in diagnostic order. The replay/sensors.json object carries source identity, version, gyro_dps_accel_mps2 rows [microseconds, angular velocity xyz, acceleration xyz], current_wxyz rows [microseconds, quaternion] and frames with frame, target_wxyz and exposure_ms. The first query timestamp in each channel defines video zero. Correction is the shortest angular distance between the normalized target and current pose interpolated at the frame query. Each of CurQ and TarQ has independent deg (ZYX roll, pitch, yaw) and Quaternion (normalized W, X, Y, Z) tabs. Switching preserves time and sample cadence. Euler roll and yaw unwrap across 180 degrees. Quaternion signs are retained.

SLAM offers Top, Oblique and Follow. The blue route runs from Start to End. Teal marks progress and the orange arrow follows the direction from the rig midpoint to the front lens. The 3DGS view tracks the midpoint with fixed ERP orientation through a static model. Only display positions interpolate between keys at most 500 ms apart, even when --keys limits images. Landmark predictions require exact camera keys. The displayed pinholes control virtual viewpoints only.

For video files without a custom profile, the video command automatically requests normalized gyro and acceleration from telemetry-parser. Insta360 shutter samples use milliseconds on both graph axes. Negative timestamps are preserved. The UI displays a four-second window around the current display time.

## GPS overlay

Optional replay/sensors.json gps_arrivals rows contain source frame, latitude and longitude in degrees, fix (2 or 3), receiver day and milliseconds of day. Use changes only. These are sensitive locations. The purple markers are discrete fixes at estimated arrival times. The larger marker holds the last arrival for at most 1.5 s. Elevation is omitted. The horizontal WGS84 tangent-plane approximation is for short distances. At least three brackets and two metres of net travel are required. Registration fits yaw and translation to the rig midpoint, without scaling. Printed distances use matched times only. Residuals include clock uncertainty, receiver noise and any map scale mismatch.

## Comparing short ERP recordings

Run `rimescope compare MEDIA_ROOT PACKAGE_A PACKAGE_B [X Y]`. Both packages must use the same source, map, camera poses, source frames, clocks and relative presentation times. Media references are checked against the trusted root and digest. The default is a 480 by 240 preview. Specify even source pixel coordinates for a native 480 by 240 crop. The second tab stacks A above B in one image so zoom and pan stay locked. The difference view amplifies absolute RGB differences eightfold. The graph reports the unamplified mean. Compression can contribute to either metric.

## Dual video seek audit

Run `rimescope video FILE --audit-seeks` on a dual-track recording with at least 23 unique first-track PTS values. The desktop player seeks to the first, middle and last frames and 20 seeded targets. Each request starts 10 microseconds early to tolerate rounding. CSV reports the target, displayed texture timestamps, local interval and elapsed time through viewport readback. No screenshot is saved. This checks timestamps and rendering completion, without image identification or a pose query.

## Ground reference and pose audit

The geometry workspace uses the negative ERP down axis as world up. Grid spacing is one map unit. The horizontal grid sits one unit below the lowest rig midpoint. This is a display reference only. Older RRD files retain their old blueprint.

Run `rimescope video FILE --audit-seeks BUNDLE` for 23 seeks within a synchronized window. The player compares both decoded RGB buffers with the paired JPEG previews at 512 square, permits 2 microseconds of PTS rounding and rejects mean absolute RGB error above 12 per eye. These thresholds are for regression triage. The CSV includes the recorded query times, IMU coverage check through successful completion and the angular difference between sampled CurQ and per-frame TarQ. The screenshot callback verifies rendering completion only. This test does not independently measure sensor latency.

## Sparse model inputs

Open a sparse COLMAP directory containing cameras, images and points3D in matching text or binary format. The viewer uses the original image IDs, inverse camera poses, RGB landmarks and camera model names. It does not infer elapsed time, or project through distortion models. Try `rimescope crates/rimescope-io/tests/colmap`.

Standalone vertex-only PLY inputs support ASCII and both binary byte orders, floating-point XYZ and optional unsigned byte red, green and blue. The viewer renders Gaussian PLY compatibility columns. Extra source columns preserve research values for inspection. Use the reference video for renderer-specific appearance. Partial Gaussian properties are rejected.

## Open a camera recording

Launch `rimescope` and choose Open video or pass a local RIMV, LRP, INSV, OSV, MOV, MP4 or RRD path. The desktop needs FFmpeg and ffprobe for camera media. Indexing checks packet extents and the common duration of up to two video streams. A shortened range warns about suspect tails. Corrupt compressed pictures can still fail to decode. Use `rimescope-cli decode FILE` to check every displayed pair through the last indexed frame.

The sensor view follows the displayed picture. It reports missing channels, the nearest sample time difference and the GPS track. A timestamp estimated from the first acquired external GPS fix is labeled estimated. DJI attitude is the camera quaternion. Shutter fractions are converted to milliseconds. No synthetic accelerometer or gyroscope is generated. Raw data uses source clocks and is independent of research-bundle timing.

For custom gpmd streams import a trusted JSON profile or place it at `profiles/<lowercase extension>.json` beside each executable. The profile selects tag names for `gyro` (rad/s), `accel` (m/s²), `current` and `target` (WXYZ), `gps9` (signed GPS9 with 1e7 coordinate scale), and `exposure_seconds` (float at byte offset `exposure_byte`). Vector fields use big-endian floats. The `bases_us` list, `offsets_us` and optional `link` select integer sample clocks in the same or associated stream. Unresolved multi-sample clocks are skipped. Frame-level fields use packet PTS. Profile selection is local and does not load executable plugins.

In geometry replay, the bottom panels compare current (blue) and target (orange) on the same axis for each angle. Select the other tabs for the original Euler, quaternion and shortest-angle plots. Only pose keys limit the image set with `--keys`. Sensor samples retain their own cadence. Open a saved RRD directly to view its stored layout. Regenerate old recordings from their bundles to get the new tabs.

## Windows acceptance

Build with `cargo build --locked` and run `./smoke-windows.ps1` in an interactive Windows session with a shared-nothing FFmpeg build on PATH (ffmpeg, ffprobe and the libx264 encoder). It creates a fresh directory under TEMP, isolates application settings and PATH, checks missing dependencies, generates a two-track B-frame fixture, round-trips an RRD and drives the real desktop playback loop. Retain the printed path for diagnostic logs.

- `rimescope video FILE --audit-playback` needs at least 91 frames, at least 512 pixels on each axis and a recording starting near zero. It measures 90 texture updates, reopens the same picture as a native crop and checks the following PTS through viewport readback. The rate excludes the first upload and does not measure monitor refresh.
- While paused, enable Source crop and adjust X/Y to inspect native samples. Seek requests retire the previous queue before starting another pair. Up to three pairs are queued, plus a pending pair and a pair in the producer. Each 512-square RGB pair uses 1.5 MiB. The decoder processes, metadata, viewer and GPU have additional allocations.
- `rimescope-cli decode FILE` flags near-white runs using a sparse RGB sample over both decoded previews. This is a warning, never a reason to discard video. Decode errors stop playback. Choose Find valid pair to probe up to four subsequent keyframes, or run `rimescope-cli recover FILE AFTER_US`. The recovered pair's PTS is reported without filling the gap.
- Open a sparse COLMAP directory containing cameras, images and points3D in text or binary form. The binary reader takes precedence and rejects unsupported models and truncated arrays. It displays extrinsics and colored points in reconstruction units. Observations, per-frame rig constraints and intrinsics are not used to infer metric scale or timestamps.
- Generate the local runtime crate license inventory with `cargo tree --locked --prefix none -e normal --format "{p}|{l}"`. Check the separate FFmpeg build and distribution notices before redistribution.

## Local research lab

Run `rimescope lab` or prefill the form with `rimescope lab IMAGES NEW_RUN COLMAP_EXE [BRUSH_EXE]`. Choose trusted executable files yourself. A recording or run file cannot supply a command. Choose sparse COLMAP, COLMAP with Brush, or an external monocular SLAM runner. The GUI opens the validated result in a separate viewer and keeps the run log available. Cancel terminates an active job. Use a fresh output directory for each attempt.

Use a flat folder of ordered JPEG or PNG perspective images with common intrinsics. The default uses video matching, one PINHOLE camera and CPU SfM. Lab also accepts SIMPLE_RADIAL and OPENCV_FISHEYE with optional intrinsics. This baseline does not solve a calibrated dual-camera rig. The runner copies images locally so the training dataset remains replayable. Budget disk space for one copy per run. No remote execution, installation or model download is performed by the runner.

Tested locally with COLMAP 4.2.1 and Brush v0.3.0. These separate executables are user-supplied. Example commands in PowerShell:

```powershell
rimescope-cli run $images $newSfm $colmap
rimescope-cli run $images $runA $colmap $brush 60 512
rimescope-cli run $images $runB $colmap $brush 240 768
rimescope models $runA $runB
rimescope-cli evaluate $referenceTum $candidateTum $newReport
```

Each run stores input hashes and settings in inputs.json and process output in run.log. A successful run writes run.json with registered counts, timings and result path. The two-model viewer validates input and PLY digests. Independent SfM reconstructions can differ in scale and orientation. Camera controls are independent. Use matched renders for pixel comparisons. The default trajectory report includes first-pose rigid errors and additional fits when the geometry permits. Translation errors use input units. An arbitrary reference trajectory provides no absolute ground truth.

### Captures and comparisons

A version 1 SLAM capture uses kind `slam`, timestamps.csv, trajectories/optimized.tum and geometry/landmarks.ply. It can omit Gaussian data and video. Optional geometry/observations.csv and geometry/predictions.csv share the key frame, eye, landmark_id and observation_index in identical order. Landmark IDs index PLY rows from zero. The last three columns are measured u_px, v_px, source_pts_us and predicted u_px, v_px, row_delta_us respectively. The producer evaluates predictions at measured sensor row times. The viewer reports in-sample pixel residuals and overlays green measurements, blue predictions and red segments. Stereo JPEGs use eye0 and eye1 subfolders, numbered from 0000 in frame order. Sensor and preview sizes define the pixel-center mapping.

```powershell
rimescope $capture
rimescope-cli $capture
rimescope compare --research --wipe $root $bundleA $bundleB 3480 1640
rimescope-cli score $root $bundleA $bundleB 3480 1640 7235 7405 $newJson
```

Strict comparison requires the same model. Explicit research mode and score allow different model digests but still require matching sources, clocks, frames, output camera keys, ERP dimensions and display times. Both modes verify referenced videos. Omit --wipe for linked panels and amplified RGB differences. In the wipe view use A, B, Split, or drag the boundary. At native crop resolution right-click the visible static edge to record a source pixel and export a new local CSV.

Score uses a 480 × 240 crop centered on a proposed seam. A signed vertical discontinuity is estimated by extrapolating dominant near-horizontal edges on both sides. Flat or inconsistent strips produce missing values. Luminance, horizontal detail, secondary edge response, brightness change and edge-step change are diagnostics. Other scene edges, camera motion and ambiguous textures can confound them. Inspect the paired coverage and annotations before interpreting a score. No automatic quality ranking is implied.

### Source-only CI

Run `./check-public.ps1` before publishing. New experiments belong outside the checkout. The workflow runs small source fixtures, headless tests and an independent Windows build. It has no artifact upload, dataset checkout or cache publish step. Hosted builds still download normal Rust dependencies. The file budget is 512 KiB per file and 8 MiB total. CI runs after a push and cannot remove already-pushed objects. Review the outgoing history locally too.

## Desktop and reproducible experiments

Start without arguments to open Lab. For video use the zero-based FFmpeg stream indices in display order, for example `rimescope video sample.mp4 --tracks 1,0`. A bookmark stores source SHA-256, stream order and microseconds. Computing the digest reads the full file. Open the same stream order before restoring it. Save to a new filename. New sensor profiles use integer version 1. Unversioned profiles are marked legacy. The UI flags motion channels using packet time and skips unresolved multi-sample timestamps.

### Compare and annotate

Use `rimescope compare --research --wipe ROOT A B X Y` with an even crop origin. Pause, select A and right-click two endpoints on the same static edge on either side of the seam. Save reference lines to a new JSON. Keep the midpoint 32 pixels from horizontal borders and 45 from vertical borders. The endpoints need at least 12 px horizontal separation and a slope of at most one in magnitude.

Run `rimescope-cli edges ROOT A B LINES.json REPORT.json`. Each frame entry stores a local midpoint, slope, visibility, label and pitch group. Missing and occluded frames do not count as perfect matches. Scores are paired, in crop pixels. Brightness is sampled relative to each detected edge. Review identity across frames before interpreting temporal changes. Automatic proposals are only proxies.

### Research commands

- `rimescope-cli ledger ROOT` indexes one level of local results. In Lab, filter and select A/B within a common trusted root. Source digests must match. Geometry captures require an ERP video for wipe comparison. Choose two Brush models for independent 3D inspection. Capture-only, failed and metadata-only rows remain available for inspection. They cannot start an ERP comparison.

### What a Brush result shows

Open the same run's `sparse/0` directory first to inspect registered cameras and sparse landmarks. Then open `model.ply` to orbit the trained Gaussian scene. Inspect the outlines and fine structures from viewpoints close to the input cameras. Both files describe a static scene. There is no playback timeline or training step when opening the PLY. A short training run checks interoperability and may still look sparse.
- `rimescope-cli evaluate-timed REFERENCE CANDIDATE TOLERANCE_NS [--gap-ns LIMIT] [REPORT]` pairs mutual nearest timestamps once each, preferring the earlier sample on ties. The default continuity limit is 500 ms on both clocks. Time coverage counts continuous matched intervals over the reference span. Gaps indicate missing support, with no implied tracking state. RPE at fixed seconds and reference arc lengths uses linear position interpolation and quaternion SLERP within continuous runs. Distances use model units. Segment scale drift is the candidate/reference path length ratio minus one. Endpoint drift uses the segment start pose. Clock epochs must already agree. The default `evaluate` uses zero tolerance. Compare first-pose ATE, best rigid alignment, similarity fit, segment displacement drift and relative errors at 1, 5, 10 and 30 matched samples where possible. Scale maps candidate to reference. Collinear points cannot constrain a full fit.
- `rimescope-cli batch JOBS.json` runs up to 64 local jobs sequentially. Use a trusted local configuration. Each array entry needs images, output and colmap paths. Optional keys include camera, params (CSV intrinsics), gpu (boolean), timeout_s per stage, quality, brush, steps and resolution. GPU support depends on the installed COLMAP build. Reprojection quality depends on the camera model. Use rectified pinhole data for Brush.
- `rimescope-cli stella EXE VIDEO CONFIG_YAML NEW_DIR` targets [run_video_slam](https://github.com/stella-cv/stella_vslam_examples/blob/main/src/run_video_slam.cc) with one calibrated optical center, no vocabulary, no viewer and evaluation logs. Use a MessagePack map configured for landmark positions. The adapter expects frame_trajectory.txt in TUM format and map.msg with landmarks keyed by ID and pos_w arrays. It writes trajectory.tum and points.ply. A single ERP is an approximation for a separated dual rig. The runner sets the time origin to zero and rounds decimal timestamps to nanoseconds. A partial map can still open after tracking loss. Check poses, first_pose_ns, last_pose_ns and pose_fraction in run.json. The fraction is unavailable when the container omits its frame count. The external CLI has been tested on Linux through a local Windows bridge. Native Windows builds need separate verification. External software is installed separately.

Example batch file

```json
[{"images":"photos","output":"run-a","colmap":"bin/colmap.exe","camera":"SIMPLE_RADIAL","gpu":false,"timeout_s":600}]
```

### Reviewing changed camera poses

For synchronized inspection run `rimescope compare --research --visual-only --wipe ROOT A B X Y` or use the ERP visual-only checkbox in Lab. The recordings still need matching source identity, source frames, clocks, camera keys, resolution and display timestamps. Pose changes disable measurements. Quantitative comparison requires both experiments to render the same output camera.

In strict Wipe mode, pause and select A. Use Prev and Next to select a frame. Enter an entity name and pitch group, right-click two endpoints and choose Apply. Use one entity per frame in a file and separate files for simultaneous edges. Occluded explicitly excludes that frame. Clear frame removes the record. Save reference lines writes a new JSON file. Load lines in an empty review restores classifications and line geometry. Apply after editing. CSV only exports pending clicks.

Scores distinguish unmarked frames, explicit occlusion, other exclusions, visible lines and paired detections. Avoid interpreting a low error as improvement when the paired population shrinks.

### Sensor clock diagnostics

Use `rimescope-cli sensor-quality FILE [--profile JSON]` to inspect timestamps before display sorting. The player can import a JSON profile for the current extension. Explicit choices take precedence over `RIMESCOPE_PROFILE`, the user profile directory (Windows `%APPDATA%/RimeScope/profiles`, otherwise `$XDG_CONFIG_HOME/RimeScope/profiles` or `~/.config/RimeScope/profiles`), adjacent profiles and generic parsing. A different file is never overwritten on import.

Gaps exceed three times the median positive interval. Null means no measurable cadence. Packet times and relative GPS times are distinct from mapped sensor times. Counts apply to decoded samples, so a parser that reorders or rejects records can hide acquisition errors. These diagnostics do not establish tracking loss.

### Held endpoint review

Run `rimescope held BUNDLE [--bottom] [--track ID] [--pixel FRAME EYE X Y] [OUTPUT.rrd]`. Scrub the **rank** timeline to step through up to 100 endpoints sorted by descending angular error, then up to 100 untriangulated endpoints ordered by frame, eye and track. The bottom filter uses the first sample's normalized sensor row (at least 0.75). Pixel queries use zero-based original sensor coordinates in a single frame and eye. Green is measured, orange points to the prediction. The map highlights the corresponding triangulation and front camera position. Missing predictions remain absent. A track is independent of a training landmark index.

An optional SLAM manifest field `held_endpoints` counts records in `geometry/heldout.csv`. The header is `frame,eye,track,u_px,v_px,pred_u_px,pred_v_px,row_delta_us,x,y,z,parallax_deg,error_deg,first_row,support,source_pts_us`. Positions use model coordinates. Each eye/track pair occurs once. Triangulation excludes the endpoint. Empty geometry means no fit, not a zero error. The standard training residual plot excludes these rows.

Use `rimescope-cli held-report BUNDLE NEW_DIRECTORY` for grouped angular and pixel error reports. Compare like-for-like endpoint sets before drawing conclusions about a change in accuracy.

### Spherical image comparison

Run `rimescope-cli erp-quality WIDTH REFERENCE.gray CANDIDATE.gray [MASK.gray]` on two synchronized, aligned 2:1 ERP frames with the same camera, transfer function, and full-range gray8 encoding. Each input contains one row-major byte per pixel, no header. Use a nonzero mask byte for common valid support. Never pass equal-area previews or fisheye frames. The report weights pixel centers by cosine of latitude and reports absolute latitude bands, coverage, luma WS-PSNR, box SSIM with 11×11 complete supported neighborhoods (longitude wraps), MAE and fractions strictly above 10 and 20. Identical images report null PSNR with identical=true. Empty support has no score. Only interpret threshold shares as temporal jumps on already motion-compensated, visibility-masked pairs. The command does not estimate motion or establish camera identity.

### Rotation consistency

Run `rimescope-cli erp-rotation WIDTH INPUT.gray AXIS DEGREES [PREDICTED.gray]` on a 2:1 gray8 ERP pair. Use yaw, pitch or roll (right-handed rotations about down, right or forward respectively). Output rays sample the original image after rotation. The optional prediction must share the same center, units and rotated rays. The report separates bilinear round-trip resampling from forward and back-rotated prediction errors. A full turn and identity should be lossless. This measures consistency. It cannot certify depth accuracy, handle translation, or compensate for rolling shutter.

## Reconstruction experiments

[Run a provider and reopen its results](panorama-run.md), [generate the public reference scene](panorama-reference.md), or [trace observations and temporal support](sensor-links.md). Use local recordings only on the test machine. CI uses generated inputs.
