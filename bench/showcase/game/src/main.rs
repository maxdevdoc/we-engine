//! Night camp — a third-person walk around a lakeside forest camp at night, on `we`.
//! Keep the fire alive: find 5 bundles of firewood around the clearing and bring them to the fire.
//! Run: `we build web && we run --device mac-chrome --port 4391` (see README.md).
use std::f32::consts::TAU;
use we::advanced::{DeviceProfile, FogQuality, Knob, Step};
use we::prelude::*;

mod combat;
mod hud;

/// World layout; mirrors tools/world.py and tools/build_camp.py (fire at the origin, lake to the north = -z).
const WATER: f32 = -0.5;
const LAKE: [f32; 2] = [4.0, -54.0];
const SPAWN: [f32; 2] = [2.5, 9.0];
/// Where the player's feet are when seated on the bench south of the fire (facing the fire and the lake).
const SEAT: [f32; 2] = [0.0, 1.9];
const LANTERN: Vec3 = Vec3::new(4.48, 1.5, 4.69);
const WOOD: [[f32; 2]; 5] = [[-15.0, 7.0], [17.0, -2.0], [10.0, 18.0], [-12.0, -8.5], [-23.0, -4.0]];
const WIND: [f32; 2] = [2.2, 0.9];
const WEATHERS: [&str; 4] = ["clear", "fog", "rain", "snow"];

fn main() {
    App::new()
        .add_plugins(WePlugins::new("Night camp").tune_quality(tune))
        .insert_resource(
            PoseCatalog::new() // names ending in a weather set that weather (see `pose_state`)
                .ground_pose("camp-clear", [-3.6, 6.4], [1.6, -0.6])
                .ground_pose("camp-rain", [2.6, 6.6], [-0.8, -1.5])
                .pose("camp-snow", [-6.5, 2.4, -6.0], [1.5, 0.9, 1.5])
                .ground_pose("camp-fog", [3.6, 10.5], [0.0, 0.0])
                .pose("lake", [2.0, 1.6, -9.0], [-4.0, 1.2, -30.0])
                .ground_pose("forest", [-18.0, 15.0], [0.0, 0.0])
                .pose("sit-by-fire", [2.7, 1.3, 3.9], [-0.2, 0.8, 0.9])
                .ground_pose("spiders", [-8.6, 10.6], [-16.0, 18.0]),
        )
        .init_resource::<Game>()
        .init_resource::<combat::Fight>()
        .add_systems(Startup, setup)
        .add_systems(Update, (populate.run_if(resource_added::<Heightfield>), camera_look, pose_state, controls, interact, combat::hero, combat::spiders, fire_and_light, hud::update).chain().before(we::advanced::WeSet::Player))
        .run();
}

/// Rain and the fire are this game's look: give particles up in steps instead of other things first, never fully.
fn tune(p: &mut DeviceProfile, cfg: &RunConfig) {
    if cfg.get("tune").as_deref() == Some("0") {
        return;
    }
    if p.id.starts_with("mac") || p.id.starts_with("desktop") {
        // high fog (1/2 res x 24 steps) costs 7 ms at 5 Mpx and this scene has no beam that needs it: start where
        // the stock ladder has given it up (rung 9: resolution 0.75, fog medium), and never trade the lake's mirror away
        p.start_at(9).drop_knob(Knob::Reflections);
    } else {
        p.insert_step(3, Step::Effects(FogQuality::Low)); // phones: thin the particles out before resolution goes
    }
}

#[derive(Resource)]
pub struct Game {
    /// Bundles delivered to the fire (0..=5) and bundles in the player's arms.
    pub fed: u32,
    pub carried: u32,
    pub sitting: bool,
    /// Seconds since the fifth bundle went in (the "made it" message).
    pub won: Option<f32>,
    pub weather: usize,
    pub prompt: &'static str,
    /// Smoothed fire strength (follows the wood and the rain).
    pub fire: f32,
    /// How wet (rain) or snow-covered the ground is, 0..1; both creep in and fade out.
    pub wet: f32,
    pub snow: f32,
}
impl Default for Game {
    fn default() -> Self {
        Game { fed: 0, carried: 0, sitting: false, won: None, weather: 0, prompt: "", fire: 0.3, wet: 0.0, snow: 0.0 }
    }
}

