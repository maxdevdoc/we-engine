//! Nightwalk — night forest walker on `we` (benchmark «Бродилка», attempt B).
//! Run: `sh tools/gen-assets.sh && we build web && we run --device mac-chrome --port 4440`.
//!
//! Scene: hilly forest (spruces, snags, rocks, logs, stumps, grass, ferns), a log cabin with an interior
//! and warm windows, a lake with a dock. Lake reflections: the terrain has a hole under the water and the
//! world near the lake is instanced a second time mirrored across the water plane (plus a symmetric sky
//! dome), seen through a glossy, semi-transparent, rippled water surface.
mod terrain;

use std::f32::consts::{PI, TAU};
use terrain::*;
use we::bevy::asset::RenderAssetUsages;
use we::bevy::math::Affine2;
use we::bevy::mesh::{Indices, PrimitiveTopology};
use we::bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use we::prelude::*;
// Workaround: Bevy's derive macros (Component, Resource) expand to `bevy_ecs::…` when the crate has no
// direct `bevy` dependency; the facade re-exports it, so alias it here.
use we::bevy::ecs as bevy_ecs;

const START: [f32; 2] = [6.0, 10.0];
const FOREST: [f32; 2] = [42.0, 34.0];
const MOON_DIR: Vec3 = Vec3::new(-0.42, -0.62, -0.66); // direction the moonlight travels

/// Cabin yaw: the door (local +Z) faces the start point.
fn cabin_yaw() -> f32 {
    f32::atan2(START[0] - CABIN[0], START[1] - CABIN[1])
}
/// Cabin-local (x, z) -> world (x, z).
fn cab(x: f32, z: f32) -> [f32; 2] {
    let p = Quat::from_rotation_y(cabin_yaw()) * Vec3::new(x, 0.0, z);
    [CABIN[0] + p.x, CABIN[1] + p.z]
}
/// A point on the lake shore in direction `dir` from the lake center, `back` metres inland.
fn shore(dir: Vec2, back: f32) -> [f32; 2] {
    let d = dir.normalize();
    let mut p = Vec2::from(LAKE);
    while ground(p.x, p.y) < WATER + 0.3 {
        p += d * 0.25;
    }
    (p + d * back).into()
}
fn lake_pose_at() -> [f32; 2] {
    shore(Vec2::new(0.45, -1.0), 1.0)
}

/// South-west shore, looking across the lake toward the moon (moon + its reflection).
fn moonlake_eye() -> [f32; 3] {
    let p = shore(Vec2::new(-0.55, -0.85), 1.5);
    [p[0], ground(p[0], p[1]) + 1.65, p[1]]
}

fn main() {
    let cabin_c = cab(0.0, 0.0);
    let mut app = we::app("Nightwalk");
    app.insert_resource(
        PoseCatalog::new() // names = Cargo.toml [package.metadata.we] poses
            .ground_pose("start", START, CABIN)
            .ground_pose("cabin", cab(1.6, 6.5), cab(-0.6, 0.0))
            .ground_pose("interior", cab(2.0, 1.7), cab(-2.0, -0.5))
            .ground_pose("lake", lake_pose_at(), cab(0.0, 0.0))
            .ground_pose("forest", FOREST, [70.0, 62.0])
            .pose("moonlake", moonlake_eye(), (Vec3::from(moonlake_eye()) + Vec3::new(0.42, 0.33, 0.66) * 30.0).into())
            .pose("overview", [28.0, 34.0, 38.0], [cabin_c[0] - 12.0, 0.0, cabin_c[1] - 8.0]),
    )
    // The walkable ground is the same function the terrain mesh was generated from (lake = 1 m under water).
    .insert_resource(walk_heightfield())
    .insert_resource(Atmosphere {
        sky: Color::srgb(0.008, 0.011, 0.022),
        ambient: Color::srgb(0.4, 0.48, 0.8),
        ambient_brightness: 130.0,
        fog_color: Color::srgb(0.02, 0.028, 0.045),
        fog_density: 0.022,
        volumetric_density: 0.03,
        beam: 0.018,
        // remeasure on main 1037e90: new fields; None = uniform, as before (ground_mist sets the height fog itself)
        fog_height: None,
        fog_falloff: 0.3,
    })
    .add_systems(Startup, (setup, cluster_tuning))
    .add_systems(Update, (populate.run_if(resource_added::<Heightfield>), follow_sky, animate_water, lantern_flicker, camera_fx, ground_mist, report));
    app.run();
}

