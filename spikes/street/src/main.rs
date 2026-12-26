//! Week 19 demo (not a game) of decision 0038: a wet street at night under `Look::night()`.
//!
//! `?look=off|cinema|blockbuster|night|golden`, `?wet=0`, `?rain=1`, `?mirrors=0|1`, `?bars=2.39`.
use bevy::light::VolumetricLight;
use we::prelude::*;

const LENGTH: f32 = 150.0;

fn main() {
    we::app("we street")
        .insert_resource(
            PoseCatalog::new()
                .pose("road", [-1.6, 2.3, 9.0], [-1.2, 1.7, -20.0])
                .pose("low", [2.6, 0.55, 6.0], [0.4, 1.3, -14.0])
                .pose("puddle", [0.5, 1.7, 2.0], [-0.8, 0.0, -4.5]),
        )
        .insert_resource(Heightfield::flat(0.0, 100.0))
        .insert_resource(Look::night())
        .insert_resource(Atmosphere {
            sky: Color::srgb(0.13, 0.14, 0.27),
            ambient: Color::srgb(0.45, 0.55, 1.0),
            ambient_brightness: 260.0,
            fog_color: Color::srgb(0.24, 0.17, 0.18),
            fog_density: 0.02,
            volumetric_density: 0.035,
            beam: 0.12,
            ..default()
        })
        .add_systems(Startup, (street, options))
        .run();
}

fn options(mut commands: Commands, cfg: Res<RunConfig>, look: Option<ResMut<Look>>) {
    if let (Some(mut l), Some(b)) = (look, cfg.get("bars").and_then(|b| b.parse().ok())) {
        l.film.bars = b;
    }
    if cfg.get("rain").is_some() {
        commands.insert_resource(Weather::rain(0.8));
    }
}

