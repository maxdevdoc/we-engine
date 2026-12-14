//! Nightwalk asset generator: every mesh of the scene is generated here from code (CC0 by construction).
//! Writes .glb files (positions, normals, u32 indices; one named mesh) into the output folder;
//! tools/gen-assets.sh turns them into cluster-LOD .wecl files with `we-cluster build`.
//!
//! Usage: assetgen <out-dir>
//! World constants must match src/main.rs (WATER, LAKE, CABIN, HALF).

use std::f32::consts::{PI, TAU};
use std::io::Write;

#[path = "../../../src/terrain.rs"]
#[allow(dead_code)]
mod terrain;
use terrain::*;

// ------------------------------------------------------------------ math

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct V3(f32, f32, f32);
impl V3 {
    fn add(self, o: V3) -> V3 { V3(self.0 + o.0, self.1 + o.1, self.2 + o.2) }
    fn sub(self, o: V3) -> V3 { V3(self.0 - o.0, self.1 - o.1, self.2 - o.2) }
    fn mul(self, s: f32) -> V3 { V3(self.0 * s, self.1 * s, self.2 * s) }
    fn dot(self, o: V3) -> f32 { self.0 * o.0 + self.1 * o.1 + self.2 * o.2 }
    fn cross(self, o: V3) -> V3 { V3(self.1 * o.2 - self.2 * o.1, self.2 * o.0 - self.0 * o.2, self.0 * o.1 - self.1 * o.0) }
    fn len(self) -> f32 { self.dot(self).sqrt() }
    fn norm(self) -> V3 { let l = self.len(); if l > 1e-12 { self.mul(1.0 / l) } else { V3(0.0, 1.0, 0.0) } }
}
fn v(x: f32, y: f32, z: f32) -> V3 { V3(x, y, z) }
/// Any vector perpendicular to `d`, and a second one: an orthonormal frame around d.
fn frame(d: V3) -> (V3, V3) {
    let up = if d.1.abs() < 0.95 { v(0.0, 1.0, 0.0) } else { v(1.0, 0.0, 0.0) };
    let a = d.cross(up).norm();
    (a, d.cross(a).norm())
}
fn rot_y(p: V3, a: f32) -> V3 { let (s, c) = a.sin_cos(); v(p.0 * c + p.2 * s, p.1, -p.0 * s + p.2 * c) }

struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Rng { Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03) }
    fn f(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }
    fn r(&mut self, a: f32, b: f32) -> f32 { a + (b - a) * self.f() }
}

fn noise3(p: V3, s: u32) -> f32 {
    terrain::noise3(p.0, p.1, p.2, s)
}

// ------------------------------------------------------------------ mesh

#[derive(Default)]
struct Mesh {
    p: Vec<V3>,
    n: Vec<V3>,
    i: Vec<u32>,
}

