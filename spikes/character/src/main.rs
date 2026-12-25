//! Week 15 demo: an animated third-person character on the walker-template terrain.
//!
//! `Walker` + `ThirdPerson` + `Character::new("hero.glb")`: WASD / stick to move (camera-relative), mouse / drag to
//! orbit, Shift to run, Space to jump, C to sit down and stand up. Assets: `sh tools/gen-assets.sh` (needs the CC0
//! sources from spikes/character/tools/fetch-assets.sh).
//!
//! Combat: sword (`hand_r`) and shield (`lowerarm_l`) as `Prop`s on `BoneSocket`s; J / left click / touch ATK = an upper-body
//! slash with a hit window, K / right click / touch BLK = shield up; eight spiders (`Character` + `Mover`, their own rig) close in, bite, and die when the
//! blade sweeps them. Poses `armed`, `armed_run`, `slash`, `spiders` show it.
//!
//! Poses: `idle`, `face`, `walk`, `run`, `jump`, `sit` are free cameras beside the character with its animation state
//! pinned (what snapshots judge the skinning by); `behind` and `wall` are ground poses = the gameplay camera
//! (`wall`: the player stands with its back to the cabin, so the camera has to pull in).
//! Page flags: `hero=0` (no Character: the capsule body), `hero=ranger` (the Ranger outfit with the base body's head), `fp=1` (first person: no ThirdPerson, no Character),
//! `auto=fight` (stand and slash every 2 s while the spiders come), `auto=1` (a scripted 20 s lap instead of input: stand, walk, run a curve, stop, sit, stand up; for the native
//! video `cargo run -p character-spike -- --auto 1 --autostart 10 --side 1 --tour 0 --video lap.mp4 --secs 31`).
use we::prelude::*;

/// An enemy: a `Character` with its own rig driven by a `Mover`.
#[derive(Component)]
struct Spider {
    alive: bool,
    cooldown: f32,
}
/// The sword prop (its blade runs along local +Y from the grip).
#[derive(Component)]
struct Sword;
const SWORD_LENGTH: f32 = 0.8;
/// Spider model scale (the file is ~6 units wide) and the ground speed its walk clip looks right at.
const SPIDER_SCALE: f32 = 0.22;
const SPIDER_SPEED: f32 = 2.4;
const SPIDER_RING: f32 = 4.5;

const SPAWN: [f32; 2] = [0.0, 14.0];
const CABIN: [f32; 2] = [6.0, -10.0];

fn main() {
    we::app("Character")
        .add_systems(Startup, setup)
        .add_systems(Update, populate.run_if(resource_added::<Heightfield>))
        .add_systems(Update, (pose_state, sit, autopilot).before(we::advanced::WeSet::Player))
        .add_systems(Update, report.after(we::advanced::WeSet::Player))
        .add_systems(Update, (spider_brain, sword_fight).before(we::advanced::WeSet::Player))
        .run();
}

