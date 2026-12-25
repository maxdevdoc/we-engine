# Fractal: the polygon benchmark

How many polygons the engine holds, and at what cost. The scene is one asset: a Mandelbulb of 0.5 M triangles
(`we-cluster gen --kind bulb`), detailed at every scale and closed. It is repeated on itself: every bulb carries smaller
ones on its poles, `depth` levels deep. No textures, no fog, one directional light with shadows, and the quality governor
is off, so the numbers are about triangles only.

| depth | bulbs | source triangles |
|---|---|---|
| 1 | 1 | 0.5 M |
| 2 | 7 | 3.5 M |
| 3 | 37 | 18.5 M |
| 4 | 187 | 93.4 M |
| 5 | 937 | 467.9 M |

```sh
sh tools/gen-assets.sh                               # web/assets/bulb.wecl, 14.5 MB, generated
we build web --release
python3 tools/bench.py --device mac-chrome --out r.json   # 5 runs, about 2 minutes; also mac-safari, win-chrome, iphone:<id>
we snapshot --device mac-chrome --port 4421 --query depth=4   # the five views as PNG
```

`we run --query depth=3` runs one depth (default 4).

## Reading the table
- Every run flies one lap over the same five views, tied to the 1200 sampled frames (`?tour=lap`): slow and fast
  devices, and two versions of the engine, draw the same pictures.
- **source** is what the scene holds, **drawn** is what the cluster LOD left of it at an error of 1 px (p50 over the lap).
- **frames with drops** must be 0. Otherwise a buffer was full, part of the picture is missing and the row says nothing.
- `--query gov=1` gives the governor back (what a game would show), `--query knobs=lod:2` measures a coarser LOD.
- Compare runs from one machine, browser and window size, with nothing else drawing.

## Results
Mac with an Apple M1 Pro (profile `mac-m1`), 2026-12-25, iteration build (`web-fast`), 1 px threshold, MSAA 4x, one run each.

Chrome, 2400x1490:

| depth | source, M | drawn, M | fps | frame p50 / p95, ms | GPU p50 / p95, ms | CPU p50, ms |
|---|---|---|---|---|---|---|
| 1 | 0.50 | 0.41 | 120 (display limit) | 8.3 / 10.1 | 6.5 / 7.0 | 3.5 |
| 2 | 3.50 | 1.49 | 120 (display limit) | 8.3 / 10.1 | 6.4 / 7.1 | 3.5 |
| 3 | 18.48 | 3.61 | 119 | 8.4 / 11.1 | 8.0 / 15.9 | 3.6 |
| 4 | 93.39 | 7.03 | 98 | 10.2 / 17.6 | 11.9 / 21.5 | 4.0 |
| 5 | 467.93 | 10.91 | 65 | 15.3 / 26.3 | 20.9 / 47.8 | 4.7 |

Safari, 2648x1614 (depth 3: 2648x1454):

| depth | source, M | drawn, M | fps | frame p50 / p95, ms | GPU p50 / p95, ms | CPU p50, ms |
|---|---|---|---|---|---|---|
| 3 | 18.48 | 3.57 | 53 | 19.0 / 31.0 | 19.8 / 28.4 | 4.0 |
| 4 | 93.39 | 7.76 | 34 | 29.0 / 50.0 | 32.7 / 49.2 | 5.0 |
| 5 | 467.93 | 12.32 | 26 | 39.0 / 70.0 | 46.2 / 69.3 | 5.0 |

Phones: not measured yet.
