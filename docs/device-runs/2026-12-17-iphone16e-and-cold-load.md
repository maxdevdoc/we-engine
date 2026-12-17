# 2026-12-17: first runs on an iPhone 16e; cold-load series on the iPhone 11

Builds: branch `wk14-cold` (ADR 0029 + 0030), B2 (`bench/walker/we2`), `we build web --release --opt`, core
3.97 MB brotli (main: 4.30 MB). Phones on Wi-Fi with the dev CA trusted (`we run --device iphone:<udid> --port 4360`).

## iPhone 16e (A18, iOS 27.2.1), profile picked by the engine: `iphone-15`
| run | frame p50 / p95 / max ms | GPU p50 / p95 ms | CPU p50 / p95 ms | scene-ready | governor |
|---|---|---|---|---|---|
| tour 1 (`frames=1800`) | 20 / 36 / 83 | 16.9 / 32.3 | 8 / 10 | 7.9 s | rung 2, 6 decisions |
| tour 2 | 19 / 33 / 52 | 17.1 / 32.2 | 11 / 16 | 7.8 s | rung 6, 9 decisions |
| 5 minutes (`frames=15000`) | 23 / 37 / 80 | 21 / 28.3 | 8 / 10 | 6.3 s | rung 7, 16 decisions; thermal hold at 64 s |
| cold (`shadersalt`, `pipeprobe`) | 17 / 27 / 90 (600 frames) | 17.0 / 37.8 | 11 / 16 | **24.2 s** | |

- `errors: []`, no frame over 100 ms after scene-ready in any run. GPU memory peak 528-783 MB (the iphone-15
  profile starts at 4x MSAA, 2048 px shadows, 3 cascades).
- C2 (p95 <= 33.3 ms on the iPhone 15 class): 33-37 ms, i.e. at the line, not under it. From ~30 s the governor
  steps down repeatedly and several steps "bought nothing" (GPU clock scaling); a thermal hold fires at 64 s.
- An `iphone-16e` profile exists but the engine chose `iphone-15` here; not looked into.
- The first-ever load of the day (web-fast build, nothing cached): scene-ready 25.3 s.

## iPhone 11 (A13), profile `iphone-11`
- Tour (`frames=1800`), warm cache: frame 20 / 29 / 42 ms, GPU 18.9 / 23.7 ms, scene-ready 4.7 s, rung 0, no hitches.
- Without `?profile=iphone-11` the engine picked `iphone-15` on this phone too: frame 20 / 31 / 70, scene-ready 12.2 s.
- Cold-load numbers, the per-pipeline table and the main-vs-branch pairs: ADR 0030.
- One load in a back-to-back series died with WE-0005 (`RangeError: Length out of range of buffer`), the 9th page
  load in ~12 minutes; did not recur in the 17 loads after it (25-30 s pauses between loads).
