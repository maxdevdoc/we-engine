//! `we-clusters-bevy`: GPU cluster LOD ("Nanite-lite") runtime for Bevy 0.20 on WebGPU.
//!
//! Per view, every frame: a compute pass tests every cluster of every visible instance
//! (`proj(lod) <= threshold < proj(parent)` + frustum culling of the cluster sphere, 32-bit atomics
//! only), writes a visible list and (default, "indexed" path) expands it into a compacted u32 index
//! buffer (`slot << 8 | local`) so one `drawIndexedIndirect` per batch (= one `.wecl` asset × all its
//! instances) gets GPU vertex reuse. Clusters go into Bevy's main view target and depth buffer, shaded
//! like Bevy's `StandardMaterial` (Burley + GGX, metallic-roughness, normal maps, emissive, ambient) by
//! the first directional light (with Bevy's cascaded shadow map), up to 8 point/spot lights (spot
//! shadow maps too) and the camera's `DistanceFog`; they also cast into Bevy's directional cascades and
//! spot shadow maps (own coarser cut per shadow view) and render into every extra 3D camera, mirrored
//! ones included (planar water reflections, at a coarser LOD). Textures are `.wetex` (KTX2 per GPU
//! format, see [`texture`]); `.wecl` v3 meshes carry their glTF materials. `.wecl` v2 impostor roots
//! are drawn as hashed-alpha billboards from the atlas textures next to the file (`.wetex` with prebuilt mips,
//! decision 0026; PNG atlases of older files get their mips on the CPU).
//!
//! ```ignore
//! app.add_plugins(WeClustersPlugin);
//! commands.spawn((ClusterMesh(asset_server.load("rock.wecl")), Transform::from_xyz(0., 0., 0.)));
//! app.insert_resource(ClusterSettings { threshold_px: 1.0, ..default() }); // the governor drives this
//! fn read(stats: Res<ClusterStats>) { stats.triangles_drawn; }
//! ```
//! Format: docs/formats/wecl.md. Design and numbers: docs/decisions/0005-cluster-runtime.md.

pub mod asset;
pub mod baked;
pub mod heightgrid;
mod render;
pub mod shadow_cache;
pub mod stream;
pub mod texture;
pub mod wecl_layout;

pub use asset::{WeclAsset, WeclHeader, WeclCard, WeclHeights, WeclImpostor, WeclLevel, WeclLoader, WeclMaterials, WeclPage, WeclSlot};
pub use baked::{BakedLight, BakedLightAsset, WegiLoader};
pub use stream::{ClusterStreaming, StreamStats};
pub use texture::WetexLoader;

/// The cluster shadow-map pass in each camera's `Core3d` schedule (after Bevy's shadow passes, before the
/// main pass). Order GPU stage markers or your own passes against it.
#[derive(bevy::ecs::schedule::SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ClusterShadowPass;

/// The clusters drawn after Bevy's opaque pass (hidden last frame, visible now). A pass that needs the finished opaque
/// picture or its depth comes after this one.
#[derive(bevy::ecs::schedule::SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ClusterLatePass;

use bevy::asset::AssetId;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageLoaderSettings, ImageSampler, ImageSamplerDescriptor};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use std::sync::{Arc, Mutex};

/// Never part of the cached (static) shadow maps: drawn on top of them every frame. For things that lie still for
/// long but get pushed, picked up or despawned (loose props): each such change of the static set would otherwise
/// redraw every cached shadow view with all its static casters.
#[derive(Component, Clone, Copy, Default, Debug)]
pub struct MovingCaster;

/// A cluster-LOD mesh instance. Many entities may share one asset; each is one GPU instance.
/// Needs `Transform` (uniform scale recommended: LOD error is scaled by the largest axis).
#[derive(Component, Clone, Debug)]
#[require(Transform, Visibility)]
pub struct ClusterMesh(pub Handle<WeclAsset>);

