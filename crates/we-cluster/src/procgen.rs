//! Deterministic procedural test meshes (terrain, rock, tree) of a requested triangle count,
//! so cluster tests and benchmarks do not depend on downloads.

use crate::mesh::{SourceMesh, add, compute_normals, cross, length, normalize_or, scale, sub};
use std::collections::HashMap;
use std::f32::consts::TAU;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// 200 m heightfield, fBm hills (open mesh with a border).
    Terrain,
    /// Closed, noise-displaced cube-sphere (watertight: good for crack tests).
    Rock,
    /// Branching tubes + disconnected leaf cards (foliage stress case).
    Tree,
    /// Mandelbulb, about 2.4 m across: a closed fractal surface with detail at every scale (polygon benchmark,
    /// `bench/fractal`). Vertex colours from the orbit trap. No seed: there is only one.
    Bulb,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Kind> {
        match s {
            "terrain" => Some(Kind::Terrain),
            "rock" => Some(Kind::Rock),
            "tree" => Some(Kind::Tree),
            "bulb" => Some(Kind::Bulb),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Kind::Terrain => "terrain",
            Kind::Rock => "rock",
            Kind::Tree => "tree",
            Kind::Bulb => "bulb",
        }
    }
}

/// Generates a mesh of roughly `tris` triangles (within a few percent).
pub fn generate(kind: Kind, tris: usize, seed: u64) -> SourceMesh {
    let tris = tris.max(32);
    match kind {
        Kind::Terrain => terrain(tris, seed),
        Kind::Rock => rock(tris, seed),
        Kind::Tree => tree(tris, seed),
        Kind::Bulb => bulb(tris),
    }
}

// ---------------------------------------------------------------- noise

/// SplitMix64: tiny deterministic RNG.
pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in [0, 1).
    pub fn f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }
    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.f32()
    }
}

fn hash3(x: i32, y: i32, z: i32, seed: u64) -> f32 {
    let mut h = seed
        ^ (x as u32 as u64).wrapping_mul(0x8DA6_B343)
        ^ (y as u32 as u64).wrapping_mul(0xD816_3841) << 1
        ^ (z as u32 as u64).wrapping_mul(0xCB1A_B31F) << 2;
    h = (h ^ (h >> 33)).wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    h = (h ^ (h >> 33)).wrapping_mul(0xC4CE_B9FE_1A85_EC53);
    h ^= h >> 33;
    (h >> 40) as f32 / (1u64 << 23) as f32 - 1.0 // [-1, 1)
}

fn value_noise(p: [f32; 3], seed: u64) -> f32 {
    let f = [p[0].floor(), p[1].floor(), p[2].floor()];
    let i = [f[0] as i32, f[1] as i32, f[2] as i32];
    let t = [p[0] - f[0], p[1] - f[1], p[2] - f[2]];
    let s = t.map(|v| v * v * (3.0 - 2.0 * v));
    let mut acc = 0.0;
    for dz in 0..2 {
        for dy in 0..2 {
            for dx in 0..2 {
                let w = (if dx == 1 { s[0] } else { 1.0 - s[0] })
                    * (if dy == 1 { s[1] } else { 1.0 - s[1] })
                    * (if dz == 1 { s[2] } else { 1.0 - s[2] });
                acc += w * hash3(i[0] + dx, i[1] + dy, i[2] + dz, seed);
            }
        }
    }
    acc
}

fn fbm(p: [f32; 3], octaves: u32, seed: u64) -> f32 {
    let (mut sum, mut amp, mut freq) = (0.0, 0.5, 1.0);
    for o in 0..octaves {
        sum += amp * value_noise(scale(p, freq), seed.wrapping_add(o as u64 * 1013));
        amp *= 0.5;
        freq *= 2.03;
    }
    sum
}

// ---------------------------------------------------------------- terrain

