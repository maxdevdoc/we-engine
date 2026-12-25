//! # we-physics — materials and physics for agent-written games
//!
//! One material component, one body component on a mesh entity:
//!
//! ```ignore
//! commands.spawn((Mesh3d(crate_mesh), MeshMaterial3d(wood), Transform::from_xyz(0.0, 4.0, 0.0),
//!                 Body::dynamic(), PhysMaterial::WOOD));        // rigid crate (Rapier)
//! commands.spawn((Mesh3d(cube), MeshMaterial3d(green), Transform::from_xyz(2.0, 2.0, 0.0),
//!                 Body::dynamic(), PhysMaterial::JELLY));       // deformable (own XPBD lattice)
//! commands.spawn((Mesh3d(flag), MeshMaterial3d(red), Transform::from_xyz(0.0, 3.0, 0.0),
//!                 Body::cloth().pinned(Pin::Left), PhysMaterial::CLOTH)); // cloth, left edge pinned
//! ```
//!
//! * Rigid bodies, colliders, terrain heightfield: [Rapier](https://rapier.rs) 0.36 (Apache-2.0).
//! * Deformables and cloth: [`xpbd`] — own XPBD solver (papers cited there), mesh embedded in a lattice.
//! * Fixed step, deterministic order; knobs (step rate, substeps, solver iterations, active deformables,
//!   freeze distance) come from the device profile (`physics:` in `we-quality` profiles) and a CPU governor.
//! * Errors and warnings carry `WE-09xx` codes ([`PhysError`]).

pub mod error;
pub mod material;
mod systems;
pub mod wecol;
pub mod world;
pub mod xpbd;

pub use error::PhysError;
pub use material::PhysMaterial;
pub use rapier3d;
pub use world::{Ground, Physics, PhysicsStats};

use bevy::prelude::*;

/// How a body moves. Add next to a `Mesh3d` (shape from the mesh) or a [`Shape`].
///
/// * `Body::dynamic()` — falls and collides; **rigid** or **deformable** by its [`PhysMaterial`]
///   (`stiffness < 1` or `plasticity > 0` → deformable).
/// * `Body::rigid()` — dynamic and always rigid (ignores stiffness/plasticity).
/// * `Body::soft()` — dynamic and always deformable.
/// * `Body::cloth()` — a sheet (every vertex simulated); `.pinned(Pin::Left)` holds one edge.
/// * `Body::fixed()` — never moves (floors, walls). `Body::kinematic()` — moved by your code via `Transform`,
///   pushes dynamic bodies.
#[derive(Component, Clone, Debug, PartialEq)]
#[require(Transform)]
pub struct Body {
    pub motion: Motion,
    pub deform: Deform,
    /// Total mass override, kg (default: density × volume). Use it for hollow things (a can is 0.1 kg, not solid metal).
    pub mass: Option<f32>,
    /// Deformables: lattice cells along the longest side (2..6; more = finer dents, slower).
    pub cells: u32,
    /// Continuous collision detection (fast, small objects: balls, bullets).
    pub fast: bool,
    /// Initial linear velocity, m/s.
    pub velocity: Vec3,
    /// Initial angular velocity, rad/s.
    pub spin: Vec3,
    /// Cloth: which edge stays attached to the entity's transform.
    pub pin: Pin,
    /// Multiplier of [`Gravity`] for this body: 1 = physical, 1.5-2.5 = the snappy fall many games use, 0 = floats.
    pub gravity_scale: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Dynamic,
    Fixed,
    Kinematic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deform {
    /// By material: deformable if `stiffness < 1` or `plasticity > 0`.
    Auto,
    Rigid,
    Soft,
    Cloth,
}

/// Cloth pin: the particles on this side of the mesh (local axes) follow the entity's transform.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Pin {
    #[default]
    None,
    /// Smallest local X.
    Left,
    /// Largest local X.
    Right,
    /// Smallest local Z (a `Plane3d` is in XZ).
    Back,
    /// Largest local Z.
    Front,
    /// Largest local Y.
    Top,
    /// Both ends of the smallest-X edge only (a banner on two hooks).
    LeftCorners,
}