/// Per-instance material, `StandardMaterial`-like (glTF metallic-roughness): every value is a factor
/// multiplied by the matching texture (if any), the mesh's vertex colour and the instance tint.
///
/// Slot 0 (the whole mesh for single-material assets) takes the top-level fields; meshes with more
/// material slots (`we-cluster gen --kind tree`: 0 = bark, 1 = leaf cards; glTF meshes: one per
/// material) take [`ClusterMaterial::slots`] for slot 1, 2, … (missing ones reuse slot 0).
/// [`ClusterMaterial::asset`] = the materials stored in the `.wecl` (glTF / `--texgen`), with
/// `base_color` as a tint. Without any `ClusterMaterial` an asset with materials uses them, others are
/// grey. Instances with different textures, `double_sided` or alpha mask go to different draws.
#[derive(Component, Clone, Debug)]
pub struct ClusterMaterial {
    /// Slot 0 colour (linear factor × texture); with [`ClusterMaterial::asset`] a tint for every slot.
    pub base_color: Color,
    pub perceptual_roughness: f32,
    pub metallic: f32,
    /// Specular strength of dielectrics, Bevy semantics (0.5 = 4 % F0).
    pub reflectance: f32,
    /// Linear emitted radiance (like `StandardMaterial::emissive`).
    pub emissive: LinearRgba,
    /// `> 0`: alpha mask — fragments with base alpha below it are cut (leaf cards). 0 = opaque.
    pub alpha_cutoff: f32,
    /// Texture arrays (layer = material slot); `None` = factor only.
    pub textures: ClusterTextures,
    /// Texture coordinate multiplier (UV tiling); with [`ClusterMaterial::triplanar`]: tiles per metre.
    pub uv_scale: f32,
    /// Project textures from three world axes (rocks, cliffs: meshes without usable UVs). Costs 3× the
    /// texture samples; per batch.
    pub triplanar: bool,
    /// Leaf cards and other open geometry: no back-face culling, normal flipped on back faces.
    pub double_sided: bool,
    /// Per-instance brightness/hue jitter (0..1, hashed from the position): breaks up repeated instances.
    pub variation: f32,
    /// Material slots 1, 2, … of multi-material meshes.
    pub slots: Vec<ClusterSlot>,
    /// Take slots and textures from the `.wecl` (see [`ClusterMaterial::asset`]).
    pub from_asset: bool,
}

/// Factors of one extra material slot (see [`ClusterMaterial::slots`]).
#[derive(Clone, Debug)]
pub struct ClusterSlot {
    pub base_color: Color,
    pub perceptual_roughness: f32,
    pub metallic: f32,
    pub reflectance: f32,
    pub emissive: LinearRgba,
    pub alpha_cutoff: f32,
    pub uv_scale: f32,
}

impl Default for ClusterSlot {
    fn default() -> Self {
        ClusterSlot { base_color: Color::WHITE, perceptual_roughness: 0.5, metallic: 0.0, reflectance: 0.5, emissive: LinearRgba::BLACK, alpha_cutoff: 0.0, uv_scale: 1.0 }
    }
}

/// Material textures (`.wetex` from `we-cluster tex|texgen|build`, or any 2D / 2D-array `Image`):
/// base colour (sRGB, alpha = coverage), tangent-space normal map (glTF convention), ORM
/// (R occlusion, G roughness, B metallic: glTF metallicRoughness + occlusion), emissive (sRGB).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClusterTextures {
    pub base_color: Option<Handle<Image>>,
    pub normal: Option<Handle<Image>>,
    pub orm: Option<Handle<Image>>,
    pub emissive: Option<Handle<Image>>,
}

impl ClusterTextures {
    /// `<stem>.base.wetex`, `<stem>.normal.wetex`, `<stem>.orm.wetex` (what `we-cluster texgen --name <stem>` writes).
    pub fn load(server: &AssetServer, stem: &str) -> ClusterTextures {
        ClusterTextures {
            base_color: Some(server.load(format!("{stem}.base.wetex"))),
            normal: Some(server.load(format!("{stem}.normal.wetex"))),
            orm: Some(server.load(format!("{stem}.orm.wetex"))),
            emissive: None,
        }
    }
}

impl Default for ClusterMaterial {
    fn default() -> Self {
        ClusterMaterial {
            base_color: Color::WHITE,
            perceptual_roughness: 0.5,
            metallic: 0.0,
            reflectance: 0.5,
            emissive: LinearRgba::BLACK,
            alpha_cutoff: 0.0,
            textures: ClusterTextures::default(),
            uv_scale: 1.0,
            triplanar: false,
            double_sided: false,
            variation: 0.0,
            slots: vec![],
            from_asset: false,
        }
    }
}

