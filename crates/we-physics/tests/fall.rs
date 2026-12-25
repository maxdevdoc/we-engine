//! Free fall: every material accelerates at g (metal and jelly used to be braked by their wobble damping).
use bevy::prelude::*;
use we_physics::{Body, Gravity, PhysMaterial, PhysicsClock, PhysicsFocus, PhysicsPlugin, Velocity};

const STEP: f32 = 1.0 / 60.0;

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()));
    app.init_asset::<Mesh>();
    app.add_plugins(PhysicsPlugin { governor: false, ..default() });
    app.insert_resource(PhysicsClock { fixed_frame_dt: Some(STEP), ..default() });
    app
}

fn drop_body(app: &mut App, body: Body, mat: PhysMaterial, y: f32) -> Entity {
    let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(Cuboid::new(0.5, 0.5, 0.5));
    app.world_mut().spawn((Mesh3d(mesh), Transform::from_xyz(0.0, y, 0.0), body, mat)).id()
}

fn speed(app: &App, e: Entity) -> f32 {
    -app.world().get::<Velocity>(e).unwrap().linear.y
}

fn seconds(app: &mut App, s: f32) {
    for _ in 0..(s / STEP).round() as usize {
        app.update();
    }
}

#[test]
fn every_material_falls_at_g() {
    for name in ["wood", "metal", "rubber", "glass", "stone", "jelly"] {
        for body in [Body::dynamic(), Body::rigid()] {
            let mut app = app();
            let e = drop_body(&mut app, body.clone(), PhysMaterial::preset(name).unwrap(), 100.0);
            seconds(&mut app, 2.0);
            let v = speed(&app, e);
            // 2 g = 19.6 m/s; air drag may take a few percent
            assert!((18.0..20.2).contains(&v), "{name} {:?}: {v} m/s after 2 s", body.deform);
        }
    }
}

#[test]
fn far_body_does_not_hang_in_the_air() {
    let mut app = app();
    app.insert_resource(PhysicsFocus(Some(Vec3::new(5000.0, 0.0, 0.0)))); // the player is far away
    let e = drop_body(&mut app, Body::dynamic(), PhysMaterial::WOOD, 100.0);
    seconds(&mut app, 1.0);
    app.insert_resource(PhysicsFocus(Some(Vec3::new(0.0, 90.0, 0.0)))); // and comes back
    seconds(&mut app, 1.0);
    let y = app.world().get::<Transform>(e).unwrap().translation.y;
    assert!(y < 85.0, "still at {y} m");
}

#[test]
fn changed_gravity_wakes_sleeping_bodies() {
    let mut app = app();
    let floor = app.world_mut().resource_mut::<Assets<Mesh>>().add(Cuboid::new(20.0, 1.0, 20.0));
    app.world_mut().spawn((Mesh3d(floor), Transform::from_xyz(0.0, -0.5, 0.0), Body::fixed(), PhysMaterial::STONE));
    let a = drop_body(&mut app, Body::dynamic(), PhysMaterial::WOOD, 0.26);
    seconds(&mut app, 6.0); // at rest, asleep
    app.insert_resource(Gravity(Vec3::new(0.0, 3.0, 0.0)));
    seconds(&mut app, 1.0);
    let y = app.world().get::<Transform>(a).unwrap().translation.y;
    assert!(y > 1.0, "still on the floor at {y} m");
}

#[test]
fn gravity_scale_and_drag_shape_the_fall() {
    for name in ["wood", "jelly"] {
        let mat = PhysMaterial::preset(name).unwrap();
        let mut a = app();
        let fast = drop_body(&mut a, Body::dynamic().gravity(2.0), mat, 100.0);
        seconds(&mut a, 1.0);
        let v = speed(&a, fast);
        assert!((18.0..20.2).contains(&v), "{name}: {v} m/s after 1 s at 2 g");
        let mut a = app();
        let feather = drop_body(&mut a, Body::dynamic(), PhysMaterial { drag: 3.0, ..mat }, 100.0);
        seconds(&mut a, 3.0);
        let v = speed(&a, feather);
        assert!((3.0..3.5).contains(&v), "{name}: terminal speed {v}, expected g / drag = 3.3");
    }
}
