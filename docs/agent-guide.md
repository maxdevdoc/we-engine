# Agent guide: making a game with `we`

`llms.txt` is the map; this is the longer walkthrough. Everything here was run end to end on a Mac (M1 Pro,
Chrome) with `we new demo` (see docs/decisions/0009-facade.md for the numbers).

## 0. The answer you give the user: `we report --profile`
The user asks for a game *for a device*. Your last step is not "it runs", it is the profile report:
```sh
we build web                                            # what the report measures is dist/
we report --profile iphone-15 --device iphone           # on the phone: the governor's real choices and numbers
we report --profile iphone-11 --emulate                 # no phone: Mac Chrome at 828×1792 with the start knobs (estimate)
```
It prints a short Markdown report (also `.we/reports/<id>/report.md`; `--json` for the full JSON) and a verdict
line you paste as-is: «Готово для iPhone 11 (оценка: Mac Chrome без устройства): p95 11 мс (бюджет 33,3),
бюджеты пройдены, заменено 8 вещей, средний FLIP 0,03; самое заметное — …». What it measures:

| Per substitution (resolution, MSAA, cluster LOD px, shadow map, cascades, point-light shadows, fog, reflections, texture format, physics) | How |
|---|---|
| `bytes_delta` | download difference (texture format: the variant this GPU loads vs RGBA8; other knobs download the same) |
| `ms_saved` | one `we run` with only this knob back at max quality minus the run with the profile's set (GPU p50/p95, frame, CPU, physics) |
| `flip` | `we snapshot` of max quality with only this substitution vs the max-quality frame, per pose |
| overall `flip.mean` | the profile's full set vs max quality on the poses; Ц5 wants ≤ 0.15 |
| `budget` | `we budget` on the headline run (download counts only the texture variant this GPU loads) |

`source: device` = a governed run on the device (`--device iphone`, or `--run last` after your own `we run
--device iphone --query profile=iphone-15`); `source: emulated` = an estimate: knob choices, bytes and FLIP are real,
ms are the Mac's. Not ready (budget fails or mean FLIP > 0.15) exits with WE-1000 and the same report in `detail`.
Runtime on an M1 Pro with walker-template (5 poses): see docs/decisions/0017-profile-report.md; for a quick check
use `--poses start,lake` or `--skip-flip`.

## 1. Start
```sh
we new mygame            # in any folder; prints JSON with `next` commands
cd mygame
sh tools/gen-assets.sh   # terrain (0.4 M tris), 2 rocks (0.1 M), 2 trees (60 k, foliage + far cards)
cargo run                # native window: quickest way to see the scene (click to grab the mouse, Esc frees)
```
The crate depends on the engine by path, shares the engine's `target/` (.cargo/config.toml) and starts with the
engine's `Cargo.lock`, so the first build reuses everything already compiled. Remove `.cargo/config.toml` for a
private target dir (then the first build compiles Bevy: tens of minutes).

What you get: `src/main.rs` (~55 lines): poses, terrain with `Terrain`, a moon, a `Walker` (camera + flashlight
+ controls), and `populate` (runs once the heightfield exists): a reflecting lake (`Water`) with a shore the player
cannot cross, a plank cabin with a warm light, 320 trees and 140 rocks as cluster-LOD instances with colliders
(≈33 M source triangles; ~1.4 M drawn), all with procedural PBR textures (`tools/gen-assets.sh` → `.wetex`).

## 2. Iterate
| Step | Command | Look at |
|---|---|---|
| compile errors | `we build web --json` | `error.detail.errors[] {message, at: file:line:col, rendered}` |
| it runs | `we run --device mac-chrome --port 4410 --json` | `ok`, `errors[]`, `stages[]` (last stage tells where it stopped) |
| it is fast | same | `frame_ms.p95`, `gpu_ms.p95` vs the profile's budget; `governor.vs_start` = what the governor gave up |
| it looks right | `we snapshot --device mac-chrome --port 4410 --update-ref --json` | open every `poses[].png` |
| it did not regress | `we snapshot --device mac-chrome --port 4410 --json` | `flip_mean`, `heatmap` (same Mac + browser is bit-identical) |
| it fits the phone | `we budget --profile iphone-15 --report last --json` | each failed budget has a WE-05xx code + hint |