#[derive(Component)]
struct Firewood;
#[derive(Component)]
struct Lantern;
#[derive(Component)]
struct RainLoop;
#[derive(Resource)]
struct Placed {
    trees: u32,
}
/// E (or the touch button) was pressed this frame.
#[derive(Resource)]
struct Pressed;

fn weather_of(name: &str) -> Weather {
    match name {
        "fog" => Weather::fog(0.6),
        "rain" => Weather::rain(0.8),
        "snow" => Weather::snow(0.65),
        _ => Weather::clear(),
    }
    .with_wind(WIND[0], WIND[1])
}

fn setup(mut commands: Commands, assets: Res<AssetServer>, cfg: Res<RunConfig>, sounds: Res<Sounds>, mut game: ResMut<Game>) {
    // `?weather=rain|snow|fog|clear`, `?wood=0..5` (snapshots, A/B runs); a pinned pose sets its own unless given
    let w = cfg.get("weather").unwrap_or_default();
    game.weather = WEATHERS.iter().position(|n| *n == w).unwrap_or(0);
    game.fed = cfg.get("wood").and_then(|v| v.parse().ok()).unwrap_or(0).min(5);
    commands.insert_resource(weather_of(WEATHERS[game.weather]));
    commands.spawn(sounds.ambient(SoundKind::Wind, 0.18));
    commands.spawn(sounds.at(SoundKind::Crickets, Vec3::new(-14.0, 1.5, 12.0), 0.4));

    let ground = ClusterMaterial { textures: ClusterTextures::load(&assets, "ground"), base_color: Color::srgb(0.62, 0.54, 0.44), perceptual_roughness: 1.0, ..default() };
    commands.spawn((ClusterMesh(assets.load("terrain.wecl")), ground, Terrain));
    // the moon hangs over the lake: the camp is back-lit, the water carries its path
    let day = cfg.get("day").is_some(); // `?day=1`: asset check in bright light
    commands.spawn(moonlight(Vec3::new(0.28, -0.5, 0.82), if day { 40_000.0 } else { 2200.0 }));
    commands.spawn(Sky::moonlit());
    // the seated snapshot needs the body on the bench: a free pose leaves it where it spawned
    let spawn = if cfg.pose.as_deref() == Some("sit-by-fire") { SEAT } else { SPAWN };
    let (mut walker, at) = Walker::looking(spawn[0], spawn[1], Vec2::new(-0.5, -3.0));
    walker.flashlight = false;
    let hero = commands.spawn((walker, at, ThirdPerson { distance: 4.2, action_buttons: true, ..default() }, Character::new("hero.glb"))).id();
    combat::arm(&mut commands, hero);
}

/// Flames bloom on an HDR camera.
fn camera_look(mut commands: Commands, cam: Query<Entity, Added<WalkerCamera>>) {
    for e in &cam {
        commands.entity(e).insert((we::bevy::camera::Hdr, we::bevy::post_process::bloom::Bloom::NATURAL));
        // a faint cool follow-light from the camera: the hero is seen from behind, against the fire and the moon,
        // and would otherwise be a black cut-out
        commands.entity(e).with_child((
            SpotLight { color: Color::srgb(0.62, 0.72, 1.0), intensity: 280_000.0, range: 11.0, inner_angle: 0.2, outer_angle: 0.42, shadow_maps_enabled: false, ..default() },
            Transform::from_xyz(0.5, 0.3, 0.0),
        ));
    }
}

