# 0016. Water cost: the reflection camera reuses the player's shadow maps; engine stamp for shared targets

Date: 2026-12-13. Status: accepted. Branch `wk10-water` (off main 6f2ea64). Code: `crates/we-light/src/water.rs`
(`SharedShadowMaps`), `crates/we-quality/src/gpu_timing.rs` (stage markers), `crates/we-cli/src/stamp.rs`,
`ENGINE_REV` in every engine crate.

## 1. Why planar water cost 4–12 ms GPU

Decision 0012 measured the walker template's planar lake at +8–12 ms GPU on an M1 Pro, almost independent of the
reflection resolution. Resolution-independent cost means geometry, not pixels. The mirrored camera is a full
Bevy camera, and Bevy 0.20 builds **directional cascades per active camera**
(`bevy_light::build_directional_light_cascades` loops over every camera; `prepare_lights` creates three
2048² cascade views per camera and renders them into the *same* texture layers, each camera before its own main
pass). So the 1/4-resolution reflection re-rendered all three moon cascades at full resolution — Bevy meshes and
the cluster shadow pass (compute select + expand + depth pass per cascade, alpha-tested leaf cards included) —
then the player camera rendered them again. Its main pass (1/4 res, cluster LOD × 3) is cheap by comparison.

Per-pass evidence (Mac Chrome, walker template, `gov=0&level=8` = reflections medium, planar 1/4; per-camera GPU
stage markers, see §3; `cam-1` = reflection camera, `cam0` = player camera; ms p50):

| | cam-1 pre (shadows, prepass, culling) | cam-1 main | cam0 pre | cam0 main | frame GPU p50 |
|---|---|---|---|---|---|
| own cascades (old) | 3.87 | 0.98–1.11 | 3.80–4.00 | 1.18 | 15.1–15.2 |
| shared maps (new) | 1.38–1.44 | 0.26 | 2.49–2.56 | 0.13–0.20 | 11.6–11.8 |
| sky (no reflection camera) | — | — | 3.47–3.87 | 1.11–1.25 | 11.1–11.5 |

Stage markers are compute passes with timestamps between Bevy's render passes; on Apple GPUs they overlap the
neighbouring render passes, so individual stages are approximate (on Safari they are not usable at all: the
values jump between stages run to run). The frame total and the A/B of whole configurations are what the
decision rests on; the markers agree with them on Chrome: the reflection's "pre" stage (its cascades) is the
cost, its main pass is ~0.3–1 ms.

## 2. What changed

**Shared shadow maps** (`we_light::water::SharedShadowMaps`, default on for the water camera,
`LightQuality::water_shared_shadows`):
- main world, after `UpdateDirectionalLightCascades`: the camera's entry in every directional light's
  `Cascades` is overwritten with the player camera's (same matrices, texel sizes, far bounds) — so the light
  uniform of the reflection view points into the player's cascades and `CascadesFrusta` match;
- render world, after `prepare_lights`: the camera's `ViewLightEntities` is emptied. Bevy's
  `per_view_shadow_pass` and the cluster shadow pass only iterate that list, so the reflection renders **no**
  shadow maps; its main pass still binds the directional shadow texture (`ViewShadowBindings`);
- the reflection camera keeps `order: -1` (before the player), so it samples the maps the player camera rendered
  in the *previous* frame. `TextureCache` hands out the same texture every frame (one request per descriptor), so
  the content is there; a one-frame shadow lag in a rippled 1/4-res reflection is invisible, and the reflection
  itself stays in sync with the frame (ordering it after the player would lag the reflection instead).
- Geometry reflected outside the player's cascades (e.g. tree tops above the view) samples outside the map and is
  lit — the same as Bevy beyond `maximum_distance`.

Spot (flashlight) shadow layers were already not read in mirrored views (0012). Fog: unchanged (the distance fog
is copied to the reflection; NightFog/bloom were never on it). MSAA is off on the reflection camera; no prepass
components; tonemapping none — so nothing else per-view was left to strip.

