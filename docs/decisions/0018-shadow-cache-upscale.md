# 0018. Cached shadow maps and temporal upscaling

Date: 2026-12-13. Status: accepted (iPhone numbers pending: the lead's run, commands in §6). Branch `wk10-frame`
(off main 3ff93a5, main 56722a0 merged). Code: `crates/we-clusters-bevy/src/shadow_cache.rs` (stable cascades),
`crates/we-clusters-bevy/src/render.rs` (cache per shadow view), `crates/we-quality/src/upscale.rs` + `taa.wgsl`
(TAA upscaler), `crates/we-quality/src/gpu_timing.rs` (`?passes=1` markers), knob `upscale` in the profiles.

## Question
On iPhone 11 the walker games run at ≈ CPU 10 + GPU 20 + present 5 ms per frame, at 0.5 resolution, with
~0.5 M triangles in the main view — and 1.2 M in the shadow maps (bench/walker/RESULTS-B.md). The GPU time is
shadows and pixels, not main-view geometry. Two wins were agreed with the owner: (1) do not redraw static shadow
casters every frame, (2) render at a low internal resolution and upscale temporally instead of a bilinear
stretch.

## 1. Shadow cache

### Why nothing could be reused before
Bevy 0.20 refits every directional cascade to the camera frustum each frame (`build_directional_light_cascades`:
xy texel-snapped, but the box follows every step and turn, and the depth range follows the slice), and clears
the shadow texture at the first pass of every frame. Every cascade matrix changed almost every frame.

### Design
- **Stable cascades** (main world, `stabilize_cascades`, right after Bevy's cascade build): for every active 3D
  camera and cascade, a box `pad` = 20 % larger than Bevy's slice diameter (constant while fov/aspect/bounds
  are), xy centre snapped to the texel grid, depth range padded likewise. The box stays put while the frustum
  slice's light-space AABB is inside it; it is refit *hard* when the slice leaves it (or light direction / map
  size changes) and *soft* when the slice comes within a quarter of the padding of an edge — at most one soft refit
  per frame, so refits spread over frames. Cost: texels 1/1.2 coarser. `ClusterSettings::shadow_cache_pad`,
  `?shadowpad=`.
- **Cache per shadow view** (render world): key = the shadow view's `RetainedViewEntity` (light, camera,
  cascade; spot lights: light). Each frame a view is
  - `Direct` — its matrix changed since last frame (moving flashlight, a refit): every caster drawn into Bevy's
    map, as before;
  - `Rebuild` — matrix stable for 2 frames but the cache is stale (new matrix, static set / loaded assets / alpha
    textures / impostor atlases / LOD threshold changed, or the cache's index buffers overflowed on its first
    draw): static cluster casters are drawn into the cache texture (Depth32Float, own select/expand buffers),
    then as `Hit`;
  - `Hit` — before Bevy's shadow passes, a full-screen pass writes the cached depth into Bevy's layer
    (`frag_depth` from `textureLoad`; Bevy's shadow texture has no COPY_DST, and this pass also consumes Bevy's
    "first use clears" so its passes load); Bevy's mesh casters and the *dynamic* cluster instances are drawn on
    top as usual.
- **Static vs dynamic**: a `ClusterMesh` whose `GlobalTransform` changed (not just added) is dynamic for 30
  frames, then baked into the caches again (one rebuild). Bevy meshes (physics bodies, small props) are drawn
  every frame as before: they are few and cheap; caching them would mean running Bevy's shadow phase into our
  texture.
- **Shared maps** (wk10-water): the water camera (and now planar mirror cameras) carry `SharedShadowMaps` and
  render no cascades; they copy the player camera's — stabilized — cascade matrices and sample the cached maps
  (the mirror part is not measured: neither game has a `Mirror`).
- Off: `ClusterSettings::shadow_cache = false` / `?shadowcache=0`; `?clusterdbg=32` = stable cascades without
  the cache (isolates the fit). Report: `scene.shadow_cache {on, direct, rebuild, hit}` (views × frames),
  `scene.shadow_triangles_mean/p50` (per frame).