impl ClusterMaterial {
    /// A flat colour (the v1 material).
    pub fn color(base_color: Color) -> Self {
        ClusterMaterial { base_color, ..default() }
    }
    /// The materials stored in the `.wecl` (`we-cluster build model.glb`, `gen --texgen …`); `base_color`
    /// tints them, `variation` jitters it per instance.
    pub fn asset() -> Self {
        ClusterMaterial { from_asset: true, ..default() }
    }
    /// Slot 0 as a [`ClusterSlot`].
    pub fn slot0(&self) -> ClusterSlot {
        ClusterSlot {
            base_color: self.base_color,
            perceptual_roughness: self.perceptual_roughness,
            metallic: self.metallic,
            reflectance: self.reflectance,
            emissive: self.emissive,
            alpha_cutoff: self.alpha_cutoff,
            uv_scale: self.uv_scale,
        }
    }
}

/// Textures of the `.wecl` material sections (main world): requested next to each loaded `.wecl` v3.
#[derive(Resource, Default)]
pub struct AssetMaterials {
    pub(crate) map: HashMap<AssetId<WeclAsset>, ClusterTextures>,
}

impl AssetMaterials {
    pub fn textures(&self, asset: AssetId<WeclAsset>) -> Option<&ClusterTextures> {
        self.map.get(&asset)
    }
}

/// Runtime knobs. `threshold_px` is the screen-space error budget (the future governor drives it).
#[derive(Resource, Clone, Debug)]
pub struct ClusterSettings {
    /// Draw a cluster when its own simplification error projects to ≤ this many pixels
    /// and its parent's error to more. 1 px ≈ visually lossless; 2–4 px for phones.
    pub threshold_px: f32,
    /// Frustum culling (per instance on the CPU, per cluster on the GPU).
    pub frustum_culling: bool,
    /// Tint each cluster with a hash color (debug view of the cut).
    pub debug_cluster_colors: bool,
    /// Visible-list capacity per batch and view (pairs of u32). Overflowing clusters are dropped
    /// and counted in [`ClusterStats::overflow`].
    pub max_visible_clusters_per_batch: u32,
    /// Off = draw nothing (A/B measurements).
    pub enabled: bool,
    /// Vertex reuse: compute expands the visible clusters into a compacted index buffer and each batch
    /// is one `drawIndexedIndirect` (default). Off = the v1 path: one 384-vertex `drawIndirect`
    /// instance per cluster, vertex shader runs 3× per triangle (kept for A/B).
    pub indexed: bool,
    /// Index buffer limit per batch and view, in triangles (the buffer grows on demand up to this;
    /// clusters past it are dropped and counted in [`ClusterStats::overflow`]).
    pub max_triangles_per_batch: u32,
    /// Draw far models as their cards (decision 0039) and `.wecl` v2 impostor roots as billboards; off = always meshes.
    pub impostors: bool,
    /// Cast into Bevy's directional (cascade) and spot shadow maps and sample them when shading.
    pub shadows: bool,
    /// Shadow views select their own cut with `threshold_px × shadow_threshold_scale`, LOD measured
    /// from the main camera (so the shadow cut is a coarser version of the visible one).
    pub shadow_threshold_scale: f32,
    /// Mirrored cameras (`Camera::invert_culling`: planar water reflections) select with
    /// `threshold_px × reflection_threshold_scale`; [`ClusterLodScale`] on a camera overrides it.
    pub reflection_threshold_scale: f32,
    /// Assets made only of foliage cards (grass tufts, ferns) whose world radius is below this many
    /// metres do not cast shadows (they cost shadow-map triangles and add little). 0 = all cast;
    /// `NotShadowCaster` on an instance always wins.
    pub foliage_shadow_radius: f32,
    /// Cached shadow maps (`shadow_cache.rs`): static casters are rendered into a per-view cache only when
    /// the cascade/spot matrix, the static set or the shadow LOD changes; moving instances (and Bevy meshes)
    /// are drawn on top every frame. The shadow-LOD camera's cascades become padded and stable for it.
    pub shadow_cache: bool,
    /// Extra size of the stable cascades (0.2 = 20 % larger box, 17 % coarser texels) that lets the
    /// camera move and turn inside a cascade before it is refit and its cache re-rendered.
    pub shadow_cache_pad: f32,
    /// A/B switches for cost hunting (page flag `?clusterdbg=N` in the facade): bit 0 one-tap shadows,
    /// bit 1 no material textures (neutral 1×1), bit 2 no in-shader tonemapping, bit 3 no anisotropic
    /// filtering, bit 4 Lambert-only shading, bit 5 stable cascades without the shadow cache.
    pub debug_flags: u32,
    /// Count which streamed levels are still in use (select.wgsl `keep`): set by the streamer when it is close to
    /// its GPU memory budget and needs to choose what to evict (one more atomic per refined cluster otherwise).
    pub stream_keep_feedback: bool,
    /// Occlusion culling of clusters in main views (decision 0028): clusters hidden in last frame's depth
    /// pyramid wait for this frame's pyramid (built after the early cluster draw and Bevy's opaque pass) and
    /// are drawn only if it does not hide them either. Exact (no cluster that changes a pixel is dropped);
    /// costs a pyramid build, a second small selection and one more render pass per view. Needs the indexed
    /// path and a perspective camera; mirrored and shadow views are never tested. `?hiz=0|1|auto` in the facade.
    pub occlusion_culling: OcclusionCulling,
}

