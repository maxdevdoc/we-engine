# 0019. Open sea and a dramatic sky («Айвазовский»): `Ocean` + `Sky`, offline video capture

Date: 2026-12-13. Status: accepted. Branch `wk10-ocean` (off main 56722a0). Code: `crates/we-light/src/ocean.rs` +
`ocean.wesl` (engine), `crates/we/src/ocean.rs` (facade, governor mapping, report), `crates/we/src/snapshot.rs`
(`--video`), `spikes/ocean` (presets, camera path, ship).

## 1. What the owner asked for

A showcase of the engine's quality: water in the manner of Ivan Aivazovsky («Девятый вал», «Лунная ночь»): huge
rolling waves, light shining *through* translucent crests (emerald/turquoise), foam and spray on crests, a glowing
sun or moon path on the water, a luminous sky with clouds lit from behind, warm amber vs cool green-blue, haze at the
horizon — as one engine component, plus a video.

## 2. Design

**One component each.** `Ocean { waves: OceanWaves::Calm|Swell|Storm, wind, height, choppiness, deep_color,
scatter_color, scatter, foam, spray, speed, seed }` with a `Transform` (y = sea level) and `Sky { zenith, horizon,
glow, disc, clouds, cloud light, rays, stars, haze, .. }` (`Sky::storm_dawn()`, `moonlit()`, `golden()`). The sun or
moon is the first `DirectionalLight` (direction, colour, illuminance). Both use one uniform (`OceanUniform`) so the
sky the sea reflects is the sky you see. Nothing needs shadow maps, a reflection camera or a prepass: the ocean is
one draw, the sky one draw (a camera-centred cube), the spray one alpha-blended draw.

**Surface.** A camera-centred polar grid (centre + rings of segments, radii growing geometrically from 0.5 m to
12 km; high = 512 × 320 = 164 k vertices). The vertex shader adds the camera's xz and displaces with a sum of 16
Gerstner waves (Finch, *Effective Water Simulation from Physical Models*, GPU Gems ch. 1, 2004; Tessendorf,
*Simulating Ocean Water*, SIGGRAPH 2001 course notes §3): analytic normal and the Jacobian of the horizontal
displacement (Tessendorf §4.6). Every wave fades out where the local grid spacing cannot carry it (< 4 samples per
wavelength), so the grid can slide with the camera without swimming. Spectrum: wavelengths from 1.45× the peak
down to 3 m, slope peaked at the peak wavelength (storm: λp 95 m, k·A 0.34 → ~14 m of summed amplitude), long
waves follow the wind (long-crested rollers), short ones spread; crest sharpening Q distributed mostly to the big
waves with Σ Q·k·A = 1.3 for a storm (slight overlaps at rare crests — exactly where foam goes). Lower quality drops
only the shortest waves (the spectrum is always built for 16 and truncated), so `Ocean::height_at(x, z, t)` on
the CPU (fixed-point inversion of the horizontal displacement, 4 iterations) matches the GPU surface at any
quality: the spike floats a ship on it and keeps the camera above the crests.

**Shading (fragment, lean on purpose — Safari is slow on heavy fragment math).**
- 12 detail waves per pixel (normals only, λ 15 m … 12 cm), each faded by the pixel footprint; the slope variance of
  everything faded (vertex and fragment) is added to a Gaussian (Beckmann) slope distribution, so the sun/moon
  "glitter path" widens with distance by itself (LEAN-mapping idea, Olano & Baker 2010).
- Fresnel (Schlick) reflection of the analytic sky + clouds (one cloud tap at a blurred LOD), specular lobe for the
  disc reflection.
- Light through crests: subsurface term after the "Atlas" ocean talk (Gonzalez-Ochoa, GDC 2019): height above
  the mean surface³ × (view toward the light)⁴ × back-face wrap, plus a weak facing term; colour `scatter_color`
  (emerald) × light colour. This is the signature of the look: backlit crests glow green.
- Foam: Jacobian compression + crest height, cut by a procedural texture (blotches + cellular web = lace) and
  wind streaks; lit diffusely, half-desaturated light so it stays white in amber light.
- Horizon haze: `1 − exp(−d·haze)` toward the sky's own horizon colour in that direction (warm toward the sun), so
  the 12 km grid edge disappears into the sky.

**Sky.** Gradient (horizon warm toward the sun, cool away), wide + narrow glow and a hot core, the disc; one cloud
layer = a 512² fbm texture projected on a plane (`d.xz / (d.y + 0.045)`), coverage/softness, lit from behind:
forward-peaked phase (thin parts near the sun glow), "silver lining" from one sun-ward tap (edges facing the sun),
dark bodies with a little skylight; crepuscular rays = average transmittance of 5–8 cloud taps toward the sun;
hashed stars at night. All textures are generated at startup (512² RGBA8 with mips: R cloud fbm, G detail fbm, B
foam web (Worley F2−F1, warped), A blotches) — no asset files, CC0 by construction.

