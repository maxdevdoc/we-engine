# 0032. Weather and fire: one particle pipeline for rain, snow, splashes, flames, embers and smoke

Date: 2026-12-17. Status: accepted. Branch `wk15-weather` (off public main 35faffc).

## Question
The showcase game is a night camp: a camp fire (flames, embers, smoke, a flickering warm light with a shadow), rain
(streaks, splashes, rings on water), snow, and fog that changes with the weather. It has to be a few lines for an
agent (`Weather`, `Fire`), look right at 640 px, and not cost what ADRs 0027 and 0030 measured new things cost on
WebKit: 0.5-2 s of cold compile per pipeline, ~0.4 s per sampled texture type a stage uses, ~200 KB of wasm and a
full mesh-view pipeline per Bevy `Material` type. The ocean's spray (ADR 0019) is such a material; this is not.

## Decision
**One pipeline, one shader text, no colour textures, no vertex buffers, no simulation** (`crates/we-light/src/weather.rs`,
`weather.wgsl`; facade `crates/we/src/weather.rs`).

- **Stateless particles.** A particle's position is a closed-form function of its index and the time (hash →
  start, velocity, phase; `vertex_index / 6` is the particle, `% 6` the quad corner). Nothing is stored or
  simulated, a snapshot at a given time is deterministic, and the particle count is just the vertex count of a
  draw, so the quality knob changes it without touching a buffer or a pipeline.
- **Six kinds, one `if` chain** (uniform `Emitter.kind`; one draw per emitter with a dynamic uniform offset):
  rain streaks and snowflakes in a box that wraps around the camera (pushed toward where it looks); splashes at
  hashed points around the camera: a ring lying on the surface, on dry ground every second one a small upward jet;
  flames = a handful of camera-facing tongues whose outline is eaten by upward-scrolling value noise, heat ramp
  red → orange → yellow, added on top of each other so the base burns to white-yellow; embers; smoke puffs.
- **Ground without a texture.** Splashes need the ground height. The view uniform carries a 16 × 16 height grid
  (2 m cells around the camera, 1 KB) and one bit per cell for water; the facade fills it from the `Heightfield`
  and the `Water` rectangles when the camera enters another cell. Rings land on the lake, jets on the terrain.
- **Depth from the depth buffer, not a depth attachment.** The fragment loads the scene depth and fades the
  particle over a short distance where it meets geometry (soft particles), which is also the depth test. The pass
  therefore draws straight into the camera's main texture after the fog composite, like the fog composite itself
  (with MSAA that texture is already resolved; a depth attachment would have forced the multisampled target and
  its resolve would have erased the fog). The depth buffer is the only texture the pipeline uses.
- **Lit and fogged like the scene, per vertex.** Light = ambient + sun/moon + the four lights that matter most at
  the camera (points and spots, cone included), with a forward-scattering lobe for rain and snow: the flashlight
  cone picks the rain out of the dark, the fire lights its own smoke from below and the rain around it. Fog =
  the camera's `DistanceFog` (colour and density) and the height fog of `NightFog` (extinction only, Simpson's
  rule over the segment camera → particle), so particles sink into the same fog as what is behind them. Drawing
  after the fog composite matters: before it, a flame two metres away would be fogged by the depth of the forest
  behind it.
- **Premultiplied output** (`One, OneMinusSrcAlpha`): alpha 0 is additive (flames, embers), alpha > 0 covers
  (smoke, flakes), one blend state. On a display-referred target (cameras without `Hdr`, the default: they
  tone-map in the draw shaders) the shader soft-clips (`1 − exp(−x)`); on an `Hdr` camera the flames go into
  bloom unclipped.
- **`Fire`** spawns a child `PointLight` (`FireLight`, `VolumetricLight` so the fog march scatters it) whose
  intensity flickers (three sines); it does not move, so the cached point-light shadow of ADR 0023 stays cached.
- **Fog per weather.** `Weather::fog_look()` gives multipliers that `apply_atmosphere` puts on the game's
  `Atmosphere`: distance density ×(1 + 5i) fog / ×(1 + 2.5i) snow / ×(1 + 1.5i) rain, volumetric density
  ×(1 + 3i) / (1 + 1.5i) / (1 + i), colour brightened (snow most) and greyed, the clear colour mixed toward the
  fog as it thickens, and ambient in-scatter in the volumetric march for fog and snow. `Clear` changes nothing.
- **Temporal upscaling needs a reactive mask.** The iPhone profiles upscale with TAA (ADR 0018). Particles have
  no motion vectors and live one frame per pixel: the resolve blends the current frame at ~0.12 and the history
  clamp removes the trail, so snowflakes all but vanished and rain turned into faint long smears (first
  snapshots, `shots/taa-snow-noreact.png`). Fix: on a view with `TemporalJitter` the pass uses a second blend
  for alpha, `dst.a × (1 − src.a)`, and gives additive particles a little coverage, so the main texture's alpha
  becomes a mask in the manner of FSR 2's reactive mask; the resolve (`taa.wgsl`, both variants) mixes its result
  toward the jitter-cancelled bilinear current frame by `(1 − alpha) × UpscaleSettings::reactive`. The facade
  sets `reactive` 0.9 only while particles are drawn on a TAA camera (`?react=` overrides); otherwise 0 and the
  resolve is unchanged. No new texture, no new pipeline: the same `color_tex` tap.