impl Body {
    fn new(motion: Motion, deform: Deform) -> Body {
        Body { motion, deform, mass: None, cells: 3, fast: false, velocity: Vec3::ZERO, spin: Vec3::ZERO, pin: Pin::None, gravity_scale: 1.0 }
    }
    pub fn dynamic() -> Body {
        Body::new(Motion::Dynamic, Deform::Auto)
    }
    pub fn rigid() -> Body {
        Body::new(Motion::Dynamic, Deform::Rigid)
    }
    pub fn soft() -> Body {
        Body::new(Motion::Dynamic, Deform::Soft)
    }
    pub fn cloth() -> Body {
        Body::new(Motion::Dynamic, Deform::Cloth)
    }
    pub fn fixed() -> Body {
        Body::new(Motion::Fixed, Deform::Rigid)
    }
    pub fn kinematic() -> Body {
        Body::new(Motion::Kinematic, Deform::Rigid)
    }
    pub fn mass(mut self, kg: f32) -> Self {
        self.mass = Some(kg);
        self
    }
    pub fn cells(mut self, n: u32) -> Self {
        self.cells = n.clamp(1, 8);
        self
    }
    pub fn fast(mut self) -> Self {
        self.fast = true;
        self
    }
    pub fn velocity(mut self, v: Vec3) -> Self {
        self.velocity = v;
        self
    }
    pub fn spin(mut self, w: Vec3) -> Self {
        self.spin = w;
        self
    }
    /// Falls `scale` times faster than [`Gravity`] says (1 = physical, 0 = floats).
    pub fn gravity(mut self, scale: f32) -> Self {
        self.gravity_scale = scale;
        self
    }
    pub fn pinned(mut self, pin: Pin) -> Self {
        self.pin = pin;
        self
    }
    /// Deformable with this material?
    pub fn is_deformable(&self, mat: &PhysMaterial) -> bool {
        self.motion == Motion::Dynamic
            && match self.deform {
                Deform::Auto => mat.is_deformable(),
                Deform::Rigid => false,
                Deform::Soft | Deform::Cloth => true,
            }
    }
}

/// Collision shape override (default: from the entity's `Mesh3d` — box, ball or convex hull, trimesh for
/// big fixed meshes). Sizes in local units (the entity's scale applies).
#[derive(Component, Clone, Debug, PartialEq)]
pub enum Shape {
    Ball(f32),
    /// Half extents.
    Box(Vec3),
    /// Along local Y.
    Capsule { radius: f32, half_height: f32 },
    /// Along local Y.
    Cylinder { radius: f32, half_height: f32 },
}

/// The collision mesh of a model, loaded from a `.wecol` file (`we-cluster build house.glb --collider`): walls with
/// doorways, floors and stairs as they are, in one component next to the drawn mesh.
/// `commands.spawn((ClusterMesh(assets.load("house.wecl")), SolidMesh(assets.load("house.wecol")), Transform::default()))`.
/// The body is `Body::fixed()` unless you add another one (`Body::kinematic()` for a lift or a door).
#[derive(Component, Clone, Debug)]
#[require(Body = Body::fixed())]
pub struct SolidMesh(pub Handle<ColliderMesh>);

/// A loaded `.wecol` (see [`SolidMesh`]).
#[derive(Asset, TypePath, Clone, Debug)]
pub struct ColliderMesh(pub wecol::ColliderData);

#[derive(Default, TypePath)]
pub(crate) struct ColliderMeshLoader;

impl bevy::asset::AssetLoader for ColliderMeshLoader {
    type Asset = ColliderMesh;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(&self, reader: &mut dyn bevy::asset::io::Reader, _: &(), _: &mut bevy::asset::LoadContext<'_>) -> Result<ColliderMesh, std::io::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        wecol::ColliderData::decode(&bytes).map(ColliderMesh).map_err(std::io::Error::other)
    }

    fn extensions(&self) -> &[&str] {
        &["wecol"]
    }
}

/// Two bodies started to touch (or one hit the terrain): sounds, damage, breaking things.
/// `fn thud(mut hits: MessageReader<Impact>) { for h in hits.read() { if h.speed > 2.0 { .. } } }`.
/// Sent once per contact, for pairs with at least one dynamic rigid body; deformables send none.
#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct Impact {
    /// A dynamic body.
    pub a: Entity,
    /// What it hit: another body, the player, a `Collider` footprint; `None` = the terrain.
    pub b: Option<Entity>,
    pub point: Vec3,
    /// How fast they closed in, m/s.
    pub speed: f32,
}

/// One-shot impulse (N·s) at the center of mass, applied at the next physics step and then removed:
/// `commands.entity(ball).insert(Kick(Vec3::new(0.0, 4.0, -6.0)))`. Works on rigid and deformable bodies.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct Kick(pub Vec3);

/// Current velocity of a dynamic body (written by physics every frame; read it, don't write it — use [`Kick`]).
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub struct Velocity {
    pub linear: Vec3,
    pub angular: Vec3,
}

/// Gravity, m/s² (default Earth, -9.81 Y). `commands.insert_resource(Gravity(Vec3::new(0.0, -1.62, 0.0)))` = Moon.
#[derive(Resource, Clone, Copy, Debug, PartialEq)]
pub struct Gravity(pub Vec3);

