# 0022. Gaps found by benchmark B2: game-tuned governor, fog last, grass LOD, late poses, point-light shadows

Date: 2026-12-14. Status: accepted. Branch `wk12-b2fix` (off main a451aca). Source: the B2 game
(`bench/walker/we2`, branch `bench-b2`, REPORT.md "Ограничения движка и обходы"). Measured on the dev Mac (M1 Pro,
Chrome 157 / Safari 26) with a copy of that game built against this branch (its workarounds removed); the iPhone
was not used (reserved for review), so phone numbers below are B2's own.

## 1. The governor: game-side tuning, fog given up last, MSAA decided on data
**Facade.** `WePlugins::new(title).tune_quality(fn(&mut DeviceProfile, &RunConfig))` edits the profile picked for
the run before the governor starts (so `ActiveProfile`, `MaxResolutionScale` and the report all see the tuned
profile; B2 had to replace `QualityGovernor` in `Startup` and depend on `we-quality` directly). Helpers on
`DeviceProfile` keep it valid: `keep_last(Knob)`, `drop_knob(Knob)`, `min_fog(q)`, `start_fog(q)`, `start_at(rung)`
(new profile field `start_level`, serde default 0; `?level=` still wins). `Knob`, `Step` are in `we::advanced`.
An invalid result is WE-0708 and the stock profile is used. `governor.ladder` / `governor.start_level` are in the
report. Example in llms.txt ("Tuning the governor"), compiled by `we-doc-examples`.

**Why the Mac dropped fog at 5–8 ms GPU** (B2 on Mac Chrome, release, stock ladder, tour of 6 poses):
1. MSAA was frozen at 4× at the loading veil *without any measurement*: the GPU timer starts after a ~2 s warm-up,
   so at scene-ready `p95` was `None` and "heavy" was false. With the `Msaa(1)` rung dead, every other knob had to
   carry a 68 ms → 14 ms descent.
2. The descent goes 2 rungs at a time while p95 > 150 % of budget, and the window still holds frames from the
   previous rung, so it overshoots (rung 17, res 0.5, 6.5 ms) and climbs back one rung per 3 s. A 600-frame run
   at 120 Hz is 5 s: it ended at rung 15 = `Fog(Low)` (rung 14 of the ladder) with GPU at half the budget.

Fixes: the MSAA decision waits behind the veil (≤ 360 frames) for the governor's first p95 when the profile can
still lower MSAA; and in every built-in ladder the fog rungs *below medium* (medium → low → off) moved to the end
(high → medium stays early: high is a 1/2-res 24-step march, medium 1/4 × 12, low 1/8 × 8). iphone-11 now starts at
fog medium (B2 on that device, knobs pinned `res:0.67,lod:3,shadow:1024,casc:1,msaa:1,refl:low,up:taa`, GPU p50:
fog low 22.2 / medium 22.1 ms — within noise) with low and off as its last two rungs (8 rungs instead of 7).

| B2 copy, Mac Chrome, release, stock ladder (`?tune=0`) | MSAA | settles at | GPU p50 / p95 | frame p50 / p95 | scene-ready |
|---|---|---|---|---|---|
| before (main's MSAA rule and ladders) | frozen 4× (no data) | rung 15: res 0.6, LOD 2, shadows 1024×2, refl low, **fog low** | 7.5 / 9.0 ms | 8.4 / 10.4 | 3.1 s |
| this branch | dropped to 1× at the veil (p95 58 ms) | rung 14: res 0.6, LOD 2, shadows 1024×2, refl low, **fog medium** | 5.6 / 6.8 ms | 8.3 / 10.2 | 5.8 s |

Cost: on a scene that is heavy at the profile's start, scene-ready comes up to ~2.7 s later on the Mac (waiting for
the first GPU window); a profile that starts at its lowest MSAA (all iPhone profiles) does not wait. A game that
knows where it settles avoids both with `start_at` (B2 copy with `start_at(10)` on Macs: scene-ready 2.2 s).
Not changed: the 2-rung panic step and its overshoot (would need the window cleared of the old rung's frames
before the second step; left for a governor pass with device runs).

