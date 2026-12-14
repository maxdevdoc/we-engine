# 0023. Point-light shadows on cluster meshes

Date: 2026-12-14. Status: accepted. Branch `wk12-pointshadow` (off main 4aae82f). Measured on the dev Mac (M1 Pro,
Chrome 158 / Safari 26, canvas 2880×1510 at dpr 2), `we build web` (web-fast profile) of this branch; the iPhone was
not used, so the phone budgets below are estimates.

## Problem
ADR 0022 §4: cluster meshes neither cast into Bevy's point-light cube maps (the cluster shadow pass skipped
`LightEntity::Point` views) nor sampled them (only the directional/spot 2D array was bound), so a lamp shone through
cluster walls even next to ordinary `Mesh3d` walls; WE-0707 warned about it.

## Decision
**Casting.** `prepare_clusters` takes the six `LightEntity::Point` face views of every shadowed point light. The
union of the six 90° face frusta out to the light's `range` is the cube `[pos − range, pos + range]`, so the light's
first face selects (CPU instance test + GPU cluster select/expand) once against that cube and every face draws the
same selection with its own view uniform (`face_views`, `face_draw_bgs`); the rasterizer clips what lies in other
faces. The shadow cache (ADR 0018) works per face unchanged (`retained_view_entity` carries the face index): a static
lamp over static casters is drawn once into six cache textures and blitted afterwards; moving instances are drawn on
top. Same reverse-Z Depth32 pipelines as spot lights, no new pipeline.

**Receiving.** `draw.wgsl` binds Bevy's point shadow texture as a `texture_depth_2d_array` (a 2D-array view of the
texture Bevy binds as a cube array: naga's `CUBE_ARRAY_TEXTURES` capability is not needed) at group 1 binding 5;
`layer = clustered light index × 6 + face`. `point_shadow` ports Bevy's `fetch_point_shadow` (major-axis depth
`near / m` of the infinite reverse-Z projection, normal bias × distance, depth bias toward the light) and
`sample_shadow_cubemap_gaussian` (D3D 8× MSAA pattern in a tangent basis, `POINT_SHADOW_SCALE` 0.003); each tap picks
its own face (`cube_face_uv`, branchless). Hardware 2×2 = one tap, as with `ShadowFilteringMethod`. The Rust mirror
`cube_face_uv` is unit-tested against the projection of Bevy's `CUBE_MAP_FACES` views (`cube_faces_match_bevy`,
2000 directions: face, uv, depth); `shaders_validate` covers the new code (naga, uniformity, no capabilities).
Ran in Mac Safari and Chrome (WE-0003).

**Two fixes found on the way.** (1) A shadow view in `Direct` cache mode (light moving, matrix changed) still blitted
its cache texture into Bevy's map before the direct draw: stale depth from the old matrix under the new one (wrong
shadows once a cached light starts to move) and one full-map pass per view per frame. `Direct` no longer blits.
(2) The first spot/point shadow run of a frame selects every pending spot light and point light in one compute
pass instead of one compute pass between each light's render passes.

**Budget (quality knobs).** Two new governor knobs, serde-defaulted so old profiles parse:
`point_shadows` = how many of the `PointLight`s the game asked shadows for keep them — the ones nearest the camera
(distance outside their range; a holder keeps its slot until a contender is 1 m closer); the others light without
shadows. `point_shadow_size` = cube face size, Bevy's `PointLightShadowMap` (shared with spot maps; 1024 = Bevy's
default, so no profile changes its spot maps at the start). The plugin records the game's wish in
`PointShadowBudget { wants }` (re-read when the game writes `shadow_maps_enabled` itself). Ladder rungs sit just before
the last fog rungs: point shadows cost nothing while static, and a lamp losing its shadow is a visible leak.

| profile | `point_shadows` | cube px | ladder rungs added |
|---|---|---|---|
| mac-m1, desktop-mid | 4 | 1024 | `PointShadowSize(512)`, `PointShadows(2)` |
| iphone-15, iphone-16e | 2 | 1024 | `PointShadowSize(512)`, `PointShadows(1)` |
| iphone-11, android-mid | 1 | 1024 | `PointShadowSize(512)` |

Phone numbers are estimates from the Mac costs (TODO measure on device). Report: `scene.point_shadows {wanted,
shadowed, budget, cube_px}`; page flag `knobs=…,pshadow:N,psize:N`; profile report substitution `point_shadows`.
WE-0707 is retired (kept in the registry as "Retired: …", never reused).

## Look: same as Bevy's meshes
`bench/point-lab` (new, standalone crate): a 4×4 m room with a door and a window, table, chair, crate outside under
the window, a post by the door, one lamp (`PointLight`, 80 000 lm, range 12, shadows). `?mesh=bevy` spawns the same
boxes as `Mesh3d`, `?mesh=cluster` as `ClusterMesh` (built from the same `boxes.txt`), `?mesh=mix` cluster shell +
`Mesh3d` furniture. Snapshots 640×360, poses inside / outside / door, mean |Δ| of luma vs the Bevy frame:

| variant (Mac Chrome) | inside | outside | door |
|---|---|---|---|
| cluster, this branch | 0.10 / 255 (0 % of pixels > 8) | 0.01 | 0.01 |
| mix (cluster walls cast on / receive from Bevy furniture) | 0.09 | 0.01 | 0.01 |
| cluster, lamp shadow off (= main: no cube shadows on clusters) | 4.45 (9.3 % > 8) | 2.22 (8.4 %) | 2.72 (10.6 %) |

Safari: cluster vs Safari's Bevy frame 0.09 / 0.01 / 0.01. On main the lamp lights the ground all around the room
through the walls and the table casts nothing; now only the window and door patches are lit, like Bevy:

![point lab](img/0023-pointlab.jpg)

B2 cabin copy (ADR 0022's game, `?lampshadow=1` makes the oil lamp a shadowed point light): chairs, table and the
shelf now shadow the walls and floor; nothing outside changes (the porch light and window spots are separate lights).

![cabin](img/0023-cabin.jpg)

## Cost (GPU p50, ms; each line = 2 runs)
Point lab, pose inside, `gov=0&knobs=res:1,lod:1,shadow:2048,casc:3,fog:off,msaa:4,refl:low` (2880×1510, MSAA 4).
`rooms=4` = four rooms 14 m apart, a lamp each (all four shadowed, budget 4). Chrome quantizes timestamps to 0.1 ms.

| | Chrome | Safari |
|---|---|---|
| 1 lamp, no shadow | 5.96 / 6.42 | 9.06 |
| 1 lamp, shadow, static (cache hit: 6 blits) | 6.36 / 6.36 | 12.90 / 12.75 |
| 1 lamp, shadow, moving (6 faces drawn every frame) | 6.23 / 6.23 | 12.91 |
| 1 lamp, shadow, static, hardware 2×2 filter (`?clusterdbg=1`) | 6.29 / 5.37 | 9.23 |
| Bevy `Mesh3d` room: no shadow / shadow | 5.96–6.29 / 5.90–6.09 | 15.82 / 19.19 |
| 4 lamps, no shadow | 6.29 / 6.42 | 11.07 / 11.13 |
| 4 lamps, static | 7.01 / 7.01 | 17.20 / 17.32 |
| 4 lamps, moving | 10.09 / 10.09 | 17.49 |
| 4 lamps, Bevy `Mesh3d` rooms, moving | 6.23 / 6.23 | 24.42 |

Reading:
- **Static lamp: ≈ free on Chrome** (+0.2 ms per lamp, 4 lamps +0.7), the cache does its job (24 faces = 17 010 hits,
  0 direct over 700 frames).
- **Safari pays for the filter, not the map**: one lamp lighting the whole screen costs +3.8 ms with the 8-tap
  Gaussian and +0.2 ms with hardware 2×2 — the same as Bevy's own meshes (+3.4 ms, `Mesh3d` room). A game that
  needs the time on Safari/iPhone sets `ShadowFilteringMethod::Hardware2x2` on the camera (all shadows).
- **Moving lamps on Chrome**: the first is free, each further one +1.2 ms (4 moving: +3.8 ms; Safari: +0.3 ms in all).
  Not fill (cube 256 or 2048 px: same), not the number of select dispatches (sharing one selection per light:
  −0.8 ms; one compute pass for all lights: −0.3 ms). Most likely Dawn's per-render-pass validation of indirect
  draws (24 render passes with `drawIndexedIndirect`); Bevy's direct draws do not pay it. Left as is: lamps rarely
  move, and `point_shadows` caps the count.
- B2 cabin copy, pose inside, ADR 0022 knobs (`res:0.6,lod:2,shadow:1024,casc:2,fog:medium,msaa:1,refl:low`,
  `tune=0`): lamp shadow off / on (cached) = Chrome 11.60, 11.67 / 12.91, 12.45; Safari 12.06, 12.04 / 13.01, 12.96 —
  **+0.9 to +1.0 ms** for the real lamp (Gaussian on the cabin interior pixels). With `shadowcache=0` (every shadow view
  drawn every frame, cascades included) 20.0 / 15.4.
- Memory per shadowed lamp: Bevy's cube 6 × size² × 4 B + the cache 6 × size² × 4 B = 48 MB at 1024, 12 MB at 512.

## Release size
`we build web --release --opt -p walker-template` (wasm-opt -Oz, brotli): core 4 394 768 B on this branch vs 4 388 341 B
on main 4aae82f = **+6.4 KB** (73.2 % of the 6 MB budget).

## Not done
- iPhone numbers (device reserved); the phone budgets are estimates.
- Moving-lamp cost on Chrome (above). Soft shadows (PCSS, `radius`) are not ported (Bevy's `experimental_pbr_pcss`
  is not in the engine's feature set either).
- Mirrored views (planar reflections) sample point shadows (the cube texture is shared by all views); not measured.