fn terrain(tris: usize, seed: u64) -> SourceMesh {
    let n = ((tris as f64 / 2.0).sqrt().round() as usize).max(2); // quads per side
    let size = 200.0f32;
    let height = |x: f32, z: f32| -> f32 {
        let p = [x * 0.012, 0.0, z * 0.012];
        let ridge = 1.0 - fbm(scale(p, 0.5), 4, seed ^ 7).abs() * 2.0;
        fbm(p, 9, seed) * 28.0 + ridge * 6.0
    };
    let mut m = SourceMesh::default();
    let row = n + 1;
    m.positions.reserve(row * row);
    for j in 0..row {
        for i in 0..row {
            let (u, v) = (i as f32 / n as f32, j as f32 / n as f32);
            let (x, z) = ((u - 0.5) * size, (v - 0.5) * size);
            m.positions.push([x, height(x, z), z]);
            m.uvs.push([u * 16.0, v * 16.0]);
        }
    }
    m.indices.reserve(n * n * 6);
    for j in 0..n {
        for i in 0..n {
            let a = (j * row + i) as u32;
            let (b, c, d) = (a + 1, a + row as u32, a + row as u32 + 1);
            // Y-up, counter-clockwise seen from above.
            m.indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    m.normals = compute_normals(&m.positions, &m.indices);
    m
}

// ---------------------------------------------------------------- rock

fn rock(tris: usize, seed: u64) -> SourceMesh {
    let mut m = cube_sphere(tris);
    for (p, uv) in m.positions.iter_mut().zip(&mut m.uvs) {
        let dir = *p;
        let big = fbm(scale(dir, 1.3), 3, seed) * 0.45;
        let detail = fbm(scale(dir, 6.0), 7, seed ^ 99) * 0.12;
        let r = 1.6 * (1.0 + big + detail);
        *p = [dir[0] * r, dir[1] * r * 0.7, dir[2] * r];
        *uv = [(dir[0] + 1.0) * 2.0, (dir[2] + 1.0) * 2.0];
    }
    m.normals = compute_normals(&m.positions, &m.indices);
    m
}

/// Closed unit sphere from a cube with `sqrt(tris / 12)` quads per side: positions = directions, uvs zero, no normals.
fn cube_sphere(tris: usize) -> SourceMesh {
    let s = ((tris as f64 / 12.0).sqrt().round() as u32).max(1); // quads per cube-face side
    let mut lookup: HashMap<(u32, u32, u32), u32> = HashMap::new();
    let mut m = SourceMesh::default();
    let mut vid = |m: &mut SourceMesh, l: (u32, u32, u32)| -> u32 {
        *lookup.entry(l).or_insert_with(|| {
            let c = [l.0, l.1, l.2].map(|v| v as f32 / s as f32 * 2.0 - 1.0);
            m.positions.push(normalize_or(c, [0.0, 1.0, 0.0]));
            m.uvs.push([0.0; 2]);
            (m.positions.len() - 1) as u32
        })
    };
    // Six faces: (fixed axis, fixed value, axis u, axis v), oriented so normals point outwards.
    for face in 0..6u32 {
        let axis = face / 2;
        let hi = face % 2 == 1;
        let (ua, va) = ((axis + 1) % 3, (axis + 2) % 3);
        for j in 0..s {
            for i in 0..s {
                let lat = |di: u32, dj: u32| {
                    let mut l = [0u32; 3];
                    l[axis as usize] = if hi { s } else { 0 };
                    l[ua as usize] = i + di;
                    l[va as usize] = j + dj;
                    (l[0], l[1], l[2])
                };
                let a = vid(&mut m, lat(0, 0));
                let b = vid(&mut m, lat(1, 0));
                let c = vid(&mut m, lat(0, 1));
                let d = vid(&mut m, lat(1, 1));
                if hi {
                    m.indices.extend_from_slice(&[a, b, d, a, d, c]);
                } else {
                    m.indices.extend_from_slice(&[a, d, b, a, c, d]);
                }
            }
        }
    }
    m
}

// ---------------------------------------------------------------- bulb

/// Power-8 Mandelbulb (z -> z^8 + c in spherical coordinates): distance estimate at `c` (Hart et al. 1989 for the
/// method) and the orbit trap (smallest |z|), or `None` inside the set.
fn bulb_distance(c: [f32; 3]) -> Option<(f32, f32)> {
    let (mut z, mut dr, mut trap) = (c, 1.0f32, f32::MAX);
    for _ in 0..12 {
        let r = length(z);
        if r > 2.0 {
            return Some((0.5 * r.ln() * r / dr, trap));
        }
        trap = trap.min(r);
        dr = 8.0 * r.powi(7) * dr + 1.0;
        let (theta, phi) = ((z[1] / r.max(1e-9)).clamp(-1.0, 1.0).acos() * 8.0, z[2].atan2(z[0]) * 8.0);
        let r8 = r.powi(8);
        z = add(scale([theta.sin() * phi.cos(), theta.cos(), theta.sin() * phi.sin()], r8), c);
    }
    None
}

/// The surface seen from outside: every vertex of a cube-sphere is marched towards the centre up to the fractal.
fn bulb(tris: usize) -> SourceMesh {
    let mut m = cube_sphere(tris);
    m.colors = m.positions.iter_mut().zip(&mut m.uvs).map(|(p, uv)| {
        let dir = *p;
        let (mut r, mut trap) = (1.3f32, 1.0f32);
        for _ in 0..400 {
            let Some((d, t)) = bulb_distance(scale(dir, r)) else { break };
            trap = t;
            if d < 2e-4 || r < 0.2 {
                break;
            }
            r -= d * 0.8;
        }
        *p = scale(dir, r);
        *uv = [dir[0], dir[2]];
        // folds (small trap; it runs 0.65..1.0 over the surface) red, the outer skin sand
        let k = ((trap - 0.65) / 0.35).clamp(0.0, 1.0);
        [0.62 + 0.2 * k, 0.1 + 0.6 * k, 0.03 + 0.45 * k, 1.0]
    }).collect();
    m.normals = compute_normals(&m.positions, &m.indices);
    m
}

// ---------------------------------------------------------------- tree

struct Branch {
    a: [f32; 3],
    b: [f32; 3],
    r0: f32,
    r1: f32,
    terminal: bool,
}

fn tree_skeleton(seed: u64) -> Vec<Branch> {
    let mut rng = Rng::new(seed);
    let mut out = Vec::new();
    fn grow(out: &mut Vec<Branch>, rng: &mut Rng, a: [f32; 3], dir: [f32; 3], len: f32, r: f32, depth: u32) {
        let b = add(a, scale(dir, len));
        let terminal = depth == 4;
        out.push(Branch { a, b, r0: r, r1: r * 0.65, terminal });
        if terminal {
            return;
        }
        let children = if depth == 0 { 9 } else { 5 };
        for k in 0..children {
            let t = 0.3 + 0.7 * (k as f32 + rng.f32()) / children as f32;
            let start = add(a, scale(dir, len * t));
            let up = if dir[1].abs() > 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
            let side = normalize_or(cross(dir, up), [1.0, 0.0, 0.0]);
            let side2 = cross(dir, side);
            let ang = rng.range(0.0, TAU);
            let tilt = rng.range(0.5, 1.0);
            let off = add(scale(side, ang.cos()), scale(side2, ang.sin()));
            let nd = normalize_or(add(add(scale(dir, 1.0 - tilt * 0.6), scale(off, tilt)), [0.0, 0.25, 0.0]), dir);
            let rr = r * (1.0 - t * 0.35) * 0.55;
            let child_len = len * rng.range(0.45, 0.65);
            grow(out, rng, start, nd, child_len, rr, depth + 1);
        }
    }
    grow(&mut out, &mut rng, [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 9.0, 0.45, 0);
    out
}

fn tube_dims(br: &Branch, detail: f32) -> (u32, u32) {
    let len = length(sub(br.b, br.a));
    let sides = ((br.r0 * detail * 6.0).round() as u32).clamp(3, 256);
    let rings = ((len * detail * 0.8).round() as u32).clamp(1, 4096);
    (sides, rings)
}

fn tree(tris: usize, seed: u64) -> SourceMesh {
    let skel = tree_skeleton(seed);
    let terminals = skel.iter().filter(|b| b.terminal).count().max(1);
    // ~45 % of the triangles go to bark tubes, the rest to leaf cards (2 triangles each).
    let tube_target = tris as f64 * 0.45;
    let count_tube = |d: f32| -> f64 {
        skel.iter().map(|b| {
            let (s, r) = tube_dims(b, d);
            2.0 * s as f64 * r as f64
        }).sum()
    };
    let (mut lo, mut hi) = (0.01f32, 4096.0f32);
    for _ in 0..60 {
        let mid = (lo * hi).sqrt();
        if count_tube(mid) < tube_target { lo = mid } else { hi = mid }
    }
    let detail = lo;
    let tube_tris = count_tube(detail);
    let leaves_per_branch = (((tris as f64 - tube_tris) / 2.0) / terminals as f64).max(1.0) as usize;

    let mut m = SourceMesh::default();
    let mut rng = Rng::new(seed ^ 0xA5A5);
    // Material slots: 0 = bark (tubes), 1 = leaf cards.
    for br in &skel {
        let (sides, rings) = tube_dims(br, detail);
        let axis = sub(br.b, br.a);
        let dir = normalize_or(axis, [0.0, 1.0, 0.0]);
        let up = if dir[1].abs() > 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
        let s1 = normalize_or(cross(dir, up), [1.0, 0.0, 0.0]);
        let s2 = cross(dir, s1);
        let base = m.positions.len() as u32;
        for ri in 0..=rings {
            let t = ri as f32 / rings as f32;
            let c = add(br.a, scale(axis, t));
            let r = br.r0 + (br.r1 - br.r0) * t;
            for si in 0..=sides {
                // `sides + 1` columns: the u-seam is duplicated (as real assets do).
                let a = si as f32 / sides as f32 * TAU;
                let n = add(scale(s1, a.cos()), scale(s2, a.sin()));
                let bump = 1.0 + 0.08 * value_noise(scale(add(c, n), 3.0), seed);
                m.positions.push(add(c, scale(n, r * bump)));
                m.normals.push(n);
                m.uvs.push([si as f32 / sides as f32, t * length(axis)]);
                m.slots.push(0);
            }
        }
        let row = sides + 1;
        for ri in 0..rings {
            for si in 0..sides {
                let a = base + ri * row + si;
                let (b, c, d) = (a + 1, a + row, a + row + 1);
                m.indices.extend_from_slice(&[a, b, d, a, d, c]);
            }
        }
        if br.terminal {
            for _ in 0..leaves_per_branch {
                let t = rng.f32();
                let c = add(add(br.a, scale(axis, t)), [rng.range(-0.6, 0.6), rng.range(-0.3, 0.5), rng.range(-0.6, 0.6)]);
                let n = normalize_or([rng.range(-1.0, 1.0), rng.range(0.2, 1.0), rng.range(-1.0, 1.0)], [0.0, 1.0, 0.0]);
                let t1 = normalize_or(cross(n, [0.3, 0.1, 0.9]), [1.0, 0.0, 0.0]);
                let t2 = cross(n, t1);
                let (w, h) = (0.09, 0.16);
                let base = m.positions.len() as u32;
                for (k, (u, v)) in [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].into_iter().enumerate() {
                    m.positions.push(add(c, add(scale(t1, u * w), scale(t2, v * h))));
                    m.normals.push(n);
                    m.uvs.push([[0.0, 1.0, 1.0, 0.0][k], [0.0, 0.0, 1.0, 1.0][k]]);
                    m.slots.push(1);
                }
                m.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            }
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_determinism() {
        for kind in [Kind::Terrain, Kind::Rock, Kind::Tree, Kind::Bulb] {
            let a = generate(kind, 20_000, 1);
            let b = generate(kind, 20_000, 1);
            a.validate().unwrap();
            let t = a.triangle_count() as f64;
            assert!((t / 20_000.0 - 1.0).abs() < 0.12, "{kind:?}: {t} triangles");
            assert_eq!(a.positions, b.positions);
            assert_eq!(a.indices, b.indices);
        }
    }

    #[test]
    fn bulb_is_closed_and_fractal() {
        let m = generate(Kind::Bulb, 100_000, 0);
        let mut edges = HashMap::new();
        for t in m.indices.chunks(3) {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                *edges.entry((a.min(b), a.max(b))).or_insert(0) += 1;
            }
        }
        assert!(edges.values().all(|n| *n == 2), "watertight");
        let r: Vec<f32> = m.positions.iter().map(|p| length(*p)).collect();
        let (lo, hi) = r.iter().fold((f32::MAX, 0.0f32), |(a, b), r| (a.min(*r), b.max(*r)));
        assert!(lo > 0.3 && hi < 1.3 && hi - lo > 0.2, "radius {lo}..{hi}");
        // detail does not run out: a finer mesh of the same surface has more area
        let area = |m: &SourceMesh| m.indices.chunks(3).map(|t| {
            let [a, b, c] = [0, 1, 2].map(|k| m.positions[t[k] as usize]);
            length(cross(sub(b, a), sub(c, a))) as f64 / 2.0
        }).sum::<f64>();
        let (coarse, fine) = (area(&generate(Kind::Bulb, 10_000, 0)), area(&generate(Kind::Bulb, 400_000, 0)));
        assert!(fine > coarse * 1.1, "area {coarse} -> {fine}");
    }
}
