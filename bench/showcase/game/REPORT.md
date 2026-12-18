# Night camp: report

Built by an agent from `bench/showcase/PROMPT.md` using the docs for models (`llms.txt`), the `we` CLI and its hints.
Nothing under `crates/` was read and the engine was not changed. Milestone 1 = walk, fire, weather, firewood goal;
milestone 2 = sword and shield, spiders. The report is the agent's, written into the repository by the lead.

**Not verified:** nobody has played it by hand; the HUD and the touch buttons were never seen on a screen and touch
input was never exercised. The release numbers of milestone 2 are one small edit behind the code (the facing cone
was removed from the sword hit test afterwards; rendering untouched). Milestone 2 was not run on a phone.

## What is there

**Milestone 1**
- Ranger on the engine's third-person walker: walk, run, jump, sit on the bench (E), stand up on move.
- Clearing by a lake: 835 cluster-LOD pines, 70 rocks, 750 undergrowth instances, the camp as one merged cluster
  asset. 3.39 M source triangles.
- Light: `Fire` with a shadowed light, moon plus `Sky::moonlit()`, a lantern, `Water`, height fog.
- Weather on keys 1-4, a touch button, or `?weather=`. Rain soaks the ground and halves the fire; snow tints the ground.
- Goal: 5 glowing firewood bundles grow the fire, then "You made it through the night".
- DOM HUD and two touch buttons (USE, weather). Sound: the engine's wind, crickets, rain and steps.

**Milestone 2**
- Sword in `hand_r` and shield on `lowerarm_l` through `Prop` + `BoneSocket`, with the offsets from the docs example.
- Attack: `Sword_Regular_A` on the upper body with a hit window. Block: `Idle_Shield_Loop` while held. Input comes
  from `WalkInput::attack/block`; `action_buttons: true` turns on the engine's ATK/BLK touch buttons.
- Seven spiders (`Character` + `Mover`), every other one 1.35x bigger with 2 hit points, at lairs on an arc 19-21 m
  from the camp. They hunt when the player is within 9 m, or within 16 m and outside the firelight; they bite through
  a hit-window event, 2.3 s apart.
- Firelight tie-in: the light radius is 4.5 + 9.5 x fire strength (7.4 m dying, 15.4 m roaring; rain shrinks it).
  Spiders stop at the rim and back out when the fire grows.
- Dead spiders hold the death pose and return at their lair after 25 s while the night is not won.
- Hero: 5 hit points, `Hit_Chest` reaction, 1.3 s of safety after a bite; blocking while facing the spider stops the
  bite; sitting by the fire heals 1 point per 3 s. At 0: `Death01`, "The spiders got you", E restarts at the camp edge.
- At most two bundles are carried, so the goal takes at least three trips. A cool unshadowed spot light on the
  camera makes the hero readable in clear views.

## Numbers
Release build, default tour, governor on, `wood=5`; no run reported errors. The Mac was shared with other builds
(load average 8 to 49), so Mac numbers are noisy.

| Device | Milestone | Weather | Frame p50 / p95 ms | GPU p50 / p95 ms | CPU p50 ms | Rung | Scene-ready |
|---|---|---|---|---|---|---|---|
| iPhone 11 (real, Wi-Fi) | 1 | clear | 17 / 22 | 14.5 / 15.6 | 8 | 0 | 9.6 s |
| iPhone 11 | 1 | snow | 17 / 22 | 14.5 / 15.5 | 8 | 0 | 11.3 s |
| iPhone 11 | 1 | fog | 17 / 22 | 14.5 / 15.8 | 8 | 0 | 7.1 s |
| iPhone 11, 9000 frames | 1 | rain | 17 / 22 | 14.3 / 15.6 | 8 | 0 | 4.4 s |
| Mac Chrome emulating iphone-11 (estimate) | 1 | clear / rain | 8.3-8.4 / 9.4-9.7 | 6.0 / 7.3-7.5 | 6.0 | 0 of 10 | 1.6-1.7 s |
| Mac Chrome emulating iphone-11 (estimate) | 2 | clear | 8.3 / 9.4 | 5.8 / 7.1 | 7.0 | 0 of 10 | 1.7 s |
| same, fight drill (7 spiders converging) | 2 | rain | 8.3 / 9.4 | 5.6 / 7.8 | 6.9 | 0 of 10 | 1.7 s |
| Mac Chrome, 3024x1654 | 2 | clear | 9.2 / 12.5 | 9.4 / 10.8 | 8.7 | 12 of 18 | 4.2 s |
| Mac Safari, 2648x1538 | 2 | clear | 18.0 / 22.0 | 8.7 / 13.1 | 12 | 11 of 18 | 6.1 s |

- iPhone 11: `errors: []`, no frame over 100 ms after scene-ready, GPU memory peak 178-188 MB; one of six loads
  (the first rain run) died with WE-0005 "Script error." and passed when repeated.
- Cost of milestone 2 on the emulation: CPU p50 6.0 -> 7.0 ms, draw calls 76 -> 118, GPU unchanged.
- Release core 4.36 MB brotli (milestone 1: 4.34), 72.6 % of the 6 MB budget. Bytes at scene-ready 5.96 MB in 97
  requests (was 5.65 MB in 75), of which 4.17 MB is core; fully detailed 23.7 MB.
