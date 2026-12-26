# 0038. A film look in one line, wet ground

Date: 2026-12-26. Status: accepted.

## Question
The engine had the parts of a "cinematic" picture (HDR, Bevy's bloom, volumetric fog), but a game had to know and add
them, there was no colour grade, and a wet road could only be a clean mirror or a rippled lake.

## Decision
- **`Look`** (resource): `Look::cinema() | blockbuster() | night() | golden()`. The facade puts HDR, bloom and `Film` on
  the walker's camera before its first frame. No resource, no change.
- **`Film`** (`we-light`, one full-screen pass): exposure, white balance, vignette → AgX curve → contrast, saturation,
  split tone → grain, bars. It replaces Bevy's tonemapping pass (`Tonemapping::None`), whose 3D LUT made it one of the
  dearest pipelines of a cold start (ADR 0030). It passes alpha on (the upscaler's reactive mask); grain is off under
  the temporal upscaler, which would smear it.
- **`Wet`** (component on a flat `Mesh3d` with a `StandardMaterial`): film of water, procedural puddles, rain rings. The
  mirror image is smeared by the roughness with 8 taps, mostly up and down, and stays sharp in the puddles.
- Wet ground keeps one quarter-size mirror at reflections Low (elsewhere Low has none); without a mirror it reflects the
  sky colour only.
- Mirror cameras get the main camera's `DistanceFog`: the reflected street stood in clear air before.
- **Lamps without shadow maps light the fog.** Bevy flags a lamp as volumetric only when it has a shadow map. One
  `VolumetricLight` on an unshadowed lamp now switches the beams on for all unshadowed lamps.

## Measured
`spikes/street`, iPhone 11 (iOS Safari, profile `iphone-11`, 555×1005, governor off, development wasm, cold shader cache),
two runs each:

| | scene-ready, s | GPU p50, ms | frame p50 / p95, ms |
|---|---|---|---|
| `look=off&wet=0` | 11.7, 11.1 | 13.6, 13.7 | 17 / 19 |
| `look=cinema&wet=0` | 12.0, 11.9 | 15.0, 15.1 | 17 / 21 |
| `look=night`, wet, mirror | 15.1, 16.7 | 14.7, 14.5 | 17 / 21 |

The mirror's own passes take about 1.1 ms. Its 3-5 s of cold start are the pipelines of the mirror camera (inverted
culling = another set), a price every `Mirror` pays too. Mac Safari and Mac Chrome draw the same picture.
Not measured: other phones, Android.

## Limits
- `Look` belongs at the start: adding it in the middle of the game rebuilds every pipeline.
- `Wet` is for `Mesh3d`, not `ClusterMesh`; one flat plane per mirror; the smear does not know the distance to the
  reflected thing, so a wheel's reflection is as soft as a window's.
- Bare lamps shine through walls in the fog: they have no shadow map to know better.