fn setup(mut commands: Commands, assets: Res<AssetServer>, cfg: Res<RunConfig>) {
    let ground = ClusterMaterial { textures: ClusterTextures::load(&assets, "ground"), uv_scale: 6.0, perceptual_roughness: 1.0, ..default() };
    commands.spawn((ClusterMesh(assets.load("terrain-1.wecl")), ground, Terrain));
    // a bright moonlit night: the character has to read against the ground
    commands.spawn(moonlight(Vec3::new(-0.35, -1.0, -0.5), 9000.0));
    commands.insert_resource(Atmosphere { ambient_brightness: 700.0, ..default() });
    let flag = |k: &str| cfg.get(k);
    let mut player = commands.spawn(Walker::looking(SPAWN[0], SPAWN[1], Vec2::from(CABIN)));
    if flag("fp").as_deref() == Some("1") {
        return;
    }
    player.insert((Walker { flashlight: false, ..default() }, ThirdPerson { action_buttons: true, ..default() }));
    // sword in the right hand, shield on the left forearm: children of the character, placed in the bone's frame
    // (`armed=0` leaves the hands empty; `swordrot=` / `shieldrot=` degrees and `swordpos=` / `shieldpos=` metres retune)
    if flag("armed").as_deref() != Some("0") && flag("hero").as_deref() != Some("0") {
        let hero = player.id();
        let v3 = |k: &str, d: [f32; 3]| -> Vec3 {
            let p: Vec<f32> = flag(k).map(|v| v.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or_default();
            if p.len() == 3 { Vec3::new(p[0], p[1], p[2]) } else { Vec3::from(d) }
        };
        let place = |pos: Vec3, deg: Vec3| Transform::from_translation(pos).with_rotation(Quat::from_euler(EulerRot::XYZ, deg.x.to_radians(), deg.y.to_radians(), deg.z.to_radians()));
        let sword = place(v3("swordpos", SWORD_POS), v3("swordrot", SWORD_ROT));
        let shield = place(v3("shieldpos", SHIELD_POS), v3("shieldrot", SHIELD_ROT));
        player.commands().spawn((Prop::new("sword.glb"), BoneSocket::new("hand_r").offset(sword), Sword, ChildOf(hero)));
        player.commands().spawn((Prop::new("shield.glb"), BoneSocket::new("lowerarm_l").offset(shield), ChildOf(hero)));
    }
    match flag("hero").as_deref() {
        Some("0") => {}
        Some("ranger") => {
            player.insert(Character::new("ranger.glb"));
        }
        _ => {
            player.insert(Character::new("hero.glb"));
        }
    }
}

const SWORD_POS: [f32; 3] = [0.0, 0.09, 0.03];
const SWORD_ROT: [f32; 3] = [90.0, 0.0, 0.0];
const SHIELD_POS: [f32; 3] = [0.05, 0.14, 0.0];
const SHIELD_ROT: [f32; 3] = [0.0, -90.0, 0.0]; // face outward (90 put the painted face against the body)

/// Once the terrain is in: cabin (a wall for the camera), trees and rocks (footprints), poses around the spawn point.
fn populate(mut commands: Commands, ground: Res<Heightfield>, cfg: Res<RunConfig>, assets: Res<AssetServer>, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>, mut walkers: Query<&mut Walker>) {
    for mut w in &mut walkers {
        let d = Vec2::from(CABIN) - Vec2::from(SPAWN);
        w.yaw = f32::atan2(-d.x, -d.y);
    }
    let y = ground.height(CABIN[0], CABIN[1]);
    let orm = assets.load("planks.orm.wetex");
    let wood = mats.add(StandardMaterial {
        base_color_texture: Some(assets.load("planks.base.wetex")),
        metallic_roughness_texture: Some(orm.clone()),
        occlusion_texture: Some(orm),
        perceptual_roughness: 1.0,
        ..default()
    });
    commands.spawn((Mesh3d(meshes.add(Cuboid::new(5.0, 2.8, 4.0))), MeshMaterial3d(wood.clone()), Transform::from_xyz(CABIN[0], y + 1.2, CABIN[1]), Collider::Rect(Vec2::new(2.5, 2.0))));
    commands.spawn((Mesh3d(meshes.add(Cuboid::new(5.6, 0.25, 4.8))), MeshMaterial3d(wood), Transform::from_xyz(CABIN[0], y + 2.75, CABIN[1])));
    commands.spawn((PointLight { color: Color::srgb(1.0, 0.62, 0.3), intensity: 120_000.0, range: 14.0, shadow_maps_enabled: false, ..default() }, Transform::from_xyz(CABIN[0], y + 1.4, CABIN[1] + 2.3)));
    let away = |p: Vec3| p.xz().distance(Vec2::from(CABIN)) > 7.0 && p.xz().distance(Vec2::from(SPAWN)) > 5.0;
    let trees = [assets.load("tree-1.wecl"), assets.load("tree-2.wecl")];
    let leaves = ClusterSlot { alpha_cutoff: 0.5, perceptual_roughness: 0.8, ..default() };
    let tree_mat = ClusterMaterial { textures: ClusterTextures::load(&assets, "tree"), slots: vec![leaves], double_sided: true, uv_scale: 2.0, perceptual_roughness: 1.0, variation: 0.35, ..default() };
    let mut rng = Rng::new(7);
    for (i, p) in ground.scatter(200, 1, 4.0, 3.5, away).into_iter().enumerate() {
        let t = Transform::from_translation(p - Vec3::Y * 0.2).with_rotation(Quat::from_rotation_y(rng.range(0.0, std::f32::consts::TAU))).with_scale(Vec3::splat(rng.range(0.8, 1.25)));
        commands.spawn((ClusterMesh(trees[i % 2].clone()), tree_mat.clone(), t, Collider::Circle(0.3)));
    }
    let rock = assets.load("rock-1.wecl");
    let rock_mat = ClusterMaterial { textures: ClusterTextures::load(&assets, "rock"), triplanar: true, uv_scale: 0.6, perceptual_roughness: 1.0, variation: 0.5, ..default() };
    for p in ground.scatter(60, 2, 4.0, 3.0, away) {
        let s = rng.range(0.4, 1.6);
        commands.spawn((ClusterMesh(rock.clone()), rock_mat.clone(), Transform::from_translation(p - Vec3::Y * 0.3 * s).with_scale(Vec3::splat(s)), Collider::Circle(0.9)));
    }
    // enemies: `spiders=N` (default 8) in a ring around the spawn point, facing it
    let n: usize = cfg.get("spiders").and_then(|v| v.parse().ok()).unwrap_or(8);
    for i in 0..n {
        let a = i as f32 / n.max(1) as f32 * std::f32::consts::TAU + 0.4;
        let (x, z) = (SPAWN[0] + a.sin() * SPIDER_RING, SPAWN[1] + a.cos() * SPIDER_RING);
        commands.spawn((
            // one gait: the walk clip is also the run clip, at one speed
            Character::new("spider.glb").clips("Spider_Idle", "Spider_Walk", "Spider_Walk", "Spider_Jump").speeds(SPIDER_SPEED, SPIDER_SPEED).scaled(SPIDER_SCALE),
            Mover::new(0.55),
            Transform::from_xyz(x, ground.height(x, z), z).with_rotation(Quat::from_rotation_y(a)),
            Spider { alive: true, cooldown: i as f32 * 0.3 },
        ));
    }
    // free cameras beside the spawn point (the character stays there), then two gameplay views
    let feet = Vec3::new(SPAWN[0], ground.height(SPAWN[0], SPAWN[1]), SPAWN[1]);
    let look = (feet + Vec3::Y * 0.95).to_array();
    let side = (feet + Vec3::new(3.4, 1.25, 0.6)).to_array();
    let front = (feet + Vec3::new(2.0, 1.45, -2.4)).to_array();
    commands.insert_resource(
        PoseCatalog::new()
            .pose("idle", front, look)
            .pose("face", (feet + Vec3::new(0.77, 1.62, -0.92)).to_array(), (feet + Vec3::Y * 1.58).to_array())
            .pose("walk", side, look)
            .pose("run", side, look)
            .pose("jump", side, (feet + Vec3::Y * 1.3).to_array())
            .pose("sit", front, (feet + Vec3::Y * 0.7).to_array())
            .pose("armed", (feet + Vec3::new(1.5, 1.35, -1.8)).to_array(), (feet + Vec3::Y * 1.05).to_array())
            .pose("armed_run", (feet + Vec3::new(2.4, 1.25, -0.9)).to_array(), look)
            .pose("slash", (feet + Vec3::new(1.9, 1.5, -1.9)).to_array(), (feet + Vec3::Y * 1.1).to_array())
            .pose("spiders", (feet + Vec3::new(4.5, 4.2, 7.5)).to_array(), (feet + Vec3::Y * 0.6).to_array())
            .ground_pose("behind", SPAWN, CABIN)
            // back to the cabin's south wall, 1.2 m from it, looking away: the camera would be inside the cabin
            .ground_pose("wall", [CABIN[0], CABIN[1] + 3.2], [CABIN[0], CABIN[1] + 30.0]),
    );
}

/// Pinned poses (`?pose=`, snapshots): the animation state each one shows. The controller leaves `facing`,
/// `altitude` and the `Character` state alone while a pose is pinned.
fn pose_state(cfg: Res<RunConfig>, mut q: Query<(&mut ThirdPerson, Option<&mut Character>)>) {
    let Some(pose) = cfg.pose.as_deref() else { return };
    // walking toward -Z, seen from +X: a profile view
    let (speed, airborne, altitude, seek, clip, facing) = match pose {
        "idle" => (0.0, false, 0.0, 0.4, None, -0.35),
        "armed" => (0.0, false, 0.0, 0.4, None, -0.69),
        "armed_run" => (5.0, false, 0.0, 0.18, None, -1.2),
        "slash" => (0.0, false, 0.0, 0.62, Some("Sword_Attack"), -0.69),
        "spiders" => (0.0, false, 0.0, 0.4, Some("Idle_Shield_Loop"), 3.6),
        "face" => (0.0, false, 0.0, 0.4, None, -0.69),
        "walk" => (2.2, false, 0.0, 0.30, None, 0.0),
        "run" => (5.0, false, 0.0, 0.18, None, 0.0),
        "jump" => (3.0, true, 0.7, 0.6, None, 0.0),
        "sit" => (0.0, false, 0.0, 0.5, Some("Sitting_Idle_Loop"), -0.35),
        _ => return,
    };
    for (mut tp, c) in &mut q {
        if tp.facing != facing || tp.altitude != altitude {
            (tp.facing, tp.altitude) = (facing, altitude);
        }
        let Some(mut c) = c else { continue };
        if c.speed != speed || c.airborne != airborne || c.seek != Some(seek) || c.action.as_deref() != clip {
            (c.speed, c.airborne, c.seek) = (speed, airborne, Some(seek));
            match clip {
                Some(name) => c.play(name),
                None => c.stop(),
            };
        }
    }
}

/// `auto=1`: moves the walker along a scripted path (the controller derives speed, facing and the animation
/// from the movement, as it does from input) and sits down at the end.
fn autopilot(cfg: Res<RunConfig>, time: Res<Time>, ready: Res<SceneReady>, mut st: Local<(f32, Option<f32>)>, mut q: Query<(&mut Walker, &mut Transform, Option<&mut Character>)>) {
    let mode = cfg.get("auto").unwrap_or_default();
    if !(mode == "1" || mode == "fight") || !ready.0 {
        return;
    }
    let dt = time.delta_secs();
    // `autostart=S`: seconds of standing first (a native video starts a few seconds after scene-ready)
    let start: f32 = cfg.get("autostart").and_then(|v| v.parse().ok()).unwrap_or(0.0);
    st.0 += dt;
    let t = st.0 - start;
    // (until s, speed m/s, turn rad/s)
    let legs = [(2.0, 0.0, 0.0), (6.0, 2.2, 0.0), (7.0, 2.2, 1.2), (11.0, 5.0, 0.5), (12.0, 2.2, 0.0), (20.0, 0.0, 0.0)];
    let (_, speed, turn) = legs.iter().copied().find(|l| t < l.0).unwrap_or((0.0, 0.0, 0.0));
    // `auto=fight`: stand and slash every two seconds while the spiders come (kills go to `scene.kills`)
    let (speed, turn) = if mode == "fight" { (0.0, 0.0) } else { (speed, turn) };
    // `side=1`: the camera looks at the body from its right instead of from behind (feet against the ground)
    let side = if cfg.get("side").as_deref() == Some("1") { -std::f32::consts::FRAC_PI_2 } else { 0.0 };
    for (mut w, mut tr, c) in &mut q {
        let heading = st.1.get_or_insert(w.yaw);
        if speed > 0.0 {
            *heading += turn * dt;
            tr.translation += Vec3::new(-heading.sin(), 0.0, -heading.cos()) * speed * dt;
        }
        w.yaw = *heading + side;
        if let Some(mut c) = c {
            // slashes while walking and running: the upper body swings, the legs keep their gait
            let slash = if mode == "fight" { t > 1.0 && (t % 2.0) < dt } else { [3.0f32, 5.0, 8.0, 9.5, 12.5].iter().any(|at| t > *at && t - dt <= *at) };
            if slash && cfg.get("armed").as_deref() != Some("0") && c.action.is_none() {
                c.play_once("Sword_Attack").upper_body().hit_window(0.35, 0.6);
            }
            if mode == "fight" {
                continue;
            }
            if t > 14.0 && t - dt <= 14.0 {
                c.play_once("Sitting_Enter").then("Sitting_Idle_Loop");
            }
            if t > 18.0 && t - dt <= 18.0 {
                c.play_once("Sitting_Exit");
            }
        }
    }
}

/// Spiders walk to the player, bite when close (the bite lands in the clip's hit window), and stop when dead.
/// On the `spiders` pose (pinned: nothing moves) every other one shows its walk.
#[allow(clippy::type_complexity)]
fn spider_brain(
    time: Res<Time>,
    cfg: Res<RunConfig>,
    ready: Res<SceneReady>,
    mut hero: Query<(&Transform, &mut Character), (With<ThirdPerson>, Without<Spider>)>,
    mut spiders: Query<(Entity, &mut Spider, &mut Mover, &mut Character, &Transform)>,
    mut events: MessageReader<CharacterEvent>,
) {
    let Ok((hero_t, mut hero_c)) = hero.single_mut() else { return };
    if cfg.pose.is_some() {
        for (i, (_, _, _, mut c, _)) in spiders.iter_mut().enumerate() {
            let speed = if i % 2 == 0 { SPIDER_SPEED } else { 0.0 };
            if c.speed != speed {
                (c.speed, c.seek) = (speed, Some(0.1 * i as f32));
            }
        }
        return;
    }
    if !ready.0 {
        return;
    }
    // a bite that reaches its hit window next to the player staggers him
    for ev in events.read() {
        if ev.phase == ActionPhase::HitStart
            && let Ok((_, _, _, _, t)) = spiders.get(ev.entity)
            && t.translation.distance(hero_t.translation) < 2.0
            && hero_c.action.as_deref() != Some("Hit_Chest")
        {
            hero_c.play_once("Hit_Chest").upper_body();
        }
    }
    for (_, mut s, mut m, mut c, t) in &mut spiders {
        if !s.alive {
            continue;
        }
        s.cooldown -= time.delta_secs();
        let dist = m.go_to(t.translation, hero_t.translation, SPIDER_SPEED, 1.2);
        if dist < 1.5 && s.cooldown <= 0.0 && c.action.is_none() {
            c.play_once("Spider_Attack").hit_window(0.45, 0.7);
            s.cooldown = 1.6;
        }
    }
}

/// `WalkInput::attack` (J / left click / touch ATK): a slash on the upper body (the legs keep walking). While the clip is in its hit window the blade
/// (hilt to tip, from the sword prop's transform) is tested against every living spider.
fn sword_fight(
    input: Res<WalkInput>,
    mut hero: Query<&mut Character, (With<ThirdPerson>, Without<Spider>)>,
    sword: Query<&GlobalTransform, With<Sword>>,
    mut spiders: Query<(&mut Spider, &mut Mover, &mut Character, &Transform)>,
    mut report: ResMut<SceneReport>,
    mut kills: Local<u32>,
    mut closest: Local<f32>,
) {
    if *closest == 0.0 {
        *closest = f32::MAX;
    }
    let Ok(mut c) = hero.single_mut() else { return };
    if input.attack && c.action.is_none() {
        c.play_once("Sword_Attack").upper_body().hit_window(0.35, 0.6);
    }
    // block while held: the shield-up idle on the upper body
    let blocking = c.action.as_deref() == Some("Idle_Shield_Loop");
    if input.block && c.action.is_none() {
        c.play("Idle_Shield_Loop").upper_body();
    } else if !input.block && blocking {
        c.stop();
    }
    let Ok(blade) = sword.single() else { return };
    if !c.hitting {
        return;
    }
    let (hilt, tip) = (blade.translation(), blade.transform_point(Vec3::Y * SWORD_LENGTH));
    // `scene.blade_gap`: the closest the blade has come to a living spider's centre while hitting (tuning aid)
    let gap = |c: Vec3| {
        let d = tip - hilt;
        (hilt + d * ((c - hilt).dot(d) / d.length_squared()).clamp(0.0, 1.0)).distance(c)
    };
    if let Some(g) = spiders.iter().filter(|s| s.0.alive).map(|s| gap(s.3.translation + Vec3::Y * 0.35)).reduce(f32::min)
        && g < *closest
    {
        *closest = g;
        report.set("blade_gap", (g * 100.0).round() / 100.0);
    }
    for (mut s, mut m, mut sc, t) in &mut spiders {
        // the spider is 1.3 m across and 0.4 m high: a 0.75 m sphere at body height
        if s.alive && sweep_hits(hilt, tip, 0.1, t.translation + Vec3::Y * 0.35, 0.75) {
            s.alive = false;
            m.velocity = Vec2::ZERO;
            sc.play_once("Spider_Death").and_hold();
            *kills += 1;
            report.set("kills", *kills);
        }
    }
}

/// C: sit down (enter, then stay seated) / stand up (exit, then back to locomotion). Moving stands up too.
fn sit(keys: Res<ButtonInput<KeyCode>>, input: Res<WalkInput>, mut q: Query<&mut Character>) {
    for mut c in &mut q {
        let seated = c.action.as_deref().is_some_and(|a| a == "Sitting_Idle_Loop" || a == "Sitting_Enter");
        if keys.just_pressed(KeyCode::KeyC) && !seated {
            c.play_once("Sitting_Enter").then("Sitting_Idle_Loop");
        } else if seated && (keys.just_pressed(KeyCode::KeyC) || input.movement.length() > 0.2) {
            c.play_once("Sitting_Exit");
        }
    }
}

/// `scene.character` in `we run`.
fn report(q: Query<(&ThirdPerson, Option<&Character>)>, mut report: ResMut<SceneReport>, mut last: Local<String>) {
    for (tp, c) in &q {
        let state = match c {
            Some(c) if c.action.is_some() => c.action.clone().unwrap_or_default(),
            Some(c) if c.airborne => "jump".into(),
            Some(c) if c.speed < c.walk_from => "idle".into(),
            Some(_) => "locomotion".into(),
            None => "capsule".into(),
        };
        let line = format!("{state} {:.1}", tp.camera_distance);
        if *last != line {
            *last = line;
            report.set("character", state);
            report.set("camera_distance", (tp.camera_distance * 100.0).round() / 100.0);
        }
    }
}