- `we report --profile iphone-11 --emulate` (milestone 1): p95 9.4 ms (budget 33.3), budgets pass, 12 substitutions,
  mean FLIP 0.071; the most visible substitution is reflections high -> low (FLIP 0.062).
- Full quality on the Mac without the governor: GPU p50 22.6 ms; fog high -> medium saves 7.0 ms, resolution 0.75
  saves 6.7 ms, the fire's shadow 2.0 ms.

## Tests
- Goal (`selftest=1&tour=0`): three trips with the two-bundle limit, "Fire is roaring", end message, hearts in the HUD.
- Fight drill (`selftest=fight&tour=0`, 30 s, the hero only swings): 3 kills, 4 bites, alive on 1 hit point (with
  the facing cone, before the fix: 1-2 kills, 5 bites, dead).
- Not tested: block, death -> restart, healing while sitting, spider respawn, spiders backing out of a growing
  fire, the ATK/BLK touch buttons and whether they overlap USE and weather.

## Counts
| | milestone 1 | milestone 2 |
|---|---|---|
| wall clock | ~1 h 25 min (35 min cold release build) | ~54 min (11 min release build) |
| `we build web` | 11 (1 failed: WE-0113) | 9 (1 failed: a borrow error) |
| `we run` / `we snapshot` runs | 22 / 7 | 16 / 5 |
| game code | 504 lines | +285 lines (`combat.rs` 246) |
| claimed done and was not | 0 | 0 |

Wrong when first seen: the night far too dark; an empty bench in the seated pose; red bushes and a plant inside the
camera; the fight self-test also triggering the goal self-test; the sword almost never hitting; a near-black
`spiders` snapshot.

## Engine doc gaps and bugs
1. No HUD, text or UI API, and no game-defined touch buttons (worked around with DOM elements through `js_sys::eval`).
2. `we-cluster build --foliage <glob>` matches nothing on the Quaternius pines, even with `'*'`; the docs do not say
   what the glob is compared with. Repro: `we-cluster build Pine_1.gltf -o p.wecl --foliage '*' --no-textures --json`.
3. The `character` feature needs a lock update (WE-0113); `llms.txt` now says so.
4. `governor.ladder` and `governor.start_level` are documented but absent from the `we run` JSON.
5. No documented way to start one knob lower than the profile: `start_fog` only raises.
6. The governor walks to the bottom when GPU time does not respond on a loaded machine.
7. A free pose cannot place the player; writing the walker's `Transform` works only outside a pinned pose; neither
   is documented.
8. Sharing one texture set across several `.wecl` files is not described.
9. No "many glTF -> one asset" option (a 332-line glTF merger was written); the `gltf` feature is named, not described.
10. `Water` shows no moon disc or glitter path. `Sky` is documented only with the ocean.
11. Defaults are not in the docs (`Atmosphere`, `Fire::campfire()`, `ThirdPerson`).
12. `we run --device mac-safari` failed once with WE-0302 (hidden window).
13. `we snapshot --query` works but is undocumented.
14. No fire sound and no documented way to add one.
15. `.gitignore` from `we new` misses `*.glb`; the repo's `assets-src/` rule does not match a symlink.
16. `.cargo/config.toml` from `we new` holds an absolute local path.
17. The documented blade sweep does not reach the documented spider: the slash is at chest height, the spider is
    0.3 m tall. The game adds a distance test (anything within 2 m during the hit window).
18. `ThirdPerson::facing` cannot be steered in live play; there is no "face this point" for an attack.
19. Where the ATK/BLK touch buttons sit is not documented, nor whether they can be moved or styled.
20. `Mover`: `go_to`'s return value has no signature in the docs; teleporting by `Transform` and how movers avoid
    each other are not mentioned.
21. No flee/avoid helper and no way to read a light's reach.
22. No per-`Character` tint or emissive: the spider is dark on dark at night.
23. `CharacterEvent` carries the entity and clip but no target.
24. A `Character`'s state in a ground pose (`play` + `seek`) worked, though the docs promise it only for free poses.
25. `we-cluster prop` drops the kit's vertex-colour tint.

## What the snapshots show (`shots/`, Mac Chrome, 640x360)
**Strong:** `camp-rain` (streaks, rings on the wet glossy ground, fire glow, moon), `camp-fog` (moon halo, layered
silhouettes), `sit-by-fire`, `lake` (moon, mirrored tree line, canoe), `camp-clear` and `forest` (the hero readable
with hood, shield and sword).

**Weak:** `spiders` is dim (grey-blue spiders on dark ground; the scene does not sell a fight); in rain the hero is
mostly a silhouette; the follow light lifts the ground in front of the camera; stylized solid pines with no moon
shafts; no moon or fire in the lake; a plain plank lean-to; a toy canoe; snow as a ground tint only; rain under the
roof. Combat feel is unjudged: no hit effects, sounds or knock-back; the slash hits all around; spiders only walk
and bite.

## What would make it better, from the engine side
A HUD and touch-button API; a "face target" for the third-person body; per-character tint and emissive; a hit test
that suits low enemies; hit feedback (sparks through the particle pipeline, a sound); a working foliage path for kit
trees; moon and fire reflected in `Water`; light shafts at medium fog; weather occlusion under roofs; a snapshot
mode at a chosen governor rung.
