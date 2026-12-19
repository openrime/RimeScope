# External reconstruction checks

## Linux stella_vslam from a Windows host

Install stella_vslam and the official example run_video_slam in your own WSL distribution. Keep licenses and runtime libraries with the external installation. Build g2o with CSparse and the example without a display backend. Verify that the example accepts --without-vocab, --eval-log-dir, --start-timestamp and --map-db-out. Use a local executable wrapper if custom library search paths are needed. It must preserve the current directory and forward every argument unchanged.

On Windows build the optional adapter and set its environment in the shell that launches Lab.

```powershell
rustc --edition 2024 docs/stella-wsl.rs -o stella-wsl.exe
$env:STELLA_DISTRO = 'Ubuntu'
$env:STELLA_LINUX_EXE = '/opt/stella/bin/run_video_slam'
rimescope-cli stella ./stella-wsl.exe video.mp4 camera.yaml new-output
rimescope new-output
```

Use default /mnt drive mounts and a drive-backed working directory. UNC paths are unsupported. Use a single calibrated stream or an ERP at the exact dimensions and rate in the YAML. Select msgpack, the monocular equirectangular camera and a matching color order for ERP. The timestamp origin is video start. Retain the Linux executable and YAML hashes separately because the Windows executable hash identifies only the adapter. A trajectory may cover only the final portion after a reset. Check the run log and time span. A native Windows SLAM build is a separate verification target.

## COLMAP

Keep the image content, camera model, calibration, quality and timeout fixed. Run two separate batch records with gpu false and true. Check identical input_sha256 and record the executable hashes, GPU model, driver, sfm_ms, registered and points. A requested GPU flag alone provides no execution evidence. Check run.log for GPU SIFT extraction, device binding and matching. Check the bundle adjustment solver separately for CPU fallback. Preserve the original logs locally. External executables, datasets and trained models are outside the desktop distribution.
