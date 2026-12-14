# 0021. iPhone 11 at 30 fps: overlapped CPU/GPU frames, lean TAA, cheaper shadows

Date: 2026-12-14. Status: accepted. Branch `wk11-fps` (off main bbaf880). Measured on iPhone 11 (iOS 27.2.1 Safari,
Wi-Fi, port 4360) with benchmark B (`bench/walker/we`, Nightwalk). Raw notes and every run:
`docs/device-runs/2026-12-14-wk11-iphone-fps.md`.

## Goal and result
ROADMAP Ц2 on the lower-bound device: B as a player gets it (`we run --device iphone --query
'profile=iphone-11&frames=1800'`) must reach frame p95 ≤ 33.3 ms, with no frame over 100 ms after scene-ready,
and the picture must not get obviously worse.

| B, player view (governor on), release | frame p50 / p95 / max | GPU p50 / p95 | frames > 100 ms after ready | settles at |
|---|---|---|---|---|
| main bbaf880 (2 runs) | 34 / 46 / 56 · 32 / 41 / 52 | 26.2 / 34.5 · 22.6 / 26.7 | 0 · 0 | last rung: res 0.5, LOD 8 px, shadow 512, fog off (MSAA 4× locked in run 1) |
| this branch (2 tours) | **18 / 24 / 37 · 18 / 25 / 38** | 15.6 / 18.5 · 15.6 / 18.4 | 0 · 0 | rung 1–2 of 7: res 0.67–0.6, LOD 4 px, shadow 1024, 1 cascade, fog low, reflections low, lean TAA |
| this branch, 5 min (16 000 frames) | **17 / 25 / 40** | 13.9 / 18.3 | 0 | rung 4: res 0.55, LOD 4, shadow 512; GPU memory live 369 MB, peak 476; errors 0 |

Image: `we snapshot` on the phone, 7 poses, against a max-quality reference (res 1, LOD 1 px, 2048 shadows,
2 cascades, MSAA 4): main at the knobs its player view settles at — mean FLIP 0.091; this branch at its settled
knobs, against the same reference with its fog (low) — **0.066**. Main vs this branch directly: 0.116, most of it the
volumetric fog the branch keeps and main had dropped (fog alone, max vs max + fog low: 0.086). By eye: fog and the
flashlight's reflection under it, no sparkling aliasing on water and needles; the distant cabin is softer than at
full resolution (TAA at 0.6).

## 1. What serialized CPU and GPU: per-frame timestamp queries
The new `frame_pipeline` probe in `we run` records per frame the rAF timestamp, the callback start/end, the last
`queue.submit` and when that work completed (`onSubmittedWorkDone`). On main, every frame:
callback 9 ms → GPU 18 ms after the submit → the next rAF **0 ms** after the GPU finished (`done_to_next_raf` p50 0,
`overlap_share` 0.1). WebKit did not start frame n+1 before frame n's GPU work was done.

What it was not:
- Bevy's pipelining (wasm has one thread; see §2) — it explains only the CPU before the submit;
- the browser in general: running the frame in a task after the rendering update (`?raf=task`) only moved the
  wait — the rendering update itself then blocked the main thread ~24 ms (and two engine updates landed on one
  canvas texture);
- the end-of-frame timer pass that loads+stores the swapchain texture (`?gpuend=compute`: same 23/27 ms);
- the cluster runtime's own timestamps and stats readback (still on in all the runs below).

What it was: the frame timer's timestamp queries and their per-frame resolve/map (`gpu_timing.rs`). With
`?gputime=0` the same scene at the same rung went from 23 / 26 to **18 / 20 ms**, `overlap_share` 0.09 → 1.0.
Now the timer brackets only every N-th frame (`GpuTimingEvery`, profile field `gpu_timing_every`, `?gpuevery=N`):

