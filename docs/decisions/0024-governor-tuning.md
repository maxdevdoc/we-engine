# 0024. Governor: shadow filter knob, stale GPU samples, faster heavy descent

Date: 2026-12-14. Status: accepted. Branch `wk12-govtune` (off main 7757ff0). Measured on the dev Mac (M1 Pro,
Chrome / Safari 26, canvas 2880×1510 at dpr 2), `we build web` (web-fast) of this branch; the iPhone was not used,
so phone numbers are estimates.

## 1. Shadow filter as a quality knob
ADR 0023: on Mac Safari a shadowed lamp lighting the whole screen costs +3.8 ms with the soft (Gaussian) filter and
+0.2 ms with Bevy's hardware 2×2; a game could only set `ShadowFilteringMethod` on its camera by hand.

**Knob.** `Knobs::shadow_filter` (`ShadowFilter::{Hardware2x2, Gaussian}`, ordered cheap → soft, serde default
`Gaussian` so old profiles parse), ladder rung `Step::ShadowFilter(..)`, `Knob::ShadowFilter`. The quality plugin owns
`ShadowFilteringMethod` on every `Camera3d` (player, mirrors, water reflection): written on new cameras and on every
knob change, so it covers directional, spot and point shadows of `Mesh3d` and cluster meshes alike (the cluster shader
already reads the camera's method: one tap for `Hardware2x2`). No shader change. Game side:
`DeviceProfile::start_shadow_filter(f)` (drops rungs that no longer degrade), `drop_knob(Knob::ShadowFilter)`;
`ShadowFilter` is in `we::advanced`. Page flag `?knobs=…,sfilter:hw|gauss`; report `governor.knobs.shadow_filter`
(and `start_knobs`, `vs_start`, decisions); profile report substitution `shadow_filter`.

**Cost (GPU p50 / p95 ms, 2 runs each, knobs pinned with `gov=0`).**

| scene | Chrome gauss | Chrome hw | Safari gauss | Safari hw |
|---|---|---|---|---|
| point lab, pose inside, lamp shadow off (`shadow=0`) | 6.16 / 5.77 | | 9.11 / 9.09 | |
| point lab, lamp shadowed (`res:1,lod:1,shadow:2048,casc:3,fog:off,msaa:4,refl:low`) | 6.23 / 6.09 | 6.36 / 6.29 | 12.87 / 12.88 | 9.21 / 9.23 |
| walker-template, pose cabin (`res:0.6,lod:2,shadow:1024,casc:2,fog:medium,msaa:1,refl:low`) | 8.00 / 8.06 | 7.86 / 7.86 | 8.64 / 8.66 | 8.58 / 8.74 |
| walker-template, pose start, same knobs | 8.06 / 8.06 | 7.93 / 8.00 | 8.73 / 8.74 | 8.73 / 8.66 |

So the soft filter costs only on Safari and only for point-light (cube, 8 taps) shadows: +3.7 ms per full-screen lamp
vs +0.1 ms with `hw`. The moon cascades (2D, Castaño 9 taps) cost nothing measurable on either browser, Chrome nothing
for any light.

**Look** (`we snapshot`, 640×360, FLIP of `hw` vs the `gauss` frame, mean / p95): point lab inside 0.0006 / 0.0005,
outside 0.0002 / 0.0005, door 0.0001 / 0.0001; walker-template (knobs as above) start 0.010 / 0.050, cabin 0.012 /
0.058, lake 0.006 / 0.034, forest 0.003 / 0.014. Same numbers in Chrome and Safari. Only shadow edges change (hard,
slightly stair-stepped at 1024 px maps); far under the C5 threshold (0.15).

**Per profile.**
- iphone-11, iphone-15, iphone-16e (Safari only, all upscale with TAA, whose jitter softens hard edges): start at
  `Hardware2x2`. Phone saving an estimate from the Mac (TODO measure on device).
- mac-m1, desktop-mid, android-mid (Chrome and Safari, or Chrome): start `Gaussian`, `ShadowFilter(Hardware2x2)` is the
  **first** rung (smallest visual loss of any rung; on Chrome it buys ~nothing, one wasted step of ~0.6 s when the scene
  is over budget). Every later rung index moves by one: a game using `start_at(n)` on these profiles may want `n + 1`.

## 2. Descent overshoot (ADR 0022 "left")
**Cause.** GPU readback lags the knobs. walker-template at the mac-m1 start knobs on Mac Chrome (GPU ~48 ms): work is
done `submit_to_done` p50 178 ms = ~5 frames after submit, and 28 % of frames are not timed (all 4 timer slots in
flight). The plugin fed the governor `gpu_last()` every frame: the newest sample, repeated while none arrived. After a
change the new window (8 settle frames) therefore still held readbacks of frames rendered at the old, heavier rung, and
the window's p95 (3rd-highest of 30 samples) is exactly where a few stale frames land: one more 2-rung step.

**Fix.**
- Knob epochs: `Governor::epoch()` is bumped on every knob change (ladder step, MSAA decision); the plugin writes it to
  `GpuTimingShared` after each governor step, each timed frame records it in its timer slot, and the governor gets one
  `FrameSample` per readback that arrived (`gpu_epoch`; frames without one carry their time to the next). A sample of an
  older epoch only advances time (`governor.stale_gpu_samples` in the report: 30–50 per heavy-start run on Chrome).
  Since tagged samples are known to be of the new knobs, their settle is 3 samples instead of 8.
- Early decision when the evidence is unanimous: every sample since the change over `panic_ratio` × budget → decide
  after 4 samples (0.1 s); every sample over the down threshold → after 8 samples (0.25 s). Previously half a window or
  1 s per step, i.e. seconds per rung when a heavy scene runs at 15–20 fps. The 2-rung panic step is unchanged.
- `?govfeed=last` keeps the old feed for A/B.

**Tests** (`crates/we-quality/tests/governor_sim.rs`). The simulator now delivers GPU samples like Chrome under load
(lag in frames, 28 % untimed; `SIM_FEED_LAST=1` = the old feed). `stale_samples_of_the_old_rung_do_not_step_further`:
12 late heavy readbacks after the first step make the untagged governor step again (rung 2 → 4) and are dropped when
tagged (stays at 2). `heavy_start_descends_without_overshoot`: mac-m1 with MSAA dropped at the veil, 1.4–4× over budget,
lag 0–10 frames: never deeper than the best rung that fits with 10 % to spare, not too low at 5 s, settled at 12 s.
The other 11 tests pass unchanged.

**Mac Chrome, walker-template, stock mac-m1 ladder, governed** (B-like: GPU 47–51 ms at rung 0, MSAA dropped at the veil;
pinned costs at pose start, GPU p95: rung 12 16.5, rung 13 16.1, rung 14 13.8, rung 15 8.5 ms → rung 14 is the best
that fits):

| pose start, 600 frames | final rung | descent (first step → last step) | after it |
|---|---|---|---|
| `govfeed=last` (old feed), 2 runs | 15, 14 | 4.2 s, 4.3 s (0.4 s per step) | flips 15↔14 and 14↔13 every 2–6 s (an upgrade, then a down-step) |
| this branch, first version (fresh samples, settle 8) | 15, 15 | 5.7 s, 6.3 s | run 1: a late 14→15 step at 12 s; run 2: one 15→14→15 flip |
| this branch (settle 3 for tagged samples), 3 runs | **14, 14, 14** | 4.9 s, 5.0 s, 5.6 s (~0.6 s per step) | no change |

Tour (default `we run`): rung 14 with and without the fix. Mac Safari, pose start: rung 7 (old feed: 6), GPU p95 13.2 /
13.4 ms. The overshoot B2 saw (rung 17 for a rung-14 scene) did not reproduce with walker-template on this Mac, so the
fix is shown on the simulator and by the absence of flips on Chrome; B2 itself was not re-run.

## 3. Warnings
`crates/we`: `report.rs` no longer takes the governor mutably where it only reads it; `pipelined.rs`'s `Pipelined`
flag (documented as "report: `pipelined`" but never read) is now in the run report as `pipelined`.

## Left
- iPhone numbers for the shadow filter (device reserved); Android (Chrome) cost of the soft filter unmeasured.
- The descent is still 2 rungs at most per step: from 4× over budget the Mac needs ~5 s to settle. A cost model per rung
  (e.g. the pixel share of `resolution_scale`) could jump further when far over; not done, because rung costs differ
  a lot (a resolution rung saves 20 %, a cascade rung 3 %) and a wrong guess is exactly the overshoot this ADR removes.
