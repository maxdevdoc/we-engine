# 0016. iPhone stalls: pipeline-changing knobs, MSAA at the loading veil, frame counters

Date: 2026-12-13. Status: accepted (week 10). Branch `wk10-iphone`. Measured on iPhone 11 (iOS 27.2.1 Safari,
`profile=iphone-11`, port 4360) with benchmark B (`bench/walker/we`, Nightwalk) and `examples/walker-template`.
Raw notes: `docs/device-runs/2026-12-13-wk10-iphone.md`.

## 1. The 6.4 s frozen frame was `fog → off`, not MSAA
`we run` now names every knob change of every governor decision on the page clock (`governor.log`), and every
frame over 100 ms after scene-ready is listed in `ready_hitches[]` with:
- the decisions of the frame before it;
- pipelines added to Bevy's cache in it, pipelines created by the page and the ms spent creating them;
- GPU live MB.

On main (3ff93a5) both games stall at the same decision:

| run (main 3ff93a5) | hitch | decision of the frame before |
|---|---|---|
| B tour | 6397 ms (CPU 5971) | `down 10→11: fog "low"→"off"` |
| walker-template tour | 4857 ms (CPU 4560) | `down 10→11: fog "low"→"off"` |

The MSAA lock (ADR 0014) was taken earlier, in warm-up. Fog `Off` removed `DistanceFog` from the camera. That flips
`MeshPipelineKey::DISTANCE_FOG` and recompiles every mesh pipeline, which WebKit does synchronously.

Fixes:
- **Fog:** `DistanceFog` stays on at every fog quality. `Off` drops only the volumetric part (`NightFog` /
  `VolumetricFog`), which is a separate pass, so no pipeline key changes. Distance fog costs a few ALU ops per pixel.
- **MSAA at the loading veil:** the MSAA decision moved from "warm-up after scene-ready" to *before* scene-ready
  (`report::track_ready`). If the governor already found the scene heavy while loading (≥ 3 rungs down or GPU p95
  over budget), MSAA drops to the profile minimum there and `scene-ready` waits until the rebuild is done (10 frames,
  nothing compiling). Otherwise MSAA is frozen as it is. No MSAA switch can happen after scene-ready.
- **MSAA on iPhone profiles:** this branch first started `iphone-11` at 1×. After merging main 33e0fb8 the iPhone
  profiles start with `upscale: Taa`, which forces MSAA off, so the profile keeps main's `msaa: 4` (it only applies
  with `upscale=off`). Either way, the veil is the guard.

Remaining pipeline-changing knobs:
- Reflections (water planar ↔ sky, mirror cameras): the variants are compiled at start (Medium), so later
  switches reuse the cache. `ready_hitches` would show it if one did not.
- Shadow cascades, shadow map size and resolution change uniforms or re-allocate textures. They do not change
  pipelines.

| iPhone 11, tour `profile=iphone-11&frames=1800` | frame p50 / p95 | worst stall after scene-ready |
|---|---|---|
| B, main 3ff93a5 (2 runs) | 40 / 46–47 ms | **6397 / 6623 ms** (+ 1.5 s) |
| B, this branch before the merge | 36 / 41 ms | 50 ms |
| B, this branch after merging main (TAA default), 2 runs + 5 min | 40 / 49 ms | 70 ms; once 105 / 153 ms on the first frame after ready (no decision, no compile) |
| template, main 3ff93a5 | 31 / 40 ms | **4857 ms** |
| template, this branch after the merge (tour + 5 min) | 36 / 43 ms | 71–80 ms (0 frames > 100 ms) |

## 2. `we snapshot` on iPhone: present something to the canvas
On main, B passed 7/7 poses. The walker-template failed on its first pose in 3 of 3 runs:
- `RangeError: Length out of range of buffer`, then Bevy's clustering `getMappedRange failed`, then device lost;
- at 640×360 and at 320×180;
- with and without the reaper.

The new `mapped-range-short` stage reported the buffer: unlabeled STORAGE|COPY_DST, `mappedAtCreation`, 13 280 B,
`mapState: "mapped"`, not destroyed, with 185 MB of GPU memory live. So it was neither memory nor the reaper. iOS
Safari stopped backing new mapped-at-creation buffers a few seconds after scene-ready.

