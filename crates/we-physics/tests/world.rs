//! What a game asks the world: solids are visible to queries without falling bodies, doorways stay open, parts
//! follow their parents, and a hit is reported once with its speed.
use bevy::prelude::*;
use we_physics::rapier3d::{geometry::Ray, pipeline::QueryFilter};
use we_physics::{Body, Impact, PhysMaterial, Physics, PhysicsClock, PhysicsPlugin, Shape};

const STEP: f32 = 1.0 / 60.0;

#[derive(Resource, Default)]
struct Seen(Vec<Impact>);

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default(), TransformPlugin));
    app.init_asset::<Mesh>().init_resource::<Seen>();
    app.add_plugins(PhysicsPlugin { governor: false, ..default() });
    app.insert_resource(PhysicsClock { fixed_frame_dt: Some(STEP), ..default() });
    app.add_systems(PostUpdate, |mut r: MessageReader<Impact>, mut s: ResMut<Seen>| s.0.extend(r.read().copied()));
    app
}

fn steps(app: &mut App, n: usize) {
    for _ in 0..n {
        app.update();
    }
}

/// Distance along +X from `from` to the first solid.
fn ray_x(app: &App, from: Vec3) -> Option<f32> {
    app.world().resource::<Physics>().rapier.cast_ray(&Ray::new(from, Vec3::X), 50.0, true, QueryFilter::default()).map(|h| h.1)
}

#[test]
fn queries_see_solids_without_any_falling_body() {
    let mut app = app();
    let wall = app.world_mut().spawn((Transform::from_xyz(5.0, 0.0, 0.0), Body::fixed(), Shape::Box(Vec3::new(0.5, 2.0, 2.0)))).id();
    steps(&mut app, 2);
    assert!((ray_x(&app, Vec3::ZERO).unwrap() - 4.5).abs() < 1e-3);
    app.world_mut().get_mut::<Transform>(wall).unwrap().translation.x = 8.0;
    steps(&mut app, 2);
    assert!((ray_x(&app, Vec3::ZERO).unwrap() - 7.5).abs() < 1e-3);
    app.world_mut().despawn(wall);
    steps(&mut app, 2);
    assert_eq!(ray_x(&app, Vec3::ZERO), None);
}

#[test]
fn a_door_follows_its_hinge() {
    let mut app = app();
    let hinge = app.world_mut().spawn(Transform::from_xyz(5.0, 0.0, -1.0)).id();
    app.world_mut().spawn((Transform::from_xyz(0.0, 0.0, 1.0), Body::kinematic(), Shape::Box(Vec3::new(0.05, 1.0, 1.0)), ChildOf(hinge)));
    steps(&mut app, 3);
    assert!((ray_x(&app, Vec3::ZERO).unwrap() - 4.95).abs() < 1e-3, "closed: {:?}", ray_x(&app, Vec3::ZERO));
    app.world_mut().get_mut::<Transform>(hinge).unwrap().rotation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
    steps(&mut app, 3);
    assert_eq!(ray_x(&app, Vec3::ZERO), None, "open");
}

#[test]
fn a_small_fixed_mesh_keeps_its_doorway() {
    // two posts in one mesh, 2 m apart: a hull would fill the gap
    let mut app = app();
    let mut mesh = Mesh::from(Cuboid::new(0.2, 2.0, 0.2)).translated_by(Vec3::Z);
    mesh.merge(&Mesh::from(Cuboid::new(0.2, 2.0, 0.2)).translated_by(Vec3::NEG_Z)).unwrap();
    let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
    app.world_mut().spawn((Mesh3d(mesh), Transform::from_xyz(5.0, 0.0, 0.0), Body::fixed()));
    steps(&mut app, 2);
    assert_eq!(ray_x(&app, Vec3::ZERO), None);
    assert!(ray_x(&app, Vec3::Z).is_some());
}

#[test]
fn an_impact_is_sent_once_with_its_speed() {
    let mut app = app();
    let floor = app.world_mut().spawn((Transform::from_xyz(0.0, -0.5, 0.0), Body::fixed(), Shape::Box(Vec3::new(5.0, 0.5, 5.0)))).id();
    // 1.25 m of free fall: 4.95 m/s
    let ball = app.world_mut().spawn((Transform::from_xyz(0.0, 1.45, 0.0), Body::rigid(), PhysMaterial { restitution: 0.0, ..PhysMaterial::STONE }, Shape::Ball(0.2))).id();
    steps(&mut app, 120);
    let seen = &app.world().resource::<Seen>().0;
    assert_eq!(seen.len(), 1, "{seen:?}");
    let i = seen[0];
    assert_eq!((i.a, i.b), (ball, Some(floor)));
    assert!((4.4..5.3).contains(&i.speed), "{i:?}");
    assert!(i.point.length() < 0.1, "{i:?}");
}