/// Runs once the terrain is loaded: lake, camp, fire, forest, firewood.
fn populate(mut commands: Commands, cfg: Res<RunConfig>, ground: Res<Heightfield>, assets: Res<AssetServer>, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>) {
    commands.insert_resource(WalkArea { margin: 6.0, min_ground: Some(WATER + 0.12) });
    let day = cfg.get("day").is_some();
    commands.insert_resource(Atmosphere {
        ambient_brightness: if day { 3000.0 } else { 400.0 },
        beam: 0.2,
        fog_color: Color::srgb(0.045, 0.06, 0.1),
        fog_density: 0.018,
        fog_height: Some(WATER + 1.6),
        fog_falloff: 0.3,
        ..default()
    });
    commands.spawn((Water::new(130.0, 112.0), Transform::from_xyz(LAKE[0], WATER, LAKE[1])));

    // the camp: one merged cluster asset (tools/build_camp.py) + footprints for what stands in the way
    commands.spawn((ClusterMesh(assets.load("camp.wecl")), ClusterMaterial::asset(), Transform::default()));
    let solid = |commands: &mut Commands, x: f32, z: f32, yaw_deg: f32, c: Collider| {
        commands.spawn((Transform::from_xyz(x, 0.0, z).with_rotation(Quat::from_rotation_y(yaw_deg.to_radians())), c));
    };
    solid(&mut commands, 0.0, 0.0, 0.0, Collider::Circle(0.95)); // fire ring
    solid(&mut commands, 0.0, 2.4, 0.0, Collider::Rect(Vec2::new(1.3, 0.08))); // bench (its front half is where the player sits)
    solid(&mut commands, -2.5, 0.3, 82.0, Collider::Rect(Vec2::new(1.25, 0.25))); // log seat
    solid(&mut commands, 2.2, 1.0, 0.0, Collider::Circle(0.25)); // stool
    solid(&mut commands, 1.45, -0.8, 0.0, Collider::Circle(0.3)); // cauldron
    solid(&mut commands, -5.4, 4.4, 25.0, Collider::Rect(Vec2::new(1.4, 0.55))); // table
    solid(&mut commands, -4.6, -2.9, 0.0, Collider::Circle(0.35)); // chopping block
    solid(&mut commands, -6.0, -3.2, 0.0, Collider::Circle(0.45)); // wood pile
    solid(&mut commands, 7.0, 4.2, 60.0, Collider::Rect(Vec2::new(1.8, 1.4))); // lean-to
    solid(&mut commands, 4.3, 7.4, 0.0, Collider::Circle(0.4)); // barrel
    solid(&mut commands, 5.1, 8.1, 30.0, Collider::Rect(Vec2::new(0.45, 0.45))); // crate
    solid(&mut commands, -4.5, -14.9, 68.0, Collider::Rect(Vec2::new(0.55, 2.0))); // canoe

    // the fire (its light is the one shadowed point light every profile keeps) and the lantern at the lean-to
    commands.spawn((Fire { intensity: 0.3, ..Fire::campfire() }, Transform::from_xyz(0.0, ground.height(0.0, 0.0) + 0.05, 0.0)));
    commands.spawn((PointLight { color: Color::srgb(1.0, 0.66, 0.32), intensity: 30_000.0, range: 9.0, shadow_maps_enabled: false, ..default() }, Transform::from_translation(LANTERN), Lantern));
    let glow = mats.add(StandardMaterial { base_color: Color::BLACK, emissive: LinearRgba::rgb(60.0, 30.0, 8.0), ..default() });
    commands.spawn((Mesh3d(meshes.add(Sphere::new(0.045))), MeshMaterial3d(glow), Transform::from_translation(LANTERN), NotShadowCaster));

    // firewood: five softly glowing bundles around the clearing
    let wood = assets.load("firewood.wecl");
    for (i, [x, z]) in WOOD.into_iter().enumerate() {
        let p = Vec3::new(x, ground.height(x, z), z);
        let mat = ClusterMaterial { emissive: LinearRgba::rgb(0.9, 0.45, 0.12), ..ClusterMaterial::asset() };
        commands
            .spawn((ClusterMesh(wood.clone()), mat, Transform::from_translation(p).with_rotation(Quat::from_rotation_y(i as f32 * 1.3)), Firewood))
            .with_child((PointLight { color: Color::srgb(1.0, 0.7, 0.3), intensity: 5_000.0, range: 5.0, shadow_maps_enabled: false, ..default() }, Transform::from_xyz(0.0, 0.5, 0.0)));
    }

    // forest: dense pines near the camp and around the lake (cluster-LOD instances with trunk footprints)
    let camp = Vec2::new(0.0, 3.0);
    let free = |p: Vec3, clearing: f32| {
        let beach = p.x.abs() < 7.0 && p.z < -8.0 && p.z > -20.0; // an opening from the camp to the water
        !beach && p.y > WATER + 0.45 && p.xz().distance(camp) > clearing && WOOD.iter().all(|w| p.xz().distance(Vec2::from(*w)) > 2.2) && p.xz().distance(Vec2::new(-4.5, -14.9)) > 3.5
    };
    let needles = ClusterSlot { alpha_cutoff: 0.3, perceptual_roughness: 0.85, ..default() };
    let pine_mat = ClusterMaterial {
        textures: ClusterTextures { base_color: Some(assets.load("pine-1.base.wetex")), normal: Some(assets.load("pine-1.normal.wetex")), ..default() },
        slots: vec![needles],
        base_color: Color::srgb(0.62, 0.5, 0.42),
        double_sided: true,
        perceptual_roughness: 1.0,
        variation: 0.3,
        ..default()
    };
    let pines: Vec<Handle<_>> = (1..=5).map(|i| assets.load(format!("pine-{i}.wecl"))).collect();
    let mut rng = Rng::new(11);
    let mut trees = ground.scatter(430, 3, 5.0, 3.4, |p| free(p, 14.5) && p.xz().distance(camp) < 62.0);
    trees.extend(ground.scatter(420, 4, 5.0, 4.6, |p| free(p, 62.0)));
    commands.insert_resource(Placed { trees: trees.len() as u32 });
    for (i, p) in trees.into_iter().enumerate() {
        let s = rng.range(1.25, 2.1);
        let t = Transform::from_translation(p - Vec3::Y * 0.1).with_rotation(Quat::from_rotation_y(rng.range(0.0, TAU))).with_scale(Vec3::splat(s));
        commands.spawn((ClusterMesh(pines[(i * 7 + i / 3) % 5].clone()), pine_mat.clone(), t, Collider::Circle(0.2 * s)));
    }
    let rock_mat = ClusterMaterial { textures: ClusterTextures { base_color: Some(assets.load("rock-1.base.wetex")), ..default() }, perceptual_roughness: 0.95, variation: 0.25, ..default() };
    let rocks: Vec<Handle<_>> = (1..=3).map(|i| assets.load(format!("rock-{i}.wecl"))).collect();
    for (i, p) in ground.scatter(70, 5, 5.0, 4.0, |p| free(p + Vec3::Y, 11.5)).into_iter().enumerate() {
        let s = rng.range(0.35, 1.25);
        let t = Transform::from_translation(p - Vec3::Y * 0.12 * s).with_rotation(Quat::from_rotation_y(rng.range(0.0, TAU))).with_scale(Vec3::splat(s));
        commands.spawn((ClusterMesh(rocks[i % 3].clone()), rock_mat.clone(), t, Collider::Circle(1.1 * s)));
    }
    let near = (cfg.pose.as_deref() == Some("spiders")).then_some(Vec2::new(-11.0, 13.2));
    combat::spawn_spiders(&mut commands, &ground, near);
    // undergrowth: ferns, broad-leaf plants, bushes, grass tufts (no shadows, no footprints)
    let leafy = |stem: &str| ClusterMaterial {
        textures: ClusterTextures { base_color: Some(assets.load(format!("{stem}.base.wetex"))), ..default() },
        alpha_cutoff: 0.3,
        double_sided: true,
        perceptual_roughness: 0.9,
        variation: 0.3,
        ..default()
    };
    let mut under = |file: &str, mat: ClusterMaterial, count: usize, seed: u64, spacing: f32, clearing: f32, far: f32, scale: (f32, f32)| {
        let mesh = assets.load(file.to_string());
        for p in ground.scatter(count, seed, 5.0, spacing, |p| free(p, clearing) && p.xz().distance(camp) < far) {
            let t = Transform::from_translation(p).with_rotation(Quat::from_rotation_y(rng.range(0.0, TAU))).with_scale(Vec3::splat(rng.range(scale.0, scale.1)));
            commands.spawn((ClusterMesh(mesh.clone()), mat.clone(), t, NotShadowCaster));
        }
    };
    under("fern.wecl", leafy("fern"), 420, 6, 1.5, 11.0, 60.0, (0.2, 0.42));
    under("plant.wecl", leafy("fern"), 70, 7, 2.0, 12.0, 45.0, (0.4, 0.7));
    under("grass.wecl", leafy("grass"), 260, 9, 0.9, 7.5, 34.0, (0.28, 0.5));
}

