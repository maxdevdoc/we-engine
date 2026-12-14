//! Procedural PBR texture sets (CC0 by construction: generated from noise here, no source images):
//! base colour (sRGB, alpha = coverage for cards), tangent-space normal (glTF convention: +Y = up in
//! the image) and ORM (R occlusion, G roughness, B metallic). All tile seamlessly (periodic noise).
//!
//! `we-cluster texgen --preset bark|rock|ground|leaf|needles|planks --size 512 -o dir [--seed 1] [--png]`

use crate::tex::{Rgba8, linear_to_srgb};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    Bark,
    Rock,
    Ground,
    Leaf,
    Needles,
    Planks,
}

impl Preset {
    pub const ALL: [Preset; 6] = [Preset::Bark, Preset::Rock, Preset::Ground, Preset::Leaf, Preset::Needles, Preset::Planks];
    pub fn parse(s: &str) -> Option<Preset> {
        Self::ALL.into_iter().find(|p| p.name() == s)
    }
    pub fn name(self) -> &'static str {
        match self {
            Preset::Bark => "bark",
            Preset::Rock => "rock",
            Preset::Ground => "ground",
            Preset::Leaf => "leaf",
            Preset::Needles => "needles",
            Preset::Planks => "planks",
        }
    }
}

/// One generated material: base colour, normal, ORM.
pub struct TextureSet {
    pub base: Rgba8,
    pub normal: Rgba8,
    pub orm: Rgba8,
}

// ---------------------------------------------------------------- periodic noise

fn hash(x: i64, y: i64, seed: u64) -> f32 {
    let mut h = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F) ^ seed.wrapping_mul(0x1656_67B1_9E37_79F9);
    h ^= h >> 31;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 29;
    (h >> 40) as f32 / (1u64 << 24) as f32
}

fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// Value noise on a lattice with periods `(px, py)` cells; `(x, y)` in cells. Range 0..1.
fn vnoise(x: f32, y: f32, px: i64, py: i64, seed: u64) -> f32 {
    let (ix, iy) = (x.floor() as i64, y.floor() as i64);
    let (fx, fy) = (fade(x - ix as f32), fade(y - iy as f32));
    let h = |a: i64, b: i64| hash(a.rem_euclid(px), b.rem_euclid(py), seed);
    let a = h(ix, iy) + (h(ix + 1, iy) - h(ix, iy)) * fx;
    let b = h(ix, iy + 1) + (h(ix + 1, iy + 1) - h(ix, iy + 1)) * fx;
    a + (b - a) * fy
}

/// Tileable fBm over uv ∈ [0,1)², base frequency `(fx, fy)` cells per tile. Range ≈ 0..1.
fn fbm(u: f32, v: f32, fx: i64, fy: i64, octaves: u32, seed: u64) -> f32 {
    let (mut s, mut a, mut n) = (0.0, 0.5, 0.0);
    for o in 0..octaves {
        let m = 1i64 << o;
        s += a * vnoise(u * (fx * m) as f32, v * (fy * m) as f32, fx * m, fy * m, seed.wrapping_add(o as u64 * 7919));
        n += a;
        a *= 0.5;
    }
    s / n
}

