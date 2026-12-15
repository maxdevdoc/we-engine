# 0027. iPhone 11 after the B2 review: what WebKit compiles, and a GPU time that does not follow the load

Date: 2026-12-15. Status: accepted. Branch `wk13-phone` (off main
3788ca5, main e180692 merged in). Follow-up to the B2 review on the phone
([device run](../device-runs/2026-12-15-b2-iphone11.md), "Not verified").

## Question
The review found that scene-ready on iPhone 11 is not a download time: 5-45 s with no network limit, frames of
2.6-8.9 s when pipelines were built after the veil, and nobody knew which pipelines or why. The branch already had
(from the WIP commit, unverified): the scene-ready gate (`ReadyGate`), the pipeline trace in the report, lazy
pipelines (`?lazypipes=0` turns them off) and the loading veil. This ADR is the measurement of all that on the
phone and what was changed after it (first part), then the review's other open points: resolution rungs that buy
nothing, the lamp's shadow, the ADR 0026 checks (second part).

## What was measured
iPhone 11, Safari, Wi-Fi to the dev Mac, B2 (`bench/walker/we2`), `we build web --release --no-opt`,
`profile=iphone-11&tour=0`, governor on. Loads were started by a page on the phone that takes its run list from the
Mac, so series alternate builds without anyone touching the phone. "Compile" = `pipeline_trace.gpu_ms`: the time
WebKit's GPU process spent building pipelines, summed. A **cold** load is one with `?shadersalt=N` (new in this
branch, measurement only): a no-op statement with the number N in every entry point, so no shader matches what the
browser's on-disk shader cache holds. Builds: `9b177e` = the branch as it was (WIP + main), `208a01` = + camera
start + fresh modules, `c2ca3e` = + canonical declaration order (the committed state).

**Where a cold load goes** (`9b177e`, 8 cold loads): compile 24.5-27.0 s, scene-ready 28.0-31.8 s, of which
download and everything else is ~3.5 s. 42 pipelines are built, each 0.24-1.9 s
(`?pipeprobe=1`, one load, ms): `pbr_opaque_mesh_pipeline` 1856 + 1863, `we_clusters_draw` 1181 + 1200 + 1153,
`opaque_mesh_pipeline` (sky) 1714 + 1368, `we_clusters_impostor` 1535, tonemapping 952, `we_fog_march` 926, the two
light-clustering pipelines 807 + 803, `we_taa_resolve` 753, ... down to 239 for a 1 KB blit. The same build warm:
compile 0.20-0.27 s, scene-ready 3.4-4.2 s (11 of 12 loads).

**Lazy pipelines are worth 18-20 s of a cold load.** With `lazypipes=0` all 69 declared pipelines are built:
compile 44.3 s, scene-ready 49.7 s (one load); lazy: 42 built, 24.5-27.0 s. Bevy and the engine declare 27 pipelines
this game never draws with (atmosphere LUTs, SSAO, mip generation, sprites, ...).

**The premature scene-ready of the review did not reproduce**, on either build: 4 loads of main (`0336ad`) and 8 of
the branch interleaved, then 40 more of the branch: scene-ready always after the scene, longest frame after it
48-86 ms, none over 100 ms. So the gate is verified only as "does no harm" (and by its replay test); the race it
closes needs conditions that did not occur today.

**What makes one pipeline slow** (synthetic pages on the phone, cold, ms per pipeline, 3-4 repeats each):

| shader | ms |
|---|---|
| no texture (also: uniform, storage buffer, 200 unused functions, MSAA 4x, blend, other formats) | 12-28 |
| uses one `texture_2d<f32>` in any way (`textureSample*`, `textureLoad`, `textureDimensions`; also cube, array, `u32`, storage texture; fragment or compute) | 402-436 |
| uses a depth texture (compare or load) | 223-230 |
| uses a multisampled texture | 144-149 |
| `texture_2d` of `f32`, `u32` and `i32` | 1173-1184 |
| 8 texture types, all used | 2455-2476 |
| the same 8 declared, none used / used only in a function no entry point reaches | 17-18 / 27 |
| vertex and fragment in two modules, both using a `texture_2d` | 806-849 |
| 8 such pipelines created with `createRenderPipelineAsync` vs one after another | 392-394 vs 386-411 in all |

So the cost is Metal's compiler in WebKit's GPU process, per *texture type used* by a stage (~0.42 s each on A13),
not WGSL size, not the state, and unused bindings are free. Pipelines are compiled strictly one after another:
async creation does not make it parallel. The engine's big shaders use many texture types (PBR: 2D, depth array,
cube, 3D, ...), hence 1-2 s each.