Tried and **not** made default (A/B flags kept): `?waterrate=2` (reflection every second frame — p50 −0.5 ms on
the heavy daylight scene, p95 worse because frames alternate), `?waterlod=9` (3× coarser cluster LOD in the
reflection — no measurable gain once the shadows are gone). Screen-space reflection fallback: not needed at
this cost. `?watershadow=own` restores the old behaviour for comparison.

The governor knob is unchanged: `reflections` High = planar 1/2, Medium = planar 1/4, Low/Off = analytic sky.

## 3. GPU stage markers (`gpu_passes_ms`)

`we-quality`'s timer now also writes four timestamps per 3D camera from tiny compute passes in the camera's
`Core3d` schedule: start, after shadows/prepasses (`GpuMarkSystems::AfterShadows`, ordered after
`we_clusters_bevy::ClusterShadowPass`), after the main pass, after post/upscale. The report gets
`gpu_passes_ms {"cam<order>.pre|main|post": p50}`; `we run` passes it through. Up to 8 cameras per frame.

## 4. Numbers

Mac M1 Pro, release (`we build web --release`, the "after" builds without wasm-opt — GPU numbers don't depend on
it), walker template, `gov=0&level=8` (reflections **medium** = planar 1/4, LOD 2 px, shadows 2048×3, fog
medium, scale 0.75), default tour. The Mac was shared with other agents (load average 10–190 during the runs):
each configuration was measured 3–6 times interleaved; the table gives the median GPU p50 (range in brackets);
runs taken while the load spiked (>2× the configuration's median) are visible in the raw logs and excluded.
"Base" = main 6f2ea64 (`dist-base`), "own" = this branch with `?watershadow=own` (= the old behaviour),
"shared" = this branch's default, "sky" = `?water=1` (no reflection camera).

| GPU p50, ms | base planar | own | **shared (new)** | shared, high (1/2) | sky |
|---|---|---|---|---|---|
| Mac Chrome | 15.2 (15.1–16.8) | 15.2 (15.1–15.3) | **11.6** (10.9–13.0) | 11.8 (11.4–12.0) | 11.3 (10.9–11.5) |
| Mac Safari | 20.5 (20.3–20.8) | 21.1 (20.8–21.5) | **13.7** (13.6–15.4) | 13.8 (13.6–16.8) | 13.7 (13.0–15.8) |
| **water cost** Chrome / Safari | +3.9 / +6.8 | +3.9 / +7.4 | **+0.3 / ±0.1** | +0.5 / +0.1 | — |

Frame p50 Safari: 33 → 26–27 ms (sky 23–26); Chrome 18.4 → 13.9 ms (sky 13.4–13.9). Base "sky" (main):
Chrome 11.5–11.7 ms, so the stage markers cost nothing measurable.

Heavier reflection — the daylight check `crates/we/examples/pbr_check.rs` (forest across the lake, sun cascades,
`Water { reflection: 4 }`; built as wasm with the template's shell, `dist-pbr`):

| GPU p50, ms | own | shared | sky |
|---|---|---|---|
| Mac Safari | 14.6–30.7 | 9.5–9.8 (13.0 under load) | 8.1–8.3 |
| Mac Chrome | 12.1 | 9.8–12.4 | 11.5–11.6 |

Safari: +1.3–1.6 ms for the planar reflection of a dense daylit forest (its main pass: the cluster trees at
1/4 res with leaf alpha-test), down from +6–22. Chrome is within its noise. `?waterlod=9` and `?waterrate=2`
did not move the Safari number beyond noise (9.6 and 9.0 vs 9.5).

Target "water ≤ +2 ms GPU on M1 Chrome and Safari at medium": met on the walker template (+0.3 / ~0) and on the
daylight stress scene (≤ +1.6).

## 5. Image: FLIP

`we snapshot` (640×360, deterministic poses), reference = the old behaviour:

| scene / pose | browser | shared vs own (old) | own vs own (re-run, noise) | sky vs own (for scale) |
|---|---|---|---|---|
| walker template, 5 poses, vs main 6f2ea64 | Chrome | mean 0.00002–0.00016 (lake 0.00015) | — | — |
| pbr_check `lake` | Chrome | 0.00035 | 0.00053 | 0.026 |
| pbr_check `lakeview` | Chrome | 0.00089 | 0.00077 | 0.081 |
| pbr_check `lake` | Safari | 0.00003 | 0.00000 | — |
| pbr_check `lakeview` | Safari | 0.00090 (p95 0.006) | 0.000001 | — |

All under the gate (mean 0.001). Chrome is not bit-deterministic between runs, so there the change is inside
the noise; Safari is, and shows the real difference: faint, only in the reflected trees (shadow texels of the
reflection now come from the player's cascades, one frame old, and reflected geometry outside them is lit).

## 6. Shared `target/`: another checkout's engine crates

**Mechanism** (reproduced with two copies of a 2-crate workspace in one `CARGO_TARGET_DIR`): cargo names the
artifacts of a path package by a hash of its package id with the path taken **relative to the workspace root**
(`stable_hash`), and decides freshness by comparing source mtimes with the last build's dep-info. Two worktrees of
the engine have identical relative paths → identical artifact names; if checkout B's files are older than A's
last build (a worktree created before A's build, `git checkout` keeping old mtimes), cargo prints `Fresh` for
B's crates and links A's code — the game crate included. Nothing in cargo's output says so. `we new` games are
not affected among themselves (their path to the engine differs per engine checkout), but two copies of one
game are.

**Fix**:
- `we build` hashes the engine crates' files (FNV-1a over relative paths + contents, `crates/{we,we-light,
  we-clusters-bevy,we-quality,we-compat,we-physics,we-probes,we-snapshot}`) into `WE_ENGINE_REV` and passes it
  to cargo. Every engine crate has `pub const ENGINE_REV = option_env!("WE_ENGINE_REV")`: rustc records the env
  read in dep-info, cargo re-runs the crate whenever the value differs from its last build — mtimes no longer
  matter. Cost: an engine edit recompiles all eight engine crates (they mostly did anyway: `we` depends on all of
  them; a release build of all eight took 100–150 s here); game edits don't change the stamp.
- The game crate does not read the stamp, so `we build` keeps `<target>/we-build-owners.json`
  (`package/profile → package dir`) and runs `cargo clean -p <package>` for that profile when another directory
  built the package last.
- `dist/we-build.json` records `{stamp, git sha, dirty}`; the page reports `engine_rev` (`we::engine_rev()`:
  the common stamp, or `mixed:crate=rev,…` if crates disagree, `unstamped` from plain cargo). `we run` fails
  with **WE-0110** when the page's stamp differs from dist's (stale crates, a dist from another checkout, a
  cached page) and warns **WE-0111** when the engine sources changed after the build.
- Not done: a per-checkout target by default (it would rebuild Bevy, ~10 min, for every worktree and game; the
  stamp makes sharing safe instead).

**Checked**: (1) the mechanism, with a minimal two-checkout workspace: plain cargo printed `Fresh` and the
binary of checkout B printed A's string; with `option_env!("WE_ENGINE_REV")` and different values per checkout
both rebuilt correctly. (2) A second worktree of this branch (one changed comment in we-light) built with
`we build web --release` into this worktree's target: `target_guard {previous_owner: …/water/…, cleaned: true}`,
stamp `834c…` in its wasm, this checkout's `f184…` absent; building this checkout again cleaned the game
package again and the page reported `engine_rev f184…` (not `mixed`). (3) A dist whose `we-build.json` stamp
was edited: `we run` → WE-0110.

## Not verified
- iPhone (the phone was busy with another agent). Commands (dev server port 4360):
  `cd examples/walker-template && sh tools/gen-assets.sh && we build web --release`, then
  `we run --device iphone --port 4360 --json --query 'gov=0&level=8'` with `&watershadow=own` and `&water=1`
  for the A/B, and `we snapshot --device iphone --port 4360 --query 'gov=0&level=8'`.
- Release size with wasm-opt for the final tree (the changes add a few hundred bytes of code; the base build was
  4 271 169 B core brotli).
- Native build/tests of the Bevy crates (only we-cli tests ran natively; the wasm release build compiled without
  warnings). Planar mirrors (`we_light::mirror`, `PlanarMirror` slots) still render their own cascades; they can
  take `SharedShadowMaps` the same way (cameras ordered before the player), not measured here.
- `gpu_passes_ms` stage splits on Safari are not meaningful (see §1).
