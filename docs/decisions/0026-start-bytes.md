# 0026. Fewer bytes before scene-ready: impostor atlases as KTX2, terrain height grid offline

Date: 2026-12-14. Status: accepted. Branch `wk12-startbytes` (off main 3bcf0b1). Follow-up to
[0025](0025-streaming.md), section "Left".

## Question
Of the 13.4 MB benchmark B2 downloaded before scene-ready with streaming on (ADR 0025), 3.7 MB were impostor atlas
PNGs and 3.3 MB the pinned terrain:
- **atlases**: PNG, decoded and box-mipped on the CPU. Decoding/mipping them after scene-ready cost 105-153 ms
  frames on iPhone 11 (ADR 0021), so scene-ready waited for them;
- **terrain**: the `Heightfield` (walker, physics ground, scatter, poses) was built from the terrain's finest LOD
  level, so the terrain was pinned (loaded whole before scene-ready); building it from a coarse level would move every
  tree between streamed and non-streamed runs.

## Decision

**Impostor atlases are `.wetex` textures** (KTX2 per GPU format, like every cluster texture), written by
`we-cluster` with the mips the runtime used to build: 2×2 box filter of all four channels down to one texel per
frame (`impostor::atlas_mips`; hashed alpha needs the averaged coverage, frames must not bleed). Each mip level is
encoded to UASTC as its own image (`tex::write_wetex_mips`), so the encoder's own mip filter is not used. The manifest
says `kind data`, `alpha 1` (ETC2 keeps alpha) and `sampler clamp` (the loader then makes the same clamp/trilinear
sampler the PNG path had). Then they are ordinary textures for the streaming pass of `we build`: a 128 px low
variant (16 px per frame for the default 8×8×128 atlas) is all scene-ready waits for; the full one is swapped in
after scene-ready under the same `Handle<Image>` (atlases are not material textures, so the streamer treats them as
"always needed", like other textures no cluster mesh uses). No CPU work at runtime: the `build_atlas_mips` system
only marks such an atlas ready. The cached shadow maps re-render when an atlas texture is swapped (its GPU texture
id is now part of the static-caster key).
- Older `.wecl` files reference PNG atlases: still read (CPU mips, scene-ready waits, as before).
  `we-cluster atlas <file.wecl>` converts them (from the PNGs, bit-identical pixels) and renames them in the file
  (`format::set_impostor_names`: a new impostor section appended at the end, header words 31-33 updated, every other
  offset unchanged). `bake-impostor` writes `.wetex` too.

**The terrain height grid is a file**, `<stem>.wehf` next to the terrain's `.wecl`: the same averaging over the
finest level's vertices the facade did (moved to `crates/we-clusters-bevy/src/heightgrid.rs`, shared by builder and
runtime like `wecl_layout.rs`), side `clamp(√vertices, 16, 512)`, heights in 16 bits over their range with a
running difference (B2: 508², 36 m of relief → 0.55 mm steps). Written by `we-cluster gen --kind terrain`,
`build --heightfield` and `heightfield <file.wecl>`. The facade loads `<stem>.wehf` for the `Terrain` mesh, maps
the grid nodes through the terrain's transform and builds the `Heightfield` of the same side from them (exact for
translation and axis scale). Streamed and `?stream=0` runs use the same file, so the scatter is identical in both. The
terrain is no longer pinned: it streams by visibility like every other mesh. Scene-ready waits for the `Heightfield`
when a `Terrain` exists (it used to wait through the pin). Without a `.wehf` (assets made before) the old path
remains: pin, finest level, heightfield.

**The scatter waits for the MSAA decision.** With the `.wehf` the heightfield, and with it everything the game
spawns on `resource_added::<Heightfield>`, arrived seconds earlier than before, i.e. before the loading-time MSAA
decision of `track_ready` (ADR 0020/0022: one GPU measurement behind the veil, then MSAA is frozen). Two things
went wrong on Mac Safari in the first measurements of this branch:
- the decision was taken with the whole forest on screen, so dropping 4x → 1x recompiled every pipeline of the scene
  a second time (WebKit compiles them slowly): scene-ready of walker-template moved from 9.7-11.3 s to 15.9-16.6 s
  although half the bytes were needed;
