# 0014. MSAA lock, reaper fix, and facade gaps from benchmark B

Date: 2026-12-13. Status: accepted (week 8). Branch `wk8-msaa`. Measured on iPhone 11 (iOS 27.2.1 Safari,
`profile=iphone-11`, walker-template tour, port 4360) and a Mac M1 Pro.

## 1. MSAA is decided in warm-up, then frozen
> Update (ADR 0016): the decision moved before scene-ready (loading veil); iPhone profiles now start with TAA (MSAA off). The 6.4 s
> stall seen later on iPhone was `fog → off` (distance fog removed = pipeline key change), now fixed.

Changing the MSAA sample count rebuilds every pipeline that draws into the MSAA target: one frame of 2–3.4 s on
iPhone 11 (`hitches[]`, CPU 1.9–2.9 s inside one rAF callback). The governor used to reach the `Msaa(1)` rung
mid-game.
- `Governor::lock_msaa` / `decide_msaa(drop, why)` (we-quality): MSAA is frozen; ladder rungs that only change
  MSAA are skipped in both directions (`effective(level)`), so the other knobs carry the load. Logged as a
  decision of kind `lock` (`governor.decisions`). Sim tests: `msaa_frozen_after_warmup_other_knobs_carry_the_load`,
  `heavy_warmup_drops_msaa_once_then_frozen`.
- Facade: the decision is made before the first measured frame — when the governor has been quiet for 3 s after
  scene-ready or at scene-ready + 8 s, whichever comes first. If the warm-up was heavy (≥ 3 rungs down, or GPU p95
  still over budget), MSAA drops to the profile minimum *then*, during warm-up. Measuring starts 30 frames after
  the decision and only when no pipeline is compiling, so the rebuild frame is never sampled.
  Effectively the pipelines for the chosen sample count are prewarmed.

| tour, `profile=iphone-11` | frame max | p95 | p50 | GPU p95 | MSAA during sampling |
|---|---|---|---|---|---|
| before (main 53dd4b1 build, 3 runs) | 3409 / 2068 / 3155 ms | 44 / 43 / 42 | 29 / 28 / 28 | 14.8–15.6 | changes 4→1 mid-run |
| after (3 runs) | 56 / 57 / 55 ms | 49 / 48 / 49 | 38 | 19.1–19.7 | 1× fixed (decided in warm-up) |
| after, `web-fast` build (1 run) | 54 ms | 47 | 29 | 18 (p50) | 1× fixed |

The higher p50 of the "after" release builds is not from this change: this branch's release builds spend 17 ms of
CPU per frame, the same scene in the 53dd4b1 build 7 ms (see §3).

## 2. The texture reaper destroyed live textures (`Invalid CommandEncoder`)
With main's `WebGpuMemoryPlugin` (WE-0008) every walker tour on iPhone failed about 20 s in:
`gpu-error: Invalid CommandEncoder`, then no final report (WE-0302). This happened in 5 of 5 runs.
Logging what the reaper destroyed showed that it had reaped targets that Bevy still holds and uses again:
- the 1×1 fallback image;
- `main_texture_b` (only used once a post-process switches on);
- the camera targets.

The reaper's "unused for > 2 s" rule cannot tell those from leaked targets.
- Fix (we-light `webfix.rs`): a texture is reaped only if it is a **superseded resize leftover**. It must be:
  - labeled;
  - not canvas-sized;
  - older than another texture with the same label but a different size, which is in use.

  Buffers are unchanged.
- Result: 3 of 3 tours complete, with no GPU errors.
- Resolution: viewport scaling avoids re-allocation, but clearing and resolving the full-size attachments cost GPU
  time (GPU p95 19 vs 15 ms). It stays in the code behind `VIEWPORT_SCALING = false`; the target is resized again.

## 3. CPU regression in release builds (open)
Same scene, same knobs, both release builds without wasm-opt:

