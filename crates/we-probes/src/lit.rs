//! `ProbeLit`: walls and furniture take diffuse bounce light from the probe cache.
//!
//! A lean material of its own ([`LitMaterial`], `lit.wesl`), not the full surface shader: the volume is picked per
//! entity on the CPU (the one containing the entity's origin, else the nearest), so the fragment shader does three
//! 3D-texture fetches and a few multiply-adds — no loop over volumes, no cube fetch, no branches. Measured in
//! Safari (M1 Pro, 4.1 Mpx): the full surface shader on all walls cost +14.6 ms GPU, this one ≈ +0.3–1 ms
//! (docs/decisions/0011-reflections.md). With `ReflectionQuality::probe_lit = false` the entity gets its
//! `StandardMaterial` back.

use bevy::asset::embedded_asset;
use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, ShaderType};
use bevy::shader::ShaderRef;
use std::collections::HashMap;
use we_light::ReflectionQuality;

use crate::{ProbeStats, ProbeTextures, ProbeVolumes, VolumeInfo, MAX_VOLUMES};

pub type LitMaterial = ExtendedMaterial<StandardMaterial, LitExt>;

/// Put next to a `MeshMaterial3d<StandardMaterial>` inside a `ProbeVolume`: the entity takes bounce light from the
/// cache (and reverts to its `StandardMaterial` when `ReflectionQuality::probe_lit` is off).
#[derive(Component, Clone, Copy, Debug, Default, Reflect)]
#[reflect(Component)]
pub struct ProbeLit;

/// The `StandardMaterial` a [`ProbeLit`] entity had, and the volume slot it reads.
#[derive(Component, Clone)]
pub struct ProbeLitOrig(pub Handle<StandardMaterial>);

#[derive(Clone, Copy, Debug, Default, ShaderType, Reflect, PartialEq)]
pub struct LitParams {
    pub center: Vec4,
    pub half: Vec4,
    pub grid: Vec4,
    pub misc: Vec4,
}

#[derive(Asset, AsBindGroup, Reflect, Clone, Debug)]
pub struct LitExt {
    #[uniform(100)]
    pub params: LitParams,
    #[texture(101, dimension = "3d")]
    #[sampler(102)]
    pub irradiance: Option<Handle<Image>>,
    /// Volume slot this material reads (not on the GPU).
    #[reflect(ignore)]
    pub slot: usize,
}

impl MaterialExtension for LitExt {
    fn fragment_shader() -> ShaderRef {
        "embedded://we_probes/lit.wesl".into()
    }
}

pub(crate) struct LitPlugin;

impl Plugin for LitPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "lit.wesl");
        app.add_plugins(MaterialPlugin::<LitMaterial>::default())
            .register_type::<ProbeLit>()
            .add_systems(Update, attach)
            .add_systems(PostUpdate, sync.after(crate::update_cache));
    }
}

fn pick_slot(p: Vec3, vols: &[VolumeInfo]) -> usize {
    let d = |v: &VolumeInfo| ((p - v.center).abs() - v.half).max(Vec3::ZERO).length();
    vols.iter().take(MAX_VOLUMES).enumerate().min_by(|a, b| d(a.1).total_cmp(&d(b.1))).map_or(0, |(i, _)| i)
}

fn params(slot: usize, vols: &ProbeVolumes, tex: Option<&ProbeTextures>, valid: bool) -> LitParams {
    let v = vols.0.get(slot).copied().unwrap_or(VolumeInfo { center: Vec3::ZERO, half: Vec3::ONE, grid: UVec3::ONE, intensity: 0.0 });
    LitParams {
        center: v.center.extend(if valid { v.intensity } else { 0.0 }),
        half: v.half.max(Vec3::splat(0.01)).extend(0.0),
        grid: v.grid.max(UVec3::ONE).as_vec3().extend(slot as f32),
        misc: Vec4::new(tex.map_or(1, |t| t.slots) as f32, 0.0, 0.0, 0.0),
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn attach(
    mut commands: Commands,
    mut mats: ResMut<Assets<LitMaterial>>,
    std_mats: Res<Assets<StandardMaterial>>,
    q: Option<Res<ReflectionQuality>>,
    vols: Res<ProbeVolumes>,
    lit: Query<(Entity, &MeshMaterial3d<StandardMaterial>, &GlobalTransform), With<ProbeLit>>,
    unlit: Query<(Entity, &ProbeLitOrig), (With<ProbeLit>, With<MeshMaterial3d<LitMaterial>>)>,
    mut cache: Local<HashMap<(AssetId<StandardMaterial>, usize), Handle<LitMaterial>>>,
) {
    let on = q.as_ref().is_none_or(|q| q.probe_lit);
    if !on {
        for (e, orig) in &unlit {
            commands.entity(e).remove::<MeshMaterial3d<LitMaterial>>().insert(MeshMaterial3d(orig.0.clone()));
        }
        return;
    }
    if vols.0.is_empty() {
        return; // wait for a volume (slot choice needs it)
    }
    for (e, h, gt) in &lit {
        let Some(base) = std_mats.get(&h.0) else { continue };
        let slot = pick_slot(gt.translation(), &vols.0);
        // one LitMaterial per (StandardMaterial, volume): instances keep batching together
        let m = cache
            .entry((h.0.id(), slot))
            .or_insert_with(|| mats.add(LitMaterial { base: base.clone(), extension: LitExt { params: LitParams::default(), irradiance: None, slot } }))
            .clone();
        commands.entity(e).insert(ProbeLitOrig(h.0.clone())).remove::<MeshMaterial3d<StandardMaterial>>().insert(MeshMaterial3d(m));
    }
}

fn sync(mut mats: ResMut<Assets<LitMaterial>>, vols: Res<ProbeVolumes>, tex: Option<Res<ProbeTextures>>, stats: Res<ProbeStats>) {
    let valid = stats.progress > 0.0 || stats.source == "baked";
    let irr = tex.as_ref().map(|t| t.irradiance.clone());
    let ids: Vec<_> = mats.ids().collect();
    for id in ids {
        let Some(m) = mats.get(id) else { continue };
        let p = params(m.extension.slot, &vols, tex.as_deref(), valid);
        if (m.extension.params != p || m.extension.irradiance != irr)
            && let Some(mut m) = mats.get_mut(id)
        {
            m.extension.params = p;
            m.extension.irradiance = irr.clone();
        }
    }
}
