//! `we-probes`: a memoized lighting cache for WebGPU (no hardware ray tracing) and the reflective surfaces that
//! read it (mirror, chrome, glass).
//!
//! ## The cache
//! * [`ProbeVolume`] — an axis-aligned box (a room). It owns one **reflection probe** (a cubemap at the box
//!   centre, parallax-corrected against the box at lookup — Lagarde & Zanuttini 2012) and an **irradiance grid**
//!   (ambient cubes, ≤ 16×8×16, trilinear).
//! * Both are filled by a **compute ray tracer** (`trace.wgsl`) over a *simplified scene*: world-space triangles
//!   of the static `Mesh3d` entities near the volumes (albedo + emissive per material, glass/mirrors skipped) in
//!   a flat BVH, static lights with BVH shadow rays, an analytic sky. Bounce light comes from the irradiance
//!   grid itself (each pass reads the previous sums: infinite bounces amortised over passes, as in DDGI —
//!   Majercik et al. 2019).
//! * **Incremental**: the CPU scheduler spends at most `ReflectionQuality::probe_rays` rays per frame
//!   (irradiance first, then reflection mips sharp → rough; rough mips are GGX-prefiltered by tracing, Karis
//!   2013), accumulating running means. When every item has its target samples, tracing stops — **0 GPU cost
//!   until the scene changes**. A per-volume hash over the meshes/lights in its reach (+ sky, quality) detects
//!   changes and re-traces only that volume.
//! * **Offline bake**: [`ProbeSettings::bake_out`] (native) writes the converged textures to a `.weprobe` file;
//!   [`ProbeSettings::bake`] loads one and uploads it instead of tracing when its hash matches the scene.
//!
//! Lights marked [`ProbeIgnore`] (or `we_light::Flashlight`) and entities marked [`ProbeIgnore`] are not cached:
//! moving things must be marked, otherwise every move re-traces their volume.
//!
//! ## Surfaces ([`surface`])
//! [`Mirror`], [`Chrome`], [`Glass`] components on a `Mesh3d` entity: one line each.
//!
//! WebGPU notes: Bevy 0.20's own reflection probes / irradiance volumes need binding arrays (not on WebGPU:
//! only the camera's environment map is used, irradiance volumes are compiled out on wasm), hence our own
//! lookup in the surface shader. No 64-bit atomics, no sampled textures in the tracer.

use bevy::asset::{AssetEvent, AssetId};
use bevy::image::{Image, ImageSampler};
use bevy::mesh::{Indices, VertexAttributeValues};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat, TextureUsages, TextureViewDescriptor, TextureViewDimension};
use bevy::render::{Extract, ExtractSchedule, RenderApp};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub mod bvh;
pub mod file;
mod gpu;
pub mod lit;
pub mod surface;

pub use file::{ProbeBake, ProbeBakeLoader};
pub use lit::{LitMaterial, ProbeLit, ProbeLitOrig};
pub use surface::{Chrome, Glass, Mirror, SurfaceExt, SurfaceMaterial};
pub use we_light::ReflectionQuality;

/// Probe volumes cached at once (texture layers / grid atlas slots).
pub const MAX_VOLUMES: usize = 4;
/// Static lights the tracer evaluates (directional first, then nearest).
pub const MAX_LIGHTS: usize = 16;
/// Largest irradiance grid per volume (atlas cell).
pub const GRID_MAX: UVec3 = UVec3::new(16, 8, 16);
const IRR_PASSES: u32 = 16;
const IRR_SPP: u32 = 4;
const REFL_PASSES: u32 = 4;
/// Smallest reflection mip (px).
const MIN_MIP: u32 = 4;

/// A room-sized box of cached lighting: reflection probe at its centre + irradiance grid inside.
/// Place it with `Transform::from_translation(centre)` (rotation/scale are ignored: axis-aligned).
#[derive(Component, Clone, Debug, Reflect)]
#[reflect(Component)]
#[require(Transform, Visibility)]
pub struct ProbeVolume {
    /// Half size of the box, metres. Make it match the room's inner walls (parallax correction uses it).
    pub half_extents: Vec3,
    /// Irradiance probes per axis (0 = auto, one per ~0.7 m, ≤ [`GRID_MAX`]).
    pub grid: UVec3,
    /// Geometry and lights farther than this from the box are left out of its cache (metres).
    pub reach: f32,
    /// Multiplier on what surfaces read from this volume.
    pub intensity: f32,
}

impl Default for ProbeVolume {
    fn default() -> Self {
        Self { half_extents: Vec3::new(4.0, 1.5, 4.0), grid: UVec3::ZERO, reach: 40.0, intensity: 1.0 }
    }
}

impl ProbeVolume {
    /// A box with these half extents (the room's inner size / 2).
    pub fn room(half_extents: Vec3) -> Self {
        Self { half_extents, ..default() }
    }
    fn grid_dims(&self) -> UVec3 {
        if self.grid != UVec3::ZERO {
            return self.grid.clamp(UVec3::ONE, GRID_MAX);
        }
        let g = (self.half_extents * 2.0 / 0.7).ceil().as_uvec3();
        g.clamp(UVec3::splat(2), GRID_MAX)
    }
}