/// Snapshot poses show a state: weather by the pose name, the fire well fed, the player seated for `sit-by-fire`.
fn pose_state(cfg: Res<RunConfig>, mut game: ResMut<Game>, mut weather: ResMut<Weather>, mut done: Local<bool>, mut player: Query<(&mut Transform, &mut ThirdPerson, &mut Character), With<Walker>>, ground: Option<Res<Heightfield>>, placed: Option<Res<Placed>>, mut report: ResMut<SceneReport>) {
    if let Some(p) = placed.filter(|p| p.is_added()) {
        report.set("trees", p.trees);
    }
    let (Some(pose), Some(ground)) = (cfg.pose.as_deref(), ground) else { return };
    if !*done {
        *done = true;
        if cfg.get("wood").is_none() {
            game.fed = 5;
        }
        if let Some(i) = WEATHERS.iter().position(|w| pose.ends_with(w)).filter(|_| cfg.get("weather").is_none()) {
            game.weather = i;
            *weather = weather_of(WEATHERS[i]);
        }
        // a snapshot shows the settled state: soaked ground in rain, a snow cover in snow
        game.wet = if weather.kind == we::WeatherKind::Rain { 1.0 } else { 0.0 };
        game.snow = if weather.kind == we::WeatherKind::Snow { 1.0 } else { 0.0 };
    }
    if pose == "spiders" {
        for (_, _, mut c) in &mut player {
            if c.action.is_none() {
                c.play("Sword_Regular_A").upper_body();
                c.seek = Some(0.22);
            }
        }
    }
    if pose == "sit-by-fire" {
        for (mut t, mut tp, mut c) in &mut player {
            t.translation = Vec3::new(SEAT[0], ground.height(SEAT[0], SEAT[1]), SEAT[1]);
            tp.facing = 0.0;
            if c.action.is_none() {
                c.play("Sitting_Idle_Loop");
                c.seek = Some(0.6);
            }
        }
    }
}

