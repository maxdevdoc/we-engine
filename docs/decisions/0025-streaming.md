# 0025. Streaming of cluster levels and texture mips by visibility

Date: 2026-12-14. Status: accepted (default on; `?stream=0` / `we build web --no-stream` for A/B). Branch `wk12-stream`
(off main ea58f6d). Goal C3 (ROADMAP): first frame fast, the rest by visibility, no frame over 100 ms.

## Question
Benchmark B2 (night cabin + forest, 55.8 M source triangles) downloaded the whole scene before scene-ready: 27.3 MB
brotli for an ASTC client (meshes 10.95, textures 8.19, impostor atlases 3.88, wasm 4.23). Scene-ready took 2.7 s on
Mac Chrome, 5.8 s on Mac Safari, 14.5 s on iPhone 11 over Wi-Fi. The owner's note: streaming does not fix frame time;
this is about load time and memory, and frame time must not get worse.

## Decision

**Files, not ranges.** `we build web` (default) runs a streaming pass over dist before brotli
(`crates/we-cli/src/stream.rs`):
- every `.wecl` becomes a **base** (an ordinary `.wecl` with the coarsest levels: all DAG roots and at least
  `--stream-base` = 1/16 of the mesh's GPU bytes, plus a stream section with the full level table) and one **page**
  per finer level, `<stem>.L<level>.weclp`. Layout and merge code are one file shared by `we build` and the runtime,
  `crates/we-clusters-bevy/src/wecl_layout.rs`; format in [wecl.md](../formats/wecl.md#стриминг-база-и-страницы-решение-0025);
- every `.wetex` variant gets a **low** KTX2 (`*.low.ktx2`: top mips dropped down to 128 px, the remaining mips
  byte for byte), the manifest lists the low files and `full <stem>.full.wetex` (the original manifest).

HTTP range requests over one file were rejected: dist is precompressed (brotli ×2.8 on `.wecl`), and ranges over a
`Content-Encoding: br` body address compressed bytes. Per-page files keep brotli, work with every static host and
with the PWA service worker's cache, and need nothing from `we serve`. The format's coarse→fine level order made
this cheap: a resident set of levels is a prefix of every section, so cluster records keep their absolute offsets
and every intermediate state is itself a valid `.wecl` (tested: `crates/we-cluster/tests/stream_layout.rs`, terrain /
rock / tree with foliage + impostor: split → merge every page → sections bit-identical to the source, the same cut;
every intermediate state covers each resident path exactly once; evicting gives back the previous bytes).

**Runtime** (`crates/we-clusters-bevy/src/stream.rs`, main world, every frame):
- **geometry by screen-space error.** The selection shader already had the streaming rule of ADR 0004 (finest
  resident level `k` = leaves). It now gets `k` in the batch uniform and counts per (view, batch) `want` = clusters
  of level `k` whose own error still projects over the LOD threshold (the cut needs level `k-1`) and, near the memory
  budget, `keep` = clusters of level `k+1` that refine into `k` (level `k` in use). The counters ride on the existing
  stats readback (2 more words per args slot; `ARGS_BYTES` 96 → 112). An asset with `want > 0` gets its next page
  requested, most-wanted first, at most `max_requests` in flight; frustum-culled instances are never dispatched, so
  this is by visibility, with the frustum of every view (main, shadow, reflection) that selects;
- **merge + upload budget.** A loaded page is merged (`WeclAsset::grow`) when the per-frame upload budget allows (at
  least one per frame). The GPU asset (`GpuWecl::prepare_asset`) copies the old resident prefix of each buffer GPU→GPU
  and writes only the new level from the CPU, so a page costs its own bytes, not the whole mesh again;
- **textures by distance.** From the nearest visible instance using a texture: pixels per metre on screen vs texels
  per metre of the low variant (triplanar: `uv_scale`; UV-mapped: UV range over the mesh diameter). Over
  `texture_need_ratio` (0.25, i.e. with a 4× margin for UV density variation and anisotropic filtering) the full
  manifest is loaded and swapped in under the same `Handle<Image>` (the material bind group follows the texture id);
- **memory cap.** Over `gpu_budget_bytes` the finest level (or full texture) unused for longest (and for at least
  `linger_s` = 5 s) is dropped (`WeclAsset::shrink`, GPU copy of the shorter prefix; the low image comes back);
- **pins.** `ClusterStreaming::pin(id)`: loaded whole before scene-ready, never evicted. The facade pins the terrain:
  its finest positions build the `Heightfield` that places the scatter, poses and the walker. Building it from a
  coarse level would move every tree between streamed and non-streamed runs;
- **detail after scene-ready.** Until scene-ready only bases, low textures and pins load (`hold_detail`), so the
  coarse scene gets the whole bandwidth; then detail by visibility.
- Cached shadow maps are re-rendered when a level of a caster arrives (asset level count is part of the static set).

**Knobs and report.** Profile `streaming: (upload_kb_per_frame, gpu_mb, max_requests)` (phones 1 MB/frame, 384 MB;
Mac 4 MB, 1 GB; estimates except where measured below), page flags `?stream=0`, `?streamkb=`, `?streammb=`,
`?streamhold=0`. `we run` → `scene.stream`: MB / requests / ms at `first_frame`, `scene_ready` and `detailed` (first
frame after scene-ready with nothing wanted, requested or in flight), `streaming_frames` (frame p50/p95/max and count
over 100 ms between scene-ready and detailed), `upload_ms`, pages, textures, `resident_mb` / `full_mb`, evictions,
GPU live MB; stage beacon `stream-detailed`. Bytes are measured in the page (resource timing, compressed body
sizes). `we budget` takes WE-0505 (download) from `scene.stream.scene_ready.mb` when present. A page or full texture
that fails is WE-0516 (the asset keeps its coarser level). Snapshots wait until the view is fully detailed.

**Network shaping for measurements.** `we run|snapshot|serve --net <Mbit/s>[,<ms>]`: the dev server sends static
files through one shared link of that bandwidth, after that latency per response.

## Measurements

Dev Mac (M1 Pro), benchmark B2 copied from `bench-b2` (55.8 M source tris, 520 trees, cabin 149 K), `we build web
--release` of this branch (streaming default) vs the same game built on main ea58f6d ("before"). Network: `we run --net
20,40` = 20 Mbit/s (2.5 MB/s) shared link + 40 ms per response from the dev server, a phone on home Wi-Fi (iPhone 11
measured B2 at ~2 MB/s effective). `tour=0` = camera stays at the first pose (startup); "tour" = the 6-pose tour, 600
sampled frames. Times from navigation; MB = compressed bodies received (resource timing, Chrome; **Safari reports
decoded sizes**, so its MB are larger and only comparable among Safari runs). GPU MB = the page's estimate of live
buffers + textures (render targets dominate). One run each unless noted; the machine had other agents' builds
(load 4-10).

| Mac Chrome 157, tour=0 | before | streaming (default) | `?stream=0` (same build) |
|---|---|---|---|
| first frame | 3.07 s | 2.93 s | 2.96 s |
| scene-ready (coarse) | 13.33 s | **8.10 s** | 12.30 s |
| fully detailed (nothing wanted / in flight) | = scene-ready | 13.81 s | 12.30 s |
| MB before first frame | 4.07 (wasm+JS) | 4.09 | 4.09 |
| MB at scene-ready | 25.95 (all of it, computed from dist, BC7) | **13.40** | 22.64 |
| MB when detailed / total | 25.95 | 26.01 / 26.01 | 22.64 / 29.25 |
| frame p50 / p95 / max after ready | 8.4 / 10.3 / 20.3 ms | 8.3 / 10.4 / 13.0 ms | 8.3 / 10.1 / 10.8 ms |
| frames ready → detailed: p50 / p95 / max, > 100 ms | — | 8.4 / 11.1 / 19.2 ms, 0 | — |
| upload (merge + GPU write) per frame p95 / max | — | 1.1 / 2.2 ms (largest page 2.7 MB) | — |
| GPU live / peak MB | 798 / 1062 | 787 / 1076 | 793 / 988 |
| streamed data resident / if all resident | — | 35.5 / 41.9 MB | 28.9 MB |

| Mac Chrome, tour | before | streaming |
|---|---|---|
| scene-ready / detailed | 13.24 s / — | 8.07 s / 13.99 s |
| frame p50 / p95 / max (sampled) | 10.0 / 12.9 / 16.4 ms | 10.0 / 13.0 / 17.2 ms |
| frames over 100 ms after ready | 0 | 0 (streaming phase max 24.7 ms) |

| Mac Safari 26, tour=0 | before | streaming | `?stream=0` |
|---|---|---|---|
| first frame | 4.73 s | 4.43 s (4.35-4.43 in 3 more runs) | 4.41 s |
| scene-ready | 19.41 s | **12.43 s** (10.9-13.3 in 3 more runs) | 18.39 s |
| detailed | — | 19.55 s (18.1-20.5) | 18.77 s |
| MB (decoded) ready / total | — | 17.5 / 33.0 | 30.1 / 36.9 |
| frame p50 / p95 after ready | 17 / 19 ms | 17 / 20 ms | 17 / 19 ms |
| frames > 100 ms after ready | 0 | 1 of 4 runs: one 129 ms frame (CPU 10 ms, no pipeline, no decision; the other 3 runs: 0, streaming max 30-77 ms) | 0 |
| upload per frame p95 / max | — | 2 / 3 ms | — |
| GPU live / peak MB | 519 / 628 | 665 / 782 | 493 / 679 |

| Mac Safari, tour | before | streaming |
|---|---|---|
| scene-ready / detailed | 18.90 s / — | 12.30 s / 19.66 s |
| frame p50 / p95 / max | 17 / 21 / 31 ms | 17 / 22 / 29 ms |
| frames > 100 ms after ready | 1 (118 ms: 6 new pipelines at a new pose) | 1 (116 ms: the same pipeline creation) |

Release core (wasm + JS, brotli): 4 256 343 → 4 279 604 bytes (+23.3 KB, +0.5 %), budget 6 MB.

What scene-ready still downloads in B2 (13.4 MB): wasm + JS 4.1, impostor atlas PNGs 3.7 (scene-ready waits for them,
ADR 0021: decoding them later cost 105-153 ms frames on iPhone 11), the pinned terrain 3.3 (heightfield), bases of the
other 11 meshes and low textures ~2.3. The rest (12.6 MB) follows by visibility in ~6 s on this link. From the first
pose nearly everything is close enough to be wanted, so "detailed" ends up near the full size; the memory and byte
savings are larger for scenes the camera does not see at once.

**Memory cap** (Chrome, tour, `?streammb=20`, below what the views need): 35 evictions, 60 pages merged (27 re-loads),
no frame over 100 ms (max 68 ms), resident stays at what the current views need (35 MB: the pinned terrain alone is
9 MB raw) — the cap evicts what is unused for 5 s; it cannot go below the current need.

**Look** (`we snapshot`, 640×360, FLIP vs the `?stream=0` frame of the same build; `water=0` because animated water
differs run to run):
- walker-template (deterministic, noise 0-8e-5): start 3e-5, cabin 0-9e-5, forest 0-4e-5, overview 5e-5; lake 7.6e-4
  (in the planar water reflection; not root-caused, below the 0.001 gate);
- B2, Mac Safari (the noise run of `?stream=0` is bit-identical here except start 6e-5): start 6e-5, porch 1.2e-4,
  inside 9.7e-4, lake 3.3e-3, forest 1.1e-4, overview 1.9e-4. The lake difference is only the moon glints on the water,
  an animation of time: a streamed snapshot waits until the view is detailed, so it is taken later (the heatmap is
  glint dots, nothing on geometry); inside is a faint lamp flicker;
- B2, Mac Chrome (noise of two `?stream=0` runs: start 4.6e-4, porch 2.2e-4, inside 2.1e-3, lake 3.4e-3, forest
  1.1e-4, overview 1.7e-4): streamed start 5.1e-4, porch 0, inside 1.4e-3, lake 5.2e-3, forest 2.5e-4, overview
  1.0e-3 — within the run-to-run noise of this scene.

Three bugs this found on the way, fixed: cached shadow maps did not notice an alpha-masked texture being swapped (tree
shadows from the 128 px leaf mask stayed), `StandardMaterial`s kept the low texture in their bind group (now touched
on a swap; textures no cluster mesh uses always get their full version), and the readback word of `want` was off by
one.


## Left / risks
- **Impostor atlases** (3.7 MB PNG in B2) still load before scene-ready; making them KTX2 with mips (offline) would let
  them stream like other textures without the iPhone decode hitch.
- **Terrain pin**: 3.3 MB before scene-ready for the heightfield. A heightfield written by the build (or taken from a
  level that is in the base, identically in both modes) would remove it.
- **Granularity is a whole level of an asset.** A big single mesh (terrain chunk, cabin) gets its finest level as one
  page (up to 2.7 MB here) even if only a corner needs it; chunking large meshes (also needed for 16-bit quantisation,
  ADR 0004) is the fix. Requests are one level at a time per asset (an RTT per level).
- **Texture need** is a distance estimate with a mean UV density (×8 for foliage cards, 4× margin); a texel-density
  feedback from the shader would be exact. The low variant has 128 px; textures used only by Bevy meshes always load
  full.
- Not measured on the iPhone (not allowed in this task): phone budgets (1 MB/frame, 384 MB) are estimates. The
  Safari 129 ms frame (1 of 4 static runs) is unexplained (CPU 10 ms; a GPU-side allocation of a grown buffer or a
  texture is the suspect) and should be checked on the phone.
- Eviction thrashes when the budget is below what the views need (re-downloads); no hysteresis beyond `linger_s`.