/// Tileable Worley noise: distances to the nearest and second-nearest feature point, in cells.
fn worley(u: f32, v: f32, cells: i64, seed: u64) -> (f32, f32, u64) {
    let (x, y) = (u * cells as f32, v * cells as f32);
    let (ix, iy) = (x.floor() as i64, y.floor() as i64);
    let (mut d1, mut d2, mut id) = (9.0f32, 9.0f32, 0u64);
    for dy in -1..=1 {
        for dx in -1..=1 {
            let (cx, cy) = (ix + dx, iy + dy);
            let (wx, wy) = (cx.rem_euclid(cells), cy.rem_euclid(cells));
            let px = cx as f32 + hash(wx, wy, seed);
            let py = cy as f32 + hash(wx, wy, seed ^ 0x55);
            let d = ((px - x).powi(2) + (py - y).powi(2)).sqrt();
            if d < d1 {
                d2 = d1;
                d1 = d;
                id = (wx * 7919 + wy) as u64;
            } else if d < d2 {
                d2 = d;
            }
        }
    }
    (d1, d2, id)
}

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}
fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
fn to8(x: f32) -> u8 {
    (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// Per-texel output of a generator: linear albedo, alpha, height (0..1), roughness, metallic, occlusion.
#[derive(Clone, Copy, Default)]
struct Texel {
    albedo: [f32; 3],
    alpha: f32,
    height: f32,
    rough: f32,
    metal: f32,
    ao: f32,
}

/// Builds the three maps from a texel function; normal from the height field (wrapping central
/// differences, `bump` = height units per texel at full scale), occlusion × height cavity.
fn build(size: u32, bump: f32, wrap: bool, f: impl Fn(f32, f32) -> Texel) -> TextureSet {
    let n = size as usize;
    let texels: Vec<Texel> = (0..n * n).map(|i| f(((i % n) as f32 + 0.5) / size as f32, ((i / n) as f32 + 0.5) / size as f32)).collect();
    let h = |x: i64, y: i64| -> f32 {
        let (x, y) = if wrap {
            (x.rem_euclid(n as i64), y.rem_euclid(n as i64))
        } else {
            (x.clamp(0, n as i64 - 1), y.clamp(0, n as i64 - 1))
        };
        texels[y as usize * n + x as usize].height
    };
    let mut base = Rgba8::new(size, size, [0; 4]);
    let mut normal = Rgba8::new(size, size, [0; 4]);
    let mut orm = Rgba8::new(size, size, [0; 4]);
    let scale = bump * size as f32 / 512.0;
    for y in 0..n {
        for x in 0..n {
            let t = texels[y * n + x];
            let (xi, yi) = (x as i64, y as i64);
            let dx = (h(xi + 1, yi) - h(xi - 1, yi)) * 0.5 * scale * 64.0;
            let dy = (h(xi, yi + 1) - h(xi, yi - 1)) * 0.5 * scale * 64.0;
            // glTF: +X right, +Y up in the image (rows grow downwards).
            let (nx, ny, nz) = (-dx, dy, 1.0f32);
            let l = (nx * nx + ny * ny + nz * nz).sqrt();
            // Cavity: how much lower than the 5x5 neighbourhood.
            let mut avg = 0.0;
            for oy in -2..=2 {
                for ox in -2..=2 {
                    avg += h(xi + ox, yi + oy);
                }
            }
            let cavity = (1.0 - (avg / 25.0 - t.height).max(0.0) * 6.0).clamp(0.3, 1.0);
            let c = t.albedo.map(linear_to_srgb);
            base.set(x as u32, y as u32, [to8(c[0]), to8(c[1]), to8(c[2]), to8(t.alpha)]);
            normal.set(x as u32, y as u32, [to8(nx / l * 0.5 + 0.5), to8(ny / l * 0.5 + 0.5), to8(nz / l * 0.5 + 0.5), 255]);
            orm.set(x as u32, y as u32, [to8(t.ao * cavity), to8(t.rough), to8(t.metal), 255]);
        }
    }
    TextureSet { base, normal, orm }
}

pub fn generate(p: Preset, size: u32, seed: u64) -> TextureSet {
    match p {
        Preset::Bark => bark(size, seed),
        Preset::Rock => rock(size, seed),
        Preset::Ground => ground(size, seed),
        Preset::Leaf => leaf(size, seed),
        Preset::Needles => needles(size, seed),
        Preset::Planks => planks(size, seed),
    }
}

/// Conifer bark: vertical plates split by deep fissures, a little lichen.
fn bark(size: u32, seed: u64) -> TextureSet {
    build(size, 2.2, true, |u, v| {
        let warp = fbm(u, v, 4, 2, 4, seed ^ 3) - 0.5;
        let (d1, d2, id) = worley(u + warp * 0.15, v * 0.35 + warp * 0.05, 7, seed);
        let plate = smooth(0.0, 0.18, d2 - d1); // 0 in fissures, 1 on plates
        let grain = fbm(u, v, 24, 6, 4, seed ^ 11);
        let plate_h = 0.55 + 0.3 * hash(id as i64, 1, seed) + 0.15 * grain;
        let height = plate * plate_h + (1.0 - plate) * 0.1 * grain;
        let lichen = smooth(0.68, 0.74, fbm(u, v, 8, 8, 5, seed ^ 77)) * plate;
        let base = mix3([0.04, 0.028, 0.02], [0.1, 0.075, 0.055], plate * (0.6 + 0.4 * grain));
        let albedo = mix3(base, [0.12, 0.13, 0.09], lichen * 0.6);
        Texel { albedo, alpha: 1.0, height, rough: 0.92 - 0.1 * plate * grain, metal: 0.0, ao: 0.5 + 0.5 * plate }
    })
}

/// Weathered granite: large warped boulder faces, sparse irregular cracks, strata, mineral speckle,
/// moss and lichen in the hollows.
fn rock(size: u32, seed: u64) -> TextureSet {
    build(size, 1.6, true, |u, v| {
        let big = fbm(u, v, 3, 3, 6, seed);
        let wu = u + 0.08 * (fbm(u, v, 4, 4, 4, seed ^ 21) - 0.5);
        let wv = v + 0.08 * (fbm(u, v, 4, 4, 4, seed ^ 22) - 0.5);
        let (d1, d2, id) = worley(wu, wv, 4, seed ^ 9);
        // only some cell borders crack, with varying width
        let open = smooth(0.45, 0.6, hash(id as i64, 3, seed));
        let crack = (1.0 - smooth(0.0, 0.035, d2 - d1)) * open;
        let strata = ((v * 9.0 + big * 3.0) * std::f32::consts::TAU).sin() * 0.5 + 0.5;
        let fine = fbm(u, v, 24, 24, 4, seed ^ 2);
        let speck = hash((u * size as f32) as i64, (v * size as f32) as i64, seed ^ 5);
        let height = big * 0.6 + 0.25 * fine + 0.08 * strata - crack * 0.3;
        let grey = 0.09 + 0.08 * big + 0.03 * strata + 0.03 * fine + if speck > 0.985 { 0.06 } else { 0.0 } - if speck < 0.02 { 0.03 } else { 0.0 };
        let warm = fbm(u, v, 2, 2, 3, seed ^ 13);
        let mut albedo = [grey * (1.0 + 0.12 * warm), grey * (1.0 + 0.04 * warm), grey * (0.95 - 0.05 * warm)];
        let lichen = smooth(0.66, 0.72, fbm(u, v, 9, 9, 4, seed ^ 44)) * (1.0 - crack);
        albedo = mix3(albedo, [0.17, 0.17, 0.13], lichen * 0.6);
        let moss = smooth(0.42, 0.3, height) * smooth(0.5, 0.62, fbm(u, v, 5, 5, 5, seed ^ 31));
        albedo = mix3(albedo, [0.03, 0.05, 0.02], moss * 0.85);
        albedo = mix3(albedo, [0.015, 0.015, 0.014], crack * 0.7);
        Texel { albedo, alpha: 1.0, height, rough: 0.82 + 0.1 * moss - 0.1 * big, metal: 0.0, ao: 1.0 - crack * 0.6 }
    })
}

/// Forest floor: dark humus, fallen needles in random directions, leaf litter, a few half-buried
/// stones, moss patches with ragged edges.
fn ground(size: u32, seed: u64) -> TextureSet {
    build(size, 1.2, true, |u, v| {
        let soil = fbm(u, v, 8, 8, 5, seed);
        let moss = smooth(0.52, 0.6, fbm(u, v, 3, 3, 5, seed ^ 17) + 0.12 * (fbm(u, v, 32, 32, 3, seed ^ 18) - 0.5));
        // Needles: thin segments, one per Worley cell, random direction, three layers.
        let mut needle = 0.0f32;
        let mut needle_tone = 0.0f32;
        for layer in 0..3u64 {
            let cells = 22 + layer as i64 * 9;
            let (x, y) = (u * cells as f32, v * cells as f32);
            let (ix, iy) = (x.floor() as i64, y.floor() as i64);
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let (cx, cy) = (ix + dx, iy + dy);
                    let (wx, wy) = (cx.rem_euclid(cells), cy.rem_euclid(cells));
                    let s = seed ^ (layer * 1013);
                    let (px, py) = (cx as f32 + hash(wx, wy, s), cy as f32 + hash(wx, wy, s ^ 1));
                    let a = hash(wx, wy, s ^ 2) * std::f32::consts::TAU;
                    let (dxn, dyn_) = (a.cos(), a.sin());
                    let (rx, ry) = (x - px, y - py);
                    let along = rx * dxn + ry * dyn_;
                    let across = (-rx * dyn_ + ry * dxn).abs();
                    let len = 0.9 + 0.6 * hash(wx, wy, s ^ 3);
                    if along.abs() < len && across < 0.045 {
                        let k = 1.0 - across / 0.045;
                        if k > needle {
                            needle = k;
                            needle_tone = hash(wx, wy, s ^ 4);
                        }
                    }
                }
            }
        }
        // Leaf litter: warped Worley blobs.
        let (l1, _, lid) = worley(u + 0.05 * fbm(u, v, 8, 8, 3, seed ^ 61), v, 9, seed ^ 60);
        let litter = smooth(0.42, 0.3, l1) * if hash(lid as i64, 0, seed) > 0.55 { 1.0 } else { 0.0 };
        let litter_tone = hash(lid as i64, 1, seed);
        // A few stones, irregular.
        let (d1, _, id) = worley(u + 0.04 * fbm(u, v, 16, 16, 3, seed ^ 42), v, 7, seed ^ 41);
        let pebble = smooth(0.24, 0.14, d1) * if hash(id as i64, 0, seed) > 0.9 { 1.0 } else { 0.0 };
        let height = 0.3 * soil + 0.2 * needle * (1.0 - moss) + 0.12 * litter * (1.0 - moss) + 0.45 * pebble + 0.15 * moss * fbm(u, v, 32, 32, 3, seed ^ 8);
        let mut albedo = mix3([0.018, 0.013, 0.009], [0.045, 0.032, 0.022], soil);
        albedo = mix3(albedo, mix3([0.045, 0.028, 0.015], [0.075, 0.048, 0.026], litter_tone), litter * (1.0 - moss) * 0.8);
        albedo = mix3(albedo, mix3([0.07, 0.04, 0.02], [0.13, 0.075, 0.035], needle_tone), needle * (1.0 - moss) * 0.85);
        albedo = mix3(albedo, mix3([0.02, 0.035, 0.012], [0.04, 0.06, 0.02], fbm(u, v, 16, 16, 3, seed ^ 9)), moss);
        albedo = mix3(albedo, [0.05, 0.048, 0.045], pebble);
        Texel { albedo, alpha: 1.0, height, rough: 0.95 - 0.2 * pebble - 0.1 * litter, metal: 0.0, ao: 1.0 }
    })
}