fn street(mut commands: Commands, cfg: Res<RunConfig>, assets: Res<AssetServer>, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>) {
    let mut rng = Rng::new(7);
    commands.spawn((Walker { flashlight: false, ..Walker::looking(-1.6, 9.0, Vec2::new(-1.2, -20.0)).0 }, Transform::from_xyz(-1.6, 0.0, 9.0)));
    let mut plain = |c: Color, rough: f32| mats.add(StandardMaterial { base_color: c, perceptual_roughness: rough, ..default() });
    let snow = plain(Color::srgb(0.72, 0.76, 0.84), 0.95);
    let iron = plain(Color::srgb(0.03, 0.035, 0.04), 0.5);
    let walls: Vec<_> = [(0.36, 0.2, 0.15), (0.42, 0.33, 0.22), (0.25, 0.26, 0.3), (0.38, 0.27, 0.24)].map(|(r, g, b)| plain(Color::srgb(r, g, b), 0.9)).into();
    let paint: Vec<_> = [(0.5, 0.02, 0.02), (0.03, 0.05, 0.09), (0.3, 0.3, 0.28)].map(|(r, g, b)| plain(Color::srgb(r, g, b), 0.25)).into();
    let dark = plain(Color::srgb(0.015, 0.018, 0.025), 0.15);
    let mut glow = |r: f32, g: f32, b: f32| mats.add(StandardMaterial { base_color: Color::BLACK, emissive: LinearRgba::rgb(r, g, b), ..default() });
    let bulb = glow(60.0, 32.0, 10.0);
    let window = [glow(5.0, 2.7, 0.9), glow(3.0, 1.9, 0.9), glow(1.1, 1.5, 2.4)];
    let shop = glow(4.5, 2.4, 0.8);
    let red = glow(40.0, 1.2, 0.6);
    let white = glow(60.0, 55.0, 45.0);
    let cube = meshes.add(Cuboid::new(1.0, 1.0, 1.0));
    let ball = meshes.add(Sphere::new(0.07).mesh().ico(1).unwrap());
    let mut put = |mesh: &Handle<Mesh>, mat: &Handle<StandardMaterial>, at: Vec3, size: Vec3| {
        commands.spawn((Mesh3d(mesh.clone()), MeshMaterial3d(mat.clone()), Transform::from_translation(at).with_scale(size)));
    };

    for side in [-1.0f32, 1.0] {
        put(&cube, &snow, Vec3::new(side * 7.6, 0.06, -LENGTH * 0.5 + 15.0), Vec3::new(3.2, 0.24, LENGTH));
        let mut z = 14.0;
        while z > 14.0 - LENGTH {
            let (w, h) = (rng.range(9.0, 14.0), rng.range(4.0, 7.0).floor() * 3.2 + 1.5);
            let mid = z - w * 0.5;
            put(&cube, &walls[rng.range(0.0, 3.99) as usize], Vec3::new(side * 13.2, h * 0.5, mid), Vec3::new(8.0, h, w));
            put(&cube, &snow, Vec3::new(side * 13.0, h + 0.1, mid), Vec3::new(8.6, 0.25, w));
            put(&cube, &shop, Vec3::new(side * 9.19, 1.6, mid), Vec3::new(0.05, 1.7, w * 0.62));
            let n = (w / 1.9) as i32;
            for floor in 1..((h - 1.0) / 3.2) as i32 {
                for i in 0..n {
                    let lit = rng.range(0.0, 1.0);
                    let m = if lit < 0.45 { &window[rng.range(0.0, 2.99) as usize] } else { &dark };
                    let at = Vec3::new(side * 9.19, floor as f32 * 3.2 + 1.9, mid - w * 0.5 + (i as f32 + 0.5) * w / n as f32);
                    put(&cube, m, at, Vec3::new(0.06, 1.7, 0.95));
                    put(&cube, &snow, at + Vec3::new(-side * 0.08, -0.93, 0.0), Vec3::new(0.22, 0.08, 1.15));
                }
            }
            z -= w;
        }
        for i in 0..9 {
            let z = 4.0 - i as f32 * 14.0 - if side > 0.0 { 7.0 } else { 0.0 };
            put(&cube, &iron, Vec3::new(side * 6.3, 2.6, z), Vec3::new(0.12, 5.2, 0.12));
            put(&cube, &iron, Vec3::new(side * 5.8, 5.2, z), Vec3::new(1.1, 0.09, 0.09));
            put(&cube, &bulb, Vec3::new(side * 5.3, 5.05, z), Vec3::new(0.45, 0.12, 0.3));
        }
        for i in 0..8 {
            let z = -3.0 - i as f32 * 11.0 - rng.range(0.0, 3.0);
            car(&mut put, &cube, &paint[rng.range(0.0, 2.99) as usize], &dark, &red, &white, Vec3::new(side * 4.7, 0.0, z), side > 0.0);
        }
    }
    // the car ahead
    car(&mut put, &cube, &paint[0], &dark, &red, &white, Vec3::new(1.3, 0.0, -5.5), true);
    // garlands across the street
    for k in 0..8 {
        let z = -4.0 - k as f32 * 9.0;
        for i in 0..=26 {
            let t = i as f32 / 13.0 - 1.0;
            put(&ball, &bulb, Vec3::new(t * 9.0, 6.4 + 1.5 * t * t, z), Vec3::ONE);
        }
    }

    for i in 0..9 {
        for side in [-1.0f32, 1.0] {
            let z = 4.0 - i as f32 * 14.0 - if side > 0.0 { 7.0 } else { 0.0 };
            commands.spawn((
                SpotLight { intensity: 2_500_000.0, range: 22.0, color: Color::srgb(1.0, 0.7, 0.38), outer_angle: 1.35, inner_angle: 0.6, shadow_maps_enabled: false, ..default() },
                Transform::from_xyz(side * 5.3, 4.95, z).looking_to(Vec3::new(side * 0.25, -1.0, 0.0), Vec3::Z),
                VolumetricLight,
            ));
        }
    }

    let tex = |n: &str| Some(assets.load(format!("street.{n}.wetex")));
    let asphalt = mats.add(StandardMaterial {
        base_color: Color::srgb(0.22, 0.225, 0.24),
        base_color_texture: tex("base"),
        normal_map_texture: tex("normal"),
        metallic_roughness_texture: tex("orm"),
        perceptual_roughness: 1.0,
        uv_transform: bevy::math::Affine2::from_scale(Vec2::new(11.0, LENGTH / 1.1)),
        ..default()
    });
    let mut plane: Mesh = Plane3d::default().mesh().size(12.2, LENGTH).into();
    plane.generate_tangents().expect("a plane has UVs");
    let mut road = commands.spawn((Mesh3d(meshes.add(plane)), MeshMaterial3d(asphalt), Transform::from_xyz(0.0, 0.0, 15.0 - LENGTH * 0.5)));
    if cfg.get("wet").as_deref() != Some("0") {
        road.insert(Wet { rain: cfg.get("rain").is_some() as u32 as f32, ..default() });
    }
}

#[allow(clippy::too_many_arguments)]
fn car(
    put: &mut impl FnMut(&Handle<Mesh>, &Handle<StandardMaterial>, Vec3, Vec3),
    cube: &Handle<Mesh>,
    paint: &Handle<StandardMaterial>,
    dark: &Handle<StandardMaterial>,
    red: &Handle<StandardMaterial>,
    white: &Handle<StandardMaterial>,
    at: Vec3,
    away: bool,
) {
    put(cube, paint, at + Vec3::new(0.0, 0.72, 0.0), Vec3::new(1.75, 0.6, 4.2));
    put(cube, dark, at + Vec3::new(0.0, 1.22, 0.1), Vec3::new(1.5, 0.5, 2.1));
    put(cube, paint, at + Vec3::new(0.0, 1.5, 0.1), Vec3::new(1.45, 0.08, 1.9));
    for x in [-0.8, 0.8] {
        for z in [-1.3, 1.3] {
            put(cube, dark, at + Vec3::new(x, 0.32, z), Vec3::new(0.22, 0.64, 0.64));
        }
        // the player looks along -Z: lamps on the near end
        put(cube, if away { red } else { white }, at + Vec3::new(x * 0.86, 0.8, 2.11), Vec3::new(0.32, 0.16, 0.05));
    }
}