**Spray.** One billboard per cell of a camera-snapped 7 m grid (36² high, 24² medium): its water particle is
evaluated with the same Gerstner sum; when it rides a high compressed crest, a wide soft wisp rises and drifts
downwind for its life cycle (hash-phased), lit with strong forward scattering (glows when backlit), faded near the
camera. ~0 cost when there are no crests (degenerate quads).

**Quality** (`OceanQuality`, the facade maps the governor's `reflections` knob: High → high, Medium → medium,
Low/Off → low; snapshots use medium; pins `?ocean=`, `oceangrid=`, `oceanwaves=`, `oceandetail=`, `foam=`,
`rays=`, `spray=`):

| preset | grid (vertices) | vertex waves | detail waves | ray taps | cloud edge tap | spray |
|---|---|---|---|---|---|---|
| high | 512 × 320 (164 k) | 16 | 12 | 8 | yes | 36² |
| medium | 384 × 224 (86 k) | 12 | 8 | 5 | yes | 24² |
| low | 256 × 144 (37 k) | 8 | 4 | 0 | no | off |

WebGPU rules kept: no `let` of textures/samplers (WE-0002), only `textureSampleLevel` with computed LODs (WE-0003),
no 64-bit atomics, no storage buffers. The walker camera without `Hdr` gets tone mapping in the shader
(`TONEMAP_IN_SHADER`), like Bevy's PBR.

## 3. Offline video capture (`--video`)

`cargo run -- --video out.mp4 --fps 30 --secs 20 --w 1920 --h 1080 [--stills 90,300]` (native only): the run is
deterministic (`TimeUpdateStrategy::ManualDuration(1/fps)`), the walker camera renders into the fixed-size
snapshot target, and from the moment the snapshot would be taken (pipelines compiled, scene ready, warm frames)
every frame is read back (`Screenshot`) and piped as raw RGB into `ffmpeg -c:v libx264 -crf 20 -preset slow
-pix_fmt yuv420p` (frames re-ordered if readbacks arrive out of order); `--stills` also writes PNGs of those
frames. Smooth regardless of load: 600 frames of 1080p took ~25 s on the M1 Pro.

## 4. Look

![storm](img/0019-storm.jpg) ![storm crest](img/0019-storm-crest.jpg)
![moon](img/0019-moon.jpg) ![golden](img/0019-golden.jpg)

Videos (1920×1080, 30 fps, H.264, offline `--video`): «Девятый вал» 20 s (20 MB), «Лунная ночь» 20 s (15 MB),
golden calm 15 s (13.5 MB) — not committed (size); regenerate with
`cargo run -p ocean --profile native-fast -- --preset storm --video out.mp4 --secs 20 --w 1920 --h 1080 --ocean high`
(`--preset moon`, `--preset golden`). 600 frames render + encode in ~25 s on the M1 Pro.

Iteration notes (what made it read as Aivazovsky): the backlit subsurface term (crests glow green only when the
view looks toward a low sun), a slope spectrum peaked at ~95 m with long-crested rollers (k·A 0.34), a lower camera
and a narrower lens (42°) so the waves tower over the horizon, the sky's bright part concentrated around the sun
(forward-peaked cloud light; dark violet-brown cloud bodies elsewhere), ACES tone mapping (Tony McMapface and AgX
washed the amber out to sepia), foam as lace (blotches minus a cellular web) instead of thin web lines, foam lit
with half-desaturated light (white, not sand), spray lifted off the crests and faded near the camera.

## 5. Numbers

Mac M1 Pro, `we build web --release` (wasm-opt; core 4.30 MB brotli = 71.6 % of the 6 MB budget; main's walker
template: 4.27 MB), `we run` tour over the storm poses (wave → crest → wide), `gov=0` (knobs at the mac-m1 start:
full resolution, MSAA 4), the spike's camera: `Hdr` + `Bloom` + ACES. Native resolution = the browser window.
The Mac was shared with other agents (load average 26–35): configurations were repeated; Safari runs taken during
load spikes (p95 ≫ p50) are excluded, the table gives the clean medians.