### Correctness
Snapshot FLIP, cache on vs off, walker template, `profile=iphone-11&level=0`, 1280×720 (Chrome):
start 0.012, cabin 0.012, lake 0.012, forest 0.014, overview 0.024 (mean 0.015); *stable cascades without
the cache* give the same (start 0.012, lake 0.009): the residue is the 20 % coarser, differently placed texels,
not the cache. Two bugs were found this way and fixed before these numbers: the cache's index buffers started
small (dropped clusters were never redrawn — now sized from the view's previous demand and rebuilt on overflow),
and impostor atlases arriving later were not part of the cache version.

### Numbers (GPU ms p50; `profile=iphone-11&gov=0`, tour of all poses, `?passes=1`; `cam0.pre` = shadow maps +
prepasses of the player camera)
Mac M1 Pro, shared with other agents (noisy; two runs each on Chrome, one on Safari). Chrome: canvas 2400×1492,
separate unthrottled instance (`WE_CHROME_PROFILE`). Safari: `emu=828x1792` (iPhone 11 pixels). Off → on.

| Game, rung | browser | GPU p50 | `cam0.pre` | shadow tris/frame (mean) | frame p50 | CPU p50 |
|---|---|---|---|---|---|---|
| Nightwalk L12 (0.5, 1×512, no MSAA) | Chrome | 10.75 / 10.88 → **6.09 / 6.36** | 4.33 / 4.59 → 0.46 / 0.52 | 2.51 M → 0.46 M | 15.3 / 14.3 → 8.7 / 8.8 | 10.4 / 9.8 → 8.2 / 8.2 |
| Nightwalk L0 (0.75, 2×1024, MSAA 4) | Chrome | 14.75 / 14.68 → **10.16 / 9.76** | 4.39 / 4.46 → 0.52 / 1.38 | 2.82 M → 0.48–0.52 M | 16.0 / 15.3 → 10.8 / 10.3 | 11 → 9 |
| walker template L12 | Chrome | 5.11 / 4.85 → **4.78 / 4.46** | 1.44 → 0.52 | 0.46 M → 0.045 M | 8.3 (vsync) | 5.5–6.1 → 5.2–5.9 |
| walker template L0 (+ planar water) | Chrome | 11.67 → **8.0 / 7.86** | 4.92 → 0.39 (water cam: 1.11 → 0.33) | 1.74 M → 0.17 M | 13.0 → 10.6 / 10.3 | 6.5 → 6.6–6.9 |
| Nightwalk L12 (414×896) | Safari | 6.32 → **4.66** | 3.30 → 1.67 | 1.34 M → 0.58 M | 23 → 19 | 13 → 10 |
| Nightwalk L0 (621×1344) | Safari | 10.58 → **9.81** | 2.33 → 1.06 | 1.66 M → 0.63 M | 23 → 21 | 11 → 10 |
| walker template L12 | Safari | 5.50 → **4.99** | 2.99 → 0.95 | 0.47 M → 0.075 M | 17 | 6 |
| walker template L0 | Safari | 14.98 → **12.13** | 2.68 → 0.97 | 1.31 M → 0.32 M | 23 → 20 | 8 → 7 |

Cache use over a tour (views × frames): Nightwalk L12 ≈ 930 direct (the flashlight, moving with the camera),
930 hit, 2–5 rebuilds; L0 ≈ 940 direct, 1830 hit, 14–21 rebuilds (soft refits of the near cascade). The
remaining shadow triangles are the flashlight's. CPU drops too: the cluster prepare uploads only moving
instances for cached views.

## 2. Temporal upscaling (`upscale: taa`)

### Design (`upscale.rs`, `taa.wgsl`; sources: Karis 2014 "High Quality Temporal Supersampling", Salvi 2016
"An Excursion in Temporal Supersampling", AMD FidelityFX Super Resolution 2 documentation for jitter space and
upsample weights, Lottes "FidelityFX CAS" for clamped sharpening; no third-party code)
- The scaled camera gets Bevy's `TemporalJitter` (Halton 2,3, 8 phases) and `MipBias(log2 scale)`; the cluster
  runtime applies both (its own view uniform: jittered draw matrix, unjittered culling/LOD; the material
  samples use `textureSampleBias`). MSAA is off while TAA is on.