/// Keep this entity (mesh or light) out of the cache: moving props, the player's flashlight.
#[derive(Component, Clone, Copy, Debug, Default, Reflect)]
#[reflect(Component)]
pub struct ProbeIgnore;

/// What escaping rays see, linear radiance in Bevy light units **before exposure** (the clear colour is after
/// exposure: divide it by the camera's exposure factor).
#[derive(Resource, Clone, Debug, PartialEq, Reflect)]
#[reflect(Resource)]
pub struct ProbeSky {
    pub zenith: Vec3,
    pub horizon: Vec3,
    pub ground: Vec3,
}

impl Default for ProbeSky {
    fn default() -> Self {
        // Night (≈ the night-light clear colour at EV100 4).
        Self { zenith: Vec3::new(0.08, 0.11, 0.26), horizon: Vec3::new(0.05, 0.06, 0.1), ground: Vec3::splat(0.01) }
    }
}

/// Cache options.
#[derive(Resource, Clone, Debug, Default)]
pub struct ProbeSettings {
    /// A baked `.weprobe` to start from (used when its hash matches the scene; else the cache traces).
    pub bake: Option<Handle<ProbeBake>>,
    /// Native: once converged, write the cache to this file (then [`ProbeStats::bake_written`] is set).
    pub bake_out: Option<std::path::PathBuf>,
    /// Ray origin offset (m).
    pub bias: f32,
    /// GPU time the tracer may take per frame while filling, ms (0 = 2 ms). The ray budget per frame is
    /// `min(ReflectionQuality::probe_rays, target_ms / measured ms-per-ray)` when timestamps are available.
    pub target_ms: f32,
    /// Surface shader debug: 0 normal, 1 = Bevy lighting only (no probe lookups), 2 = probes skipped (A/B).
    pub debug: u32,
}

/// What the cache did (for reports and HUDs).
#[derive(Resource, Clone, Debug, Default)]
pub struct ProbeStats {
    pub volumes: u32,
    pub triangles: u32,
    pub materials: u32,
    pub lights: u32,
    pub bvh_nodes: u32,
    pub bvh_depth: u32,
    /// 0..1 of the target samples.
    pub progress: f32,
    pub converged: bool,
    /// "empty" | "tracing" | "traced" | "baked"
    pub source: &'static str,
    pub rays_last_frame: u64,
    pub rays_total: u64,
    pub frames_tracing: u32,
    /// Scene BVH rebuilds / volume re-traces since start.
    pub rebuilds: u32,
    pub invalidations: u32,
    /// GPU time of the tracer pass (timestamp queries), ms, oldest first (drained by readers).
    pub gpu_ms: Vec<f32>,
    pub gpu_timing: bool,
    pub bake_written: Option<String>,
    pub bake_error: Option<String>,
    /// CPU time of the last scene rebuild (ms).
    pub rebuild_ms: f32,
    /// Measured tracer cost, ns per ray (EMA; 0 = unknown) and the ray budget it gave this frame.
    pub ns_per_ray: f32,
    pub ray_budget: u64,
}

/// The cache textures (what [`surface`] materials bind).
#[derive(Resource, Clone, Debug)]
pub struct ProbeTextures {
    /// Cube array (6 layers per volume slot), `size` px, `mips` levels, `Rgba16Float`.
    pub reflection: Handle<Image>,
    /// 3D atlas: x = slot × GRID_MAX.x, y = GRID_MAX.y, z = axis × GRID_MAX.z (ambient cube +X −X +Y −Y +Z −Z).
    pub irradiance: Handle<Image>,
    pub size: u32,
    pub mips: u32,
    pub slots: u32,
}

/// A volume as the surfaces see it (slot order = texture layer order).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VolumeInfo {
    pub center: Vec3,
    pub half: Vec3,
    pub grid: UVec3,
    pub intensity: f32,
}

/// Volumes currently cached (≤ [`MAX_VOLUMES`]), in slot order.
#[derive(Resource, Clone, Debug, Default, PartialEq)]
pub struct ProbeVolumes(pub Vec<VolumeInfo>);

pub struct WeProbesPlugin;

impl Plugin for WeProbesPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<we_light::PlanarMirrorPlugin>() {
            app.add_plugins(we_light::PlanarMirrorPlugin);
        }
        // LightQuality (we-light) overwrites it on its first change; the facade drives it from the governor.
        app.init_resource::<ReflectionQuality>()
            .init_asset::<ProbeBake>()
            .init_asset_loader::<ProbeBakeLoader>()
            .register_type::<ProbeVolume>()
            .register_type::<ProbeIgnore>()
            .init_resource::<ProbeSky>()
            .init_resource::<ProbeSettings>()
            .init_resource::<ProbeStats>()
            .init_resource::<ProbeVolumes>()
            .init_resource::<Sched>()
            .init_resource::<ProbeFrame>()
            .add_plugins((surface::SurfacePlugin, lit::LitPlugin))
            .add_systems(
                PostUpdate,
                update_cache.after(bevy::transform::TransformSystems::Propagate),
            );
        let shared = ProbeShared::default();
        app.insert_resource(shared.clone());
        if let Some(ra) = app.get_sub_app_mut(RenderApp) {
            ra.insert_resource(shared).add_systems(ExtractSchedule, extract_frame);
        }
    }

    fn finish(&self, app: &mut App) {
        gpu::finish(app);
    }
}


