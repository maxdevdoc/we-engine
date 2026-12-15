# 0028. Occlusion culling of clusters with a depth pyramid (HiZ), two passes, exact

Date: 2026-12-15. Status: accepted (default `Auto`; see "Left"). Branch `wk13-hiz`.

## Question
Inside the cabin of benchmark B2 most of the cluster triangles the frame draws are forest behind the walls: the
selection (`select.wgsl`) culls by frustum and picks the LOD cut, nothing knows about occluders. How much does
culling them save, on which devices, and can it be done without ever dropping a visible cluster (no popping when
the camera turns, no readback)?

## Decision

**Two passes per main view, exact.** `ClusterSettings::occlusion_culling` (`Off | On | Auto`, page flag
`?hiz=0|1|auto`):
1. `select_clusters` tests each cluster of the cut that passed the frustum against **last frame's** depth pyramid
   with last frame's camera. Not hidden there: drawn now (early pass, as before). Hidden, or off last frame's
   screen: deferred to the candidate list `cands` (cluster, instance).
2. The early cluster draw and Bevy's opaque pass run. `hiz.wgsl` rebuilds the pyramid from **this frame's** depth.
3. `select_late` tests every candidate against the new pyramid with this frame's camera. Hidden: culled, and it
   cannot have changed a pixel (its bounding sphere is behind depth that is already in the buffer). Else it gets a
   slot and indices after the early ones; `finalize_late` writes a second `drawIndexedIndirect` and the late pass
   (after Bevy's opaque pass, before the transparent one) draws them.

So a cluster is dropped only when this frame's own depth hides its sphere; last frame's pyramid only decides
*when* a cluster is drawn. A fast turn makes the late pass larger, never the picture wrong. No readback is used
for the decision.

- **Pyramid**: `r32float`, level 0 a power of two per axis ≤ half the viewport, 32..=512, each texel the farthest
  depth (reverse-Z minimum) of every depth pixel and MSAA sample it overlaps; mips are 2×2 minima down to 4 texels.
  Plain fullscreen render passes with `textureLoad` (no storage textures, no filtering): nothing beyond what the
  iPhone adapter reports.
- **Test** (`hiz_test`): screen rectangle of the sphere from the tangent lines (Mara & McGuire 2013; CPU mirror
  `hiz_rect` with a unit test against Bevy's projection), the mip where it covers ≤ 2×2 texels, nearest depth of
  the sphere against the farthest of those texels. A sphere that reaches the near plane is drawn early: it is the
  nearest geometry, i.e. the best occluder, and deferring it kept the cabin walls out of the pyramid (fixed in
  this branch: before the fix the walls occluded nothing).
- **Not tested**: shadow views, mirrored views (planar reflections), orthographic cameras, the non-indexed path,
  impostor billboards (2 triangles each). The shadow cache and the reflections are untouched.
- **Streaming** (ADR 0025): a cluster that wants a finer level asks for it only once it is known to be on screen
  (drawn early or by the late pass), so hidden clusters do not pull pages in.
- **Report**: `scene.occlusion {mode, active_share, clusters_tested_p50, clusters_deferred_p50, clusters_late_p50,
  clusters_culled_p50, triangles_culled_p50, triangles_late_p50, triangles_late_max, gpu_pyramid_ms, gpu_late_ms}`.

**`Auto` (the default) turns it on only where it was measured not to lose:**
- only in views **without MSAA**. The late pass is one more render pass over the view's colour and depth; with 4x
  MSAA loading and storing them again cost more than the culled triangles saved (table below);
- and it suspends itself for 120 frames, then probes for 8, while the culled share of the cluster triangles stays
  under 5 % (open scenes).

`On` forces it in every eligible view (A/B, scenes that are mostly indoors at MSAA).

With occlusion culling on, the early cluster pass no longer resolves MSAA (the late pass draws into the same
target and resolves it): one resolve per frame less than the first version of this branch had.

## Measurements

Poses pinned (`pose=…&tour=0`), governor off (`gov=0`), 400 sampled frames, `hiz=0` and `hiz=1` runs interleaved.
"GPU" = whole-frame `gpu_ms.p50`, "frame" = `frame_ms_p50`.

**iPhone 11 (iOS Safari 27.2), B2, profile `iphone-11` (MSAA off, 555×1059), 3 runs each, engine rev
`70d32fda495fc2a7`** (this branch before the two MSAA changes, which do not touch a view without MSAA):

| pose | | `hiz=0` | `hiz=1` | culled |
|---|---|---|---|---|
| inside | GPU ms | 19.9 / 19.9 / 19.7 | 18.7 / 18.6 / 18.6 | 473 K of 921 K triangles |
| | frame ms | 23 / 23 / 23 | 22 / 22 / 22 | |
| | `cam0.main` ms | 15.1 / 15.2 / 14.9 | 13.4 / 13.1 / 13.0 | |
| porch | GPU ms | 19.0 / 18.9 / 18.9 | 18.4 / 18.6 / 18.7 | 415 K of 776 K |
| | frame ms | 22 / 22 / 22 | 21 / 21 / 21 | |
| | `cam0.main` ms | 13.9 / 13.8 / 13.8 | 12.8 / 13.1 / 12.9 | |

No errors in 12 runs. Half of the triangles gone is −1.2 ms GPU inside and −0.3 ms on the porch (−1 ms a frame in
both): the main pass of this phone is not bound by the triangles behind the walls. The number that started this
work ("without trees the main pass is 9.8 ms, not 16–18") removed the visible trees too and does not carry over.

**Mac M1 8 GB (macOS 27.2.1), B2, profile `iphone-11`, 2 runs each, same engine rev.** GPU ms:

| browser | pose | `hiz=0` | `hiz=1` | culled |
|---|---|---|---|---|
| Safari 27.2 | inside | 12.7 / 12.2 | 10.9 / 11.0 | 395 K of 1.02 M |
| Safari 27.2 | porch | 20.0 / 14.1 | 13.5 / 13.9 | 303 K of 1.16 M |
| Chrome 158 | inside | 10.7 / 10.0 | 10.0 / 10.6 | 311 K of 963 K |
| Chrome 158 | porch | 11.1 / 13.6 | 11.0 / 11.1 | 297 K of 1.04 M |
| Chrome 158 | forest | 9.6 / 9.6 | 9.9 / 9.8 | 101 K of 691 K |

The Mac was loaded by other work during these runs (load average 15–30); 20.0 is most likely an outlier. Within
noise in Chrome, about −1.5 ms in Safari inside.

**MSAA, Mac M1 Chrome 158, walker-template, pose `overview`, max quality, 1720×946, 5 interleaved pairs, engine rev
`7573d557e3eca0ea`** (with the early resolve removed). Frame ms (the GPU percentile was too noisy on the loaded
machine; the frame time was stable):

| MSAA | `hiz=0` | `hiz=1` | culled |
|---|---|---|---|
| 4x | 58.5 / 61.2 / 62.8 / 61.4 / 62.7 | 65.4 / 67.8 / 68.7 / 69.1 / 68.6 | 194 K of 4.15 M |
| 1x (`knobs=msaa:1`) | 54.4 / 56.3 / 56.3 / 56.0 / 57.1 | 55.5 / 55.8 / 55.2 / 55.5 / 57.7 | 218 K of 4.15 M |

+6.6 ms a frame at 4x in every pair, nothing at 1x. Hence `Auto` skips multisampled views. (That the cost is the
reload and store of the multisampled attachments is an inference from this table, not a separate measurement.)

**Picture**: `we snapshot` in Mac Chrome, B2, `hiz=1` against a `hiz=0` reference: FLIP 0.0 on `inside`, `porch`,
`forest`, `overview` (pinned poses).

## Left
- **A moving camera on a device**: only pinned poses were measured and compared. The design draws every cluster
  this frame's depth does not hide, so turning cannot drop one, but the size of the late pass during a fast turn
  (`triangles_late_max`) and its cost on the phone are not measured.
- **Open poses on the phone** (`forest`, `overview`): not measured; `Auto`'s 5 % rule is tuned on nothing but the
  Mac numbers above.
- **`gpu_pyramid_ms` is not usable**: it reports 6–8 ms on the phone and 16–21 ms on the Mac at max quality while
  the whole frame got faster or slower by 1–2 ms. The pass markers on Apple GPUs evidently include work of
  neighbouring passes; decide by A/B of the whole `gpu_ms` (as llms.txt says for every pass marker).
- `Auto` decides by the culled share, not by measured time. A rule on measured GPU time would need the whole-frame
  timer, which lives in the facade, not in `we-clusters-bevy`.
- With MSAA the late pass could be avoided only by drawing the late clusters inside Bevy's opaque pass; not tried.
