//! `use we::prelude::*;` — the curated API (≤ 150 names; `tests/prelude.rs` counts them).
//! Everything else in Bevy: `we::bevy::…`. Below the facade, no stability promise: `we::advanced::…`.

// --- we: app, profiles, errors --------------------------------------------------------------------------
pub use crate::{Profile, RunConfig, WeError, WePlugins, app};
// --- we: world, walker, poses, report --------------------------------------------------------------------
pub use crate::{Atmosphere, Collider, Heightfield, Rng, Terrain, WalkArea, Water, moonlight};
pub use crate::{Flashlight, WalkInput, Walker, WalkerCamera};
// --- we: third-person player and animated characters (model: cargo feature `character`) -----------------------
pub use crate::{ActionPhase, BoneSocket, Character, CharacterEvent, Mover, Prop, ThirdPerson, sweep_hits};
pub use crate::{Pose, PoseCatalog, SceneReady, SceneReport, TourState};
// --- we: open sea + dramatic sky (decision 0019) -------------------------------------------------------------
pub use crate::{Floats, Ocean, OceanWaves, Sky};
// --- we: weather (rain, snow, fog) and fire (decision 0032) ------------------------------------------------
pub use crate::{Fire, Weather};
// --- we: physics (materials, rigid + deformable bodies, cloth) ---------------------------------------------
pub use crate::{Body, Gravity, Impact, Kick, PhysMaterial, Pin, Shape, SolidMesh, Velocity, Wind};
// --- we: trigger zones and rays ----------------------------------------------------------------------------
pub use crate::{RayHit, Rays, Zone, ZoneEvent};
// --- we: mirrors, chrome, glass, cached lighting (we-probes) -----------------------------------------------
pub use crate::{Chrome, Glass, Mirror, ProbeLit, ProbeVolume};
// --- we: film look, wet ground (decision 0038) --------------------------------------------------------------
pub use crate::{Film, FramePace, Look, Wet};
// --- we: interface, sound files, saves (decision 0036) ------------------------------------------------------
pub use crate::{Anchor, Mixer, Panel, Saves, SoundFile, Ui};
pub use serde::{Deserialize, Serialize};
// --- we: sound (cargo feature `audio`) -------------------------------------------------------------------
#[cfg(feature = "audio")]
pub use crate::{SoundKind, Sounds};
// --- we: cluster LOD meshes (.wecl from `we-cluster build|gen`), PBR materials (.wetex textures) ----------
pub use we_clusters_bevy::{ClusterMaterial, ClusterMesh, ClusterSlot, ClusterTextures};
pub use bevy::light::{NotShadowCaster, NotShadowReceiver};

// --- Bevy: app and ECS -----------------------------------------------------------------------------------
pub use bevy::prelude::{
    Added, App, Bundle, Changed, ChildOf, Children, Commands, Component, DetectChanges, Entity, IntoScheduleConfigs, Local, Name, Plugin, PostStartup,
    MessageReader, Query, Res, ResMut, Resource, Single, Startup, Update, With, Without, default, resource_added, resource_exists,
};
// --- Bevy: math ----------------------------------------------------------------------------------------
pub use bevy::prelude::{Dir3, EulerRot, Quat, Vec2, Vec3, Vec3Swizzles};
// --- Bevy: transforms, time, input -----------------------------------------------------------------------
pub use bevy::prelude::{ButtonInput, GlobalTransform, KeyCode, MouseButton, Time, Transform, Visibility};
// --- Bevy: assets, meshes, materials ---------------------------------------------------------------------
pub use bevy::prelude::{
    AlphaMode, AssetServer, Assets, Capsule3d, Cone, Cuboid, Cylinder, Handle, Image, Mesh, Mesh3d, MeshMaterial3d, Meshable,
    Plane3d, Sphere, StandardMaterial, Torus,
};
// --- Bevy: camera, lights, fog, color --------------------------------------------------------------------
pub use bevy::prelude::{Camera, Camera3d, Color, DirectionalLight, DistanceFog, FogFalloff, LinearRgba, PointLight, Projection, SpotLight};