// ------------------------------------------------------------------------------------------- main ↔ render

/// Main-world → render-world data for this frame.
#[derive(Resource, Clone, Default)]
pub(crate) struct ProbeFrame {
    pub scene_gen: u64,
    pub scene: Option<Arc<bvh::SceneBuffers>>,
    pub uniform: Arc<Vec<u8>>,
    /// 64-byte batch records.
    pub batches: Vec<[u8; 64]>,
    pub reflection: AssetId<Image>,
    pub irradiance: AssetId<Image>,
    pub mips: u32,
    pub size: u32,
    pub slots: u32,
    /// acc buffer length (vec4 items); a change re-creates it (zeroed).
    pub acc_items: u32,
    pub acc_gen: u64,
    pub upload: Option<(u64, Arc<ProbeBake>)>,
    /// Non-zero: copy the textures back (native bake); bumped per request.
    pub readback: u64,
}

#[derive(Default)]
pub(crate) struct SharedInner {
    pub gpu_ms: Vec<f32>,
    pub gpu_timing: bool,
    pub readback: Option<(u64, Vec<Vec<u8>>, Vec<u8>)>,
}

#[derive(Resource, Clone, Default)]
pub(crate) struct ProbeShared(pub Arc<Mutex<SharedInner>>);

fn extract_frame(mut commands: Commands, f: Extract<Res<ProbeFrame>>) {
    commands.insert_resource(f.clone());
}

// ------------------------------------------------------------------------------------------- scheduler

#[derive(Clone, Copy, Debug)]
struct Task {
    irr: bool,
    mip: u32,
    pass: u32,
    spp: u32,
    items: u32,
}

#[derive(Clone, Debug, Default)]
struct VolState {
    info: VolumeInfo,
    hash: u64,
    tasks: Vec<Task>,
    cursor: usize,
    item: u32,
}

impl VolState {
    fn done(&self) -> bool {
        self.cursor >= self.tasks.len()
    }
    fn rays_total(&self) -> u64 {
        self.tasks.iter().map(|t| t.items as u64 * t.spp as u64).sum()
    }
    fn rays_done(&self) -> u64 {
        let mut r: u64 = self.tasks.iter().take(self.cursor).map(|t| t.items as u64 * t.spp as u64).sum();
        if let Some(t) = self.tasks.get(self.cursor) {
            r += self.item as u64 * t.spp as u64;
        }
        r
    }
}

#[derive(Clone, Copy, Debug)]
struct MeshInfo {
    hash: u64,
    min: Vec3,
    max: Vec3,
}

#[derive(Resource, Default)]
struct Sched {
    vols: Vec<VolState>,
    global_hash: u64,
    scene_gen: u64,
    scene: Option<Arc<bvh::SceneBuffers>>,
    uniform: Arc<Vec<u8>>,
    textures: Option<ProbeTextures>,
    tex_key: (u32, u32, u32),
    acc_gen: u64,
    mesh_cache: HashMap<AssetId<Mesh>, Option<MeshInfo>>,
    upload_gen: u64,
    upload: Option<(u64, Arc<ProbeBake>)>,
    baked_hash: Option<u64>,
    readback: u64,
    readback_done: u64,
    spp: u32,
    rays_ema: f64,
}

fn mips_for(size: u32) -> u32 {
    (size / MIN_MIP).max(1).ilog2() + 1
}

fn region_items(size: u32) -> u32 {
    let irr = GRID_MAX.x * GRID_MAX.y * GRID_MAX.z * 6;
    let refl: u32 = (0..mips_for(size)).map(|m| (size >> m).pow(2) * 6).sum();
    irr + refl
}

fn refl_base(size: u32, mip: u32) -> u32 {
    GRID_MAX.x * GRID_MAX.y * GRID_MAX.z * 6 + (0..mip).map(|m| (size >> m).pow(2) * 6).sum::<u32>()
}

/// Work list of one volume. Every pass covers all items of its (kind, mip) with few samples each, so a dispatch
/// is wide (GPU occupancy) and quality refines progressively; rough mips (fewer texels) take more samples per
/// pass. Targets: irradiance `IRR_PASSES × IRR_SPP` per direction, reflection mip m `spp·4·(1+2m)` per texel.
fn tasks_for(v: &VolumeInfo, size: u32, spp: u32) -> Vec<Task> {
    let mips = mips_for(size);
    let irr_items = v.grid.x * v.grid.y * v.grid.z * 6;
    let mut t = vec![];
    for pass in 0..IRR_PASSES {
        t.push(Task { irr: true, mip: 0, pass, spp: IRR_SPP, items: irr_items });
    }
    let per_pass = |m: u32| (1u32 << m).min(32);
    let passes = |m: u32| (spp * REFL_PASSES * (1 + 2 * m)).div_ceil(per_pass(m));
    let max_p = (0..mips).map(passes).max().unwrap_or(0);
    for pass in 0..max_p {
        for mip in 0..mips {
            if pass < passes(mip) {
                t.push(Task { irr: false, mip, pass, spp: per_pass(mip), items: (size >> mip).pow(2) * 6 });
            }
        }
    }
    t
}