- **Quality knob `effects`** (`Knobs::effects`, `Step::Effects`, `Knob::Effects`, `?knobs=…,fx:low`, `?fx=`):
  high / medium / low / off = particle counts ×1 / ×0.5 / ×0.25 / none, fires drawn 8 / 4 / 2 / 0 (nearest first;
  WE-0709 warns once when more are visible), splashes off at low. iphone-11 and android-mid start at medium. No
  built-in ladder has an effects rung: a game without weather would spend a governor step on nothing (and have
  it undone, ADR 0027); a rainy game adds one with `DeviceProfile::insert_step`. Snapshots without pinned knobs
  use high.

Full rain (intensity 1, high) is 9000 streaks + 700 splashes, snow 10 000 flakes, a camp fire 16 tongues +
48 embers + 28 puffs: 5-6 draws.

Public sources (cited in `weather.wgsl`): Latta, "Building a Million Particle System" (GDC 2004) for the
stateless baseline; Tatarchuk, "Artist-Directable Real-Time Rain Rendering in City Environments" (SIGGRAPH 2006
course) and Tariq, "Rain" (NVIDIA 2007) for camera-centred streaks; Lamorlette & Foster, "Structural Modeling of
Flames for a Production Environment" (SIGGRAPH 2002) for the noise-broken flame profile; Lorach, "Soft Particles"
(NVIDIA 2007); AMD FSR 2 documentation for the reactive mask; Jarzynski & Olano (JCGT 2020) for the PCG hash.
No third-party code.

## Measured
Dev Mac (M1 Pro), Chrome and Safari 26, `spikes/weather` (the walker-template forest and lake plus a camp),
`we build web` (web-fast) of this branch, canvas at dpr 2. **Every timing below was taken while another agent was
compiling on the same Mac (load average 30-75)**: differences under ~0.3 ms (Chrome) and ~1 ms (Safari) are noise;
`base` was run twice per browser, at the start and the end of each series.

**GPU ms per frame, p50 / p95** (`we run --json`, pose `camp` pinned, 600 frames, knobs pinned:
`res:0.75,lod:2,shadow:2048,casc:2,fog:medium,msaa:1,refl:low,pshadow:1,psize:1024,sfilter:hw`; `fx=off` draws no
particles but keeps the weather's fog and the fire's light):

| scene | Chrome, particles on | Chrome, `fx=off` | Safari, particles on | Safari, `fx=off` |
|---|---|---|---|---|
| base: clear, no fire | | 8.78 / 9.18, 8.78 / 9.18 | | 9.46 / 11.86, 9.29 / 11.61 |
| camp fire, shadowed light (16 tongues, 48 embers, 28 puffs) | 10.16 / 10.42 | 9.83 / 10.16 | 10.19 / 12.92 | 9.94 / 11.62 |
| camp fire, `shadows: false` | 9.50 / 9.83 | | 11.04 / 13.60 | |
| camp fire, close-up (pose `fire`: the fire about a quarter of the frame height) | 8.19 / 8.59 | 7.54 / 8.00 | 8.83 / 14.97 | 8.19 / 11.95 |
| rain 0.8, no fire (7200 streaks + 560 splashes) | 8.91 / 9.24 | 8.85 / 9.18 | 11.08 / 14.54 | 10.67 / 12.63 |
| snow 0.8, no fire (8000 flakes) | 8.91 / 9.24 | 9.11 / 9.50 | 10.89 / 13.51 | 11.16 / 14.55 |
| fog 0.8, no fire (no particles) | | 8.85 / 9.18 | | not run |

So, on this Mac: rain and snow particles cost at most ~0.1 ms in Chrome and are inside the noise in Safari
(+0.4 / −0.3 ms); a fire's particles cost 0.3 ms at camp distance and 0.65 ms close up (both browsers agree on
the p50); the expensive part of a fire is its light: ~+1.0 ms in Chrome with the shadow (cached: `shadow_cache
{rebuild: 0}` over the whole run, the flicker does not invalidate it) against ~+0.4 ms without. The pass has no
stage marker of its own: it runs after `GpuMarkSystems::AfterMain`, so it is inside `cam<order>.post` of
`gpu_passes_ms`, next to the fog; A/B it with `?fx=off`. CPU p50 did not move (6.2-6.7 ms in Chrome in all rows).

**iPhone 11 profile emulated on the Mac** (Chrome, `profile=iphone-11&emu=828x1792&gov=0`, pose `camp`, rain 0.8 +
the fire, TAA upscaling with the reactive mask; two interleaved pairs): GPU p50 / p95 4.85 / 6.36 and 5.64 / 6.95
with particles, 4.98 / 7.67 and 5.77 / 8.45 with `fx=off`: no measurable cost (these two "on" runs drew the high
counts, 7852 particles, because of a rule since fixed: pinned poses took snapshot quality; the profile's own start
is medium, 3929).