**Second pipeline from a module that already built one.** On the synthetic page a second pipeline from the same
module with another depth state, cull mode, target format or label is free (0-2 ms), another fragment entry point
costs the full price. In the engine it was not free: the three `we_clusters_draw` variants (same module, same entry
points, only cull mode / depth compare differ) cost 1.15-1.2 s each. Giving each later pipeline its own new
`GPUShaderModule` made from the same text brought them to 5-6 ms (one cold load: 1124, then 5, 6, 5 ms). Why the
engine's module behaves differently from the synthetic one was not found (the module is 78 KB with 8 entry points;
the synthetic ones are small).

**The same build did not always hit the warm cache.** After the two fixes below, 6 of 10 warm loads still spent
1.5-4.9 s on `pbr_opaque_mesh_pipeline` / `pbr_prepass_pipeline` (`208a01`; `9b177e` earlier that day: 1 of 12).
Cause: 8 of the 51 shader modules had a different text in each page load (hashed on the Mac in 3 loads: 2-3
distinct texts per module): the same lines in another order. Bevy composes a shader from its imports in an order
that follows hash-map iteration with a random seed. A shader cache keyed by text holds one of the orders.

## Decision

1. **Each shader module builds one pipeline; a later pipeline gets its own copy** (page script,
   `crates/we/src/web.rs`; WebKit only, `?freshmods=0` turns it off). `createShaderModule` remembers the descriptor;
   when a pipeline is built from a module that has built one before, the module is created again from the same
   WGSL and the pipeline uses the copy. `pipeline_trace.module_copies` counts them (B2: 25).
2. **The walker's camera renders from the third frame of its life** (`walker::start_walker_camera`). It was spawned
   bare (4x MSAA, no HDR, the window as target) and got its real configuration during the next frame, so frame 2
   built a sky pipeline at 4x MSAA into an sRGB target that no later frame used: 1.7-2.2 s cold. Pipelines 42 → 41,
   declared 69 → 65.
3. **Module-scope declarations are put in a canonical order** (`we_compat::canonical_order`, run by
   `process_wgsl` after the WE-0002 fix on every shader the page creates). A declaration comes after everything it
   mentions; among those that may come next, the one whose text sorts first is taken; directives stay first. The
   order depends only on the declarations, so every load produces the same text. Sources with comments between
   declarations (hand-written, their text does not vary) and anything the splitter does not understand are left as
   they are. Report: `wgsl_compat.shaders_reordered` (B2: 39 of 51), `pipeline_trace.wgsl_hash` (a hash over all
   module texts: equal between two loads = the cache can serve every shader) and `h` per module.
4. `ReadyGate`, the pipeline trace, lazy pipelines and the veil stay as the WIP commit had them.

## Result (iPhone 11, B2, interleaved series)

| | before (`9b177e`) | after (`c2ca3e`) |
|---|---|---|
| cold: compile | 27.0, 25.2, 26.4 s | 22.6, 20.6, 20.9 s |
| cold: scene-ready | 31.8, 29.3, 29.8 s | 26.0, 24.9, 24.3 s |
| warm: compile | 0.20-0.27 s, or 1.7 s when the PBR order differs (1 of 12; 6 of 10 on `208a01`) | 0.23-0.29 s (8 of 8) |
| warm: scene-ready | 3.4-4.2 s (5.3 s with the rebuild) | 3.5-3.9 s in 5 loads; 5.4, 7.5, 7.9 s in 3 where the first frame itself came 1.5-3.7 s late (network or page start, compile was 0.24-0.29 s) |
| pipelines built / declared | 42 / 69 | 41 / 65 |
| longest frame after scene-ready, frames > 100 ms | 48-86 ms, 0 | 50-80 ms, 0 |
| GPU memory live: at scene-ready / when detailed / peak, MB (28 loads before incl. 4 of main, 24 after incl. `208a01`) | 358-362 / 262-288 / 361-420 | 142-146 / 205-235 / 219-259 |

- **GPU memory** is 215 MB lower at scene-ready and 140-160 MB lower at the peak from `208a01` on. Of that build's
  two changes the camera start is the one that can do it (its bare first frames rendered at the window's size with
  4x MSAA before the scaled target existed); the two were not measured apart. The review's two loads that died in
  `getMappedRange` were at ~276 MB live.

- `wgsl_hash` was the same (`c6f7e42d`) in 9 loads on the phone, 4 in Mac Chrome and 2 in Mac Safari.
- The first load of a new build recompiles what changed (12.4 s for `c2ca3e`, whose 39 reordered modules were all
  new to the cache). Every engine update is a partly cold load for the player.