/// See [`ClusterSettings::occlusion_culling`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OcclusionCulling {
    Off,
    On,
    /// On where it pays: only in views without MSAA (with it the extra render pass costs more than the culled
    /// triangles save, ADR 0028), and while fewer than [`OCCLUSION_MIN_TRIANGLES`] triangles a frame are culled
    /// (the passes cost more than that saves) they are skipped for [`OCCLUSION_SUSPEND_FRAMES`] frames, then probed
    /// again for a few frames. Every state draws the same picture.
    #[default]
    Auto,
}

/// `Auto`: culled triangles a frame (mean over the window) below which occlusion culling is suspended. Measured on
/// iPhone 11 (ADR 0028): the pyramid and the late pass cost about 1.3 ms a frame whatever they cull, culling pays
/// about 4 ms per million triangles, break-even near 350 K (27 K culled: +1.3 ms, 142 K: +0.85, 415 K: -0.3,
/// 473 K: -1.2).
pub const OCCLUSION_MIN_TRIANGLES: u64 = 350_000;
/// `Auto`: frames a suspension lasts before the next probe, the probe's length, and the measuring window while on.
pub const OCCLUSION_SUSPEND_FRAMES: u32 = 240;
pub const OCCLUSION_PROBE_FRAMES: u32 = 8;
pub const OCCLUSION_WINDOW_FRAMES: u32 = 90;
/// Frames ignored after (re)starting: the first pyramid, the deferred set converging, the readback lag.
const OCCLUSION_SETTLE_FRAMES: u32 = 6;

/// `Auto` has suspended occlusion culling (written by the main world, read by the render world's prepare).
pub(crate) static OCCLUSION_SUSPENDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[derive(Default)]
struct OcclusionAuto {
    suspended_for: u32,
    probing: bool,
    window: u32,
    culled: u64,
    frames: u32,
    last_readback: u64,
}

/// [`OcclusionCulling::Auto`]: suspend the occlusion passes while they cull too little to pay for themselves.
fn occlusion_auto(settings: Res<ClusterSettings>, stats: Res<ClusterStats>, mut st: Local<OcclusionAuto>) {
    use std::sync::atomic::Ordering::Relaxed;
    if settings.occlusion_culling != OcclusionCulling::Auto {
        OCCLUSION_SUSPENDED.store(false, Relaxed);
        *st = OcclusionAuto::default();
        return;
    }
    if st.suspended_for > 0 {
        st.suspended_for -= 1;
        if st.suspended_for == 0 {
            OCCLUSION_SUSPENDED.store(false, Relaxed);
            *st = OcclusionAuto { probing: true, last_readback: st.last_readback, ..default() };
        }
        return;
    }
    // only frames with fresh counters of a view that culls
    if stats.hiz_views == 0 || stats.readbacks == st.last_readback {
        return;
    }
    st.last_readback = stats.readbacks;
    st.window += 1;
    if st.window <= OCCLUSION_SETTLE_FRAMES {
        return;
    }
    st.culled += stats.occlusion_culled_triangles;
    st.frames += 1;
    let len = if st.probing { OCCLUSION_PROBE_FRAMES } else { OCCLUSION_WINDOW_FRAMES };
    if st.window >= OCCLUSION_SETTLE_FRAMES + len {
        let per_frame = st.culled / st.frames.max(1) as u64;
        let last_readback = st.last_readback;
        *st = OcclusionAuto { last_readback, window: OCCLUSION_SETTLE_FRAMES, ..default() };
        if per_frame < OCCLUSION_MIN_TRIANGLES {
            OCCLUSION_SUSPENDED.store(true, Relaxed);
            st.suspended_for = OCCLUSION_SUSPEND_FRAMES;
        }
    }
}

