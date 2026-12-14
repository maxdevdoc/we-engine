//! Streaming of cluster levels and texture mips by visibility (ADR 0025).
//!
//! `we build` splits every `.wecl` into a coarse *base* (what the asset server loads) and one page per finer level
//! (`<stem>.L<n>.weclp`), and every `.wetex` texture into a *low* variant (top mips dropped) plus its full manifest
//! (`full` line). The base and the low textures are enough to draw the whole scene coarsely: that is scene-ready.
//!
//! Then, every frame (main world):
//! - **geometry**: the selection shader counts, per asset, clusters of the finest resident level whose own error is
//!   still over the LOD threshold (`want`, select.wgsl). An asset with `want > 0` gets its next page requested
//!   (most wanted first, at most [`ClusterStreaming::max_requests`] in flight); a loaded page is merged into the
//!   asset ([`WeclAsset::grow`]) within the per-frame upload budget, and the GPU asset copies the old prefix and
//!   uploads only the new level (render.rs). Pinned assets ([`ClusterStreaming::pin`], e.g. the terrain whose
//!   finest positions build the heightfield) load completely right away;
//! - **textures**: from the nearest instance using a texture, the screen density (pixels per metre) is compared to
//!   the texel density of the low variant; when the low one would be magnified the full one is loaded and swapped
//!   in under the same `Handle<Image>`;
//! - **memory**: over [`ClusterStreaming::gpu_budget_bytes`] the finest level (or full texture) not needed for the
//!   longest time is dropped again (`keep` feedback: which finest levels the cut still uses).
//!
//! `enabled = false` (`?stream=0` in the facade) requests every page and full texture at once: the old "download
//! everything" behaviour, kept for A/B.

use crate::asset::{WeclAsset, WeclPage};
use crate::{AssetMaterials, ClusterMaterial, ClusterMesh, ClusterSettings, ClusterStats, ClusterTextures};
use bevy::asset::{AssetId, LoadState};
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use std::sync::atomic::Ordering;

/// Streaming knobs (the facade sets them from the device profile's `streaming` budget).
#[derive(Resource, Clone, Debug)]
pub struct ClusterStreaming {
    /// Off = request every page and full texture at once (A/B with the non-streamed load).
    pub enabled: bool,
    /// Bytes merged and uploaded per frame (pages and textures). At least one item goes per frame.
    pub upload_bytes_per_frame: u64,
    /// GPU bytes for streamed data (all resident cluster levels + textures); above it unused detail is dropped.
    pub gpu_budget_bytes: u64,
    /// Page / texture requests in flight at once.
    pub max_requests: usize,
    /// Detail stays this long after it was last needed before it may be evicted, seconds.
    pub linger_s: f32,
    /// A full texture is loaded when the screen needs more than this share of the low variant's texel density
    /// (1 = only when the low one is magnified; lower = earlier, safer).
    pub texture_need_ratio: f32,
    /// Assets loaded completely (all levels) before scene-ready, never evicted.
    pub pinned: HashSet<AssetId<WeclAsset>>,
    /// Request only pinned assets (the facade holds detail back until scene-ready, so the coarse scene gets the
    /// whole bandwidth first).
    pub hold_detail: bool,
}

impl Default for ClusterStreaming {
    fn default() -> Self {
        ClusterStreaming {
            enabled: true,
            upload_bytes_per_frame: 4 << 20,
            gpu_budget_bytes: 1 << 30,
            max_requests: 6,
            linger_s: 5.0,
            texture_need_ratio: 0.25,
            pinned: HashSet::default(),
            hold_detail: false,
        }
    }
}

impl ClusterStreaming {
    /// Load this asset completely and keep it (gameplay reads its finest level, e.g. a heightfield).
    pub fn pin(&mut self, id: impl Into<AssetId<WeclAsset>>) {
        self.pinned.insert(id.into());
    }
}

