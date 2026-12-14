//! Reflective surfaces, one component each on a `Mesh3d` entity:
//!
//! ```ignore
//! commands.spawn((Mesh3d(meshes.add(Rectangle::new(0.7, 1.1))), Mirror::default(), Transform::from_xyz(0.0, 1.5, -2.9)));
//! commands.spawn((Mesh3d(kettle), Chrome::default(), Transform::from_xyz(0.6, 0.8, 0.0)));
//! commands.spawn((Mesh3d(meshes.add(Rectangle::new(1.2, 0.9))), Glass::default(), Transform::from_xyz(2.9, 1.4, 0.0)));
//! ```
//!
//! * [`Mirror`] — planar reflection (a slot of `we_light::mirror`, budget `ReflectionQuality::mirrors`);
//!   without a slot it falls back to the probe cubemap (parallax-corrected: still the right room, blurrier).
//! * [`Chrome`] — metal with low roughness: probe reflection (rough mips for brushed metal) + Bevy direct
//!   highlights (flashlight, lamps).
//! * [`Glass`] — Fresnel reflection from the probes + refraction of what is behind it (Bevy screen-space
//!   transmission; `ReflectionQuality::glass_refraction = false` → alpha-blended glass). Glass does not write
//!   depth (fog behind a window stays correct) and does not cast shadows.
//!
//! All three become `MeshMaterial3d<SurfaceMaterial>`; the plugin keeps their probe textures/volumes current.

use bevy::asset::embedded_asset;
use bevy::camera::visibility::RenderLayers;
use bevy::light::NotShadowCaster;
use bevy::mesh::{MeshVertexBufferLayoutRef, VertexAttributeValues};
use bevy::pbr::{ExtendedMaterial, MaterialExtension, MaterialExtensionKey, MaterialExtensionPipeline, ScreenSpaceTransmission, ScreenSpaceTransmissionQuality};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, RenderPipelineDescriptor, ShaderType, SpecializedMeshPipelineError};
use bevy::shader::ShaderRef;
use we_light::{PlanarMirror, ReflectionQuality, MIRROR_LAYER};

use crate::{bvh::TraceMaterial, ProbeSky, ProbeTextures, ProbeVolumes, GRID_MAX, MAX_VOLUMES};

pub type SurfaceMaterial = ExtendedMaterial<StandardMaterial, SurfaceExt>;

/// A planar mirror. The plane is the mesh's own (auto-detected from its first triangle) unless `normal` is set.
#[derive(Component, Clone, Debug, Reflect)]
#[reflect(Component)]
pub struct Mirror {
    pub tint: Color,
    /// Local-space normal of the reflective side; `None` = from the mesh.
    pub normal: Option<Vec3>,
}

impl Default for Mirror {
    fn default() -> Self {
        Self { tint: Color::srgb(0.92, 0.93, 0.95), normal: None }
    }
}

/// Polished metal: probe reflections + Bevy highlights.
#[derive(Component, Clone, Debug, Reflect)]
#[reflect(Component)]
pub struct Chrome {
    pub color: Color,
    /// Perceptual roughness (0.05 polished … 0.4 brushed).
    pub roughness: f32,
}

impl Default for Chrome {
    fn default() -> Self {
        Self { color: Color::srgb(0.9, 0.9, 0.92), roughness: 0.08 }
    }
}

impl Chrome {
    pub fn new(color: Color, roughness: f32) -> Self {
        Self { color, roughness }
    }
    pub fn brass() -> Self {
        Self { color: Color::srgb(0.91, 0.78, 0.42), roughness: 0.18 }
    }
    pub fn brushed() -> Self {
        Self { color: Color::srgb(0.85, 0.85, 0.87), roughness: 0.35 }
    }
}

/// Window / bottle glass.
#[derive(Component, Clone, Debug, Reflect)]
#[reflect(Component)]
pub struct Glass {
    /// Transmission tint (and alpha of blended glass: `1 - tint.alpha` is how much passes through).
    pub tint: Color,
    pub roughness: f32,
    pub ior: f32,
    /// Thickness of the pane/wall, m (refraction offset).
    pub thickness: f32,
}

