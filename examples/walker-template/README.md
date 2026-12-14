# Walker Template

A `we` game (Rust + Bevy 0.20 → WebGPU PWA). Engine checkout: `../..` (relative to this folder). Read `../../llms.txt` first.

## Loop (every step prints JSON with `--json`; failures carry `WE-xxxx` + `hint`)
```sh
sh tools/gen-assets.sh                                  # once: cluster-LOD meshes + PBR textures -> web/assets/
we build web                                            # debug wasm -> dist/ (add --release for numbers that count)
we run --device mac-chrome --port 4410 --json           # opens the page, tours the poses, returns frame_ms p50/p95, gpu_ms, scene{}
we snapshot --device mac-chrome --port 4410 --ref shots/ref --update-ref   # first time: store reference PNGs
we snapshot --device mac-chrome --port 4410 --ref shots/ref               # later: FLIP diff vs references
we budget --profile iphone-15 --report last             # pass/fail vs the device budget, WE-05xx with hints
cargo run                                               # native window (WASD, mouse, Shift, F)
cargo run -- --pose cabin --out shots/cabin.png         # native snapshot
```
Not done until: `we run` on the target device is `ok:true` with numbers inside the budget, and the
snapshots of every pose were looked at (open the PNGs in `.we/snapshots/<run>/`).

## Files
- `src/main.rs` — the game: poses, terrain, moon, walker, then `populate` once the heightfield exists.
- `web/` — standard PWA shell (index.html, manifest.webmanifest, sw.js, icons). No logic to add there;
  if you rename the crate, rename `walker_template.js` / `walker_template_bg.wasm` in index.html.
- `web/assets/` — `.wecl` cluster meshes (+ impostor atlases `.wetex`, terrain height grid `.wehf`) and `.wetex` textures (+ their `.ktx2`). Generated, not committed.
- `ASSETS.md` — where every asset comes from and its license (CC0 / procedural only); add a row per new asset.
- `Cargo.toml` — `[package.metadata.we] poses` = the default pose list for `we snapshot` (keep in sync with PoseCatalog).

## Page flags (`we run --query 'k=v&..'`; native: `cargo run -- --k v`)
`pose=<name>` pin the camera · `snapshot=1` capture PNG (`w=&h=`, default 640×360) · `profile=iphone-15` ·
`gov=0` governor off · `level=N` start rung · `frames=600` sampled frames · `tour=0` no auto tour · `hud=1` stats ·
`water=0|1|2` flat / sky / planar reflection · `fog=off|low|medium|high`.