- B2 starts on a ladder rung next to its MSAA rung; the governor took that rung by itself in the frame of the lock, the
  lock then "changed nothing", no veil was held and the rebuild showed as a 776-988 ms frame right after scene-ready
  (3 runs of 3). This race was there before (it needs the first GPU sample and the last asset in the same frames).

So (a) the facade holds the `Heightfield` from a `.wehf` until MSAA is locked (the decision sees the bare terrain
base, as it saw the bare terrain when that was loaded whole first; capped at 900 frames), and scene-ready waits
for the heightfield after the lock and for what the scatter then loads; (b) `track_ready` holds the veil
also when MSAA changed in the last 120 frames through the ladder. Cost: the scatter's assets are requested only after
the governor's 2 s warm-up, so on a fast network scene-ready is bounded by first frame + ~2.3 s + their load.

Not done: **spatial chunks** of large meshes (section "Left").

## Measurements

Dev Mac (M1 Pro), `we build web --release` (wasm-opt) of this branch vs main 3bcf0b1 ("before", same day, same
machine), `we run --net 20,40` (20 Mbit/s shared link + 40 ms per response, ADR 0025). B2 = a copy of the benchmark
game (`bench-b2`), its three tree atlases converted with `we-cluster atlas`, its terrain given a `.wehf` with
`we-cluster heightfield`; walker-template = `tools/gen-assets.sh` of each side. `tour=0` = camera at the first
pose, two runs each (both shown); "tour" = the pose tour. MB = compressed bodies received (Chrome; Safari reports
decoded sizes, comparable only among Safari runs). The machine was shared with other agents' builds and runs: runs
whose tab was hidden by another window (WE-0302, one 36 s and one 2.6 s frame with stage `visibility`) were repeated.

| B2, Mac Chrome 158 | before | after | after, `?stream=0` |
|---|---|---|---|
| first frame | 2.93 / 3.12 s | 2.88 / 2.85 s | 2.83 s |
| scene-ready | 8.13 / 8.34 s | **6.86 / 6.82 s** | 13.99 s |
| fully detailed | 13.93 / 14.31 s | 15.01 / 15.00 s | 13.99 s |
| MB before first frame | 4.09 | 4.10 | 4.10 |
| MB at scene-ready | 13.40 | **6.07** | 27.80 |
| MB when detailed | 26.2 / 26.0 | 24.7 / 24.8 | 27.80 |
| frames after sampling starts: p50 / p95 / max | 8.3 / 10.0 / 13.8-16.9 ms | 8.3 / 9.9-10.3 / 13.4-15.8 ms | 8.3 / 10.1 / 11.9 ms |
| frames ready → detailed: p50 / p95 / max, > 100 ms | 8.4 / 11 / 18-20 ms, 0 | 8.4 / 11.1 / 18-21.5 ms, 0 | — |
| tour: ready → detailed p50 / p95 / max, > 100 ms | 11.1 / 15.6 / 63.9 ms, 0 | 9.7 / 13.4 / 50.5 ms, 0 | — |
| upload per frame p95 / max (largest page) | 1.1-1.3 / 1.8-2.5 ms (2.7 MB) | 1.6-1.9 / 4.5-6.9 ms (4.56 MB) | — |
| GPU live at ready / detailed / peak MB | 957 / 850 / 1064 | 978 / 829-857 / 1043-1128 | 857 / 857 / 1183 |
| streamed data resident / if all resident | 35.8 / 41.9 MB | 43.7 / 49.9 MB (atlases now counted: 8 MB) | 28.9 MB |

| B2, Mac Safari 26 | before | after | after, `?stream=0` |
|---|---|---|---|
| first frame | 4.74 / 4.09 s | 4.46 / 4.46 s | 4.51 s |
| scene-ready | 14.47 / 12.51 s | **10.59 / 10.62 s** | 19.70 s |
| fully detailed | 21.67 / 19.64 s | 21.18 / 21.15 s | 19.70 s |
| MB (decoded) at scene-ready / detailed | 17.53 / 32.96 | **8.61** / 31.84 | 35.66 |
| frames p50 / p95 / max | 17 / 19-21 / 52-93 ms | 17 / 20 / 34-35 ms | 17 / 20 / 28 ms |
| frames ready → detailed p50 / p95 / max, > 100 ms | 17 / 22-23 / 44-135 ms, 0-1 | 17 / 21-22 / 68-72 ms, 0 | — |
| tour: scene-ready / detailed; ready → detailed max, > 100 ms | 13.20 / 20.50 s; 172 ms, 1 | 10.91 / 22.25 s; 115 ms, 1 | — |
| upload per frame p95 / max | 2 / 3-5 ms | 2 / 4 ms | — |