impl Default for Glass {
    fn default() -> Self {
        Self { tint: Color::srgba(0.93, 0.96, 0.98, 0.08), roughness: 0.03, ior: 1.5, thickness: 0.006 }
    }
}

impl Glass {
    pub fn frosted() -> Self {
        Self { roughness: 0.35, ..default() }
    }
}

/// GPU parameters (see `surface.wesl`).
#[derive(Clone, Copy, Debug, ShaderType, Reflect)]
pub struct SurfaceParams {
    pub kind: UVec4,
    pub tint: Vec4,
    pub misc: Vec4,
    pub sky_zenith: Vec4,
    pub sky_horizon: Vec4,
    pub sky_ground: Vec4,
    pub vol_center: [Vec4; 4],
    pub vol_half: [Vec4; 4],
    pub vol_grid: [UVec4; 4],
    pub grid_max: UVec4,
}

impl Default for SurfaceParams {
    fn default() -> Self {
        Self {
            kind: UVec4::new(1, 0, 0, 1),
            tint: Vec4::ONE,
            misc: Vec4::new(1.0, 0.0, 0.0, 0.0),
            sky_zenith: Vec4::ZERO,
            sky_horizon: Vec4::ZERO,
            sky_ground: Vec4::ZERO,
            vol_center: [Vec4::ZERO; 4],
            vol_half: [Vec4::ONE; 4],
            vol_grid: [UVec4::ONE; 4],
            grid_max: GRID_MAX.extend(1),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct SurfaceKey {
    no_depth_write: bool,
}

impl From<&SurfaceExt> for SurfaceKey {
    fn from(e: &SurfaceExt) -> Self {
        SurfaceKey { no_depth_write: e.params.kind.x == 2 }
    }
}

#[derive(Asset, AsBindGroup, Reflect, Clone, Debug)]
#[bind_group_data(SurfaceKey)]
pub struct SurfaceExt {
    #[uniform(100)]
    pub params: SurfaceParams,
    #[texture(101, dimension = "cube_array")]
    #[sampler(102)]
    pub reflection: Option<Handle<Image>>,
    #[texture(103, dimension = "3d")]
    #[sampler(104)]
    pub irradiance: Option<Handle<Image>>,
    #[texture(105)]
    #[sampler(106)]
    pub planar: Option<Handle<Image>>,
}

impl SurfaceExt {
    /// How the probe tracer sees this surface (`None` = rays pass: glass, mirrors).
    pub fn trace_material(&self, base: &StandardMaterial) -> Option<TraceMaterial> {
        let c = base.base_color.to_linear();
        match self.params.kind.x {
            0 => Some(TraceMaterial { albedo: Vec3::new(c.red, c.green, c.blue), emissive: Vec3::new(base.emissive.red, base.emissive.green, base.emissive.blue) }),
            // metal: no diffuse; a dim grey stands in for its (view-dependent) reflection
            1 => Some(TraceMaterial { albedo: Vec3::new(c.red, c.green, c.blue) * 0.25, emissive: Vec3::ZERO }),
            _ => None,
        }
    }
}

impl MaterialExtension for SurfaceExt {
    fn fragment_shader() -> ShaderRef {
        "embedded://we_probes/surface.wesl".into()
    }

    fn specialize(
        _pipeline: &MaterialExtensionPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        key: MaterialExtensionKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        if key.bind_group_data.no_depth_write
            && let Some(ds) = descriptor.depth_stencil.as_mut()
        {
            ds.depth_write_enabled = Some(false);
        }
        Ok(())
    }
}

/// Which surface an entity is (kept on the entity to re-sync the material).
#[derive(Component, Clone, Copy, PartialEq, Eq, Debug)]
pub enum SurfaceKind {
    Lit,
    Chrome,
    Glass,
    Mirror,
}

pub(crate) struct SurfacePlugin;

impl Plugin for SurfacePlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "surface.wesl");
        app.add_plugins(MaterialPlugin::<SurfaceMaterial>::default())
            .register_type::<Mirror>()
            .register_type::<Chrome>()
            .register_type::<Glass>()
            .add_systems(Update, attach)
            .add_systems(PostUpdate, (sync, transmission_on_cameras).after(we_light::mirror::MirrorSystems));
    }
}

