//! Wet ground: a road after the rain, a washed floor, puddles (decision 0038).
//!
//! [`Wet`] on a flat `Mesh3d` with a `StandardMaterial` (textures and all) swaps the material for [`WetMaterial`]: the
//! same surface under a film of water. It takes a slot of the planar mirrors ([`crate::mirror`], budget
//! `ReflectionQuality::mirrors`), smears the image by the roughness and leaves it sharp in the puddles. Without a slot
//! it reflects the colour of the sky, and the highlights of the lights stay.

use bevy::asset::embedded_asset;
use bevy::camera::visibility::RenderLayers;
use bevy::light::NotShadowCaster;
use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, ShaderType};
use bevy::shader::ShaderRef;

use crate::mirror::{MirrorSystems, PlanarMirror, MIRROR_LAYER};

pub type WetMaterial = ExtendedMaterial<StandardMaterial, WetExt>;

/// Makes a flat ground wet: `commands.spawn((Mesh3d(road), MeshMaterial3d(asphalt), Wet::default()))`.
///
/// The mesh must be flat, facing its local +Y, with the surface at the entity's origin (`Plane3d`). One mirror image
/// serves one plane: make a street one mesh, not tiles. Fields may change every frame (a street drying up).
#[derive(Component, Clone, Debug, PartialEq, Reflect)]
#[reflect(Component)]
pub struct Wet {
    /// Film of water over everything, 0 (dry between the puddles) … 1.
    pub film: f32,
    /// Share of the ground under puddles, 0..1.
    pub puddles: f32,
    /// Size of a puddle, units.
    pub size: f32,
    /// Rings of falling drops, 0..1.
    pub rain: f32,
}

impl Default for Wet {
    fn default() -> Self {
        Wet { film: 0.8, puddles: 0.35, size: 2.5, rain: 0.0 }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, ShaderType, Reflect)]
pub struct WetParams {
    pub wet: Vec4,
    pub sky: Vec4,
}

#[derive(Asset, AsBindGroup, Reflect, Clone, Debug, Default)]
pub struct WetExt {
    #[uniform(100)]
    pub params: WetParams,
    #[texture(101)]
    #[sampler(102)]
    pub mirror: Option<Handle<Image>>,
}

impl MaterialExtension for WetExt {
    fn fragment_shader() -> ShaderRef {
        "embedded://we_light/wet.wesl".into()
    }
}

pub struct WetPlugin;

impl Plugin for WetPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "wet.wesl");
        app.add_plugins(MaterialPlugin::<WetMaterial>::default())
            .register_type::<Wet>()
            .add_systems(Update, attach)
            .add_systems(PostUpdate, sync.after(MirrorSystems));
    }
}

#[allow(clippy::type_complexity)]
fn attach(
    mut commands: Commands,
    standard: Res<Assets<StandardMaterial>>,
    mut wet: ResMut<Assets<WetMaterial>>,
    dry: Query<(Entity, &MeshMaterial3d<StandardMaterial>), With<Wet>>,
) {
    for (e, m) in &dry {
        let Some(base) = standard.get(&m.0) else { continue };
        let m = wet.add(WetMaterial { base: base.clone(), extension: WetExt::default() });
        commands.entity(e).remove::<MeshMaterial3d<StandardMaterial>>().insert((
            MeshMaterial3d(m),
            PlanarMirror::default(),
            RenderLayers::layer(MIRROR_LAYER),
            NotShadowCaster,
        ));
    }
}

/// Parameters, sky colour and the mirror image of this frame.
fn sync(mut mats: ResMut<Assets<WetMaterial>>, sky: Res<ClearColor>, grounds: Query<(&Wet, &PlanarMirror, &MeshMaterial3d<WetMaterial>)>) {
    let sky = sky.0.to_linear().to_vec3();
    for (w, mirror, h) in &grounds {
        let params = WetParams {
            wet: Vec4::new(w.film.clamp(0.0, 1.0), w.puddles.clamp(0.0, 1.0), 1.0 / w.size.max(0.01), w.rain.clamp(0.0, 1.0)),
            sky: sky.extend(mirror.texture.is_some() as u32 as f32),
        };
        let Some(cur) = mats.get(&h.0) else { continue };
        if cur.extension.params != params || cur.extension.mirror != mirror.texture {
            let mut m = mats.get_mut(&h.0).unwrap();
            m.extension = WetExt { params, mirror: mirror.texture.clone() };
        }
    }
}
