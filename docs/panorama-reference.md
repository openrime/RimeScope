# A public ERP reconstruction control

The example generates a textured room and a thin red rail at a known depth. Run it in a new directory, from the workspace root. External tools are optional. Use absolute paths for binaries from a trusted source.

```sh
cargo test --locked -p rimescope-app --example panorama-reference
cargo run --locked -p rimescope-app --example panorama-reference -- generated
cargo run --locked -p rimescope-app --example panorama-reference -- experiment /path/to/colmap /path/to/brush_app
```

The second invocation with both executables runs the existing external runner. It registers 21 images with COLMAP (CPU feature extraction and matching) and requests 512 Brush steps. Inspect run/run.log and run/run.json for the actual result. Open run/sparse/0 in RimeScope to inspect poses and run/model.ply to inspect the exported map. For headless playback run `rimescope experiment/run/model.ply preview.rrd`. Retain the input and output directories together.

The 25 generated 2048 × 1024 ERP images share a known camera path. truth.json contains the synthetic camera centers, projected rail row and split. Only 640 × 480 forward pinhole crops enter training. Every sixth pose starting at index 3 is withheld with both viewing directions. The rear view is outside training coverage. Compare predictions against held-out front pixels on common visible support and list missing predictions separately. Align estimated poses to the synthetic frame before interpreting distances.

This control checks ingestion, registration, fitting and map playback. It does not measure full-sphere or physical dual-camera accuracy. Opening a PLY is a preview. For a small independent rendering check, reload the saved PLY and registered training cameras in a new process.

```sh
cargo run --locked -p rimescope-app --example panorama-reference -- --predict experiment predictions
```

The CPU control fits orientation, translation and scale from the 21 training cameras only. It projects the anisotropic covariances, sorts by depth, composites front to back over black and uses the DC color coefficients only. This example deliberately omits view-dependent harmonics, so its scores describe this specific renderer and alignment. It writes four predicted PNGs and report.json, including all-pixel PSNR, opacity coverage and training camera residual in synthetic units. Missing coverage remains in the score. Use a second new output folder to check repeatability. Changing the training setup requires a new run. Never use the four held images to refine the pose alignment. No video, model or generated output belongs in source control.