- `taa_resolve` (after the camera's post-processing, output resolution, Rgba8UnormSrgb history ping-pong):
  current sample = the internal pixel whose jittered position is nearest the output pixel centre, weight
  `exp(-k·d²)` (k = 4: narrower than Karis' 1:1 kernel, else thin features blur when upscaling); 3×3 variance
  clip box (γ 1.25) intersected with min/max; history = 5-tap Catmull-Rom at the camera-reprojected position
  (static world: depth → world → previous matrix; closest depth of the 2×2 footprint); luminance-weighted blend,
  base weight 0.12. Moving objects have no motion vectors: the clip box limits their ghosting.
- `taa_present` (Core2d of the upscale camera, instead of its sprite): history → output, 5-tap sharpen clamped
  to the local min/max.
- Fog: `NightFog::temporal_jitter` on with TAA (the march jitter changes per frame and is averaged).
- Knob `upscale: Off | Taa` (`Knobs`, profiles, `?upscale=`, `knobs=…,up:taa`); the internal scale is still
  `resolution_scale` (governor ladder unchanged). `?scale=` pins the internal resolution for measurements.
  Snapshots go through the upscaler when `?scale=`/`?upscale=` are given (`UpscaleTarget`), and wait 64 frames
  more with TAA.
- Bevy's own TAA was not used: it needs the `anti_alias` feature (wasm size), a motion-vector + depth prepass
  for every material (cluster meshes have none) and does not upscale.

### Numbers
GPU ms p50 (cache on; the TAA resolve shows up in `cam0.post`):

| Game, rung | browser | upscale off → taa | where |
|---|---|---|---|
| Nightwalk L12 (no MSAA) | Chrome | 6.49 / 6.68 → 6.55 / 6.62 | post 0.46 → 1.25 |
| walker template L12 | Chrome | 4.72 / 4.52 → 8.32* / 4.72 | post 0.07 → 0.98 (*run 1 noisy) |
| Nightwalk L0 (MSAA 4 → TAA) | Chrome | 10.03 / 9.83 → 9.57 / 9.57 | main 7.08 → 5.83, post +0.85 |
| Nightwalk L12 | Safari 828×1792 | 4.86 → 4.07 (p95 7.6 → 9.1) | post 0.56 → 1.25 |
| walker template L12 | Safari | 4.96 → 6.04 | post 0.08 → 1.23 |
| Nightwalk L0 (MSAA 4 → TAA) | Safari | **9.73 → 5.43** | main 8.18 → 2.87 |
| walker template L0 (MSAA 4 → TAA) | Safari | **12.38 → 6.86** | main 10.03 → 4.54 |

So the resolve + present cost ≈ 0.7–1.1 ms at 828×1792 on the M1 Pro where MSAA was already off, and TAA
*saves* 4–5.5 ms on Safari where it replaces MSAA 4× (WebKit pays a lot for MSAA: the same main pass is
2.9 vs 8.2 ms). **Decision: `upscale: Taa` in the iphone-11/15/16e profiles** (start rung; the ladder still walks
the internal scale 0.75 → 0.5; its `Msaa(1)` rung becomes free). Mac/desktop/Android profiles keep `off`.

Image quality, `we snapshot` FLIP (mean of the 5 walker poses, 1280×720, `profile=iphone-11&level=7`) against a
4× supersampled reference (native 2560×1440, box-downsampled in linear light). The floor is high because the
reference also has a finer cluster LOD (LOD is per screen pixel): native 1280×720 itself scores 0.038.

| internal scale | bilinear (MSAA 4) | bilinear (MSAA 1) | TAA (kernel k 2.3 / 4 / 8) |
|---|---|---|---|
| 0.5 | 0.0478 | 0.0490 | 0.0486–0.0493 / 0.0497 / 0.0503 |
| 0.75 | 0.0417 | 0.0429 | 0.0446 (k 4) |
| 1.0 | 0.038 (native) | — | 0.040 |

On a still frame TAA at 0.5 equals the bilinear stretch with MSAA 4 within 0.001–0.002 FLIP (it supersamples
textures and edges, but the 0.5 internal LOD and the history's ~1-pixel kernel cost the same detail); its value
is the cost above (no MSAA) and what a still frame does not show: no shimmering of sub-pixel geometry and leaf
cards while moving, and the volumetric fog's march jitter averaged instead of a static dither pattern. Temporal
stability was checked by eye only (no metric yet). Sharpening 0 / 0.5 / 1 changed FLIP by < 0.001.

## 3. Found on the way
- **The upscale 2D camera was the cluster runtime's "player camera"** (highest order): cluster shadow LOD was
  measured from an orthographic camera at the origin in every scaled (= every real) run, and a cluster view
  slot was prepared for it. The cluster runtime now takes 3D cameras only. Effect on the snapshot of the
  scaled path at 0.5 vs native: FLIP 0.068 → 0.035 (start pose).
- `gpu_passes_ms` stage markers (wk10-water) are compute passes: on Mac Chrome they put ~0.1 ms on a 3–8 ms main
  pass and the rest in the next stage. `?passes=1` turns markers 1–3 into empty render passes that load+store the
  stage's attachment (last shadow map, main texture, output), so the GPU orders them after the stage. All
  numbers here use it.
- `WE_CHROME_PROFILE=<dir>` (we-cli): `we run`/`we snapshot` open a separate Chrome instance with that profile and
  background throttling off — on a Mac shared with other agents the default Chrome tab was hidden mid-run.
- 2 of ~75 Chrome runs ended without a report after `[Buffer (unlabeled)] used in submit while destroyed` from an
  8-byte `writeBuffer` (WE-0006) and `AudioContext is closed`: once with the shadow cache and TAA off (L0), once
  with the default iphone-11 profile (governor on). Both times the planar water (rung with `reflections:
  medium`) was on screen and both after merging wk10-water; never at L12 (no water camera). Suspect: the WE-0008
  reaper destroying an unlabeled Bevy storage buffer that went idle > 2 s and is written again (e.g. phases of
  the shadow views `SharedShadowMaps` drops). Not reproduced on demand; `?reaper=0` A/B not done. Two re-runs of
  the default profile passed.

## 4. Limits / next
- The flashlight (a spot light moving with the camera) is redrawn every frame while walking: on Nightwalk it is
  most of the remaining 0.45 M shadow triangles. Next: a coarser cut for spot shadows or a lower-rate update.
- Point lights have no cluster shadows (unchanged).
- TAA: no motion vectors for moving objects (clamped, may ghost a little); hashed-alpha impostors use a static
  per-pixel hash, so TAA cannot average them (a per-frame hash would); 8-bit history.
- iPhone numbers are estimates from Mac Safari at the iPhone 11 pixel count (`emu=828x1792`).

## 5. iPhone estimate
iPhone 11 measured ≈ 20 ms GPU on Nightwalk at the last rungs (RESULTS-B); Mac Safari at the same pixel count
and rung is 6.3 ms, so the phone is ≈ 3.2× slower. Scaling the Safari deltas:
- shadow cache: −1.7 ms Safari → **≈ −5 ms GPU on the phone** (20 → ~15 ms), plus ≈ −1–3 ms CPU (Safari CPU
  13 → 10 ms; fewer per-instance uploads). Shadow triangles 1.3 M → 0.5 M (the flashlight).
- TAA: at the start rung (0.75, MSAA 4) −4.3 ms Safari → the start rung may become affordable (≈ −10 ms phone);
  at 0.5 without MSAA it costs ≈ +0.7–1.1 ms Safari → ≈ +2–3 ms on the phone. With the governor the net
  effect depends on the rung it settles at; the lead's run decides.
- Expected frame on iPhone 11 Nightwalk: CPU ~8–9 + GPU ~15 + present 5 ≈ 28–30 ms → close to 30 fps (was 35/41).

## 6. Commands for the lead (iPhone 11, port 4360)
Release build of the benchmark game (the template works the same: `examples/walker-template`, its `dist/`):
```sh
cd bench/walker/we
WE_CARGO=<cargo mirror wrapper> WE_WASM_OPT=<wasm-opt> we build web --release --json
# A/B at a fixed rung, 900 frames on the tour (per-stage GPU with ?passes=1):
we run --device iphone --port 4360 --timeout 240 --json --query 'profile=iphone-11&gov=0&level=12&frames=900&passes=1&upscale=off&shadowcache=0'
we run --device iphone --port 4360 --timeout 240 --json --query 'profile=iphone-11&gov=0&level=12&frames=900&passes=1&upscale=off&shadowcache=1'
we run --device iphone --port 4360 --timeout 240 --json --query 'profile=iphone-11&gov=0&level=12&frames=900&passes=1&upscale=taa'
we run --device iphone --port 4360 --timeout 240 --json --query 'profile=iphone-11&gov=0&level=0&frames=900&passes=1&upscale=off'
we run --device iphone --port 4360 --timeout 240 --json --query 'profile=iphone-11&gov=0&level=0&frames=900&passes=1&upscale=taa'
# as a player gets it (governor on; profile default = shadow cache + TAA):
we run --device iphone --port 4360 --timeout 300 --json --query 'profile=iphone-11&frames=1800'
# image (320x180: the 640x360 iPhone snapshot crash of RESULTS-B is wk10-iphone's):
we snapshot --device iphone --port 4360 --query 'profile=iphone-11&w=320&h=180&upscale=taa&scale=0.5' --json
```
Read `gpu_ms`, `gpu_passes_ms.cam0.pre|main|post`, `scene.shadow_cache`, `scene.shadow_triangles_mean`,
`frame_ms`, `governor.level`.
