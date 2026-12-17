# 0030. Cold load: which pipelines cost what, and two cuts (iPhone 11: 28.4 → 25.4 s)

Date: 2026-12-17. Status: accepted. Goal C3 (first frame <= 5 s) is **not met** on a cold shader cache and this
ADR does not get there; a warm load is 4.7 s (iPhone 11) / 6.3-7.9 s (iPhone 16e, iphone-15 profile).

## Tool
`?shaderdump=1` posts every shader module's WGSL to the run log; `pipeline_trace` entries now carry the entry points
(`ep`). `crates/we-compat/tests/pipeline_cost.rs` (ignored test, `WE_PIPE_RUN=<.we/runs/<id>.jsonl>`) parses each
module with naga and lists, per built pipeline, the texture types its entry points really reach, the cost ADR 0027's
model predicts for them (0.42 s per sampled type, 0.22 depth, 0.15 multisampled, per stage; the same text built
again = 5 ms) and the measured `probe_ms` (`?pipeprobe=1`). On a Mac, `?profile=iphone-11&emu=828x1792` builds the
same 41 pipelines as the phone.

## Measured (B2, release, cold = `?shadersalt=N`, `?pipeprobe=1`)
iPhone 11 (iphone-11 profile, phone warm from earlier runs): 41 pipelines, probe sum 24.0 s, scene-ready 27.9-28.4 s.
iPhone 16e (iphone-15 profile): 60 pipelines, probe sum 19.0 s, scene-ready 24.2 s: the A18 compiles each
pipeline ~1.6x faster and the richer profile builds 19 more.

| pipeline (iPhone 11) | probe ms | texture types used |
|---|---|---|
| `pbr_opaque_mesh_pipeline` x2 (StandardMaterial with fog; water extension) | 2208, 2191 | 2d, depth 2d array, depth cube array |
| `opaque_mesh_pipeline` (sky) | 1777 | 2d |
| `we_clusters_impostor` | 1608 | 2d, 2d array, depth 2d array |
| `we_clusters_draw` | 1206 | 2d array, depth 2d array |
| tonemapping | 1118 | 2d, 3d |
| `we_fog_march` / `we_fog_composite` | 1117 / 739 | depth 2d, depth 2d array / 2d, depth 2d |
| clustering count / Z slicing / populate (+2 more) | 1021 / 536 / 520 | none |
| `we_taa_resolve` / `we_taa_present` | 905 / 561 | 2d, depth 2d / 2d |
| bloom x3 | 585, 536, 508 | 2d |
| the other 22 | 0.2-0.8 s each | |

The model explains about half of it on the A13 (11.8 s predicted of 24.0 s): a pipeline with one 2D texture costs
0.5-0.8 s here, not 0.42, and compute pipelines without textures 0.5-1.0 s. It ranks correctly; do not use its
total. No single pipeline dominates: the mean is 0.59 s x 41.

## Changes
1. **Draw shaders without the tonemapping LUT fetch** for views that do not tonemap in the draw shader (HDR cameras,
   `Tonemapping::None` cameras): `draw_wgsl_nolut`, keyed by `DrawKey::{Main, Impostor}::lut`. One texture type less
   in `we_clusters_draw` / `we_clusters_impostor`. A first version keyed by the target format compiled *both* texts
   on the iphone-15 profile (HDR main camera + LDR reflection cameras: draw 864 + 725 ms, impostor 1330 + 1075 ms
   on the 16e); the key is now "uses the LUT". B2 snapshots (Mac Chrome, 3 poses) before/after: FLIP mean
   <= 0.0009 (run-to-run 0.004 on the animated lake).
2. **`cpu_light_clustering` in the device profile** (iphone-11: true): Bevy's CPU light clustering instead of the GPU
   one (five compute pipelines and a readback per view per frame). iPhone 11, 3 interleaved cold loads each, same
   build: scene-ready 23.3, 24.5, 28.0 -> 20.8, 23.6, 25.3 s; GPU p50 / p95 16.7 / 21.5 -> 15.7 / 19.5 ms; CPU
   p50 8-9 -> 9 ms. `?gpucluster=0|1` overrides. Not measured with many lights (B2 has a flashlight and a few
   point lights) nor on other devices, so only this profile turns it on.

## Result: main `c774907` vs this branch, iPhone 11, 4 interleaved pairs (30 s pauses, `frames=1200`)
| | scene-ready, cold, s | frame p50 / p95 ms | GPU p50 / p95 ms | GPU memory peak MB |
|---|---|---|---|---|
| main | 23.8, 28.3, 28.4, 28.6 | 19-20 / 26-27 | 16.9-17.5 / 20.2-21.2 | 259-274 |
| branch (ADR 0029 + this) | 25.8, 25.5, 25.4, 25.4 | 18 / 25 | 15.6-16.1 / 19.8-19.9 | 252-255 |

The first main load ran on the coolest phone (it followed a 10-minute build); from the second pair on the branch is
3.0 s faster. `errors: []` in all eight. Cold load time drifts with the phone's temperature by several seconds
(the series in change 2 went 23 -> 28 s for the same build), so single loads are not comparable.

## Not done
- `?hiz=0` on top of CPU clustering: 20.1, 23.5, 21.1 s against 20.8, 23.6, 25.3 s (interleaved): too noisy to call;
  HiZ `Auto` builds `select_late`, `we_clusters_hiz_down`, `we_clusters_hiz_reduce` (1.5-1.7 s of probes) at start.
- The iphone-15 profile builds a second StandardMaterial variant without fog (a camera without `DistanceFog`,
  1.1-1.5 s on the 16e): giving every camera the same fog component would drop it. Not tried.
- Bloom + its HDR tonemapping pass are 4 pipelines, ~2.7 s on the iPhone 11: a look decision, not taken here.
- The sky is 1.8 s for one 2D texture: it is a Bevy `Material` on the full mesh-view layout.
- Getting to 5 s cold needs something else than trimming (20 s of compile to remove): fewer passes at start with
  the rest compiled later costs frames (WebKit compiles serially in the GPU process, ADR 0027).