fn mesh_normal(mesh: Option<&Mesh>) -> Option<Vec3> {
    let mesh = mesh?;
    if let Some(VertexAttributeValues::Float32x3(n)) = mesh.try_attribute_option(Mesh::ATTRIBUTE_NORMAL).ok().flatten()
        && let Some(n0) = n.first()
    {
        return Some(Vec3::from_array(*n0).normalize_or(Vec3::Y));
    }
    None
}

#[allow(clippy::type_complexity)]
fn attach(
    mut commands: Commands,
    mut mats: ResMut<Assets<SurfaceMaterial>>,
    meshes: Res<Assets<Mesh>>,
    q: Option<Res<ReflectionQuality>>,
    chrome: Query<(Entity, &Chrome), Changed<Chrome>>,
    glass: Query<(Entity, &Glass), Changed<Glass>>,
    mirrors: Query<(Entity, &Mirror, Option<&Mesh3d>), Or<(Changed<Mirror>, Without<PlanarMirror>)>>,
) {
    let refraction = q.as_ref().is_none_or(|q| q.glass_refraction);
    for (e, c) in &chrome {
        let m = mats.add(SurfaceMaterial {
            base: StandardMaterial { base_color: c.color, metallic: 1.0, perceptual_roughness: c.roughness.clamp(0.02, 1.0), ..default() },
            extension: SurfaceExt { params: SurfaceParams { kind: UVec4::new(1, 0, 0, 1), ..default() }, reflection: None, irradiance: None, planar: None },
        });
        commands.entity(e).insert((MeshMaterial3d(m), SurfaceKind::Chrome));
    }
    for (e, g) in &glass {
        let m = mats.add(SurfaceMaterial { base: glass_base(g, refraction), extension: glass_ext(refraction) });
        commands.entity(e).insert((MeshMaterial3d(m), SurfaceKind::Glass, NotShadowCaster));
    }
    for (e, mi, mesh) in &mirrors {
        let normal = match mi.normal {
            Some(n) => n,
            None => match mesh_normal(mesh.and_then(|m| meshes.get(&m.0))) {
                Some(n) => n,
                None if mesh.is_some() => continue, // mesh still loading
                None => Vec3::Y,
            },
        };
        let m = mats.add(SurfaceMaterial {
            base: StandardMaterial { base_color: mi.tint, metallic: 1.0, perceptual_roughness: 0.02, ..default() },
            extension: SurfaceExt { params: SurfaceParams { kind: UVec4::new(3, 0, 0, 1), ..default() }, reflection: None, irradiance: None, planar: None },
        });
        commands.entity(e).insert((
            MeshMaterial3d(m),
            SurfaceKind::Mirror,
            PlanarMirror { normal, ..default() },
            RenderLayers::layer(MIRROR_LAYER),
            NotShadowCaster,
        ));
    }
}

fn glass_base(g: &Glass, refraction: bool) -> StandardMaterial {
    let tint = g.tint.to_linear();
    StandardMaterial {
        base_color: if refraction { Color::linear_rgb(tint.red, tint.green, tint.blue) } else { g.tint },
        perceptual_roughness: g.roughness.clamp(0.02, 1.0),
        metallic: 0.0,
        reflectance: 0.5,
        specular_transmission: if refraction { 1.0 } else { 0.0 },
        diffuse_transmission: 0.0,
        thickness: g.thickness,
        ior: g.ior,
        alpha_mode: if refraction { AlphaMode::Opaque } else { AlphaMode::Blend },
        double_sided: true,
        cull_mode: None,
        ..default()
    }
}

fn glass_ext(refraction: bool) -> SurfaceExt {
    SurfaceExt {
        params: SurfaceParams { kind: UVec4::new(2, 0, 0, 1), misc: Vec4::new(0.0, if refraction { 0.0 } else { 1.0 }, 0.0, 0.0), ..default() },
        reflection: None,
        irradiance: None,
        planar: None,
    }
}