- Mac Chrome: scene-ready 3.2-3.8 s, `errors: []`; Mac Safari 26 with the fresh-module rule and the reordered
  shaders: 2 loads, no errors, compile 0.24 s, no frame over 100 ms after scene-ready.
- Checks: `canonical_order` tests (4 shuffles of one module → one text, naga-valid, idempotent; directives;
  comments; inputs left alone), and an ignored test that takes real shader dumps of two page loads
  (`WE_COMPAT_DUMPS`): run once on the 8 varying B2 modules, each pair came out as one naga-valid text.

## Second part: the frame

Same phone, same day, build `c2ca3e`, pinned knobs (`knobs=res:X`, governor off), `hiz=0`, a fixed pose, 400
frames. "Serial" = `passes=1&gpuevery=1` (every frame timed; iOS Safari then does not overlap frames, so the frame is
CPU + GPU); "normal" = the profile's every-8th-frame timer. Two runs per cell where two numbers are given.

**The phone presented at 30 fps whatever the load during these series**: a near-empty scene (no trees, grass,
lights, bloom, water; 81 K triangles at 282×537) had GPU p50 8.9 ms, CPU 10 ms and frame p50 33 ms (`bound:
present`); so did every normal run below. In the morning series of ADR 0028 the same phone ran 20-23 ms frames.
What changed (Low Power Mode, heat) was not found: the page cannot read either.

| normal timing, GPU p50 / p95 ms (frame p50 / p95) | res 0.34 | 0.5 | 0.67 | 0.85 |
|---|---|---|---|---|
| `inside` (367 K / 612 K / 921 K / 1.24 M triangles) | 20.7, 20.5 / 21.6, 21.2 (33 / 36) | 25.3, 25.9 / 30.4, 32.8 (33 / 39) | 25.5, 25.3 / 33.1, 31.2 (33 / 40-41) | 25.9, 25.3 / 31.8, 32.2 (33 / 40-41) |
| `start` (191 K / 272 K / 335 K / 402 K) | 15.3, 15.2 / 16.5, 15.8 (33 / 36) | 22.2, 22.4 / 23.1, 23.2 (33 / 36-37) | 25.8, 26.2 / 30.8, 30.2 (33 / 37-38) | 27.3, 26.9 / 32.2, 36.4 (33 / 38-41) |

| serial timing, GPU p50 (main pass) ms, frame p50 | res 0.34 | 0.5 | 0.67 | 0.85 | 1.0 |
|---|---|---|---|---|---|
| `inside` | 20.8 (12.9), 33 | 28.1 (20.6), 37 | 36.1 (28.4), 45 | 34.6 (28.2), 43 | 34.1 (28.2), 43 |
| `start` | 15.4 (8.8), 33 | 22.4 (14.9), 33 | 27.9 (20.0), 36 | 36.1 (28.0), 47 | 33.4 (26.1), 42 |
| `inside`, `trees=0` (98 K / 170 K / 197 K triangles) | 12.1 (6.1), 33 | | 23.1 (15.4), 33 | 30.5 (22.3), 40 | |

- **The measured GPU time has a flat stretch.** `inside`, normal: 25.3-25.9 ms from 0.5 to 0.85, i.e. for 2.9× the
  pixels and 2× the triangles; serial: 34-36 ms from 0.67 to 1.0 (2.2× the pixels, 1.7× the triangles, and the main
  pass alone 28.2-28.4 ms in all three). Below the stretch the time follows the work (0.34: 20.6 ms). A GPU whose
  clock follows the load does this: slow while it has time, faster as the work grows, and only at the ends of its
  range does the time say anything about the work. The clock cannot be read from a page, so this is the reading that
  fits the numbers, not a measurement of the clock. The review's "0.5 vs 0.67 buys nothing, 0.85 costs +13 ms" is
  the same shape at another level (its frames were 24-28 ms).
- **So the governor's signal is not the load on this phone.** It compares p95 GPU with 26 ms; on the flat stretch
  p95 is 30-33 ms at every rung, so it walks down the ladder (the review: rung 6 with the GPU p50 of rung 0) until
  the GPU is at its slowest clock, while the frame the player gets does not change: p50 33 ms, p95 36-41 ms at every
  cell of the normal table.
- The resolution scale also sets the triangle count (the LOD threshold is in pixels): 1.55 M at 1.0, 367 K at 0.34
  in `inside`. A resolution rung is a geometry rung too.