/// LOD threshold multiplier for one camera's cut (extra views: reflection probes, minimaps...).
/// `ClusterLodScale(2.0)` = half the triangles of the main view at the same distance.
#[derive(Component, Clone, Copy, Debug)]
pub struct ClusterLodScale(pub f32);

impl Default for ClusterSettings {
    fn default() -> Self {
        ClusterSettings {
            threshold_px: 1.0,
            frustum_culling: true,
            debug_cluster_colors: false,
            max_visible_clusters_per_batch: 1 << 20,
            enabled: true,
            indexed: true,
            max_triangles_per_batch: 4 << 20,
            impostors: true,
            shadows: true,
            shadow_threshold_scale: 4.0,
            reflection_threshold_scale: 3.0,
            foliage_shadow_radius: 1.5,
            shadow_cache: true,
            shadow_cache_pad: 0.2,
            debug_flags: 0,
            stream_keep_feedback: false,
            occlusion_culling: OcclusionCulling::Auto,
        }
    }
}

/// What the GPU did, read back asynchronously (lags the frame by 1–3 frames; never blocks).
#[derive(Resource, Clone, Debug, Default)]
pub struct ClusterStats {
    /// Number of completed GPU readbacks so far (0 = no data yet).
    pub readbacks: u64,
    /// Batches (asset × culling mode) drawn in the read-back frame, all views.
    pub batches: u32,
    /// Instances alive in the scene (main world, this frame) and their source triangles.
    pub instances: u32,
    pub source_triangles: u64,
    /// Instances passing the CPU frustum test (read-back frame, all views).
    pub instances_in_frustum: u32,
    /// Cluster tests run by the compute pass (instances in frustum × clusters per asset).
    pub clusters_tested: u64,
    /// Clusters selected and drawn in the main (camera) views (GPU counter).
    pub clusters_drawn: u64,
    /// Triangles in the drawn clusters, main views (GPU counter).
    pub triangles_drawn: u64,
    /// Stored vertices of the drawn clusters, main views: what the vertex shader runs with perfect
    /// reuse (indexed path). The non-indexed path runs it `3 × max_cluster_triangles` per cluster.
    pub vertices_drawn: u64,
    /// Impostor billboards drawn, main views.
    pub impostors_drawn: u64,
    /// Shadow views drawn into (directional cascades + spot lights) and their clusters/triangles.
    pub shadow_views: u32,
    /// Shadow views by cache use in the read-back frame: [direct (all casters drawn), rebuild (cache
    /// re-rendered), hit (cache blitted + dynamic casters only)].
    pub shadow_cache_views: [u32; 3],
    pub shadow_clusters_drawn: u64,
    pub shadow_triangles_drawn: u64,
    /// Triangles drawn by mirrored cameras (planar water reflections).
    pub reflection_triangles_drawn: u64,
    /// Clusters dropped because a visible list or index buffer was full (all views; a few frames
    /// after a jump in drawn triangles while the index buffer grows, else 0).
    pub overflow: u64,
    /// The indexed (vertex reuse) path was used.
    pub indexed: bool,
    /// GPU time of the selection compute pass and of the cluster draw pass (first view), ms.
    /// 0 when the device has no `timestamp-query` (Safari without the flag, some drivers).
    pub gpu_select_ms: f32,
    pub gpu_draw_ms: f32,
    /// Occlusion culling (main views, read-back frame): views using it; clusters of the cut inside the frustum
    /// (`tested`); those last frame's pyramid did not show as visible (`deferred` to the late pass); deferred
    /// ones this frame's pyramid let through and the late pass drew (`late`); the rest (`culled`) and their
    /// triangles.
    /// `hiz_views` is 0 while [`OcclusionCulling::Auto`] has it suspended.
    pub hiz_views: u32,
    pub occlusion_tested: u64,
    pub occlusion_deferred: u64,
    pub occlusion_late: u64,
    pub occlusion_culled: u64,
    pub occlusion_culled_triangles: u64,
    pub occlusion_late_triangles: u64,
    /// GPU time of the pyramid build (level 0 + mips) and of the late selection + late draw pass (first view), ms.
    pub gpu_hiz_ms: f32,
    pub gpu_late_ms: f32,
    /// CPU time of the last frame's cluster extraction (main -> render world copy, per-instance matrices) and
    /// prepare (per-view CPU frustum culling, uniform/instance uploads), ms. On wasm everything is one thread.
    pub cpu_extract_ms: f32,
    pub cpu_prepare_ms: f32,
    /// Streaming feedback of the read-back frame per asset, all views: [want, keep] = clusters of the finest
    /// resident level that need the next finer level, clusters refining into the finest level (ADR 0025).
    pub stream_feedback: HashMap<AssetId<WeclAsset>, [u32; 2]>,
}

