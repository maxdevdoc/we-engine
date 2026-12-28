# 0042. A livelier sea: baked small waves, foam that stays, lamps, boats

Date: 2026-12-28. Status: accepted. Amends 0019 (detail waves, foam, spray).

## Question
Next to a storm scene the owner liked (a tug in a night storm), our sea looked like moving plastic: up to 12 cosine
waves per pixel repeat as a "plaid", foam vanishes with its crest, lamps do not show on the water, a boat floats only in
the demo's own code. Make it livelier without losing frames on an iPhone 11, with a strength a game can set.

## Decision
- **Small waves are a baked loop** (`crates/we-light/src/chop.rs`): a wind-sea spectrum summed by inverse FFT on the CPU
  when the first sea or sky appears, 48 frames of 128² (slope x/z, height, crest folding), 6 s, RGBA8 with mips, 4 MB. The shader
  reads it at three patch sizes (each 0.29 of the last, turned a little, faster by the square root of the size ratio, which
  is the deep-water dispersion law). What a pixel cannot carry widens the glitter lobe, as before. The largest patch also
  moves the vertices near the camera.
  - Not a live compute FFT (several passes a frame on a phone whose GPU has no time to spare) and not more cosines.
- **Foam stays**: a vertex knows its rest position, and big waves are a formula, so the shader asks how squeezed that water
  was at up to 4 earlier moments. No history texture, nothing to reset when the camera jumps. Small crests break too.
- **Lamps**: the strongest 8 point/spot lights near the camera glitter on the water and light foam and spray.
- **Spray** gains droplets thrown off breaking crests; the mist is thinner and gone before the grid's edge.
- **`Floats`**: a boat component. Height, pitch and roll follow the big waves through damped springs; it foams at the
  hull and leaves a wake (drawn as foam from its position, heading and speed: a turning boat's wake turns with it).
- **Strength**: `OceanWaves::Harbour` (knee-high waves at a quay), `Ocean { height, chop, foam, foam_trail, spray }`.
- Quality: high 3 patches / 4 moments / 8 lamps / 6 droplets a cell; medium 3/3/4/4; low 2/2/2/0.

## Limits
- `height_at` and `Floats` know the big waves only, not the baked small ones.
- The sea does not mirror scene objects (use `Water` for a still pool) and lamps cast no shadows on it.
- Boats do not push each other or the water: the wake is foam, not waves.

## Measured
iPhone 11, iOS Safari, release without wasm-opt, 555x1005, `spikes/ocean`, `preset=storm&gov=0&pace=full`, 1500 frames, one run each unless
noted. GPU p50 / p95 in ms; the frame p50 is 17 ms in every run.

| quality | before | after | frame p95 before / after |
|---|---|---|---|
| high | 14.8 / 15.8 | 14.5 / 17.7 | 21 / 21 |
| medium | 12.1 / 13.3 | 14.2 / 15.2 | 18 / 20 |
| low (the iPhone 11's own; two runs each) | 9.4 / 10.1 | 10.7 / 11.6 | 18 / 18 |

Without the sea the same view takes 7.1 (900 frames): at low the sea went from about 2.3 to 3.6 ms. Of that, two patches of small waves and
the foam look-back together are about 1.2 ms (`oceandetail=0&oceantrail=0`: 9.6 against 10.8). Presets `night` and
`harbour` with 2 lamps at low: 12.1 and 12.3 ms (these scenes also hold a boat and lamps). Baking the loop takes 40 ms in a debug build on the M1.
Safari on the Mac runs all three quality levels without errors.
