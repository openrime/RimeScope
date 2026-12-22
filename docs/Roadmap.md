# RimeScope roadmap

## Available for review

- [Camera and trajectory review](guide.md) includes physical camera tracks, separate virtual views, time coverage, reference-arc errors and sensor profiles.
- [Panoramic experiments](panorama-run.md) launch a local provider and reopen a model. Paired trials use common support. ERP comparisons account for latitude and rotation resampling.
- [Sensor inspection](sensor-links.md) links paired predictions to landmarks and temporal surface samples. A projected point still needs a visibility check.
- The [generated control](panorama-reference.md) exercises a small external reconstruction and independent prediction without distributing recordings.

## Next validation

Verify reuse across stages, compare supervision and coverage separately, and exercise cancellation and restart in Lab. Check long recordings and decoder diagnostics on a clean Windows machine before a release. Keep the CLI independent of the viewer and all external tools optional.