/// Last frame's CPU times (µs) of extract/prepare, written by the render world.
pub(crate) static CPU_EXTRACT_US: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub(crate) static CPU_PREPARE_US: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Shared between the main and render worlds; the readback callback writes it.
#[derive(Resource, Clone, Default)]
pub(crate) struct SharedStats(pub Arc<Mutex<ClusterStats>>);

pub struct WeClustersPlugin;

impl Plugin for WeClustersPlugin {
    fn build(&self, app: &mut App) {
        let shared = SharedStats::default();
        app.init_asset::<WeclAsset>()
            .init_asset_loader::<WeclLoader>()
            .init_asset::<BakedLightAsset>()
            .init_asset_loader::<WegiLoader>()
            .init_asset::<WeclPage>()
            .init_asset_loader::<asset::WeclPageLoader>()
            .init_asset::<WeclHeights>()
            .init_asset_loader::<asset::WeclHeightsLoader>()
            .init_resource::<ClusterStreaming>()
            .init_resource::<StreamStats>()
            .init_resource::<stream::Streamer>()
            .add_systems(PostUpdate, stream::stream_update.after(load_asset_materials))
            .init_resource::<ClusterSettings>()
            .init_resource::<ClusterStats>()
            .init_resource::<ImpostorAtlases>()
            .init_resource::<AssetMaterials>()
            .insert_resource(shared.clone())
            .add_systems(PreUpdate, (publish_stats, occlusion_auto).chain())
            .init_resource::<shadow_cache::StableCascades>()
            .add_systems(PostUpdate, ((load_impostor_atlases, build_atlas_mips).chain(), load_asset_materials, depth_readable))
            .add_systems(
                PostUpdate,
                shadow_cache::stabilize_cascades
                    .after(bevy::light::cascade::build_directional_light_cascades)
                    .in_set(bevy::light::SimulationLightSystems::UpdateDirectionalLightCascades),
            );
        render::build(app, shared);
    }

    fn finish(&self, app: &mut App) {
        // After the renderer exists: the loader needs the device's compressed formats.
        app.init_asset_loader::<WetexLoader>();
    }
}

/// Occlusion culling reads the camera's depth buffer in a shader (the pyramid's level 0).
fn depth_readable(settings: Res<ClusterSettings>, mut cams: Query<&mut Camera3d>) {
    use bevy::render::render_resource::TextureUsages;
    if settings.occlusion_culling == OcclusionCulling::Off || !settings.indexed {
        return;
    }
    for mut c in &mut cams {
        let usage = TextureUsages::from_bits_retain(c.depth_texture_usages.0);
        if !usage.contains(TextureUsages::TEXTURE_BINDING) {
            c.depth_texture_usages = (usage | TextureUsages::TEXTURE_BINDING).into();
        }
    }
}