/// Keep every surface material in step with the probe cache, the sky, the planar slots and the glass mode.
#[allow(clippy::too_many_arguments)]
fn sync(
    mut mats: ResMut<Assets<SurfaceMaterial>>,
    tex: Option<Res<ProbeTextures>>,
    vols: Res<ProbeVolumes>,
    sky: Res<ProbeSky>,
    q: Option<Res<ReflectionQuality>>,
    stats: Res<crate::ProbeStats>,
    settings: Res<crate::ProbeSettings>,
    surfaces: Query<(&MeshMaterial3d<SurfaceMaterial>, &SurfaceKind, Option<&PlanarMirror>, Option<&Glass>)>,
) {
    let refraction = q.as_ref().is_none_or(|q| q.glass_refraction);
    let valid = stats.progress > 0.0 || stats.source == "baked";
    for (h, kind, pm, glass) in &surfaces {
        let Some(cur) = mats.get(&h.0) else { continue };
        let mut p = cur.extension.params;
        if let Some(t) = &tex {
            p.kind.w = t.mips;
            p.grid_max = GRID_MAX.extend(t.slots);
        }
        p.kind.z = vols.0.len().min(MAX_VOLUMES) as u32;
        for (i, v) in vols.0.iter().take(MAX_VOLUMES).enumerate() {
            p.vol_center[i] = v.center.extend(v.intensity);
            p.vol_half[i] = v.half.extend(0.0);
            p.vol_grid[i] = v.grid.extend(0);
        }
        p.misc.z = if valid && tex.is_some() { 1.0 } else { 0.0 };
        p.misc.w = settings.debug as f32;
        p.sky_zenith = sky.zenith.extend(0.0);
        p.sky_horizon = sky.horizon.extend(0.0);
        p.sky_ground = sky.ground.extend(0.0);
        let planar = pm.and_then(|m| m.texture.clone());
        p.kind.y = planar.is_some() as u32;
        let refl = tex.as_ref().map(|t| t.reflection.clone());
        let irr = tex.as_ref().map(|t| t.irradiance.clone());
        let glass_change = *kind == SurfaceKind::Glass && (cur.base.specular_transmission > 0.0) != refraction;
        if p != cur.extension.params || cur.extension.reflection != refl || cur.extension.irradiance != irr || cur.extension.planar != planar || glass_change {
            let mut m = mats.get_mut(&h.0).unwrap();
            if glass_change && let Some(g) = glass {
                m.base = glass_base(g, refraction);
                p.misc.y = if refraction { 0.0 } else { 1.0 };
            }
            m.extension.params = p;
            m.extension.reflection = refl;
            m.extension.irradiance = irr;
            m.extension.planar = planar;
        }
    }
}

impl PartialEq for SurfaceParams {
    fn eq(&self, o: &Self) -> bool {
        self.kind == o.kind
            && self.tint == o.tint
            && self.misc == o.misc
            && self.sky_zenith == o.sky_zenith
            && self.sky_horizon == o.sky_horizon
            && self.sky_ground == o.sky_ground
            && self.vol_center == o.vol_center
            && self.vol_half == o.vol_half
            && self.vol_grid == o.vol_grid
            && self.grid_max == o.grid_max
    }
}

/// Glass needs `ScreenSpaceTransmission` on the cameras that see it (Bevy skips transmissive items otherwise).
#[allow(clippy::type_complexity)]
fn transmission_on_cameras(
    mut commands: Commands,
    glass: Query<(), With<Glass>>,
    q: Option<Res<ReflectionQuality>>,
    cams: Query<(Entity, Option<&ScreenSpaceTransmission>), (With<Camera3d>, With<we_light::water::ReflectedCamera>)>,
) {
    if glass.is_empty() {
        return;
    }
    let steps = if q.as_ref().is_none_or(|q| q.glass_refraction) { 1 } else { 0 };
    for (e, t) in &cams {
        match t {
            None => {
                commands.entity(e).insert(ScreenSpaceTransmission { steps, quality: ScreenSpaceTransmissionQuality::Low });
            }
            Some(t) if t.steps > 0 && steps == 0 => {
                commands.entity(e).insert(ScreenSpaceTransmission { steps: 0, quality: t.quality });
            }
            Some(t) if t.steps == 0 && steps > 0 => {
                commands.entity(e).insert(ScreenSpaceTransmission { steps, quality: t.quality });
            }
            _ => {}
        }
    }
}
