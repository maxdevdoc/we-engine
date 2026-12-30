//! Render-world side: GPU assets, per-view buffers, compute selection, indirect draws, shadows, stats.
//!
//! Frame flow (render world):
//! - `ExtractSchedule`: instances (grouped into batches by asset × double-sided), settings, ambient,
//!   ready impostor atlases.
//! - `Render/PrepareResources`: lazily create pipelines; collect the views — cameras (main) and, with
//!   shadows on, Bevy's directional cascade views (`ViewLightEntities`), spot shadow views
//!   (`ShadowView` + `LightEntity::Spot`) and the six cube-face views of shadowed point lights
//!   (`LightEntity::Point`); per view and batch: CPU frustum test per instance, upload
//!   instance/view/batch uniforms, reset indirect args, size buffers, build bind groups; per camera the
//!   lights uniform (cascades, point/spot lights, Bevy's directional/spot and point shadow textures).
//! - `Core3d`:
//!   * `cluster_shadow_pass` (after Bevy's shadow passes, before `MainPass`): for each shadow view of
//!     this camera (or the spot / point-face view whose root schedule is running): compute select → finalize →
//!     expand, then a depth-only pass on Bevy's shadow attachment (loads what Bevy drew; clears it if
//!     Bevy drew nothing);
//!   * `MainPass`, before the opaque pass: compute select → finalize → expand, then a render pass on
//!     Bevy's view target + depth: one `drawIndexedIndirect` (or `drawIndirect`, v1 path) per batch +
//!     one `drawIndirect` of impostor billboards per batch with an atlas; copy the args to the readback.
//! - `Render/Cleanup`: `map_async` the readback buffer; the callback publishes [`ClusterStats`] and
//!   the index-buffer demand per (view, batch) that `prepare` grows the buffers to.

use crate::asset::{SLOT_FLAG_DOUBLE_SIDED, SLOT_FLAG_TRIPLANAR, WeclAsset, WeclImpostor};
use crate::{AssetMaterials, ClusterLodScale, ClusterMaterial, ClusterMesh, ClusterSettings, ClusterSlot, ClusterStats, ClusterTextures, ImpostorAtlases, SharedStats};
use bevy::light::{NotShadowCaster, NotShadowReceiver, ShadowFilteringMethod};
use bevy::asset::{AssetId, RenderAssetUsages};
use bevy::camera::{MainPassResolutionOverride, Viewport};
use bevy::core_pipeline::core_3d::{CORE_3D_DEPTH_FORMAT, main_opaque_pass_3d, main_transparent_pass_3d};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping, TonemappingLuts};
use bevy::render::texture::FallbackImage;
use bevy::core_pipeline::{Core3d, Core3dSystems};
use bevy::ecs::system::{SystemParamItem, lifetimeless::SRes};
use bevy::light::GlobalAmbientLight;
use bevy::pbr::{
    DistanceFog, EARLY_SHADOW_PASS, ExtractedDirectionalLight, ExtractedPointLight, FogFalloff, GlobalClusterableObjectMeta, LATE_SHADOW_PASS, LightEntity,
    ShadowView, ViewLightEntities, ViewShadowBindings, per_view_shadow_pass, shared_shadow_pass,
};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::camera::ExtractedCamera;
use bevy::render::render_asset::{PrepareAssetError, RenderAsset, RenderAssetPlugin, RenderAssets, prepare_assets};
use bevy::render::render_phase::TrackedRenderPass;
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery};
use bevy::render::texture::GpuImage;
use bevy::render::view::{ExtractedView, Msaa, RetainedViewEntity, ViewDepthStencilTexture, ViewTarget};
use bevy::render::{Extract, ExtractSchedule, Render, RenderApp, RenderSystems};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const SELECT_WGSL: &str = concat!(include_str!("shaders/common.wgsl"), include_str!("shaders/select.wgsl"));
const EXPAND_WGSL: &str = include_str!("shaders/expand.wgsl");
const DRAW_WGSL: &str = concat!(include_str!("shaders/common.wgsl"), include_str!("shaders/draw.wgsl"));

/// The draw shader for views that do not tonemap with the LUT (`post.x != 1`: HDR cameras, tonemapped by Bevy's
/// own pass, and `Tonemapping::None` cameras such as the mirror and water ones): no LUT fetch. A fetch behind a
/// runtime branch still makes the 3D texture a *used* texture type of the fragment stage, and on WebKit every
/// used texture type adds 0.3-0.4 s to the cold compile of each pipeline (ADR 0027, 0030;
/// `tests/pipeline_cost.rs` in we-compat lists them). Keyed by "uses the LUT", not by the target format: a scene
/// with an HDR main camera and LDR reflection cameras then compiles one text, not two.
fn draw_wgsl_nolut(src: &str) -> String {
    const FETCH: &str = "c = textureSampleLevel(tonemap_lut, tonemap_sampler, clamp(uv, vec3<f32>(0.0), vec3<f32>(1.0)), 0.0).rgb;";
    assert!(src.contains(FETCH), "draw.wgsl: the tonemapping LUT fetch changed");
    src.replacen(FETCH, "c = uv;", 1)
}

fn draw_wgsl_triplanar() -> String {
    DRAW_WGSL.replacen("const TRIPLANAR: bool = false;", "const TRIPLANAR: bool = true;", 1)
}
/// Shadow cache → Bevy's shadow map layer: a full-screen triangle writing the cached depth.
const CACHE_BLIT_WGSL: &str = r#"
@group(0) @binding(0) var cache_depth: texture_depth_2d;
@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}
@fragment
fn fs(@builtin(position) p: vec4<f32>) -> @builtin(frag_depth) f32 {
    return textureLoad(cache_depth, vec2<i32>(p.xy), 0);
}
"#;

/// Depth pyramid build (occlusion culling): single-sample and multisampled depth variants.
const HIZ_WGSL: &str = include_str!("shaders/hiz.wgsl");
fn hiz_wgsl(multisampled: bool) -> String {
    if !multisampled {
        return HIZ_WGSL.to_string();
    }
    let (a, b) = (HIZ_WGSL.find("//#DEPTH_PIXEL").expect("marker"), HIZ_WGSL.find("//#END").expect("marker"));
    let ms = "fn depth_pixel(p: vec2<i32>) -> f32 {
    var d = 1.0;
    let n = i32(textureNumSamples(depth_tex));
    for (var s = 0; s < n; s = s + 1) {
        d = min(d, textureLoad(depth_tex, p, s));
    }
    return d;
}
";
    format!("{}{}{}", &HIZ_WGSL[..a], ms, &HIZ_WGSL[b..]).replacen("var depth_tex: texture_depth_2d;", "var depth_tex: texture_depth_multisampled_2d;", 1)
}

const VIEW_BYTES: u64 = 528;
const BATCH_BYTES: u64 = 160;
/// One material slot record (`MaterialSlot` in common.wgsl).
const MATERIAL_BYTES: u64 = 64;
const INSTANCE_BYTES: u64 = 160;
/// Indirect args + counters per (view, batch), see `Args` in select.wgsl.
const ARGS_BYTES: u64 = 160;
/// Occlusion culling, late pass: its drawIndexedIndirect and the `select_late` dispatch (copied to `late_args`).
const ARGS_DRAW_LATE: u64 = 112;
const ARGS_DISPATCH_LATE: u64 = 144;
/// Largest pyramid level 0 side and candidate list per (view, batch).
const HIZ_MAX_SIDE: u32 = 512;
const MAX_CANDIDATES: u64 = 1 << 18;
const ARGS_DRAW_INDEXED: u64 = 0;
const ARGS_DISPATCH_EXPAND: u64 = 20;
const ARGS_DRAW: u64 = 32;
const ARGS_DRAW_IMPOSTORS: u64 = 48;
const MAX_CASCADES: usize = 4;
const MAX_POINT_LIGHTS: usize = 8;
const LIGHTS_BYTES: u64 = 32 + 64 + MAX_CASCADES as u64 * 80 + MAX_POINT_LIGHTS as u64 * 128;
const WORKGROUP: u32 = 64;
const READBACK_RING: usize = 3;
/// Readback layout: 8 × u64 GPU timestamps (select begin/end, draw begin/end; occlusion culling: pyramid build
/// begin/end, late select begin .. late draw end), then one args slot per batch.
const TS_BYTES: u64 = 64;
/// Smallest index buffer per (view, batch), in u32 indices (= 64 K triangles, 768 KB).
const MIN_INDICES: u64 = 3 << 16;

pub(crate) fn build(app: &mut App, shared: SharedStats) {
    app.add_plugins(RenderAssetPlugin::<GpuWecl>::default());
    let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
        return;
    };
    render_app
        .insert_resource(shared)
        .init_resource::<Extracted>()
        .init_resource::<ClusterGpu>()
        .add_systems(ExtractSchedule, extract_clusters)
        .add_systems(
            Render,
            (
                prepare_clusters.in_set(RenderSystems::PrepareResources).after(prepare_assets::<GpuWecl>),
                map_readback.in_set(RenderSystems::Cleanup),
            ),
        )
        .add_systems(
            Core3d,
            (
                cluster_shadow_cache_pass
                    .after(we_quality::gpu_timing::GpuMarkSystems::Begin)
                    .before(per_view_shadow_pass::<EARLY_SHADOW_PASS>)
                    .before(shared_shadow_pass::<EARLY_SHADOW_PASS>),
                cluster_shadow_pass
                    .in_set(crate::ClusterShadowPass)
                    .before(we_quality::gpu_timing::GpuMarkSystems::AfterShadows)
                    .after(per_view_shadow_pass::<LATE_SHADOW_PASS>)
                    .after(shared_shadow_pass::<LATE_SHADOW_PASS>)
                    .before(Core3dSystems::MainPass),
                (cluster_select_pass, cluster_draw_pass).chain().in_set(Core3dSystems::MainPass).before(main_opaque_pass_3d),
                cluster_late_pass.in_set(crate::ClusterLatePass).in_set(Core3dSystems::MainPass).after(main_opaque_pass_3d).before(main_transparent_pass_3d),
            ),
        );
}

// ---------------------------------------------------------------- GPU asset

/// The `.wecl` sections in storage buffers, uploaded as-is.
pub(crate) struct GpuWecl {
    clusters: Buffer,
    /// Vertex section, then (v3) the attribute section at word `attr_first`.
    vertices: Buffer,
    indices: Buffer,
    cluster_count: u32,
    /// Resident stored vertices (the attribute words start after them).
    vertex_count: u32,
    index_bytes: u32,
    max_cluster_triangles: u32,
    pos_origin: Vec3,
    pos_step: Vec3,
    uv_origin: Vec2,
    uv_step: Vec2,
    attr_first: Option<u32>,
    impostor: Option<WeclImpostor>,
    impostor_slot: u32,
    /// First word of the card outline in `vertices`.
    outline_first: u32,
    /// Level number of the finest resident level (streaming: its clusters are leaves, select.wgsl).
    finest_level: u32,
    /// More levels resident than the base: the finest one may be evicted.
    evictable: bool,
}

/// Bytes written to the GPU by cluster asset uploads and the µs spent, since the streamer last read them.
pub(crate) static UPLOAD_BYTES: AtomicU64 = AtomicU64::new(0);
pub(crate) static UPLOAD_US: AtomicU64 = AtomicU64::new(0);

/// Storage bindings must be non-empty and 4-byte multiples.
fn storage_size(n: u64) -> u64 {
    n.max(16).next_multiple_of(4)
}

impl RenderAsset for GpuWecl {
    type SourceAsset = WeclAsset;
    type Param = (SRes<RenderDevice>, SRes<RenderQueue>);

    fn asset_usage(_: &WeclAsset) -> RenderAssetUsages {
        RenderAssetUsages::default()
    }

    fn byte_len(a: &WeclAsset) -> Option<usize> {
        Some(a.bytes.len())
    }

    /// A streamed asset changes by one level at a time (a page merged in or the finest level evicted): the
    /// resident data is a prefix of every section, so the new buffers take the common prefix from the old ones
    /// with a GPU copy and only the new level's bytes are written from the CPU (ADR 0025).
    fn prepare_asset(
        a: WeclAsset,
        _id: AssetId<WeclAsset>,
        (device, queue): &mut SystemParamItem<Self::Param>,
        prev: Option<&Self>,
    ) -> Result<Self, PrepareAssetError<WeclAsset>> {
        let t0 = bevy::platform::time::Instant::now();
        let h = &a.header;
        let usage = BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC;
        let mk = |label: &str, size: u64| device.create_buffer(&BufferDescriptor { label: Some(label), size: storage_size(size), usage, mapped_at_creation: false });
        let (nc, nv, ni) = (h.cluster_count as u64, h.vertex_count as u64, h.index_bytes as u64);
        let has_attrs = h.attrs_offset != 0;
        // vertices, their attributes, then the outline of the model card
        let outline_at = nv * 12 + if has_attrs { nv * 4 } else { 0 };
        let outline: &[u32] = a.impostor.as_ref().and_then(|i| i.card.as_ref()).map_or(&[], |c| &c.outline);
        let vbytes = outline_at + outline.len() as u64 * 4;
        let clusters = mk("wecl_clusters", nc * 80);
        let vertices = mk("wecl_vertices", vbytes);
        let indices = mk("wecl_indices", ni);
        // Common prefix with the previous resident set (same asset id, one level more or less).
        let (pc, pv, pi) = match prev {
            Some(p) if p.attr_first.is_some() == has_attrs => ((p.cluster_count as u64).min(nc), (p.vertex_count as u64).min(nv), (p.index_bytes as u64).min(ni)),
            _ => (0, 0, 0),
        };
        let mut written = 0u64;
        let mut write = |buf: &Buffer, at: u64, data: &[u8]| {
            if !data.is_empty() {
                let mut v = data.to_vec();
                v.resize(v.len().next_multiple_of(4), 0);
                queue.write_buffer(buf, at, &v);
                written += v.len() as u64;
            }
        };
        let sec = |off: u32, from: u64, to: u64| &a.bytes[off as usize + from as usize..off as usize + to as usize];
        write(&clusters, pc * 80, sec(h.clusters_offset, pc * 80, nc * 80));
        write(&vertices, pv * 12, sec(h.vertices_offset, pv * 12, nv * 12));
        if has_attrs {
            write(&vertices, nv * 12 + pv * 4, sec(h.attrs_offset, pv * 4, nv * 4));
        }
        write(&vertices, outline_at, &outline.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>());
        // index sections are 4-byte multiples per level; the common prefix is too
        let pi = pi & !3;
        write(&indices, pi, sec(h.indices_offset, pi, ni));
        if let Some(p) = prev
            && (pc > 0 || pv > 0 || pi > 0)
        {
            let mut enc = device.create_command_encoder(&CommandEncoderDescriptor { label: Some("wecl_stream_copy") });
            if pc > 0 {
                enc.copy_buffer_to_buffer(&p.clusters, 0, &clusters, 0, pc * 80);
            }
            if pv > 0 {
                enc.copy_buffer_to_buffer(&p.vertices, 0, &vertices, 0, pv * 12);
                if has_attrs {
                    enc.copy_buffer_to_buffer(&p.vertices, p.vertex_count as u64 * 12, &vertices, nv * 12, pv * 4);
                }
            }
            if pi > 0 {
                enc.copy_buffer_to_buffer(&p.indices, 0, &indices, 0, pi);
            }
            queue.submit([enc.finish()]);
        }
        UPLOAD_BYTES.fetch_add(written, Ordering::Relaxed);
        UPLOAD_US.fetch_add(t0.elapsed().as_micros() as u64, Ordering::Relaxed);
        Ok(GpuWecl {
            clusters,
            vertices,
            indices,
            cluster_count: h.cluster_count,
            vertex_count: h.vertex_count,
            index_bytes: h.index_bytes,
            max_cluster_triangles: h.max_cluster_triangles,
            pos_origin: h.pos_origin,
            pos_step: h.pos_step,
            uv_origin: h.uv_origin,
            uv_step: h.uv_step,
            attr_first: has_attrs.then_some((nv * 3) as u32),
            impostor: a.impostor.clone(),
            impostor_slot: a.impostor_slot,
            outline_first: (outline_at / 4) as u32,
            finest_level: if a.is_complete() { 0 } else { a.finest_level() },
            evictable: a.resident_levels() > a.base_levels(),
        })
    }
}

// ---------------------------------------------------------------- extraction

#[derive(Clone)]
struct InstanceCpu {
    world_from_mesh: Mat4,
    /// Inverse, computed once per frame at extraction (the instance buffer of every view needs it).
    mesh_from_world: Mat4,
    /// Per-instance tint (variation; × every slot's base colour).
    color: Vec4,
    max_scale: f32,
    /// World-space bounding sphere (for the CPU frustum test).
    sphere: Vec4,
    /// First slot record in the frame's material buffer and slot count.
    mat_base: u32,
    mat_count: u32,
    receives_shadows: bool,
    /// `CARD_*` bits: may turn into its card, and how the card takes its colour.
    card: u32,
    casts_shadows: bool,
    /// Moved within the last [`DYNAMIC_FRAMES`] frames: drawn into shadow maps every frame, never cached.
    dynamic: bool,
}

/// An instance whose transform changed this many frames ago is static again (cached shadow casters).
const DYNAMIC_FRAMES: u64 = 30;

/// What splits instances of one asset into separate draws: textures (bind group), back-face culling,
/// alpha mask (fragment discard) and triplanar mapping (shader variant).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct BatchKey {
    asset: AssetId<WeclAsset>,
    double_sided: bool,
    masked: bool,
    triplanar: bool,
    textures: [Option<AssetId<Image>>; 4],
}

#[derive(Resource, Default)]
struct Extracted {
    batches: Vec<(BatchKey, Vec<InstanceCpu>)>,
    /// Material slot records of this frame (deduplicated), `MATERIAL_BYTES` each.
    materials: Vec<[Vec4; 4]>,
    settings: ClusterSettings,
    ambient: Vec3, // color * brightness
    /// Baked indirect light: the shader's four vectors (w of the first = strength before exposure), grid, cubemap.
    baked: Option<([Vec4; 4], AssetId<Image>, AssetId<Image>)>,
    atlases: HashMap<AssetId<WeclAsset>, (AssetId<Image>, AssetId<Image>)>,
    /// Assets whose atlas is still loading: their far instances wait for the card. Drawn as meshes meanwhile, a
    /// forest would size the index buffers for a load no later frame has (iPhone 11: +60 MB peak).
    atlases_loading: Vec<AssetId<WeclAsset>>,
    /// `ClusterLodScale` of cameras, by render entity.
    lod_scales: HashMap<Entity, f32>,
    /// Extraction counter and the frame each instance last moved (dynamic shadow casters).
    frame: u64,
    moved: HashMap<Entity, u64>,
    /// Identity of the static shadow casters (entities × batches): a change invalidates cached shadow maps.
    static_hash: u64,
}

