# 0034. The polygon benchmark is a fractal; the walker benchmark and the demo game are gone

Date: 2026-12-25. Status: accepted (the owner's decision). Last commit with the old benchmark and the game: `7f99ca2`.

## Question
`bench/walker` compared whole games written by agents from one prompt, and `bench/showcase/game` was a trial game. Both
mix polygons with textures, fog, water and game code, so a change in the cluster path was hard to see in their numbers.

## Decision
`bench/fractal`: one Mandelbulb mesh of 0.5 M triangles, repeated on itself 1 to 5 levels deep (0.5 M to 468 M source
triangles), no textures or fog, governor off, a table of drawn triangles, fps, GPU and CPU time per depth.

- **Mandelbulb, not a Menger sponge.** The sponge was tried first: the simplifier cannot close its holes, so every
  triangle was still drawn from 32 radii away. The bulb has detail at every scale and simplifies: of 499,392
  triangles, 495 K are drawn at 1.5 radii, 116 K at 16, 1.9 K at 128 (1 px at 1080p).
- **Instances of one mesh**: a 14.5 MB download at any depth, so the depth changes the triangle load and little else.
- **`?tour=lap`** (engine): the camera makes one lap over the sampled frames. The default tour runs on the clock,
  5 s per leg, and a sample of 600 frames saw one leg at 120 fps and four at 30 fps: different views, not comparable.
- **`scene.overflow_frames`** (engine): sampled frames in which clusters were dropped. `overflow` holds the last frame only
  and missed drops earlier in a run.

## What it found on its first run
The runtime stopped at 4,194,304 triangles per batch and dropped the rest without a warning, while the profiles
`mac-m1` and `desktop-mid` allow 8 M and 10 M. The cap now is never below the profile's `max_triangles`. Phone profiles
(0.8 to 2 M) are unaffected.

## Consequences
- Roadmap goal Ц8 (three.js against the engine, judged by the walker) is replaced by this benchmark.
- The CC0 character sources, their lock and the fetcher moved to `spikes/character`, their only user; packs that only
  the game used left the lock.
- Older records and device runs still name `bench/walker` and `bench/showcase`: read them at `7f99ca2`.
- Numbers: `bench/fractal/README.md`. Not measured on a phone yet.