/// A broad leaf on a card (uv 0..1): pointed ellipse with midrib and veins; alpha = shape.
fn leaf(size: u32, seed: u64) -> TextureSet {
    build(size, 0.8, false, |u, v| {
        let (x, y) = (u * 2.0 - 1.0, v * 2.0 - 1.0); // y: -1 tip (top) .. 1 stem
        let t = (y + 1.0) * 0.5;
        let half_w = 0.62 * (std::f32::consts::PI * t.clamp(0.0, 1.0)).sin().powf(0.8) * (1.0 - 0.15 * t);
        let edge = half_w - x.abs();
        let alpha: f32 = if edge > 0.0 && y > -0.97 && y < 0.92 { 1.0 } else { 0.0 } + if x.abs() < 0.025 && y >= 0.9 { 1.0 } else { 0.0 };
        let rib = smooth(0.03, 0.0, x.abs());
        let vein = smooth(0.06, 0.0, ((y + x.abs() * 0.9) * 7.0).fract().min(1.0 - ((y + x.abs() * 0.9) * 7.0).fract()) * 0.3);
        let blotch = fbm(u, v, 6, 6, 4, seed);
        let albedo = mix3([0.05, 0.11, 0.025], [0.11, 0.17, 0.04], blotch);
        let albedo = mix3(albedo, [0.14, 0.18, 0.07], (rib + vein * 0.4).min(1.0));
        Texel { albedo, alpha: alpha.min(1.0), height: 0.5 + 0.2 * rib + 0.1 * vein - 0.1 * edge.min(0.2), rough: 0.55, metal: 0.0, ao: 1.0 }
    })
}