fn walk_heightfield() -> Heightfield {
    let n = 520;
    let step = 2.0 * HALF / (n - 1) as f32;
    let mut pts = Vec::with_capacity(n * n);
    for j in 0..n {
        for i in 0..n {
            let (x, z) = (-HALF + i as f32 * step, -HALF + j as f32 * step);
            pts.push(Vec3::new(x, ground(x, z), z));
        }
    }
    Heightfield::from_points(&pts, n)
}

#[derive(Component)]
struct SkyDome;
#[derive(Component)]
struct Lantern(f32);
#[derive(Resource)]
struct WaterMat(Handle<StandardMaterial>);

fn setup(mut commands: Commands, cfg: Res<RunConfig>, assets: Res<AssetServer>, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>, mut images: ResMut<Assets<Image>>) {
    commands.spawn((ClusterMesh(assets.load("terrain.wecl")), ClusterMaterial { base_color: Color::srgb(0.13, 0.13, 0.09), double_sided: false, ..default() }, Terrain));
    commands.spawn(moonlight(MOON_DIR, 6000.0));
    let _ = &mut images;
    commands.spawn(Walker::looking(START[0], START[1], Vec2::from(CABIN)));

    let off = |k: &str| cfg.get(k).as_deref() == Some("0");
    if !off("sky") {
    // Sky dome (symmetric about the water plane, so its lower half is the sky's reflection) + moon + stars.
    commands.spawn((
        Mesh3d(meshes.add(sky_dome_mesh(cfg.get("stars").as_deref() != Some("0"), cfg.get("skycolor").as_deref() != Some("0")))),
        MeshMaterial3d(mats.add(StandardMaterial { base_color: Color::WHITE, unlit: true, fog_enabled: false, cull_mode: None, ..default() })),
        Transform::from_xyz(0.0, WATER, 0.0),
        SkyDome,
        we::bevy::light::NotShadowCaster,
    ));
    // The moon disc is part of the dome mesh: separate emissive moon spheres crashed iPhone 11 Safari (release
    // build, `RangeError: Length out of range of buffer`, reproducible 4/4; gone with ?moon=0). See REPORT.md.
    }
    if off("water") {
        return;
    }
    // Water: glossy, semi-transparent (the mirrored world shows through), tiling ripple normal map.
    let normal = images.add(ripple_normal_map(256));
    let water = mats.add(StandardMaterial {
        base_color: Color::srgba(0.004, 0.007, 0.01, 0.3),
        alpha_mode: AlphaMode::Premultiplied,
        perceptual_roughness: 0.06,
        reflectance: 0.9,
        normal_map_texture: Some(normal),
        ..default()
    });
    commands.insert_resource(WaterMat(water.clone()));
    let size = Vec2::new(LAKE_R[0] * 2.5, LAKE_R[1] * 2.6);
    let mut plane = Mesh::from(Plane3d::default().mesh().size(size.x, size.y).subdivisions(8));
    // uv in metres / 6 so the ripples have a constant world scale
    if let Some(we::bevy::mesh::VertexAttributeValues::Float32x2(uv)) = plane.attribute_mut(Mesh::ATTRIBUTE_UV_0) {
        for t in uv.iter_mut() {
            t[0] *= size.x / 6.0;
            t[1] *= size.y / 6.0;
        }
    }
    plane.generate_tangents().ok();
    commands.spawn((Mesh3d(meshes.add(plane)), MeshMaterial3d(water), Transform::from_xyz(LAKE[0], WATER, LAKE[1]), we::bevy::light::NotShadowCaster));
}

