# Panoramic reconstruction

Open **Lab → Panorama · external**. Select a trusted local executable that implements the protocol below. Choose a recording, zero-based first frame, key count, step budget and a new folder. A successful job opens the model and its rendered video. Inspect saved run checks the manifest and media again. Choose **Use midpoint** or **Use final model**, select a different output folder and run prediction without training. Availability of snapshots depends on the provider.

The command-line interface uses the same runner.

```text
rimescope-cli panorama PROVIDER VIDEO RUN FIRST KEYS STEPS
rimescope-cli panorama PROVIDER MODEL_DIRECTORY PREDICTION
rimescope-cli panorama RUN
rimescope --media-root RUN RUN/bundle
rimescope compare --research ROOT RUN/bundle PREDICTION/bundle
```

ROOT must contain both runs. The compare command accepts optional even X Y coordinates for a 480 by 240 crop. Quantitative comparisons require matching source, timing and every camera sample. A declared model-free reference uses a null map digest, zero Gaussians and the reference mode `calibrated-pair-no-gaussians`. A different model requires research mode.

## External process contract

The UI never launches a path from a recording. Select a trusted executable separately. The runner creates a fresh working directory, streams stdout and stderr to run.log and passes separate arguments.

```text
PROVIDER reconstruct-v1 VIDEO RUN FIRST KEYS STEPS
PROVIDER predict-v1 MODEL_DIRECTORY RUN
```

Publish a standard bundle under bundle/ with a relative media path inside RUN. Include complete camera centers and the preview PLY. In manifest.result set uses_source_rgb to false and include source, capture_sha256, map_sha256 and preview_sha256. The frame records must have no exposure pairs or source candidates. Write run.json last. Required fields include protocol (panorama-run-v1), stage (reconstruct or predict), first, keys, steps, frames, gaussians, clock, uses_source_rgb (false for the final render), source, capture_sha256, model_sha256, preview_sha256 and manifest_sha256. Identities are 64 hex characters. Model and preview identities refer to separate artifacts. The provider validates private model bytes. The viewer verifies the preview, manifest, camera table and media. Store optional inference snapshots under training/midpoint and the final model in training.

The optional sensor-audit-v1 output uses eye-packet and eye-held directories. Open these folders directly or use **Training views** and **Held-out views** after loading a run. Each scores.json lists paired frame and eye IDs, a panel named FRAME-EYE.png, aggregate and per-view metrics, and the model and camera hashes. Each PNG has four equal square panels in order: reference, prediction, absolute RGB difference multiplied by four, and a diagnostic RGB encoding (red = 1/(1+range), green = opacity, blue = missing median). Median range uses the first splat crossing 50% opacity and can include background. It is not an independent depth measurement.

Independent replay does not establish held-out accuracy. Training can consume the source images. Report prediction quality only when evaluation data was excluded from fitting and initialization. Choose the trusted media root explicitly when reopening a bundle from another source.