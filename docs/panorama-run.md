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
## Independent stages

Use the same trusted executable and a **new directory per attempt**. A completed capture can feed multiple training jobs. Only audit takes a separate label source. The runner never reads an executable path from an imported artifact.

```text
rimescope-cli stage capture PROVIDER VIDEO FROZEN FIRST KEYS STEPS
rimescope-cli stage train PROVIDER FROZEN RUN_A fixed
rimescope-cli stage train PROVIDER FROZEN RUN_B gradient
rimescope-cli panorama PROVIDER RUN_A/training PREDICTION_A
rimescope-cli panorama PROVIDER RUN_B/training PREDICTION_B
rimescope-cli stage audit PROVIDER FROZEN AUDIT_A RUN_A LABELS
rimescope-cli stage audit PROVIDER FROZEN AUDIT_B RUN_B LABELS
rimescope-cli stage-compare AUDIT_A AUDIT_B
```

Preset names are provider-defined. The provider must expose the requested v1 command. Unknown versions and missing completion records fail the job. There is no automatic retry via full reconstruction.

| Operation | Completion record | Identity checks |
|---|---|---|
| capture-v1 | stage.json | Capture, ordered training views, intrinsics, schedule, physical domain and initialization via file digests |
| train-v1 | stage.json | Frozen manifest SHA-256, camera record, preset, step budget, model and training report |
| predict-v1 | run.json | Existing panorama-run-v1 model-only prediction and bundle |
| audit-v1 | stage.json | Training/capture identities and eye-held/scores.json on paired observations |

For example, a capture completion record has this shape. Replace placeholders with hexadecimal SHA-256 values. Camera, clock, bias, split and position policies must stay fixed when training a second configuration. The frozen manifest hash identifies one specific capture instance, including any provider metadata.

```json
{
  "protocol":"capture-v1", "split":"paired-odd-v1",
  "first":0, "keys":16, "steps":512, "capture_sha256":"<camera>",
  "files":{"capture.json":"<camera>", "packet/train.json":"<schedule>",
    "packet/initial.bin":"<initial>", "packet/views.bin":"<poses>",
    "packet/pixels.bin":"<images>"}
}
```

Legacy one-shot runs and standalone predictions keep the original interface. A preview or a final trained model is not a resumable optimizer checkpoint. The runner checks recorded identities. Independent execution alone cannot sandbox a provider or prove it never accessed other files.

### Review checklist

1. In **Lab → Panorama** select Capture. Train a preset, choose a fresh output and cancel a second training attempt. Check that its log stops and the first run still opens. Retry into a new directory.
2. Select Predict with only the model directory available. Inspect its saved run after restarting the app. Check the video and camera path.
3. Select Audit separately for both training runs. Open **Audit folders**, choose both completed audit roots and compare. Swapping the frozen capture must reject the model. An absent metric should read unavailable.
4. Optional projected footprints use a sensor audit with a footprint-v1 entry. Jump to its frame, click either side of a thin edge and switch eyes. The previous selection must clear. Old audits report no attached layer. Use `rimescope-cli footprint PANEL_DIR FRAME EYE X Y` for the same query.

The optional layer binds capture, model, pose policy, reference, square width and frame to two SHA-256 checked files named FRAME-EYE.splat. Each little-endian record stores an increasing u32 primitive index and seven f32 values for sensor center u/v, range, inverse covariance xx/xy/yy and opacity. Pixel centers are at half-integer positions. Each eye is limited to 500,000 records. Displayed weights approximate front-to-back transmittance using projected ellipses. They are diagnostic estimates. Indices are local to a checkpoint. The viewer does not infer persistent IDs across training runs.

## Archive an audit comparison

Run `rimescope-cli stage-compare AUDIT_A AUDIT_B NEW_FOLDER` or select **Export comparison…** in Lab. Lab creates a new comparison directory under the selected folder. An existing directory is never overwritten. The same comparison supplies index.html, comparison.md and comparison.json. Keep the JSON with its original stage records to reproduce the model IDs, reference, allocation and timings. Allocated bytes do not measure peak GPU use.

Positive B minus A means better PSNR and SSIM, worse L1. L1 uses the 0–255 scale. The provider declares its SSIM convention and window count. Missing scores stay unavailable. A mismatch in references, stratum identity, view ordering, pixel counts or SSIM support invalidates the comparison. These are paired observations, not independent trials.

## Run a paired experiment

In Lab select **Panorama · external → Paired A/B**. Choose a recording, trusted executable, first frame, key count and step budget. Enter two different presets supported by the provider. Use **Choose parent** to reserve a new experiment path and click **Run and save A/B**. Both variants share one frozen capture. Each gets its own training and prediction. Both predictions finish before either held-out audit starts.

After completion open **Verified A/B scores** to check the initializer, seeds, step budget and model identities. Missing values are marked unknown. Use **Compare sensor pixels A / B** to attach the second audit directly. The report folder contains HTML, Markdown and JSON. To review later select **Open A/B experiment**. That operation never launches a provider.

After a cancellation or interrupted stage, choose **Existing…** to restore the window and preset names. Supply the same recording and trusted executable, then **Resume verified stages**. The CLI equivalent uses the following commands. Replace `pair` with `resume-pair` for an interrupted directory.

```text
staged-control generate inputs
rimescope-cli pair staged-control.exe inputs/input.gray trial 0 2 1 fixed fine
rimescope-cli experiment trial
```

Keep the generated labels beside input.gray. They are only needed for scoring. Failed attempts remain in numbered folders with logs. Resume checks recording and provider digests, settings and stage receipts before reuse. Resume restarts an interrupted stage from its beginning. Provider helpers, drivers and environment configuration are external dependencies. Start a new experiment after changing them. A changed completed artifact requires restoring the verified file or starting a new run. The workflow never overwrites prior results.

## Reopen two model runs in 0.1.0

For a reproducible local example, put FFmpeg with libx264 on PATH and choose a new directory.

```sh
cargo run --locked -p rimescope-app --example staged-control -- exercise review
cargo run --locked -p rimescope-app --no-default-features --bin rimescope-cli -- experiment review
```

In Lab choose **Open A/B experiment** and select `review`. Open each model replay or its sensor residuals. Inspect **Verified A/B scores**. The fixture has two 128² views of a thin stripe. A CPU centroid fit uses frames 0 and 2. The fixed and fine predictors use different footprint widths. Both predict frame 1 while the training inputs, frozen packet and references are moved away from their original paths. The audit receives the reference after prediction. A deliberate mixed-model request must fail in `expected-rejection`. This checks protocol ordering and identities, not process isolation, reconstruction quality or measured range. The grayscale diagnostic video places two eyes side by side and the display point is illustrative.

For real runs, register two completed branches under one local folder. Supply seven relative folder names in the order shown. Existing indexes are never overwritten.

```sh
rimescope-cli experiment ROOT frozen train-a predict-a audit-a train-b predict-b audit-b
rimescope-cli experiment ROOT
rimescope-cli stage-compare ROOT/audit-a ROOT/audit-b NEW_REPORT_DIR
```

Keep the folder tree together when moving it. The `experiment-v1` index stores relative directories and digests of stage records. Reopening checks frozen inputs, trained model and report, predicted bundle and scores before presenting the two branches. A failed stage, changed record or different capture stops the review. No provider command is restored. The sensor audit evaluates the trained model on held-out views, not the encoded preview. The archive links their identities but does not prove that an external provider never read other files. Treat external programs as trusted local tools. Older standalone bundles remain accessible via the ordinary open dialog.