`we build web` (profile web-fast: optimized, no LTO, incremental) rebuilds in about a minute with frame numbers
close to release; `--debug` is unoptimized (slow frames). Shipping numbers and sizes must come from
`we build web --release` (opt-level z, codegen-units 1, no LTO, + wasm-opt; slow to build — do it when the scene
is settled).

`we run` sets `?run=<id>`: the page then tours the poses (5 s per leg) while it samples 600 frames after the
scene is ready, and shows a HUD. Pass `--query 'tour=0'` to measure the spawn view, `--query 'pose=lake'` to
measure one view, `--query 'gov=0'` to see the cost without the governor, `--query 'fog=off'` for an A/B of fog.

## 3. Common changes
- **More/other assets**: `we-cluster build model.glb -o web/assets/model.wecl --json` (glTF 2.0; foliage by
  name: `--foliage 'leaf*,needle*'`). Its materials and textures come along (`model.*.wetex`): spawn with
  `ClusterMesh(assets.load("model.wecl"))` (+ `ClusterMaterial { base_color: tint, ..ClusterMaterial::asset() }`).
  Small things (a lamp, a door) can be plain Bevy meshes (`Mesh3d` + `MeshMaterial3d<StandardMaterial>`).
- **Surfaces**: `ClusterMaterial` is PBR (base colour, roughness, metallic, emissive, normal map, ORM, alpha mask);
  textures: `we-cluster texgen --preset rock --name rock -o web/assets` then `ClusterTextures::load(&assets, "rock")`;
  your own CC0 images: `we-cluster tex img.png -o web/assets/img.base --kind color` (`--kind normal|data`).
  No UVs (rocks): `triplanar: true, uv_scale: tiles_per_metre`. Grass/undergrowth: `NotShadowCaster`.
- **Water**: `commands.spawn((Water::new(w, d), Transform::from_xyz(x, level, z)))` — reflects everything
  (cluster meshes at a coarser LOD); pair with `WalkArea { min_ground: Some(level + 0.15), .. }`.
- **Collisions**: `Collider::Circle(r)` / `Collider::Rect(Vec2::new(hx, hz))` on the entity; scale and yaw apply.
  Water: `WalkArea { min_ground: Some(water_level + 0.15), .. }`.
- **Third-person player**: add `ThirdPerson::default()` to the walker entity
  (`commands.spawn((Walker::at(x, z), ThirdPerson::default()))`): orbit camera behind a body, same controls, Space
  to jump. The camera shortens itself in front of terrain, `Collider` footprints and fixed bodies; check it with a
  `ground_pose` whose player stands with its back to a wall (the snapshot must not show the inside of the wall;
  `ThirdPerson::camera_distance` is the distance after collisions, for your own `SceneReport` numbers).