fn load_asset_materials(mut out: ResMut<AssetMaterials>, assets: Res<Assets<WeclAsset>>, server: Res<AssetServer>) {
    for (id, a) in assets.iter() {
        let Some(m) = &a.materials else { continue };
        if out.map.contains_key(&id) {
            continue;
        }
        let Some(path) = server.get_path(id) else { continue };
        let load = |k: usize| -> Option<Handle<Image>> {
            let name = &m.textures[k];
            if name.is_empty() {
                return None;
            }
            path.resolve_embed_str(name).ok().map(|p| server.load(p))
        };
        out.map.insert(id, ClusterTextures { base_color: load(0), normal: load(1), orm: load(2), emissive: load(3) });
    }
}

fn publish_stats(
    shared: Res<SharedStats>,
    mut stats: ResMut<ClusterStats>,
    q: Query<&ClusterMesh>,
    assets: Res<Assets<WeclAsset>>,
) {
    let gpu = shared.0.lock().map(|s| s.clone()).unwrap_or_default();
    let (mut n, mut src) = (0u32, 0u64);
    for m in &q {
        n += 1;
        if let Some(a) = assets.get(&m.0) {
            src += a.header.source_triangles as u64;
        }
    }
    use std::sync::atomic::Ordering::Relaxed;
    *stats = ClusterStats {
        instances: n,
        source_triangles: src,
        cpu_extract_ms: CPU_EXTRACT_US.load(Relaxed) as f32 / 1000.0,
        cpu_prepare_ms: CPU_PREPARE_US.load(Relaxed) as f32 / 1000.0,
        ..gpu
    };
}

/// Impostor atlases of the loaded `.wecl` v2 assets (main world): requested next to the `.wecl`. `.wetex` atlases
/// (decision 0026) come with their box-filtered mips and stream like other textures (low variant first, the full one
/// after scene-ready); PNG atlases (files made before) get box-filtered mips on the CPU once loaded (hashed alpha
/// test needs averaged coverage).
#[derive(Resource, Default)]
pub struct ImpostorAtlases {
    pub(crate) map: HashMap<AssetId<WeclAsset>, Atlas>,
}

pub(crate) struct Atlas {
    pub albedo: Handle<Image>,
    pub normal: Handle<Image>,
    /// Mips built for (albedo, normal); the atlas is used once both are.
    pub mipped: [bool; 2],
    pub tile: u32,
}

impl ImpostorAtlases {
    /// Image asset ids of the atlas of `asset`, once it is ready to sample.
    pub fn ready(&self, asset: AssetId<WeclAsset>) -> Option<(AssetId<Image>, AssetId<Image>)> {
        self.map.get(&asset).filter(|a| a.mipped == [true, true]).map(|a| (a.albedo.id(), a.normal.id()))
    }

    /// The atlas of `asset` is on its way (not ready, not failed).
    pub(crate) fn is_loading(&self, asset: AssetId<WeclAsset>, server: &AssetServer) -> bool {
        let failed = |h: &Handle<Image>| matches!(server.get_load_state(h.id()), Some(bevy::asset::LoadState::Failed(_)));
        self.map.get(&asset).is_some_and(|a| a.mipped != [true, true] && !failed(&a.albedo) && !failed(&a.normal))
    }

    /// Atlases requested but not ready to sample yet (loading or CPU mips pending; failed loads don't count).
    /// The facade's scene-ready waits for 0: decoding, mipping and uploading a PNG atlas cost a 105-153 ms frame
    /// on iPhone 11 when it happened after scene-ready (decision 0021). A `.wetex` atlas is ready with its low
    /// variant (a few KB); its full one is swapped in later by the streamer with no CPU work (decision 0026).
    pub fn pending(&self, server: &AssetServer) -> usize {
        let failed = |h: &Handle<Image>| matches!(server.get_load_state(h.id()), Some(bevy::asset::LoadState::Failed(_)));
        self.map.values().filter(|a| a.mipped != [true, true] && !failed(&a.albedo) && !failed(&a.normal)).count()
    }
}