| walker-template, Mac Chrome | before | after | after, `?stream=0` |
|---|---|---|---|
| first frame | 3.02 / 3.02 s | 3.21 / 2.94 s | 3.08 s |
| scene-ready | 7.24 / 7.06 s | **6.58 / 6.25 s** | 9.50 s |
| fully detailed | 10.65 / 10.46 s | 12.62 / 12.31 s | 9.50 s |
| MB at scene-ready / detailed | 11.68 / 18.85 | **5.48** / 18.00 | 17.75 |
| frames ready → detailed p50 / p95 / max, > 100 ms | 10.7-13.5 / 17.5-20.6 / 30-33 ms, 0 | 9.6-10 / 20.7-23.6 / 47-58 ms, 0 | — |
| tour: ready → detailed max, > 100 ms | 66.1 ms, 0 | 61.8 ms, 0 | — |
| upload per frame p95 / max | 0.9-1.1 / 1-2 ms (1.6 MB) | 1.9-2.3 / 3.8-5.2 ms (4.56 MB) | — |

| walker-template, Mac Safari | before | after | after, `?stream=0` |
|---|---|---|---|
| first frame | 4.59 / 4.26 s | 4.72 / 4.70 s | 4.70 s |
| scene-ready | 9.69 / 11.27 s | 11.14 / 10.93 s | 14.61 s |
| fully detailed | 13.90 / 15.49 s | 19.02 / 18.85 s | 14.62 s |
| MB (decoded) at scene-ready / detailed | 15.76 / 24.35 | **7.98** / 23.70 | 23.43 |
| frames ready → detailed p50 / p95 / max, > 100 ms | 17-18 / 25-33 / 104-137 ms, 1 | 17 / 26-28 / 88-107 ms, 0-1 | — |
| tour: ready → detailed max, > 100 ms | 176 ms, 2 | 102 ms, 1 | — |

What it says:
- **Bytes before scene-ready**: B2 13.40 → 6.07 MB (wasm + JS 4.10, everything else 1.97: bases, low textures, low
  atlases 0.07, `.wehf` 0.32); walker-template 11.68 → 5.48 MB. The B2 atlases: 3.88 MB PNG → 2.10 MB brotli as BC7
  (2.04 as ASTC) with their mips, loaded after scene-ready; low variants 71 KB for all six.
- **Time to scene-ready**: Chrome −1.3…−1.5 s (B2), −0.7 s (walker-template); Safari B2 −2…−4 s; Safari
  walker-template unchanged within its run-to-run spread (9.7-11.3 → 10.9-11.1 s). On this link scene-ready is no
  longer bound by the download: after the first frame it is the governor's 2 s warm-up, the MSAA decision, then the
  scatter's bases and their pipelines (Safari: 3.7 s from the lock to scene-ready on walker-template). Before the
  ordering fix above Safari was 5 s *slower* than main on walker-template; that is why the scatter now waits for the
  lock.
- **Fully detailed** comes ~1 s later in Chrome (B2 +1.0 s, walker-template +1.8 s) and 3-5 s later on Safari
  walker-template: the terrain's levels now arrive one request at a time after scene-ready instead of all at once
  before it, and the atlases after it. Total bytes are slightly lower (B2 26.2 → 24.8 MB).
- **Frames**: no frame over 100 ms between scene-ready and detailed in Chrome (max 21.5 ms static, 50-62 ms in the
  tours). Safari keeps its occasional 100-140 ms frame with no CPU, pipeline or decision behind it, before and
  after (ADR 0025 "Left"); B2 static runs: 0 over 100 ms after, 0-1 before. The terrain's finest level is now merged
  after scene-ready as one 4.56 MB page (it used to be merged behind the veil): 4.5-6.9 ms on the Mac.
- **Release core** (wasm + JS, brotli; budget 6 MB): walker-template 4 422 857 → 4 425 772 (+2.9 KB), B2 4 280 199 →
  4 284 791 (+4.6 KB).
