# Research bundle v1

Open [the synthetic example](samples/slam/manifest.json) with `rimescope-cli docs/samples/slam`. It contains one 5 px residual and no media.

- UTF-8 manifest.json selects version 1. Preserve source identity, frame numbers and clock. Use absent optional files or null for unknown measurements. Zero is a value.
- timestamps.csv uses integer microseconds. Each eye has its own PTS. IMU center, current orientation center and target key are separate events. Never apply an extra offset on import.
- trajectories/optimized.tum is seconds, XYZ and xyzw camera-to-world. geometry/landmarks.ply is in the same world and scale. Do not assume metric accuracy.
- In kind slam, join measurements and predictions by frame, eye, zero-based landmark ID and observation index. Use original sensor pixels and signed row_delta_us from exposure center.
- Reconstruction captures include gaussian/scene.ply and diagnostics/{quality,exposure,seam}.csv. Preserve source eye, frame, weights and model digest. Compare identical sources, frames and clocks. Label different maps explicitly.
- External video requires a trusted media root, relative path, length and SHA-256. Never bundle original footage in CI.