/// Conifer twig on a card (uv 0..1): a stem along v with needles both sides; alpha = shape.
fn needles(size: u32, seed: u64) -> TextureSet {
    build(size, 0.6, false, |u, v| {
        let x = u * 2.0 - 1.0;
        let stem = (x.abs() < 0.03 && v > 0.02 && v < 0.98) as u32 as f32;
        let mut cov = 0.0f32;
        let rows = 26;
        let k = (v * rows as f32).floor();
        for side in [-1.0f32, 1.0] {
            for dk in -1..=1 {
                let r = k + dk as f32;
                if r < 1.0 || r > rows as f32 - 2.0 {
                    continue;
                }
                let h = hash(r as i64, side as i64, seed);
                let len = 0.55 + 0.35 * h;
                let y0 = (r + 0.5) / rows as f32;
                // needle from the stem outwards and towards the tip (v = 0)
                let (dx, dy) = (side * 0.94, -0.34);
                let (px, py) = (x, (v - y0) * 2.0);
                let along = px * dx + py * dy;
                let across = (px * dy - py * dx).abs();
                if along > 0.0 && along < len && across < 0.035 * (1.0 - along / len * 0.6) {
                    cov = 1.0;
                }
            }
        }
        let alpha = cov.max(stem);
        let tone = fbm(u, v, 4, 8, 3, seed ^ 3);
        let albedo = if stem > 0.5 && cov < 0.5 { [0.07, 0.045, 0.03] } else { mix3([0.02, 0.06, 0.03], [0.05, 0.1, 0.045], tone) };
        Texel { albedo, alpha, height: 0.5 + 0.3 * alpha, rough: 0.6, metal: 0.0, ao: 1.0 }
    })
}

