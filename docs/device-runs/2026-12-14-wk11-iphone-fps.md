# iPhone 11 (iOS 27.2.1 Safari), 2026-12-13/14: wk11-fps (30 fps for benchmark B)

Port 4360, Wi-Fi, `profile=iphone-11` unless stated. Decision record: `docs/decisions/0021-iphone11-30fps.md`.
B = `bench/walker/we` (Nightwalk), T = `examples/walker-template`, O = `spikes/ocean`.
"release" = `we build web --release` (wasm-opt); "web-fast" = `we build web` (the A/B builds; GPU numbers match
release, CPU ~1 ms higher). Fixed-rung runs: `gov=0&level=N&frames=600|900`; `passes=1` where `pre/main/post` shown.
`frame` = p50 / p95 / max ms on the sampled frames; `>100` = frames over 100 ms after scene-ready.

## Baseline: main bbaf880 (release)
| run | frame | GPU p50 / p95 | pre / main / post | shadow tris/frame | rung | >100 |
|---|---|---|---|---|---|---|
| player view, tour 1 | 34 / 46 / 56 | 26.2 / 34.5 | — | 633 k | 13/13, MSAA 4× locked at the veil | 0 (max 68) |
| player view, tour 2 | 32 / 41 / 52 | 22.6 / 26.7 | — | 643 k | 13/13, MSAA dropped to 1× at the veil | 0 (max 52) |
| `level=12&upscale=off` | 30 / 40 / 45 | 19.3 / 28.2 | 7.23 / 8.84 / 1.87 | 611 k | 12 | 0 |

The iphone-11 profile on main (`upscale: Off`, `msaa: 4`) decides MSAA at the loading veil: in tour 1 the governor
was not yet ≥ 3 rungs down at the veil, so 4× stayed for the whole session.

## Lever by lever (web-fast)
### Spot shadow far plane = light range (render.rs)
| `level=12&upscale=off&passes=1` | frame | GPU | pre | shadow tris |
|---|---|---|---|---|
| main (release) | 30 / 40 | 19.3 / 28.2 | 7.23 | 611 k |
| range plane (3 runs, before pipelining) | 27 / 31 · 27 / 37 · 27 / 32 | 16.5 · 16.6 · 16.7 | 1.51 · 1.53 · 1.55 | 93 k · 113 k · 95 k |

### TAA resolve variants (`level=12&upscale=taa&passes=1`)
| variant | frame | GPU p50 | post |
|---|---|---|---|
| no TAA | 27 / 31 | 16.5 | 1.80 |
| full (`taav=0`) | 35 / 46 | 22.6 | 10.10 |
| lean (`taav=1`) | 28 / 40 | 18.3 | 3.50 |
| copy floor (`taav=3`) | 27 / 36 | 16.9 | 2.05 |
| lean, pipelined | 24 / 29 | 17.5 | 3.07 |
| lean + Catmull-Rom history (`taav=2`), pipelined | 25 / 29 | 18.9 | 4.20 |
| lean, present without sharpen (`taap=1`), pipelined | 23 / 28 | 17.2 | 3.16 |

### What serialized CPU and GPU (`frame_pipeline` probe)
Main / before the fix, every frame (`level=12`): callback 9 ms, `submit_to_done` 18 ms, `done_to_next_raf` 0 ms,
`overlap_share` 0.11. Trace excerpt (ms from the first callback: rAF ts, start, end, submit, GPU done):
`[0,0,9,9,28] [28,28,37,37,56] [56,56,66,66,86]` — each callback starts when the previous GPU work completes.

| experiment (`level=12` or the final rung 5) | frame | overlap share | note |
|---|---|---|---|
| `raf=task` (frame in a task after the rendering update) | 11–17 / 36–37 | 0.95–0.98 | the rendering update blocks ~24 ms; 2 engine updates per canvas texture: rejected |
| pipelined rendering, L12 no TAA (`pipelined=1` vs `0`) | 22 / 26 vs 27 / 32 | 0.08 vs 0.12 | submit 4–5 ms into the callback instead of 9 |
| final rung, release, `pipelined=1` vs `0` | 23 / 26 vs 27 / 30 | | |
| final rung, release, `gputime=0` (no frame timer) | **18 / 20 / 34** | **1.0** | the GPU of frame n runs under frame n+1's CPU |
| final rung, `gpuend=compute` | 23 / 27 | 0.09 | the swapchain end pass is not the cause |
| final rung, timer every 4th / 8th / 16th frame | 18 / 25 · 18 / 25 · 18 / 24 | 0.77 · 0.88 · 0.94 | iPhone profiles: every 8th |

### Shadow cache: refit cascades re-cached in the same frame
| `level=8&passes=1` | frame | GPU p50 / p95 | pre p50 / p95 |
|---|---|---|---|
| Direct, then Rebuild next frame (2 runs) | 28 / 40 · 28 / 40 | 20.0 / 33.9 · 20.1 / 31.7 | 2.87 / — · 2.83 / 16.97 |
| Rebuild at once | 28 / 34 | 19.9 / 22.2 | 2.53 / 4.43 |

### Rung costs after lean TAA + pipelining (timer every frame, `passes=1`)
L0 40 / 51 (GPU 28.7 / 34.2) · L4 34 / 45 · L6 29 / 41 · L8 28 / 40 → 28 / 34 after the re-cache fix · L8 fog off
26 / 37 · L10 26 / 32 · L11 25 / 30 · pinned `res 0.67, LOD 3, 1024, 1 cascade, fog low, refl low, TAA` 33 / 41
(GPU 23.6 / 25.5) · pinned the same at 0.6 / LOD 4: 29 / 37.