**Pipelines.** One more: `we_weather`. `we run --device mac-safari --query
'shaderdump=1&shadersalt=7&profile=iphone-11&emu=828x1792&weather=rain&pipeprobe=1'` + `pipeline_cost`: 32
pipelines built in that load, `we_weather` uses one texture type (`depth_2d`), model prediction for the A13 225 ms
(ADR 0027: ~0.22 s per depth type), measured probe on the Mac 186 ms (same load: `we_fog_march` 359,
`we_taa_resolve` 322, `pbr_opaque_mesh_pipeline` 733 / 664). A camera with MSAA builds the multisampled-depth
variant instead, a TAA camera the variant with the mask blend: still one pipeline per session unless the camera
setup changes. The reactive mask adds no pipeline and no binding to the TAA resolve.

**Core size** (`examples/walker-template`, `we build web --release --opt`, wasm-opt 132, brotli; the template
uses neither `Weather` nor `Fire`, so this is what every game pays):

| | wasm after wasm-opt | **core brotli** |
|---|---|---|
| public main 35faffc | 19 091 447 | **4 102 307** |
| this branch | 19 297 006 | **4 141 806** |

+39 499 bytes of core (+0.96 %; 69.0 % of the 6 MB budget instead of 68.4 %), +206 KB of wasm before brotli. Both
built the same hour with the same tools into the same target dir; the branch build was of the commit before the
final one, which differs by one line of the facade.

**Device.** Not measured on a phone. The iPhone 11 was listed as available by `we devices`, but both launch attempts
(`we run --device iphone:<udid> --port 4360 --query 'frames=900&weather=rain'`) failed with WE-0303 (`devicectl`:
"A connection to this device could not be established", connection reset). So the cost on the A13, the look
through its TAA at its real frame rate, the 0.2 s pipeline estimate and the `effects: Medium` start of the
iphone-11 profile are all estimates from the Mac.

**Checks.** `weather.wgsl` validates with naga in both depth variants with no extra capabilities
(`weather::tests::shaders_validate`; the test also compares the size of the two uniform structs with the Rust
side and asserts a single texture binding); `taa.wgsl` still validates. Mac Safari: `errors: []` in the 11 runs
of the table and in the emulation run (and in every Chrome run).

## Look (Mac Chrome snapshots, 640 × 360, `spikes/weather/shots/`)
- `clear-fire.png`, `clear-camp.png`: reads as a camp fire: layered yellow-orange tongues with a hot base, sparks
  above, a grey-brown smoke column lit from below, stones and logs casting flickering shadows. From 8 m the
  flame is a small candle-like shape; the tongues are soft blobs rather than sharp licks.
- `rain-camp.png`, `rain-lake.png`, `rain-flashlight-forest.png`: streaks take the colour of the fire near it
  and of the moon elsewhere; in the flashlight cone they are bright white, which is the most convincing of the
  set. Rings on the lake are visible and read as rain on water, but they are perfect circles of similar size
  and the lake itself stays almost black; ground jets are barely visible at this size.
- `snow-forest.png`, `snow-camp.png`: reads as snowfall with a brightened, greyer fog; flakes are small round
  dots without motion blur, pinkish near the fire; nothing settles on the ground.
- `fog-forest.png`, `fog-camp.png`: trunks fade within ~15 m, the fire has a warm halo (the fog march scatters
  its light). Away from any light the fog is a flat blue-grey.
- `taa-snow-camp.png` / `taa-snow-noreact.png`, `taa-rain-camp.png`: the same through the iPhone profiles' TAA
  upscaler at 0.67 scale with and without the reactive mask: without it the flakes are nearly gone; with it
  they are there but softer and slightly blocky (reactive pixels are the bilinear current frame).

## Not done, not verified
- **No occlusion from above**: it rains and snows under roofs and dense trees. A top-down depth map would be a
  second pass and a second texture type; a per-cell "covered" bit in the ground grid is the cheap candidate.
- **No ground wetness, no snow cover.** Both change the material shaders of every surface (cluster draw and PBR):
  not attempted.
- **Flames and particles are not in reflections** (`Water`'s mirror camera, `Mirror`): only the fire's light is.
- Particles are lit, not shadowed: rain behind a tree still catches the fire's light.
- Splashes follow the 2 m height grid: on steep or rocky ground they can float or sink by a few centimetres, and
  they do not land on rocks, trunks or `Mesh3d` floors. Rings are drawn on `Water`, not on `Ocean`.
- The first frame that draws particles creates the pipeline: a one-time stall if the weather starts in the
  middle of the game (size in "Measured"); a game that knows it will rain can start with the weather on.
- `we report --profile` does not list `effects` among its substitutions.
- The reactive mask relies on every other pass leaving the main texture's alpha at 1. That holds for the
  engine's passes in the scenes snapshotted here; a custom transparent pass that writes alpha would become
  "reactive" (sharper, more aliased) while particles are drawn.