/// Weathered wooden planks (cabin walls/floors): 4 planks per tile along u, grain along v.
fn planks(size: u32, seed: u64) -> TextureSet {
    build(size, 1.0, true, |u, v| {
        let plank = (u * 4.0).floor();
        let fu = (u * 4.0).fract();
        let gap = smooth(0.0, 0.03, fu.min(1.0 - fu));
        let offs = hash(plank as i64, 0, seed);
        let grain = fbm(u, (v + offs).fract(), 32, 2, 5, seed ^ 7);
        let ring = ((grain * 18.0).sin() * 0.5 + 0.5).powf(3.0);
        let tone = 0.75 + 0.5 * hash(plank as i64, 1, seed);
        let albedo = mix3([0.09 * tone, 0.055 * tone, 0.03 * tone], [0.2 * tone, 0.13 * tone, 0.075 * tone], 0.6 * grain + 0.4 * ring);
        let albedo = mix3([0.01, 0.008, 0.006], albedo, gap);
        Texel { albedo, alpha: 1.0, height: gap * (0.6 + 0.2 * grain), rough: 0.85 - 0.1 * ring, metal: 0.0, ao: 0.4 + 0.6 * gap }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_tile_and_are_deterministic() {
        for p in Preset::ALL {
            let a = generate(p, 32, 1);
            let b = generate(p, 32, 1);
            assert_eq!(a.base, b.base, "{p:?}");
            assert_eq!((a.base.w, a.normal.w, a.orm.w), (32, 32, 32));
        }
        // Periodic noise: the texel left of column 0 equals the last column.
        let l = vnoise(-0.25, 0.5, 4, 4, 1);
        let r = vnoise(3.75, 0.5, 4, 4, 1);
        assert!((l - r).abs() < 1e-6);
    }
}