What snapshot mode did differently: its camera rendered only into the offscreen capture image, and nothing was ever
presented to the canvas. The capture is now drawn letterboxed on the canvas every frame (a 2D camera and a sprite).
- Before: 0 of 3 template runs.
- After: the template passed 4 of 4 captured poses, then 5 of 5. B passed 7 of 7 (before and after the merge).

One run lost its last pose when Safari restored five crashed tabs from earlier runs at once.

The page bridge now reports such failures precisely:
- `mapped-range-short`: label, size, usage, `mapState`, who destroyed the buffer, GPU MB;
- `page-error`: the JS stack;
- `console-warn`: Bevy warnings, such as clustering buffer resizes.

`?gpucluster=0` switches Bevy to CPU light clustering for A/B. It did not fix this crash.

## 3. First frame: download, not `requestDevice`
New startup beacons: `main` (Rust starts; carries the wasm resource timing), `adapter-engine` (the engine's own
`requestAdapter`) and `request_ms` on `device`. `we run` returns `startup {wasm_download_ms, wasm_compile_ms,
app_build_ms, adapter_ms, device_request_ms, to_first_frame_ms}`.

On iPhone 11 (B, 4.0 MB br wasm, Wi-Fi):
- wasm download: 1.2–1.4 s;
- download end → Rust `main` (streaming compile + instantiate): 70 ms;
- app build: 340 ms;
- `requestAdapter`: 70 ms;
- `requestDevice`: **1–2 ms** (Bevy requests all adapter limits/features; that costs nothing);
- device → first frame: 120 ms.

First frame 2.0–2.2 s, the same as main 3ff93a5 (2.2 s). The earlier "adapter → device 2–5 s" was the wasm
download plus the app build. The old beacons hid this: `adapter` comes from the page's own probe, and `device`
fires only after the wasm has run. Variance between runs is the Wi-Fi download. Nothing to fix in the device
request.

## 4. Exact draw calls and GPU memory in `we run`
- The page bridge wraps `GPURenderPassEncoder.draw/drawIndexed/drawIndirect/drawIndexedIndirect`,
  `beginRenderPass`, compute dispatches and `create{Render,Compute}Pipeline`.
- Counters are summed per frame by the rAF timestamp. The texture reaper's own rAF tick runs after the engine's
  callback; it used to overwrite per-callback values, and `cpu_ms` fell back to the phase sum because the tick
  measured 0 ms.
- `draw_calls {p50, p95, max, passes_p50, dispatches_p50}`; `scene.draw_calls` is now the counted p50 (the old
  estimate stays as `scene.draw_calls_estimate`).
- B on iPhone 11: **111 draws** (estimate 78), 33 render passes and 222 compute dispatches per frame. The count
  covers every pass: shadows, reflection, fog, bloom chain, upscale.
- `gpu_memory_mb {live, peak, buffers, textures, buffer_count, texture_count}` counts the bytes of live
  `GPUBuffer` / `GPUTexture` objects. A byte is freed on `destroy()` or when the JS GC collects the wrapper
  (`FinalizationRegistry`). B on iPhone 11: live 404 MB, peak 542 MB.

## 5. CPU: cluster bind groups cached
`prepare_clusters` built five bind groups and four texture views per batch per view every frame. These are now
rebuilt only when a bound resource changes (key = ids of the buffers and textures). Each instance's inverse matrix
is computed once at extraction instead of once per view.

On iPhone 11, B tour:
- `cluster_prepare` p50: 4 → 2 ms (1 ms after the merge);
- render world: 9 → 6 ms;
- CPU per frame: 12–13 → 10 ms.

## 6. Reaper: buffers only as per-frame scratch
Chrome failed 2 of 75 runs with planar water: `[Buffer (unlabeled)] used in submit while destroyed`. A buffer is now
reaped only if it was used in the frame it was created (or the next) and never bound into a later bind group. The
reaper stops tracking any other buffer, and every unlabeled render target, so its `Map` no longer keeps them from the
GC. Mac Chrome, template with water: 9 runs, no errors, GPU memory flat. Two failures in 75 runs cannot be
confirmed gone in 9 runs.

## Also
`devicectl` CoreDeviceError 10004 ("process identifier could not be determined") is retried up to 3 times. It
happened in about half of the launches right after a run closed its tab.