/// What the streamer did (the facade reports it as `scene.stream` and in the stream beacons).
#[derive(Resource, Clone, Debug, Default)]
pub struct StreamStats {
    pub enabled: bool,
    /// Assets with pages (streaming bases) and those with every level resident.
    pub assets: u32,
    pub assets_complete: u32,
    pub pages_requested: u32,
    pub pages_merged: u32,
    pub pages_failed: u32,
    /// Payload bytes of the merged pages (uncompressed).
    pub page_bytes: u64,
    pub in_flight: u32,
    /// Assets whose cut asks for a finer level that is not loaded yet.
    pub wanted: u32,
    /// Streamed textures, those at full resolution, full loads in flight.
    pub textures: u32,
    pub textures_full: u32,
    pub textures_pending: u32,
    /// Resident GPU bytes of streamed data now / if everything were resident.
    pub resident_bytes: u64,
    pub full_bytes: u64,
    pub evictions: u32,
    /// Uploads of the last frame (cluster buffers + swapped textures): bytes and CPU ms (merge + GPU writes).
    pub upload_bytes_frame: u64,
    pub upload_ms_frame: f32,
    pub upload_ms_max: f32,
    /// Pinned assets (or, streaming off, any asset/texture) not complete yet: scene-ready waits for 0.
    pub ready_blockers: u32,
    /// Nothing wanted, requested or in flight for [`IDLE_FRAMES`] frames: the view is fully detailed.
    pub idle: bool,
    /// Paths of pages / textures that failed to load (WE-0516).
    pub failed: Vec<String>,
}

/// Texel density of foliage cards relative to the mesh-average estimate (texture need, conservative).
const FOLIAGE_UV_DENSITY: f32 = 8.0;
/// Frames without any streaming activity before [`StreamStats::idle`].
pub const IDLE_FRAMES: u32 = 30;
/// Feedback frames ignored for an asset after it changed (the readback lags 1–3 frames).
const FEEDBACK_LAG: u64 = 4;

#[derive(Default)]
struct AssetStream {
    /// Level-table index → page request.
    pending: HashMap<usize, Handle<WeclPage>>,
    /// Pages loaded but not merged yet (waiting for the coarser one or for upload budget).
    ready: HashMap<usize, std::sync::Arc<[u8]>>,
    /// Last time the finest resident level was needed (`want`/`keep` feedback), seconds.
    last_used: f64,
    /// Frame of the last merge / eviction (feedback before it is stale).
    changed_frame: u64,
    failed: bool,
}

struct TexStream {
    /// Path of the full-resolution manifest.
    full_path: String,
    low: Option<Image>,
    low_width: u32,
    low_bytes: u64,
    full_bytes: u64,
    full: Option<Handle<Image>>,
    is_full: bool,
    last_needed: f64,
    failed: bool,
}

#[derive(Resource, Default)]
pub(crate) struct Streamer {
    assets: HashMap<AssetId<WeclAsset>, AssetStream>,
    tex: HashMap<AssetId<Image>, TexStream>,
    frame: u64,
    idle_frames: u32,
    keep_on: bool,
    /// Streamed textures not used by any cluster mesh (always needed).
    untracked: HashSet<AssetId<Image>>,
}

/// Texture `.wetex` paths that have a full variant (filled by the loader, read by the streamer):
/// asset path of the low manifest → (full manifest path, full bytes estimate).
pub(crate) static STREAM_TEXTURES: std::sync::Mutex<Vec<(String, String, u64)>> = std::sync::Mutex::new(Vec::new());
/// Streaming on/off as seen by the `.wetex` loader (off: it loads the full variant directly).
pub static STREAMING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