/// Weather: keys 1-4, the touch button cycles.
fn controls(keys: Res<ButtonInput<KeyCode>>, mut game: ResMut<Game>, mut weather: ResMut<Weather>, mut commands: Commands, sounds: Res<Sounds>, rain: Query<Entity, With<RainLoop>>) {
    let pressed = hud::poll();
    let mut pick = [KeyCode::Digit1, KeyCode::Digit2, KeyCode::Digit3, KeyCode::Digit4].iter().position(|k| keys.just_pressed(*k));
    if pressed.weather {
        pick = Some((game.weather + 1) % WEATHERS.len());
    }
    if let Some(i) = pick.filter(|i| *i != game.weather) {
        game.weather = i;
        *weather = weather_of(WEATHERS[i]);
    }
    let raining = weather.kind == we::WeatherKind::Rain;
    if raining && rain.is_empty() {
        commands.spawn((sounds.ambient(SoundKind::Rain, 0.5), RainLoop));
    } else if !raining {
        for e in &rain {
            commands.entity(e).despawn();
        }
    }
    if pressed.interact {
        commands.insert_resource(Pressed);
    }
}

/// Pick firewood up, feed the fire, sit down by it; moving stands up.
fn interact(mut commands: Commands, keys: Res<ButtonInput<KeyCode>>, touch: Option<Res<Pressed>>, input: Res<WalkInput>, time: Res<Time>, cfg: Res<RunConfig>, mut game: ResMut<Game>, mut fight: ResMut<combat::Fight>, mut player: Query<(&mut Transform, &mut ThirdPerson, &mut Character), (With<Walker>, Without<Firewood>)>, wood: Query<(Entity, &Transform), With<Firewood>>, ground: Option<Res<Heightfield>>, ready: Res<SceneReady>, mut test: Local<(u32, f32)>, mut report: ResMut<SceneReport>) {
    let mut act = keys.just_pressed(KeyCode::KeyE) || touch.is_some();
    // `?selftest=1` (with `tour=0`): plays the goal without input — warp to each bundle, pick it up, feed the fire,
    // sit down — and writes what happened to `scene.selftest` in the `we run` report.
    if cfg.get("selftest").as_deref() == Some("1") && ready.0 && test.0 < 18 {
        test.1 += time.delta_secs();
        if test.1 > 0.5 {
            test.1 = 0.0;
            let k = test.0;
            test.0 += 1;
            if let Ok((mut at, _, _)) = player.single_mut() {
                if k % 2 == 0 {
                    let to = match k {
                        0 | 2 | 6 | 8 | 12 => Vec2::from(WOOD[[0, 1, 0, 2, 3, 0, 4][(k / 2) as usize]]) + Vec2::new(0.9, 0.0),
                        16 => Vec2::new(0.4, 1.3),
                        _ => Vec2::new(1.8, -1.6), // 4, 10, 14: to the fire
                    };
                    at.translation.x = to.x;
                    at.translation.z = to.y;
                } else {
                    act = true;
                    let p = at.translation;
                    report.set("selftest", format!("step {k}: at ({:.1}, {:.1}, {:.1}) fed {} carried {} sitting {} won {}", p.x, p.y, p.z, game.fed, game.carried, game.sitting, game.won.is_some()));
                    report.set(&format!("hud{k}"), hud::dom_text());
                }
            }
        }
    }
    if touch.is_some() {
        commands.remove_resource::<Pressed>();
    }
    if let Some(t) = game.won.as_mut() {
        *t += time.delta_secs();
    }
    let (Ok((mut at, mut tp, mut body)), Some(ground)) = (player.single_mut(), ground) else { return };
    if cfg.pose.is_some() {
        return;
    }
    if fight.dead {
        game.prompt = "get up";
        if act {
            combat::revive(&mut fight);
        }
        return;
    }
    let here = at.translation.xz();
    if game.sitting {
        game.prompt = "";
        tp.facing = 0.0;
        if input.movement.length() > 0.2 || input.jump {
            game.sitting = false;
            body.play_once("Sitting_Exit");
        }
        return;
    }
    let near_wood = wood.iter().find(|(_, t)| t.translation.xz().distance(here) < 1.7);
    let near_fire = here.length() < 2.7;
    let near_seat = here.distance(Vec2::new(0.0, 2.0)) < 1.3;
    let full = game.carried >= 2; // two bundles are an armful: several trips through the dark
    let prompt = if near_wood.is_some() && full {
        "arms full: feed the fire first"
    } else if near_wood.is_some() {
        "pick up the firewood"
    } else if near_fire && game.carried > 0 {
        "put the wood on the fire"
    } else if near_seat {
        "sit by the fire"
    } else {
        ""
    };
    if game.prompt != prompt {
        game.prompt = prompt;
    }
    if !act {
        return;
    }
    if near_wood.is_some() && full {
    } else if let Some((e, _)) = near_wood {
        commands.entity(e).despawn();
        game.carried += 1;
        body.play_once("PickUp_Table");
    } else if near_fire && game.carried > 0 {
        game.fed = (game.fed + game.carried).min(5);
        game.carried = 0;
        body.play_once("PickUp_Table");
        if game.fed == 5 && game.won.is_none() {
            game.won = Some(0.0);
        }
        report.set("firewood", game.fed);
    } else if near_seat {
        game.sitting = true;
        at.translation = Vec3::new(SEAT[0], ground.height(SEAT[0], SEAT[1]), SEAT[1]);
        tp.facing = 0.0;
        body.play_once("Sitting_Enter").then("Sitting_Idle_Loop");
    }
}

