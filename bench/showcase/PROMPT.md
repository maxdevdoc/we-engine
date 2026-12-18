# Showcase benchmark: the prompt

The task given to the agent (section "The game", verbatim). The agent may use only the engine's documentation for
models (`llms.txt` / `llms-full.txt`), the `we` CLI and the error hints it prints; not the engine sources.

## The game
**"Night camp"** — a third-person walk around a lakeside forest camp at night, made to show what the engine can do visually on a phone.

- **Player**: the ranger character, third-person orbit camera, walk / run / jump; can sit down by the fire (a key / touch button near the fire: sit animation on a log or stool, stand up on move).
- **Place**: a clearing by a lake in a dense conifer forest (hundreds of trees through the engine's cluster-LOD path), rocks, stumps, fallen logs, ferns; a camp: campfire in a stone ring with logs to sit on, a tent or a small plank hut (no CC0 log cabin was found — build a simple one from planks/logs or use a tent), a table/crate/lantern/axe/pot props, a canoe at the shore if it fits the style.
- **Light is the point**: the campfire (flames, embers, smoke, flickering warm light with shadows of the character, logs and props), moonlight through the trees, a lantern at the hut/tent, reflections of fire and moon in the lake, fog over the ground and water.
- **Weather**: a visible, obvious way to switch clear / fog / rain / snow (keys 1-4 and a touch button cycling them; `?weather=` in the URL for snapshots); rain rings on the lake; wind direction consistent between smoke, rain and snow. The fire should visibly struggle in heavy rain (lower intensity) if the engine lets you.
- **A little goal so it is a game, not a viewer**: e.g. the fire is dying — collect 5 pieces of firewood lying around the clearing (glowing softly or marked) and bring them to the fire; each one makes it bigger/brighter; with all five the camp is fully lit and a short "you made it through the night" message appears. HUD: firewood count, weather name. Keep it small but finished.
- **Controls**: desktop WASD + mouse, Shift run, Space jump, E interact; phone: left stick, right-half orbit, buttons for jump / interact / weather. Whatever the engine's third-person controller already provides should be used as is.
- **Sound** (optional, if the engine's audio makes it cheap): fire crackle, rain, steps.
- **Targets**: Mac Chrome and Safari 60 fps; iPhone 11 (iphone-11 profile) 30 fps with no errors; warm load to scene-ready within a few seconds. Budget your triangles, lights (shadowed lights are expensive: the docs give per-profile limits) and textures accordingly; let the quality governor do its job and add the `effects` rung if the docs tell you how.

## Milestone 2 (added while milestone 1 was in progress; waits for engine support)
Combat: the hero carries a sword and shield; 5–8 spider enemies lurk at the forest edge, approach when the player is
near or leaves the firelight, attack in melee and shy away from a bright fire (the bigger the fire, the safer the
camp). Hero: attack (key / mouse button + touch button), block with the shield, a few hit points, hit reaction;
spiders die in 1–2 hits with a death animation. HUD: health. No inventory, no levels.
