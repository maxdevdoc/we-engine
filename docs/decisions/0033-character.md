# 0033. Animated third-person character: Bevy glTF + animation behind `we/character`, offline `we-cluster character`

Date: 2026-12-17. Status: accepted. Not run on a phone: every number below is from a Mac (M1 Pro) and says so.

## Decision
1. **`ThirdPerson` is always in the facade; the animated model is a cargo feature.** `ThirdPerson` (controller,
   orbit camera with collision, capsule body) needs no new Bevy feature and costs every game ~11 KB brotli.
   `Character` (the component and its state machine) always compiles too, so documentation examples and games
   build with one feature set; its runtime is `we = { features = ["character"] }` =
   `bevy/bevy_gltf + bevy/bevy_animation + bevy/gltf_animation`. Without the feature a `Character` reports
   WE-0712 and draws nothing. The workspace Bevy list is unchanged (AGENTS.md: a feature there is paid by every
   game); `cargo build -p <game>` unifies features over that game's graph only, so walker-template is not affected
   (measured below). The price is the usual one for `we/gltf` and `we/audio`: one more Bevy feature set to compile.
   No `bevy_mikktspace` (tangents come from the tool) and no morph targets.
2. **The model is prepared offline**: `we-cluster character body.gltf --clips library.glb --keep a,b,c -o hero.glb`
   writes one `.glb` with one skeleton (the first mesh file's), one primitive per material, only the kept clips,
   and the textures as `.wetex` next to it (KTX2 in ASTC / BC7 / ETC2 / RGBA8 with mips, streamed low-then-full
   like every other engine texture; the material's glTF `extras.we_textures` names them). Vertices keep position,
   normal, UV 0, tangent, 4 joints `u8`, 4 weights normalized `u8`; rotations are normalized `i16`, constant
   tracks one key, scale tracks are dropped.
3. **Clips are retargeted by joint name in the tool, not at runtime.** The animation library is authored on a
   mannequin whose rest pose differs from the body's in bone lengths *and* rest rotations (spine_03 14°, neck 17°).
   Per frame the tool takes each joint's world-space rotation delta from the library's rest pose and applies it to
   the body's rest pose (`W' = W_anim * W_rest_src^-1 * W_rest_dst`, then back to local). Translation is kept only
   for `root` and `pelvis`, scaled by the pelvis height ratio. A mesh weighted to a joint the skeleton lacks, or a
   library sharing no joint name, fails in the tool ("skeleton mismatch"), not in the browser.
4. **The entity tree is built by the facade from the glTF assets** (`GltfNode` / `GltfSkin` / `GltfMesh`), not by
   Bevy's scene spawner: that one clones components through reflection and needs every component type registered,
   and `reflect_auto_register` is off in this engine for size (ADR 0002). The facade spawns joints with
   `AnimationTargetId` / `AnimatedBy`, one mesh entity per primitive with `SkinnedMesh`, and one `AnimationGraph`
   with every clip of the file under the root blend node.
5. **Locomotion is a blend, not a switch.** `speed` below `walk_from` = idle; above it the walk and run clips play
   together, both stretched to one cycle time `T = lerp(T_walk, T_run, a)`, with `a` chosen so that the blended
   stride over `T` equals the ground speed (`Character::speeds` = the speed each clip was animated for: 0.98 and
   5.36 m/s for the library's Walk_Loop and Jog_Fwd_Loop, from the root-motion variants: 1.3 m and 5.0 m per loop).
   `airborne` = the jump clip; `play` / `play_once().then()` override it. Weights ease over `fade` seconds.
6. **The controller sits on the existing walker**: `ThirdPerson` on a `Walker` entity keeps movement, footprints,
   the kinematic physics capsule, poses and the tour; it adds a body pivot that turns toward the movement, a jump
   (the body's arc only: the capsule stays on the ground, footprints are not jumped over) and pulls the walker's
   camera back along its view ray. The ray is cut by the heightfield (0.3 m clearance), by `Collider` footprints
   (analytic, 2D) and, with physics, by a Rapier ray against fixed bodies (dynamic ones are ignored so a crate does
   not pop the camera in). Pull-in is immediate, ease-out 6 m/s.
7. **Poses**: a `ground_pose` places the player (camera behind: the gameplay view, testable in snapshots); a free
   `pose` is the exact camera and leaves the body where it stood, with facing / altitude / `Character` state left
   to the game while pinned, so snapshots can show a chosen animation state. Pinned poses and snapshots hold every
   clip at `Character::seek` (default 0.4 s): the frame is deterministic.

## Measured
Builds: `we build web --release --opt` (wasm-opt 132, brotli q11), Mac M1 Pro, core = wasm + JS glue, brotli bytes.

| build | core brotli | |
|---|---|---|
| `examples/walker-template`, before the facade changes (same toolchain, this worktree) | 4 102 307 | |
| `examples/walker-template`, this branch (`ThirdPerson` + `Character` struct, no feature) | 4 113 059 | +10 752 |
| `spikes/character` without the feature (no `audio`, unlike the template) | 4 060 211 | |
| `spikes/character` with `we/character` | 4 380 302 | **+320 091** (+7.9 %) |

The feature is +0.32 MB brotli: the spike goes from 67.7 % to 73.0 % of the 6 MB budget (wasm after wasm-opt
18.77 -> 20.58 MB raw). A game with `audio` and `character` was not built; from the two deltas it would be about
4.43 MB (estimate).

Character download (the Superhero base body, 14 318 triangles, 8 483 vertices, 65 joints, 3 materials, 10 clips =
14.5 s at 30 fps, textures at 512 px; brotli as `we build` writes them):

| file | bytes |
|---|---|
| `hero.glb` (mesh + skin + clips) | 855 936 raw, **386 596** br |
| textures before scene-ready (low variants, 128 px, ASTC) | 111 526 br |
| textures streamed after (7 maps, ASTC) | 1 246 154 br (1 925 120 raw = GPU bytes with mips) |

Source for comparison: the library GLB alone is 15.9 MB zipped with 43 clips; the body's PNGs are 2048 px. At
`--max-texture 1024` the same seven maps are 7.2 MB of ASTC.

Frame cost, `spikes/character` release, automated tour (7 poses), `gov=0` (full quality, 2.3 M cluster triangles a
frame: the scene is GPU-bound far above the character's share), 600 frames, two runs each, interleaved. The other
agent's builds were running on the same Mac (load average 6-15): treat differences under ~0.5 ms as noise.

| Mac M1 Pro | frame p50 / p95 ms | GPU p50 / p95 ms | CPU p50 / p95 ms | draw calls p50 |
|---|---|---|---|---|
| Chrome, character | 23.5 / 25.0, 23.4 / 25.1 | 23.79 / 44.89, 23.72 / 44.89 | 5.3 / 6.1, 5.4 / 6.2 | 38 |
| Chrome, capsule (`hero=0`) | 23.5 / 25.0, 23.3 / 25.3 | 23.79 / 44.96, 23.72 / 44.76 | 5.1 / 6.0, 5.1 / 6.7 | 30 |
| Safari 26, character | 34 / 37, 34 / 37 | 27.86 / 32.40, 27.90 / 32.53 | 6 / 8, 6 / 8 | 36 |
| Safari 26, capsule | 34 / 38, 34 / 37 | 27.59 / 32.55, 27.57 / 31.34 | 6 / 9, 6 / 7 | 28 |

So on this Mac the character costs +0.2-0.3 ms of CPU (Chrome; Safari's clock is 1 ms), about +0.3 ms of GPU in
Safari and nothing measurable in Chrome, +8 draw calls (3 materials x main pass and shadow cascades), +10-36 MB of
GPU memory at peak. The first-person walker in the same scene (`fp=1`) is *slower* (Chrome GPU p50 28.5 / 27.8 ms,
Safari 40.4) because it carries the flashlight, which the third-person spike turns off: not a like-for-like row.

Pipelines, iphone-11 profile emulated in Mac Safari (`?profile=iphone-11&emu=828x1792&shaderdump=1&shadersalt=7`,
`pipeline_cost` test): 28 pipelines built with the character, 27 with the capsule. The character's are two:
- `pbr_opaque_mesh_pipeline`, skinned (91 KB of WGSL against 84 KB unskinned; 2d, 3d, depth 2d array, depth cube
  array: the same texture types as the unskinned one),
- `pbr_prepass_pipeline`, skinned, depth only (the moon's shadow maps; no texture).

The capsule run shows one less only because its unskinned prepass is the same pipeline other Bevy meshes already
use; a game with other `StandardMaterial` meshes in view has the unskinned pair as well, so the honest count is
**+2 pipelines** for a character lit by one shadowed directional light. No motion-vector or TAA variant appeared on
this profile. A shadowed spot or point light that reaches the character adds one more depth-only skinned variant
(Bevy keys the shadow pipeline by light type); that was not run. All three materials drew with that one main-pass pipeline
(one skinned `pbr_opaque_mesh_pipeline` in the trace). Mac Safari cold load of that run: scene-ready 3.2 s with the
character, 1.7 s with the capsule (one run each, not a statistic).

## The outfit with a cut head (`spikes/character`, `?hero=ranger`)
`we-cluster character Male_Ranger.gltf --head-from Superhero_Male_FullBody.gltf ...`: the outfit's skeleton, the
outfit (26 082 triangles, one material) plus the triangles of the base body whose vertices carry at least half
their weight on `Head` / `neck_01` (4 596), re-bound from the body's bind pose to the outfit's
(`v' = sum w_j B_outfit_j B_body_j^-1 v`; the two rest poses differ by up to 7 cm). 30 678 triangles, 27 865
vertices, 4 materials: `ranger.glb` 2 042 336 raw / 775 226 br, textures at 512 px 2 063 699 br ASTC (+169 664 low
variants). Eight snapshots in Mac Chrome (`shots/ranger/`): the head sits in the hood with no seam visible at
640x360, the outfit follows every clip without stretching. One Mac Safari run (web-fast build, `gov=0`): no errors,
40 draw calls. `--tint MI_Hair_1=2b1d14` darkens the brows: that pack's hair texture is grey, meant to be tinted.

## Not measured
- **Nothing ran on an iPhone.** By ADR 0030's iPhone 11 table an unskinned `pbr_opaque_mesh_pipeline` costs 2.2 s
  cold and depth-only prepasses 0.2-0.8 s, so the two skinned pipelines are an **estimate of 2.5-3 s** of cold
  compile there. Frame cost, skinning on the A13 and GPU memory on the phone are unknown.
- Foot sliding is not quantified. A 20 s scripted lap (`auto=1`: stand, walk 2.2 m/s, run 5 m/s through a curve,
  stop, sit, stand up) was recorded natively and its frames looked at: clips change without popping, the body
  turns into the curve, the sit sequence chains. At the walker's default 2.2 m/s the blend is 36 % jog and reads
  as a light jog with both feet briefly off the ground, not as a walk.
- The walk/run mix assumes both clips start on the same foot; that holds for this library by eye, not by test.
- Many characters at once (each is a full skinned draw per pass), camera collision against dynamic bodies and
  against cluster meshes without a `Collider` (a rock's real shape; trunks are 0.3 m circles while crowns are not
  colliders at all).
- The outfit variant below was only looked at (snapshots) and run once for errors; its frame cost, pipelines and
  release size were not measured. `--head-from` has no unit test.

## Combat additions (2026-12-18): props on bones, timed actions, movers, a second rig
Same feature, same ADR. Error codes after the rebase: WE-0710 unknown clip, 0711 not rigged, 0712 feature off,
new 0713 unknown bone.

1. **`BoneSocket { bone, offset }`** on any entity that is a child of a `Character` (or names one): once the model
   exists the entity is re-parented to that joint with `offset` as its local transform. Nothing runs per frame:
   Bevy's transform propagation carries it. An unknown bone is WE-0713 with the model's node names.
2. **`Prop`** = a static `.glb` drawn as plain Bevy meshes, made by `we-cluster prop` (node transforms baked,
   `--origin/--rotate/--scale` put the grip at the origin, textures as `.wetex`). By default it has the vertex
   layout and culling of Bevy's own primitives (no tangents, single-sided), so it draws with the pipeline every
   other `StandardMaterial` mesh uses.
3. **Actions**: `play_once(clip)` gained `.upper_body()`, `.hit_window(from, to)`, `.and_hold()`; state `hitting`,
   `progress`; `CharacterEvent { entity, clip, phase: HitStart | HitEnd | Finished }` as a Bevy message.
   Upper-body masking **is implemented**: every clip is in the graph three times (full, upper-only, lower-only;
   masks by joint group, split at `upper_from` = `spine_01`). While an upper-body action plays the mix runs
   separately for the two halves (legs: locomotion; upper body: the action, easing in and out against
   locomotion), and the playback position is handed between the full and the split nodes so nothing restarts.
   A model without that joint (the spider) plays actions on the whole body.
4. **`Mover { velocity, radius, turn_speed }`**: ground movement for non-player entities with the walker's rules
   (heightfield, `WalkArea` margin and `min_ground`, `Collider` footprints) plus separation from walkers and from
   each other, facing, and `Character::speed`. Movers must not carry a `Collider`: the physics bridge creates a
   footprint's static collider once, where it was spawned.
5. **Input**: `WalkInput::attack` (left mouse / J / touch ATK, pressed) and `block` (right mouse / K / touch BLK,
   held), filled by the engine and used by nothing in it; `ThirdPerson::action_buttons` shows the two touch buttons.
6. **Hit test stays game-side**: `sweep_hits(from, to, radius, target, target_radius)` (segment against sphere).
   The physics facade has ray casts (`we::advanced::Physics`, `rapier.cast_ray`) but NPC characters are not physics
   bodies, so an overlap query there would find nothing; the blade segment comes from the prop's `GlobalTransform`.
7. **Any rig**: a creature with its own skeleton and clips passes its file as mesh and as `--clips`; then every
   joint keeps its own translation tracks (the spider's feet are former IK targets under the root). `Armature|Clip`
   take names lose the prefix. For shared pipelines the tool now writes tangents for every character, gives a
   material without a normal map a flat 4x4 one, and can force sidedness (`--double-sided`).

### Measured (Mac M1 Pro, `spikes/character` release, `gov=0`, tour, 600 frames, 2 runs each; load average 4-9
while they ran: another session was encoding video)
| | Chrome frame p50 / p95 | Chrome CPU p50 / p95 | Chrome GPU p50 | Safari frame p50 / p95 | Safari CPU p50 | Safari GPU p50 | draw calls |
|---|---|---|---|---|---|---|---|
| hero alone | 21.2 / 23.1, 20.9 / 22.8 | 5.8 / 8.2, 5.7 / 6.4 | 22.2, 22.2 | 33 / 36, 33 / 35 | 7, 6 | 29.0, 29.1 | 36 |
| + sword and shield | 20.9 / 23.6, 21.0 / 22.8 | 5.8 / 7.4, 5.7 / 6.6 | 22.2, 22.2 | 34 / 36, 33 / 37 | 7, 7 | 29.1, 29.0 | 53-54 |
| + 8 spiders chasing and biting | 21.3 / 23.1, 21.4 / 22.9 | 6.5 / 7.2, 6.6 / 7.3 | 22.2, 22.0 | 34 / 36, 34 / 36 | 7, 7 | 29.1, 29.1 | 120 |

Eight animated spiders cost about **+0.8 ms of CPU** a frame in Chrome (0.1 ms each: animation of 39 joints, the
mover, skin upload) and +67 draw calls (two materials each, main pass and shadow cascades); the GPU time does not
move in this GPU-bound scene, and Safari's 1 ms clock shows the frame going from 33 to 34 ms. The props are within
noise. An earlier pair of runs under heavier load (6-40) gave the same differences.

Pipelines, iphone-11 profile emulated in Mac Safari (as above): hero alone 28; with sword and shield 29 (the
unskinned `pbr_opaque_mesh_pipeline` that any Bevy mesh in view needs; this scene's cabin was out of view in the
hero-alone run); with 8 spiders as well **29: the second rig adds no pipeline**. That needed the three tool changes
in point 7: before them the spiders built two more (a skinned main-pass variant without a normal map, and a
single-sided skinned depth prepass) and the double-sided props one more depth prepass.

Download, brotli (`we build web --release`): `spider.glb` 464 388 raw / 104 811 (2 712 triangles, 39 joints, 5 clips,
no textures); `sword.glb` 23 605 + textures 120 596 (256 px, ASTC; 34 221 before scene-ready); `shield.glb` 19 815 +
textures 298 114 (three materials; 90 415 before scene-ready); the hero with 18 clips (the 10 above plus
Sword_Attack, Sword_Regular_A, Sword_Block, Idle_Shield_Loop, Hit_Chest, Hit_Knockback, Death01, Roll: 27.4 s)
1 083 040 raw / 443 815. Release core of the spike on this branch (rebased onto the weather work, so not a delta
against the table above): 4 436 775.

Seen (snapshots `armed`, `armed_run`, `slash`, `spiders` in Mac Chrome, both bodies; a 16 s scripted fight recorded
natively): the sword sits in the right fist with the blade leaving on the thumb side, the shield lies along the
outside of the left forearm and clears it in idle and run; slashes while walking and running move the upper body
while the legs keep their gait; the spiders walk on their own rig and follow. A scripted fight in Mac Chrome
(`auto=fight`: stand and slash straight ahead every 2 s for 15 s) ended with `scene.kills` = 2 of 8 and the hero in
`Hit_Chest`: bites reach him through `CharacterEvent`, the blade test kills what it reaches (closest approach
0.65 m with a 0.85 m combined radius).

Not measured / not right: nothing on a phone; a dead spider holding its last frame (`and_hold`) was not picked out
in any frame looked at; the spider's walk speed (2.4 m/s at scale 0.22) is by eye, its feet
were not checked for sliding; spiders overlap each other visibly when eight crowd one target (separation uses one
radius per mover); `sweep_hits` tests the blade as it is each frame, not the volume swept between frames, so a very
fast blade at a low frame rate can pass through a small target; the sword's hold was tuned on these two bodies only;
the touch ATK / BLK buttons were not tried on a touch device; the trim-sheet props lose their vertex-colour tint;
the spider GLB is the author's FBX converted and published on Poly Pizza under his account, with the CC0 statement
on the pack page and on the model page but no license file next to the model.

## Alternatives not taken
- **Own format and sampler** (a `.wechar` with joints and quantized tracks, no `bevy_gltf` / `bevy_animation`):
  would likely cost tens of KB instead of the feature's 320 KB (estimate) and remove the second Bevy feature set. Not done:
  the Bevy path gave a working character in one pass and keeps glTF as the interchange file. It is the thing to do
  if characters become part of every game.
- **Bevy's scene spawner** for the glTF: needs `reflect_auto_register` or a hand-kept list of registered types.
- **Textures inside the `.glb`** as PNG: decoded in wasm at load, RGBA8 on the GPU without mips (4x the memory of
  ASTC), and not streamed.
- **A real jump** (capsule leaves the ground): the walker is a heightfield walker with 2D footprints; there is
  nothing to land on. Left for a controller on Rapier's character controller.