// FNV-1a over 64-bit words: stable across platforms (native bake ↔ wasm runtime).
#[derive(Clone, Copy)]
struct Fnv(u64);
impl Fnv {
    fn new() -> Self {
        Fnv(0xcbf2_9ce4_8422_2325)
    }
    fn u(&mut self, v: u64) {
        for b in v.to_le_bytes() {
            self.0 ^= b as u64;
            self.0 = self.0.wrapping_mul(0x100_0000_01b3);
        }
    }
    fn f(&mut self, v: f32) {
        self.u((v * 1e4).round() as i64 as u64);
    }
    fn v3(&mut self, v: Vec3) {
        self.f(v.x);
        self.f(v.y);
        self.f(v.z);
    }
}

fn mesh_info(mesh: &Mesh) -> Option<MeshInfo> {
    let pos = match mesh.try_attribute_option(Mesh::ATTRIBUTE_POSITION).ok()?? {
        VertexAttributeValues::Float32x3(p) => p,
        _ => return None,
    };
    let mut h = Fnv::new();
    let (mut mn, mut mx) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for p in pos {
        let v = Vec3::from_array(*p);
        h.v3(v);
        mn = mn.min(v);
        mx = mx.max(v);
    }
    if let Some(ix) = mesh.try_indices_option().ok()? {
        h.u(ix.len() as u64);
        for i in ix.iter() {
            h.u(i as u64);
        }
    }
    if pos.is_empty() {
        return None;
    }
    Some(MeshInfo { hash: h.0, min: mn, max: mx })
}

fn mesh_tris(mesh: &Mesh, m: &Mat4, material: u32, out: &mut Vec<bvh::Tri>) {
    let Some(VertexAttributeValues::Float32x3(pos)) = mesh.try_attribute_option(Mesh::ATTRIBUTE_POSITION).ok().flatten() else {
        return;
    };
    let w: Vec<Vec3> = pos.iter().map(|p| m.transform_point3(Vec3::from_array(*p))).collect();
    let idx: Vec<usize> = match mesh.try_indices_option().ok().flatten() {
        Some(Indices::U16(v)) => v.iter().map(|&i| i as usize).collect(),
        Some(Indices::U32(v)) => v.iter().map(|&i| i as usize).collect(),
        None => (0..w.len()).collect(),
    };
    for c in idx.chunks_exact(3) {
        if c.iter().all(|&i| i < w.len()) {
            out.push(bvh::Tri { v: [w[c[0]], w[c[1]], w[c[2]]], material });
        }
    }
}

fn world_aabb(min: Vec3, max: Vec3, m: &Mat4) -> (Vec3, Vec3) {
    let (mut a, mut b) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for i in 0..8 {
        let c = Vec3::new(if i & 1 == 0 { min.x } else { max.x }, if i & 2 == 0 { min.y } else { max.y }, if i & 4 == 0 { min.z } else { max.z });
        let p = m.transform_point3(c);
        a = a.min(p);
        b = b.max(p);
    }
    (a, b)
}

fn box_dist(p: Vec3, c: Vec3, h: Vec3) -> f32 {
    ((p - c).abs() - h).max(Vec3::ZERO).length()
}

struct Item {
    hash: u64,
    min: Vec3,
    max: Vec3,
    mesh: AssetId<Mesh>,
    m: Mat4,
    mat: bvh::TraceMaterial,
}

#[derive(Clone, Copy)]
struct LightRec {
    kind: u32,
    pos: Vec3,
    color: Vec3,
    range: f32,
    dir: Vec3,
    cos_outer: f32,
    cos_inner: f32,
}

impl LightRec {
    fn hash(&self, h: &mut Fnv) {
        h.u(self.kind as u64);
        h.v3(self.pos);
        h.v3(self.color);
        h.f(self.range);
        h.v3(self.dir);
        h.f(self.cos_outer);
        h.f(self.cos_inner);
    }
    fn reaches(&self, v: &VolumeInfo) -> bool {
        self.kind == 2 || box_dist(self.pos, v.center, v.half) < self.range
    }
}