impl Mesh {
    fn tris(&self) -> usize { self.i.len() / 3 }
    fn vert(&mut self, p: V3, n: V3) -> u32 { self.p.push(p); self.n.push(n); (self.p.len() - 1) as u32 }
    fn tri(&mut self, a: u32, b: u32, c: u32) { self.i.extend_from_slice(&[a, b, c]); }
    fn quad(&mut self, a: u32, b: u32, c: u32, d: u32) { self.tri(a, b, c); self.tri(a, c, d); }
    #[allow(dead_code)]
    fn append(&mut self, o: &Mesh) {
        let base = self.p.len() as u32;
        self.p.extend_from_slice(&o.p);
        self.n.extend_from_slice(&o.n);
        self.i.extend(o.i.iter().map(|i| i + base));
    }
    /// Smooth normals from faces (area weighted) for vertices whose normal is zero.
    fn smooth_normals(&mut self, from: usize) {
        let mut acc = vec![V3::default(); self.p.len()];
        for t in self.i.chunks(3) {
            let (a, b, c) = (t[0] as usize, t[1] as usize, t[2] as usize);
            if a < from && b < from && c < from {
                continue;
            }
            let fnrm = self.p[b].sub(self.p[a]).cross(self.p[c].sub(self.p[a]));
            for k in [a, b, c] {
                acc[k] = acc[k].add(fnrm);
            }
        }
        for k in from..self.p.len() {
            if self.n[k] == V3::default() {
                self.n[k] = acc[k].norm();
            }
        }
    }
    /// Flat-shaded box: center, half extents, yaw around Y (+ small tilt around X/Z).
    fn boxy(&mut self, c: V3, h: V3, yaw: f32, tilt: (f32, f32)) {
        let xf = |p: V3| {
            let (sx, cx) = tilt.0.sin_cos();
            let p = v(p.0, p.1 * cx - p.2 * sx, p.1 * sx + p.2 * cx);
            let (sz, cz) = tilt.1.sin_cos();
            let p = v(p.0 * cz - p.1 * sz, p.0 * sz + p.1 * cz, p.2);
            rot_y(p, yaw)
        };
        let faces: [(V3, V3, V3); 6] = [
            (v(1.0, 0.0, 0.0), v(0.0, 1.0, 0.0), v(0.0, 0.0, 1.0)),
            (v(-1.0, 0.0, 0.0), v(0.0, 0.0, 1.0), v(0.0, 1.0, 0.0)),
            (v(0.0, 1.0, 0.0), v(0.0, 0.0, 1.0), v(1.0, 0.0, 0.0)),
            (v(0.0, -1.0, 0.0), v(1.0, 0.0, 0.0), v(0.0, 0.0, 1.0)),
            (v(0.0, 0.0, 1.0), v(1.0, 0.0, 0.0), v(0.0, 1.0, 0.0)),
            (v(0.0, 0.0, -1.0), v(0.0, 1.0, 0.0), v(1.0, 0.0, 0.0)),
        ];
        for (nn, a, b) in faces {
            let s = |x: f32, y: f32| {
                let l = nn.add(a.mul(x)).add(b.mul(y));
                v(l.0 * h.0, l.1 * h.1, l.2 * h.2)
            };
            let n = xf(nn);
            let q = [s(-1.0, -1.0), s(1.0, -1.0), s(1.0, 1.0), s(-1.0, 1.0)].map(|p| self.vert(c.add(xf(p)), n));
            self.quad(q[0], q[1], q[2], q[3]);
        }
    }
    /// Tube along a polyline with radii; `sides` around; bark-like noise amplitude `rough` (fraction of r).
    fn tube(&mut self, pts: &[V3], radii: &[f32], sides: usize, rough: f32, seed: u32, cap: bool) {
        let from = self.p.len();
        let mut rings = vec![];
        let (mut a, mut b) = frame(pts[1].sub(pts[0]).norm());
        let mut along = 0.0f32;
        for k in 0..pts.len() {
            let d = if k + 1 < pts.len() { pts[k + 1].sub(pts[k]) } else { pts[k].sub(pts[k - 1]) }.norm();
            // parallel transport of the frame
            let bb = d.cross(a).norm();
            a = bb.cross(d).norm();
            b = bb;
            if k > 0 {
                along += pts[k].sub(pts[k - 1]).len();
            }
            let mut ring = vec![];
            for s in 0..sides {
                let t = s as f32 / sides as f32 * TAU;
                let dir = a.mul(t.cos()).add(b.mul(t.sin()));
                let groove = if rough > 0.0 {
                    let q = noise3(v(t.cos() * 1.3, along * 0.9, t.sin() * 1.3), seed) * 0.6 + noise3(v(t * 2.5, along * 6.0, 0.0), seed + 7) * 0.4;
                    1.0 + rough * q
                } else {
                    1.0
                };
                ring.push(self.vert(pts[k].add(dir.mul(radii[k] * groove)), V3::default()));
            }
            rings.push(ring);
        }
        for k in 0..pts.len() - 1 {
            for s in 0..sides {
                let s1 = (s + 1) % sides;
                self.quad(rings[k][s], rings[k][s1], rings[k + 1][s1], rings[k + 1][s]);
            }
        }
        self.smooth_normals(from);
        if cap {
            for (k, sign) in [(0usize, -1.0f32), (pts.len() - 1, 1.0)] {
                let d = if k == 0 { pts[1].sub(pts[0]) } else { pts[k].sub(pts[k - 1]) }.norm().mul(sign);
                let c = self.vert(pts[k], d);
                let ring: Vec<u32> = rings[k].iter().map(|&i| { let p = self.p[i as usize]; self.vert(p, d) }).collect();
                for s in 0..sides {
                    let s1 = (s + 1) % sides;
                    if sign > 0.0 { self.tri(c, ring[s], ring[s1]); } else { self.tri(c, ring[s1], ring[s]); }
                }
            }
        }
    }
    /// A flat card (2 triangles): from `base` along `dir` by `len`, `width` wide along `side`.
    fn card(&mut self, base: V3, dir: V3, side: V3, len: f32, width: f32) {
        let n = dir.cross(side).norm();
        let h = side.mul(width * 0.5);
        let a = self.vert(base.sub(h), n);
        let b = self.vert(base.add(h), n);
        let c = self.vert(base.add(dir.mul(len)).add(h.mul(0.35)), n);
        let d = self.vert(base.add(dir.mul(len)).sub(h.mul(0.35)), n);
        self.quad(a, b, c, d);
    }
    fn translate(mut self, o: V3) -> Mesh { self.p.iter_mut().for_each(|p| *p = p.add(o)); self }
}

