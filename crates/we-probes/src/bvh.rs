//! The simplified scene the probe tracer sees: world-space triangles with a material index, in a flat BVH
//! laid out for the GPU (`trace.wgsl`).
//!
//! Layout (little-endian `u32`/`f32` words, read as `array<vec4<u32>>`):
//! * node = 2 × vec4: `(min.xyz, a)`, `(max.xyz, count)`; leaf if `count > 0` (`a` = first triangle),
//!   inner otherwise (left child = next node, right child = `a`);
//! * triangle = 3 × vec4: `(v0.xyz, material)`, `(e1.xyz, 0)`, `(e2.xyz, 0)`;
//! * material = 2 × vec4: `(albedo.rgb, emitter)`, `(emissive.rgb, 0)` (emitters don't block shadow rays).
//!
//! Build: binned SAH (12 bins, Wald 2007), ≤ 4 triangles per leaf; deterministic.

use bevy::math::Vec3;

#[derive(Clone, Copy, Debug, Default)]
pub struct Tri {
    pub v: [Vec3; 3],
    pub material: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TraceMaterial {
    pub albedo: Vec3,
    pub emissive: Vec3,
}

#[derive(Clone, Copy)]
struct Node {
    min: Vec3,
    max: Vec3,
    a: u32,
    count: u32,
}

/// GPU-ready buffers of the scene.
#[derive(Clone, Debug, Default)]
pub struct SceneBuffers {
    pub nodes: Vec<u8>,
    pub tris: Vec<u8>,
    pub mats: Vec<u8>,
    pub node_count: u32,
    pub tri_count: u32,
    pub depth: u32,
}

fn push_f(b: &mut Vec<u8>, v: f32) {
    b.extend_from_slice(&v.to_le_bytes());
}
fn push_u(b: &mut Vec<u8>, v: u32) {
    b.extend_from_slice(&v.to_le_bytes());
}

pub fn build(mut tris: Vec<Tri>, mats: &[TraceMaterial]) -> SceneBuffers {
    tris.retain(|t| (t.v[1] - t.v[0]).cross(t.v[2] - t.v[0]).length_squared() > 1e-14);
    let mut nodes: Vec<Node> = Vec::with_capacity(tris.len() / 2 + 1);
    let mut cent: Vec<Vec3> = tris.iter().map(|t| (t.v[0] + t.v[1] + t.v[2]) / 3.0).collect();
    let mut depth = 0;
    if !tris.is_empty() {
        nodes.push(Node { min: Vec3::ZERO, max: Vec3::ZERO, a: 0, count: 0 });
        let n = tris.len();
        build_node(&mut nodes, &mut tris, &mut cent, 0, 0, n, 1, &mut depth);
    }
    let mut out = SceneBuffers { node_count: nodes.len() as u32, tri_count: tris.len() as u32, depth, ..Default::default() };
    for n in &nodes {
        for c in [n.min.x, n.min.y, n.min.z] {
            push_f(&mut out.nodes, c);
        }
        push_u(&mut out.nodes, n.a);
        for c in [n.max.x, n.max.y, n.max.z] {
            push_f(&mut out.nodes, c);
        }
        push_u(&mut out.nodes, n.count);
    }
    for t in &tris {
        let (e1, e2) = (t.v[1] - t.v[0], t.v[2] - t.v[0]);
        for (v, w) in [(t.v[0], t.material), (e1, 0), (e2, 0)] {
            push_f(&mut out.tris, v.x);
            push_f(&mut out.tris, v.y);
            push_f(&mut out.tris, v.z);
            push_u(&mut out.tris, w);
        }
    }
    for m in mats {
        let emitter = if m.emissive.max_element() > 0.0 { 1.0 } else { 0.0 };
        for (v, w) in [(m.albedo, emitter), (m.emissive, 0.0)] {
            push_f(&mut out.mats, v.x);
            push_f(&mut out.mats, v.y);
            push_f(&mut out.mats, v.z);
            push_f(&mut out.mats, w);
        }
    }
    // WebGPU rejects zero-sized bindings: keep one dummy element.
    for b in [&mut out.nodes, &mut out.tris, &mut out.mats] {
        if b.is_empty() {
            b.extend_from_slice(&[0u8; 32]);
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn build_node(nodes: &mut Vec<Node>, tris: &mut [Tri], cent: &mut [Vec3], idx: usize, lo: usize, hi: usize, d: u32, depth: &mut u32) {
    *depth = (*depth).max(d);
    let (mut mn, mut mx) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for t in &tris[lo..hi] {
        for p in t.v {
            mn = mn.min(p);
            mx = mx.max(p);
        }
    }
    nodes[idx].min = mn;
    nodes[idx].max = mx;
    if hi - lo <= 4 {
        nodes[idx].a = lo as u32;
        nodes[idx].count = (hi - lo) as u32;
        return;
    }
    let (mut cmn, mut cmx) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for c in &cent[lo..hi] {
        cmn = cmn.min(*c);
        cmx = cmx.max(*c);
    }
    // Binned SAH (Wald 2007): 12 bins per axis; falls back to the median of the longest axis.
    const BINS: usize = 12;
    let area = |mn: Vec3, mx: Vec3| {
        let e = (mx - mn).max(Vec3::ZERO);
        e.x * e.y + e.y * e.z + e.z * e.x
    };
    let mut best: Option<(f32, usize, f32)> = None; // cost, axis, split position
    for axis in 0..3 {
        let (a0, a1) = (cmn[axis], cmx[axis]);
        if a1 - a0 < 1e-6 {
            continue;
        }
        let mut bmin = [Vec3::splat(f32::MAX); BINS];
        let mut bmax = [Vec3::splat(f32::MIN); BINS];
        let mut bcnt = [0u32; BINS];
        let k = BINS as f32 / (a1 - a0);
        for i in lo..hi {
            let b = (((cent[i][axis] - a0) * k) as usize).min(BINS - 1);
            bcnt[b] += 1;
            for p in tris[i].v {
                bmin[b] = bmin[b].min(p);
                bmax[b] = bmax[b].max(p);
            }
        }
        // sweep
        let mut right_area = [0.0f32; BINS];
        let mut right_cnt = [0u32; BINS];
        let (mut rmn, mut rmx, mut rc) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN), 0u32);
        for b in (1..BINS).rev() {
            rmn = rmn.min(bmin[b]);
            rmx = rmx.max(bmax[b]);
            rc += bcnt[b];
            right_area[b] = if rc > 0 { area(rmn, rmx) } else { 0.0 };
            right_cnt[b] = rc;
        }
        let (mut lmn, mut lmx, mut lc) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN), 0u32);
        for b in 1..BINS {
            lmn = lmn.min(bmin[b - 1]);
            lmx = lmx.max(bmax[b - 1]);
            lc += bcnt[b - 1];
            if lc == 0 || right_cnt[b] == 0 {
                continue;
            }
            let cost = area(lmn, lmx) * lc as f32 + right_area[b] * right_cnt[b] as f32;
            if best.is_none_or(|(c, ..)| cost < c) {
                best = Some((cost, axis, a0 + b as f32 / k));
            }
        }
    }
    let mid = match best {
        Some((_, axis, pos)) => {
            // stable partition by the split plane
            let mut order: Vec<usize> = (lo..hi).collect();
            order.sort_by_key(|&i| (cent[i][axis] >= pos) as u8);
            let t2: Vec<Tri> = order.iter().map(|&i| tris[i]).collect();
            let c2: Vec<Vec3> = order.iter().map(|&i| cent[i]).collect();
            tris[lo..hi].copy_from_slice(&t2);
            cent[lo..hi].copy_from_slice(&c2);
            let m = lo + (lo..hi).filter(|&i| cent[i][axis] < pos).count();
            if m == lo || m == hi { (lo + hi) / 2 } else { m }
        }
        None => (lo + hi) / 2,
    };
    let left = nodes.len();
    nodes.push(Node { min: Vec3::ZERO, max: Vec3::ZERO, a: 0, count: 0 });
    build_node(nodes, tris, cent, left, lo, mid, d + 1, depth);
    let right = nodes.len();
    nodes.push(Node { min: Vec3::ZERO, max: Vec3::ZERO, a: 0, count: 0 });
    build_node(nodes, tris, cent, right, mid, hi, d + 1, depth);
    nodes[idx].a = right as u32;
    nodes[idx].count = 0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_and_depth() {
        let mut tris = vec![];
        for i in 0..1000 {
            let o = Vec3::new(i as f32, 0.0, 0.0);
            tris.push(Tri { v: [o, o + Vec3::X * 0.5, o + Vec3::Y], material: 0 });
        }
        let b = build(tris, &[TraceMaterial::default()]);
        assert_eq!(b.tri_count, 1000);
        assert_eq!(b.nodes.len(), b.node_count as usize * 32);
        assert_eq!(b.tris.len(), 1000 * 48);
        assert!(b.depth <= 12, "depth {}", b.depth);
    }
}