/// Inverted sphere with a night gradient (horizon glow, moon halo), mirrored below the horizon, + stars.
fn sky_dome_mesh(with_stars: bool, with_colors: bool) -> Mesh {
    let (r, rings, segs) = (700.0f32, 48, 96);
    let to_moon = -MOON_DIR.normalize();
    let mut pos = vec![];
    let mut col = vec![];
    let mut idx: Vec<u32> = vec![];
    let color = |d: Vec3| -> [f32; 4] {
        let up = d.y.abs();
        let zen = Vec3::new(0.0025, 0.0035, 0.009);
        let hor = Vec3::new(0.012, 0.016, 0.03);
        let mut c = hor.lerp(zen, up.powf(0.45));
        let md = Vec3::new(d.x, d.y.abs(), d.z).dot(to_moon).max(0.0);
        c += Vec3::new(0.05, 0.06, 0.09) * md.powf(24.0) + Vec3::new(0.012, 0.015, 0.025) * md.powf(4.0);
        [c.x, c.y, c.z, 1.0]
    };
    for i in 0..=rings {
        let th = i as f32 / rings as f32 * PI;
        for j in 0..=segs {
            let ph = j as f32 / segs as f32 * TAU;
            let d = Vec3::new(th.sin() * ph.cos(), th.cos(), th.sin() * ph.sin());
            pos.push((d * r).to_array());
            col.push(color(d));
        }
    }
    let w = segs as u32 + 1;
    for i in 0..rings as u32 {
        for j in 0..segs as u32 {
            let a = i * w + j;
            idx.extend_from_slice(&[a, a + 1, a + w, a + 1, a + w + 1, a + w]);
        }
    }
    // stars (upper hemisphere + their reflection)
    let mut rng = Rng::new(99);
    for _ in 0..if with_stars { 1400 } else { 0 } {
        let (u, ph) = (rng.range(0.05, 1.0), rng.range(0.0, TAU));
        let d = Vec3::new((1.0 - u * u).sqrt() * ph.cos(), u, (1.0 - u * u).sqrt() * ph.sin());
        let b = rng.range(0.03, 0.35).powf(2.0) * 4.0;
        let s = rng.range(0.6, 1.4);
        for dd in [d, Vec3::new(d.x, -d.y, d.z)] {
            let c = dd * (r * 0.97);
            let a = dd.any_orthonormal_vector();
            let bb = dd.cross(a);
            let base = pos.len() as u32;
            for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                pos.push((c + (a * x + bb * y) * s).to_array());
                col.push([b * 0.9, b * 0.95, b, 1.0]);
            }
            idx.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }
    // moon disc (HDR vertex colour, blooms) + its reflection, with a soft halo ring
    for d in [to_moon, Vec3::new(to_moon.x, -to_moon.y, to_moon.z)] {
        let c = d * (r * 0.95);
        let a = d.any_orthonormal_vector();
        let bb = d.cross(a);
        let center = pos.len() as u32;
        pos.push(c.to_array());
        col.push([7.0, 7.3, 8.0, 1.0]);
        let seg = 32u32;
        for k in 0..seg {
            let t = k as f32 / seg as f32 * TAU;
            pos.push((c + (a * t.cos() + bb * t.sin()) * 9.0).to_array());
            col.push([6.0, 6.3, 7.0, 1.0]);
        }
        for k in 0..seg {
            let t = k as f32 / seg as f32 * TAU;
            pos.push((c + (a * t.cos() + bb * t.sin()) * 16.0 - d * 0.5).to_array());
            col.push([0.05, 0.06, 0.09, 1.0]);
        }
        for k in 0..seg {
            let (i0, i1) = (center + 1 + k, center + 1 + (k + 1) % seg);
            let (o0, o1) = (i0 + seg, i1 + seg);
            idx.extend_from_slice(&[center, i0, i1, i0, o0, o1, i0, o1, i1]);
        }
    }
    let mut m = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
    let n = pos.len();
    m.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
    m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0f32, 1.0, 0.0]; n]);
    if with_colors {
        m.insert_attribute(Mesh::ATTRIBUTE_COLOR, col);
    }
    m.insert_indices(Indices::U32(idx));
    m
}

