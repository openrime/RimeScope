# Windows preview acceptance

Candidate for 0.1.0. This folder contains no media, model weights, FFmpeg binaries or external reconstruction software.

1. On the build machine run `cargo build --release --locked -p rimescope-app --bins` followed by `./stage-windows.ps1 -Destination NEW_FOLDER`. Keep the source revision and build log with the acceptance record.
2. Copy only the staged directory to a clean x64 Windows machine with a graphics driver. Check SHA256SUMS.txt against the build copy before starting. Record the Windows build, GPU and driver.
3. Start rimescope.exe and check Lab opens. Open a local video without FFmpeg on PATH and confirm the missing tool message. Close Lab.
4. Supply both ffmpeg and ffprobe on PATH from a user-managed Windows installation. Record versions. The smoke generator needs libx264. Use PowerShell in this folder to run `./smoke-windows.ps1 -Bin $PWD`. The test creates a short synthetic dual-stream video and a small RRD in a fresh temporary directory. It exercises missing dependencies, decoding, playback, crop timing, sparse map loading and RRD reopening.
5. Play a local camera recording. Seek, swap streams when available, save a bookmark, restart and restore it. Check that the wrong stream order is rejected. Keep the recording local.
6. Retain the report and review third-party terms, distribution rights and release notes before publication. Development-machine smoke results cannot certify a clean installation.

## Local handoff

Build the desktop and the optional generated control with `cargo build --release --locked -p rimescope-app --bins --example staged-control`. Build the independent CLI last with `cargo build --release --locked -p rimescope-app --no-default-features --bin rimescope-cli`. In PowerShell 7 use `./stage-windows.ps1 -Destination NEW_PACKAGE -WithControl`. Keep generated results outside the package.

From a trusted extracted folder run the following commands with an external FFmpeg installation available.

```powershell
./verify-windows.ps1
./smoke-windows.ps1 -Bin $PWD
./staged-control.exe exercise ../demo
./rimescope-cli.exe experiment ../demo
./rimescope.exe
```

Select **Open A/B experiment** → **demo**. Compare the two sensor views. Read panorama-run.md and sensor-links.md for the input contracts. The control is a generated stripe with known motion, not an included trained model.

For a local dual-track clip run `./seek-windows.ps1 -Video PATH_TO_CLIP -OutputDirectory ../measurements`. Each pass requests first, middle, last and twenty repeatable random targets, measuring displayed timestamps. Logs contain timing and aggregate process counts without video frames. Sampled private bytes, working sets and handles are observations. Polling can miss short-lived processes. Working sets can double count shared pages and do not measure GPU memory. Repeat on a separate clean installation before release.

For a complete paired trial, follow **Run a paired experiment** in panorama-run.md. The smoke test with the optional control also interrupts a run at the first audit, resumes without training again and checks that missing panel files are rejected.