fn push_f(b: &mut Vec<u8>, v: f32) {
    b.extend_from_slice(&v.to_le_bytes());
}
fn push_u(b: &mut Vec<u8>, v: u32) {
    b.extend_from_slice(&v.to_le_bytes());
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(crate) fn update_cache(
    mut sched: ResMut<Sched>,
    mut frame: ResMut<ProbeFrame>,
    mut stats: ResMut<ProbeStats>,
    mut vols_res: ResMut<ProbeVolumes>,
    mut commands: Commands,
    q: Res<ReflectionQuality>,
    sky: Res<ProbeSky>,
    settings: Res<ProbeSettings>,
    shared: Res<ProbeShared>,
    mut images: ResMut<Assets<Image>>,
    (meshes, std_mats, surf_mats, bakes): (Res<Assets<Mesh>>, Res<Assets<StandardMaterial>>, Res<Assets<SurfaceMaterial>>, Res<Assets<ProbeBake>>),
    mut mesh_events: MessageReader<AssetEvent<Mesh>>,
    volumes: Query<(&ProbeVolume, &GlobalTransform)>,
    items: Query<
        (
            &Mesh3d,
            &GlobalTransform,
            Option<&MeshMaterial3d<StandardMaterial>>,
            Option<&MeshMaterial3d<SurfaceMaterial>>,
            Option<&InheritedVisibility>,
            Option<&lit::ProbeLitOrig>,
        ),
        Without<ProbeIgnore>,
    >,
    (points, spots, dirs): (
        Query<(&PointLight, &GlobalTransform), (Without<ProbeIgnore>, Without<we_light::Flashlight>)>,
        Query<(&SpotLight, &GlobalTransform), (Without<ProbeIgnore>, Without<we_light::Flashlight>)>,
        Query<(&DirectionalLight, &GlobalTransform), Without<ProbeIgnore>>,
    ),
) {
    let sched = &mut *sched;
    for ev in mesh_events.read() {
        match ev {
            AssetEvent::Modified { id } | AssetEvent::Removed { id } | AssetEvent::Unused { id } => {
                sched.mesh_cache.remove(id);
            }
            _ => {}
        }
    }
    // Drain GPU timings / readback.
    {
        let mut sh = shared.0.lock().unwrap();
        stats.gpu_timing = sh.gpu_timing;
        let n = sh.gpu_ms.len();
        if n > 0 && sched.rays_ema > 0.0 {
            let ms = sh.gpu_ms.iter().sum::<f32>() / n as f32;
            let ns = ms * 1e6 / sched.rays_ema as f32;
            stats.ns_per_ray = if stats.ns_per_ray > 0.0 { stats.ns_per_ray * 0.7 + ns * 0.3 } else { ns };
        }
        if n > 0 {
            stats.gpu_ms.extend(sh.gpu_ms.drain(..));
            let k = stats.gpu_ms.len();
            if k > 4096 {
                stats.gpu_ms.drain(..k - 4096);
            }
        }
        if let Some((id, refl, irr)) = sh.readback.take() {
            if id == sched.readback && sched.readback_done != id {
                sched.readback_done = id;
                if let (Some(path), Some(t)) = (&settings.bake_out, &sched.textures) {
                    let bake = ProbeBake {
                        hash: sched.vols.iter().fold(Fnv::new(), |mut h, v| {
                            h.u(v.hash);
                            h
                        }).0,
                        size: t.size,
                        mips: t.mips,
                        slots: t.slots,
                        grid_max: GRID_MAX,
                        refl,
                        irr,
                    };
                    match std::fs::write(path, file::encode(&bake)) {
                        Ok(()) => stats.bake_written = Some(path.display().to_string()),
                        Err(e) => stats.bake_error = Some(e.to_string()),
                    }
                }
            }
        }
    }

    // Volumes (slot order: spawn order of the query, stable).
    let vols: Vec<(VolumeInfo, f32)> = volumes
        .iter()
        .take(MAX_VOLUMES)
        .map(|(v, gt)| (VolumeInfo { center: gt.translation(), half: v.half_extents, grid: v.grid_dims(), intensity: v.intensity }, v.reach))
        .collect();
    let infos: Vec<VolumeInfo> = vols.iter().map(|v| v.0).collect();
    if vols_res.0 != infos {
        vols_res.0 = infos.clone();
    }
    stats.volumes = vols.len() as u32;

    // Textures: (re)create on size / slot count change.
    let size = q.probe_size.clamp(16, 256).next_power_of_two();
    let mips = mips_for(size);
    let slots = (vols.len() as u32).max(1);
    let key = (size, mips, slots);
    if sched.textures.is_none() || sched.tex_key != key {
        if let Some(old) = sched.textures.take() {
            images.remove(old.reflection.id());
            images.remove(old.irradiance.id());
        }
        let mut refl = Image::new_uninit(
            Extent3d { width: size, height: size, depth_or_array_layers: 6 * slots },
            TextureDimension::D2,
            TextureFormat::Rgba16Float,
            bevy::asset::RenderAssetUsages::RENDER_WORLD,
        );
        refl.texture_descriptor.mip_level_count = mips;
        refl.texture_descriptor.usage = TextureUsages::TEXTURE_BINDING | TextureUsages::STORAGE_BINDING | TextureUsages::COPY_DST | TextureUsages::COPY_SRC;
        refl.texture_view_descriptor = Some(TextureViewDescriptor { dimension: Some(TextureViewDimension::CubeArray), ..default() });
        refl.sampler = ImageSampler::linear();
        let mut irr = Image::new_uninit(
            Extent3d { width: GRID_MAX.x * slots, height: GRID_MAX.y, depth_or_array_layers: GRID_MAX.z * 6 },
            TextureDimension::D3,
            TextureFormat::Rgba16Float,
            bevy::asset::RenderAssetUsages::RENDER_WORLD,
        );
        irr.texture_descriptor.usage = TextureUsages::TEXTURE_BINDING | TextureUsages::STORAGE_BINDING | TextureUsages::COPY_DST | TextureUsages::COPY_SRC;
        irr.sampler = ImageSampler::linear();
        let t = ProbeTextures { reflection: images.add(refl), irradiance: images.add(irr), size, mips, slots };
        commands.insert_resource(t.clone());
        sched.textures = Some(t);
        sched.tex_key = key;
        sched.acc_gen += 1;
        sched.vols.clear(); // everything re-traces
    }
    let spp = q.probe_spp.max(1);
    if sched.spp != spp {
        sched.spp = spp;
        sched.vols.clear();
    }

    // Lights.
    let mut lights: Vec<LightRec> = vec![];
    for (l, gt) in &dirs {
        let c = l.color.to_linear();
        lights.push(LightRec {
            kind: 2,
            pos: -gt.forward().as_vec3(),
            color: Vec3::new(c.red, c.green, c.blue) * l.illuminance,
            range: f32::MAX,
            dir: Vec3::ZERO,
            cos_outer: 0.0,
            cos_inner: 0.0,
        });
    }
    let mut local: Vec<(f32, LightRec)> = vec![];
    let near = |p: Vec3| vols.iter().map(|(v, _)| box_dist(p, v.center, v.half)).fold(f32::MAX, f32::min);
    for (l, gt) in &points {
        let c = l.color.to_linear();
        let r = LightRec { kind: 0, pos: gt.translation(), color: Vec3::new(c.red, c.green, c.blue) * l.intensity / (4.0 * std::f32::consts::PI), range: l.range, dir: Vec3::ZERO, cos_outer: 0.0, cos_inner: 0.0 };
        local.push((near(r.pos), r));
    }
    for (l, gt) in &spots {
        let c = l.color.to_linear();
        let r = LightRec {
            kind: 1,
            pos: gt.translation(),
            color: Vec3::new(c.red, c.green, c.blue) * l.intensity / (4.0 * std::f32::consts::PI),
            range: l.range,
            dir: gt.forward().as_vec3(),
            cos_outer: l.outer_angle.cos(),
            cos_inner: l.inner_angle.cos(),
        };
        local.push((near(r.pos), r));
    }
    local.sort_by(|a, b| a.0.total_cmp(&b.0));
    lights.extend(local.into_iter().filter(|(d, l)| *d < l.range).map(|(_, l)| l));
    lights.truncate(MAX_LIGHTS);
    stats.lights = lights.len() as u32;

    // Meshes near any volume.
    let mut list: Vec<Item> = vec![];
    let mut incomplete = false;
    for (mesh, gt, sm, surf, vis, lit_orig) in &items {
        let sm_h = sm.map(|h| h.0.clone()).or_else(|| lit_orig.map(|o| o.0.clone()));
        if vis.is_some_and(|v| !v.get()) {
            continue;
        }
        let mat = if let Some(h) = &sm_h {
            match std_mats.get(h) {
                Some(m) if m.alpha_mode == AlphaMode::Opaque || m.alpha_mode == AlphaMode::Mask(0.5) => {
                    let c = m.base_color.to_linear();
                    let e = m.emissive;
                    bvh::TraceMaterial { albedo: Vec3::new(c.red, c.green, c.blue), emissive: Vec3::new(e.red, e.green, e.blue) }
                }
                Some(_) => continue, // blended: let rays through
                None => {
                    incomplete = true;
                    continue;
                }
            }
        } else if let Some(h) = surf {
            match surf_mats.get(&h.0) {
                Some(m) => match m.extension.trace_material(&m.base) {
                    Some(t) => t,
                    None => continue,
                },
                None => {
                    incomplete = true;
                    continue;
                }
            }
        } else {
            continue;
        };
        let id = mesh.0.id();
        let info = match sched.mesh_cache.get(&id) {
            Some(i) => *i,
            None => match meshes.get(id) {
                Some(m) => {
                    let i = mesh_info(m);
                    sched.mesh_cache.insert(id, i);
                    i
                }
                None => {
                    incomplete = true;
                    continue;
                }
            },
        };
        let Some(info) = info else { continue };
        let m = gt.to_matrix();
        let (mn, mx) = world_aabb(info.min, info.max, &m);
        if !vols.iter().any(|(v, reach)| box_dist((mn + mx) * 0.5, v.center, v.half + (mx - mn) * 0.5) < *reach) {
            continue;
        }
        let mut h = Fnv::new();
        h.u(info.hash);
        for c in m.to_cols_array() {
            h.f(c);
        }
        h.v3(mat.albedo);
        h.v3(mat.emissive);
        list.push(Item { hash: h.0, min: mn, max: mx, mesh: id, m, mat });
    }
    list.sort_by_key(|i| i.hash);

    // Hashes: global (BVH) and per volume (what it sees).
    let mut sky_h = Fnv::new();
    sky_h.v3(sky.zenith);
    sky_h.v3(sky.horizon);
    sky_h.v3(sky.ground);
    sky_h.u(size as u64);
    sky_h.u(spp as u64);
    let mut g = sky_h;
    for i in &list {
        g.u(i.hash);
    }
    for l in &lights {
        l.hash(&mut g);
    }
    for (v, _) in &vols {
        g.v3(v.center);
        g.v3(v.half);
    }
    if !incomplete && (g.0 != sched.global_hash || sched.scene.is_none()) {
        let t0 = now_ms();
        let mut mats: Vec<bvh::TraceMaterial> = vec![];
        let mut tris = vec![];
        for i in &list {
            let mi = match mats.iter().position(|m| *m == i.mat) {
                Some(p) => p,
                None => {
                    mats.push(i.mat);
                    mats.len() - 1
                }
            };
            if let Some(mesh) = meshes.get(i.mesh) {
                mesh_tris(mesh, &i.m, mi as u32, &mut tris);
            }
        }
        let sb = bvh::build(tris, &mats);
        stats.triangles = sb.tri_count;
        stats.materials = mats.len() as u32;
        stats.bvh_nodes = sb.node_count;
        stats.bvh_depth = sb.depth;
        stats.rebuild_ms = (now_ms() - t0) as f32;
        stats.rebuilds += 1;
        sched.scene = Some(Arc::new(sb));
        sched.scene_gen += 1;
        sched.global_hash = g.0;
    }
    // Per-volume state.
    sched.vols.truncate(vols.len());
    for (k, (v, reach)) in vols.iter().enumerate() {
        let mut h = sky_h;
        h.v3(v.center);
        h.v3(v.half);
        h.u(v.grid.x as u64 | (v.grid.y as u64) << 16 | (v.grid.z as u64) << 32);
        for i in &list {
            if box_dist((i.min + i.max) * 0.5, v.center, v.half + (i.max - i.min) * 0.5) < *reach {
                h.u(i.hash);
            }
        }
        for l in lights.iter().filter(|l| l.reaches(v)) {
            l.hash(&mut h);
        }
        if incomplete {
            // keep tracing what we have; re-check when everything is loaded
            continue;
        }
        if sched.vols.len() <= k {
            sched.vols.push(VolState::default());
        }
        let st = &mut sched.vols[k];
        if st.hash != h.0 || st.tasks.is_empty() || st.info.grid != v.grid {
            if !st.tasks.is_empty() {
                stats.invalidations += 1;
            }
            *st = VolState { info: *v, hash: h.0, tasks: tasks_for(v, size, spp), cursor: 0, item: 0 };
            sched.baked_hash = None;
        }
        st.info = *v;
    }

    // Baked file: use it when it matches the current scene (all volumes).
    let all_hash = sched.vols.iter().fold(Fnv::new(), |mut h, v| {
        h.u(v.hash);
        h
    }).0;
    if let Some(b) = settings.bake.as_ref().and_then(|h| bakes.get(h)) {
        let fits = b.hash == all_hash && b.size == size && b.slots == slots && b.mips == mips && !sched.vols.is_empty();
        if fits && sched.baked_hash != Some(all_hash) {
            sched.upload_gen += 1;
            sched.upload = Some((sched.upload_gen, Arc::new(b.clone())));
            sched.baked_hash = Some(all_hash);
            for v in &mut sched.vols {
                v.cursor = v.tasks.len();
                v.item = 0;
            }
            stats.source = "baked";
        }
    }

    // Scene uniform.
    let mut u: Vec<u8> = Vec::with_capacity(1296);
    for i in 0..MAX_LIGHTS {
        let l = lights.get(i).copied().unwrap_or(LightRec { kind: 0, pos: Vec3::ZERO, color: Vec3::ZERO, range: 1.0, dir: Vec3::ZERO, cos_outer: 0.0, cos_inner: 0.0 });
        for c in [l.pos.x, l.pos.y, l.pos.z, l.kind as f32, l.color.x, l.color.y, l.color.z, l.range.min(1e30), l.dir.x, l.dir.y, l.dir.z, l.cos_outer, l.cos_inner, 0.0, 0.0, 0.0] {
            push_f(&mut u, c);
        }
    }
    let region = region_items(size);
    for k in 0..MAX_VOLUMES {
        match vols.get(k) {
            Some((v, _)) => {
                let base = k as u32 * region;
                for c in [v.center.x, v.center.y, v.center.z, base as f32, v.half.x, v.half.y, v.half.z, (base + refl_base(size, 0)) as f32] {
                    push_f(&mut u, c);
                }
                for c in [v.grid.x, v.grid.y, v.grid.z, 1] {
                    push_u(&mut u, c);
                }
            }
            None => u.extend_from_slice(&[0u8; 48]),
        }
    }
    let scene = sched.scene.clone();
    for c in [lights.len() as u32, scene.as_ref().map_or(0, |s| s.node_count), 0, 0] {
        push_u(&mut u, c);
    }
    for c in [GRID_MAX.x, GRID_MAX.y, GRID_MAX.z, 0] {
        push_u(&mut u, c);
    }
    let bias = if settings.bias > 0.0 { settings.bias } else { 0.01 };
    for c in [sky.zenith.extend(0.0), sky.horizon.extend(0.0), sky.ground.extend(bias)] {
        for x in c.to_array() {
            push_f(&mut u, x);
        }
    }
    if *sched.uniform != u {
        sched.uniform = Arc::new(u);
    }

    // Schedule this frame's batches.
    let mut batches: Vec<[u8; 64]> = vec![];
    let target = if settings.target_ms > 0.0 { settings.target_ms } else { 2.0 };
    let mut budget = if q.probe_rays == 0 {
        0
    } else if stats.ns_per_ray > 0.0 {
        ((target * 1e6 / stats.ns_per_ray) as u64).clamp(1024.min(q.probe_rays as u64), q.probe_rays as u64)
    } else {
        (q.probe_rays as u64 / 4).max(1024).min(q.probe_rays as u64) // first frames: no estimate yet
    };
    stats.ray_budget = budget;
    let mut rays = 0u64;
    if sched.scene.is_some() {
        'outer: for (k, st) in sched.vols.iter_mut().enumerate() {
            while !st.done() {
                if budget == 0 {
                    break 'outer;
                }
                let t = st.tasks[st.cursor];
                let remaining = t.items - st.item;
                let n = ((budget / t.spp as u64).max(64) as u32).min(remaining).min(65_535 * 64);
                let base = k as u32 * region + if t.irr { 0 } else { refl_base(size, t.mip) };
                let mut b = [0u8; 64];
                let words: [u32; 12] = [
                    if t.irr { 1 } else { 0 },
                    k as u32,
                    st.item,
                    n,
                    t.spp,
                    t.pass,
                    base,
                    t.mip,
                    size >> t.mip,
                    mips,
                    t.pass * 2 + if t.irr { 1 } else { 0 },
                    0,
                ];
                for (i, w) in words.iter().enumerate() {
                    b[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
                }
                let rough = if mips > 1 { t.mip as f32 / (mips - 1) as f32 } else { 0.0 };
                b[48..52].copy_from_slice(&rough.to_le_bytes());
                batches.push(b);
                let r = n as u64 * t.spp as u64;
                rays += r;
                budget = budget.saturating_sub(r);
                st.item += n;
                if st.item >= t.items {
                    st.cursor += 1;
                    st.item = 0;
                }
            }
        }
    }
    let (total, done) = sched.vols.iter().fold((0u64, 0u64), |a, v| (a.0 + v.rays_total(), a.1 + v.rays_done()));
    stats.progress = if total > 0 { done as f32 / total as f32 } else { 0.0 };
    stats.converged = !sched.vols.is_empty() && sched.vols.iter().all(|v| v.done());
    stats.rays_last_frame = rays;
    if rays > 0 {
        sched.rays_ema = if sched.rays_ema > 0.0 { sched.rays_ema * 0.7 + rays as f64 * 0.3 } else { rays as f64 };
    }
    stats.rays_total += rays;
    if rays > 0 {
        stats.frames_tracing += 1;
        stats.source = "tracing";
    } else if stats.converged && stats.source == "tracing" {
        stats.source = "traced";
    } else if sched.vols.is_empty() {
        stats.source = "empty";
    }
    // Native bake: ask the render world for the textures once converged.
    if settings.bake_out.is_some() && stats.converged && rays == 0 && stats.bake_written.is_none() && sched.readback == sched.readback_done {
        sched.readback += 1;
    }

    let t = sched.textures.as_ref().unwrap();
    *frame = ProbeFrame {
        scene_gen: sched.scene_gen,
        scene,
        uniform: sched.uniform.clone(),
        batches,
        reflection: t.reflection.id(),
        irradiance: t.irradiance.id(),
        mips,
        size,
        slots,
        acc_items: region * slots,
        acc_gen: sched.acc_gen,
        upload: sched.upload.clone(),
        readback: if sched.readback != sched.readback_done { sched.readback } else { 0 },
    };
}

fn now_ms() -> f64 {
    use bevy::platform::time::Instant;
    thread_local! { static T0: Instant = Instant::now(); }
    T0.with(|t| t.elapsed().as_secs_f64() * 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_sizes() {
        assert_eq!(mips_for(64), 5);
        assert_eq!(mips_for(16), 3);
        assert_eq!(refl_base(64, 1) - refl_base(64, 0), 64 * 64 * 6);
        assert_eq!(region_items(64), 16 * 8 * 16 * 6 + (64 * 64 + 32 * 32 + 16 * 16 + 8 * 8 + 4 * 4) * 6);
        let v = VolumeInfo { center: Vec3::ZERO, half: Vec3::ONE, grid: UVec3::new(4, 2, 4), intensity: 1.0 };
        let t = tasks_for(&v, 64, 4);
        assert!(t[0].irr && !t.last().unwrap().irr);
    }

    #[test]
    fn hash_is_stable() {
        let mut h = Fnv::new();
        h.f(1.5);
        h.v3(Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(h.0, {
            let mut g = Fnv::new();
            g.f(1.5);
            g.v3(Vec3::new(1.0, 2.0, 3.0));
            g.0
        });
    }
}

/// Content stamp of the engine sources this crate was compiled from (`WE_ENGINE_REV`, set by `we build`;
/// reading it makes cargo recompile the crate when it changes, even in a target dir shared by several
/// checkouts — docs/decisions/0016-water-cost.md). `"unstamped"` = built by plain cargo.
pub const ENGINE_REV: &str = match option_env!("WE_ENGINE_REV") {
    Some(v) => v,
    None => "unstamped",
};