/// Tileable ripple normal map from a sum of integer-frequency waves.
fn ripple_normal_map(n: u32) -> Image {
    let mut rng = Rng::new(5);
    let waves: Vec<(f32, f32, f32, f32)> = (0..14)
        .map(|k| {
            let f = 1.0 + (k as f32 * 0.7).floor();
            let a = rng.range(0.0, TAU);
            ((a.cos() * f * 2.0).round(), (a.sin() * f * 2.0).round(), rng.range(0.0, TAU), 1.0 / (1.0 + f))
        })
        .collect();
    let mut data = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let (u, v) = (x as f32 / n as f32, y as f32 / n as f32);
            let (mut dx, mut dy) = (0.0, 0.0);
            for &(kx, ky, ph, a) in &waves {
                let c = (TAU * (kx * u + ky * v) + ph).cos() * a;
                dx += c * kx;
                dy += c * ky;
            }
            let nrm = Vec3::new(-dx * 0.05, -dy * 0.05, 1.0).normalize();
            data.extend_from_slice(&[((nrm.x * 0.5 + 0.5) * 255.0) as u8, ((nrm.y * 0.5 + 0.5) * 255.0) as u8, ((nrm.z * 0.5 + 0.5) * 255.0) as u8, 255]);
        }
    }
    let mut img = Image::new(Extent3d { width: n, height: n, depth_or_array_layers: 1 }, TextureDimension::D2, data, TextureFormat::Rgba8Unorm, RenderAssetUsages::RENDER_WORLD);
    use we::bevy::image::{ImageAddressMode as A, ImageFilterMode as F, ImageSampler, ImageSamplerDescriptor};
    img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor { address_mode_u: A::Repeat, address_mode_v: A::Repeat, mag_filter: F::Linear, min_filter: F::Linear, mipmap_filter: F::Linear, ..default() });
    img
}

/// Mirror of a transform across the water plane: reflection ∘ TRS = T' · (R conjugated by the reflection) · S(y negated).
fn mirrored(t: Transform) -> Transform {
    let mut m = t;
    m.translation.y = 2.0 * WATER - t.translation.y;
    m.rotation = Quat::from_xyzw(-t.rotation.x, t.rotation.y, -t.rotation.z, t.rotation.w);
    m.scale = Vec3::new(t.scale.x, -t.scale.y, t.scale.z);
    m
}

/// Within reach of the lake's reflection.
fn near_lake(p: Vec3) -> bool {
    lake_e(p.x, p.z) < 1.8
}

struct Spawner<'a, 'w, 's> {
    commands: &'a mut Commands<'w, 's>,
    report: [usize; 2],
    mirror: bool,
}
impl Spawner<'_, '_, '_> {
    /// One cluster-mesh instance (+ its mirror image under the water when it is near the lake).
    fn put(&mut self, mesh: &Handle<we::advanced::WeclAsset>, color: Color, double_sided: bool, t: Transform, mirror: bool) -> Entity {
        let e = self.commands.spawn((ClusterMesh(mesh.clone()), ClusterMaterial { base_color: color, double_sided, ..default() }, t)).id();
        self.report[0] += 1;
        if mirror && self.mirror && near_lake(t.translation) {
            // same batch as the original (a batch = asset × double_sided); the flipped winding shows the far
            // (inner) faces of closed meshes, which keeps the silhouette, and that is what a dark reflection is
            self.commands.spawn((ClusterMesh(mesh.clone()), ClusterMaterial { base_color: color, double_sided, ..default() }, mirrored(t)));
            self.report[1] += 1;
        }
        e
    }
}

