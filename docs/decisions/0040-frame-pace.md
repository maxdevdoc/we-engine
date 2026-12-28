# 0040. A hot phone draws at an even 30 fps instead of an uneven 60

Date: 2026-12-28. Status: accepted.

## Question
The coffee game felt jerky on sharp camera turns. Turning costs nothing extra; after a minute or two iPhone 11 gets hot,
CPU and GPU both slow down, and frames that need 14-20 ms alternate between one refresh and two. Half the resolution
did not cure it (19 % of frames late against 21-39 %). The owner asked to lower the frame rate with the temperature.

## Decision
- **The temperature is not available**: Safari has no API for it (`PressureObserver` is Chromium only). The engine
  judges by the effect, late frames, whatever caused them.
- `FramePace::Auto` is the default. Two 5 s windows in a row with 12 % of frames or more over 25 ms: draw every second
  refresh. The first 10 s after scene-ready are not judged (late assets).
- After 90 s the full rate is tried. If the first bad window comes within 60 s the try failed and the next wait is
  twice as long (at most 12 min); so a hot phone does not flip between rates.
- Only on 60 Hz screens (best median interval 14-25 ms) and device profiles that aim at 30 fps, i.e. phones. On desktop
  profiles the quality governor defends 60 fps.
- The rate is held in the page's `requestAnimationFrame` wrapper: a skipped refresh runs no engine code at all, so it
  also lets the phone cool. The decision is made once per rAF timestamp: all callbacks of a frame stay together.
- `FramePace::Full` / `Half` for a game, `?pace=` for a run. Measurements with `?gov=0` or `?knobs=`, poses and
  snapshots stay at the full rate.
- With `Half` on a 60 fps profile the governor divides intervals by two, or it would lower quality for a chosen rate.

## Measured
Coffee game (all works running, camera turning 150 degrees in 0.3 s every second), iPhone 11, iOS Safari, `web-fast`,
one after another on a warm phone, governor on; 4560 frames from 60 s after scene-ready.

| run | neighbouring frames that differ by 8 ms or more | frames over 42 ms | governor at the end |
|---|---|---|---|
| `pace=full` 1 | 1379 (30 %) | 171 | rung 1 |
| auto 1 | 384 (8 %) | 47 | rung 0 |
| `pace=full` 2 | 1484 (33 %) | 248 | rung 6, 414x750 instead of 555x1005 |
| auto 2 | 457 (10 %) | 60 | rung 0 |

Auto went to the half rate 60-70 s after scene-ready with 18-19 % of frames late, tried the full rate 90 s later and
was still on it when the run ended. While at the half rate 4-6 % of neighbouring frames differ by 8 ms or more. Single
stalls stay in both (max 158-268 ms in auto, 190-280 ms in full): their cause is not the pace and is not known yet.
In an earlier run of the same day the try at the full rate failed after 40 s and the next wait was 180 s.

Mac (M1 Pro), `spikes/ocean`, `?pace=half`: Safari p50 33 / p95 37 ms, Chrome on a 120 Hz screen 33.4 / 36.7 ms, governor at
rung 0 in both. Hence 28 ms as the least time between drawn frames: 25 would be exactly three refreshes of 120 Hz.

## Consequences
- `Time::delta` can double in the middle of a game: everything must move by time, not by a fixed step per frame.
- 30 fps is less fluid than a true 60, and input is answered up to one refresh later.
