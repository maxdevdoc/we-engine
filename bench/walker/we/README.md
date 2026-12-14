# Nightwalk

Benchmark «Бродилка», attempt B: a night forest walker on the `we` engine (Rust + Bevy 0.20 → WebGPU PWA).
Engine checkout: `../../..` (relative to this folder). Report: `REPORT.md`, assets: `ASSETS.md`.

## Run
```sh
export WE_CARGO=<cargo or the mirror wrapper>          # optional
sh tools/gen-assets.sh                                   # ~10 s: procedural meshes -> web/assets/*.wecl
we build web --release                                   # dist/ = static PWA (slow: fat LTO); drop --release to iterate
we serve --port 4440                                     # http://localhost:4440 (or --https for the phone)
we run --device mac-chrome --port 4440 --json            # automated tour + numbers
we snapshot --device mac-chrome --port 4440 --update-ref # PNG per pose -> .we/snapshots/<run>/
```
The crate is its own Cargo workspace (it lives inside the engine checkout but must not touch its root
Cargo.toml); `.cargo/config.toml` points at the engine's `target/` so Bevy is compiled once.

Controls — desktop: click (pointer lock), WASD/arrows, mouse, Shift run, F flashlight.
Phone: left half = stick, right half = drag to look, round button = flashlight.

## Files
- `src/main.rs` — the game: poses, sky/moon/stars, water, cabin + lights, forest, ground cover, mist, report.
- `src/terrain.rs` — world layout + `ground(x, z)`; shared by the game (walkable heightfield) and the asset tool.
- `tools/assetgen/` — dependency-free Rust tool writing every mesh as .glb; `tools/gen-assets.sh` builds .wecl.
- `web/` — PWA shell from `we new` (unchanged).

## Page flags (A/B measurements)
Engine: `pose=`, `gov=0`, `level=N`, `tour=0`, `fog=off|low|medium|high`, `hud=1`, `profile=`.
Game: `grass=0`, `ferns=0`, `mirror=0` (no reflected world), `winlights=0`, `bloom=0`, `sky=0`, `stars=0`,
`skycolor=0`, `water=0`, `shscale=N`.
