//! CPU reference of the runtime LOD cut. The GPU compute shader (week 5) must match this exactly.
//!
//! A cluster is drawn iff
//! ```text
//! projected(lod) <= threshold  &&  projected(parent) > threshold
//! ```
//! where `projected(b) = b.error / max(|b.center - eye| - b.radius, znear) * proj_scale * 0.5 * viewport_height`
//! (pixels). `proj_scale = projection[1][1] = cot(fovy / 2)`. Error `ERROR_INFINITE` projects to +inf.
//!
//! Because the errors are monotonic (`parent.error >= lod.error`) and the parent sphere encloses the
//! lod sphere, `projected(parent) >= projected(lod)` for every eye position; all clusters of one
//! group share `parent`, all clusters produced by one group share `lod`. So exactly one cluster on
//! every root-to-leaf path passes: the cut is crack-free with no overlap.

use crate::dag::LodBounds;
use crate::format::{ClusterRecord, ERROR_INFINITE, WeclFile};
use crate::mesh::{dot, length, sub};

#[derive(Clone, Copy, Debug)]
pub struct View {
    pub eye: [f32; 3],
    /// `cot(fovy / 2)`.
    pub proj_scale: f32,
    pub viewport_height: f32,
    pub znear: f32,
    /// Optional frustum planes `(n.xyz, d)`, inside where `dot(n, p) + d >= 0`, in mesh space.
    pub frustum: Option<[[f32; 4]; 6]>,
}

impl View {
    /// Perspective camera at `eye` with vertical field of view `fovy` (radians), no frustum test.
    pub fn new(eye: [f32; 3], fovy: f32, viewport_height: f32) -> View {
        View { eye, proj_scale: 1.0 / (fovy * 0.5).tan(), viewport_height, znear: 0.05, frustum: None }
    }
}

impl View {
    /// Adds frustum planes for a camera at `eye` looking at `target` (y-up), `aspect` = width / height.
    pub fn with_frustum(mut self, target: [f32; 3], aspect: f32, zfar: f32) -> View {
        use crate::mesh::{cross, normalize_or, scale};
        let f = normalize_or(sub(target, self.eye), [0.0, 0.0, -1.0]);
        let r = normalize_or(cross(f, [0.0, 1.0, 0.0]), [1.0, 0.0, 0.0]);
        let u = cross(r, f);
        let hy = (1.0 / self.proj_scale).atan();
        let hx = ((1.0 / self.proj_scale) * aspect).atan();
        let plane = |n: [f32; 3], d_extra: f32| {
            let n = normalize_or(n, f);
            [n[0], n[1], n[2], -dot(n, self.eye) + d_extra]
        };
        let comb = |a: [f32; 3], sa: f32, b: [f32; 3], sb: f32| crate::mesh::add(scale(a, sa), scale(b, sb));
        self.frustum = Some([
            plane(comb(f, hx.sin(), r, hx.cos()), 0.0),   // left
            plane(comb(f, hx.sin(), r, -hx.cos()), 0.0),  // right
            plane(comb(f, hy.sin(), u, hy.cos()), 0.0),   // bottom
            plane(comb(f, hy.sin(), u, -hy.cos()), 0.0),  // top
            plane(f, -self.znear),                        // near
            plane(scale(f, -1.0), zfar),                  // far
        ]);
        self
    }
}

/// Projected size of a world-space error, in pixels.
#[inline]
pub fn projected_error_px(view: &View, b: &LodBounds) -> f32 {
    if b.error >= ERROR_INFINITE {
        return f32::INFINITY;
    }
    let d = (length(sub(b.center, view.eye)) - b.radius).max(view.znear);
    b.error / d * view.proj_scale * 0.5 * view.viewport_height
}

/// The per-cluster LOD test (no culling).
#[inline]
pub fn lod_selected(view: &View, c: &ClusterRecord, threshold_px: f32) -> bool {
    projected_error_px(view, &c.lod) <= threshold_px && projected_error_px(view, &c.parent) > threshold_px
}

/// Sphere vs frustum.
#[inline]
pub fn in_frustum(view: &View, sphere: [f32; 4]) -> bool {
    match &view.frustum {
        None => true,
        Some(planes) => planes
            .iter()
            .all(|p| dot([p[0], p[1], p[2]], [sphere[0], sphere[1], sphere[2]]) + p[3] >= -sphere[3]),
    }
}

/// LOD cut: ids of the clusters to draw (frustum culling applied after the LOD test if the view has planes).
pub fn select_cut(file: &WeclFile, view: &View, threshold_px: f32) -> Vec<u32> {
    file.clusters
        .iter()
        .enumerate()
        .filter(|(_, c)| lod_selected(view, c, threshold_px) && in_frustum(view, c.cull))
        .map(|(i, _)| i as u32)
        .collect()
}

/// LOD test while streaming: only levels `>= finest_loaded` are resident. Clusters of the finest
/// resident level act as leaves (their own error is ignored). Still exactly one cluster per path.
#[inline]
pub fn lod_selected_streaming(view: &View, c: &ClusterRecord, threshold_px: f32, finest_loaded: u8) -> bool {
    if c.level < finest_loaded {
        return false;
    }
    (c.level == finest_loaded || projected_error_px(view, &c.lod) <= threshold_px)
        && projected_error_px(view, &c.parent) > threshold_px
}

/// Triangle count of a cut.
pub fn cut_triangles(file: &WeclFile, cut: &[u32]) -> u64 {
    cut.iter().map(|&i| file.clusters[i as usize].triangle_count as u64).sum()
}

/// For every cluster, the (min, max) number of selected clusters over all paths from it to a DAG
/// root (inclusive). A consistent cut has (1, 1) for every source cluster: no holes, no overlaps.
pub fn path_coverage(file: &WeclFile, selected: &[bool]) -> Vec<(u32, u32)> {
    // Parents of cluster c = clusters whose `refined` == c.group. Groups are stored coarse first, so
    // processing clusters in file order visits parents before children.
    let mut produced_by: Vec<Vec<u32>> = vec![Vec::new(); file.groups.len()];
    for (i, c) in file.clusters.iter().enumerate() {
        // (a streaming base: the finest resident level was refined from groups not resident yet)
        if c.refined >= 0 && (c.refined as usize) < produced_by.len() {
            produced_by[c.refined as usize].push(i as u32);
        }
    }
    let mut cov = vec![(0u32, 0u32); file.clusters.len()];
    for (i, c) in file.clusters.iter().enumerate() {
        let s = selected[i] as u32;
        let parents = &produced_by[c.group as usize];
        let (mut lo, mut hi) = (u32::MAX, 0);
        for &p in parents {
            debug_assert!((p as usize) < i, "parents must precede children in file order");
            lo = lo.min(cov[p as usize].0);
            hi = hi.max(cov[p as usize].1);
        }
        if parents.is_empty() {
            lo = 0;
        }
        cov[i] = (lo + s, hi + s);
    }
    cov
}

#[allow(dead_code)]
const _: () = assert!(ERROR_INFINITE == f32::MAX);
