# RimeScope

Explore camera recordings, sensor data and 3D reconstructions on one timeline. RimeScope is a local Rust desktop app built with [Rerun](https://rerun.io/).

![Synchronized front and rear video, trajectory, projected landmarks, Gaussian reconstruction and motion plots](docs/images/geometry.webp)

## Start

Install Rust with rustup. For video, put FFmpeg and ffprobe 5.1 or newer on your PATH.

```sh
cargo run --locked --bin rimescope
```

- **Open video** to inspect RIMV, INSV, OSV or MP4. Choose streams, swap eyes or save a bookmark. Sensor plots depend on the recording and available profiles.
- **Open bundle** to replay a research capture. Try [the tiny example](docs/samples/slam) without downloading footage.
- **Geometry** links camera frames, motion and 3D results in compatible captures.

## Compare two runs

Pick two matching captures in **Experiments**. Drag the divider to inspect the same frame from both models.

![Comparing two reconstructions of the same panorama with the wipe control](docs/images/wipe.webp)

## Run a local experiment

Select an external program and a new output folder. Inspect the reconstruction, then compare trajectories or review the run log.

![Local research controls for reconstruction and trajectory evaluation](docs/images/launch.webp)

[User guide](docs/guide.md) · [Bundle format](docs/bundle-v1.md) · [License](LICENSE) · [Third-party notices](THIRD_PARTY_NOTICES.md)
