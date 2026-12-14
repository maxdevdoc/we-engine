# 0015. Release CPU regression: LTO off

Date: 2026-12-13. Status: accepted. Walker-template, release, no wasm-opt (binaryen missing on the farm Mac).
Scene and knobs fixed: `profile=iphone-11&tour=0&gov=0` (full quality, spawn view).

## Symptom
With release builds after wk8-release (89e3ae8) the CPU time per frame grew 3–4×:
- Mac Chrome: 3.8 → 12–14 ms;
- iPhone 11: 7 → 17–24 ms.

Nearly all of it was in the render world (`cluster_prepare` 0.8 → 5–10 ms).

## Bisect
| build (Mac Chrome, `tour=0&gov=0`) | frame p50 | CPU p50 | render | cluster_prepare | wasm raw / br |
|---|---|---|---|---|---|
| 53dd4b1 tree, z + fat LTO | 8.3 | 3.8 | 2.8 | 0.8 | — |
| 89e3ae8 tree (unified Bevy features), z + fat LTO | 12.1 | — (no CPU probe yet) | — | — | — |
| current, z + fat LTO | 13.7–15.4 | 13.3–14.9 | 11.4–13.1 | 5.5–6.3 | 20.7 / 3.96 MB |
| current, s + fat LTO | 17.3 | 16.8 | 15.0 | 7.9 | 26.3 / 4.38 |
| current, s + thin LTO | 18.6 | 17.7 | 15.9 | 8.2 | 29.3 / 4.38 |
| **current, z, no LTO** | **8.3** | **6.1** | 3.6 | 1.1 | 24.0 / 4.09 |
| current, s, no LTO | 8.3 | 5.3 | 3.0 | 1.0 | 28.7 / 4.41 |
| current, 3, no LTO | 8.3 | 4.4 | 2.4 | 0.6 | 34.9 / 5.08 |

| iPhone 11 (`tour=0&gov=0`, GPU-heavy view) | frame p50 / p95 | CPU p50 | render | cluster_prepare | first frame |
|---|---|---|---|---|---|
| z + fat LTO | 63 / 70–71 | 24–25 | 20 | 10 | 1.5–3.7 s |
| z, no LTO | 53–55 / 60–62 | 12–13 | 7 | 1 | 2.0–3.0 s |
| s, no LTO | 53 / 60 | 12 | 7 | 2 | 2.3 s |
| 3, no LTO | 51 / 60 | 11 | 6 | 1 | 4.8 s |

- **Cause:** LTO (fat or thin) combined with the unified Bevy feature set of 89e3ae8. The 53dd4b1 tree with fat LTO
  was fast; the 89e3ae8 tree is already slow (frame 12.1 ms where GPU is 8). The per-feature bisect was not done,
  since each step is a full Bevy release build.
- **Not the cause:** the opt-level; the light-fix texture reaper (`?reaper=0` gave the same numbers);
  reflect/probes/physics, whose main-world cost is ≤ 1–2 ms, see below.

## Decision
`[profile.release] lto = "off"` (opt-level "z", codegen-units 1 kept). Also in the profile `we new` writes.
- Core 4.11 MB br, 68.5 % of the new 6 MB budget (fat LTO was 3.96 MB). Build after an edit: 106 s (fat: ~300 s).
- Final release on iPhone 11, tour `profile=iphone-11`, 2 runs: frame p50 30 / p95 42–46 ms, GPU 16, CPU 7 ms
  (main 2, render 4, cluster_prepare 1). First frame 2.5–5.8 s across runs; the variance is large on this phone.
- Mac Chrome: CPU 5.9–6.5 ms, frame 8.2–8.3 ms.
- opt-level "3" without LTO is about 1.5 ms faster on Mac and ≤ 1 ms on iPhone, but 1 MB br bigger and slower to
  compile on the phone (first frame 3.8–4.8 s). Not taken.

## Physics/probes plugins with nothing to simulate
- Main-world CPU with the physics feature vs `default-features = false`: Mac 1.7 vs 0.8 ms, iPhone 3–4 vs 2 ms
  (GPU-heavy view; 2 ms on the tour).
- The physics step was already cheap (mean 0.02–0.08 ms). we-physics now skips the Rapier step entirely when
  there is no dynamic or deformable body (kinematics are teleported to their targets), so the step mean is
  0.002–0.006 ms.
- The remaining ~1 ms (Mac) is the plugin's per-frame systems over ~460 footprint colliders and the walker
  capsule. Not optimized further.
