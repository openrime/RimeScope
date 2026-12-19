# Local depth providers

In Lab select Depth, choose a trusted executable, a request and a fresh output folder. Cancel stops the running worker. Alternatively use `rimescope-cli depth EXE REQUEST NEW_OUTPUT` and open the output directory with `rimescope NEW_OUTPUT`. The overlay slider moves from the reference RGB to a depth heat map. Hover to inspect numeric values. Blue and red denote low and high values within this frame. Relative and inverse predictions cannot be interpreted as metres.

The tool is invoked with `--depth-request ABSOLUTE_REQUEST_PATH` in the new output folder. A request is a JSON object containing version 1, source (64 hex characters identifying the input), frame (integer), pts_us (integer), width and height. Additional model-specific settings are allowed. The external tool is responsible for resolving the frame and verifying its clock and camera. Select only trusted requests and executables. No command is read from a recorded run.

Write three files to the current directory, all for the same rectified raster. Use row-major order without padding.

- frame.rgb contains interleaved RGB bytes.
- depth.f32 contains one finite positive little-endian float per pixel.
- depth.json repeats version, source, frame, pts_us, width and height. Include a nonempty model name, unit (relative, inverse or m) and lowercase request_sha256, rgb_sha256 and depth_sha256 computed over the three respective input or output byte streams. Include the model revision or weight digest for reproducibility.

The host limits both dimensions to 8192 and the raster to 16 megapixels. Missing, shifted, malformed and mismatched outputs fail the task. Failed runs retain logs. The CLI requires no graphics device or model runtime.
