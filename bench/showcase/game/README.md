# Night camp

A third-person walk around a lakeside forest camp at night, on `we` (Rust + Bevy 0.20 → WebGPU PWA).
The fire is dying: find the five softly glowing bundles of firewood around the clearing and bring them to the fire.
Every bundle makes it bigger and brighter; with all five the camp is lit and you made it through the night.
Seven spiders lurk at the forest edge. They come for you when you are close or outside the firelight, and they do
not step into the light: the bigger the fire, the wider the safe circle. You carry a sword and a shield, have five
hit points, and can carry two bundles at a time. Sitting by the fire heals.

Engine checkout: `../../..`. The prompt this was built from: `../PROMPT.md`.

## Run
```sh
../tools/fetch-assets.sh                 # once: CC0 sources -> ../assets-src (git-ignored)
sh tools/gen-assets.sh                   # once: web/assets/ (cluster meshes, textures, the ranger); ~1 min
we build web                             # -> dist/
we run --device mac-chrome --port 4391 --json
we snapshot --device mac-chrome --port 4391        # poses from Cargo.toml -> .we/snapshots/<run>/*.png
we serve --port 4391                     # play: http://localhost:4391/
```

## Controls
| | Desktop | Phone |
|---|---|---|
| move / look | WASD, mouse (click the page first) | left stick, drag on the right half |
| run / jump | Shift / Space | — / round button |
| use (pick up, feed the fire, sit on the bench) | E | USE button |
| attack / block (hold, facing the spider) | left mouse or J / right mouse or K | ATK / BLK buttons |
| weather: clear, fog, rain, snow | 1 2 3 4 | weather button (cycles) |

Moving or jumping stands up from the bench. Rain soaks the ground and halves the fire; snow settles on the ground.

## Page flags
`weather=clear|fog|rain|snow` · `wood=0..5` (bundles already in the fire) · `day=1` (bright light, to check assets) ·
`selftest=1&tour=0` (plays the goal without input; result in `scene.selftest`, HUD text in `scene.hud*`) ·
`selftest=fight&tour=0` (stands in the dark by a lair and keeps swinging; result in `scene.fight`, `scene.bites`) ·
`touchui=1` (show the touch buttons on a desktop) · `tune=0` (stock governor ladder) · the engine's own flags (`../../../llms.txt`).

## Files
- `src/main.rs` — world, fire, weather, the firewood goal, sitting, pose states; `src/combat.rs` — sword and
  shield, spiders, hit points; `src/hud.rs` — HUD and the two extra
  touch buttons as DOM elements (the engine has no text/UI API).
- `tools/gen-assets.sh` — builds `web/assets/`; `tools/world.py` (height function), `tools/gen_terrain.py`,
  `tools/build_camp.py` (merges the camp into one glTF), `tools/gltfkit.py` (glTF reader/merger/writer, no dependencies).
- `shots/` — the final snapshot set (Mac Chrome, 640×360, the engine's fixed snapshot quality).
- `ASSETS.md` — what was used, with licenses.