| GPU p50 / p95, ms | Chrome 2880×1510 (4.35 Mpx) | Safari 2648×1614 (4.27 Mpx) |
|---|---|---|
| empty frame (`sea=0&sky=0`: clear + bloom + tone map) | 5.2 / 5.3 | 4.2 / 4.3 |
| sky only, full screen (`sea=0`) | 5.6–6.0 / 6.9 | 6.9–7.1 / 10.4 |
| **ocean high + sky** (storm) | **6.0–6.3 / 6.6–7.0** | **10.6 / 10.6** (3 runs) |
| ocean medium + sky | 6.2 / 6.8 | 8.7 / 9.0 (2 runs) |
| ocean low + sky | 5.6 / 7.5 | 8.4 / 10.1–10.4 (2 runs) |
| high without spray (`spray=0`) | 6.2 / 6.8 | 10.6 / 10.6 |
| moon preset, high (calm swell + ship) | 6.2 / 6.7 | 10.8 / 10.9 |

Frame p50: Chrome 8.3 ms (120 Hz vsync), Safari 17 ms (60 Hz vsync) in every configuration; CPU 3 ms. No WE
errors, no WGSL rejections on either browser (Safari's strict WebKit front end included), same picture as native
(snapshots of the storm poses in Chrome, moon poses in Safari).

**iPhone 15 start knobs, emulated** (`profile=iphone-15&emu=1179x2556&gov=0` = 790×1713 render, 1.35 Mpx, MSAA 4,
reflections Medium → ocean medium):

| GPU p50, ms | Chrome | Safari |
|---|---|---|
| empty frame | 2.1 | 2.2 |
| sky only | — | 3.9 |
| ocean medium + sky | 6.2 | 6.4–6.5 |
| ocean low + sky | — | 6.3 |
| medium, no spray, no rays | — | 6.2 |

Reading: the sea + sky cost ~4–6 ms on Safari at native 4.3 Mpx (high), ~4.2 ms at the phone's 1.35 Mpx — it does
not scale with pixels or with the preset as much as a pixel-bound pass would (low ≈ medium; spray, rays ≈ 0.2 ms).
Two effects mix here: a fixed part (164 k/86 k-vertex grid with the horizon's sub-pixel rings, 3 draws) and Apple
GPU clocking at light load (vsync-limited frames: GPU ms of a light frame are inflated, so small A/B deltas at
low load are not proportional). Chrome's numbers at native resolution move within its ±0.3–0.5 ms noise.

**iPhone estimate (not measured).** A16 GPU ≈ 3–4× slower than the 16-core M1 Pro → ocean medium + sky ≈ 12–17 ms
at the iphone-15 start resolution (worst case: the Mac's light-load number scaled linearly), i.e. it fits the
28 ms GPU budget with a 2 ms base frame; the governor's first rungs (resolution 0.6 → 0.45) are the lever, the
ocean preset itself saves little (low ≈ medium). For iPhone 11 (A13, ~2× slower than A16) the same scaling says
~25–30 ms: expect the governor to drop resolution there.

## 6. iPhone (for the lead; the phone was not used here — port 4360 only)

```sh
cd spikes/ocean && we build web --release                     # dist/ at the worktree root (as measured above)
we run --device iphone --port 4360 --json                     # governed, profile iphone-15 (start: res 0.67, reflections Medium → ocean medium)
we run --device iphone --port 4360 --json --query 'gov=0&ocean=medium'
we run --device iphone --port 4360 --json --query 'gov=0&ocean=low'
we run --device iphone --port 4360 --json --query 'gov=0&ocean=medium&sea=0'   # sky only: the sea's share
we run --device iphone --port 4360 --json --query 'preset=moon&gov=0&ocean=medium'
we snapshot --device iphone --port 4360 --poses wave,crest,wide               # look (compare with shots/ref)
```

## 7. Not verified

- iPhone runs (the phone is the lead's; commands in §6). The estimate above is a scaling guess.
- Per-pass split on Safari (`gpu_passes_ms` is not meaningful there, decision 0016); the fixed part of the cost
  was not profiled further (a Metal capture would show whether it is the horizon's sub-pixel rings, the vertex
  waves or the MSAA resolve). Cheap levers if the phone disagrees: fewer far rings (grid radius 12 km → 6 km with
  a stronger haze), `Msaa::Off` on the sea's camera, `?oceangrid=`.
- The look was judged by me from frames (native 1280×720/1920×1080, web 640×360 snapshots), not by the owner.
  Known artefacts: regular "plaid" glints in the moon path near the camera (two dominant detail waves interfere),
  the foam web can look cellular up close, Gerstner crests do not curl/break (no overhangs), clouds are one 2D
  layer (no parallax), spray billboards are not soft particles (they are lifted above the crest so they don't
  cut into the water).
- `--video` is native only (macOS Metal here); Windows/Linux not run. The web build has no video capture.
- Golden preset is a bonus (15 s), less tuned than storm and moon.