### The frame after scene-ready
| build | runs | frames > 100 ms after ready |
|---|---|---|
| main (wk10 doc) | 4 | 105–153 ms once in 2 runs |
| pipelined + lean TAA, before the atlas gate (it6) | 2 (player + L8) | 107 / 120 ms (CPU 27 / 67 ms) right after ready; 132 ms in L8 |
| with the atlas gate + tour pre-placement | 11 tours / fixed rungs + two 5-min runs | 0 (max 33–56 ms) |

## Player view (`profile=iphone-11&frames=1800`, governor on)
| build | frame | GPU p50 / p95 | rung reached | >100 |
|---|---|---|---|---|
| main bbaf880, release (2) | 34 / 46 · 32 / 41 | 26.2 / 34.5 · 22.6 / 26.7 | 13/13 | 0 · 0 |
| pipelined + lean TAA, old ladder (it6) | 26 / 38 | 17.3 / 25.0 | 13/13 | 2 |
| + re-cache + atlas gate, old ladder (it8) | 26 / 36 | 17.3 / 20.4 | 12/13 | 0 |
| + start 0.6 / LOD 4, 5-rung ladder, budget 26 (it9, 2) | 25 / 32 · 26 / 32 | 17.7 · 17.1 | 5/5 | 0 · 0 |
| same, release (2) | 25 / 31 / 48 · 25 / 31 / 46 | 18.0 / 24.9 · 17.9 / 25.2 | 5/5 | 0 · 0 |
| same, release, 5 min (12 000 frames) | 25 / 30 / 49 | 20.1 / 21.7 | 5/5 | 0; GPU live 362 MB, peak 384 |
| + timer every 8th, start 0.67 / LOD 3, 7-rung ladder (web-fast, 2) | 18 / 25 · 19 / 27 | 15.8 / 19.3 · 16.2 / 19.8 | 4/7 · 3/7 | 0 · 0 |
| **final, release (2)** | **18 / 24 / 37 · 18 / 25 / 38** | 15.6 / 18.5 · 15.6 / 18.4 | 1/7 · 2/7 | 0 · 0 |
| **final, release, 5 min (16 000 frames)** | **17 / 25 / 40** | 13.9 / 18.3 | 4/7 | 0; GPU live 369 MB, peak 476; errors 0 |

Final player view settles at res 0.67–0.55, LOD 4 px, shadow 1024/512, 1 cascade, fog low, reflections low, lean TAA
(main: res 0.5, LOD 8 px, shadow 512, fog off, no AA or MSAA 4×). Render-world CPU (`cpu_render_split_ms` p50):
views 1, prepare 2, graph + submit 1 ms. Draw calls 81 (main 87). Core 4.18 MB br (main 4.17).

## Image (`we snapshot`, 7 poses, 640×360, on the phone)
Knobs pinned to what each player view settles at; FLIP mean of 7 poses (`we-diff`).

| set | knobs | vs max (fog off) | vs max (fog low) |
|---|---|---|---|
| main | res 0.5, LOD 8, shadow 512, 1 cascade, fog off, MSAA 4, refl low, bilinear upscale | **0.091** | — |
| first retune (rung 5) | res 0.5, LOD 8, shadow 512, fog off, lean TAA | 0.090 | — |
| **final** | res 0.6, LOD 4, shadow 1024, 1 cascade, fog low, refl low, lean TAA | 0.119 (the fog itself) | **0.066** |
| max + fog low vs max | res 1, LOD 1, 2048, 2 cascades, MSAA 4 | 0.086 | 0 |

Per pose, main vs max / final vs max+fog: start 0.058 / 0.042, cabin 0.127 / 0.096, interior 0.079 / 0.051,
lake 0.098 / 0.070, forest 0.146 / 0.114, moonlake 0.081 / 0.056, overview 0.049 / 0.035. Main vs final directly:
0.116 (lake 0.188, moonlake 0.156: the fog). All 7 poses captured in every set (the phone, pipelined rendering on).
References: scratchpad only (not committed).

## Other games on the final build
| game | query | frame p50 / p95 / max | GPU p50 / p95 | rung | >100 ms | GPU memory live / peak |
|---|---|---|---|---|---|---|
| T, tour 1 | `profile=iphone-11&frames=1800` | 21 / 27 / 34 | 16.3 / 20.6 | 0/7 | 0 | — |
| T, tour 2 | same | 21 / 27 / 39 | 17.2 / 21.1 | 0/7 | 0 | — |
| O | default (`frames=1800`; profile auto = iphone-15) | 17 / 21 / 26 | 15.0 / 15.5 | 0/15 | 0 | — |
| O | `gov=0&ocean=medium&frames=1800` | 17 / 21 / 30 | 14.8 / 15.5 | 0 | 0 | — |
| O | `profile=iphone-11&frames=1800` | 17 / 19 / 23 | 12.5 / 13.1 | 0/7 | 0 | — |

T on main (wk10 doc): 36 / 43. O: ocean medium, 172 k triangles, 12 waves, render 555×1005 of 828×1500.
Template and ocean are workspace members without `[package.metadata.we]`: `we build web` from their folders writes
the workspace-root `dist/` (each build overwrites the other's).

## Failures
- 2 of ~50 phone runs died while loading: `getMappedRange` 0 of 262 144 B, `RangeError: Length out of range of
  buffer` (WE-0008/0005), GPU live ~275 MB, raf 3 at 18.7 s; one on the build before pipelining (raf experiment),
  one after (L4). Re-runs passed. Known iOS behaviour (ADR 0020).
- `we snapshot` without TAA and without `upscale=` captures at the internal resolution (320×180 at res 0.5): pass
  `upscale=off` to compare with 640×360 references.
