# 0045. A glow that does not blink under temporal smoothing

Date: 2026-12-31. Status: accepted.

## Question
On a phone soft patches of light blinked on a house in the evening sun, though nothing moved. Where they come from, and
how to stop them.

## Finding
Temporal smoothing (`upscale: taa`, every iPhone profile) moves the camera by parts of a pixel, 8 positions in turn. The
low sun lights edges of shutters thinner than a pixel: such a glint is in the picture in some positions and missing in
others. Bevy's bloom takes one trembling frame, so the glow around the glint comes and goes with it, and it is too wide
and soft for the smoothing (after the bloom) to recognise as an outlier.

Mac Chrome, a still view of a game, 390x844 at 2x, scale 0.8, 24 frames; 4 px blocks of the house whose brightness
swings by more than 6 / 24 of 255:

| | > 6 | > 24 |
|---|---|---|
| Bevy's bloom | 598 | 220 |
| no trembling (`up:off`) | 3 | 0 |
| no threshold (`glowfrom=0`) | 749 | 242 |
| no glow at all | 405 | 66 |
| this decision | 342 | 30 |
| this decision, lean resolve (`taav=1`, as on phones) | 267 | 7 |

What is left is the thin edges themselves, not patches of light.

## Decision
An own glow pass (`crates/we-light/src/glow.rs`, `glow.wgsl`), after Bevy's: same levels, weights, threshold and settings
(`Glow(Bloom)`). While the camera trembles, the first level is a mean over the frames (0.12 of the new one), moved along
with the camera by the depth of the main pass. That level is 256 pixels high on a phone (512 on a desktop). A cut (more
than 2 m or about 37 degrees in one frame) starts the mean anew. Without trembling nothing is kept.

`we::Look` uses it. A game that puts `Bloom` on a camera itself still gets Bevy's pass.

## Cost
iPhone 11, the coffee game, 30 fps, scale 0.8, 3 runs each, GPU ms: before p50 21.7-22.0, p95 23.8-25.7; after p50
21.6-22.0, p95 24.8-25.6: no difference beyond the noise.

## Consequences
- The glow of a light that moves by itself or is switched trails by about 8 frames.
- Glints thinner than a pixel have a faint steady glow in place of a blinking one.