fn image_bytes(i: &Image) -> u64 {
    i.data.as_ref().map_or(0, |d| d.len() as u64)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn stream_update(
    mut st: ResMut<Streamer>,
    cfg: Res<ClusterStreaming>,
    mut stats: ResMut<StreamStats>,
    mut settings: ResMut<ClusterSettings>,
    cstats: Res<ClusterStats>,
    server: Res<AssetServer>,
    mut assets: ResMut<Assets<WeclAsset>>,
    pages: Res<Assets<WeclPage>>,
    mut images: ResMut<Assets<Image>>,
    mut std_mats: ResMut<Assets<StandardMaterial>>,
    time: Res<Time<Real>>,
    (meshes, cams, asset_mats): (
        Query<(&ClusterMesh, &GlobalTransform, Option<&ClusterMaterial>, &InheritedVisibility)>,
        Query<(&Camera, &GlobalTransform, &Projection), With<Camera3d>>,
        Res<AssetMaterials>,
    ),
) {
    STREAMING.store(cfg.enabled, Ordering::Relaxed);
    st.frame += 1;
    let frame = st.frame;
    let now = time.elapsed_secs_f64();
    let t0 = bevy::platform::time::Instant::now();
    let mut activity = false;
    let mut swapped: Vec<AssetId<Image>> = vec![];
    let mut upload = crate::render::UPLOAD_BYTES.swap(0, Ordering::Relaxed);
    let mut upload_us = crate::render::UPLOAD_US.swap(0, Ordering::Relaxed);

    // ---- geometry: register streaming bases
    let ids: Vec<AssetId<WeclAsset>> = assets.iter().filter(|(_, a)| a.stream.is_some()).map(|(id, _)| id).collect();
    for id in &ids {
        st.assets.entry(*id).or_insert_with(|| AssetStream { last_used: now, ..default() });
    }
    st.assets.retain(|id, _| assets.contains(*id));

    // ---- pages that arrived (or failed)
    for (id, s) in st.assets.iter_mut() {
        let mut done = vec![];
        for (l, h) in &s.pending {
            match server.get_load_state(h.id()) {
                Some(LoadState::Loaded) => {
                    if let Some(p) = pages.get(h) {
                        s.ready.insert(*l, p.bytes.clone());
                    }
                    done.push(*l);
                }
                Some(LoadState::Failed(e)) => {
                    s.failed = true;
                    stats.pages_failed += 1;
                    if stats.failed.len() < 16 {
                        stats.failed.push(format!("{}: {e}", h.path().map(|p| p.to_string()).unwrap_or_default()));
                    }
                    done.push(*l);
                }
                _ => {}
            }
        }
        for l in done {
            s.pending.remove(&l);
        }
        let _ = id;
    }

    // ---- merge ready pages in level order, within the upload budget
    let budget = if cfg.enabled { cfg.upload_bytes_per_frame } else { u64::MAX };
    let mut merged_bytes = 0u64;
    let mut order: Vec<AssetId<WeclAsset>> = st.assets.keys().copied().collect();
    order.sort_by_key(|id| (!cfg.pinned.contains(id), std::cmp::Reverse(cstats.stream_feedback.get(id).map_or(0, |f| f[0]))));
    'merge: for id in &order {
        loop {
            let Some(a) = assets.get(*id) else { continue 'merge };
            let r = a.resident_levels();
            let Some(s) = st.assets.get_mut(id) else { continue 'merge };
            let Some(page) = s.ready.get(&r).cloned() else { continue 'merge };
            if merged_bytes > 0 && merged_bytes + page.len() as u64 > budget {
                break 'merge;
            }
            match a.grow(&page) {
                Ok(n) => {
                    merged_bytes += page.len() as u64;
                    stats.pages_merged += 1;
                    stats.page_bytes += page.len() as u64;
                    s.ready.remove(&r);
                    s.changed_frame = frame;
                    s.last_used = now;
                    let _ = assets.insert(*id, n);
                    activity = true;
                }
                Err(e) => {
                    warn!("we-clusters: stream page {r} of {:?}: {e}", server.get_path(*id));
                    s.ready.remove(&r);
                    s.failed = true;
                    stats.pages_failed += 1;
                    continue 'merge;
                }
            }
        }
    }
    upload += merged_bytes;

    // ---- request pages
    let mut in_flight: usize = st.assets.values().map(|s| s.pending.len()).sum();
    let mut wanted = 0u32;
    let mut cands: Vec<(bool, u32, AssetId<WeclAsset>)> = vec![];
    for (id, s) in st.assets.iter_mut() {
        let Some(a) = assets.get(*id) else { continue };
        if a.is_complete() || s.failed {
            continue;
        }
        let pinned = cfg.pinned.contains(id);
        let fresh = frame > s.changed_frame + FEEDBACK_LAG;
        let fb = cstats.stream_feedback.get(id).copied().unwrap_or([0, 0]);
        if fresh && (fb[0] > 0 || fb[1] > 0) {
            s.last_used = now;
        }
        let want = if fresh && !cfg.hold_detail { fb[0] } else { 0 };
        if want > 0 || pinned || !cfg.enabled {
            wanted += 1;
            cands.push((pinned || !cfg.enabled, want, *id));
        }
    }
    cands.sort_by_key(|(p, w, _)| (!*p, std::cmp::Reverse(*w)));
    for (all, _, id) in cands {
        let Some(a) = assets.get(id) else { continue };
        let Some(s) = st.assets.get_mut(&id) else { continue };
        let Some(path) = server.get_path(id) else { continue };
        let Some(file) = path.path().file_name().and_then(|f| f.to_str()).map(str::to_string) else { continue };
        let info = a.stream.clone().unwrap();
        // Off / pinned: every missing page at once. On: the next finer level only (one in flight per asset).
        let upto = if all { info.levels.len() } else { a.resident_levels() + 1 };
        for l in a.resident_levels()..upto {
            if s.pending.contains_key(&l) || s.ready.contains_key(&l) {
                continue;
            }
            if cfg.enabled && in_flight >= cfg.max_requests && !all {
                break;
            }
            let name = crate::wecl_layout::page_name(&file, info.levels[l][0]);
            let Ok(p) = path.resolve_embed_str(&name) else { continue };
            s.pending.insert(l, server.load::<WeclPage>(p));
            stats.pages_requested += 1;
            in_flight += 1;
            activity = true;
        }
    }

    // ---- textures: discover streamed ones, measure the need, load / swap
    if let Ok(reg) = STREAM_TEXTURES.lock()
        && !reg.is_empty()
    {
        let used: Vec<AssetId<Image>> = asset_mats
            .map
            .values()
            .chain(meshes.iter().filter_map(|(_, _, m, _)| m.map(|m| &m.textures)))
            .flat_map(|t: &ClusterTextures| [&t.base_color, &t.normal, &t.orm, &t.emissive])
            .filter_map(|h| h.as_ref().map(|h| h.id()))
            .collect();
        // Streamed textures no cluster mesh uses (a `.wetex` on a Bevy `StandardMaterial`): the streamer cannot see
        // where they are drawn, so they always get their full resolution (after scene-ready).
        let mut all = used.clone();
        for (path, _, _) in reg.iter() {
            if let Some(h) = server.get_handle::<Image>(path.clone())
                && !used.contains(&h.id())
            {
                st.untracked.insert(h.id());
                all.push(h.id());
            }
        }
        for id in all {
            if st.tex.contains_key(&id) {
                continue;
            }
            let (Some(path), Some(img)) = (server.get_path(id), images.get(id)) else { continue };
            let p = path.to_string();
            if let Some((_, full, full_bytes)) = reg.iter().find(|(k, _, _)| *k == p) {
                st.tex.insert(
                    id,
                    TexStream {
                        full_path: full.clone(),
                        low: None,
                        low_width: img.width().max(1),
                        low_bytes: image_bytes(img),
                        full_bytes: *full_bytes,
                        full: None,
                        is_full: false,
                        last_needed: f64::MIN,
                        failed: false,
                    },
                );
            }
        }
    }
    if !st.tex.is_empty() {
        // Screen density at each instance: pixels per metre at its nearest point; texel density of the low variant.
        // every active 3D camera (player, snapshot, planar reflections): the largest need wins
        let cams: Vec<(Vec3, f32, f32)> = cams
            .iter()
            .filter(|(c, _, _)| c.is_active)
            .filter_map(|(c, gt, p)| match p {
                Projection::Perspective(pp) => {
                    let h = c.physical_viewport_size().map_or(1080.0, |s| s.y as f32);
                    Some((gt.translation(), 0.5 * h / (pp.fov * 0.5).tan(), pp.near))
                }
                _ => None,
            })
            .collect();
        let mut need: HashMap<AssetId<Image>, f32> = HashMap::default();
        for (eye, k, near) in cams {
            for (m, gt, mat, vis) in &meshes {
                if !vis.get() {
                    continue;
                }
                let Some(a) = assets.get(&m.0) else { continue };
                let (textures, uv_scale, triplanar) = match mat {
                    Some(mm) if !mm.from_asset => (Some(&mm.textures), mm.uv_scale.max(mm.slots.iter().fold(0.0, |x, s| x.max(s.uv_scale))), mm.triplanar),
                    _ => (
                        asset_mats.map.get(&m.0.id()),
                        a.materials.as_ref().map_or(1.0, |t| t.slots.iter().fold(0.0f32, |x, s| x.max(s.uv_scale)).max(1e-3)),
                        a.materials.as_ref().is_some_and(|t| t.slots.first().is_some_and(|s| s.flags & crate::asset::SLOT_FLAG_TRIPLANAR != 0)),
                    ),
                };
                let Some(textures) = textures else { continue };
                let s = gt.scale().abs().max_element().max(1e-6);
                let b = a.header.bounds;
                let c = gt.transform_point(b.truncate());
                let r = b.w * s;
                let px_per_m = k / (c.distance(eye) - r).max(near);
                // UV units per world metre: triplanar maps tile per metre; UV-mapped meshes spread their UV range
                // over the mesh diameter (an average: hence the margin in `texture_need_ratio`).
                let mut uv_per_m = if triplanar { uv_scale } else { uv_scale * (a.header.uv_step.max_element() * 65535.0) / (2.0 * r).max(1e-3) };
                // leaf cards map the whole texture onto a few centimetres: far denser than the mesh average
                if a.header.foliage_triangles > 0 {
                    uv_per_m *= FOLIAGE_UV_DENSITY;
                }
                for h in [&textures.base_color, &textures.normal, &textures.orm, &textures.emissive].into_iter().flatten() {
                    if let Some(t) = st.tex.get(&h.id()) {
                        let ratio = px_per_m / (t.low_width as f32 * uv_per_m).max(1e-6);
                        let e = need.entry(h.id()).or_insert(0.0);
                        *e = e.max(ratio);
                    }
                }
            }
        }
        let mut tex_in_flight = 0;
        let mut ids: Vec<(AssetId<Image>, f32)> =
            st.tex.keys().map(|id| (*id, if st.untracked.contains(id) { f32::MAX } else { need.get(id).copied().unwrap_or(0.0) })).collect();
        ids.sort_by(|a, b| b.1.total_cmp(&a.1));
        for (id, n) in ids {
            let Some(t) = st.tex.get_mut(&id) else { continue };
            let needed = !cfg.enabled || (n > cfg.texture_need_ratio && !cfg.hold_detail);
            if needed {
                t.last_needed = now;
            }
            if t.is_full || t.failed {
                continue;
            }
            match &t.full {
                Some(h) => match server.get_load_state(h.id()) {
                    Some(LoadState::Loaded) => {
                        let bytes = images.get(h).map_or(0, image_bytes);
                        if upload > 0 && upload + bytes > budget {
                            tex_in_flight += 1;
                            continue;
                        }
                        if let (Some(full), Some(low)) = (images.get(h).cloned(), images.get(id).cloned()) {
                            t.full_bytes = image_bytes(&full);
                            t.low = Some(low);
                            let _ = images.insert(id, full);
                            swapped.push(id);
                            t.is_full = true;
                            upload += bytes;
                            activity = true;
                        }
                        t.full = None;
                    }
                    Some(LoadState::Failed(e)) => {
                        t.failed = true;
                        t.full = None;
                        if stats.failed.len() < 16 {
                            stats.failed.push(format!("{}: {e}", t.full_path));
                        }
                    }
                    _ => tex_in_flight += 1,
                },
                None if needed && (in_flight + tex_in_flight < cfg.max_requests || !cfg.enabled) => {
                    t.full = Some(server.load::<Image>(t.full_path.clone()));
                    tex_in_flight += 1;
                    activity = true;
                }
                None => {}
            }
        }
        stats.textures_pending = tex_in_flight as u32;
        if st.tex.values().any(|t| !t.is_full && !t.failed && t.last_needed == now) {
            activity = true; // needed, not full yet (requested, or waiting for a request slot)
        }
    }

    // ---- memory: totals, eviction of what has not been needed for a while
    let (mut resident, mut full) = (0u64, 0u64);
    for (id, _) in st.assets.iter() {
        if let Some(a) = assets.get(*id) {
            resident += a.gpu_bytes();
            full += a.full_gpu_bytes();
        }
    }
    for t in st.tex.values() {
        resident += if t.is_full { t.full_bytes } else { t.low_bytes };
        full += t.full_bytes;
    }
    let pressure = cfg.enabled && resident > cfg.gpu_budget_bytes / 4 * 3;
    if pressure != st.keep_on {
        st.keep_on = pressure;
        settings.stream_keep_feedback = pressure;
        if pressure {
            // `keep` was not counted until now: every level gets a fresh grace period
            for s in st.assets.values_mut() {
                s.last_used = now;
            }
        }
    }
    if cfg.enabled && resident > cfg.gpu_budget_bytes {
        let linger = cfg.linger_s as f64;
        let geo = st
            .assets
            .iter()
            .filter(|(id, s)| !cfg.pinned.contains(*id) && now - s.last_used > linger && assets.get(**id).is_some_and(|a| a.resident_levels() > a.base_levels()))
            .min_by(|a, b| a.1.last_used.total_cmp(&b.1.last_used))
            .map(|(id, s)| (*id, s.last_used));
        let tex = st.tex.iter().filter(|(_, t)| t.is_full && now - t.last_needed > linger).min_by(|a, b| a.1.last_needed.total_cmp(&b.1.last_needed)).map(|(id, t)| (*id, t.last_needed));
        match (geo, tex) {
            (Some((id, g)), t) if t.is_none_or(|(_, tt)| g <= tt) => {
                if let Some(a) = assets.get(id)
                    && let Ok(n) = a.shrink(a.resident_levels() - 1)
                {
                    let _ = assets.insert(id, n);
                    if let Some(s) = st.assets.get_mut(&id) {
                        s.changed_frame = frame;
                    }
                    stats.evictions += 1;
                }
            }
            (_, Some((id, _))) => {
                if let Some(t) = st.tex.get_mut(&id)
                    && let Some(low) = t.low.take()
                {
                    let _ = images.insert(id, low);
                    swapped.push(id);
                    t.is_full = false;
                    stats.evictions += 1;
                }
            }
            _ => {}
        }
    }

    // StandardMaterials keep their bind group across an image change: touch the ones using a swapped texture
    if !swapped.is_empty() {
        let uses = |m: &StandardMaterial| {
            [&m.base_color_texture, &m.normal_map_texture, &m.metallic_roughness_texture, &m.occlusion_texture, &m.emissive_texture]
                .into_iter()
                .flatten()
                .any(|h| swapped.contains(&h.id()))
        };
        let ids: Vec<_> = std_mats.iter().filter(|(_, m)| uses(m)).map(|(id, _)| id).collect();
        for id in ids {
            if let Some(m) = std_mats.get_mut(id) {
                m.into_inner(); // marks it modified: Bevy rebuilds its bind group with the new texture
            }
        }
    }

    // ---- stats
    let blockers = st
        .assets
        .iter()
        .filter(|(id, s)| !s.failed && (cfg.pinned.contains(*id) || !cfg.enabled) && assets.get(**id).is_some_and(|a| !a.is_complete()))
        .count()
        + if cfg.enabled { 0 } else { st.tex.values().filter(|t| !t.is_full && !t.failed).count() };
    in_flight = st.assets.values().map(|s| s.pending.len() + s.ready.len()).sum();
    if in_flight > 0 || wanted > 0 || stats.textures_pending > 0 || cfg.hold_detail {
        activity = true; // (held detail is not "done": nothing was asked yet)
    }
    st.idle_frames = if activity { 0 } else { st.idle_frames + 1 };
    upload_us += t0.elapsed().as_micros() as u64;
    let ms = upload_us as f32 / 1000.0;
    let prev = stats.clone();
    *stats = StreamStats {
        enabled: cfg.enabled,
        assets: st.assets.len() as u32,
        assets_complete: st.assets.keys().filter(|id| assets.get(**id).is_some_and(|a| a.is_complete())).count() as u32,
        in_flight: in_flight as u32,
        wanted,
        textures: st.tex.len() as u32,
        textures_full: st.tex.values().filter(|t| t.is_full).count() as u32,
        resident_bytes: resident,
        full_bytes: full,
        upload_bytes_frame: upload,
        upload_ms_frame: if upload > 0 { ms } else { 0.0 },
        upload_ms_max: stats.upload_ms_max.max(if upload > 0 { ms } else { 0.0 }),
        ready_blockers: blockers as u32,
        idle: st.idle_frames >= IDLE_FRAMES,
        ..prev
    };
}