fn load_impostor_atlases(mut atlases: ResMut<ImpostorAtlases>, assets: Res<Assets<WeclAsset>>, server: Res<AssetServer>) {
    for (id, a) in assets.iter() {
        let Some(imp) = &a.impostor else { continue };
        if atlases.map.contains_key(&id) {
            continue;
        }
        let Some(path) = server.get_path(id) else { continue };
        let load = |name: &str| -> Option<Handle<Image>> {
            let p = path.resolve_embed_str(name).ok()?;
            if name.ends_with(".wetex") {
                // KTX2 with prebuilt mips; the manifest says `sampler clamp`
                return Some(server.load::<Image>(p));
            }
            Some(
                server
                    .load_builder()
                    .with_settings(|s: &mut ImageLoaderSettings| {
                        s.is_srgb = false;
                        s.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
                            address_mode_u: ImageAddressMode::ClampToEdge,
                            address_mode_v: ImageAddressMode::ClampToEdge,
                            mag_filter: ImageFilterMode::Linear,
                            min_filter: ImageFilterMode::Linear,
                            mipmap_filter: ImageFilterMode::Linear,
                            ..default()
                        });
                    })
                    .load(p),
            )
        };
        let (Some(albedo), Some(normal)) = (load(&imp.albedo_name), load(&imp.normal_name)) else {
            warn!("we-clusters: bad impostor atlas names in {path}");
            continue;
        };
        atlases.map.insert(id, Atlas { albedo, normal, mipped: [false, false], tile: imp.tile });
    }
}

/// At most one atlas image per frame (each is a CPU box filter over a large RGBA8 image, then its upload):
/// spread over frames behind the loading veil instead of one long frame.
fn build_atlas_mips(mut atlases: ResMut<ImpostorAtlases>, mut images: ResMut<Assets<Image>>) {
    for a in atlases.map.values_mut() {
        for (k, h) in [a.albedo.clone(), a.normal.clone()].iter().enumerate() {
            if a.mipped[k] {
                continue;
            }
            let Some(img) = images.get(h).filter(|i| i.data.is_some()) else { continue };
            if img.texture_descriptor.mip_level_count > 1 {
                // came with its mips (`.wetex`): nothing to do, and no `get_mut` (that would re-upload it)
                a.mipped[k] = true;
                continue;
            }
            if let Some(mut img) = images.get_mut(h) {
                add_box_mips(&mut img, a.tile);
            }
            a.mipped[k] = true;
            return;
        }
    }
}

/// Appends 2×2 box-filtered mips to an RGBA8 image, down to 1 texel per atlas frame (so a frame
/// never bleeds into its neighbour: frames are `tile`-aligned and `tile` is a power of two).
fn add_box_mips(img: &mut Image, tile: u32) {
    use bevy::render::render_resource::TextureFormat;
    let d = &img.texture_descriptor;
    if d.mip_level_count > 1 || d.size.depth_or_array_layers != 1 {
        return;
    }
    if !matches!(d.format, TextureFormat::Rgba8Unorm | TextureFormat::Rgba8UnormSrgb) {
        return;
    }
    let (mut w, mut h) = (d.size.width as usize, d.size.height as usize);
    let Some(data) = img.data.as_mut() else { return };
    let mut levels = 1u32;
    let mut prev_start = 0usize;
    let mut t = tile.max(1);
    while t > 1 && w % 2 == 0 && h % 2 == 0 {
        let (nw, nh) = (w / 2, h / 2);
        let mut next = vec![0u8; nw * nh * 4];
        for y in 0..nh {
            for x in 0..nw {
                for c in 0..4 {
                    let at = |xx: usize, yy: usize| data[prev_start + (yy * w + xx) * 4 + c] as u32;
                    let s = at(2 * x, 2 * y) + at(2 * x + 1, 2 * y) + at(2 * x, 2 * y + 1) + at(2 * x + 1, 2 * y + 1);
                    next[(y * nw + x) * 4 + c] = ((s + 2) / 4) as u8;
                }
            }
        }
        prev_start = data.len();
        data.extend_from_slice(&next);
        w = nw;
        h = nh;
        t /= 2;
        levels += 1;
    }
    img.texture_descriptor.mip_level_count = levels;
}

/// Content stamp of the engine sources this crate was compiled from (`WE_ENGINE_REV`, set by `we build`;
/// reading it makes cargo recompile the crate when it changes, even in a target dir shared by several
/// checkouts — docs/decisions/0016-water-cost.md). `"unstamped"` = built by plain cargo.
pub const ENGINE_REV: &str = match option_env!("WE_ENGINE_REV") {
    Some(v) => v,
    None => "unstamped",
};