- **Animated character**: `we = { .., features = ["character"] }`, build the model once
  (`we-cluster character body.gltf --clips library.glb --keep Idle_Loop,Walk_Loop,Jog_Fwd_Loop,Jump_Loop -o web/assets/hero.glb`:
  skinned mesh files first, the first one's skeleton is kept; clips are retargeted by joint name, so a library made
  on another body of the same rig works), then `Character::new("hero.glb")` on the walker (player) or on any entity
  with a `Transform` (NPC: set `speed`, `airborne`, or `play(..)` yourself). Pick clips by the names in the `.glb`
  (`hero.build.json` / the command's `--json` lists them; WE-0710 lists them too). Feet sliding: set
  `.speeds(walk, run)` to the ground speed each clip was animated for (stride length / loop seconds). Snapshots:
  give each pose its state in a system (`c.speed = 2.2; c.seek = Some(0.3);`) while `cfg.pose` is set, and look at
  the PNG for a T-pose (clips missing), an exploded mesh (wrong skeleton) or a black body (textures missing:
  the `.wetex` files must sit next to the `.glb`). Full example: llms.txt "A third-person character", `spikes/character`.
- **Weapons, attacks, enemies** (feature `character`): a prop on a bone = `(Prop::new("sword.glb"),
  BoneSocket::new("hand_r").offset(..), ChildOf(hero))`; find the offset by looking: give the offset page flags
  while you tune (`cfg.get("swordrot")`), snapshot an idle and a run pose, and check that the blade leaves the fist
  on the thumb side and the shield does not cut through the forearm. An attack = `c.play_once(clip).upper_body()
  .hit_window(from, to)`; test hits only while `c.hitting` (`sweep_hits` between the prop's hilt and tip and each
  enemy), react to `CharacterEvent`s instead of timers. Enemies = `Character` + `Mover` (set `velocity` or
  `go_to`); a creature with its own skeleton is built with its file as both mesh and `--clips`. Pinned poses freeze
  movers: set their `Character::speed` / `seek` per pose to show them walking. Full example: llms.txt "Sword,
  shield and enemies"; `spikes/character` (poses `armed`, `armed_run`, `slash`, `spiders`).
- **Physics**: one material + one body on a mesh entity:
  `commands.spawn((Mesh3d(meshes.add(Cuboid::new(0.7, 0.7, 0.7))), MeshMaterial3d(wood), Transform::from_xyz(0.0, 3.0, 0.0), Body::dynamic(), PhysMaterial::WOOD))`.
  Presets WOOD/STONE/GLASS/RUBBER are rigid; METAL (stiff, plastic: dents) and JELLY (soft, elastic) are
  deformable; CLOTH with `Body::cloth().pinned(Pin::Left)` on a subdivided `Plane3d`. Custom:
  `PhysMaterial { stiffness: 0.6, plasticity: 0.3, ..PhysMaterial::METAL }`. Hollow things: `.mass(2.0)`.
  Ground (terrain heightfield), `Collider` footprints and the walker (kinematic capsule) take part automatically.
  Falling: everything accelerates at `Gravity` (9.81 m/s²); `Body::dynamic().gravity(2.0)` = a heavier, snappier fall for one
  body, `PhysMaterial { drag: 3.0, .. }` = a feather or a parachute (terminal speed = g / drag).
  Push a body: `commands.entity(e).insert(Kick(Vec3::new(0.0, 3.0, -5.0)))`; read `Velocity`. `Gravity`, `Wind`
  are resources. Deformables collide as their lattice (a box around the mesh); deformable-vs-deformable is not simulated.
- **Buildings**: export the house as one .glb with real walls, floors, stairs (steps up to 0.35 m) and door openings
  (≥ 0.9 m wide, ≥ 1.9 m high), build it with `--collider`, spawn `ClusterMesh` + `SolidMesh` together. Simple parts: `Mesh3d` +
  `Body::fixed()`. A lift or a door is `Body::kinematic()` whose `Transform` you move; a door can be a child of its hinge. Check with a
  `floor_pose` on every floor and by walking there. Do not put `Collider` rectangles where somebody should walk above or below.
- **Interaction**: declare `ui.action("use", KeyCode::KeyE, "Use")`, ask `rays.look(2.5)`, show a hint label while the entity is one of
  yours, act on `ui.pressed("use")`. Rooms, checkpoints, traps: a `Zone` with a component of your own, react to `ZoneEvent`.
- **Menus and pause**: open a `Panel` on `ui.menu_requested()`; a title screen is a panel opened at Startup. Systems keep running while
  time stands still: use `time.delta_secs()` (0 then) for everything that moves. Save at events (checkpoint, menu), not on exit: a
  closed tab gives no last frame. Every message to the player goes through `Ui`; `#hud` is the engine's debug overlay.
- **Look**: `Atmosphere` (resource) for sky/ambient/fog/beam; `moonlight(dir, lux)`; `Flashlight` fields on the
  flashlight entity (query `&mut Flashlight`); camera effects on the `WalkerCamera` entity
  (`Single<Entity, With<WalkerCamera>>`, then `commands.entity(e).insert(...)` with anything from `we::bevy`).
- **Mirrors, chrome, glass** (cabin interiors, windows, kettles): one component on a mesh entity —
  `commands.spawn((Mesh3d(meshes.add(Plane3d::new(Vec3::X, Vec2::new(0.5, 0.65)))), Mirror::default(), Transform::from_xyz(-2.99, 1.45, 0.0)))`
  (a 1 × 1.3 m mirror on the west wall, facing +X),
  `(Mesh3d(kettle), Chrome::default(), t)`, `(Mesh3d(pane), Glass::default(), t)`. Add one
  `(ProbeVolume::room(half_size), Transform::from_translation(centre))` per room (box = the room's inner walls)
  and `ProbeLit` on the walls/furniture (`MeshMaterial3d<StandardMaterial>` + `ProbeLit`). Without a volume,
  chrome and glass reflect only the sky. Wait for `scene.probes.converged` before judging the look (snapshots
  wait for it). Moving props get `we::advanced::ProbeIgnore` (else every move re-traces the room).
  The facade spike with numbers: `spikes/reflect` (docs/decisions/0011-reflections.md).
- **Weather and fire**: `commands.insert_resource(Weather::rain(0.7))` (or `Weather::snow(i)`, `Weather::fog(i)`,
  `Weather::clear()`; `.with_wind(x, z)`); change it at any time through `ResMut<Weather>`. A camp fire is one
  component: `commands.spawn((Fire::campfire(), Transform::from_xyz(x, ground.height(x, z), z)))` (flames, embers,
  smoke, a flickering shadowed light; the logs are your meshes). Fog follows the weather on top of your `Atmosphere`.
  `scene.weather` in `we run` says what was drawn; on a phone check `scene.weather.quality` (the `effects` knob) and
  keep the number of fires with `shadows: true` at the profile's `point_shadows` (iphone-11: 1). Full example below.
- **Your own numbers in the report**: `fn s(mut r: ResMut<SceneReport>) { r.set("doors", 3); }` → `scene.doors`.
- **Your own flags**: `Res<RunConfig>`, `cfg.get("weather")` reads `?weather=rain` (native: `--weather rain`).
- **New pose**: add to `PoseCatalog` and to `[package.metadata.we] poses` in Cargo.toml. Poses that depend on the
  loaded terrain: insert the catalog in your `populate` system (no placeholders needed).
- **Grass**: build blade meshes with `we-cluster build grass.glb -o web/assets/grass.wecl --grass 'blade*'` (thin
  blades otherwise vanish by ~9 m), spawn with `NotShadowCaster`.

The snippets above in one file (CI compiles it, like every ```rust block in llms.txt and this guide: see
"Examples are tests" below):
```rust
use we::prelude::*;
fn main() {
    we::app("Snippets")
        .insert_resource(PoseCatalog::new().ground_pose("start", [0.0, 6.0], [0.0, 0.0]))
        .insert_resource(Wind { velocity: Vec3::new(2.0, 0.0, 0.5), gust: 0.4 })
        .add_systems(Startup, (setup, cabin, sea))
        .add_systems(Update, (shore.run_if(resource_added::<Heightfield>), push, look, numbers))
        .run();
}
fn setup(mut commands: Commands, assets: Res<AssetServer>, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>) {
    commands.spawn((ClusterMesh(assets.load("terrain-1.wecl")), ClusterMaterial { textures: ClusterTextures::load(&assets, "ground"), uv_scale: 6.0, ..default() }, Terrain));
    commands.spawn(moonlight(Vec3::new(-0.35, -1.0, -0.5), 250.0));
    commands.spawn(Walker::at(0.0, 6.0));
    // a glTF-built asset with its own materials, tinted; grass that casts no shadow
    commands.spawn((ClusterMesh(assets.load("model.wecl")), ClusterMaterial { base_color: Color::srgb(0.9, 0.8, 0.7), ..ClusterMaterial::asset() }, Transform::from_xyz(4.0, 0.0, -3.0)));
    commands.spawn((ClusterMesh(assets.load("grass.wecl")), ClusterMaterial::asset(), NotShadowCaster));
    let rock = ClusterMaterial { textures: ClusterTextures::load(&assets, "rock"), triplanar: true, uv_scale: 0.6, ..default() };
    commands.spawn((ClusterMesh(assets.load("rock-1.wecl")), rock, Transform::from_xyz(-3.0, 0.0, 2.0), Collider::Circle(0.9)));
    // physics: a wooden crate, a jelly cube, a flag on a pole
    let wood = mats.add(StandardMaterial { base_color: Color::srgb(0.55, 0.38, 0.2), ..default() });
    commands.spawn((Mesh3d(meshes.add(Cuboid::new(0.7, 0.7, 0.7))), MeshMaterial3d(wood.clone()), Transform::from_xyz(0.0, 3.0, 0.0), Body::dynamic(), PhysMaterial::WOOD));
    commands.spawn((Mesh3d(meshes.add(Cuboid::new(0.5, 0.5, 0.5))), MeshMaterial3d(wood.clone()), Transform::from_xyz(1.0, 2.0, 0.0), Body::dynamic(), PhysMaterial { stiffness: 0.6, plasticity: 0.3, ..PhysMaterial::METAL }));
    commands.spawn((Mesh3d(meshes.add(Plane3d::default().mesh().size(2.0, 1.2).subdivisions(16))), MeshMaterial3d(wood), Transform::from_xyz(2.0, 3.0, 0.0), Body::cloth().pinned(Pin::Left), PhysMaterial::CLOTH));
}
fn cabin(mut commands: Commands, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>) {
    let wall = mats.add(StandardMaterial { base_color: Color::srgb(0.7, 0.65, 0.6), ..default() });
    commands.spawn((ProbeVolume::room(Vec3::new(3.0, 1.5, 2.5)), Transform::from_xyz(0.0, 1.5, -10.0)));
    commands.spawn((Mesh3d(meshes.add(Cuboid::new(6.0, 0.1, 5.0))), MeshMaterial3d(wall), ProbeLit, Transform::from_xyz(0.0, 0.0, -10.0)));
    commands.spawn((Mesh3d(meshes.add(Plane3d::new(Vec3::X, Vec2::new(0.5, 0.65)))), Mirror::default(), Transform::from_xyz(-2.99, 1.45, -10.0)));
    commands.spawn((Mesh3d(meshes.add(Sphere::new(0.15))), Chrome::brass(), Transform::from_xyz(0.0, 0.9, -10.0)));
    commands.spawn((Mesh3d(meshes.add(Cuboid::new(1.2, 0.9, 0.01))), Glass::frosted(), Transform::from_xyz(0.0, 1.4, -12.49)));
}
fn sea(mut commands: Commands) {
    // open sea at y = -5 and a dramatic sky (docs/decisions/0019-ocean.md)
    commands.spawn((Ocean { foam: 0.6, ..Ocean::new(OceanWaves::Swell) }, Transform::from_xyz(0.0, -5.0, 0.0)));
    commands.spawn(Sky::storm_dawn());
}
fn shore(mut commands: Commands, ground: Res<Heightfield>) {
    let level = ground.height(-30.0, -30.0) + 1.0;
    commands.spawn((Water::new(40.0, 40.0), Transform::from_xyz(-30.0, level, -30.0)));
    commands.insert_resource(WalkArea { min_ground: Some(level + 0.15), ..default() });
    commands.insert_resource(Atmosphere { fog_height: Some(level + 1.5), fog_falloff: 0.35, ..default() });
}
fn push(mut commands: Commands, keys: Res<ButtonInput<KeyCode>>, bodies: Query<(Entity, &Velocity), With<Body>>) {
    if keys.just_pressed(KeyCode::KeyK) {
        for (e, v) in &bodies {
            if v.linear.length() < 0.1 {
                commands.entity(e).insert(Kick(Vec3::new(0.0, 3.0, -5.0)));
            }
        }
    }
}
fn look(mut commands: Commands, cam: Single<Entity, Added<WalkerCamera>>, mut lights: Query<&mut Flashlight>) {
    // glow, tone curve, colour grade, vignette in one line; other effects of `we::bevy` go on the walker's camera
    commands.insert_resource(Look::cinema());
    commands.entity(*cam).insert(we::bevy::post_process::effect_stack::ChromaticAberration::default());
    for mut f in &mut lights {
        f.intensity *= 0.5;
    }
}
fn numbers(cfg: Res<RunConfig>, mut report: ResMut<SceneReport>, mut gravity: ResMut<Gravity>) {
    if cfg.get("moon").is_some() {
        gravity.0 = Vec3::new(0.0, -1.62, 0.0); // `?moon=1`
    }
    report.set("doors", 3); // -> `scene.doors` in `we run`
}
```

A night camp with weather (complete file; keys 1-4 change the weather, E puts the fire out or lights it):
```rust
use we::advanced::{DeviceProfile, FogQuality, Step};
use we::prelude::*;
fn main() {
    App::new()
        .add_plugins(WePlugins::new("Night camp").tune_quality(tune))
        .insert_resource(PoseCatalog::new().ground_pose("camp", [0.0, 6.0], [3.0, 0.0]))
        .insert_resource(Weather::rain(0.6).with_wind(2.0, 0.5))
        .add_systems(Startup, setup)
        .add_systems(Update, (camp.run_if(resource_added::<Heightfield>), keys))
        .run();
}
/// Rain is this game's look: give particles up early when the device is over budget, never completely.
fn tune(p: &mut DeviceProfile, _cfg: &RunConfig) {
    p.insert_step(1, Step::Effects(FogQuality::Medium)).insert_step(4, Step::Effects(FogQuality::Low));
}
fn setup(mut commands: Commands, assets: Res<AssetServer>) {
    commands.spawn((ClusterMesh(assets.load("terrain-1.wecl")), Terrain));
    commands.spawn(moonlight(Vec3::new(-0.35, -1.0, -0.5), 1200.0));
    commands.spawn(Walker::at(0.0, 6.0));
}
fn camp(mut commands: Commands, ground: Res<Heightfield>) {
    // the fire's base stands on the ground; its light casts shadows
    commands.spawn((Fire::campfire(), Transform::from_xyz(3.0, ground.height(3.0, 0.0), 0.0)));
    // a torch on a pole: small, no shadow, no smoke
    commands.spawn((Fire { smoke: 0.0, ..Fire::torch() }, Transform::from_xyz(-2.0, ground.height(-2.0, 1.0) + 1.6, 1.0)));
    // rain rings appear on water, splashes on the ground around the player
    commands.spawn((Water::new(30.0, 30.0), Transform::from_xyz(-25.0, ground.height(-25.0, -25.0) + 1.0, -25.0)));
}
fn keys(keys: Res<ButtonInput<KeyCode>>, mut weather: ResMut<Weather>, mut fires: Query<&mut Fire>) {
    let wind = weather.wind;
    if keys.just_pressed(KeyCode::Digit1) {
        *weather = Weather::clear();
    } else if keys.just_pressed(KeyCode::Digit2) {
        *weather = Weather::rain(0.8).with_wind(wind.x, wind.y);
    } else if keys.just_pressed(KeyCode::Digit3) {
        *weather = Weather::snow(0.6);
    } else if keys.just_pressed(KeyCode::Digit4) {
        *weather = Weather::fog(0.5);
    }
    if keys.just_pressed(KeyCode::KeyE) {
        for mut fire in &mut fires {
            fire.intensity = if fire.intensity > 0.0 { 0.0 } else { 1.0 }; // 0 = out: no flames, no light, smoke stays
        }
    }
}
```

## 4. Errors you will meet
| Code | Meaning | Usual fix |
|---|---|---|
| WE-0700 | a `.wecl` 404'd / failed to parse | `sh tools/gen-assets.sh`, rebuild (`we build web` copies web/ into dist/) |
| WE-0701 | `?pose=` not in the catalog ~0.5 s after scene-ready | names in `PoseCatalog` and Cargo.toml must match |
| WE-0706 (warning) | a pose eye stood inside a `Collider` (trunk, wall) and was moved out | move the pose or the object |
| WE-0710 / 0711 / 0712 (warnings) | `Character`: clip name not in the `.glb` / model without skin or clips / `character` feature off | use a name from `known`, rebuild the model with `we-cluster character .. --keep <clip>`, add the feature |
| WE-0713 (warning) | `BoneSocket`: the character's model has no bone of that name (the prop stays at the character's feet) | use a name from `known` (`hand_r`, `lowerarm_l`, ...) |
| WE-0113 | Cargo.lock out of date after you changed dependencies | run the command in `detail.fix` once |
| WE-0703 | assets still loading after 90 s | too big or wrong path; check `stages` `assets-loaded` |
| WE-0308 / 0309 / 0310 | page never requested / served but no JS beacon / engine never started | look at the browser (dialogs, hidden window, locked iPhone); stages `served`, `shell`, `stall {resources}` show how far it got |
| WE-0302 | no final report | the page hung: read the last `stages` entry; open the URL by hand with `--keep-open` |
| WE-0005 | page exception / Rust panic | the message has the panic text; reproduce natively with `cargo run` for a backtrace |
| WE-0003 / 0006 | shader compile / GPU validation | custom WGSL or a Bevy feature the browser lacks; `msgs`/`ctx` show the line |
| WE-0900..0903 | bad `PhysMaterial` / `Body` without shape / deformable without CPU mesh / mesh too big | the hint names the field and range; use `Mesh3d`, or `Body::rigid()` + `Shape` on cluster meshes |
| WE-0904..0908 (warnings) | deformable budget, physics over CPU budget, body fell out, unstable reset, mesh not loaded | fewer/rigid bodies, spawn above ground, more substeps; see `physics` in the report |
| WE-0501 | GPU p95 over the profile budget | fewer/cheaper lights and shadows, raise `ClusterSettings.threshold_px`, smaller fog volume |

## 5. Performance model (what costs what)
- Cluster meshes: cost ≈ triangles *drawn* (`scene.triangles_drawn_p50`), not source triangles. The governor
  raises the LOD threshold (px) under load. Many instances of a few assets are cheap; many distinct assets add batches.
- Occlusion: cluster meshes hidden behind what the frame has already drawn (forest behind the cabin walls) are
  culled on the GPU with a depth pyramid, exactly (nothing visible is dropped; ADR 0028). `scene.occlusion`
  says how much (`triangles_culled_p50`, `active_share`); `?hiz=0|1` for A/B. The gain is small and it has a fixed
  cost: on iPhone 11 it took 1 ms off the frame inside B2's cabin (half of the triangles culled) and added 1–2 ms
  in open views. So the default `auto` runs it only in views without MSAA (4x MSAA: +6.6 ms a frame on a Mac M1)
  and only while at least 350 K triangles a frame are culled. Bevy meshes are not culled by it, but they are
  occluders.
- Shadows: each shadowed light renders the scene again (`scene.shadow_views`) — but cluster meshes that do not move
  are cached: the moon cascades are padded and stay put while the camera moves inside them, each shadow map keeps
  its static casters in a cache texture and only moving instances (and Bevy meshes) are drawn every frame
  (`scene.shadow_cache {direct, rebuild, hit}`, `scene.shadow_triangles_mean`; `?shadowcache=0` for A/B). Moving a
  `ClusterMesh` makes it dynamic for 30 frames, then it is baked into the cache again (one rebuild). A moving light
  (the flashlight while walking) is drawn in full every frame. A shadowed `PointLight` is 6 shadow views (cube
  faces, casters culled to its `range`): cached like a spot when lamp and casters stand still, 6 full redraws a frame
  when the lamp moves; the profile's `point_shadows` knob keeps only the N nearest lamps shadowed (ADR 0023).
  `NotShadowCaster` on grass/undergrowth instances keeps them out of every shadow map. Shadow edges are the
  `shadow_filter` knob (soft `gauss` / hard `hw`, all cameras): Safari pays ~3.7 ms for a soft lamp shadow over the
  whole Mac screen and nothing for the moon's cascades (ADR 0024), so iPhone profiles start hard.
- Materials: a cluster batch = asset × textures × double_sided × alpha mask × triplanar; triplanar samples 3× (9
  texture reads), alpha-masked batches lose early depth — use them for cards only. Planar water = one more scene
  render at 1/2–1/3 resolution (`scene.reflection_triangles_drawn`).
- Volumetric fog: a low-resolution ray march (we-light `NightFog`) that draws the flashlight beam and light shafts;
  quality knob `fog`: high = 1/2 res × 24 steps, medium = 1/4 × 12, low = 1/8 × 8 (faint beam), off = distance fog only.
  Medium and low cost little (B2 on iPhone 11, same knobs: low 22.2 / medium 22.1 ms GPU p50), so the built-in
  ladders give them up last; a game that needs the beam: `WePlugins::tune_quality` (llms.txt "Tuning the governor").
- Resolution: the governor scales the 3D render (`render_size` in the report) and upsamples to the canvas:
  `upscale: off` = one bilinear stretch, `taa` = temporal upscaling (jittered frames accumulated at the output
  resolution, sharpened; MSAA off; removes the fog dither; costs one output-resolution pass). Profile knob
  `upscale`, page flag `?upscale=taa`, decision docs/decisions/0018-shadow-cache-upscale.md.
- Plain Bevy meshes draw every triangle every frame: keep them small.
- A `Character` is a plain Bevy skinned mesh: every triangle every frame, in the main pass and in every shadow map
  that sees it, plus one joint palette per material. Measured on a Mac M1 Pro only (ADR 0033; a 14 K-triangle body
  with 3 materials): +0.2-0.3 ms CPU, +0.3 ms GPU in Safari, +8 draw calls; nothing was measured on a phone, and a
  crowd was not tried. It adds two pipelines (skinned main pass, skinned shadow depth) that compile when it first
  appears: spawn it at startup, behind the loading veil.
- Physics is CPU: `physics.step_ms` in the report (p50/p95 per frame). Rigid bodies are cheap while asleep;
  each awake deformable costs lattice constraints × substeps; cloth costs per vertex. The profile's `physics:`
  section sets step rate, substeps, active deformables and freeze distance; a CPU governor lowers them when
  `step_ms` p95 exceeds `physics.budget_ms` (decisions in `physics.governor.decisions`).
- Reflections: each *planar* mirror slot renders the scene again (governor knob `reflections`: high = 2 slots
  full res, medium = 1 at 1/2, low = none → mirrors use the probe cubemap). Glass refraction copies the frame
  once. The probe cache costs GPU only while it fills (`scene.probes.frames_tracing`), then nothing.

## 6. Shipping
`we build web --release --json` → `dist/` is a static PWA (index.html, manifest, sw.js, icons, wasm, assets):
release wasm (opt-level z, one codegen unit, no LTO: docs/decisions/0015-release-cpu.md) through `wasm-opt -Oz` (binaryen; missing → warning WE-0801, not the shipping size), every non-media
file precompressed as `.br` (q11) and `.gz` (-9). `size` in the JSON: `wasm_raw`, `wasm_br`, `wasm_gz`, `js_br`,
`core_br` (wasm + JS glue) vs `budget_br` (6 MB, or `--profile iphone-15` → that profile's `wasm_br_mb`).
Over the budget the command fails with WE-0800 (dist is still written). Any static host with HTTPS works;
serve `.br` with `Content-Encoding: br` (fallback `.gz` with `gzip`) for the sizes in the build report.
Don't add Bevy features to your game crate: the engine has one Bevy feature set (root `Cargo.toml`,
`[workspace.dependencies]`); every extra feature is a full Bevy rebuild and more wasm (decision 0010).
The service worker caches the app for offline use after the first visit (not during `we run`).

## 7. Examples are tests
Every ```rust block in llms.txt and this guide is a complete file and is compiled in CI against the current facade
(`crates/we-doc-examples`: build.rs extracts the blocks; also the `we new` template). Write new examples the same way
(`use we::prelude::*;` + items); a fragment that is not meant to compile goes in a ```rust,ignore block. After
editing llms.txt, this guide, docs/errors.md, docs/formats/*.md or the prelude, run `we docs` and commit
`llms-full.txt` (CI: `we docs --check`, WE-0112 when stale).