- One normal run at res 1.0 (`start`) ended with the page reloaded by iOS right after scene-ready (no error
  reported); res 1.0 was not repeated.

**Decision 5: a down-step has to buy something** (`crates/we-quality/src/governor.rs`). The governor now gets every
frame's interval (`Governor::observe_frame`; GPU samples come for every 8th frame only, and those are the serial
ones). A down-step taken while frames are on time (median ≤ frame budget × 1.15 and p95 ≤ × 1.5, i.e. 38 and 50 ms
at 30 fps: the on-time runs above have 33-34 / 36-42 ms, the overloaded serial ones 43-47 / 51-55 ms) is judged at
its first full window: if the median GPU time
did not fall by 5 %, the step is undone, and the next try waits 60 s, then 120 s, ... up to 16 min, or until frames
are late. One step is judged at a time. With late frames, or for a caller that does not feed frame intervals,
nothing changes. Report: `governor.undone_steps`, `governor.frame_p95_ms`; the undoing is an `up` decision whose
reason says "bought nothing". Simulated in `tests/governor_sim.rs` (a device with the GPU time of the table: 4 tries
in 10 minutes, > 85 % of the time at the start knobs; the same GPU numbers with 45-52 ms frames: goes down the whole
ladder as before; a ladder whose rungs are worth 15 %: steps kept).

On the phone (build `ff00f5`, governor on, 1800 frames = 60-70 s each; the phone still at 30 fps):

