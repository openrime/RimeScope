# Inspect calibrated observations

## Temporal surfaces

Run `rimescope PANELS --links OBSERVATIONS.json --surface MAPS` or omit the links option. Use training panels for the same capture. The first available pair opens automatically. Green pixels passed the temporal check. Orange indicates a possible occlusion and pink indicates a cycle error. Hover to read range in model units and matching margin.

Click within five pixels of a green sample in Reference. Earlier and Later locate the estimated projections in the adjacent training cameras. Peer projection is disabled outside overlap. A projected location alone does not verify visibility or identity in the opposite camera. Switch off Depth support or Reprojections to inspect the original pixels.

The optional `temporal-surface-v1` directory binds surface.json to the capture and width. Supply paired views with frame, eye, previous, next, counts, map_sha256 and targets_sha256. Each FRAME-EYE.f32 contains little-endian triples of range, cost margin and status in row-major order. Status 10 requires exactly one corresponding record in FRAME-EYE.targets. Each record contains four little-endian u32 pixel offsets in order of increasing source index (source, preceding, following, peer). Only the peer may be absent, encoded as u32::MAX. The viewer reads one view at a time.

## Observation links

Use `rimescope PANEL_FOLDER --links FILE`, or place links.json beside a training scores.json. Without a link file the sensor audit works as before. Select an eye and a frame, enable Reprojections and click near a measured point. Use Largest residual to inspect an outlier or Previous / Next track view to follow a map point. Enable 3D points for a rotatable view of the current observations. Click a point to highlight its measurement. All overlays are optional. Distances are in the supplied reconstruction coordinates.

The JSON object contains protocol `sensor-links-v1`, width, capture_sha256 and records. Each record is an array in this order.

```text
[frame, eye, id, held_track, [u,v], predicted_uv_or_null, xyz_or_null, row_time_us]
```

Coordinates refer to panel pixels with the top-left pixel center at (0,0). Held track IDs and map IDs have separate namespaces per eye. A held track endpoint is a geometric test at a training camera. Never attach it to a withheld image at another time. Missing predictions are magenta and are excluded from the residual ranking. Cyan marks measured pixels and orange segments end at the prediction. These are calibration and trajectory residuals, independent of the model's color error.
