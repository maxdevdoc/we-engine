# 0027. Loading on iPhone 11: what WebKit compiles, and three ways to compile less

Date: 2026-12-15. Status: accepted (items 3-6 of the B2 review are open, see "Left"). Branch `wk13-phone` (off main
3788ca5, main e180692 merged in). Follow-up to the B2 review on the phone
([device run](../device-runs/2026-12-15-b2-iphone11.md), "Not verified").

## Question
The review found that scene-ready on iPhone 11 is not a download time: 5-45 s with no network limit, frames of
2.6-8.9 s when pipelines were built after the veil, and nobody knew which pipelines or why. The branch already had
(from the WIP commit, unverified): the scene-ready gate (`ReadyGate`), the pipeline trace in the report, lazy
pipelines (`?lazypipes=0` turns them off) and the loading veil. This ADR is the measurement of all that on the
phone and what was changed after it.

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

- `wgsl_hash` was the same (`c6f7e42d`) in 9 loads on the phone, 4 in Mac Chrome and 2 in Mac Safari.
- The first load of a new build recompiles what changed (12.4 s for `c2ca3e`, whose 39 reordered modules were all
  new to the cache). Every engine update is a partly cold load for the player.
- Mac Chrome: scene-ready 3.2-3.8 s, `errors: []`; Mac Safari 26 with the fresh-module rule and the reordered
  shaders: 2 loads, no errors, compile 0.24 s, no frame over 100 ms after scene-ready.
- Checks: `canonical_order` tests (4 shuffles of one module → one text, naga-valid, idempotent; directives;
  comments; inputs left alone), and an ignored test that takes real shader dumps of two page loads
  (`WE_COMPAT_DUMPS`): run once on the 8 varying B2 modules, each pair came out as one naga-valid text.

## Left / risks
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
- **Not done from the review's list**: why resolution below 0.67 does not lower GPU time in B2, and the ladder that
  follows from it; the cost of the lamp's shadow (cache vs redraw, 512 px); heat vs regression in game B; the ADR
  0026 checks on the phone (atlas swap after scene-ready, the 4.56 MB terrain page).
- Raw run logs (`.we/runs`, series `g1`-`g9`, `h1`, `h2`) are on the dev Mac, not in the repository.