| B, `gov=0&level=5` (final rung), web-fast | frame p50 / p95 / max | overlap share |
|---|---|---|
| timed every frame | 23 / 27 / 43 | 0.11 |
| every 4th | 18 / 25 / 37 | 0.77 |
| every 8th (iPhone profiles) | 18 / 25 / 33 | 0.88 |
| every 16th | 18 / 24 / 31 | 0.94 |
| no timestamps (`gputime=0`, release) | 18 / 20 / 34 | 1.0 |

The timed frame is still serial, so p95 keeps ~5 ms of it; 8 keeps ~7 GPU samples per second for the governor
(sample-and-hold between them). Mac profiles keep every frame.

## 2. Pipelined rendering on one thread (`crates/we/src/pipelined.rs`)
Even with the serialization above, only the CPU work *before* `queue.submit` needs to precede the GPU. Bevy's
`PipelinedRenderingPlugin` needs a render thread. `DeferredRenderPlugin` does the same in one thread: `cleanup`
takes the `RenderApp` sub-app into a main-world non-send resource, a sub-app's extract function extracts into it,
and an exclusive system at the very start of `First` runs the render world on what the previous update extracted.
One `App::update` = render frame n (prepare, encode, submit) → main world of n+1 → extract n+1. The submit moves
from ~9 ms to ~4 ms into the callback; game logic and extraction overlap the GPU. One frame more of latency
(the same as Bevy's pipelined rendering natively). Default on wasm, `?pipelined=0` for Bevy's order.

| B, `gov=0&level=12&upscale=off&passes=1`, web-fast | frame p50 / p95 |
|---|---|
| serial (`pipelined=0`; 3 runs) | 27 / 31 · 27 / 37 · 27 / 32 |
| pipelined | 22 / 26 |
| final rung, release: `pipelined=0` / `1` | 27 / 30 → 23 / 26 |

Snapshots (7/7 poses on the phone) and the reports work unchanged.

## 3. TAA: the resolve was 8 ms; lean resolve 1.3 ms
On A13 at 828×1792 output the TAA post pass cost 10 ms (Mac Safari: ~1 ms). Variants (`?taav=`, `?taap=`), same
rung 12, `cam0.post` (3D post + resolve):

| resolve | post ms | GPU p50 |
|---|---|---|
| no TAA (bilinear sprite) | 1.8 | 16.5 |
| full (3×3 variance clip, depth gather, 2 matrix products, Catmull-Rom history 5 taps) | 10.1 | 22.6 |
| **lean** (5-tap cross min/max, 1 depth load, 1 matrix, bilinear history) | 3.1–3.5 | 17.5–18.3 |
| lean + Catmull-Rom history | 4.2 | 18.9 |
| copy (nearest sample only, cost floor) | 2.05 | 16.9 |
| present without sharpen (`taap=1`) | −0.3 | |

The cost was the texture work of the full resolve (19 texel fetches per output pixel at full resolution), not the
pass itself (copy = +0.25 ms). Lean is the default on iPhone profiles (`taa_lean: true`); others keep the full
resolve. With TAA, MSAA is off: on main the iphone-11 profile (`upscale: Off`, `msaa: 4`) had MSAA 4× **locked for
the session** by the loading veil in one of two runs (34/46 ms).

## 4. Shadows
- **Spot (flashlight) far plane = the light's range.** Bevy's spot shadow projection has an infinite far plane, so
  every cluster caster in the cone out to the horizon was drawn into the flashlight map each frame. A caster
  farther than the range cannot shadow anything the light reaches. Rung 12: shadow triangles 611 k → 93 k per
  frame, `cam0.pre` 7.2 → 1.5 ms, GPU 19.3 → 16.5 ms (no visible change: those casters were outside the lit cone).
  (Caching static casters for the flashlight was not done: its matrix changes every frame the player moves.)
- **Refit cascades are re-cached at once.** A stable cascade that moved was drawn Direct (all casters) on the
  frame it moved and then drawn again into the cache on the next frame (Rebuild): two consecutive full shadow
  draws per refit. Now a directional cascade that was stable the frame before goes straight to Rebuild; views that
  change on consecutive frames (the flashlight) stay Direct. Rung 8: shadow-pass p95 17 → 4.4 ms, GPU p95
  31.7 → 22.2 ms, frame 28 / 40 → 28 / 34.

## 5. The 105–153 ms frame after scene-ready
Two causes, both now behind the loading veil:
- impostor atlases (PNG): decoded, box-filtered into mips on the CPU and uploaded whenever they arrived — after the
  `.wecl` meshes scene-ready waited for. Scene-ready now also waits for `ImpostorAtlases::pending() == 0`, and
  `build_atlas_mips` handles one image per frame;
- the tour teleported the camera from the walker spawn to its first pose on the first ready frame (new cluster cuts,
  shadow cache fills). The tour now stands at its first pose while loading.

Before (pipelining + lean TAA, atlas fix not yet in): 2 frames of 107/120 ms (CPU 27/67 ms) right after ready.
After: 0 frames over 100 ms in every run since (13 tours and fixed-rung runs, two 5-minute runs), max 31–56 ms.

## 6. Governor and the iphone-11 profile
- `start`: res 0.67, LOD 3 px, shadow 1024, 1 cascade, fog low, reflections low, `upscale: Taa` (lean), MSAA 1
  (was 0.75 / LOD 2 / 2 cascades / fog medium / reflections medium / MSAA 4 / upscale off);
- `ladder`: LOD 4, 0.6, 0.55, shadow 512, fog off, 0.5, LOD 8 (7 rungs, was 13);
- `gpu_budget_ms` 26 (was 28): the timed frames are serial (CPU before submit ~4 ms + GPU), and the frame budget is
  33.3;
- `gpu_timing_every: Some(8)` (also iphone-15 / iphone-16e, with `taa_lean: true`; those two phones are not
  measured).
From the old start the governor needed 12 steps (and each step re-allocates targets or re-caches shadows: the
descent itself was the frame p95). Now it settles 1–4 rungs down (res 0.67–0.55, LOD 4 px, fog low kept).

## 7. CPU (render world)
`cpu_render_split_ms` (new): views+specialize 1, prepare 2, graph encoding + submit 1 ms (p50); main world 2,
extraction ~2. With §1 and §2 the CPU (9 ms) runs under the GPU (16–18 ms) on untimed frames, so it no longer
adds to the frame; nothing was cut.

## Other games on the final build
Final release builds, `frames=1800`, governor on unless stated:

| game | query | frame p50 / p95 / max | GPU p50 / p95 | rung | >100 ms |
|---|---|---|---|---|---|
| walker-template (2 tours) | `profile=iphone-11` | 21 / 27 / 34 · 21 / 27 / 39 | 16.3 / 20.6 · 17.2 / 21.1 | 0 of 7 (start kept) | 0 · 0 |
| walker-template, main (wk10 doc) | `profile=iphone-11` | 36 / 43 | 21.2 / 24.4 | 13 of 13 | 0 |
| spikes/ocean | default (auto profile = iphone-15: 0.67, lean TAA) | 17 / 21 / 26 | 15.0 / 15.5 | 0 | 0 |
| spikes/ocean | `gov=0&ocean=medium` | 17 / 21 / 30 | 14.8 / 15.5 | 0 | 0 |
| spikes/ocean | `profile=iphone-11` | 17 / 19 / 23 | 12.5 / 13.1 | 0 of 7 | 0 |

The ocean was never measured on a phone before (ADR 0019 had an estimate); it runs at the 60 Hz cap minus a little
(overlap share 0.75).

## Not done / open
- The flashlight map is still redrawn every frame while moving (now ~70–90 k triangles).
- Timestamp sampling costs one serial frame in 8; a GPU-time source without timestamps (e.g. `onSubmittedWorkDone`
  deltas on untimed frames) was not tried.
- iphone-15 / iphone-16e got `taa_lean` and `gpu_timing_every: 8` without a device run.
- Two of ~45 phone runs died while loading with `getMappedRange` 0 bytes (WE-0008, GPU live ~275 MB): one before
  pipelining existed, one after; known iOS behaviour (ADR 0020), not new here.