/// Stores the elapsed µs into its atomic when dropped (covers early returns).
struct CpuTimer(bevy::platform::time::Instant, &'static std::sync::atomic::AtomicU32);
impl Drop for CpuTimer {
    fn drop(&mut self) {
        self.1.store(self.0.elapsed().as_micros().min(u32::MAX as u128) as u32, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Instance flag bits (the shader reads the tint ones) (bit 0: receives shadows).
const CARD_ALLOWED: u32 = 8;
/// The instance has its own `ClusterMaterial`: tint the picture with it ...
const CARD_TINT: u32 = 2;
/// ... instead of the colours baked from the asset's materials.
const CARD_PLAIN: u32 = 4;
/// A solid model with a texture set by the game: the picture knows only its average colour, so it waits until the
/// texture is that small on the screen too.
const CARD_LATE: u32 = 16;

/// Card bits of an instance. `own`: it wears the asset's materials.
fn card_flags(a: &WeclAsset, own: bool, textured: bool) -> u32 {
    let Some(c) = a.impostor.as_ref().and_then(|i| i.card.as_ref()) else { return 0 };
    if own {
        return CARD_ALLOWED;
    }
    let plain = if a.materials.is_some() { CARD_PLAIN } else { 0 };
    CARD_ALLOWED | CARD_TINT | plain | if textured && c.px_limit > 0.0 { CARD_LATE } else { 0 }
}

/// How a view judges cards: LOD camera, pixel threshold, and where the picture is seen from (the camera, or the light
/// of a shadow view; w = 0: a direction).
#[derive(Clone, Copy, Default)]
struct CardView {
    eye: Vec3,
    /// Pixels per unit of `error / distance`.
    px: f32,
    znear: f32,
    threshold: f32,
    viewer: Vec4,
}

impl CardView {
    fn new(lod: &LodParams, threshold: f32, viewer: Vec4) -> CardView {
        CardView { eye: lod.eye, px: lod.proj_scale * 0.5 * lod.viewport_h, znear: lod.znear, threshold: threshold.max(0.01), viewer }
    }
}

/// Is the picture of this instance good enough in this view? There are none from below the model's horizon.
fn card_active(i: &InstanceCpu, imp: &WeclImpostor, c: &crate::WeclCard, v: &CardView) -> bool {
    if i.card & CARD_ALLOWED == 0 {
        return false;
    }
    let limit = if c.px_limit > 0.0 { v.threshold.min(c.px_limit * if i.card & CARD_LATE != 0 { 1.0 / 3.0 } else { 1.0 }) } else { v.threshold };
    let eye = i.mesh_from_world.transform_point3(v.eye);
    let distance = (eye.distance(imp.centre) - imp.radius).max(v.znear);
    if c.error / distance * v.px > limit {
        return false;
    }
    let d = if v.viewer.w > 0.5 { i.mesh_from_world.transform_point3(v.viewer.truncate()) - imp.centre } else { i.mesh_from_world.transform_vector3(v.viewer.truncate()) };
    d.y > -0.2 * d.length()
}

fn slot_record(s: &ClusterSlot, normal_scale: f32, occlusion: f32, flags: u32) -> [Vec4; 4] {
    [
        s.base_color.to_linear().to_vec4(),
        Vec4::new(s.emissive.red, s.emissive.green, s.emissive.blue, s.alpha_cutoff.max(0.0)),
        Vec4::new(s.perceptual_roughness, s.metallic, s.reflectance, normal_scale),
        Vec4::new(occlusion, s.uv_scale, f32::from_bits(flags), 0.0),
    ]
}

/// The grey material of instances without `ClusterMaterial` on assets without a material section.
fn default_slot() -> ClusterSlot {
    ClusterSlot { base_color: Color::srgb(0.6, 0.6, 0.6), ..default() }
}

fn variation_tint(pos: Vec3, amount: f32) -> Vec4 {
    if amount <= 0.0 {
        return Vec4::ONE;
    }
    let h = |k: f32| ((pos.x * 12.9898 + pos.z * 78.233 + k * 37.719).sin() * 43758.547).fract().abs();
    let v = 1.0 + amount * (h(1.0) - 0.5) * 0.8;
    let hue = amount * (h(2.0) - 0.5) * 0.25;
    Vec4::new(v * (1.0 + hue), v, v * (1.0 - hue), 1.0)
}

#[allow(clippy::type_complexity)]
fn extract_clusters(
    mut ex: ResMut<Extracted>,
    q: Extract<
        Query<(
            Entity,
            &ClusterMesh,
            Ref<GlobalTransform>,
            &InheritedVisibility,
            Option<&ClusterMaterial>,
            Has<NotShadowCaster>,
            Has<crate::MovingCaster>,
            Has<NotShadowReceiver>,
        )>,
    >,
    assets: Extract<Res<Assets<WeclAsset>>>,
    settings: Extract<Res<ClusterSettings>>,
    ambient: Extract<Option<Res<GlobalAmbientLight>>>,
    baked: Extract<(Option<Res<crate::BakedLight>>, Res<Assets<crate::BakedLightAsset>>)>,
    (atlases, server): (Extract<Res<ImpostorAtlases>>, Extract<Res<AssetServer>>),
    asset_mats: Extract<Res<AssetMaterials>>,
    lod_scales: Extract<Query<(&bevy::render::sync_world::RenderEntity, &ClusterLodScale)>>,
) {
    ex.lod_scales = lod_scales.iter().map(|(r, s)| (r.id(), s.0)).collect();
    let _t = CpuTimer(bevy::platform::time::Instant::now(), &crate::CPU_EXTRACT_US);
    let mut map: HashMap<BatchKey, Vec<InstanceCpu>> = HashMap::default();
    let mut materials: Vec<[Vec4; 4]> = vec![];
    let mut dedup: HashMap<Vec<u32>, u32> = HashMap::default();
    let none = ClusterTextures::default();
    ex.frame += 1;
    let frame = ex.frame;
    if frame % 64 == 0 {
        ex.moved.retain(|_, f| frame - *f < DYNAMIC_FRAMES);
    }
    let mut static_hash = 0u64;
    for (entity, mesh, gt, vis, mat, no_cast, movable, no_receive) in &q {
        if !vis.get() {
            continue;
        }
        if gt.is_changed() && !gt.is_added() {
            ex.moved.insert(entity, frame);
        }
        let dynamic = movable || ex.moved.get(&entity).is_some_and(|f| frame - *f < DYNAMIC_FRAMES);
        let Some(a) = assets.get(&mesh.0) else { continue };
        let table = a.materials.as_ref().filter(|_| mat.is_none_or(|m| m.from_asset));
        // Slot records (+ batch-level properties) of this instance.
        let mut recs: Vec<[Vec4; 4]> = vec![];
        let (textures, double_sided, triplanar, masked, tint);
        match (table, mat) {
            (Some(t), m) => {
                for sl in &t.slots {
                    let s = ClusterSlot {
                        base_color: Color::LinearRgba(LinearRgba::new(sl.base_color.x, sl.base_color.y, sl.base_color.z, sl.base_color.w)),
                        perceptual_roughness: sl.roughness,
                        metallic: sl.metallic,
                        reflectance: sl.reflectance,
                        emissive: LinearRgba::rgb(sl.emissive.x, sl.emissive.y, sl.emissive.z),
                        alpha_cutoff: sl.alpha_cutoff,
                        uv_scale: sl.uv_scale,
                    };
                    recs.push(slot_record(&s, sl.normal_scale, sl.occlusion_strength, sl.flags));
                }
                textures = asset_mats.textures(mesh.0.id()).unwrap_or(&none);
                double_sided = t.slots.iter().any(|s| s.flags & SLOT_FLAG_DOUBLE_SIDED != 0) || m.is_some_and(|m| m.double_sided);
                triplanar = t.slots.first().is_some_and(|s| s.flags & SLOT_FLAG_TRIPLANAR != 0) || m.is_some_and(|m| m.triplanar);
                masked = t.slots.iter().any(|s| s.alpha_cutoff > 0.0);
                tint = m.map_or(Vec4::ONE, |m| m.base_color.to_linear().to_vec4() * variation_tint(gt.translation(), m.variation));
            }
            (None, Some(m)) => {
                recs.push(slot_record(&m.slot0(), 1.0, 1.0, 0));
                for sl in &m.slots {
                    recs.push(slot_record(sl, 1.0, 1.0, 0));
                }
                textures = &m.textures;
                double_sided = m.double_sided;
                triplanar = m.triplanar;
                masked = m.alpha_cutoff > 0.0 || m.slots.iter().any(|s| s.alpha_cutoff > 0.0);
                tint = variation_tint(gt.translation(), m.variation);
            }
            (None, None) => {
                recs.push(slot_record(&default_slot(), 1.0, 1.0, 0));
                textures = &none;
                (double_sided, triplanar, masked) = (false, false, false);
                tint = Vec4::ONE;
            }
        }
        if recs.is_empty() {
            recs.push(slot_record(&default_slot(), 1.0, 1.0, 0));
        }
        let bits: Vec<u32> = recs.iter().flat_map(|r| r.iter().flat_map(|v| v.to_array().map(f32::to_bits))).collect();
        let n = recs.len() as u32;
        let mat_base = *dedup.entry(bits).or_insert_with(|| {
            let b = materials.len() as u32;
            materials.extend_from_slice(&recs);
            b
        });
        let m = gt.to_matrix();
        let s = gt.scale().abs();
        let max_scale = s.x.max(s.y).max(s.z);
        let b = a.header.bounds;
        let c = m.transform_point3(b.truncate());
        // Small all-foliage assets (grass, ferns) stay out of the shadow maps by default.
        let all_foliage = a.header.foliage_triangles > 0 && a.header.foliage_triangles as f32 >= a.header.source_triangles as f32 * 0.9;
        let small = b.w * max_scale < settings.foliage_shadow_radius;
        let key = BatchKey {
            asset: mesh.0.id(),
            double_sided,
            masked,
            triplanar,
            textures: [&textures.base_color, &textures.normal, &textures.orm, &textures.emissive].map(|h| h.as_ref().map(|h| h.id())),
        };
        map.entry(key).or_default().push(InstanceCpu {
            world_from_mesh: m,
            mesh_from_world: m.inverse(),
            color: tint,
            max_scale,
            sphere: c.extend(b.w * max_scale),
            mat_base,
            mat_count: n,
            receives_shadows: !no_receive,
            card: card_flags(a, table.is_some(), textures.base_color.is_some()),
            casts_shadows: !no_cast && !(all_foliage && small),
            dynamic,
        });
        if !no_cast && !(all_foliage && small) && !dynamic {
            use std::hash::{BuildHasher, Hash, Hasher};
            let mut h = bevy::platform::hash::FixedState::default().build_hasher();
            // a streamed level arriving or leaving changes the caster geometry: re-render cached shadows
            (entity, key, a.levels.len()).hash(&mut h);
            static_hash = static_hash.wrapping_add(h.finish());
        }
    }
    ex.static_hash = static_hash;
    let mut batches: Vec<_> = map.into_iter().collect();
    batches.sort_by_cached_key(|(k, _)| (k.double_sided, k.masked, k.triplanar, format!("{:?}{:?}", k.asset, k.textures)));
    ex.atlases = batches.iter().filter_map(|(k, _)| atlases.ready(k.asset).map(|ids| (k.asset, ids))).collect();
    ex.atlases_loading = batches.iter().map(|(k, _)| k.asset).filter(|a| atlases.is_loading(*a, &server)).collect();
    ex.batches = batches;
    ex.materials = materials;
    ex.settings = settings.clone();
    ex.ambient = ambient.as_ref().map(|a| a.color.to_linear().to_vec3() * a.brightness).unwrap_or(Vec3::splat(80.0));
    let (light, files) = &*baked;
    ex.baked = light.as_ref().and_then(|l| {
        let a = files.get(&l.asset)?;
        let v = [a.min.extend(l.intensity), (a.max - a.min).extend((a.mips - 1) as f32), a.grid.as_vec3().extend(0.0), a.eye.extend(l.reflections / a.mean.max(1e-6))];
        Some((v, a.irradiance.id(), a.specular.id()))
    });
}

// ---------------------------------------------------------------- GPU state

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum ViewKind {
    Main,
    Directional,
    Spot,
    /// One cube face of a point light (6 per light).
    Point,
}

/// Render pipeline variants. `invert`: mirrored view (front faces are clockwise).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum DrawKey {
    /// `lut`: the view tonemaps in the draw shader with the LUT ([`draw_wgsl_nolut`] otherwise).
    Main { format: TextureFormat, samples: u32, double_sided: bool, indexed: bool, masked: bool, triplanar: bool, invert: bool, lut: bool },
    /// Alpha-masked batches in main views: depth-only pre-pass with the alpha test, then the `Main`
    /// pipeline shades with depth `Equal` and no discard (early depth works on tile GPUs; leaf-card
    /// overdraw otherwise ran the full lighting for every hidden layer: Safari 10 → 180 ms GPU).
    Prepass { format: TextureFormat, samples: u32, double_sided: bool, indexed: bool, invert: bool },
    Impostor { format: TextureFormat, samples: u32, lut: bool },
    Shadow { double_sided: bool, indexed: bool, masked: bool, triplanar: bool },
    ShadowImpostor,
}

struct Pipelines {
    select: ComputePipeline,
    finalize: ComputePipeline,
    expand: ComputePipeline,
    select_late: ComputePipeline,
    finalize_late: ComputePipeline,
    /// Depth pyramid passes, made when the first view with occlusion culling appears.
    hiz: Option<HizPipelines>,
    /// 1×1 r32float for the pyramid binding of views without occlusion culling.
    dummy_hiz_view: TextureView,
    select_layout: BindGroupLayout,
    expand_layout: BindGroupLayout,
    draw_layout: BindGroupLayout,
    lights_layout: BindGroupLayout,
    material_layout: BindGroupLayout,
    atlas_layout: BindGroupLayout,
    main_pl: PipelineLayout,
    impostor_pl: PipelineLayout,
    shadow_pl: PipelineLayout,
    shadow_masked_pl: PipelineLayout,
    shadow_impostor_pl: PipelineLayout,
    /// Draw shader: UV mapping, triplanar mapping.
    draw_module: ShaderModule,
    draw_module_tri: ShaderModule,
    /// [`draw_wgsl_nolut`] of the two above: main / impostor pipelines of views that do not use the tonemapping LUT.
    draw_module_nolut: ShaderModule,
    draw_module_tri_nolut: ShaderModule,
    draw: HashMap<DrawKey, RenderPipeline>,
    empty_bg: BindGroup,
    dummy_shadow_view: TextureView,
    shadow_sampler: Sampler,
    /// 1×1 array textures for missing maps: white (base, ORM, emissive), flat normal.
    white_view: TextureView,
    flat_normal_view: TextureView,
    /// Trilinear, repeat, anisotropic ×8 (and without anisotropy, for A/B).
    material_sampler: Sampler,
    material_sampler_iso: Sampler,
}

/// Depth pyramid render pipelines: level 0 from the depth buffer ([single-sample, multisampled]), level n + 1 from n.
struct HizPipelines {
    reduce_layout: [BindGroupLayout; 2],
    reduce: [RenderPipeline; 2],
    down_layout: BindGroupLayout,
    down: RenderPipeline,
}

/// Occlusion culling state of one main view (ADR 0028): the depth pyramid and the camera it holds.
struct HizView {
    texture: Texture,
    size: UVec2,
    /// All mips (the selection's binding), one view per mip (attachments) and the bind group reading mip i.
    view: TextureView,
    mips: Vec<TextureView>,
    down_bgs: Vec<BindGroup>,
    /// `Params` of hiz.wgsl (viewport of the depth buffer, level 0 size).
    params: Buffer,
    /// Level 0 bind group, for the depth view it was made with.
    reduce_bg: Mutex<Option<(TextureViewId, BindGroup)>>,
    /// (view_from_world, projection terms) of the frame the pyramid holds once this frame's build ran.
    camera: (Mat4, Vec4),
    /// Frame of the last build (set by the pass).
    built: AtomicU64,
}

struct BatchGpu {
    batch_uniform: Buffer,
    instances: Buffer,
    instance_cap: u64,
    visible: Buffer,
    visible_cap: u64,
    impostors: Buffer,
    impostor_cap: u64,
    index: Option<Buffer>,
    index_cap: u64,
    args: Buffer,
    /// Occlusion culling: candidates of the late pass (pairs of u32) and the indirect dispatch over them.
    cands: Buffer,
    cands_cap: u64,
    late_args: Buffer,
    select_bg: Option<BindGroup>,
    expand_bg: Option<BindGroup>,
    draw_bg: Option<BindGroup>,
    /// Point light: `draw_bg` with the view uniform of face slot 1, 2, … (same selection buffers).
    face_draw_bgs: Vec<BindGroup>,
    atlas_bg: Option<BindGroup>,
    material_bg: Option<BindGroup>,
    /// Identity of the resources behind select/expand/draw, material and atlas bind groups: they are rebuilt only
    /// when a buffer grew or a texture changed (creating ~5 bind groups + 4 views per batch per view every frame
    /// was most of `cluster_prepare` on iPhone).
    bg_key: u64,
    mat_key: u64,
    atlas_key: u64,
    dispatch: UVec2,
    stats_slot: Option<u32>,
    /// Point light: bit per face slot some instance of the batch reaches (all ones for other views). Faces nothing
    /// moving reaches are not drawn: a face pass with its indirect draws costs ~1.5 ms on Mac Chrome.
    faces: u8,
}

struct ViewGpu {
    kind: ViewKind,
    card_view: CardView,
    view_uniform: Buffer,
    lights_uniform: Option<Buffer>,
    /// Main views: group 1 (lights uniform, Bevy's directional/spot shadow texture, compare sampler, tonemapping
    /// LUT, Bevy's point shadow cubes as a 2D array).
    lights_bg: Option<BindGroup>,
    batches: HashMap<BatchKey, BatchGpu>,
    /// Active batch keys in draw order.
    order: Vec<BatchKey>,
    /// (colour format, samples, tonemaps with the LUT in the draw shader)
    pipeline_key: (TextureFormat, u32, bool),
    indexed: bool,
    /// Mirrored view (`invert_culling`: planar reflections).
    invert: bool,
    seen: u64,
    /// Occlusion culling on in this view this frame; the pyramid lives while the view is eligible.
    hiz_on: bool,
    hiz: Option<HizView>,
    /// Frame whose selection has been encoded: a point light's six faces share one selection, made by the
    /// first face that runs in the frame.
    selected: AtomicU64,
    /// Point light (the view of its first face): view uniforms of the other faces (slots 1..), drawn from
    /// this view's selection.
    face_views: Vec<Buffer>,
}

struct Readback {
    buffer: Buffer,
    slots: u32,
    /// 0 free, 1 written this frame, 2 mapping.
    state: Arc<AtomicU32>,
}

/// Index-buffer demand per (view, batch): last requested u32 indices (readback → prepare). Views: render
/// entity bits, or a cache texture's id with the top bit set ([`cache_id`]).
type Demand = Arc<Mutex<HashMap<(u64, BatchKey), u32>>>;

/// How one shadow view gets its static casters this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CacheMode {
    /// Every caster drawn into Bevy's map (matrix moving, cache off).
    Direct,
    /// Static casters re-rendered into the cache, blitted, dynamic ones on top.
    Rebuild,
    /// Cache blitted, dynamic casters on top.
    Hit,
}

/// One cached shadow map: the static casters of one shadow view (cascade or spot light) at one matrix.
struct CacheEntry {
    texture: Texture,
    view: TextureView,
    blit_bg: BindGroup,
    size: u32,
    /// Matrix the cache holds (valid) and the one seen last frame (stability test).
    matrix: Mat4,
    last_matrix: Mat4,
    /// The matrix changed between the last two frames (a moving light/view, not a one-off refit).
    moving: bool,
    valid: bool,
    version: u64,
    seen: u64,
    /// Selection/draw buffers for the static casters (used on rebuild frames).
    gpu: ViewGpu,
}

fn cache_id(r: &RetainedViewEntity) -> u64 {
    use std::hash::{BuildHasher, Hash, Hasher};
    let mut h = bevy::platform::hash::FixedState::default().build_hasher();
    r.hash(&mut h);
    h.finish() | 1 << 63
}

/// Which instances a (view, batch) draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Casters {
    All,
    Dynamic,
    Static,
}

#[derive(Clone, Copy, Debug)]
enum Target {
    View(Entity),
    /// The cache texture of a shadow view (key) rendered with that view's matrix (source shadow view).
    Cache(RetainedViewEntity, Entity),
}

#[derive(Resource, Default)]
struct ClusterGpu {
    pipelines: Option<Pipelines>,
    /// This frame's material slot records (all batches and views).
    materials: Option<Buffer>,
    materials_cap: u64,
    views: HashMap<Entity, ViewGpu>,
    readbacks: Vec<Readback>,
    /// Readback buffer used this frame + what to add to the GPU counters.
    frame_readback: Option<(usize, u32, FrameMeta)>,
    frame: u64,
    /// GPU timing of the first main view's passes (WebGPU `timestamp_writes`, if the device has TIMESTAMP_QUERY).
    timing: Option<Timing>,
    timing_view: Option<Entity>,
    demand: Demand,
    /// Cached static shadow casters per shadow view (see `shadow_cache.rs`) and this frame's use of them.
    cache: HashMap<RetainedViewEntity, CacheEntry>,
    cache_use: HashMap<Entity, (RetainedViewEntity, CacheMode)>,
    cache_blit: Option<(BindGroupLayout, RenderPipeline)>,
    /// Point-light cube face (shadow view) -> (the light's first face, whose `ViewGpu` holds the shared
    /// selection; face slot: 0 = that face, 1.. = `face_views`).
    face_leader: HashMap<Entity, (Entity, usize)>,
}

struct Timing {
    queries: wgpu::QuerySet,
    resolve: Buffer,
    period_ns: f32,
}

#[derive(Clone, Default)]
struct FrameMeta {
    timed: bool,
    period_ns: f32,
    batches: u32,
    instances_in_frustum: u32,
    clusters_tested: u64,
    shadow_views: u32,
    indexed: bool,
    /// Main views with occlusion culling this frame; the timed view is one of them (8 timestamps).
    hiz_views: u32,
    hiz_timed: bool,
    /// Per readback slot: the (view, batch) and what kind of view it is.
    slots: Vec<((u64, BatchKey), SlotKind)>,
    /// Shadow views this frame by cache mode (direct, rebuild, hit).
    cache_modes: [u32; 3],
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SlotKind {
    Main,
    /// Main view with occlusion culling (the occlusion counters are meaningful).
    MainHiz,
    /// Mirrored camera (planar reflection).
    Mirror,
    Shadow,
}

fn storage_entry(binding: u32, vis: ShaderStages, read_only: bool) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: BindingType::Buffer { ty: BufferBindingType::Storage { read_only }, has_dynamic_offset: false, min_binding_size: None },
        count: None,
    }
}
fn uniform_entry(binding: u32, vis: ShaderStages) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: BindingType::Buffer { ty: BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
        count: None,
    }
}
fn texture_entry(binding: u32, sample_type: TextureSampleType, dim: TextureViewDimension) -> BindGroupLayoutEntry {
    texture_entry_vis(binding, sample_type, dim, ShaderStages::FRAGMENT)
}
fn texture_entry_vis(binding: u32, sample_type: TextureSampleType, dim: TextureViewDimension, visibility: ShaderStages) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry { binding, visibility, ty: BindingType::Texture { sample_type, view_dimension: dim, multisampled: false }, count: None }
}
fn sampler_entry(binding: u32, ty: SamplerBindingType) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry { binding, visibility: ShaderStages::FRAGMENT, ty: BindingType::Sampler(ty), count: None }
}