#[derive(Resource, Default)]
struct Counts(Vec<(&'static str, usize)>, [usize; 2]);

/// Runs once the heightfield exists: forest, cabin, lake props, ground cover.
fn populate(mut commands: Commands, cfg: Res<RunConfig>, ground_hf: Res<Heightfield>, assets: Res<AssetServer>, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>) {
    commands.insert_resource(WalkArea { margin: 6.0, min_ground: Some(WATER + 0.15) });
    let g = &*ground_hf;
    // A/B flags for measurements: ?grass=0 ?ferns=0 ?mirror=0 ?winlights=0
    let off = |k: &str| cfg.get(k).as_deref() == Some("0");
    let l = |n: &str| -> Handle<we::advanced::WeclAsset> { assets.load(format!("{n}.wecl")) };
    let mut counts = Counts::default();
    let mut s = Spawner { commands: &mut commands, report: [0, 0], mirror: !off("mirror") };

    // mirrored terrain around the lake (seen through the water)
    s.commands.spawn((ClusterMesh(l("terrain-lake")), ClusterMaterial { base_color: Color::srgb(0.13, 0.13, 0.09), double_sided: false, ..default() }, mirrored(Transform::IDENTITY)));

    // ---- cabin
    let rot = Quat::from_rotation_y(cabin_yaw());
    let ct = Transform::from_xyz(CABIN[0], cabin_floor(), CABIN[1]).with_rotation(rot);
    for (n, c) in [
        ("cabin-logs", Color::srgb(0.26, 0.19, 0.13)),
        ("cabin-roof", Color::srgb(0.13, 0.13, 0.12)),
        ("cabin-trim", Color::srgb(0.42, 0.31, 0.2)),
        ("cabin-dark", Color::srgb(0.04, 0.04, 0.045)),
        ("cabin-cloth", Color::srgb(0.42, 0.08, 0.06)),
        ("cabin-stone", Color::srgb(0.3, 0.29, 0.27)),
    ] {
        s.put(&l(n), c, false, ct, true);
    }
    let local = |x: f32, y: f32, z: f32| ct.transform_point(Vec3::new(x, y, z));
    // colliders: walls with a door gap, furniture, chimney, porch (cabin-local rects; yaw applies)
    let (hx, hz) = (3.2f32, 2.6f32);
    for (cx, cz, ax, az) in [
        (0.0, -hz, hx + 0.3, 0.22),
        (-hx, 0.0, 0.22, hz + 0.3),
        (hx, 0.0, 0.22, hz + 0.3),
        ((-hx + 0.6) * 0.5, hz, (hx + 0.6) * 0.5 + 0.1, 0.22),
        ((1.9 + hx) * 0.5, hz, (hx - 1.9) * 0.5 + 0.1, 0.22),
        (0.65, hz - 0.5, 0.08, 0.5),     // open door
        (-1.2, 0.2, 0.7, 0.48),          // table
        (2.15, -1.55, 1.0, 0.52),        // bed
        (2.2, 1.3, 0.6, 0.38),           // stove + firewood
        (-hx + 0.45, -1.4, 0.36, 0.76),  // counter
        (hx + 0.85, 0.0, 0.6, 0.65),     // chimney
        (-1.8, hz + 1.85, 1.35, 0.06),   // porch rail
    ] {
        s.commands.spawn((Transform::from_translation(local(cx, 0.0, cz)).with_rotation(rot), Collider::Rect(Vec2::new(ax, az))));
    }
    for px in [-hx + 0.1, -0.4, hx - 0.1] {
        s.commands.spawn((Transform::from_translation(local(px, 0.0, hz + 1.85)), Collider::Circle(0.12)));
    }

    // warm light: lantern on the table (point light) + light pouring out of the windows (spots, volumetric)
    let warm = Color::srgb(1.0, 0.6, 0.28);
    let lantern = local(-1.2, 0.98, 0.1);
    s.commands.spawn((PointLight { color: warm, intensity: 9_000.0, range: 9.0, radius: 0.05, shadow_maps_enabled: false, ..default() }, Transform::from_translation(lantern), Lantern(9_000.0)));
    // mirrored lantern lights the mirrored interior/windows
    s.commands.spawn((PointLight { color: warm, intensity: 9_000.0, range: 9.0, shadow_maps_enabled: false, ..default() }, Transform::from_translation(Vec3::new(lantern.x, 2.0 * WATER - lantern.y, lantern.z)), Lantern(9_000.0)));
    let glass = mats.add(StandardMaterial { base_color: Color::BLACK, emissive: LinearRgba::rgb(14.0, 6.5, 2.2), ..default() });
    let flame = mats.add(StandardMaterial { base_color: Color::BLACK, emissive: LinearRgba::rgb(60.0, 28.0, 8.0), ..default() });
    s.commands.spawn((Mesh3d(meshes.add(Cylinder::new(0.06, 0.2).mesh().resolution(12))), MeshMaterial3d(flame), Transform::from_translation(lantern - Vec3::Y * 0.04), we::bevy::light::NotShadowCaster));
    // window panes (emissive) and the spill light out of the two main windows
    // single-sided, facing out: from inside you see the night through the frames, from outside the glow
    let glass_mirror = mats.add(StandardMaterial { base_color: Color::BLACK, emissive: LinearRgba::rgb(14.0, 6.5, 2.2), cull_mode: None, ..default() });
    let panes: [(Vec3, f32, f32, f32, Vec3); 4] = [
        (Vec3::new(-1.6, 1.35, hz + 0.02), 0.0, 1.4, 1.0, Vec3::Z),
        (Vec3::new(-hx - 0.02, 1.35, -0.1), -PI / 2.0, 1.6, 1.0, Vec3::NEG_X),
        (Vec3::new(-0.6, 1.375, -hz - 0.02), PI, 1.2, 0.75, Vec3::NEG_Z),
        (Vec3::new(hx + 0.02, 1.4, 0.0), PI / 2.0, 1.0, 0.6, Vec3::X),
    ];
    for (k, (p, ry, w, h, out)) in panes.into_iter().enumerate() {
        let t = Transform::from_translation(local(p.x, p.y, p.z)).with_rotation(rot * Quat::from_rotation_y(ry));
        let pane = meshes.add(we::bevy::prelude::Rectangle::new(w, h));
        s.commands.spawn((Mesh3d(pane.clone()), MeshMaterial3d(glass.clone()), t, we::bevy::light::NotShadowCaster));
        s.commands.spawn((Mesh3d(pane), MeshMaterial3d(glass_mirror.clone()), mirrored(t), we::bevy::light::NotShadowCaster));
        if k < 2 && !off("winlights") {
            let from = local(p.x, p.y + 0.2, p.z) - (rot * out) * 0.6;
            let to = from + rot * out * 4.0 - Vec3::Y * 1.6;
            s.commands.spawn((
                SpotLight { color: warm, intensity: 60_000.0, range: 14.0, outer_angle: 0.75, inner_angle: 0.35, shadow_maps_enabled: false, ..default() },
                Transform::from_translation(from).looking_at(to, Vec3::Y),
                we::bevy::light::VolumetricLight,
            ));
        }
    }

    // ---- dock on the shore in front of the cabin
    let dock_dir = (Vec2::from(CABIN) - Vec2::from(LAKE)).normalize();
    let ds = shore(dock_dir, -0.6);
    let dyaw = f32::atan2(dock_dir.x, dock_dir.y); // local -Z points into the lake
    let dt = Transform::from_xyz(ds[0], WATER + 0.42, ds[1]).with_rotation(Quat::from_rotation_y(dyaw));
    s.put(&l("dock"), Color::srgb(0.3, 0.24, 0.18), false, dt, true);

    // ---- forest
    let start = Vec2::from(START);
    let cabin_v = Vec2::from(CABIN);
    let trail = move |p: Vec2| -> f32 {
        let (a, b) = (start, cabin_v);
        let t = ((p - a).dot(b - a) / (b - a).length_squared()).clamp(0.0, 1.0);
        p.distance(a + (b - a) * t)
    };
    let lake_p = Vec2::from(lake_pose_at());
    let dock_p = Vec2::from(ds);
    let open = move |p: Vec3, r: f32| -> bool {
        let q = p.xz();
        lake_e(p.x, p.z) > 1.12 && q.distance(cabin_v) > 9.0 + r && trail(q) > 2.5 + r && q.distance(lake_p) > 2.0 + r && q.distance(Vec2::from(FOREST)) > 2.5 + r && q.distance(dock_p) > 3.0
    };
    let wood = [l("spruce-wood-1"), l("spruce-wood-2"), l("spruce-wood-3")];
    let leaf = [l("spruce-leaf-1"), l("spruce-leaf-2"), l("spruce-leaf-3")];
    let snag = l("snag-1");
    let mut rng = Rng::new(17);
    let mut n_trees = 0;
    for p in g.scatter(520, 1, 6.0, 3.1, |p| open(p, 0.5)) {
        // thinner forest near the cabin, thick further out
        let dc = p.xz().distance(cabin_v);
        if dc < 22.0 && rng.range(0.0, 1.0) > (dc - 8.0) / 14.0 {
            continue;
        }
        let t = Transform::from_translation(p - Vec3::Y * 0.15).with_rotation(Quat::from_rotation_y(rng.range(0.0, TAU))).with_scale(Vec3::splat(rng.range(0.8, 1.25)));
        if rng.range(0.0, 1.0) < 0.06 {
            let e = s.put(&snag, Color::srgb(0.2, 0.19, 0.18), false, t, true);
            s.commands.entity(e).insert(Collider::Circle(0.35));
            continue;
        }
        let k = (rng.range(0.0, 3.0) as usize).min(2);
        let tint = rng.range(0.85, 1.15);
        let e = s.put(&wood[k], Color::srgb(0.16, 0.12, 0.09), false, t, true);
        s.commands.entity(e).insert(Collider::Circle(0.4));
        s.put(&leaf[k], Color::srgb(0.06 * tint, 0.11 * tint, 0.065), true, t, true);
        n_trees += 1;
    }
    counts.0.push(("trees", n_trees));

    // ---- rocks: scattered + boulders along the shore
    let rocks = [l("rock-1"), l("rock-7"), l("rock-3")];
    let mut n_rocks = 0;
    for (i, p) in g.scatter(170, 2, 6.0, 2.5, |p| open(p, 1.2)).into_iter().enumerate() {
        let sc = rng.range(0.3, 1.3);
        let gr = rng.range(0.2, 0.32);
        let t = Transform::from_translation(p - Vec3::Y * 0.3 * sc).with_rotation(Quat::from_euler(EulerRot::YXZ, rng.range(0.0, TAU), rng.range(-0.2, 0.2), rng.range(-0.2, 0.2))).with_scale(Vec3::splat(sc));
        let e = s.put(&rocks[i % 3], Color::srgb(gr, gr * 0.98, gr * 0.93), false, t, true);
        s.commands.entity(e).insert(Collider::Circle(0.9 * sc));
        n_rocks += 1;
    }
    let boulders = g.scatter(26, 3, 6.0, 4.0, |p| {
        let e = lake_e(p.x, p.z);
        e > 1.0 && e < 1.3 && p.xz().distance(dock_p) > 4.0 && p.xz().distance(lake_p) > 3.0
    });
    for (i, p) in boulders.into_iter().enumerate() {
        let sc = rng.range(1.0, 2.2);
        let gr = rng.range(0.18, 0.26);
        // uniform scale (cluster normals assume it)
        let t = Transform::from_translation(p - Vec3::Y * 0.35 * sc).with_rotation(Quat::from_rotation_y(rng.range(0.0, TAU))).with_scale(Vec3::splat(sc));
        let e = s.put(&rocks[i % 3], Color::srgb(gr, gr * 0.98, gr * 0.95), false, t, true);
        s.commands.entity(e).insert(Collider::Circle(1.0 * sc));
        n_rocks += 1;
    }
    counts.0.push(("rocks", n_rocks));

    // ---- fallen logs and stumps
    let logs = [(l("log-1"), 3.5f32, 0.35f32), (l("log-2"), 2.25, 0.25)];
    let mut n_logs = 0;
    for (i, p) in g.scatter(40, 4, 8.0, 6.0, |p| open(p, 3.5)).into_iter().enumerate() {
        let (m, hl, r) = &logs[i % 2];
        let t = Transform::from_translation(p + Vec3::Y * (r * 0.55)).with_rotation(Quat::from_rotation_y(rng.range(0.0, TAU)));
        let e = s.put(m, Color::srgb(0.2, 0.16, 0.12), false, t, true);
        s.commands.entity(e).insert(Collider::Rect(Vec2::new(*hl, *r + 0.05)));
        n_logs += 1;
    }
    let stump = l("stump-1");
    for p in g.scatter(30, 5, 8.0, 5.0, |p| open(p, 0.6)) {
        let sc = rng.range(0.7, 1.2);
        let t = Transform::from_translation(p).with_rotation(Quat::from_rotation_y(rng.range(0.0, TAU))).with_scale(Vec3::splat(sc));
        let e = s.put(&stump, Color::srgb(0.22, 0.17, 0.12), false, t, true);
        s.commands.entity(e).insert(Collider::Circle(0.5 * sc));
        n_logs += 1;
    }
    counts.0.push(("logs_stumps", n_logs));

    // ---- ground cover: grass patches (open ground), ferns (forest floor)
    let grass = l("grass-1");
    let mut n_grass = 0;
    let n_grass_want = if off("grass") { 0 } else { 520 };
    for p in g.scatter(n_grass_want, 6, 4.0, 3.6, |p| lake_e(p.x, p.z) > 1.02 && p.xz().distance(cabin_v) > 6.0 && fbm2(p.x * 0.05, p.z * 0.05, 2, 41) > -0.15) {
        let t = Transform::from_translation(p).with_rotation(Quat::from_rotation_y(rng.range(0.0, TAU)));
        let v = rng.range(0.85, 1.2);
        s.put(&grass, Color::srgb(0.075 * v, 0.095 * v, 0.045), true, t, false);
        n_grass += 1;
    }
    let fern = l("fern-1");
    let mut n_fern = 0;
    let n_fern_want = if off("ferns") { 0 } else { 300 };
    for p in g.scatter(n_fern_want, 7, 4.0, 4.2, |p| lake_e(p.x, p.z) > 1.15 && p.xz().distance(cabin_v) > 7.0 && trail(p.xz()) > 1.2) {
        let sc = rng.range(0.7, 1.5);
        let t = Transform::from_translation(p - Vec3::Y * 0.05).with_rotation(Quat::from_rotation_y(rng.range(0.0, TAU))).with_scale(Vec3::splat(sc));
        s.put(&fern, Color::srgb(0.05, 0.09, 0.04), true, t, false);
        n_fern += 1;
    }
    counts.0.push(("grass_patches", n_grass));
    counts.0.push(("ferns", n_fern));
    counts.1 = s.report;
    commands.insert_resource(counts);
}

/// Sky dome (with the moon) follows the player (infinitely far away).
fn follow_sky(cam: Query<&GlobalTransform, With<WalkerCamera>>, mut sky: Query<&mut Transform, With<SkyDome>>) {
    let Some(c) = cam.iter().next().map(|g| g.translation()) else { return };
    let base = Vec3::new(c.x, WATER, c.z);
    for mut t in &mut sky {
        t.translation = base;
    }
}

fn animate_water(time: Res<Time>, wm: Option<Res<WaterMat>>, mut mats: ResMut<Assets<StandardMaterial>>) {
    let Some(wm) = wm else { return };
    if let Some(mut m) = mats.get_mut(&wm.0) {
        let t = time.elapsed_secs();
        m.uv_transform = Affine2::from_translation(we::bevy::math::Vec2::new(t * 0.013, t * 0.007));
    }
}

fn lantern_flicker(time: Res<Time>, mut q: Query<(&mut PointLight, &Lantern)>) {
    let t = time.elapsed_secs();
    for (mut l, base) in &mut q {
        let f = 1.0 + 0.06 * (t * 9.0).sin() * (t * 3.7).sin() + 0.03 * (t * 23.0).sin();
        l.intensity = base.0 * f;
    }
}

/// Bloom on the walker camera (window glow, moon, flashlight hot spot).
fn camera_fx(mut commands: Commands, cfg: Res<RunConfig>, cams: Query<Entity, Added<WalkerCamera>>) {
    use we::bevy::post_process::bloom::Bloom;
    if cfg.get("bloom").as_deref() == Some("0") {
        return;
    }
    for e in &cams {
        commands.entity(e).insert(Bloom { intensity: 0.12, ..Bloom::NATURAL });
    }
}

/// Height fog: thick mist in the low ground (lake, hollows), thinner up in the trees.
fn ground_mist(mut q: Query<&mut we_light::NightFog>) {
    for mut f in &mut q {
        if f.height_falloff != 0.32 {
            f.base_height = WATER + 1.4;
            f.height_falloff = 0.32;
            f.density = 0.045;
            f.ambient = Color::srgb(0.35, 0.42, 0.65);
            f.ambient_intensity = 0.12;
            f.max_distance = 70.0;
            f.noise = 0.6;
            f.wind = Vec3::new(0.25, 0.0, 0.1);
        }
    }
}

fn report(counts: Option<Res<Counts>>, mut r: ResMut<SceneReport>, mut done: Local<bool>) {
    let Some(c) = counts else { return };
    if *done {
        return;
    }
    for (k, v) in &c.0 {
        r.set(k, *v as u64);
    }
    r.set("instances_main", c.1[0] as u64);
    r.set("instances_mirrored", c.1[1] as u64);
    *done = true;
}

/// Cluster shadow LOD: shadow views pick a coarser cut (`?shscale=` overrides for A/B).
fn cluster_tuning(cfg: Res<RunConfig>, settings: Option<ResMut<we::advanced::ClusterSettings>>) {
    let Some(mut s) = settings else { return };
    s.shadow_threshold_scale = cfg.get("shscale").and_then(|v| v.parse().ok()).unwrap_or(s.shadow_threshold_scale);
}