fn write_glb(m: &Mesh, path: &str, name: &str) {
    let nv = m.p.len();
    let mut bin: Vec<u8> = vec![];
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in &m.p {
        for (k, x) in [p.0, p.1, p.2].into_iter().enumerate() {
            lo[k] = lo[k].min(x);
            hi[k] = hi[k].max(x);
            bin.extend_from_slice(&x.to_le_bytes());
        }
    }
    let nb = bin.len();
    for n in &m.n {
        for x in [n.0, n.1, n.2] {
            bin.extend_from_slice(&x.to_le_bytes());
        }
    }
    let ib = bin.len();
    for i in &m.i {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    let total = bin.len();
    let json = format!(
        r#"{{"asset":{{"version":"2.0","generator":"nightwalk assetgen"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0,"name":"{name}"}}],"meshes":[{{"name":"{name}","primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1}},"indices":2,"mode":4}}]}}],"buffers":[{{"byteLength":{total}}}],"bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":{nb},"target":34962}},{{"buffer":0,"byteOffset":{nb},"byteLength":{nl},"target":34962}},{{"buffer":0,"byteOffset":{ib},"byteLength":{il},"target":34963}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":{nv},"type":"VEC3","min":[{},{},{}],"max":[{},{},{}]}},{{"bufferView":1,"componentType":5126,"count":{nv},"type":"VEC3"}},{{"bufferView":2,"componentType":5125,"count":{ni},"type":"SCALAR"}}]}}"#,
        lo[0], lo[1], lo[2], hi[0], hi[1], hi[2],
        nl = ib - nb, il = total - ib, ni = m.i.len()
    );
    let mut js = json.into_bytes();
    while js.len() % 4 != 0 { js.push(b' '); }
    while bin.len() % 4 != 0 { bin.push(0); }
    let len = 12 + 8 + js.len() + 8 + bin.len();
    let mut f = std::io::BufWriter::new(std::fs::File::create(path).expect("create glb"));
    f.write_all(b"glTF").unwrap();
    f.write_all(&2u32.to_le_bytes()).unwrap();
    f.write_all(&(len as u32).to_le_bytes()).unwrap();
    f.write_all(&(js.len() as u32).to_le_bytes()).unwrap();
    f.write_all(b"JSON").unwrap();
    f.write_all(&js).unwrap();
    f.write_all(&(bin.len() as u32).to_le_bytes()).unwrap();
    f.write_all(b"BIN\0").unwrap();
    f.write_all(&bin).unwrap();
    println!("{path} {} tris", m.tris());
}

// ------------------------------------------------------------------ terrain

/// Terrain grid over [x0,x1]×[z0,z1] with `step`; triangles inside the lake hole are dropped.
fn terrain(x0: f32, x1: f32, z0: f32, z1: f32, step: f32) -> Mesh {
    let mut m = Mesh::default();
    let (nx, nz) = (((x1 - x0) / step).round() as usize, ((z1 - z0) / step).round() as usize);
    let mut hole = vec![];
    for j in 0..=nz {
        for i in 0..=nx {
            let (x, z) = (x0 + i as f32 * step, z0 + j as f32 * step);
            m.vert(v(x, ground(x, z), z), V3::default());
            hole.push(lake_e(x, z) < HOLE_E);
        }
    }
    let w = (nx + 1) as u32;
    for j in 0..nz as u32 {
        for i in 0..nx as u32 {
            let a = j * w + i;
            let q = [a, a + w, a + w + 1, a + 1];
            if q.iter().all(|&k| hole[k as usize]) {
                continue;
            }
            // CCW seen from +Y
            m.quad(q[0], q[1], q[2], q[3]);
        }
    }
    m.smooth_normals(0);
    // drop unreferenced vertices (the hole) so the cluster builder sees only used ones
    let mut remap = vec![u32::MAX; m.p.len()];
    let mut out = Mesh::default();
    for k in 0..m.i.len() {
        let old = m.i[k] as usize;
        if remap[old] == u32::MAX {
            remap[old] = out.vert(m.p[old], m.n[old]);
        }
        out.i.push(remap[old]);
    }
    out
}

// ------------------------------------------------------------------ trees

/// Spruce: (trunk + bare branch wood, needle cards). `density` scales the card count.
fn spruce(seed: u64, height: f32, density: f32) -> (Mesh, Mesh) {
    let mut rng = Rng::new(seed);
    let mut wood = Mesh::default();
    let mut needles = Mesh::default();
    let base_r = height * 0.018 + 0.12;
    // trunk with a slight lean and root flare
    let lean = v(rng.r(-0.02, 0.02), 1.0, rng.r(-0.02, 0.02)).norm();
    let segs = 28;
    let mut pts = vec![v(0.0, -0.6, 0.0)];
    let mut radii = vec![base_r * 1.45];
    for k in 0..=segs {
        let t = k as f32 / segs as f32;
        pts.push(lean.mul(t * height).add(v(0.05 * noise3(v(t * 4.0, 0.0, 0.0), seed as u32), 0.0, 0.05 * noise3(v(0.0, t * 4.0, 0.0), seed as u32))));
        radii.push(base_r * (1.0 - t).powf(0.9).max(0.03) * if k == 0 { 1.25 } else { 1.0 });
    }
    wood.tube(&pts, &radii, 14, 0.12, seed as u32, false);
    // roots
    for k in 0..5 {
        let a = k as f32 / 5.0 * TAU + rng.r(0.0, 0.8);
        let d = v(a.cos(), 0.0, a.sin());
        let p = [v(0.0, 0.25, 0.0).add(d.mul(base_r * 0.5)), d.mul(base_r * 1.4).add(v(0.0, -0.05, 0.0)), d.mul(base_r * 2.6).add(v(0.0, -0.35, 0.0))];
        wood.tube(&p, &[base_r * 0.45, base_r * 0.3, base_r * 0.08], 6, 0.1, seed as u32 + k, false);
    }
    let crown_start = height * rng.r(0.18, 0.3);
    let max_len = height * rng.r(0.2, 0.25);
    let mut h = crown_start;
    let mut whorl = 0;
    while h < height - 0.2 {
        let t = (h - crown_start) / (height - crown_start);
        let len = (max_len * (1.0 - t).powf(0.85) + 0.25) * rng.r(0.85, 1.1);
        let count = 5 + (rng.f() * 3.0) as usize;
        let rot = rng.r(0.0, TAU);
        let trunk_at = lean.mul(h);
        for b in 0..count {
            let az = rot + b as f32 / count as f32 * TAU + rng.r(-0.3, 0.3);
            let out = v(az.cos(), 0.0, az.sin());
            let lift = rng.r(-0.05, 0.25) + t * 0.3;
            // branch polyline: out, droop, tip curls up
            let nseg = 5;
            let mut bp = vec![];
            for s in 0..=nseg {
                let u = s as f32 / nseg as f32;
                let d = u * len;
                let droop = -0.45 * d * d / len.max(0.5) * (1.0 - t * 0.6) + lift * d + 0.12 * u.powi(3) * len;
                bp.push(trunk_at.add(out.mul(d)).add(v(0.0, droop, 0.0)));
            }
            let br = (base_r * 0.35 * (1.0 - t) + 0.012).min(0.08);
            let radii: Vec<f32> = (0..=nseg).map(|s| br * (1.0 - s as f32 / nseg as f32 * 0.85)).collect();
            wood.tube(&bp, &radii, 4, 0.0, 0, false);
            // needle cards along the branch and on side twigs
            let spacing = 0.085 / density;
            let mut d = 0.15 * len;
            while d < len {
                let u = d / len;
                let seg = ((u * nseg as f32) as usize).min(nseg - 1);
                let f = u * nseg as f32 - seg as f32;
                let p = bp[seg].add(bp[seg + 1].sub(bp[seg]).mul(f));
                let dir = bp[seg + 1].sub(bp[seg]).norm();
                let side = dir.cross(v(0.0, 1.0, 0.0)).norm();
                let shrink = 1.0 - 0.5 * u;
                for k in 0..4 {
                    let sgn = if k % 2 == 0 { 1.0 } else { -1.0 };
                    let down = if k < 2 { -0.55 } else { 0.25 };
                    let cd = side.mul(sgn).add(dir.mul(0.9)).add(v(0.0, down, 0.0)).norm();
                    let cs = dir.cross(cd).norm().add(v(0.0, 0.6, 0.0)).norm();
                    let jitter = v(rng.r(-0.03, 0.03), rng.r(-0.03, 0.03), rng.r(-0.03, 0.03));
                    needles.card(p.add(jitter), cd, cs, (0.3 + rng.r(0.0, 0.12)) * shrink + 0.06, 0.13);
                }
                d += spacing * rng.r(0.7, 1.3);
            }
        }
        whorl += 1;
        h += rng.r(0.32, 0.45) * (1.0 - 0.3 * t);
    }
    // leader tip
    let tip = lean.mul(height);
    for k in 0..10 {
        let a = k as f32 * 2.4;
        let d = v(a.cos() * 0.4, 1.0, a.sin() * 0.4).norm();
        needles.card(tip.sub(v(0.0, 0.7 - k as f32 * 0.05, 0.0)), d, d.cross(v(0.0, 1.0, 0.0)).norm(), 0.35, 0.12);
    }
    let _ = whorl;
    (wood, needles)
}

/// Dead snag: broken trunk with a few bare branches.
fn snag(seed: u64, height: f32) -> Mesh {
    let mut rng = Rng::new(seed);
    let mut m = Mesh::default();
    let r0 = 0.3;
    let mut pts = vec![];
    let mut radii = vec![];
    for k in 0..=24 {
        let t = k as f32 / 24.0;
        pts.push(v(0.12 * noise3(v(t * 3.0, 1.0, 0.0), seed as u32), t * height - 0.5, 0.12 * noise3(v(0.0, t * 3.0, 1.0), seed as u32)));
        radii.push(r0 * (1.0 - 0.75 * t) * if k == 0 { 1.4 } else { 1.0 });
    }
    m.tube(&pts, &radii, 16, 0.22, seed as u32, true);
    for _ in 0..14 {
        let h = rng.r(0.3, 0.95) * height;
        let a = rng.r(0.0, TAU);
        let out = v(a.cos(), rng.r(-0.3, 0.5), a.sin()).norm();
        let l = rng.r(0.5, 2.2) * (1.2 - h / height);
        let s = v(0.0, h - 0.5, 0.0);
        m.tube(&[s, s.add(out.mul(l * 0.5)).add(v(0.0, -0.1, 0.0)), s.add(out.mul(l))], &[0.06, 0.035, 0.01], 5, 0.0, 0, false);
    }
    m
}

/// Fallen log with bark, broken stubs and cut ends.
fn log(seed: u64, len: f32, r: f32) -> Mesh {
    let mut rng = Rng::new(seed);
    let mut m = Mesh::default();
    let n = (len / 0.1) as usize;
    let pts: Vec<V3> = (0..=n).map(|k| { let t = k as f32 / n as f32; v((t - 0.5) * len, 0.05 * noise3(v(t * 3.0, 0.0, 0.0), seed as u32), 0.08 * noise3(v(0.0, t * 2.0, 0.0), seed as u32)) }).collect();
    let radii: Vec<f32> = (0..=n).map(|k| { let t = k as f32 / n as f32; r * (1.0 - 0.25 * t) }).collect();
    m.tube(&pts, &radii, 28, 0.16, seed as u32, true);
    for _ in 0..6 {
        let t = rng.r(0.1, 0.9);
        let a = rng.r(0.0, TAU);
        let c = v((t - 0.5) * len, 0.0, 0.0);
        let d = v(0.3, a.cos(), a.sin()).norm();
        m.tube(&[c, c.add(d.mul(r + rng.r(0.1, 0.5)))], &[r * 0.22, r * 0.12], 6, 0.0, 0, true);
    }
    m
}

fn stump(seed: u64) -> Mesh {
    let mut m = Mesh::default();
    let pts: Vec<V3> = (0..=6).map(|k| v(0.0, -0.4 + k as f32 * 0.15, 0.0)).collect();
    let radii: Vec<f32> = (0..=6).map(|k| 0.45 - k as f32 * 0.02 + if k == 0 { 0.2 } else { 0.0 }).collect();
    m.tube(&pts, &radii, 24, 0.25, seed as u32, true);
    m
}

/// Grass patch: tapered blades (3 triangles each) over a disc of radius `r`.
fn grass(seed: u64, blades: usize, r: f32) -> Mesh {
    let mut rng = Rng::new(seed);
    let mut m = Mesh::default();
    for _ in 0..blades {
        let (a, d) = (rng.r(0.0, TAU), r * rng.f().sqrt());
        let base = v(a.cos() * d, -0.05, a.sin() * d);
        let h = rng.r(0.25, 0.65) * (1.0 - 0.4 * (d / r));
        let yaw = rng.r(0.0, TAU);
        let side = v(yaw.cos(), 0.0, yaw.sin());
        let bend = v(-yaw.sin(), 0.0, yaw.cos()).mul(rng.r(0.05, 0.25) * h);
        let w = rng.r(0.012, 0.025);
        let nrm = side.cross(v(0.0, 1.0, 0.0)).norm().add(v(0.0, 0.5, 0.0)).norm();
        let p0 = m.vert(base.sub(side.mul(w)), nrm);
        let p1 = m.vert(base.add(side.mul(w)), nrm);
        let mid = base.add(v(0.0, h * 0.55, 0.0)).add(bend.mul(0.35));
        let p2 = m.vert(mid.add(side.mul(w * 0.7)), nrm);
        let p3 = m.vert(mid.sub(side.mul(w * 0.7)), nrm);
        let p4 = m.vert(base.add(v(0.0, h, 0.0)).add(bend), nrm);
        m.quad(p0, p1, p2, p3);
        m.tri(p3, p2, p4);
    }
    m
}

/// Fern: fronds arching out of the center, leaflet cards along each.
fn fern(seed: u64) -> Mesh {
    let mut rng = Rng::new(seed);
    let mut m = Mesh::default();
    let fronds = 9 + (rng.f() * 5.0) as usize;
    for f in 0..fronds {
        let a = f as f32 / fronds as f32 * TAU + rng.r(-0.2, 0.2);
        let out = v(a.cos(), 0.0, a.sin());
        let len = rng.r(0.6, 1.0);
        let up = rng.r(0.6, 1.1);
        let n = 14;
        let pts: Vec<V3> = (0..=n).map(|k| { let t = k as f32 / n as f32; out.mul(t * len).add(v(0.0, up * t * len * (1.0 - 0.8 * t), 0.0)) }).collect();
        for k in 1..n {
            let t = k as f32 / n as f32;
            let dir = pts[k + 1].sub(pts[k]).norm();
            let side = dir.cross(v(0.0, 1.0, 0.0)).norm();
            let l = 0.16 * (1.0 - t).powf(0.6) * (0.4 + t).min(1.0) + 0.02;
            for s in [-1.0f32, 1.0] {
                let cd = side.mul(s).add(dir.mul(0.5)).add(v(0.0, -0.15, 0.0)).norm();
                m.card(pts[k], cd, dir, l, 0.05);
            }
        }
    }
    m
}

// ------------------------------------------------------------------ cabin

/// Cabin parts in cabin-local space (door faces +Z, floor at y = 0). Returns (logs, roof, trim, dark, cloth, stone).
struct Cabin { logs: Mesh, roof: Mesh, trim: Mesh, dark: Mesh, cloth: Mesh, stone: Mesh }

pub const CAB_HX: f32 = 3.2;
pub const CAB_HZ: f32 = 2.6;
const LOG_R: f32 = 0.14;
const LOG_H: f32 = 0.26;
const WALL_LOGS: usize = 10;

fn cabin(seed: u64) -> Cabin {
    let mut rng = Rng::new(seed);
    let mut c = Cabin { logs: Mesh::default(), roof: Mesh::default(), trim: Mesh::default(), dark: Mesh::default(), cloth: Mesh::default(), stone: Mesh::default() };
    let (hx, hz) = (CAB_HX, CAB_HZ);
    // openings: (wall, from, to, y0, y1). wall 0: +Z front (along x), 1: -Z back, 2: -X west (along z), 3: +X east
    let openings: [(usize, f32, f32, f32, f32); 5] = [
        (0, 0.7, 1.75, -1.0, 2.05),  // door
        (0, -2.3, -0.9, 0.85, 1.85), // front window
        (2, -0.9, 0.7, 0.85, 1.85),  // lake-side window
        (1, -1.2, 0.0, 1.0, 1.75),   // back window
        (3, -0.5, 0.5, 1.1, 1.7),    // small east window
    ];
    let log_seg = |m: &mut Mesh, a: V3, b: V3, k: u32| {
        let n = ((b.sub(a).len() / 0.3) as usize).max(2);
        let pts: Vec<V3> = (0..=n).map(|i| a.add(b.sub(a).mul(i as f32 / n as f32))).collect();
        let radii: Vec<f32> = (0..=n).map(|i| LOG_R * (1.0 + 0.06 * noise3(v(i as f32 * 0.4, k as f32, 0.0), 77))).collect();
        m.tube(&pts, &radii, 12, 0.08, 300 + k, true);
    };
    for row in 0..WALL_LOGS {
        for wall in 0..4 {
            let along_x = wall < 2;
            let y = LOG_R + row as f32 * LOG_H + if along_x { 0.0 } else { LOG_H * 0.5 };
            let (len, fixed) = if along_x { (hx + 0.35, if wall == 0 { hz } else { -hz }) } else { (hz + 0.35, if wall == 2 { -hx } else { hx }) };
            // split by openings on this wall at this height
            let mut segs = vec![(-len, len)];
            for &(w, a, b, y0, y1) in &openings {
                if w != wall || y < y0 || y > y1 {
                    continue;
                }
                segs = segs.into_iter().flat_map(|(s, e)| {
                    let mut out = vec![];
                    if a > s { out.push((s, a.min(e))); }
                    if b < e { out.push((b.max(s), e)); }
                    out
                }).filter(|(s, e)| e - s > 0.1).collect();
            }
            for (s, e) in segs {
                let (pa, pb) = if along_x { (v(s, y, fixed), v(e, y, fixed)) } else { (v(fixed, y, s), v(fixed, y, e)) };
                log_seg(&mut c.logs, pa, pb, (row * 4 + wall) as u32);
            }
        }
    }
    let wall_top = WALL_LOGS as f32 * LOG_H + LOG_R;
    // gables (ends at ±X) with shortening logs; ridge along X
    let ridge = wall_top + 1.7;
    let gable_rows = 6;
    for g in 0..gable_rows {
        let y = wall_top + g as f32 * LOG_H + LOG_R * 0.5;
        let half = hz * (1.0 - (y - wall_top) / (ridge - wall_top)) + 0.05;
        for x in [-hx, hx] {
            log_seg(&mut c.logs, v(x, y, -half), v(x, y, half), 900 + g as u32);
        }
    }
    // roof: rafters (trim), then shingle rows (roof)
    let over = 0.6;
    let eave_z = hz + over;
    let slope_h = ridge - wall_top;
    let roof_y = |z: f32| ridge + 0.05 - slope_h * (z.abs() / hz);
    for side in [-1.0f32, 1.0] {
        let ang = (slope_h / hz).atan();
        let rows = 16;
        let run = eave_z / rows as f32;
        for r in 0..rows {
            let z0 = side * (r as f32 + 0.5) * run;
            let mut x = -hx - 0.6;
            while x < hx + 0.6 {
                let w = rng.r(0.18, 0.32);
                let thick = 0.025;
                c.roof.boxy(v(x + w * 0.5, roof_y(z0) + 0.04 + rng.r(0.0, 0.015), z0), v(w * 0.48, thick, run * 0.75), 0.0, (side * ang + rng.r(-0.02, 0.02), rng.r(-0.02, 0.02)));
                x += w;
            }
        }
        // rafters
        let mut x = -hx - 0.5;
        while x <= hx + 0.55 {
            let zm = side * eave_z * 0.5;
            c.trim.boxy(v(x, roof_y(zm) - 0.07, zm), v(0.05, 0.08, eave_z * 0.5 / ang.cos()), 0.0, (side * ang, 0.0));
            x += 0.7;
        }
    }
    // ridge beam
    c.logs.tube(&[v(-hx - 0.7, ridge, 0.0), v(hx + 0.7, ridge, 0.0)], &[0.13, 0.13], 10, 0.05, 5, true);
    // floor planks
    let mut z = -hz;
    while z < hz {
        c.trim.boxy(v(0.0, 0.03, z + 0.09), v(hx - 0.05, 0.03, 0.085), 0.0, (0.0, 0.0));
        z += 0.18;
    }
    // porch deck, posts, rail, steps
    let mut x = -hx;
    while x < hx {
        c.trim.boxy(v(x + 0.09, 0.05, hz + 1.0), v(0.085, 0.035, 0.95), 0.0, (0.0, rng.r(-0.01, 0.01)));
        x += 0.18;
    }
    for px in [-hx + 0.1, -0.4, hx - 0.1] {
        c.logs.tube(&[v(px, 0.0, hz + 1.85), v(px, wall_top + 0.15, hz + 1.85)], &[0.09, 0.08], 8, 0.05, 11, true);
    }
    c.trim.boxy(v(-1.8, 0.95, hz + 1.85), v(1.35, 0.04, 0.04), 0.0, (0.0, 0.0));
    c.trim.boxy(v(-1.8, 0.5, hz + 1.85), v(1.35, 0.03, 0.03), 0.0, (0.0, 0.0));
    for k in 0..3 {
        c.trim.boxy(v(1.3, -0.05 - k as f32 * 0.12, hz + 2.1 + k as f32 * 0.28), v(0.7, 0.05, 0.14), 0.0, (0.0, 0.0));
    }
    // window frames + mullions (trim) and the door (trim, ajar)
    for &(w, a, b, y0, y1) in &openings[1..] {
        let place = |p: V3| -> (V3, f32) {
            match w {
                0 => (v(p.0, p.1, hz + p.2), 0.0),
                1 => (v(-p.0, p.1, -hz - p.2), PI),
                2 => (v(-hx - p.2, p.1, p.0), -PI / 2.0),
                _ => (v(hx + p.2, p.1, -p.0), PI / 2.0),
            }
        };
        let (cx, cy, w2, h2) = ((a + b) * 0.5, (y0 + y1) * 0.5, (b - a) * 0.5, (y1 - y0) * 0.5);
        for (ox, oy, sx, sy) in [(0.0, h2, w2 + 0.06, 0.05), (0.0, -h2, w2 + 0.1, 0.06), (w2, 0.0, 0.05, h2), (-w2, 0.0, 0.05, h2), (0.0, 0.0, w2, 0.02), (0.0, 0.0, 0.02, h2)] {
            let (p, yaw) = place(v(cx + ox, cy + oy, 0.0));
            c.trim.boxy(p, v(sx, sy, 0.17), yaw, (0.0, 0.0));
        }
    }
    {
        // door: planks hinged at x = 0.7, opened ~35 degrees inward
        let yaw = 0.6f32;
        let hinge = v(0.72, 0.0, hz - 0.05);
        let mut x = 0.0;
        while x < 1.0 {
            let local = v(x + 0.07, 1.0, 0.0);
            let p = rot_y(local, yaw).add(hinge);
            c.trim.boxy(p, v(0.065, 1.0, 0.03), yaw, (0.0, 0.0));
            x += 0.14;
        }
        for yb in [0.3, 1.7] {
            c.trim.boxy(rot_y(v(0.5, yb, -0.05), yaw).add(hinge), v(0.48, 0.06, 0.02), yaw, (0.0, 0.0));
        }
        c.dark.boxy(rot_y(v(0.88, 1.0, 0.05), yaw).add(hinge), v(0.02, 0.06, 0.03), yaw, (0.0, 0.0));
    }
    // ---- interior
    // table (center-west) with plates and a lantern spot at (-1.2, 0.78, 0.2)
    let t = v(-1.2, 0.0, 0.2);
    c.trim.boxy(t.add(v(0.0, 0.76, 0.0)), v(0.6, 0.03, 0.42), 0.0, (0.0, 0.0));
    for (dx, dz) in [(-0.52, -0.34), (0.52, -0.34), (-0.52, 0.34), (0.52, 0.34)] {
        c.trim.boxy(t.add(v(dx, 0.37, dz)), v(0.035, 0.37, 0.035), 0.0, (0.0, 0.0));
    }
    for (dx, yaw) in [(-0.95f32, 0.2f32), (0.9, PI + 0.4)] {
        let ch = t.add(v(dx, 0.0, 0.1));
        c.trim.boxy(ch.add(v(0.0, 0.45, 0.0)), v(0.22, 0.025, 0.22), yaw, (0.0, 0.0));
        for (lx, lz) in [(-0.18f32, -0.18f32), (0.18, -0.18), (-0.18, 0.18), (0.18, 0.18)] {
            c.trim.boxy(ch.add(rot_y(v(lx, 0.22, lz), yaw)), v(0.022, 0.22, 0.022), yaw, (0.0, 0.0));
        }
        c.trim.boxy(ch.add(rot_y(v(-0.2, 0.75, 0.0), yaw)), v(0.02, 0.3, 0.2), yaw, (0.0, 0.0));
    }
    for k in 0..3 {
        c.trim.tube(&[t.add(v(-0.3 + k as f32 * 0.3, 0.79, 0.15)), t.add(v(-0.3 + k as f32 * 0.3, 0.80, 0.15))], &[0.11, 0.11], 16, 0.0, 0, true);
    }
    c.dark.tube(&[t.add(v(0.2, 0.79, -0.15)), t.add(v(0.2, 0.9, -0.15))], &[0.05, 0.045], 12, 0.0, 0, true); // mug
    // lantern body (frame; the glowing glass is a Bevy mesh in the game)
    let ln = t.add(v(0.0, 0.79, -0.1));
    c.dark.tube(&[ln, ln.add(v(0.0, 0.03, 0.0))], &[0.08, 0.08], 12, 0.0, 0, true);
    c.dark.tube(&[ln.add(v(0.0, 0.25, 0.0)), ln.add(v(0.0, 0.3, 0.0)), ln.add(v(0.0, 0.34, 0.0))], &[0.08, 0.05, 0.01], 12, 0.0, 0, true);
    for k in 0..4 {
        let a = k as f32 * PI / 2.0 + PI / 4.0;
        c.dark.boxy(ln.add(v(a.cos() * 0.07, 0.14, a.sin() * 0.07)), v(0.006, 0.12, 0.006), 0.0, (0.0, 0.0));
    }
    // bed in the back-east corner
    let b = v(2.15, 0.0, -1.55);
    c.trim.boxy(b.add(v(0.0, 0.3, 0.0)), v(0.95, 0.06, 0.48), 0.0, (0.0, 0.0));
    for (dx, dz, hh) in [(-0.95, -0.48, 0.45), (0.95, -0.48, 0.75), (-0.95, 0.48, 0.45), (0.95, 0.48, 0.75)] {
        c.trim.boxy(b.add(v(dx, hh * 0.5, dz)), v(0.04, hh * 0.5, 0.04), 0.0, (0.0, 0.0));
    }
    c.trim.boxy(b.add(v(0.95, 0.55, 0.0)), v(0.025, 0.18, 0.46), 0.0, (0.0, 0.0));
    c.cloth.boxy(b.add(v(0.0, 0.42, 0.0)), v(0.9, 0.08, 0.44), 0.0, (0.0, 0.0)); // mattress+blanket
    c.cloth.boxy(b.add(v(-0.25, 0.51, 0.02)), v(0.6, 0.025, 0.47), 0.0, (0.0, 0.03)); // folded blanket
    c.trim.boxy(b.add(v(0.72, 0.53, 0.0)), v(0.16, 0.06, 0.3), 0.0, (0.0, 0.0)); // pillow (light)
    // stove + pipe in the east-front corner, firewood stack beside
    let s = v(2.4, 0.0, 1.3);
    c.dark.boxy(s.add(v(0.0, 0.38, 0.0)), v(0.32, 0.3, 0.28), 0.0, (0.0, 0.0));
    c.dark.boxy(s.add(v(0.0, 0.7, 0.0)), v(0.36, 0.02, 0.32), 0.0, (0.0, 0.0));
    for (dx, dz) in [(-0.25, -0.2), (0.25, -0.2), (-0.25, 0.2), (0.25, 0.2)] {
        c.dark.boxy(s.add(v(dx, 0.04, dz)), v(0.03, 0.04, 0.03), 0.0, (0.0, 0.0));
    }
    c.dark.tube(&[s.add(v(0.1, 0.7, 0.0)), s.add(v(0.1, 1.6, 0.0)), s.add(v(0.1, 2.0, -0.2)), s.add(v(0.1, ridge + 0.6, -0.6))], &[0.07, 0.07, 0.07, 0.07], 12, 0.0, 0, false);
    for k in 0..12 {
        let (row, col) = (k / 4, k % 4);
        c.logs.tube(&[s.add(v(-0.75 + col as f32 * 0.13 - 0.04 * row as f32, 0.07 + row as f32 * 0.12, -0.3)), s.add(v(-0.75 + col as f32 * 0.13 - 0.04 * row as f32, 0.07 + row as f32 * 0.12, 0.25))], &[0.06, 0.06], 7, 0.15, k, true);
    }
    // shelves with books/jars on the back wall
    for (k, y) in [1.2f32, 1.6].into_iter().enumerate() {
        let sh = v(-1.5, y, -hz + 0.25);
        c.trim.boxy(sh, v(0.9, 0.02, 0.13), 0.0, (0.0, 0.0));
        let mut x = -0.85;
        while x < 0.8 {
            let w = rng.r(0.025, 0.05);
            let h = rng.r(0.15, 0.25);
            if k == 0 {
                c.cloth.boxy(sh.add(v(x + w, h * 0.5 + 0.02, 0.0)), v(w, h * 0.5, 0.09), 0.0, (0.0, rng.r(-0.1, 0.1)));
            } else {
                c.dark.tube(&[sh.add(v(x + 0.05, 0.02, 0.0)), sh.add(v(x + 0.05, 0.02 + h * 0.8, 0.0))], &[0.045, 0.04], 10, 0.0, 0, true);
                x += 0.06;
            }
            x += w * 2.0 + 0.008;
        }
    }
    // rug
    c.cloth.boxy(v(0.3, 0.07, 0.2), v(1.1, 0.008, 0.75), 0.0, (0.0, 0.0));
    // counter + cabinet along the west wall, north end
    c.trim.boxy(v(-hx + 0.45, 0.45, -1.4), v(0.3, 0.45, 0.7), 0.0, (0.0, 0.0));
    c.trim.boxy(v(-hx + 0.45, 0.92, -1.4), v(0.33, 0.025, 0.74), 0.0, (0.0, 0.0));
    c.dark.boxy(v(-hx + 0.45, 0.98, -1.2), v(0.2, 0.05, 0.15), 0.0, (0.0, 0.0)); // washbasin
    // chimney (stone, outside the east gable)
    let mut y = -0.3;
    while y < ridge + 1.0 {
        let w = if y < wall_top { 0.55 } else { 0.4 };
        let mut zz = -w;
        while zz < w {
            let sw = rng.r(0.12, 0.22);
            for xo in [hx + 0.2, hx + 0.2 + w * 1.6] {
                c.stone.boxy(v(xo, y + 0.08, zz + sw * 0.5), v(0.1, rng.r(0.06, 0.09), sw * 0.48), rng.r(-0.1, 0.1), (rng.r(-0.05, 0.05), rng.r(-0.05, 0.05)));
            }
            zz += sw;
        }
        let mut xx = hx + 0.2;
        while xx < hx + 0.2 + w * 1.6 {
            let sw = rng.r(0.12, 0.22);
            for zo in [-w, w] {
                c.stone.boxy(v(xx + sw * 0.5, y + 0.08, zo), v(sw * 0.48, rng.r(0.06, 0.09), 0.1), rng.r(-0.1, 0.1), (rng.r(-0.05, 0.05), rng.r(-0.05, 0.05)));
            }
            xx += sw;
        }
        y += 0.16;
    }
    // foundation stones under the walls
    for k in 0..60 {
        let t = k as f32 / 60.0 * 4.0;
        let (px, pz) = match t as usize { 0 => (-hx + (t.fract()) * 2.0 * hx, hz), 1 => (hx, hz - t.fract() * 2.0 * hz), 2 => (hx - t.fract() * 2.0 * hx, -hz), _ => (-hx, -hz + t.fract() * 2.0 * hz) };
        c.stone.boxy(v(px, -0.12, pz), v(rng.r(0.15, 0.25), 0.15, rng.r(0.15, 0.25)), rng.r(0.0, 1.5), (rng.r(-0.1, 0.1), rng.r(-0.1, 0.1)));
    }
    c
}

/// Small dock on the lake shore: planks on posts (local: shore at z=0, out along -z).
fn dock(seed: u64) -> Mesh {
    let mut rng = Rng::new(seed);
    let mut m = Mesh::default();
    let len = 7.0;
    let mut z = 0.0;
    while z < len {
        m.boxy(v(rng.r(-0.02, 0.02), 0.0, -z - 0.11), v(0.75 + rng.r(-0.05, 0.05), 0.03, 0.1), rng.r(-0.03, 0.03), (0.0, rng.r(-0.02, 0.02)));
        z += 0.23;
    }
    for zz in [0.3, 2.5, 4.7, 6.8] {
        for x in [-0.7, 0.7] {
            m.tube(&[v(x, -3.0, -zz), v(x, 0.25, -zz)], &[0.09, 0.08], 8, 0.08, 3, true);
        }
    }
    m
}

fn main() {
    let out = std::env::args().nth(1).expect("usage: assetgen <out-dir> [quick]");
    let quick = std::env::args().nth(2).is_some_and(|a| a == "quick");
    std::fs::create_dir_all(&out).unwrap();
    let p = |n: &str| format!("{out}/{n}.glb");
    let step = if quick { 1.3 } else { 0.62 };
    write_glb(&terrain(-HALF, HALF, -HALF, HALF, step), &p("terrain"), "terrain");
    let (mx, mz) = (MIRROR_HALF[0], MIRROR_HALF[1]);
    write_glb(&terrain(LAKE[0] - mx, LAKE[0] + mx, LAKE[1] - mz, LAKE[1] + mz, step * 1.5), &p("terrain-lake"), "terrain_lake");
    for (k, (seed, h)) in [(1u64, 19.0f32), (2, 15.0), (3, 23.0)].into_iter().enumerate() {
        let (wood, needles) = spruce(seed, h, if quick { 0.4 } else { 0.7 });
        write_glb(&wood, &p(&format!("spruce-wood-{}", k + 1)), "wood");
        write_glb(&needles, &p(&format!("spruce-leaf-{}", k + 1)), "leaf_needles");
    }
    write_glb(&snag(9, 12.0), &p("snag-1"), "snag");
    write_glb(&log(4, 7.0, 0.35), &p("log-1"), "log");
    write_glb(&log(5, 4.5, 0.25), &p("log-2"), "log");
    write_glb(&stump(6), &p("stump-1"), "stump");
    write_glb(&grass(7, 1700, 3.0), &p("grass-1"), "leaf_grass");
    // fern clump: 4 ferns per instance (fewer instances = less CPU per frame in Safari)
    let mut clump = Mesh::default();
    for (k, (x, z, sc)) in [(0.0f32, 0.0f32, 1.0f32), (1.3, 0.6, 0.8), (-0.9, 1.1, 0.9), (0.4, -1.3, 0.7)].into_iter().enumerate() {
        let f = fern(8 + k as u64);
        let base = clump.p.len() as u32;
        clump.p.extend(f.p.iter().map(|p| v(p.0 * sc + x, p.1 * sc, p.2 * sc + z)));
        clump.n.extend_from_slice(&f.n);
        clump.i.extend(f.i.iter().map(|i| i + base));
    }
    write_glb(&clump, &p("fern-1"), "leaf_fern");
    write_glb(&dock(10), &p("dock"), "dock");
    let c = cabin(12);
    for (name, m) in [("cabin-logs", &c.logs), ("cabin-roof", &c.roof), ("cabin-trim", &c.trim), ("cabin-dark", &c.dark), ("cabin-cloth", &c.cloth), ("cabin-stone", &c.stone)] {
        write_glb(m, &p(name), name);
    }
    let _ = Mesh::translate;
}