| | without the rule | with the rule |
|---|---|---|
| first pose, 3-10 s sampled (53 loads of the first part) | second rung taken 2.7-3.3 s in; at the end rung 2 (LOD 4 px, res 0.6) in 35 loads, rung 3 in 15, rung 4-5 in 3 | |
| `inside`, 60 s | | one try at 1.3 s, undone at 3.6 s; start knobs for the rest; frame 33 / 41 ms |
| `start`, 60 s | | one try, undone; start knobs; 33 / 39 ms |
| tour of the 6 poses, 60-70 s (2 runs each) | rung 6 of 9 (res 0.5, LOD 8 px) after 6 s and after 67 s: 33 / 36 and 33 / 38 ms (these two ran the first version of the rule, whose "late" test let the descent through, see below; the review's tours without any rule: rung 0-6) | start knobs (tries at 2 s and 65 s undone) and rung 3 (res 0.55, LOD 4 px; two steps at 67-70 s that did lower the GPU time): 34 / 42 and 34 / 43 ms |

So the picture stays at or near the start knobs for the same 30 fps; frame p95 in the tours is 4-6 ms worse than
at rung 6 (more frames of 50 ms: 3 display refreshes instead of 2). No frame over 100 ms in the tours; one of
117 ms in `inside` at 38 s with no decision, pipeline or CPU time behind it. The first version fed the governor
`Time`'s delta, which is a fixed 1/60 s in pinned-pose runs, and judged "late" from the 24 frames after a step:
both showed on the phone and were replaced (wall clock; a 120-frame window kept across steps).
The ladder itself is unchanged: its resolution rungs do lower the time where the time follows the work (`start`:
25.8 → 22.2 → 15.3 ms), and which regime the phone is in is not known in advance.

**The oil lamp as a shadowed point light** (`lampshadow=1`, `inside`, res 0.34 where the GPU time follows the work,
serial timing, 2 runs each):

| | GPU p50 ms | shadows + prepass ms | GPU memory live MB | draw calls |
|---|---|---|---|---|
| no lamp shadow | 20.9, 20.8 | 3.37, 3.38 | 192, 191 | 50 |
| lamp shadow, 1024 px cube | 23.4, 23.0 | 5.03, 4.99 | 253, 253 | 61 |
| lamp shadow, 512 px (`psize:512`) | 21.4, 22.3 | 3.53, 3.64 | 217, 218 | 61 |
| lamp shadow, 1024 px, `shadowcache=0` | 33.1, 34.5 | 20.8, 21.9 | 187 | 133 |

- The cache works with the flickering lamp: `shadow_cache.rebuild` 0, every view a hit, 0 shadow triangles drawn
  (717 K per frame without the cache). The flicker changes intensity only.
- What is left is copying the cached faces into the light's shadow map every frame: +2.4 ms GPU, +1.6 ms in the
  shadow stage, +61 MB at 1024 px; +0.5…+1.5 ms, +0.2 ms, +26 MB at 512 px. A quarter of the texels, an eighth of
  the stage time.

**Decision 6: iphone-11 starts with 512 px point-light shadows** (was 1024; the ladder rung after it is now 256).
Picture: `we snapshot`, Mac Chrome, B2 `inside` and `porch` with the lamp shadow, 640×360, FLIP mean against the
1024 px frame: 512 px 0.0065 / 0.0038, 256 px 0.0057 / 0.0056, a second 1024 px run 0.0039-0.0064 / 0.0061 (the
flicker and the water move between runs). So 512 and 256 px are inside the run-to-run noise of this scene, where
the flashlight dominates the room; a scene lit mostly by a shadowed lamp was not looked at.

**ADR 0026 on the phone** (52 loads of this branch, streaming on): between scene-ready and "detailed" (3.2-8.2 s,
90-238 frames) no frame over 100 ms: longest 46-86 ms, p95 42-48 ms. Upload per frame p95 2-3 ms, max 3-9 ms (one
load: 36 ms), with up to 4.56-7.28 MB merged in one frame (the terrain's finest level is the 4.56 MB page). All 21
full textures, the impostor atlases among them, were swapped in after scene-ready in every load. 5.9-6.0 MB
downloaded at scene-ready. So neither the atlas swap nor the terrain page shows as a hitch; the profile's 1 MB per frame is not what limits
the upload on this phone (the "at least one page per frame" rule lets the big page through, and it costs 3-9 ms).

## Left / risks
- **The governor rule was run only in the state the phone was in that afternoon** (30 fps, flat GPU time), 6 runs
  of about a minute. Not run: the morning's state (20-23 ms frames), a 5-minute session (the tries come back every
  60, 120, ... s: each is a visible change of LOD or resolution for 2-3 s), other phones.
- **The governor does not come back up on such a GPU.** After a heavy moment took it down, the GPU slows its clock
  and sits at 20-25 ms: inside the hold band (19.5-26 ms), so "slow up" never fires (the review's rung 6 with the
  GPU time of rung 0; here the tour that ended at rung 3). Trying a rung up when frames are on time and keeping it
  if they still are was written and removed: together with the rule above it moves between two rungs every minute.
  It needs one rule for both directions built on frame intervals, not GPU ms.
- A rung worth less than ~10 % of GPU time can be taken for one that buys nothing (the medians of two windows
  differ by a few percent on their own). Harmless by construction (frames were on time), but it is noise in the log.
- **Why the phone was at 30 fps** in the afternoon and not in the morning. If it is Low Power Mode, every number of
  the second part is for that mode.
- **Heat vs regression in game B** (review: 19-24 / 29-35 ms against 18 / 25 in ADR 0021) was not separated. The
  baseline commit of ADR 0021 is not in this repository's history, and with a GPU time that follows the clock a
  comparison of GPU ms between two days says little; it needs both builds interleaved in one session and frame
  intervals, not GPU ms.
- The cached point-light faces are copied every frame even when nothing changed. Skipping the copy when the map
  already holds the same faces would make a static shadowed lamp nearly free (the +1.6 ms and the 11 extra passes);
  not done.
- **A cold load is still 24-26 s to scene-ready**, 21-23 s of it compiling 41 pipelines one after another. What the
  synthetic pages suggest, not tried: fewer texture *types* per stage in the engine's own shaders (clusters, fog,
  TAA); vertex and fragment in one module where they are split (0.82 → 0.42 s on the test page); fewer pipelines
  before scene-ready (bloom, fog march, TAA present could be built after the first picture, each ~0.4-0.9 s, at the
  price of a frozen frame later unless they are built while the veil is still up); showing a first picture before
  everything is compiled.
- The profile's `shader_compile_ms: 2000` for iphone-11 is still an estimate. Measured on B2: 0.23-0.29 s warm,
  20.6-22.6 s cold. One number cannot describe both; the field needs a decision, not just a value.
- Fresh modules are a workaround for a WebKit behaviour that was not understood (see above); a WebKit update can
  make it unnecessary or wrong. `?freshmods=0` compares. It costs one `createShaderModule` per copy (synchronous
  part 0-3 ms each on the phone).
- `canonical_order` treats any identifier equal to a global's name as a mention of it. A local or a struct field
  named like a global adds an ordering constraint (harmless) or a cycle (then the source is left as it was, and its
  order varies as before). It does not look inside `naga_oil`: if Bevy makes the composition order deterministic,
  the pass becomes a no-op.
- The 3 warm loads with a late first frame (1.5-3.7 s later than usual, before any pipeline) were not explained.
- Raw run logs (`.we/runs`, series `g1`-`g9`, `h1`, `h2`, `j1`-`j4`) are on the dev Mac, not in the repository.
