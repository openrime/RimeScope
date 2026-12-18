# Third-party components

RimeScope's original source retains the MIT license in LICENSE. Dependencies retain their own terms. This repository does not distribute camera recordings, trained weights, FFmpeg, COLMAP or Brush binaries.

* [Rerun](https://github.com/rerun-io/rerun) supplies the SDK, viewer, RRD and blueprint crates. Viewer analytics are disabled at build time.
* [telemetry-parser](https://github.com/AdrianEddy/telemetry-parser) decodes camera data. Cargo.lock records the revision.
* [egui and eframe](https://github.com/emilk/egui) provide the desktop framework. [resvg](https://github.com/linebender/resvg) rasterizes the icon.
* FFmpeg and FFprobe are separate executables supplied by the user. External reconstruction tools run locally under their own licenses.

For binary redistribution, inventory the target-specific dependency graph with `cargo metadata --locked --format-version 1`. Include applicable copyright notices, licenses and bundled asset notices in that distribution. This overview does not relicense dependencies.