## 2. Grass: blade mode in the foliage builder
A 600-blade patch (B2's `grass-1`, 4800 triangles, blades 0.25–0.7 m tall, 3.5–7 cm wide) as solid geometry is
simplified by meshoptimizer to 37 triangles at 8 radii (≈ 18 m): small geometric error, the coverage is gone.
Forced foliage did not help: `max_card_radius` (0.05 of the canopy radius, not settable) stops the thinning at
once for blades that long, so the DAG has one level (4800 triangles at every distance).

`we-cluster build --grass '<glob>'` marks those cards as blades (`FoliageOptions::blades`): each thinning level
keeps half the blades and replaces each survivor by **one triangle** (base corners widened about their midpoint,
same tip: height kept, total area kept per group), stops when the median blade would be 1.5× wider than tall
(`--max-blade-aspect`), no impostor root. `--max-card-radius` is now a flag too.

| grass-1 (`we-cluster cut`, 3 px, 1080p) | 1.5–2 radii | 4 radii | ≥ 8 radii | .wecl |
|---|---|---|---|---|
| solid (B2's workaround) | 4800 | 1200 | 37 (coverage lost) | 289 KB |
| `--grass` | 4800 | 150 | 75 (75 blades, same total area) | 142 KB |

Mac Chrome, B2 copy, tour, knobs pinned (`res:0.6,lod:2,shadow:1024,casc:2,fog:medium,msaa:1,refl:low`): GPU p50
6.29 / 6.36 ms (`--grass`, 2 runs) vs 6.36 / 6.36 (solid) — no measurable cost; the shore and the cabin clearing
keep their grass silhouettes in snapshots. Test: `grass_blades_thin_to_wider_single_triangles`.

## 3. Late pose catalogs
`?pose=` used to fail (WE-0701) on the first frame. Games that place things on the loaded terrain build their
catalog in `populate`; B2 kept placeholder poses with the same names. Now an unknown pinned pose waits until 30
frames after scene-ready. The B2 copy runs with no placeholders (`we snapshot --poses start,forest,lake` ok).

## 4. Point lights and cluster meshes
Cluster meshes cast and receive directional and spot shadows; point lights neither cast into Bevy's cube maps
(the cluster shadow pass skips `LightEntity::Point` views) nor are sampled in the cluster shader (only the
directional/spot 2D array is bound). So a lamp shines through cluster walls even next to ordinary `Mesh3d` walls.
This branch makes it explicit: WE-0707 (warning, once at scene-ready) when a `PointLight` asks for shadow maps in
a scene with cluster meshes; docs say so and give the working alternative, a shadowed `SpotLight` pointing down.
B2 copy (`?lamp=spot`, the oil lamp as a 1.35 rad spot with shadows): table and chairs cast, the front wall right of
the door is no longer lit from inside; Mac Chrome at the `inside` pose, knobs pinned as above: GPU p50 11.67 / 11.80
(spot) vs 11.67 / 11.80 (point) ms — the static spot is one more cached shadow view (+930 cache hits over 900
frames, 0 direct), so ~free while the lamp does not move.

Done in ADR 0023 (docs/decisions/0023-point-shadows.md); the plan as proposed here:
- Casting: a `Point` branch next to the spot one in `prepare_clusters` (6 face views, frustum + far plane at
  `range`, instances culled against the light's range sphere once per light); the shadow cache keys faces by
  `retained_view_entity` already. ~50 lines, no shader change (same reverse-Z Depth32 pipelines).
- Receiving: bind Bevy's point shadow texture as a 2D array (cube arrays may be missing on the web) and port
  `fetch_point_shadow` (major axis, biases) into `draw.wgsl`; per-light cube layer + 4 projection terms in the light
  buffer. ~100–150 lines, a new shader variant (naga test + Safari run).
- Cost drivers: one select + draw per face (6× a spot) for instances within `range`; static lamps hit the cache
  (6 blits/frame, + 6 × size² × 4 B of cache memory per light: 24 MB at 1024, on top of Bevy's own cube), a moving
  one redraws 6 faces each frame; fragment cost of the cube compare on cluster pixels. Expect ≈ the spot numbers
  above per face when cached, ≈ 6× the flashlight's shadow pass when moving (ADR 0021: 70–90 k triangles per map).

## 5. Poses inside colliders
Pose eyes (pinned, tour legs, the loading-veil pose) are pushed out of every `Collider` footprint with 0.3 m
clearance (poses more than 3 m above the ground are left alone: colliders are vertical extrusions), and every pose
that needed it is reported once, 30 frames after scene-ready: WE-0706 (warning). B2 copy with a test pose in the
first trunk: `WE-0706 pose 'trunk': … moved 0.78 m out` on Mac Chrome and Safari. Crowns are not colliders: a
camera inside a canopy is not detected.

## 6. `Cargo.lock` and `--locked`
`we build` runs cargo with `--locked`; a changed dependency failed as an opaque WE-0100. Both cargo wordings
("needs to be updated but --locked was passed", "cannot update the lock file … because --locked was passed") now
give WE-0113 with `detail.fix` = `cd <game> && <WE_CARGO|cargo> update --workspace --offline && we build web`.
B2 copy (we-quality dependency removed): WE-0113, the fix command changed one line of Cargo.lock, the build passed.

## 7. iPhone off Wi-Fi
`resolve_device` waits up to 45 s (`WE_DEVICE_WAIT_S`, 0 = old behaviour) for a paired iPhone with Developer Mode
whose tunnel is down, asks devicectl for the device's details every 3 s (often brings the tunnel back) and logs
"unlock the iPhone"; unpaired / Developer Mode off / unknown names still fail at once (unit test
`iphone_off_wifi_is_waited_for`). Not tried on the phone in this branch.

## 8. Docs
llms.txt: tuning example, fog levels and per-profile start fog, late catalogs, WE-0706/0707/0708/0113, `--grass`,
point-light rule; agent guide: fog cost line fixed ("low = distance fog only" was wrong), grass, poses, errors.
