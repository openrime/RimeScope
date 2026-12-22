# Research bundle v1

Open [the synthetic example](samples/slam/manifest.json) with `rimescope-cli docs/samples/slam`. It contains one 5 px residual and no media.

- UTF-8 manifest.json selects version 1. Preserve source identity, frame numbers and clock. Use absent optional files or null for unknown measurements. Zero is a value.
- timestamps.csv uses integer microseconds. Each eye has its own PTS. IMU center, current orientation center and target key are separate events. Never apply an extra offset on import.
- trajectories/optimized.tum is seconds, XYZ and xyzw camera-to-world. geometry/landmarks.ply is in the same world and scale. Do not assume metric accuracy.
- In kind slam, join measurements and predictions by frame, eye, zero-based landmark ID and observation index. Use original sensor pixels and signed row_delta_us from exposure center.
- Reconstruction captures include gaussian/scene.ply and diagnostics/{quality,exposure,seam}.csv. Preserve source eye, frame, weights and model digest. Compare identical sources, frames and clocks. Label different maps explicitly.
- External video requires a trusted media root, relative path, length and SHA-256. Never bundle original footage in CI.

## Paired scalar experiments

Run `rimescope-cli paired-runs BASE.json CANDIDATE.json` for JSON on stdout. Each file contains version 1, nonempty model, revision and backend strings, a protocol object and a trials array. Optional resource telemetry does not affect scores. The output includes both record digests for traceability.

Protocol fields are dataset_sha256, calibration_sha256, clock_sha256, split_sha256 and mask_sha256 (64 hex characters each), projection, sampling, metric, unit, mode (geometry, replay or held_prediction) and a nonempty budget object. Record sampling rules and the effective per-trial budget. A change to any protocol field requires its own baseline. Producers must calculate these fingerprints from the actual artifacts and guarantee holdout isolation. This command compares declarations and cannot establish the provenance of an input.

Each trial specifies an unsigned integer seed and either a nonempty failure message or an array of observations. Example trial:

```json
{"seed":42,"samples":[{"id":"frame7/eye0/ray23","value":0.15},{"id":"frame7/eye1/ray29","value":null}]}
```

Use stable IDs including the evaluated physical view. Include every eligible sample, using null when the fit failed. Provide a per-observation scalar in the declared unit. Both sides are reduced in sorted ID order over their common valid samples. A mean of per-image metrics is not a pooled pixel metric. Deltas are candidate minus baseline. Incomplete, unpaired or fewer than five jointly valid seeds keep the result exploratory. Five seeds alone do not establish significance.
