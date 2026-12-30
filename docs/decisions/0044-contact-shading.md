# 0044. Contact shading from the depth we already have, glow without haze

Date: 2026-12-30. Status: accepted. Amends 0038 (`Look`).

## Question
The owner compared a frame of the coffee game with the picture they want. Two causes were in the engine: under a bright
sky a grey-gold haze lay on every dark place, and nothing was darker where things touch (sacks in a pile looked glued
together, crates floated). Fix both for every game, within the time an iPhone 11 has left.

## Decision
- **Haze**: Bevy's `Bloom::NATURAL` has no threshold and spreads widest of all: with `glow: 0.14` a seventh of every
  pixel is the blurred screen, sky included. `Look` gets `glow_from` (only brighter light glows; the glow is then added,
  not mixed in) and `glow_spread` (0.7 = whole screen, 0.2 = close to the lamp). `Look::golden()`, the preset for a
  bright sky, now uses 2.0 and 0.3. The other presets keep their picture.
- **Contact shading** (`we-light/src/contact.rs`, `Look { contact, contact_radius }`): screen-space ambient occlusion.
  - Reads the depth the main pass has stored. No prepass: Bevy's SSAO needs depth and normals first, a second pass over
    the geometry. The surface's slope comes from neighbouring depths.
  - Half size: 5/8/12 depth taps (the `effects` knob: low/medium/high; off = no pass), 16 rotations in a 4x4 tile, a 4x4
    box (4 filtered reads) that averages exactly one tile. No history: nothing trails behind moving things, and it works without TAA.
  - Multiplied in between the opaque and the transparent things, so glass, water, fog and glow stay clean.
  - What is brightly lit is darkened much less: in a gap the light of the sky is missing, not the sun's.
- Off in every preset (`contact: 0`): it costs GPU time, so a game asks for it. Off = no passes, no pipelines.
- `?glow= glowfrom= glowspread= contact= contactradius=` try values without a build.

## Limits
- It knows only what is on the screen: a thing behind the frame's edge or hidden behind another darkens nothing.
- "Brightly lit" is judged by the pixel's brightness, so white paint in the shade is darkened a little less.
- Steps of a pixel or two can show on the edge between two things that nearly touch, at strengths of 2 and more.
- One radius for the whole picture, no effect beyond 80 m; only the walker's camera, perspective only.

## Measured
Haze, the coffee game on Mac Safari, 640x360, brightness (0..255) of the darkest 2 % / 10 % of the picture, pose `lane`:

| glow | darkest 2 % | 10 % |
|---|---|---|
| none | 25 | 52 |
| 0.14 as before | 37 | 62 |
| 0.14, `glow_spread` 0.2 | 31 | 57 |
| 0.14, `glow_from` 2, `glow_spread` 0.3 | 25 | 53 |

Contact shading, the same game on an iPhone 11 (iOS Safari, release without wasm-opt, 662x1200, `gov=0&pace=half`, 600 frames,
radius 0.8, three runs each, alternating), GPU ms:

| | p50 | p95 |
|---|---|---|
| off | 20.1-20.3 | 23.4-24.7 |
| on, medium (the iPhone 11's own) | 22.7-22.8 | 25.2-25.7 |
| on, low | 22.0-22.6 | 25.5-25.7 |

Frame p50 / p95 is 33 / 38 ms in all of them. The first version read 16 texels to soften and 4 to lay (p50 22.3-23.7, p95 26.7-27.1);
now 4 reads between texels soften it and one lays it, except at edges.
At 60 frames a second the same comparison shows no difference (about 14 ms with and without, and also at another render
size): presumably the phone changes the GPU's clock with the load. A pose in the address switches to 60, so compare costs without one.