fn create_pipelines(device: &RenderDevice, queue: &RenderQueue) -> Pipelines {
    let wd = device.wgpu_device();
    let c = ShaderStages::COMPUTE;
    // Compute: 5 storage buffers (WebGPU default limit 8).
    let select_layout = device.create_bind_group_layout(
        "we_clusters_select_layout",
        &[
            storage_entry(0, c, true),
            storage_entry(1, c, true),
            uniform_entry(2, c),
            uniform_entry(3, c),
            storage_entry(4, c, false),
            storage_entry(5, c, false),
            storage_entry(6, c, false),
            texture_entry_vis(7, TextureSampleType::Float { filterable: false }, TextureViewDimension::D2, c),
            storage_entry(8, c, false),
        ],
    );
    let expand_layout = device.create_bind_group_layout(
        "we_clusters_expand_layout",
        &[storage_entry(0, c, true), storage_entry(1, c, true), storage_entry(2, c, true), storage_entry(3, c, true), storage_entry(4, c, false)],
    );
    let v = ShaderStages::VERTEX;
    let vf = ShaderStages::VERTEX | ShaderStages::FRAGMENT;
    // 7 read-only storage buffers in the vertex stage (WebGPU default limit is 8), 1 in fragment.
    let draw_layout = device.create_bind_group_layout(
        "we_clusters_draw_layout",
        &[
            storage_entry(0, v, true),
            storage_entry(1, v, true),
            uniform_entry(2, vf),
            uniform_entry(3, vf),
            storage_entry(4, v, true),
            storage_entry(5, v, true),
            storage_entry(6, v, true),
            storage_entry(7, v, true),
            storage_entry(8, vf, true),
        ],
    );
    let float_tex = TextureSampleType::Float { filterable: true };
    let material_layout = device.create_bind_group_layout(
        "we_clusters_material_layout",
        &[
            texture_entry(0, float_tex, TextureViewDimension::D2Array),
            texture_entry(1, float_tex, TextureViewDimension::D2Array),
            texture_entry(2, float_tex, TextureViewDimension::D2Array),
            texture_entry(3, float_tex, TextureViewDimension::D2Array),
            sampler_entry(4, SamplerBindingType::Filtering),
        ],
    );
    let lights_layout = device.create_bind_group_layout(
        "we_clusters_lights_layout",
        &[
            uniform_entry(0, ShaderStages::FRAGMENT),
            texture_entry(1, TextureSampleType::Depth, TextureViewDimension::D2Array),
            sampler_entry(2, SamplerBindingType::Comparison),
            texture_entry(3, TextureSampleType::Float { filterable: true }, TextureViewDimension::D3),
            sampler_entry(4, SamplerBindingType::Filtering),
            texture_entry(5, TextureSampleType::Depth, TextureViewDimension::D2Array),
            texture_entry(6, TextureSampleType::Float { filterable: true }, TextureViewDimension::D3),
            texture_entry(7, TextureSampleType::Float { filterable: true }, TextureViewDimension::Cube),
            sampler_entry(8, SamplerBindingType::Filtering),
        ],
    );
    let atlas_layout = device.create_bind_group_layout(
        "we_clusters_atlas_layout",
        &[
            texture_entry(0, TextureSampleType::Float { filterable: true }, TextureViewDimension::D2),
            texture_entry(1, TextureSampleType::Float { filterable: true }, TextureViewDimension::D2),
            sampler_entry(2, SamplerBindingType::Filtering),
        ],
    );
    let empty_layout = device.create_bind_group_layout("we_clusters_empty_layout", &[]);
    let empty_bg = device.create_bind_group("we_clusters_empty_bg", &empty_layout, &[]);
    let module = |label: &'static str, src: &'static str| {
        wd.create_shader_module(ShaderModuleDescriptor { label: Some(label), source: ShaderSource::Wgsl(src.into()) })
    };
    let select_module = module("we_clusters_select", SELECT_WGSL);
    let expand_module = module("we_clusters_expand", EXPAND_WGSL);
    let draw_module = module("we_clusters_draw", DRAW_WGSL);
    let tri_src: &'static str = Box::leak(draw_wgsl_triplanar().into_boxed_str());
    let draw_module_tri = module("we_clusters_draw_triplanar", tri_src);
    let draw_module_nolut = module("we_clusters_draw_nolut", Box::leak(draw_wgsl_nolut(DRAW_WGSL).into_boxed_str()));
    let draw_module_tri_nolut = module("we_clusters_draw_triplanar_nolut", Box::leak(draw_wgsl_nolut(tri_src).into_boxed_str()));
    let pl = |label: &'static str, layouts: &[&BindGroupLayout]| {
        let l: Vec<Option<&wgpu::BindGroupLayout>> = layouts.iter().map(|b| Some(&***b)).collect();
        device.create_pipeline_layout(&PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: &l, immediate_size: 0 })
    };
    let select_pl = pl("we_clusters_select_pl", &[&select_layout]);
    let expand_pl = pl("we_clusters_expand_pl", &[&expand_layout]);
    let compute = |layout: &PipelineLayout, m: &ShaderModule, entry: &'static str| {
        device.create_compute_pipeline(&RawComputePipelineDescriptor {
            label: Some(entry),
            layout: Some(layout),
            module: m,
            entry_point: Some(entry),
            compilation_options: PipelineCompilationOptions::default(),
            cache: None,
        })
    };
    let select = compute(&select_pl, &select_module, "select_clusters");
    let finalize = compute(&select_pl, &select_module, "finalize");
    let expand = compute(&expand_pl, &expand_module, "expand");
    let select_late = compute(&select_pl, &select_module, "select_late");
    let finalize_late = compute(&select_pl, &select_module, "finalize_late");
    let dummy_hiz = device.create_texture(&TextureDescriptor {
        label: Some("we_clusters_dummy_hiz"),
        size: Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::R32Float,
        usage: TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let dummy_hiz_view = dummy_hiz.create_view(&TextureViewDescriptor::default());
    let main_pl = pl("we_clusters_main_pl", &[&draw_layout, &lights_layout, &material_layout]);
    let impostor_pl = pl("we_clusters_impostor_pl", &[&draw_layout, &lights_layout, &material_layout, &atlas_layout]);
    let shadow_pl = pl("we_clusters_shadow_pl", &[&draw_layout]);
    let shadow_masked_pl = pl("we_clusters_shadow_masked_pl", &[&draw_layout, &empty_layout, &material_layout]);
    let shadow_impostor_pl = pl("we_clusters_shadow_impostor_pl", &[&draw_layout, &empty_layout, &empty_layout, &atlas_layout]);
    let one_layer = |label: &'static str, texel: [u8; 4]| {
        let t = device.create_texture(&TextureDescriptor {
            label: Some(label),
            size: Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8Unorm,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            TexelCopyTextureInfo { texture: &t, mip_level: 0, origin: Origin3d::ZERO, aspect: TextureAspect::All },
            &texel,
            TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: None },
            Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        );
        t.create_view(&TextureViewDescriptor { label: Some(label), dimension: Some(TextureViewDimension::D2Array), ..default() })
    };
    let white_view = one_layer("we_clusters_white", [255; 4]);
    let flat_normal_view = one_layer("we_clusters_flat_normal", [128, 128, 255, 255]);
    let material_sampler = device.create_sampler(&SamplerDescriptor {
        label: Some("we_clusters_material_sampler"),
        address_mode_u: AddressMode::Repeat,
        address_mode_v: AddressMode::Repeat,
        address_mode_w: AddressMode::ClampToEdge,
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        mipmap_filter: MipmapFilterMode::Linear,
        anisotropy_clamp: 8,
        ..default()
    });
    let material_sampler_iso = device.create_sampler(&SamplerDescriptor {
        label: Some("we_clusters_material_sampler_iso"),
        address_mode_u: AddressMode::Repeat,
        address_mode_v: AddressMode::Repeat,
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        mipmap_filter: MipmapFilterMode::Linear,
        ..default()
    });
    let dummy = device.create_texture(&TextureDescriptor {
        label: Some("we_clusters_dummy_shadow"),
        size: Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Depth32Float,
        usage: TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let dummy_shadow_view = dummy.create_view(&TextureViewDescriptor {
        label: Some("we_clusters_dummy_shadow_view"),
        dimension: Some(TextureViewDimension::D2Array),
        ..default()
    });
    // Same as Bevy's directional/spot comparison sampler (reverse-Z: lit when ref >= stored).
    let shadow_sampler = device.create_sampler(&SamplerDescriptor {
        label: Some("we_clusters_shadow_sampler"),
        address_mode_u: AddressMode::ClampToEdge,
        address_mode_v: AddressMode::ClampToEdge,
        address_mode_w: AddressMode::ClampToEdge,
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        compare: Some(CompareFunction::GreaterEqual),
        ..default()
    });
    Pipelines {
        select,
        finalize,
        expand,
        select_late,
        finalize_late,
        hiz: None,
        dummy_hiz_view,
        select_layout,
        expand_layout,
        draw_layout,
        lights_layout,
        material_layout,
        atlas_layout,
        main_pl,
        impostor_pl,
        shadow_pl,
        shadow_masked_pl,
        shadow_impostor_pl,
        draw_module,
        draw_module_tri,
        draw_module_nolut,
        draw_module_tri_nolut,
        draw: HashMap::default(),
        empty_bg,
        dummy_shadow_view,
        shadow_sampler,
        white_view,
        flat_normal_view,
        material_sampler,
        material_sampler_iso,
    }
}

fn create_hiz_pipelines(device: &RenderDevice) -> HizPipelines {
    let wd = device.wgpu_device();
    let f = ShaderStages::FRAGMENT;
    let down_layout = device.create_bind_group_layout(
        "we_clusters_hiz_down_layout",
        &[texture_entry_vis(2, TextureSampleType::Float { filterable: false }, TextureViewDimension::D2, f)],
    );
    let reduce_layout = [false, true].map(|multisampled| {
        device.create_bind_group_layout(
            "we_clusters_hiz_reduce_layout",
            &[
                uniform_entry(0, f),
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: f,
                    ty: BindingType::Texture { sample_type: TextureSampleType::Depth, view_dimension: TextureViewDimension::D2, multisampled },
                    count: None,
                },
            ],
        )
    });
    let modules = [false, true].map(|ms| wd.create_shader_module(ShaderModuleDescriptor { label: Some("we_clusters_hiz"), source: ShaderSource::Wgsl(hiz_wgsl(ms).into()) }));
    let pipe = |label: &'static str, module: &ShaderModule, layout: &BindGroupLayout, entry: &'static str| {
        let pl = device.create_pipeline_layout(&PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: &[Some(&**layout)], immediate_size: 0 });
        device.create_render_pipeline(&RawRenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&pl),
            vertex: RawVertexState { module, entry_point: Some("vs"), compilation_options: PipelineCompilationOptions::default(), buffers: &[] },
            primitive: PrimitiveState::default(),
            depth_stencil: None,
            multisample: MultisampleState::default(),
            fragment: Some(RawFragmentState {
                module,
                entry_point: Some(entry),
                compilation_options: PipelineCompilationOptions::default(),
                targets: &[Some(ColorTargetState { format: TextureFormat::R32Float, blend: None, write_mask: ColorWrites::ALL })],
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    let reduce = [
        pipe("we_clusters_hiz_reduce", &modules[0], &reduce_layout[0], "fs_reduce"),
        pipe("we_clusters_hiz_reduce_ms", &modules[1], &reduce_layout[1], "fs_reduce"),
    ];
    let down = pipe("we_clusters_hiz_down", &modules[0], &down_layout, "fs_down");
    HizPipelines { reduce_layout, reduce, down_layout, down }
}

/// Pyramid level 0 for a viewport: per axis the largest power of two ≤ half the viewport, 32..=512
/// (a texel covers ≥ 2 depth pixels; 512 × 512 at most, whatever the canvas).
fn hiz_size(viewport: UVec2) -> UVec2 {
    let side = |v: u32| (1u32 << (31 - (v / 2).max(1).leading_zeros())).clamp(32, HIZ_MAX_SIDE);
    UVec2::new(side(viewport.x), side(viewport.y))
}

fn new_hiz(device: &RenderDevice, hp: &HizPipelines, size: UVec2) -> HizView {
    // down to 4 texels on the long side: larger spheres than that level resolves are drawn untested
    let mips = (size.max_element().trailing_zeros() + 1).saturating_sub(2).max(1);
    let texture = device.create_texture(&TextureDescriptor {
        label: Some("we_clusters_hiz"),
        size: Extent3d { width: size.x, height: size.y, depth_or_array_layers: 1 },
        mip_level_count: mips,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::R32Float,
        usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&TextureViewDescriptor { label: Some("we_clusters_hiz"), ..default() });
    let mip_views: Vec<TextureView> = (0..mips)
        .map(|i| texture.create_view(&TextureViewDescriptor { label: Some("we_clusters_hiz_mip"), base_mip_level: i, mip_level_count: Some(1), ..default() }))
        .collect();
    let down_bgs = mip_views
        .iter()
        .take(mips as usize - 1)
        .map(|v| device.create_bind_group("we_clusters_hiz_down_bg", &hp.down_layout, &[BindGroupEntry { binding: 2, resource: BindingResource::TextureView(v) }]))
        .collect();
    HizView {
        texture,
        size,
        view,
        mips: mip_views,
        down_bgs,
        params: device.create_buffer(&BufferDescriptor {
            label: Some("we_clusters_hiz_params"),
            size: 32,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }),
        reduce_bg: Mutex::new(None),
        camera: (Mat4::IDENTITY, Vec4::ZERO),
        built: AtomicU64::new(0),
    }
}

/// The occlusion-culling part of the view uniform (`View::hiz_*` in common.wgsl); zero = off.
#[derive(Clone, Copy, Default)]
struct HizUniform {
    prev_view: Mat4,
    cur_view: Mat4,
    prev_proj: Vec4,
    cur_proj: Vec4,
    flags: [u32; 4],
    size: Vec4,
}

fn draw_pipeline(device: &RenderDevice, p: &Pipelines, key: DrawKey) -> RenderPipeline {
    let back = |ds: bool| if ds { None } else { Some(Face::Back) };
    let vs = |indexed: bool| if indexed { "vs_indexed" } else { "vs_legacy" };
    let (mut module, mut front_face) = (&p.draw_module, FrontFace::Ccw);
    // (depth write, compare); reverse-Z like Bevy.
    let mut depth = (true, CompareFunction::GreaterEqual);
    let mut color_writes = ColorWrites::ALL;
    // (layout, vs, fs, color format, samples, cull, depth format, label)
    let (layout, vs, fs, format, samples, cull, depth_format, label) = match key {
        DrawKey::Main { format, samples, double_sided, indexed, masked, triplanar, invert, lut } => {
            module = match (triplanar, lut) {
                (false, true) => &p.draw_module,
                (true, true) => &p.draw_module_tri,
                (false, false) => &p.draw_module_nolut,
                (true, false) => &p.draw_module_tri_nolut,
            };
            if invert {
                front_face = FrontFace::Cw;
            }
            // Masked batches: their pre-pass already wrote exactly the surviving depth -> shade with Equal.
            if masked {
                depth = (false, CompareFunction::Equal);
            }
            (&p.main_pl, vs(indexed), Some("fs_main"), Some(format), samples, back(double_sided), CORE_3D_DEPTH_FORMAT, "we_clusters_draw")
        }
        DrawKey::Prepass { format, samples, double_sided, indexed, invert } => {
            if invert {
                front_face = FrontFace::Cw;
            }
            // Same render pass as the colour draws: the colour target is declared but never written.
            color_writes = ColorWrites::empty();
            (&p.shadow_masked_pl, vs(indexed), Some("fs_shadow_masked"), Some(format), samples, back(double_sided), CORE_3D_DEPTH_FORMAT, "we_clusters_prepass")
        }
        DrawKey::Impostor { format, samples, lut } => {
            if !lut {
                module = &p.draw_module_nolut;
            }
            (&p.impostor_pl, "vs_impostor", Some("fs_impostor"), Some(format), samples, None, CORE_3D_DEPTH_FORMAT, "we_clusters_impostor")
        }
        // Depth32Float = Bevy's CORE_3D_SHADOW_MAP_FORMAT.
        DrawKey::Shadow { double_sided, indexed, masked, triplanar } => {
            if triplanar {
                module = &p.draw_module_tri;
            }
            if masked {
                (&p.shadow_masked_pl, vs(indexed), Some("fs_shadow_masked"), None, 1, back(double_sided), TextureFormat::Depth32Float, "we_clusters_shadow_masked")
            } else {
                (&p.shadow_pl, vs(indexed), None, None, 1, back(double_sided), TextureFormat::Depth32Float, "we_clusters_shadow")
            }
        }
        DrawKey::ShadowImpostor => (
            &p.shadow_impostor_pl,
            "vs_impostor",
            Some("fs_impostor_shadow"),
            None,
            1,
            None,
            TextureFormat::Depth32Float,
            "we_clusters_shadow_impostor",
        ),
    };
    let targets = [format.map(|f| ColorTargetState { format: f, blend: None, write_mask: color_writes })];
    let no_targets: [Option<ColorTargetState>; 0] = [];
    device.create_render_pipeline(&RawRenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: RawVertexState {
            module,
            entry_point: Some(vs),
            compilation_options: PipelineCompilationOptions::default(),
            buffers: &[],
        },
        primitive: PrimitiveState { topology: PrimitiveTopology::TriangleList, front_face, cull_mode: cull, ..default() },
        depth_stencil: Some(DepthStencilState {
            format: depth_format,
            depth_write_enabled: Some(depth.0),
            depth_compare: Some(depth.1),
            stencil: StencilState::default(),
            bias: DepthBiasState::default(),
        }),
        multisample: MultisampleState { count: samples, mask: !0, alpha_to_coverage_enabled: false },
        fragment: fs.map(|entry| RawFragmentState {
            module,
            entry_point: Some(entry),
            compilation_options: PipelineCompilationOptions::default(),
            targets: if format.is_some() { &targets } else { &no_targets },
        }),
        multiview_mask: None,
        cache: None,
    })
}

// ---------------------------------------------------------------- byte packing

#[derive(Default)]
struct Bytes(Vec<u8>);
impl Bytes {
    fn f(&mut self, v: f32) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u(&mut self, v: u32) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn v4(&mut self, v: Vec4) -> &mut Self {
        for x in v.to_array() {
            self.f(x);
        }
        self
    }
    fn m4(&mut self, m: &Mat4) -> &mut Self {
        for x in m.to_cols_array() {
            self.f(x);
        }
        self
    }
}

/// World-space frustum planes (n.xyz, d), inside where dot(n, p) + d >= 0. Reverse-Z (near: z <= w);
/// Bevy's infinite far plane yields a zero normal and is replaced by an always-inside plane.
fn frustum_planes(clip_from_world: &Mat4) -> [Vec4; 6] {
    let r = |i| clip_from_world.row(i);
    let raw = [r(3) + r(0), r(3) - r(0), r(3) + r(1), r(3) - r(1), r(3) - r(2), r(2)];
    raw.map(|p| {
        let l = p.truncate().length();
        if l < 1e-6 { Vec4::new(0.0, 0.0, 0.0, 1.0) } else { p / l }
    })
}

fn clip_from_world(v: &ExtractedView) -> Mat4 {
    v.clip_from_world.unwrap_or(v.clip_from_view * v.world_from_view.to_matrix().inverse())
}

/// Hash of resource ids (bind-group cache key).
fn key_of(v: &impl std::hash::Hash) -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = bevy::platform::hash::FixedState::default().build_hasher();
    v.hash(&mut h);
    h.finish()
}

fn grow_buffer(device: &RenderDevice, buf: &mut Buffer, cap: &mut u64, need: u64, stride: u64, usage: BufferUsages, label: &'static str) {
    if need <= *cap {
        return;
    }
    let n = need.next_power_of_two().max(64);
    *buf = device.create_buffer(&BufferDescriptor { label: Some(label), size: n * stride, usage, mapped_at_creation: false });
    *cap = n;
}

// ---------------------------------------------------------------- prepare

/// What a view needs for LOD selection, apart from its own matrices.
#[derive(Clone, Copy)]
struct LodParams {
    eye: Vec3,
    proj_scale: f32,
    viewport_h: f32,
    znear: f32,
}

/// Lights shared by all main views this frame (exposure applied per view).
#[derive(Default)]
struct SceneLights {
    dir_to_light: Vec3,
    dir_color: Vec3,
    /// Render entity of the shading directional light (if it has shadows) and its first cascade layer.
    dir_entity: Option<Entity>,
    dir_layer_base: u32,
    dir_bias: Vec2,
    dir_bounds: Vec<f32>,
    points: Vec<PointGpu>,
}

#[derive(Clone, Copy)]
struct PointGpu {
    /// xyz, w = 1 / range²
    pos: Vec4,
    /// color * intensity (lm/sr), exposure not applied
    color: Vec3,
    spot: bool,
    forward: Vec3,
    /// Spot: shadow layer in Bevy's directional/spot shadow texture array; point: first of its 6 layers in
    /// Bevy's point shadow texture (< 0: none).
    layer: f32,
    /// spot scale (point: shadow near z), spot offset, depth bias, normal bias
    params: Vec4,
    shadow_from_world: Mat4,
}

type CameraQuery<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static ExtractedView,
        &'static ExtractedCamera,
        &'static ViewTarget,
        Option<&'static Msaa>,
        Option<&'static DistanceFog>,
        Option<&'static ViewLightEntities>,
        Option<&'static ViewShadowBindings>,
        Option<&'static ShadowFilteringMethod>,
        (
            Option<&'static Tonemapping>,
            Option<&'static DebandDither>,
            Option<&'static bevy::render::camera::TemporalJitter>,
            Option<&'static bevy::render::camera::MipBias>,
            Option<&'static MainPassResolutionOverride>,
            &'static Camera3d,
        ),
    ),
    // 3D cameras only: the 2D camera of the resolution upscale (order 1000) used to count as the "player's
    // camera" (highest order) -> shadow LOD measured from it, a view slot and stats for a view never drawn.
    With<Camera3d>,
>;
type ShadowViewQuery<'w, 's> = Query<'w, 's, (Entity, &'static ExtractedView, &'static LightEntity), With<ShadowView>>;

#[allow(clippy::too_many_arguments)]
fn prepare_clusters(
    (device, queue): (Res<RenderDevice>, Res<RenderQueue>),
    gpu_assets: Res<RenderAssets<GpuWecl>>,
    gpu_images: Res<RenderAssets<GpuImage>>,
    ex: Res<Extracted>,
    mut st: ResMut<ClusterGpu>,
    cameras: CameraQuery,
    shadow_views: ShadowViewQuery,
    dir_lights: Query<(Entity, &ExtractedDirectionalLight)>,
    point_lights: Query<(Entity, &ExtractedPointLight)>,
    cluster_meta: Option<Res<GlobalClusterableObjectMeta>>,
    (tonemapping_luts, fallback_image): (Option<Res<TonemappingLuts>>, Res<FallbackImage>),
) {
    let _t = CpuTimer(bevy::platform::time::Instant::now(), &crate::CPU_PREPARE_US);
    let st = &mut *st;
    st.frame += 1;
    let frame = st.frame;
    st.frame_readback = None;
    if !ex.settings.enabled || ex.batches.is_empty() {
        for v in st.views.values_mut() {
            v.order.clear();
        }
        return;
    }
    let pipelines = st.pipelines.get_or_insert_with(|| create_pipelines(&device, &queue));
    // Material slot records: one buffer for every batch and view this frame.
    let mat_need = ex.materials.len().max(1) as u64;
    if st.materials.is_none() || st.materials_cap < mat_need {
        let cap = mat_need.next_power_of_two().max(64);
        st.materials = Some(device.create_buffer(&BufferDescriptor {
            label: Some("we_clusters_materials"),
            size: cap * MATERIAL_BYTES,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }));
        st.materials_cap = cap;
    }
    if !ex.materials.is_empty() {
        let mut mb = Bytes::default();
        for r in &ex.materials {
            for v in r {
                mb.v4(*v);
            }
        }
        queue.write_buffer(st.materials.as_ref().unwrap(), 0, &mb.0);
    }
    if st.timing.is_none() && device.features().contains(WgpuFeatures::TIMESTAMP_QUERY) {
        st.timing = Some(Timing {
            queries: device.wgpu_device().create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("we_clusters_timestamps"),
                ty: wgpu::QueryType::Timestamp,
                count: 8,
            }),
            resolve: device.create_buffer(&BufferDescriptor {
                label: Some("we_clusters_timestamps_resolve"),
                size: TS_BYTES,
                usage: BufferUsages::QUERY_RESOLVE | BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            period_ns: queue.get_timestamp_period(),
        });
    }
    st.timing_view = None;
    let settings = &ex.settings;
    let shadows = settings.shadows;
    let max_indices =
        (settings.max_triangles_per_batch.max(1) as u64 * 3).min(device.limits().max_storage_buffer_binding_size as u64 / 4).max(MIN_INDICES);
    let demand: HashMap<(u64, BatchKey), u32> = st.demand.lock().map(|d| d.clone()).unwrap_or_default();
    let lights = scene_lights(&dir_lights, &point_lights, &shadow_views, cluster_meta.as_deref(), shadows);

    let mut meta = FrameMeta { indexed: settings.indexed, ..default() };
    // (view entity, kind, frustum planes)
    let mut views: Vec<(Target, ViewKind, [Vec4; 6], Casters)> = vec![];
    let mut main_lod: Option<LodParams> = None;
    // Shadow LOD is measured from the player's camera: the first non-mirrored one with the highest order.
    let mut ordered: Vec<_> = cameras.iter().collect();
    ordered.sort_by_key(|c| (c.1.invert_culling, -c.2.order));

    // ---- main views (+ the directional cascade views of each camera)
    for (entity, view, camera, target, msaa, fog, view_lights, shadow_bindings, filter, (tonemapping, dither, jitter, mip_bias, resolution_override, camera_3d)) in ordered {
        let lod_scale = ex.lod_scales.get(&entity);
        let samples = msaa.map_or(1, |m| m.samples());
        let format = target.main_texture_format();
        let invert = view.invert_culling;
        // LDR camera: Bevy tonemaps inside the mesh shader -> so do we (HDR: its tonemapping pass does it).
        let tm = tonemapping.copied().unwrap_or(Tonemapping::None);
        let method = if camera.hdr || !tm.is_enabled() {
            0
        } else {
            match tm {
                Tonemapping::Reinhard => 2,
                Tonemapping::ReinhardLuminance => 3,
                Tonemapping::AcesFitted => 4,
                _ => 1,
            }
        };
        let dbg = settings.debug_flags;
        let method = if dbg & 4 != 0 { 0 } else { method };
        let post = [method, (method != 0 && matches!(dither, Some(DebandDither::Enabled))) as u32, dbg, mip_bias.map_or(0.0f32, |m| m.0).to_bits()];
        let threshold = settings.threshold_px
            * lod_scale.map_or(if invert { settings.reflection_threshold_scale.max(1.0) } else { 1.0 }, |s| s.max(0.01));
        let cfw = clip_from_world(view);
        let ortho = view.clip_from_view.col(3).w == 1.0;
        let lod = LodParams {
            eye: view.world_from_view.translation(),
            proj_scale: view.clip_from_view.col(1).y,
            viewport_h: view.viewport.w.max(1) as f32,
            znear: if ortho { 0.1 } else { view.clip_from_view.col(3).z.max(1e-4) },
        };
        main_lod.get_or_insert(lod);
        let exposure = camera.exposure;
        let (fog_color, fog_params) = match fog {
            Some(f) => {
                let c = f.color.to_linear();
                let p = match f.falloff {
                    FogFalloff::Linear { start, end } => Vec4::new(1.0, start, end, 0.0),
                    FogFalloff::Exponential { density } => Vec4::new(2.0, density, 0.0, 0.0),
                    FogFalloff::ExponentialSquared { density } => Vec4::new(3.0, density, 0.0, 0.0),
                    FogFalloff::Atmospheric { extinction, .. } => Vec4::new(2.0, (extinction.x + extinction.y + extinction.z) / 3.0, 0.0, 0.0),
                };
                (Vec4::new(c.red, c.green, c.blue, 1.0), p)
            }
            None => (Vec4::ZERO, Vec4::ZERO),
        };
        let k = DrawKey::Impostor { format, samples, lut: method == 1 };
        if !pipelines.draw.contains_key(&k) {
            let rp = draw_pipeline(&device, pipelines, k);
            pipelines.draw.insert(k, rp);
        }
        let planes = frustum_planes(&cfw);
        let vg = view_gpu(&mut st.views, &device, entity, ViewKind::Main, frame);
        vg.pipeline_key = (format, samples, method == 1);
        vg.invert = invert;
        // Occlusion culling (ADR 0028): non-mirrored perspective views on the indexed path whose depth buffer can
        // be read in a shader. Each such view has its own pyramid; shadow and mirrored views are never tested.
        let cfv = view.clip_from_view;
        let perspective = cfv.col(2).x == 0.0 && cfv.col(2).y == 0.0 && cfv.col(2).w == -1.0 && cfv.col(3).w == 0.0;
        let readable = TextureUsages::from_bits_retain(camera_3d.depth_texture_usages.0).contains(TextureUsages::TEXTURE_BINDING);
        let mut hiz_u = HizUniform::default();
        vg.hiz_on = false;
        // `Auto` leaves multisampled views alone: the late pass loads and stores the multisampled colour and depth
        // once more, which cost more than the culled triangles saved (ADR 0028: +6.6 ms a frame at 4x, 0 at 1x).
        let occlusion = match settings.occlusion_culling {
            crate::OcclusionCulling::Off => false,
            crate::OcclusionCulling::On => true,
            crate::OcclusionCulling::Auto => samples == 1 && !crate::OCCLUSION_SUSPENDED.load(Ordering::Relaxed),
        };
        if occlusion && settings.indexed && !invert && perspective && readable {
            let (origin, size) = Viewport::from_viewport_and_override(camera.viewport.as_ref(), resolution_override)
                .map_or((UVec2::ZERO, UVec2::new(view.viewport.z, view.viewport.w)), |v| (v.physical_position, v.physical_size));
            let size = size.max(UVec2::ONE);
            let hsize = hiz_size(size);
            let hp = pipelines.hiz.get_or_insert_with(|| create_hiz_pipelines(&device));
            if vg.hiz.as_ref().is_none_or(|h| h.size != hsize) {
                if let Some(old) = vg.hiz.take() {
                    old.texture.destroy();
                }
                vg.hiz = Some(new_hiz(&device, hp, hsize));
            }
            if let Some(hv) = vg.hiz.as_mut() {
                let cur = (view.world_from_view.to_matrix().inverse(), Vec4::new(cfv.col(0).x, cfv.col(1).y, -cfv.col(2).z, cfv.col(3).z));
                // last frame's pyramid is usable when last frame's pass built it
                let prev_ok = frame > 1 && hv.built.load(Ordering::Relaxed) == frame - 1;
                hiz_u = HizUniform {
                    prev_view: hv.camera.0,
                    cur_view: cur.0,
                    prev_proj: hv.camera.1,
                    cur_proj: cur.1,
                    flags: [1, prev_ok as u32, hv.mips.len() as u32, 0],
                    size: Vec4::new(hsize.x as f32, hsize.y as f32, 1.0 / size.x as f32, 1.0 / size.y as f32),
                };
                hv.camera = cur;
                let mut pb = Bytes::default();
                pb.v4(Vec4::new(origin.x as f32, origin.y as f32, size.x as f32, size.y as f32)).v4(Vec4::new(hsize.x as f32, hsize.y as f32, 0.0, 0.0));
                queue.write_buffer(&hv.params, 0, &pb.0);
                vg.hiz_on = true;
            }
        } else if let Some(old) = vg.hiz.take() {
            old.texture.destroy();
        }
        // TAA (we-quality `upscale: taa`): the same sub-pixel jitter as Bevy's view uniform; culling and LOD
        // keep the unjittered matrix.
        let cfw_draw = match jitter {
            Some(j) => {
                let mut cfv = view.clip_from_view;
                j.jitter_projection(&mut cfv, Vec2::new(view.viewport.z.max(1) as f32, view.viewport.w.max(1) as f32));
                cfv * view.world_from_view.to_matrix().inverse()
            }
            None => cfw,
        };
        let bytes = view_uniform(
            &cfw_draw,
            &lod,
            threshold,
            &planes,
            &lights,
            exposure,
            ex.ambient * exposure,
            (fog_color, fog_params),
            [settings.frustum_culling as u32, settings.debug_cluster_colors as u32, settings.indexed as u32, 0],
            view.world_from_view.forward().as_vec3(),
            lod.eye.extend(1.0),
            post,
            &hiz_u,
        );
        vg.card_view = CardView::new(&lod, threshold, lod.eye.extend(1.0));
        queue.write_buffer(&vg.view_uniform, 0, &bytes);

        // Lights uniform: cascades of the shading directional light for this camera + point/spot lights.
        // Shadow maps are sampled only when Bevy made the texture for this camera (ViewShadowBindings).
        let has_maps = shadow_bindings.is_some();
        let point_layers = shadow_bindings.map_or(0, |b| b.point_light_depth_texture.depth_or_array_layers());
        let mut cascades: Vec<(Mat4, Vec4)> = vec![];
        if has_maps
            && let Some(de) = lights.dir_entity
            && let Ok((_, dl)) = dir_lights.get(de)
            && let Some(cs) = dl.cascades.get(&entity)
        {
            for (i, c) in cs.iter().take(MAX_CASCADES).enumerate() {
                let far = lights.dir_bounds.get(i).copied().unwrap_or(f32::MAX);
                cascades.push((c.clip_from_world, Vec4::new(far, c.texel_size, (lights.dir_layer_base + i as u32) as f32, 0.0)));
            }
        }
        let mut lb = Bytes::default();
        // Bevy's default (no component) is Gaussian; Temporal has no TAA here -> Gaussian too.
        let gaussian = !matches!(filter, Some(ShadowFilteringMethod::Hardware2x2)) && settings.debug_flags & 1 == 0;
        lb.v4(Vec4::new(cascades.len() as f32, lights.dir_bias.x, lights.dir_bias.y, gaussian as u32 as f32));
        lb.u(lights.points.len() as u32).u(0).u(0).u(0);
        for i in 0..MAX_CASCADES {
            let (m, p) = cascades.get(i).copied().unwrap_or((Mat4::ZERO, Vec4::ZERO));
            lb.m4(&m).v4(p);
        }
        for i in 0..MAX_POINT_LIGHTS {
            match lights.points.get(i) {
                Some(p) => {
                    // Spot maps live after the cascades of one camera (Bevy 0.20 layering); a mirrored view
                    // has its own cascades, so its spot layers are not known -> unshadowed there. Point cubes
                    // are shared by all views (layer = light index × 6 + face).
                    let layer = if !has_maps || p.layer < 0.0 {
                        -1.0
                    } else if p.spot {
                        if invert { -1.0 } else { p.layer }
                    } else if p.layer as u32 + 6 <= point_layers {
                        p.layer
                    } else {
                        -1.0
                    };
                    lb.v4(p.pos).v4((p.color * exposure).extend(p.spot as u32 as f32)).v4(p.forward.extend(layer)).v4(p.params).m4(&p.shadow_from_world);
                }
                None => {
                    lb.v4(Vec4::ZERO).v4(Vec4::ZERO).v4(Vec4::new(0.0, 0.0, 0.0, -1.0)).v4(Vec4::ZERO).m4(&Mat4::ZERO);
                }
            }
        }
        // Baked light counts once both textures are on the GPU; until then the flat ambient light stays.
        let baked = ex.baked.as_ref().and_then(|(v, grid, cube)| Some((v, gpu_images.get(*grid)?, gpu_images.get(*cube)?)));
        for (i, v) in baked.map_or([Vec4::ZERO; 4], |b| *b.0).into_iter().enumerate() {
            lb.v4(if i == 0 { v.truncate().extend(v.w * exposure) } else { v });
        }
        debug_assert_eq!(lb.0.len() as u64, LIGHTS_BYTES);
        let lu = vg.lights_uniform.get_or_insert_with(|| {
            device.create_buffer(&BufferDescriptor {
                label: Some("we_clusters_lights"),
                size: LIGHTS_BYTES,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        queue.write_buffer(lu, 0, &lb.0);
        let shadow_tex = shadow_bindings.map_or(&pipelines.dummy_shadow_view, |b| &b.directional_light_depth_texture_view);
        // Bevy binds this texture as a cube array; a 2D-array view of it needs no cube-array capability.
        let point_view = shadow_bindings.map(|b| {
            b.point_light_depth_texture.create_view(&TextureViewDescriptor {
                label: Some("we_clusters_point_shadow_view"),
                dimension: Some(TextureViewDimension::D2Array),
                ..default()
            })
        });
        let point_tex = point_view.as_ref().unwrap_or(&pipelines.dummy_shadow_view);
        let lut_handle = tonemapping_luts.as_ref().map(|l| if tm == Tonemapping::BlenderFilmic { &l.blender_filmic } else { &l.tony_mc_mapface });
        let lut = lut_handle.and_then(|h| gpu_images.get(h)).unwrap_or(&fallback_image.d3);
        vg.lights_bg = Some(device.create_bind_group(
            "we_clusters_lights_bg",
            &pipelines.lights_layout,
            &[
                BindGroupEntry { binding: 0, resource: lu.as_entire_binding() },
                BindGroupEntry { binding: 1, resource: BindingResource::TextureView(shadow_tex) },
                BindGroupEntry { binding: 2, resource: BindingResource::Sampler(&pipelines.shadow_sampler) },
                BindGroupEntry { binding: 3, resource: BindingResource::TextureView(&lut.texture_view) },
                BindGroupEntry { binding: 4, resource: BindingResource::Sampler(&lut.sampler) },
                BindGroupEntry { binding: 5, resource: BindingResource::TextureView(point_tex) },
                BindGroupEntry { binding: 6, resource: BindingResource::TextureView(baked.map_or(&fallback_image.d3.texture_view, |b| &b.1.texture_view)) },
                BindGroupEntry { binding: 7, resource: BindingResource::TextureView(baked.map_or(&fallback_image.cube.texture_view, |b| &b.2.texture_view)) },
                BindGroupEntry { binding: 8, resource: BindingResource::Sampler(baked.map_or(&fallback_image.cube.sampler, |b| &b.2.sampler)) },
            ],
        ));
        views.push((Target::View(entity), ViewKind::Main, planes, Casters::All));

        if shadows && let Some(vl) = view_lights {
            for &e in &vl.lights {
                if let Ok((_, v, LightEntity::Directional { .. })) = shadow_views.get(e) {
                    let mut p = frustum_planes(&clip_from_world(v));
                    p[4] = Vec4::new(0.0, 0.0, 0.0, 1.0); // casters behind the cascade's near plane still cast
                    views.push((Target::View(e), ViewKind::Directional, p, Casters::All));
                }
            }
        }
    }
    // Spot shadow views and point-light cube faces (shared by all cameras; Bevy runs Core3d for each as a
    // root view).
    if shadows {
        for (e, v, le) in &shadow_views {
            let (kind, light_entity) = match le {
                LightEntity::Spot { light_entity } => (ViewKind::Spot, light_entity),
                LightEntity::Point { light_entity, .. } => (ViewKind::Point, light_entity),
                _ => continue,
            };
            let mut planes = frustum_planes(&clip_from_world(v));
            // Bevy's spot and cube-face projections have an infinite far plane: every caster in the cone was drawn,
            // out to the horizon. A caster farther than the light's range cannot shadow anything the light reaches
            // (the receiver would be farther still), so the range is the far plane (shadow_cache.rs, ADR 0021).
            if let Ok((_, l)) = point_lights.get(*light_entity)
                && l.range > 0.0
                && planes[5].truncate() == Vec3::ZERO
            {
                let pos = v.world_from_view.translation();
                let fwd = v.world_from_view.forward().as_vec3();
                planes[5] = (-fwd).extend(fwd.dot(pos) + l.range);
            }
            views.push((Target::View(e), kind, planes, Casters::All));
        }
    }
    let main_lod = main_lod.unwrap_or(LodParams { eye: Vec3::ZERO, proj_scale: 1.0, viewport_h: 1000.0, znear: 0.1 });

    // ---- shadow cache (shadow_cache.rs): per shadow view, Direct / Rebuild / Hit
    st.cache_use.clear();
    if shadows && settings.shadow_cache {
        let blit_layout = &st
            .cache_blit
            .get_or_insert_with(|| {
                let l = device.create_bind_group_layout(
                    "we_clusters_cache_blit_layout",
                    &[texture_entry_vis(0, TextureSampleType::Depth, TextureViewDimension::D2, ShaderStages::FRAGMENT)],
                );
                let m = device.wgpu_device().create_shader_module(ShaderModuleDescriptor { label: Some("we_clusters_cache_blit"), source: ShaderSource::Wgsl(CACHE_BLIT_WGSL.into()) });
                let pl = device.create_pipeline_layout(&PipelineLayoutDescriptor { label: Some("we_clusters_cache_blit_pl"), bind_group_layouts: &[Some(&*l)], immediate_size: 0 });
                let rp = device.create_render_pipeline(&RawRenderPipelineDescriptor {
                    label: Some("we_clusters_cache_blit"),
                    layout: Some(&pl),
                    vertex: RawVertexState { module: &m, entry_point: Some("vs"), compilation_options: PipelineCompilationOptions::default(), buffers: &[] },
                    primitive: PrimitiveState::default(),
                    depth_stencil: Some(DepthStencilState {
                        format: TextureFormat::Depth32Float,
                        depth_write_enabled: Some(true),
                        depth_compare: Some(CompareFunction::Always),
                        stencil: StencilState::default(),
                        bias: DepthBiasState::default(),
                    }),
                    multisample: MultisampleState::default(),
                    fragment: Some(RawFragmentState { module: &m, entry_point: Some("fs"), compilation_options: PipelineCompilationOptions::default(), targets: &[] }),
                    multiview_mask: None,
                    cache: None,
                });
                (l, rp)
            })
            .0
            .clone();
        // What the cached static casters depend on: the static set, loaded assets/alpha textures, the shadow cut.
        let version = {
            use std::hash::{BuildHasher, Hash, Hasher};
            let mut h = bevy::platform::hash::FixedState::default().build_hasher();
            ex.static_hash.hash(&mut h);
            for (k, _) in &ex.batches {
                // alpha-masked casters: the texture itself (streaming swaps the low variant for the full one, ADR 0025)
                let alpha = if k.masked { k.textures[0].and_then(|id| gpu_images.get(id)).map(|g| g.texture.id()) } else { None };
                (gpu_assets.get(k.asset).is_some(), alpha).hash(&mut h);
            }
            // impostor atlases arriving switch far trees from nothing to billboards; streaming swaps the low atlas for
            // the full one (decision 0026): the texture identity is part of the key
            for (k, _) in &ex.batches {
                let ready = ex.atlases.get(&k.asset).and_then(|(a, n)| {
                    let (ga, gn) = (gpu_images.get(*a)?, gpu_images.get(*n)?);
                    (ga.texture_descriptor.mip_level_count > 1 && gn.texture_descriptor.mip_level_count > 1).then(|| (ga.texture.id(), gn.texture.id()))
                });
                ready.hash(&mut h);
            }
            (settings.threshold_px.to_bits(), settings.shadow_threshold_scale.to_bits(), settings.indexed, settings.impostors).hash(&mut h);
            h.finish()
        };
        let mut extra = vec![];
        for v in views.iter_mut() {
            let (Target::View(e), kind) = (v.0, v.1) else { continue };
            if kind == ViewKind::Main {
                continue;
            }
            let Ok((_, sv, _)) = shadow_views.get(e) else { continue };
            let m = clip_from_world(sv);
            let size = sv.viewport.z.max(1);
            let key = sv.retained_view_entity;
            let ent = st.cache.entry(key).or_insert_with(|| new_cache(&device, &blit_layout, size, kind, frame));
            if ent.size != size {
                ent.texture.destroy();
                *ent = new_cache(&device, &blit_layout, size, kind, frame);
            }
            // The cache's index buffers were sized before its first readback: if the static cut needed
            // more (clusters dropped), draw it again with the grown buffers.
            let cid = cache_id(&key);
            let overflowed = ent.gpu.batches.iter().any(|(k, b)| demand.get(&(cid, *k)).is_some_and(|n| *n as u64 > b.index_cap));
            let mode = if settings.debug_flags & 32 != 0 {
                CacheMode::Direct // debug: stable cascades without the cache
            } else if ent.valid && ent.matrix == m && ent.version == version && !overflowed {
                CacheMode::Hit
            } else if ent.last_matrix == m || (kind == ViewKind::Directional && !ent.moving) {
                // a stable cascade that was refit (or whose static set changed) is re-cached in the same frame:
                // drawing it Direct first and caching it on the next frame drew every static caster twice, on
                // two consecutive frames (the shadow-pass p95 on iPhone 11: 17 ms vs 2.8 ms p50, ADR 0021)
                CacheMode::Rebuild
            } else {
                CacheMode::Direct
            };
            ent.moving = ent.last_matrix != m;
            ent.last_matrix = m;
            ent.seen = frame;
            if mode == CacheMode::Rebuild {
                (ent.matrix, ent.version, ent.valid) = (m, version, true);
                ent.gpu.seen = frame;
                extra.push((Target::Cache(key, e), kind, v.2, Casters::Static));
            }
            if mode != CacheMode::Direct {
                v.3 = Casters::Dynamic;
            }
            st.cache_use.insert(e, (key, mode));
            meta.cache_modes[mode as usize] += 1;
        }
        views.extend(extra);
    }
    st.cache.retain(|_, c| {
        let keep = frame - c.seen < 120;
        if !keep {
            c.texture.destroy();
        }
        keep
    });

    // ---- point lights: one selection per light for its six faces. The union of the face frusta out to `range`
    // is the cube around the light, so the light's first face selects against that cube once and every face draws
    // the selection (the rasterizer clips what lies in other faces): 1/6 of the select/expand dispatches, whose
    // serial chain cost ~2 ms per moving lamp on Mac Chrome (ADR 0023).
    st.face_leader.clear();
    let mut faces: HashMap<Entity, Vec<Entity>> = HashMap::default();
    {
        let mut leader_of: HashMap<Entity, usize> = HashMap::default();
        let mut keep = vec![true; views.len()];
        for i in 0..views.len() {
            let (Target::View(e), ViewKind::Point) = (views[i].0, views[i].1) else { continue };
            let Ok((_, v, LightEntity::Point { light_entity, .. })) = shadow_views.get(e) else { continue };
            match leader_of.get(light_entity).copied() {
                None => {
                    leader_of.insert(*light_entity, i);
                    let r = point_lights.get(*light_entity).map_or(1.0e4, |(_, l)| if l.range > 0.0 { l.range } else { 1.0e4 });
                    let c = v.world_from_view.translation();
                    views[i].2 = [
                        Vec4::new(-1.0, 0.0, 0.0, c.x + r),
                        Vec4::new(1.0, 0.0, 0.0, r - c.x),
                        Vec4::new(0.0, -1.0, 0.0, c.y + r),
                        Vec4::new(0.0, 1.0, 0.0, r - c.y),
                        Vec4::new(0.0, 0.0, -1.0, c.z + r),
                        Vec4::new(0.0, 0.0, 1.0, r - c.z),
                    ];
                    faces.insert(e, vec![e]);
                }
                Some(li) => {
                    keep[i] = false;
                    // a face drawing every caster (cache off / light moving) -> the shared selection does too
                    if views[i].3 == Casters::All {
                        views[li].3 = Casters::All;
                    }
                    if let Target::View(le) = views[li].0
                        && let Some(f) = faces.get_mut(&le)
                    {
                        f.push(e);
                    }
                }
            }
        }
        let mut k = keep.into_iter();
        views.retain(|_| k.next().unwrap_or(true));
    }
    for (leader, fs) in &faces {
        for (slot, f) in fs.iter().enumerate() {
            st.face_leader.insert(*f, (*leader, slot));
        }
    }

    // ---- shadow view uniforms + pipelines
    if views.iter().any(|v| v.1 != ViewKind::Main) && !pipelines.draw.contains_key(&DrawKey::ShadowImpostor) {
        let rp = draw_pipeline(&device, pipelines, DrawKey::ShadowImpostor);
        pipelines.draw.insert(DrawKey::ShadowImpostor, rp);
    }
    for (target, kind, planes, _) in &views {
        if *kind == ViewKind::Main {
            continue;
        }
        let entity = match target {
            Target::View(e) | Target::Cache(_, e) => e,
        };
        let Ok((_, view, _)) = shadow_views.get(*entity) else { continue };
        let bill = match kind {
            // Billboards face the light: direction towards it for cascades, its position for spots.
            ViewKind::Directional => view.world_from_view.back().as_vec3().extend(0.0),
            _ => view.world_from_view.translation().extend(1.0),
        };
        let vg = match target {
            Target::View(e) => view_gpu(&mut st.views, &device, *e, *kind, frame),
            Target::Cache(k, _) => match st.cache.get_mut(k) {
                Some(c) => &mut c.gpu,
                None => continue,
            },
        };
        let bytes = view_uniform(
            &clip_from_world(view),
            &main_lod,
            settings.threshold_px * settings.shadow_threshold_scale.max(1.0),
            planes,
            &lights,
            0.0,
            Vec3::ZERO,
            (Vec4::ZERO, Vec4::ZERO),
            [settings.frustum_culling as u32, 0, settings.indexed as u32, if *kind == ViewKind::Directional { 1 } else { 2 }],
            Vec3::NEG_Z,
            bill,
            [0, 0, 0, 0],
            &HizUniform::default(),
        );
        vg.card_view = CardView::new(&main_lod, settings.threshold_px * settings.shadow_threshold_scale.max(1.0), bill);
        queue.write_buffer(&vg.view_uniform, 0, &bytes);
        // the other faces of a point light: own matrices, the leader's planes (unused when drawing)
        let others: &[Entity] = match target {
            Target::View(e) => faces.get(e).map_or(&[], |f| &f[1..]),
            Target::Cache(..) => &[],
        };
        vg.face_views.truncate(others.len());
        while vg.face_views.len() < others.len() {
            vg.face_views.push(device.create_buffer(&BufferDescriptor {
                label: Some("we_clusters_face_view"),
                size: VIEW_BYTES,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        for (f, buf) in others.iter().zip(&vg.face_views) {
            let Ok((_, fv, _)) = shadow_views.get(*f) else { continue };
            let bytes = view_uniform(
                &clip_from_world(fv),
                &main_lod,
                settings.threshold_px * settings.shadow_threshold_scale.max(1.0),
                planes,
                &lights,
                0.0,
                Vec3::ZERO,
                (Vec4::ZERO, Vec4::ZERO),
                [settings.frustum_culling as u32, 0, settings.indexed as u32, 2],
                Vec3::NEG_Z,
                bill,
                [0, 0, 0, 0],
                &HizUniform::default(),
            );
            queue.write_buffer(buf, 0, &bytes);
        }
    }

    // ---- batches per view
    let mut slot = 0u32;
    for (target, kind, planes, casters) in &views {
        let (kind, casters) = (*kind, *casters);
        let (vg, did, entity) = match target {
            Target::View(e) => (st.views.get_mut(e), e.to_bits(), Some(*e)),
            Target::Cache(k, _) => (st.cache.get_mut(k).map(|c| &mut c.gpu), cache_id(k), None),
        };
        let Some(vg) = vg else { continue };
        vg.indexed = settings.indexed;
        vg.order.clear();
        let shadow = kind != ViewKind::Main;
        let mirror = vg.invert;
        let face_planes: Vec<[Vec4; 6]> = match target {
            Target::View(e) => faces.get(e).map_or(vec![], |f| f.iter().map(|f| shadow_views.get(*f).map_or([Vec4::W; 6], |(_, v, _)| frustum_planes(&clip_from_world(v)))).collect()),
            Target::Cache(..) => vec![],
        };
        for (key, instances) in &ex.batches {
            let Some(gpu) = gpu_assets.get(key.asset) else { continue };
            let visible: Vec<&InstanceCpu> = instances
                .iter()
                .filter(|i| {
                    !shadow
                        || (i.casts_shadows
                            && match casters {
                                Casters::All => true,
                                Casters::Dynamic => i.dynamic,
                                Casters::Static => !i.dynamic,
                            })
                })
                .filter(|i| !settings.frustum_culling || planes.iter().all(|p| p.truncate().dot(i.sphere.truncate()) + p.w >= -i.sphere.w))
                .collect();
            if visible.is_empty() {
                continue;
            }
            // Far models draw as their cards: chosen here, whole instances at a time, so their clusters never reach
            // the GPU selection. Meshes first, cards after them in the instance buffer.
            let atlas = settings.impostors.then(|| ex.atlases.get(&key.asset)).flatten().and_then(|(a, n)| {
                let (a, n) = (gpu_images.get(*a)?, gpu_images.get(*n)?);
                (a.texture_descriptor.mip_level_count > 1 && n.texture_descriptor.mip_level_count > 1).then_some((a, n))
            });
            let waiting = atlas.is_none() && settings.impostors && ex.atlases_loading.contains(&key.asset);
            let card = gpu.impostor.as_ref().filter(|_| atlas.is_some() || waiting).and_then(|i| Some((i, i.card.as_ref()?)));
            let (mut cards, meshes): (Vec<&InstanceCpu>, Vec<&InstanceCpu>) =
                visible.into_iter().partition(|i| card.is_some_and(|(imp, c)| card_active(i, imp, c, &vg.card_view)));
            if waiting {
                cards.clear();
            }
            // near to far: a card hides the ones behind it before they are shaded
            cards.sort_by_cached_key(|i| i.sphere.truncate().distance_squared(vg.card_view.eye).to_bits());
            let n_mesh = meshes.len() as u64;
            let visible: Vec<&InstanceCpu> = meshes.into_iter().chain(cards).collect();
            let n = visible.len() as u64;
            if n == 0 {
                continue;
            }
            // Pipeline variant of this batch in this view (created once).
            let dk = if shadow {
                DrawKey::Shadow { double_sided: key.double_sided, indexed: settings.indexed, masked: key.masked, triplanar: key.triplanar }
            } else {
                let (format, samples, lut) = vg.pipeline_key;
                DrawKey::Main { format, samples, double_sided: key.double_sided, indexed: settings.indexed, masked: key.masked, triplanar: key.triplanar, invert: mirror, lut }
            };
            if !pipelines.draw.contains_key(&dk) {
                let rp = draw_pipeline(&device, pipelines, dk);
                pipelines.draw.insert(dk, rp);
            }
            if !shadow && key.masked {
                let pk = DrawKey::Prepass { format: vg.pipeline_key.0, samples: vg.pipeline_key.1, double_sided: key.double_sided, indexed: settings.indexed, invert: mirror };
                if !pipelines.draw.contains_key(&pk) {
                    let rp = draw_pipeline(&device, pipelines, pk);
                    pipelines.draw.insert(pk, rp);
                }
            }
            let bg = vg.batches.entry(*key).or_insert_with(|| new_batch(&device));
            grow_buffer(&device, &mut bg.instances, &mut bg.instance_cap, n, INSTANCE_BYTES, BufferUsages::STORAGE | BufferUsages::COPY_DST, "we_clusters_instances");
            grow_buffer(&device, &mut bg.impostors, &mut bg.impostor_cap, n, 4, BufferUsages::STORAGE | BufferUsages::COPY_DST, "we_clusters_impostors");
            let want_visible = (n_mesh * gpu.cluster_count as u64).min(settings.max_visible_clusters_per_batch.clamp(1, 1 << 20) as u64);
            grow_buffer(&device, &mut bg.visible, &mut bg.visible_cap, want_visible, 12, BufferUsages::STORAGE, "we_clusters_visible");
            let capacity = want_visible.min(bg.visible_cap) as u32;
            if vg.hiz_on {
                grow_buffer(&device, &mut bg.cands, &mut bg.cands_cap, want_visible.min(MAX_CANDIDATES), 8, BufferUsages::STORAGE, "we_clusters_cands");
            }
            if settings.indexed {
                // Grow to 1.25 × the last requested size (readback feedback), never shrink.
                // a cache view starts from what its shadow view needed when it drew every caster
                let src = match target {
                    Target::Cache(_, e) => demand.get(&(e.to_bits(), *key)).copied().unwrap_or(0),
                    Target::View(_) => 0,
                };
                let need = demand.get(&(did, *key)).copied().unwrap_or(0).max(src) as u64;
                let want = (need + need / 4).clamp(MIN_INDICES, max_indices);
                if bg.index.is_none() || want > bg.index_cap {
                    let cap = want.next_power_of_two().min(max_indices);
                    bg.index = Some(device.create_buffer(&BufferDescriptor {
                        label: Some("we_clusters_index"),
                        size: cap * 4,
                        usage: BufferUsages::STORAGE | BufferUsages::INDEX,
                        mapped_at_creation: false,
                    }));
                    bg.index_cap = cap;
                }
            }

            let mut ib = Bytes::default();
            for i in &visible {
                ib.m4(&i.world_from_mesh).m4(&i.mesh_from_world).v4(i.color);
                ib.f(i.max_scale).u(i.mat_base).u(i.mat_count).u(i.receives_shadows as u32 | i.card);
            }
            queue.write_buffer(&bg.instances, 0, &ib.0);
            if n > n_mesh {
                queue.write_buffer(&bg.impostors, 0, &(n_mesh as u32..n as u32).flat_map(u32::to_le_bytes).collect::<Vec<u8>>());
            }

            // Material textures (bind group 2): 2D-array views of the batch's images; missing or still
            // loading maps -> neutral 1×1 (white / flat normal).
            let no_tex = settings.debug_flags & 2 != 0;
            let iso = settings.debug_flags & 8 != 0;
            let tex_id = |id: Option<AssetId<Image>>| id.filter(|_| !no_tex).and_then(|id| gpu_images.get(id)).map(|g| g.texture.id());
            let mat_key = key_of(&(key.textures.map(tex_id), iso));
            let view_of = |id: Option<AssetId<Image>>, fallback: &TextureView| -> TextureView {
                id.filter(|_| !no_tex).and_then(|id| gpu_images.get(id))
                    .map(|g| g.texture.create_view(&TextureViewDescriptor { dimension: Some(TextureViewDimension::D2Array), ..default() }))
                    .unwrap_or_else(|| fallback.clone())
            };
            if bg.material_bg.is_none() || bg.mat_key != mat_key {
            bg.mat_key = mat_key;
            let tv = [
                view_of(key.textures[0], &pipelines.white_view),
                view_of(key.textures[1], &pipelines.flat_normal_view),
                view_of(key.textures[2], &pipelines.white_view),
                view_of(key.textures[3], &pipelines.white_view),
            ];
            bg.material_bg = Some(device.create_bind_group(
                "we_clusters_material_bg",
                &pipelines.material_layout,
                &[
                    BindGroupEntry { binding: 0, resource: BindingResource::TextureView(&tv[0]) },
                    BindGroupEntry { binding: 1, resource: BindingResource::TextureView(&tv[1]) },
                    BindGroupEntry { binding: 2, resource: BindingResource::TextureView(&tv[2]) },
                    BindGroupEntry { binding: 3, resource: BindingResource::TextureView(&tv[3]) },
                    BindGroupEntry {
                        binding: 4,
                        resource: BindingResource::Sampler(if iso { &pipelines.material_sampler_iso } else { &pipelines.material_sampler }),
                    },
                ],
            ));
            }

            // Impostor atlas (bind group 3) when the asset has one and both mipped images are on the GPU.
            let (mut imp_sphere, mut imp_grid) = (Vec4::ZERO, Vec4::ZERO);
            let mut atlas_key = 0;
            if let (Some(imp), Some((ga, gn))) = (&gpu.impostor, atlas) {
                imp_sphere = imp.centre.extend(imp.radius);
                imp_grid = Vec4::new(imp.grid as f32, imp.tile as f32, imp.atlas_width as f32, imp.atlas_height as f32);
                atlas_key = key_of(&(ga.texture.id(), gn.texture.id(), ga.sampler.id())) | 1;
                if bg.atlas_bg.is_none() || bg.atlas_key != atlas_key {
                bg.atlas_bg = Some(device.create_bind_group(
                    "we_clusters_atlas_bg",
                    &pipelines.atlas_layout,
                    &[
                        BindGroupEntry { binding: 0, resource: BindingResource::TextureView(&ga.texture_view) },
                        BindGroupEntry { binding: 1, resource: BindingResource::TextureView(&gn.texture_view) },
                        BindGroupEntry { binding: 2, resource: BindingResource::Sampler(&ga.sampler) },
                    ],
                ));
                }
            }
            if atlas_key == 0 {
                bg.atlas_bg = None;
            }
            bg.atlas_key = atlas_key;
            let mut bb = Bytes::default();
            bb.v4(gpu.pos_origin.extend(0.0))
                .v4(gpu.pos_step.extend(0.0))
                .u(gpu.cluster_count)
                .u(n as u32)
                .u(capacity)
                .u(if settings.indexed { bg.index_cap as u32 } else { 0 })
                .v4(imp_sphere)
                .v4(imp_grid)
                .u(gpu.attr_first.unwrap_or(u32::MAX))
                .u(gpu.impostor_slot)
                .u(gpu.finest_level)
                .u(gpu.evictable as u32 * settings.stream_keep_feedback as u32)
                .v4(Vec4::new(gpu.uv_origin.x, gpu.uv_origin.y, gpu.uv_step.x, gpu.uv_step.y));
            let card = card.filter(|_| atlas_key != 0);
            bb.u(gpu.outline_first).u(card.is_some() as u32).u(0).u(0);
            match card {
                Some((_, c)) => bb.v4(Vec4::new(c.roughness, c.metallic, c.reflectance, c.reach)).v4(c.emissive.extend(c.px_limit)),
                None => bb.v4(Vec4::ZERO).v4(Vec4::ZERO),
            };
            debug_assert_eq!(bb.0.len() as u64, BATCH_BYTES);
            queue.write_buffer(&bg.batch_uniform, 0, &bb.0);
            let mut ab = Bytes::default();
            ab.u(0).u(1).u(0).u(0).u(0); // drawIndexedIndirect
            ab.u(0).u(0).u(1); // dispatch (expand)
            ab.u(gpu.max_cluster_triangles * 3).u(0).u(0).u(0); // drawIndirect (v1 path)
            ab.u(if card.is_some() { 48 } else { 6 }).u(0).u(0).u(0); // drawIndirect (impostors: 8 strips or a square)
            ab.u(0).u(0).u(u32::MAX).u(0).u(0).u(0).u((n - n_mesh) as u32).u(0); // counters (cards are listed already)
            ab.u(0).u(0).u(0).u(0); // streaming feedback (want, keep), occlusion stats (late, culled triangles)
            ab.u(0).u(1).u(0).u(0).u(0); // drawIndexedIndirect (late pass)
            ab.u(0).u(0).u(0); // expand range, early slots
            ab.u(0).u(1).u(1).u(0); // dispatch (select_late), pad
            debug_assert_eq!(ab.0.len() as u64, ARGS_BYTES);
            queue.write_buffer(&bg.args, 0, &ab.0);

            let bg_key = key_of(&(
                [gpu.clusters.id(), bg.instances.id(), vg.view_uniform.id(), bg.batch_uniform.id(), bg.visible.id(), bg.args.id(), bg.impostors.id()],
                [gpu.vertices.id(), gpu.indices.id(), st.materials.as_ref().unwrap().id()],
                bg.index.as_ref().map(|b| b.id()),
                settings.indexed,
                vg.face_views.iter().map(|b| b.id()).collect::<Vec<_>>(),
                (bg.cands.id(), vg.hiz.as_ref().filter(|_| vg.hiz_on).map(|h| h.view.id())),
            ));
            if bg.select_bg.is_none() || bg.draw_bg.is_none() || bg.bg_key != bg_key {
            bg.bg_key = bg_key;
            bg.select_bg = Some(device.create_bind_group(
                "we_clusters_select_bg",
                &pipelines.select_layout,
                &[
                    BindGroupEntry { binding: 0, resource: gpu.clusters.as_entire_binding() },
                    BindGroupEntry { binding: 1, resource: bg.instances.as_entire_binding() },
                    BindGroupEntry { binding: 2, resource: vg.view_uniform.as_entire_binding() },
                    BindGroupEntry { binding: 3, resource: bg.batch_uniform.as_entire_binding() },
                    BindGroupEntry { binding: 4, resource: bg.visible.as_entire_binding() },
                    BindGroupEntry { binding: 5, resource: bg.args.as_entire_binding() },
                    BindGroupEntry { binding: 6, resource: bg.impostors.as_entire_binding() },
                    BindGroupEntry {
                        binding: 7,
                        resource: BindingResource::TextureView(vg.hiz.as_ref().filter(|_| vg.hiz_on).map_or(&pipelines.dummy_hiz_view, |h| &h.view)),
                    },
                    BindGroupEntry { binding: 8, resource: bg.cands.as_entire_binding() },
                ],
            ));
            bg.expand_bg = match (&bg.index, settings.indexed) {
                (Some(index), true) => Some(device.create_bind_group(
                    "we_clusters_expand_bg",
                    &pipelines.expand_layout,
                    &[
                        BindGroupEntry { binding: 0, resource: gpu.clusters.as_entire_binding() },
                        BindGroupEntry { binding: 1, resource: bg.visible.as_entire_binding() },
                        BindGroupEntry { binding: 2, resource: bg.args.as_entire_binding() },
                        BindGroupEntry { binding: 3, resource: gpu.indices.as_entire_binding() },
                        BindGroupEntry { binding: 4, resource: index.as_entire_binding() },
                    ],
                )),
                _ => None,
            };
            let draw_bg = |view: &Buffer| {
                device.create_bind_group(
                    "we_clusters_draw_bg",
                    &pipelines.draw_layout,
                    &[
                        BindGroupEntry { binding: 0, resource: gpu.clusters.as_entire_binding() },
                        BindGroupEntry { binding: 1, resource: bg.instances.as_entire_binding() },
                        BindGroupEntry { binding: 2, resource: view.as_entire_binding() },
                        BindGroupEntry { binding: 3, resource: bg.batch_uniform.as_entire_binding() },
                        BindGroupEntry { binding: 4, resource: bg.visible.as_entire_binding() },
                        BindGroupEntry { binding: 5, resource: gpu.vertices.as_entire_binding() },
                        BindGroupEntry { binding: 6, resource: gpu.indices.as_entire_binding() },
                        BindGroupEntry { binding: 7, resource: bg.impostors.as_entire_binding() },
                        BindGroupEntry { binding: 8, resource: st.materials.as_ref().unwrap().as_entire_binding() },
                    ],
                )
            };
            let main_bg = draw_bg(&vg.view_uniform);
            let face_bgs: Vec<BindGroup> = vg.face_views.iter().map(draw_bg).collect();
            bg.draw_bg = Some(main_bg);
            bg.face_draw_bgs = face_bgs;
            }
            bg.dispatch = UVec2::new(gpu.cluster_count.div_ceil(WORKGROUP), n_mesh as u32);
            bg.stats_slot = Some(slot);
            bg.faces = face_planes.iter().enumerate().fold(if face_planes.is_empty() { !0 } else { 0 }, |m, (i, f)| {
                m | (visible.iter().any(|v| f.iter().all(|p| p.truncate().dot(v.sphere.truncate()) + p.w >= -v.sphere.w)) as u8) << i
            });
            slot += 1;
            meta.slots.push(((did, *key), if shadow { SlotKind::Shadow } else if mirror { SlotKind::Mirror } else if vg.hiz_on { SlotKind::MainHiz } else { SlotKind::Main }));
            vg.order.push(*key);
            if kind == ViewKind::Main && !mirror {
                if st.timing_view.is_none() {
                    st.timing_view = entity;
                }
                meta.batches += 1;
                meta.instances_in_frustum += n as u32;
                meta.clusters_tested += n * gpu.cluster_count as u64;
            }
        }
        if kind != ViewKind::Main && !vg.order.is_empty() {
            meta.shadow_views += 1;
        }
        if vg.hiz_on && !vg.order.is_empty() {
            meta.hiz_views += 1;
        }
    }
    st.views.retain(|_, v| v.seen == frame);
    meta.timed = st.timing.is_some() && st.timing_view.is_some();
    meta.hiz_timed = meta.timed && st.timing_view.and_then(|e| st.views.get(&e)).is_some_and(|v| v.hiz_on);
    meta.period_ns = st.timing.as_ref().map_or(0.0, |t| t.period_ns);

    // Stats readback: a free ring buffer large enough for this frame's slots (skip the frame if none).
    if slot > 0 {
        let mk = |slots: u32| {
            device.create_buffer(&BufferDescriptor {
                label: Some("we_clusters_stats_readback"),
                size: TS_BYTES + slots as u64 * ARGS_BYTES,
                usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let slots_pow2 = slot.next_power_of_two().max(8);
        let free = st.readbacks.iter().position(|r| r.state.load(Ordering::Acquire) == 0 && r.slots >= slot);
        let idx = match free {
            Some(i) => Some(i),
            None if st.readbacks.len() < READBACK_RING => {
                st.readbacks.push(Readback { buffer: mk(slots_pow2), slots: slots_pow2, state: Arc::new(AtomicU32::new(0)) });
                Some(st.readbacks.len() - 1)
            }
            // Replace a free-but-too-small buffer, if any.
            None => st.readbacks.iter().position(|r| r.state.load(Ordering::Acquire) == 0).map(|i| {
                st.readbacks[i].buffer = mk(slots_pow2);
                st.readbacks[i].slots = slots_pow2;
                i
            }),
        };
        if let Some(i) = idx {
            st.readbacks[i].state.store(1, Ordering::Release);
            st.frame_readback = Some((i, slot, meta));
        }
    }
}

fn new_batch(device: &RenderDevice) -> BatchGpu {
    let small =
        |label: &'static str| device.create_buffer(&BufferDescriptor { label: Some(label), size: 16, usage: BufferUsages::STORAGE, mapped_at_creation: false });
    BatchGpu {
        batch_uniform: device.create_buffer(&BufferDescriptor {
            label: Some("we_clusters_batch"),
            size: BATCH_BYTES,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }),
        instances: small("we_clusters_instances"),
        instance_cap: 0,
        visible: small("we_clusters_visible"),
        visible_cap: 0,
        impostors: small("we_clusters_impostors"),
        impostor_cap: 0,
        index: None,
        index_cap: 0,
        args: device.create_buffer(&BufferDescriptor {
            label: Some("we_clusters_args"),
            size: ARGS_BYTES,
            usage: BufferUsages::STORAGE | BufferUsages::INDIRECT | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        }),
        cands: small("we_clusters_cands"),
        cands_cap: 0,
        late_args: device.create_buffer(&BufferDescriptor {
            label: Some("we_clusters_late_args"),
            size: 16,
            usage: BufferUsages::INDIRECT | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }),
        select_bg: None,
        expand_bg: None,
        draw_bg: None,
        face_draw_bgs: vec![],
        atlas_bg: None,
        material_bg: None,
        bg_key: 0,
        mat_key: 0,
        atlas_key: 0,
        dispatch: UVec2::ZERO,
        stats_slot: None,
        faces: !0,
    }
}

fn new_cache(device: &RenderDevice, blit_layout: &BindGroupLayout, size: u32, kind: ViewKind, frame: u64) -> CacheEntry {
    let texture = device.create_texture(&TextureDescriptor {
        label: Some("we_clusters_shadow_cache"),
        size: Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Depth32Float,
        usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&TextureViewDescriptor { label: Some("we_clusters_shadow_cache"), ..default() });
    let blit_bg = device.create_bind_group("we_clusters_cache_blit_bg", blit_layout, &[BindGroupEntry { binding: 0, resource: BindingResource::TextureView(&view) }]);
    CacheEntry {
        texture,
        view,
        blit_bg,
        size,
        matrix: Mat4::ZERO,
        last_matrix: Mat4::ZERO,
        moving: false,
        valid: false,
        version: 0,
        seen: frame,
        gpu: new_view_gpu(device, kind, frame),
    }
}

fn new_view_gpu(device: &RenderDevice, kind: ViewKind, frame: u64) -> ViewGpu {
    ViewGpu {
        kind,
        card_view: CardView::default(),
        view_uniform: device.create_buffer(&BufferDescriptor {
            label: Some("we_clusters_view"),
            size: VIEW_BYTES,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }),
        lights_uniform: None,
        lights_bg: None,
        batches: HashMap::default(),
        order: vec![],
        pipeline_key: (TextureFormat::Rgba16Float, 1, false),
        indexed: true,
        invert: false,
        seen: frame,
        hiz_on: false,
        hiz: None,
        selected: AtomicU64::new(0),
        face_views: vec![],
    }
}

fn view_gpu<'a>(views: &'a mut HashMap<Entity, ViewGpu>, device: &RenderDevice, entity: Entity, kind: ViewKind, frame: u64) -> &'a mut ViewGpu {
    let vg = views.entry(entity).or_insert_with(|| new_view_gpu(device, kind, frame));
    vg.kind = kind;
    vg.seen = frame;
    vg
}

#[allow(clippy::too_many_arguments)]
fn view_uniform(
    clip_from_world: &Mat4,
    lod: &LodParams,
    threshold: f32,
    planes: &[Vec4; 6],
    lights: &SceneLights,
    exposure: f32,
    ambient: Vec3,
    (fog_color, fog_params): (Vec4, Vec4),
    flags: [u32; 4],
    forward: Vec3,
    bill: Vec4,
    post: [u32; 4],
    hiz: &HizUniform,
) -> Vec<u8> {
    let mut b = Bytes::default();
    b.m4(clip_from_world).v4(lod.eye.extend(1.0)).v4(Vec4::new(lod.proj_scale, lod.viewport_h, lod.znear, threshold.max(0.01)));
    for p in planes {
        b.v4(*p);
    }
    b.v4(lights.dir_to_light.extend(0.0)).v4((lights.dir_color * exposure).extend(0.0)).v4(ambient.extend(0.0)).v4(fog_color).v4(fog_params);
    for f in flags {
        b.u(f);
    }
    b.v4(forward.extend(0.0)).v4(bill);
    b.u(post[0]).u(post[1]).u(post[2]).u(post[3]);
    b.m4(&hiz.prev_view).m4(&hiz.cur_view).v4(hiz.prev_proj).v4(hiz.cur_proj);
    for f in hiz.flags {
        b.u(f);
    }
    b.v4(hiz.size);
    debug_assert_eq!(b.0.len() as u64, VIEW_BYTES);
    b.0
}

/// The shading directional light (Bevy's sort order; the first one with shadows, else the first) with
/// its first shadow layer, and up to 8 point/spot lights with their shadow layers (and spot matrices).
/// Layers follow Bevy 0.20's `prepare_lights`: directional cascades first (one camera assumed), then
/// spot maps at `cascades + clustered light index − point light count`; point cubes in their own texture at
/// `clustered light index × 6 + face` (shadowed point lights come first in Bevy's order).
fn scene_lights(
    dir_lights: &Query<(Entity, &ExtractedDirectionalLight)>,
    point_lights: &Query<(Entity, &ExtractedPointLight)>,
    shadow_views: &ShadowViewQuery,
    cluster_meta: Option<&GlobalClusterableObjectMeta>,
    shadows: bool,
) -> SceneLights {
    let mut out = SceneLights { dir_to_light: Vec3::Y, ..default() };
    let mut dirs: Vec<(Entity, &ExtractedDirectionalLight)> = dir_lights.iter().collect();
    dirs.sort_by_key(|(e, l)| (l.volumetric, l.shadow_maps_enabled, *e));
    let cascades_of = |l: &ExtractedDirectionalLight| if l.shadow_maps_enabled { l.cascade_shadow_config.bounds.len().min(MAX_CASCADES) } else { 0 };
    let total_cascades: usize = dirs.iter().map(|(_, l)| cascades_of(l)).sum();
    let chosen = dirs.iter().position(|(_, l)| l.shadow_maps_enabled).or(if dirs.is_empty() { None } else { Some(0) });
    if let Some(i) = chosen {
        let (e, l) = dirs[i];
        out.dir_to_light = l.transform.back().as_vec3();
        out.dir_color = l.color.to_vec3() * l.illuminance;
        if shadows && l.shadow_maps_enabled {
            out.dir_entity = Some(e);
            out.dir_layer_base = dirs[..i].iter().map(|(_, l)| cascades_of(l)).sum::<usize>() as u32;
            out.dir_bias = Vec2::new(l.shadow_depth_bias, l.shadow_normal_bias);
            out.dir_bounds = l.cascade_shadow_config.bounds.clone();
        }
    }
    let point_count = point_lights.iter().filter(|(_, l)| l.spot_light_angles.is_none()).count() as i64;
    let mut spot_views: HashMap<Entity, Mat4> = HashMap::default();
    let mut point_faces: HashMap<Entity, u32> = HashMap::default();
    for (_, v, le) in shadow_views {
        match le {
            LightEntity::Spot { light_entity } => {
                spot_views.insert(*light_entity, clip_from_world(v));
            }
            LightEntity::Point { light_entity, .. } => *point_faces.entry(*light_entity).or_default() += 1,
            _ => {}
        }
    }
    let mut lights: Vec<(Entity, &ExtractedPointLight)> = point_lights.iter().collect();
    // Shadowed spot lights first (the flashlight matters most), then shadowed point lights, then by entity.
    lights.sort_by_key(|(e, l)| (!(l.spot_light_angles.is_some() && l.shadow_maps_enabled), !l.shadow_maps_enabled, *e));
    for (e, l) in lights.into_iter().take(MAX_POINT_LIGHTS) {
        let mut p = PointGpu {
            pos: l.transform.translation().extend(1.0 / (l.range * l.range).max(1e-8)),
            color: l.color.to_vec3() * l.intensity,
            spot: false,
            forward: l.transform.forward().as_vec3(),
            layer: -1.0,
            params: Vec4::ZERO,
            shadow_from_world: Mat4::ZERO,
        };
        if let Some((inner, outer)) = l.spot_light_angles {
            let cos_outer = outer.cos();
            let scale = 1.0 / (inner.cos() - cos_outer).max(1e-4);
            p.spot = true;
            p.params = Vec4::new(scale, -cos_outer * scale, l.shadow_depth_bias, l.shadow_normal_bias);
            if shadows
                && l.shadow_maps_enabled
                && let Some(m) = spot_views.get(&e)
                && let Some(idx) = cluster_meta.and_then(|c| c.entity_to_index.get(&e))
            {
                let layer = total_cascades as i64 + *idx as i64 - point_count;
                if layer >= 0 {
                    p.layer = layer as f32;
                    p.shadow_from_world = *m;
                }
            }
        } else {
            p.params = Vec4::new(l.shadow_map_near_z, 0.0, l.shadow_depth_bias, l.shadow_normal_bias);
            if shadows
                && l.shadow_maps_enabled
                && point_faces.get(&e) == Some(&6)
                && let Some(idx) = cluster_meta.and_then(|c| c.entity_to_index.get(&e))
            {
                p.layer = (*idx * 6) as f32;
            }
        }
        out.points.push(p);
    }
    out
}

// ---------------------------------------------------------------- Core3d passes

/// Select → finalize → (indexed) expand for every active batch of a view, in one compute pass
/// (WebGPU orders the dispatches; each one is its own usage scope).
fn encode_select(ctx: &mut RenderContext, p: &Pipelines, vg: &ViewGpu, timed: Option<&Timing>) {
    encode_select_many(ctx, p, &[vg], timed);
}

/// Like [`encode_select`] for several views in one compute pass (dispatches stay ordered per view).
fn encode_select_many(ctx: &mut RenderContext, p: &Pipelines, vgs: &[&ViewGpu], timed: Option<&Timing>) {
    let mut pass = ctx.command_encoder().begin_compute_pass(&ComputePassDescriptor {
        label: Some("we_clusters_select"),
        timestamp_writes: timed.map(|t| wgpu::ComputePassTimestampWrites {
            query_set: &t.queries,
            beginning_of_pass_write_index: Some(0),
            end_of_pass_write_index: Some(1),
        }),
    });
    pass.set_pipeline(&p.select);
    for vg in vgs {
        for key in &vg.order {
            let b = &vg.batches[key];
            let Some(bg) = b.select_bg.as_ref() else { continue };
            pass.set_bind_group(0, Some(&**bg), &[]);
            pass.dispatch_workgroups(b.dispatch.x, b.dispatch.y, 1);
        }
    }
    pass.set_pipeline(&p.finalize);
    for vg in vgs {
        for key in &vg.order {
            let Some(bg) = vg.batches[key].select_bg.as_ref() else { continue };
            pass.set_bind_group(0, Some(&**bg), &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
    }
    pass.set_pipeline(&p.expand);
    for vg in vgs.iter().filter(|v| v.indexed) {
        for key in &vg.order {
            let b = &vg.batches[key];
            let Some(bg) = b.expand_bg.as_ref() else { continue };
            pass.set_bind_group(0, Some(&**bg), &[]);
            pass.dispatch_workgroups_indirect(&b.args, ARGS_DISPATCH_EXPAND);
        }
    }
}

/// The draws of one view: clusters (indexed or not) then impostor billboards.
/// `late`: the second draw of occlusion culling (clusters `select_late` found visible; no impostors).
fn encode_draws<'a>(pass: &mut TrackedRenderPass<'a>, p: &'a Pipelines, vg: &'a ViewGpu, shadow: bool, face: usize, late: bool) {
    let indexed_args = if late { ARGS_DRAW_LATE } else { ARGS_DRAW_INDEXED };
    // point-light face slot 1..: the same selection drawn with that face's view uniform
    let draw_bg = |b: &'a BatchGpu| if face == 0 { b.draw_bg.as_ref() } else { b.face_draw_bgs.get(face - 1) };
    // Depth pre-pass of the alpha-masked batches (main views).
    if !shadow {
        for key in vg.order.iter().filter(|k| k.masked) {
            let b = &vg.batches[key];
            let (Some(bg), Some(mbg)) = (b.draw_bg.as_ref(), b.material_bg.as_ref()) else { continue };
            let k = DrawKey::Prepass { format: vg.pipeline_key.0, samples: vg.pipeline_key.1, double_sided: key.double_sided, indexed: vg.indexed, invert: vg.invert };
            let Some(pipe) = p.draw.get(&k) else { continue };
            pass.set_render_pipeline(pipe);
            pass.set_bind_group(0, bg, &[]);
            pass.set_bind_group(1, &p.empty_bg, &[]);
            pass.set_bind_group(2, mbg, &[]);
            if vg.indexed {
                let Some(index) = b.index.as_ref() else { continue };
                pass.set_index_buffer(index.slice(..), IndexFormat::Uint32);
                pass.draw_indexed_indirect(&b.args, indexed_args);
            } else {
                pass.draw_indirect(&b.args, ARGS_DRAW);
            }
        }
    }
    for key in &vg.order {
        let b = &vg.batches[key];
        if b.faces >> face & 1 == 0 {
            continue;
        }
        let (Some(bg), Some(mbg)) = (draw_bg(b), b.material_bg.as_ref()) else { continue };
        let k = if shadow {
            DrawKey::Shadow { double_sided: key.double_sided, indexed: vg.indexed, masked: key.masked, triplanar: key.triplanar }
        } else {
            let (format, samples, lut) = vg.pipeline_key;
            DrawKey::Main { format, samples, double_sided: key.double_sided, indexed: vg.indexed, masked: key.masked, triplanar: key.triplanar, invert: vg.invert, lut }
        };
        let Some(pipe) = p.draw.get(&k) else { continue };
        pass.set_render_pipeline(pipe);
        pass.set_bind_group(0, bg, &[]);
        if shadow {
            if key.masked {
                pass.set_bind_group(1, &p.empty_bg, &[]);
                pass.set_bind_group(2, mbg, &[]);
            }
        } else {
            let Some(lbg) = vg.lights_bg.as_ref() else { continue };
            pass.set_bind_group(1, lbg, &[]);
            pass.set_bind_group(2, mbg, &[]);
        }
        if vg.indexed {
            let Some(index) = b.index.as_ref() else { continue };
            pass.set_index_buffer(index.slice(..), IndexFormat::Uint32);
            pass.draw_indexed_indirect(&b.args, indexed_args);
        } else {
            pass.draw_indirect(&b.args, ARGS_DRAW);
        }
    }
    if late {
        return;
    }
    let k = if shadow { DrawKey::ShadowImpostor } else { DrawKey::Impostor { format: vg.pipeline_key.0, samples: vg.pipeline_key.1, lut: vg.pipeline_key.2 } };
    let Some(pipe) = p.draw.get(&k) else { return };
    for key in &vg.order {
        let b = &vg.batches[key];
        let (Some(bg), Some(abg), Some(mbg)) = (draw_bg(b), b.atlas_bg.as_ref(), b.material_bg.as_ref()) else { continue };
        if b.faces >> face & 1 == 0 {
            continue;
        }
        pass.set_render_pipeline(pipe);
        pass.set_bind_group(0, bg, &[]);
        if shadow {
            pass.set_bind_group(1, &p.empty_bg, &[]);
            pass.set_bind_group(2, &p.empty_bg, &[]);
        } else {
            let Some(lbg) = vg.lights_bg.as_ref() else { continue };
            pass.set_bind_group(1, lbg, &[]);
            pass.set_bind_group(2, mbg, &[]);
        }
        pass.set_bind_group(3, abg, &[]);
        pass.draw_indirect(&b.args, ARGS_DRAW_IMPOSTORS);
    }
}

fn copy_stats(ctx: &mut RenderContext, st: &ClusterGpu, vg: &ViewGpu) {
    let Some((ri, _, _)) = st.frame_readback.as_ref() else { return };
    let rb = &st.readbacks[*ri].buffer;
    let enc = ctx.command_encoder();
    for key in &vg.order {
        if let Some(s) = vg.batches[key].stats_slot {
            enc.copy_buffer_to_buffer(&vg.batches[key].args, 0, rb, TS_BYTES + s as u64 * ARGS_BYTES, ARGS_BYTES);
        }
    }
}

/// The shadow views a Core3d run covers: this camera's directional cascades, or the spot/point view whose
/// root schedule runs.
fn shadow_list(entity: Entity, view_lights: Option<&ViewLightEntities>, is_shadow: bool) -> Vec<Entity> {
    let mut list: Vec<Entity> = vec![];
    if is_shadow {
        list.push(entity);
    }
    if let Some(vl) = view_lights {
        list.extend(vl.lights.iter().copied());
    }
    list
}

/// Before Bevy's shadow passes: for cached shadow views, re-render the static casters into the cache
/// (rebuild frames) and blit the cache into Bevy's map (this consumes the map's clear, so Bevy's mesh
/// casters and the dynamic cluster casters then load and draw on top).
fn cluster_shadow_cache_pass(
    view: ViewQuery<(Entity, Option<&ViewLightEntities>, Has<ShadowView>)>,
    shadow_views: Query<&ShadowView>,
    st: Res<ClusterGpu>,
    mut ctx: RenderContext,
) {
    let (Some(p), Some((_, blit))) = (st.pipelines.as_ref(), st.cache_blit.as_ref()) else { return };
    let (entity, view_lights, is_shadow) = view.into_inner();
    for e in shadow_list(entity, view_lights, is_shadow) {
        let Some((key, mode)) = st.cache_use.get(&e) else { continue };
        // Direct: every caster is drawn into Bevy's map this frame; blitting the cache (an older matrix, or never
        // filled) would leave stale depth under it and cost a full-map pass per view (ADR 0023)
        if *mode == CacheMode::Direct {
            continue;
        }
        let (Some(c), Ok(sv)) = (st.cache.get(key), shadow_views.get(e)) else { continue };
        if *mode == CacheMode::Rebuild {
            if !c.gpu.order.is_empty() {
                encode_select(&mut ctx, p, &c.gpu, None);
            }
            let mut pass = ctx.begin_tracked_render_pass(RenderPassDescriptor {
                label: Some("we_clusters_shadow_cache"),
                color_attachments: &[],
                depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                    view: &c.view,
                    depth_ops: Some(Operations { load: LoadOp::Clear(0.0), store: StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if !c.gpu.order.is_empty() {
                encode_draws(&mut pass, p, &c.gpu, true, 0, false);
            }
        }
        if *mode == CacheMode::Rebuild && !c.gpu.order.is_empty() {
            copy_stats(&mut ctx, &st, &c.gpu);
        }
        let mut pass = ctx.begin_tracked_render_pass(RenderPassDescriptor {
            label: Some("we_clusters_shadow_cache_blit"),
            color_attachments: &[],
            depth_stencil_attachment: Some(sv.depth_attachment.get_attachment(StoreOp::Store)),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_render_pipeline(blit);
        pass.set_bind_group(0, &c.blit_bg, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// Shadow views: this camera's directional cascades, or the spot light whose root schedule runs.
fn cluster_shadow_pass(
    view: ViewQuery<(Entity, Option<&ViewLightEntities>, Has<ShadowView>)>,
    shadow_views: Query<&ShadowView>,
    st: Res<ClusterGpu>,
    mut ctx: RenderContext,
) {
    let Some(p) = st.pipelines.as_ref() else { return };
    let (entity, view_lights, is_shadow) = view.into_inner();
    for e in shadow_list(entity, view_lights, is_shadow) {
        // a point-light face draws its light's shared selection (made by whichever face runs first this frame)
        let (owner, face) = st.face_leader.get(&e).copied().unwrap_or((e, 0));
        let Some(vg) = st.views.get(&owner) else { continue };
        if vg.kind == ViewKind::Main || vg.order.is_empty() {
            continue;
        }
        let Ok(sv) = shadow_views.get(e) else { continue };
        let selected_now = vg.selected.swap(st.frame, Ordering::Relaxed) != st.frame;
        if selected_now {
            // Selecting each light in its own compute pass between the shadow render passes cost a GPU drain per
            // light (~1.5 ms each on Mac Chrome with 4 moving lamps): the first spot/point run of the frame selects
            // every spot light and point light still pending, in one compute pass.
            let mut batch: Vec<&ViewGpu> = vec![vg];
            if matches!(vg.kind, ViewKind::Spot | ViewKind::Point) {
                for other in st.views.values() {
                    if matches!(other.kind, ViewKind::Spot | ViewKind::Point)
                        && !other.order.is_empty()
                        && other.selected.swap(st.frame, Ordering::Relaxed) != st.frame
                    {
                        batch.push(other);
                    }
                }
            }
            encode_select_many(&mut ctx, p, &batch, None);
        }
        if vg.order.iter().any(|k| vg.batches[k].faces >> face & 1 != 0) {
            let mut pass = ctx.begin_tracked_render_pass(RenderPassDescriptor {
                label: Some("we_clusters_shadow"),
                color_attachments: &[],
                depth_stencil_attachment: Some(sv.depth_attachment.get_attachment(StoreOp::Store)),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            encode_draws(&mut pass, p, vg, true, face, false);
        }
        // stats of the shared selection: once, after its first draw (the args do not change after select)
        if face == 0 || selected_now {
            copy_stats(&mut ctx, &st, vg);
        }
    }
}

fn cluster_select_pass(view: ViewQuery<&ExtractedView>, st: Res<ClusterGpu>, mut ctx: RenderContext) {
    let Some(p) = st.pipelines.as_ref() else { return };
    let Some(vg) = st.views.get(&view.entity()) else { return };
    if vg.kind != ViewKind::Main || vg.order.is_empty() {
        return;
    }
    let timed = st.timing.as_ref().filter(|_| st.timing_view == Some(view.entity()));
    encode_select(&mut ctx, p, vg, timed);
}

fn cluster_draw_pass(
    view: ViewQuery<(&ExtractedCamera, &ViewTarget, &ViewDepthStencilTexture, Option<&MainPassResolutionOverride>)>,
    st: Res<ClusterGpu>,
    mut ctx: RenderContext,
) {
    let Some(p) = st.pipelines.as_ref() else { return };
    let Some(vg) = st.views.get(&view.entity()) else { return };
    if vg.kind != ViewKind::Main || vg.order.is_empty() {
        return;
    }
    let timed = st.timing.as_ref().filter(|_| st.timing_view == Some(view.entity()));
    let (camera, target, depth, resolution_override) = view.into_inner();
    // occlusion culling: `cluster_late_pass` will run for this view (the same conditions as there)
    let late = vg.hiz_on && vg.hiz.is_some() && p.hiz.is_some() && depth.attachment.depth_stencil_views().depth_only_view().is_some();
    {
        let mut color = target.get_color_attachment();
        if late {
            // MSAA: the late pass draws into the same target and resolves it, a resolve here would be thrown away
            color.resolve_target = None;
        }
        let color_attachments = [Some(color)];
        let mut pass = ctx.begin_tracked_render_pass(RenderPassDescriptor {
            label: Some("we_clusters_draw"),
            color_attachments: &color_attachments,
            depth_stencil_attachment: Some(depth.get_attachment(StoreOp::Store)),
            timestamp_writes: timed.map(|t| wgpu::RenderPassTimestampWrites {
                query_set: &t.queries,
                beginning_of_pass_write_index: Some(2),
                end_of_pass_write_index: Some(3),
            }),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if let Some(viewport) = Viewport::from_viewport_and_override(camera.viewport.as_ref(), resolution_override) {
            pass.set_camera_viewport(&viewport);
        }
        encode_draws(&mut pass, p, vg, false, 0, false);
    }
    if late {
        return; // the late pass finishes the counters
    }
    copy_stats(&mut ctx, &st, vg);
    if let (Some((ri, _, _)), Some(t)) = (st.frame_readback.as_ref(), timed) {
        let rb = &st.readbacks[*ri].buffer;
        let enc = ctx.command_encoder();
        enc.resolve_query_set(&t.queries, 0..4, &t.resolve, 0);
        enc.copy_buffer_to_buffer(&t.resolve, 0, rb, 0, 32);
    }
}

/// Occlusion culling, second half (ADR 0028), after Bevy's opaque pass: rebuild the view's depth pyramid from
/// this frame's depth (early cluster draw + opaque meshes), test the clusters the early selection deferred
/// against it and draw the visible ones. The pyramid stays for the next frame's early selection.
fn cluster_late_pass(
    view: ViewQuery<(&ExtractedCamera, &ViewTarget, &ViewDepthStencilTexture, Option<&MainPassResolutionOverride>)>,
    st: Res<ClusterGpu>,
    mut ctx: RenderContext,
) {
    let Some(p) = st.pipelines.as_ref() else { return };
    let Some(vg) = st.views.get(&view.entity()) else { return };
    if vg.kind != ViewKind::Main || vg.order.is_empty() || !vg.hiz_on {
        return;
    }
    let (Some(hv), Some(hp)) = (vg.hiz.as_ref(), p.hiz.as_ref()) else { return };
    let timed = st.timing.as_ref().filter(|_| st.timing_view == Some(view.entity()));
    let (camera, target, depth, resolution_override) = view.into_inner();
    let Some(depth_view) = depth.attachment.depth_stencil_views().depth_only_view() else { return };
    let ms = (depth.texture().sample_count() > 1) as usize;
    let reduce_bg = {
        let mut cached = hv.reduce_bg.lock().unwrap_or_else(|e| e.into_inner());
        match &*cached {
            Some((id, bg)) if *id == depth_view.id() => bg.clone(),
            _ => {
                let bg = ctx.render_device().create_bind_group(
                    "we_clusters_hiz_reduce_bg",
                    &hp.reduce_layout[ms],
                    &[
                        BindGroupEntry { binding: 0, resource: hv.params.as_entire_binding() },
                        BindGroupEntry { binding: 1, resource: BindingResource::TextureView(depth_view) },
                    ],
                );
                *cached = Some((depth_view.id(), bg.clone()));
                bg
            }
        }
    };
    {
        let enc = ctx.command_encoder();
        // pyramid: level 0 from the depth buffer, then 2 × 2 minima
        let last = hv.mips.len() - 1;
        for (i, mip) in hv.mips.iter().enumerate() {
            let mut pass = enc.begin_render_pass(&RenderPassDescriptor {
                label: Some("we_clusters_hiz"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: mip,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations { load: LoadOp::Clear(Default::default()), store: StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: timed.filter(|_| i == 0 || i == last).map(|t| wgpu::RenderPassTimestampWrites {
                    query_set: &t.queries,
                    beginning_of_pass_write_index: (i == 0).then_some(4),
                    end_of_pass_write_index: (i == last).then_some(5),
                }),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if i == 0 {
                pass.set_pipeline(&hp.reduce[ms]);
                pass.set_bind_group(0, &reduce_bg, &[]);
            } else {
                pass.set_pipeline(&hp.down);
                pass.set_bind_group(0, &hv.down_bgs[i - 1], &[]);
            }
            pass.draw(0..3, 0..1);
        }
        // the candidate counts become the indirect dispatch of `select_late`
        for key in &vg.order {
            let b = &vg.batches[key];
            enc.copy_buffer_to_buffer(&b.args, ARGS_DISPATCH_LATE, &b.late_args, 0, 12);
        }
        let mut pass = enc.begin_compute_pass(&ComputePassDescriptor {
            label: Some("we_clusters_select_late"),
            timestamp_writes: timed.map(|t| wgpu::ComputePassTimestampWrites {
                query_set: &t.queries,
                beginning_of_pass_write_index: Some(6),
                end_of_pass_write_index: None,
            }),
        });
        pass.set_pipeline(&p.select_late);
        for key in &vg.order {
            let b = &vg.batches[key];
            let Some(bg) = b.select_bg.as_ref() else { continue };
            pass.set_bind_group(0, Some(&**bg), &[]);
            pass.dispatch_workgroups_indirect(&b.late_args, 0);
        }
        pass.set_pipeline(&p.finalize_late);
        for key in &vg.order {
            let Some(bg) = vg.batches[key].select_bg.as_ref() else { continue };
            pass.set_bind_group(0, Some(&**bg), &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        pass.set_pipeline(&p.expand);
        for key in &vg.order {
            let b = &vg.batches[key];
            let Some(bg) = b.expand_bg.as_ref() else { continue };
            pass.set_bind_group(0, Some(&**bg), &[]);
            pass.dispatch_workgroups_indirect(&b.args, ARGS_DISPATCH_EXPAND);
        }
    }
    hv.built.store(st.frame, Ordering::Relaxed);
    {
        let color_attachments = [Some(target.get_color_attachment())];
        let mut pass = ctx.begin_tracked_render_pass(RenderPassDescriptor {
            label: Some("we_clusters_draw_late"),
            color_attachments: &color_attachments,
            depth_stencil_attachment: Some(depth.get_attachment(StoreOp::Store)),
            timestamp_writes: timed.map(|t| wgpu::RenderPassTimestampWrites {
                query_set: &t.queries,
                beginning_of_pass_write_index: None,
                end_of_pass_write_index: Some(7),
            }),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if let Some(viewport) = Viewport::from_viewport_and_override(camera.viewport.as_ref(), resolution_override) {
            pass.set_camera_viewport(&viewport);
        }
        encode_draws(&mut pass, p, vg, false, 0, true);
    }
    copy_stats(&mut ctx, &st, vg);
    if let (Some((ri, _, _)), Some(t)) = (st.frame_readback.as_ref(), timed) {
        let rb = &st.readbacks[*ri].buffer;
        let enc = ctx.command_encoder();
        enc.resolve_query_set(&t.queries, 0..8, &t.resolve, 0);
        enc.copy_buffer_to_buffer(&t.resolve, 0, rb, 0, TS_BYTES);
    }
}

// ---------------------------------------------------------------- readback

fn map_readback(mut st: ResMut<ClusterGpu>, shared: Res<SharedStats>, #[allow(unused)] device: Res<RenderDevice>) {
    let Some((ri, slots, meta)) = st.frame_readback.take() else { return };
    let rb = &st.readbacks[ri];
    rb.state.store(2, Ordering::Release);
    let buffer = rb.buffer.clone();
    let state = rb.state.clone();
    let shared = shared.0.clone();
    let demand = st.demand.clone();
    let len = TS_BYTES + slots as u64 * ARGS_BYTES;
    rb.buffer.slice(0..len).map_async(MapMode::Read, move |res| {
        if res.is_ok() {
            let mut s = ClusterStats {
                batches: meta.batches,
                instances_in_frustum: meta.instances_in_frustum,
                clusters_tested: meta.clusters_tested,
                shadow_views: meta.shadow_views,
                shadow_cache_views: meta.cache_modes,
                indexed: meta.indexed,
                hiz_views: meta.hiz_views,
                ..default()
            };
            if let Ok(data) = buffer.slice(0..len).get_mapped_range() {
                if meta.timed {
                    let ts = |i: usize| u64::from_le_bytes(data[i * 8..i * 8 + 8].try_into().unwrap_or([0; 8]));
                    let ms = |a: u64, b: u64| if b > a && b - a < 10_000_000_000 { (b - a) as f32 * meta.period_ns / 1e6 } else { 0.0 };
                    s.gpu_select_ms = ms(ts(0), ts(1));
                    s.gpu_draw_ms = ms(ts(2), ts(3));
                    if meta.hiz_timed {
                        s.gpu_hiz_ms = ms(ts(4), ts(5));
                        s.gpu_late_ms = ms(ts(6), ts(7));
                    }
                }
                let mut need = demand.lock().ok();
                for (k, (key, main)) in meta.slots.iter().enumerate().take(slots as usize) {
                    let w = |i: usize| {
                        let o = TS_BYTES as usize + k * ARGS_BYTES as usize + i * 4;
                        u32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]) as u64
                    };
                    match main {
                        SlotKind::Main | SlotKind::MainHiz => {
                            s.clusters_drawn += w(9);
                            s.triangles_drawn += w(19);
                            s.vertices_drawn += w(21);
                            s.impostors_drawn += w(22);
                            if *main == SlotKind::MainHiz {
                                // deferred = candidates of the early pass (the counter runs past a full list)
                                let (deferred, late) = (w(23), w(26));
                                s.occlusion_tested += w(35) + deferred;
                                s.occlusion_deferred += deferred;
                                s.occlusion_late += late;
                                s.occlusion_culled += deferred.saturating_sub(late);
                                s.occlusion_culled_triangles += w(27);
                                s.occlusion_late_triangles += w(28) / 3;
                            }
                        }
                        SlotKind::Mirror => s.reflection_triangles_drawn += w(19),
                        SlotKind::Shadow => {
                            s.shadow_clusters_drawn += w(9);
                            s.shadow_triangles_drawn += w(19);
                        }
                    }
                    s.overflow += w(20);
                    // streaming feedback (select.wgsl `want`/`keep`), summed per asset over views
                    let (want, keep) = (w(24) as u32, w(25) as u32);
                    if want > 0 || keep > 0 {
                        let e = s.stream_feedback.entry(key.1.asset).or_insert([0, 0]);
                        e[0] = e[0].saturating_add(want);
                        e[1] = e[1].saturating_add(keep);
                    }
                    if let Some(n) = need.as_mut() {
                        n.insert(*key, w(17) as u32);
                    }
                }
            }
            buffer.unmap();
            if let Ok(mut out) = shared.lock() {
                s.readbacks = out.readbacks + 1;
                *out = s;
            }
        }
        state.store(0, Ordering::Release);
    });
    #[cfg(not(target_arch = "wasm32"))]
    let _ = device.poll(PollType::Poll);
}

/// CPU mirror of the screen bounds in `hiz_test` (select.wgsl): uv rectangle (min, max) of a view-space sphere
/// (`c.z` = view depth) and the reverse-Z depth of its nearest point; `None` when it reaches the near plane.
#[cfg(test)]
fn hiz_rect(c: Vec3, r: f32, znear: f32, proj: Vec4) -> Option<(Vec2, Vec2, f32)> {
    let near_depth = c.z - r;
    if near_depth <= znear {
        return None;
    }
    let czr2 = c.z * c.z - r * r;
    let vx = (c.x * c.x + czr2).sqrt();
    let vy = (c.y * c.y + czr2).sqrt();
    let min_x = (vx * c.x - r * c.z) / (vx * c.z + r * c.x);
    let max_x = (vx * c.x + r * c.z) / (vx * c.z - r * c.x);
    let min_y = (vy * c.y - r * c.z) / (vy * c.z + r * c.y);
    let max_y = (vy * c.y + r * c.z) / (vy * c.z - r * c.y);
    Some((
        Vec2::new(min_x * proj.x, -max_y * proj.y) * 0.5 + 0.5,
        Vec2::new(max_x * proj.x, -min_y * proj.y) * 0.5 + 0.5,
        proj.z + proj.w / near_depth,
    ))
}

/// CPU mirror of `cube_face_uv` in draw.wgsl (face index, uv) — the unit test checks it against Bevy's face views.
#[cfg(test)]
fn cube_face_uv(d: Vec3) -> (u32, Vec2) {
    let a = d.abs();
    let (face, xy, m) = if a.x >= a.y && a.x >= a.z {
        (if d.x > 0.0 { 0 } else { 1 }, Vec2::new(if d.x > 0.0 { d.z } else { -d.z }, d.y), a.x)
    } else if a.y >= a.z {
        (if d.y > 0.0 { 2 } else { 3 }, Vec2::new(d.x, if d.y > 0.0 { d.z } else { -d.z }), a.y)
    } else {
        (if d.z > 0.0 { 5 } else { 4 }, Vec2::new(if d.z > 0.0 { -d.x } else { d.x }, d.y), a.z)
    };
    (face, xy / m * Vec2::new(0.5, -0.5) + 0.5)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shader's face/uv/depth of a point-light cube matches the projection of Bevy's face views
    /// (`create_point_shadow_maps`: `CUBE_MAP_FACES` rotations, 90° reverse-Z infinite perspective).
    #[test]
    fn cube_faces_match_bevy() {
        let near = 0.1;
        let proj = bevy::math::proj::perspective_infinite_reverse(std::f32::consts::FRAC_PI_2, 1.0, near);
        let light = Vec3::new(1.5, 2.0, -3.0);
        let mut seed = 7u32;
        let mut rnd = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f32 / (1 << 24) as f32 * 2.0 - 1.0
        };
        for _ in 0..2000 {
            let d = Vec3::new(rnd(), rnd(), rnd()) * 5.0;
            if d.length() < 0.2 {
                continue;
            }
            let (face, uv) = cube_face_uv(d);
            let f = &bevy::camera::primitives::CUBE_MAP_FACES[face as usize];
            let world_from_view = Transform::from_translation(light).looking_at(light + f.target, f.up).to_matrix();
            let clip = proj * world_from_view.inverse() * (light + d).extend(1.0);
            assert!(clip.w > 0.0, "{d} face {face}");
            let ndc = clip.truncate() / clip.w;
            assert!(ndc.x.abs() <= 1.0 + 1e-4 && ndc.y.abs() <= 1.0 + 1e-4, "{d} face {face} ndc {ndc}");
            let want = ndc.truncate() * Vec2::new(0.5, -0.5) + 0.5;
            assert!((want - uv).abs().max_element() < 1e-4, "{d} face {face}: uv {uv} vs {want}");
            let m = d.abs().max_element();
            assert!((ndc.z - near / m).abs() < 1e-5, "{d}: depth {} vs {}", ndc.z, near / m);
        }
    }

    /// The sphere bounds of the occlusion test contain every point of the sphere (uv and depth) under Bevy's
    /// perspective projection, and are tight (some point of the sphere comes close to each side).
    #[test]
    fn hiz_rect_bounds_the_sphere() {
        let near = 0.1;
        let clip_from_view = bevy::math::proj::perspective_infinite_reverse(1.1, 16.0 / 9.0, near);
        let proj = Vec4::new(clip_from_view.col(0).x, clip_from_view.col(1).y, -clip_from_view.col(2).z, clip_from_view.col(3).z);
        let mut seed = 11u32;
        let mut rnd = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f32 / (1 << 24) as f32
        };
        let mut tested = 0;
        for _ in 0..400 {
            let depth = 0.3 + rnd() * 60.0;
            let c = Vec3::new((rnd() - 0.5) * 2.0 * depth, (rnd() - 0.5) * 1.2 * depth, depth);
            let r = 0.05 + rnd() * depth * 0.6;
            let Some((lo, hi, z)) = hiz_rect(c, r, near, proj) else {
                assert!(c.z - r <= near);
                continue;
            };
            tested += 1;
            let size = hi - lo;
            let (mut slack_lo, mut slack_hi) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MAX));
            for i in 0..4000 {
                // Fibonacci sphere
                let y = 1.0 - 2.0 * (i as f32 + 0.5) / 4000.0;
                let a = i as f32 * 2.399963;
                let d = Vec3::new((1.0 - y * y).sqrt() * a.cos(), y, (1.0 - y * y).sqrt() * a.sin());
                let pv = c + d * r; // z = depth; Bevy's view space looks down -z
                let clip = clip_from_view * Vec4::new(pv.x, pv.y, -pv.z, 1.0);
                let ndc = clip.truncate() / clip.w;
                let uv = Vec2::new(ndc.x, -ndc.y) * 0.5 + 0.5;
                let eps = size * 1e-3 + 1e-5;
                assert!(uv.cmpge(lo - eps).all() && uv.cmple(hi + eps).all(), "c {c} r {r}: uv {uv} outside {lo}..{hi}");
                assert!(ndc.z <= z * (1.0 + 1e-5), "c {c} r {r}: depth {} nearer than {z}", ndc.z);
                slack_lo = slack_lo.min((uv - lo) / size);
                slack_hi = slack_hi.min((hi - uv) / size);
            }
            assert!(slack_lo.max_element() < 0.05 && slack_hi.max_element() < 0.05, "c {c} r {r}: loose bounds {slack_lo} {slack_hi}");
        }
        assert!(tested > 200);
    }

    #[test]
    fn hiz_sizes() {
        assert_eq!(hiz_size(UVec2::new(1075, 497)), UVec2::new(512, 128));
        assert_eq!(hiz_size(UVec2::new(3456, 2000)), UVec2::new(512, 512));
        assert_eq!(hiz_size(UVec2::new(640, 360)), UVec2::new(256, 128));
        assert_eq!(hiz_size(UVec2::new(1, 1)), UVec2::new(32, 32));
    }

    fn validate(label: &str, src: &str) {
        let module = naga::front::wgsl::parse_str(src).unwrap_or_else(|e| panic!("{label}: {}", e.emit_to_string(src)));
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
            .validate(&module)
            .unwrap_or_else(|e| panic!("{label}: {e:?}"));
    }

    /// Every shader variant parses and validates (uniformity included) without extra capabilities.
    #[test]
    fn shaders_validate() {
        validate("select", SELECT_WGSL);
        validate("expand", EXPAND_WGSL);
        validate("hiz", &hiz_wgsl(false));
        validate("hiz multisampled", &hiz_wgsl(true));
        assert!(hiz_wgsl(true).contains("textureNumSamples") && !hiz_wgsl(false).contains("textureNumSamples"));
        validate("draw", DRAW_WGSL);
        validate("draw triplanar", &draw_wgsl_triplanar());
        validate("draw nolut", &draw_wgsl_nolut(DRAW_WGSL));
        validate("draw triplanar nolut", &draw_wgsl_nolut(&draw_wgsl_triplanar()));
        assert_eq!(draw_wgsl_nolut(DRAW_WGSL).matches("textureSampleLevel(tonemap_lut").count(), 0);
        // WE-0002: no texture/sampler handle bound to a `let`.
        for l in DRAW_WGSL.lines() {
            let t = l.trim_start();
            assert!(
                !(t.starts_with("let ") && (t.contains("= base_tex") || t.contains("= shadow_map") || t.contains("= point_shadow_map") || t.contains("_sampler;"))),
                "{l}"
            );
        }
    }
}