impl Default for Gravity {
    fn default() -> Self {
        Gravity(Vec3::new(0.0, -9.81, 0.0))
    }
}

/// Wind for cloth, m/s (`gust` 0..1 adds deterministic variation).
#[derive(Resource, Clone, Copy, Debug, PartialEq, Default)]
pub struct Wind {
    pub velocity: Vec3,
    pub gust: f32,
}

/// Physics runs between these sets in `Update` (order your gameplay `.before(PhysicsSet::Sync)` to move
/// kinematic bodies this frame, `.after(PhysicsSet::Writeback)` to read results).
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PhysicsSet {
    Sync,
    Step,
    Writeback,
}

/// First system of [`PhysicsSet::Sync`] (body creation): bridges that feed the world run `.before(PhysicsSystems::First)`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PhysicsSystems {
    First,
}

/// Controls when the simulation advances (facade: starts at scene-ready; snapshots stop at a fixed time).
#[derive(Resource, Clone, Debug)]
pub struct PhysicsClock {
    /// Simulation advances only while `true`.
    pub running: bool,
    /// Stop after this much simulated time (deterministic snapshots), seconds.
    pub stop_at: Option<f64>,
    /// Simulated seconds so far.
    pub sim_time: f64,
    /// Steps taken so far.
    pub steps: u64,
    /// Fixed `dt` per frame instead of `Time` (deterministic runs).
    pub fixed_frame_dt: Option<f32>,
}

impl Default for PhysicsClock {
    fn default() -> Self {
        PhysicsClock { running: true, stop_at: None, sim_time: 0.0, steps: 0, fixed_frame_dt: None }
    }
}

impl PhysicsClock {
    /// Reached `stop_at` (a deterministic snapshot can be taken).
    pub fn settled(&self) -> bool {
        self.stop_at.is_some_and(|t| self.sim_time + 1e-3 >= t)
    }
}

/// Camera / player position: bodies farther than the `freeze_distance` knob sleep, the nearest deformables
/// get the simulation slots. `None` = no distance freezing.
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct PhysicsFocus(pub Option<Vec3>);

/// Physics governor (we-quality logic) + the active knobs.
#[derive(Resource, Clone, Debug)]
pub struct PhysicsGovernorRes(pub we_quality::physics::PhysicsGovernor);

/// Adds the physics world, systems and the governor. Part of `we::WePlugins`.
pub struct PhysicsPlugin {
    /// Profile section (`we-quality` profile `physics:`); `None` = from `ActiveProfile` if present, else defaults.
    pub profile: Option<we_quality::physics::PhysicsProfile>,
    pub governor: bool,
    /// Pin the physics ladder level (`?physlevel=`).
    pub level: Option<usize>,
}

impl Default for PhysicsPlugin {
    fn default() -> Self {
        PhysicsPlugin { profile: None, governor: true, level: None }
    }
}

impl Plugin for PhysicsPlugin {
    fn build(&self, app: &mut App) {
        let profile = self
            .profile
            .clone()
            .or_else(|| app.world().get_resource::<we_quality::plugin::ActiveProfile>().map(|p| p.0.physics.clone()))
            .unwrap_or_default();
        let mut gov = we_quality::physics::PhysicsGovernor::new(profile);
        gov.enabled = self.governor;
        if let Some(l) = self.level {
            gov.set_level(l);
        }
        app.insert_resource(PhysicsGovernorRes(gov))
            .init_resource::<Physics>()
            .init_resource::<PhysicsStats>()
            .init_resource::<PhysicsClock>()
            .init_resource::<PhysicsFocus>()
            .init_resource::<Gravity>()
            .init_resource::<Wind>()
            .add_message::<Impact>()
            .init_asset::<ColliderMesh>()
            .init_asset_loader::<ColliderMeshLoader>()
            .configure_sets(Update, (PhysicsSet::Sync, PhysicsSet::Step, PhysicsSet::Writeback).chain())
            .add_systems(
                Update,
                (
                    (systems::init_bodies.in_set(PhysicsSystems::First), systems::sync_ground, systems::sync_kinematic, systems::apply_kicks).chain().in_set(PhysicsSet::Sync),
                    systems::step.in_set(PhysicsSet::Step),
                    (systems::write_rigid, systems::write_soft, systems::despawned).chain().in_set(PhysicsSet::Writeback),
                ),
            );
    }
}

/// Content stamp of the engine sources this crate was compiled from (`WE_ENGINE_REV`, set by `we build`;
/// reading it makes cargo recompile the crate when it changes, even in a target dir shared by several
/// checkouts — docs/decisions/0016-water-cost.md). `"unstamped"` = built by plain cargo.
pub const ENGINE_REV: &str = match option_env!("WE_ENGINE_REV") {
    Some(v) => v,
    None => "unstamped",
};
