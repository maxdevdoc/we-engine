//! Week 15 demo: an animated third-person character on the walker-template terrain.
//!
//! `Walker` + `ThirdPerson` + `Character::new("hero.glb")`: WASD / stick to move (camera-relative), mouse / drag to
//! orbit, Shift to run, Space to jump, C to sit down and stand up. Assets: `sh tools/gen-assets.sh` (needs the CC0
//! sources from bench/showcase/tools/fetch-assets.sh).
//!
//! Poses: `idle`, `face`, `walk`, `run`, `jump`, `sit` are free cameras beside the character with its animation state
//! pinned (what snapshots judge the skinning by); `behind` and `wall` are ground poses = the gameplay camera
//! (`wall`: the player stands with its back to the cabin, so the camera has to pull in).
//! Page flags: `hero=0` (no Character: the capsule body), `hero=ranger` (the Ranger outfit with the base body's head), `fp=1` (first person: no ThirdPerson, no Character),
//! `auto=1` (a scripted 20 s lap instead of input: stand, walk, run a curve, stop, sit, stand up; for the native
//! video `cargo run -p character-spike -- --auto 1 --autostart 10 --side 1 --tour 0 --video lap.mp4 --secs 31`).
use we::prelude::*;

const SPAWN: [f32; 2] = [0.0, 14.0];
const CABIN: [f32; 2] = [6.0, -10.0];

fn main() {
    we::app("Character")
        .add_systems(Startup, setup)
        .add_systems(Update, populate.run_if(resource_added::<Heightfield>))
        .add_systems(Update, (pose_state, sit, autopilot).before(we::advanced::WeSet::Player))
        .add_systems(Update, report.after(we::advanced::WeSet::Player))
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
    player.insert((Walker { flashlight: false, ..default() }, ThirdPerson::default()));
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

/// Once the terrain is in: cabin (a wall for the camera), trees and rocks (footprints), poses around the spawn point.
fn populate(mut commands: Commands, ground: Res<Heightfield>, assets: Res<AssetServer>, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>, mut walkers: Query<&mut Walker>) {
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
    if cfg.get("auto").as_deref() != Some("1") || !ready.0 {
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
            if t > 14.0 && t - dt <= 14.0 {
                c.play_once("Sitting_Enter").then("Sitting_Idle_Loop");
            }
            if t > 18.0 && t - dt <= 18.0 {
                c.play_once("Sitting_Exit");
            }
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