- **Collisions / ground**: the grid is the one the runtime used to build (same code, same finest-level vertices),
  quantized to 0.55 mm. `we-cluster heightfield` reports how far the finest vertices are from the grid as read back:
  B2 terrain mean 3.8 cm, max 29 cm (a 0.39 m cell averages the vertices inside it; this is the old heightfield's
  own error, unchanged). Walker, physics ground, poses and scatter read the same `Heightfield` as before; the
  snapshots of every pose show the camera above the ground and the trees on it.

**Look** (`we snapshot`, 640×360, `water=0`, FLIP mean of the streamed frame vs the `?stream=0` frame of the same
build; "noise" = a second `?stream=0` run vs the first):
- walker-template, Mac Safari: start 0, cabin 0, lake 0, forest 3.4e-5, overview 1e-6 (bit-identical but for a few
  pixels);
- walker-template, Mac Chrome: start 3.6e-4, cabin 6.4e-4, lake 9.2e-4, forest 3.4e-4, overview 8.5e-5; noise 2.4e-4,
  1.3e-4, 4.4e-4, 2.9e-3, 5.3e-5 (Chrome was not deterministic between two `?stream=0` runs that day);
- B2, Mac Safari: start 1.9e-4, porch 6.3e-4, inside 2.3e-3, lake 1.2e-2, forest 1.0e-4, overview 3e-6; noise 0, 5.0e-4,
  1.1e-3, 3.6e-3, 3.2e-4, 1.7e-4;
- B2, Mac Chrome: start 9.6e-4, porch 1.7e-3, inside 6.9e-3, lake 2.1e-2, forest 1.5e-3, overview 2.6e-3; noise 6.4e-5,
  5.6e-4, 8.3e-4, 8.4e-3, 6.2e-4, 1.9e-4.
B2's larger values are its time animations, as in ADR 0025 (a streamed snapshot is taken later): the heatmaps of
`lake` are the moon glints on the water and nothing else, `inside` a uniform change of the lamp-lit walls (flicker),
`overview` faint bands on the water at the bottom edge; nothing on terrain, trees or impostors. They are 2-8× the
`?stream=0` noise of the same day, so B2 is "no geometry difference seen", not "equal to noise".

## Left / risks
- **Spatial chunks (goal 3) not done.** A page is still a whole level of an asset, and the unpinned terrain made the
  largest page that is merged after scene-ready bigger: 4.56 MB raw (2.06 MB brotli) in one frame. Fine on the Mac
  (≤ 7 ms); the phone profiles budget 1 MB of upload per frame, and "at least one page per frame" lets this one
  through whole. Needs chunking of large meshes (also for 16-bit quantisation, ADR 0004) or a split of big pages into
  sub-pages uploaded over several frames, and a check on the iPhone.
- **Not measured on the iPhone** (not allowed in this task). To check there: no decode hitch when a full atlas is
  swapped in after scene-ready (the reason they were behind the veil, ADR 0021), the 4.56 MB terrain page, and the
  time between MSAA lock and scene-ready (WebKit compiles the scatter's pipelines there).
- **Scene-ready is now bound by the governor**, not by bytes, on a 20 Mbit/s link: 2 s warm-up + MSAA decision
  before the scatter is even requested. On a fast network that is ~0.3-0.5 s more than loading everything in
  parallel would take. A decision that does not need a GPU measurement of the real scene (or a prefetch of the
  scatter's assets during the warm-up) would remove it.
- **Fully detailed is later** (one level per request for the terrain); requesting two levels ahead for a mesh whose
  `want` is large would shorten it.
- **Atlas need** is "always, after scene-ready": the streamer does not look at how large the impostors are on
  screen, and atlases are never evicted. UASTC of per-texel leaf normals + depth is lossy (mean error ~8/255 on a
  64 px test atlas at quality 0; coverage alpha ~1-2/255); the smallest mips (one texel per frame) share 4×4 blocks
  between frames.
- `.wehf` is 16-bit with a running difference (B2: 516 KB raw, 320 KB brotli); a 2D predictor gave 291 KB, a
  coarser step more. A rotated terrain's grid is resampled, not exact.
- Old assets (PNG atlases, no `.wehf`) keep the old behaviour and cost; `we-cluster atlas` / `heightfield` upgrade
  them in place without rebuilding the meshes. The PNGs can be deleted afterwards (they are no longer referenced, but
  `we build` would still copy them to dist).