| | cluster_prepare p50 | render world p50 | CPU p50 |
|---|---|---|---|
| Mac Chrome, 53dd4b1 build | 0.8 ms | 2.8 ms | 3.8 ms |
| Mac Chrome, this branch | 5.1 ms | 11.2 ms | 12 ms |
| iPhone 11, 53dd4b1 build | — | — | 7 ms |
| iPhone 11, this branch | — | — | 17 ms |

- `?reaper=0` changes nothing (Mac A/B), so the reaper is not the cause.
- The `web-fast` build (opt-level s, no LTO) of the same code runs at a 6 ms CPU p50 on iPhone.
- Suspects: the unified Bevy feature set (d9e2e6a) interacting with `opt-level = "z"` + fat LTO. To bisect: a
  release build with opt-level "s".

## 4. Benchmark-B gaps (bench/walker/we/REPORT.md)
1. **Derives:** `#[derive(Component/Resource)]` failed with only `we` as a dependency. Bevy's derive resolves `bevy`
   from the game's Cargo.toml, so the template now lists `bevy = { version = "=0.20.1", default-features = false }`.
   Features and versions still come from `we`, and the lock is unchanged. `DetectChanges` was added to the prelude.
   The template now has its own component and resource (fireflies).
2. **`we new` names and location:**
   - `we new we` → **WE-0705** "reserved game crate name", with `detail.reserved`: `we`, `bevy`, Rust's own crates
     and every engine package.
   - Inside the engine checkout, the game gets its **own `[workspace]`** (same as outside: lockfile copy, shared
     `target/` via `.cargo/config.toml`). The root `Cargo.toml` is not edited.
   - `--member` (or being listed in the outer workspace's `members`) keeps member mode; `examples/walker-template`
     regenerates that way.
3. **`we budget`:**
   - Triangles: `scene.triangles`, else `triangles_drawn_p50 + shadow_triangles_drawn`.
   - The facade reports `scene.draw_calls`, an estimate of (cluster batches per view + Bevy meshes) × views.
   - Both checks now run instead of `skip`; test `facade_scene_counters_are_checked`.
4. **Height fog:** `Atmosphere { fog_height: Option<f32>, fog_falloff }` maps to we-light `NightFog.base_height /
   height_falloff`. The template uses `Some(water + 1.5)`, 0.35.
5. **Iteration speed:** `we build web` now defaults to cargo profile `web-fast`: inherits release, opt-level "s",
   no LTO, 16 codegen units, incremental, wasm-bindgen strips names, no wasm-opt. `--debug` = old default,
   `--release` = shipping. Walker-template on an M1 Pro (machine shared with other builds):

   | build | time | wasm raw / br |
   |---|---|---|
   | `web-fast` cold (dependencies in the new profile) | 132 s | 34.7 MB / 5.46 MB |
   | `web-fast` after editing `main.rs` | **5.4 s** | same |
   | `--release` after editing `main.rs` | 164 s (B saw 10–45 min on a loaded machine) | 17.9 MB / 3.38 MB |

   On iPhone 11 the `web-fast` build ran frame p50 29 / p95 47 ms, CPU p50 6 ms (release: 38 / 49, CPU 17).
   It is above the 4 MB brotli core budget, which only gates `--release`.
6. **Audio:** cargo feature `we/audio` (`bevy/bevy_audio` → rodio → cpal → WebAudio).
   - `Sounds` + `SoundKind::{Wind, Crickets, Rain, Step, Click}` are synthesized in Rust: no files and no codec
     crates. These were not in the lock, and a decoder would add size.
   - Calls: `ambient`, `at` (3D), `once`. The walker camera listens; footsteps and the flashlight click play
     automatically, except in measured runs and snapshots.
   - The page bridge resumes AudioContexts on the first tap, click or key (iOS rule).
   - The template enables it.
   - Size: release +0.05 MB brotli (core 3.38 → 3.45 MB, 86 % of the 4 MB budget); web-fast +0.10 MB (5.46 → 5.56).
   - iPhone run with audio: ok, no errors, frame 29 / 47 ms. Audibility was not checked (it needs a person and
     a tap).