/// The fire grows with every bundle and struggles in rain and snow; the lantern burns brighter once the camp is safe.
fn fire_and_light(time: Res<Time>, weather: Res<Weather>, mut game: ResMut<Game>, mut fires: Query<&mut Fire>, mut lantern: Query<&mut PointLight, With<Lantern>>, mut terrain: Query<&mut ClusterMaterial, With<Terrain>>, mut shown: Local<(f32, f32)>, mut report: ResMut<SceneReport>) {
    // the ground answers the weather: rain soaks it (darker, glossy: the fire and the moon glint in it), snow settles
    let dt = time.delta_secs();
    let (rain, snow) = (weather.kind == we::WeatherKind::Rain, weather.kind == we::WeatherKind::Snow);
    game.wet = (game.wet + if rain { dt / 8.0 } else { -dt / 20.0 }).clamp(0.0, 1.0);
    game.snow = (game.snow + if snow { dt / 25.0 } else { -dt / 15.0 }).clamp(0.0, 1.0);
    if (shown.0 - game.wet).abs() > 0.02 || (shown.1 - game.snow).abs() > 0.02 || game.is_added() {
        *shown = (game.wet, game.snow);
        for mut m in &mut terrain {
            let dry = Vec3::new(0.62, 0.54, 0.44);
            let c = dry.lerp(Vec3::new(0.3, 0.27, 0.24), game.wet).lerp(Vec3::new(2.4, 2.5, 2.7), game.snow * 0.85);
            m.base_color = Color::srgb(c.x, c.y, c.z);
            m.perceptual_roughness = 1.0 - 0.62 * game.wet;
        }
    }
    let wet = match weather.kind {
        we::WeatherKind::Rain => 1.0 - 0.5 * weather.intensity,
        we::WeatherKind::Snow => 1.0 - 0.2 * weather.intensity,
        _ => 1.0,
    };
    let fed = game.fed as f32;
    let target = (0.3 + 0.17 * fed) * wet;
    game.fire += (target - game.fire) * (time.delta_secs() * 1.5).min(1.0);
    let base = Fire { light: 1_500_000.0, light_range: 30.0, ..Fire::scaled(0.55 + 0.11 * fed) };
    for mut fire in &mut fires {
        if (fire.intensity - game.fire).abs() > 0.002 || fire.size != base.size {
            *fire = Fire { intensity: game.fire, smoke: if wet < 1.0 { 1.0 } else { base.smoke }, ..base.clone() };
        }
    }
    for mut l in &mut lantern {
        let want = if game.fed >= 5 { 70_000.0 } else { 30_000.0 };
        if l.intensity != want {
            l.intensity = want;
        }
    }
    if weather.is_changed() {
        report.set("weather_name", WEATHERS[game.weather]);
        report.set("fire_strength", (target * 100.0).round() / 100.0);
    }
}
