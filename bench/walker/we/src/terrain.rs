//! World layout + ground height function. Shared by the game (walkable heightfield, placement) and by
//! tools/assetgen (terrain meshes), so the visible ground and the walkable ground are the same function.

pub const WATER: f32 = 0.0;
pub const LAKE: [f32; 2] = [-34.0, -30.0];
pub const LAKE_R: [f32; 2] = [24.0, 17.0];
pub const CABIN: [f32; 2] = [-4.0, -14.0];
/// Terrain covers [-HALF, HALF]² in x and z.
pub const HALF: f32 = 130.0;
/// Inside this lake value (`lake_e`) the terrain mesh has a hole: the mirrored world shows through the water.
pub const HOLE_E: f32 = 0.9;
/// Mirrored terrain crop around the lake: half extents in x, z.
pub const MIRROR_HALF: [f32; 2] = [52.0, 44.0];

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
pub fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn hash3(x: i32, y: i32, z: i32, s: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343) ^ (y as u32).wrapping_mul(0xd816_3841) ^ (z as u32).wrapping_mul(0xcb1a_b31f) ^ s.wrapping_mul(0x1656_67b1);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^= h >> 15;
    (h & 0xffffff) as f32 / 0x800000 as f32 - 1.0
}

/// Value noise in [-1, 1].
pub fn noise3(x: f32, y: f32, z: f32, s: u32) -> f32 {
    let (fx, fy, fz) = (x.floor(), y.floor(), z.floor());
    let (ix, iy, iz) = (fx as i32, fy as i32, fz as i32);
    let (tx, ty, tz) = (x - fx, y - fy, z - fz);
    let (ux, uy, uz) = (tx * tx * (3.0 - 2.0 * tx), ty * ty * (3.0 - 2.0 * ty), tz * tz * (3.0 - 2.0 * tz));
    let c = |a, b, cc| hash3(ix + a, iy + b, iz + cc, s);
    let x00 = lerp(c(0, 0, 0), c(1, 0, 0), ux);
    let x10 = lerp(c(0, 1, 0), c(1, 1, 0), ux);
    let x01 = lerp(c(0, 0, 1), c(1, 0, 1), ux);
    let x11 = lerp(c(0, 1, 1), c(1, 1, 1), ux);
    lerp(lerp(x00, x10, uy), lerp(x01, x11, uy), uz)
}

pub fn fbm2(x: f32, z: f32, oct: u32, s: u32) -> f32 {
    let (mut a, mut f, mut sum, mut norm) = (1.0, 1.0, 0.0, 0.0);
    for i in 0..oct {
        sum += a * noise3(x * f, 0.37 * i as f32, z * f, s + i);
        norm += a;
        a *= 0.5;
        f *= 2.03;
    }
    sum / norm
}

/// Lake shape: < 1 inside the shoreline.
pub fn lake_e(x: f32, z: f32) -> f32 {
    let dx = (x - LAKE[0]) / LAKE_R[0];
    let dz = (z - LAKE[1]) / LAKE_R[1];
    (dx * dx + dz * dz).sqrt() + 0.1 * fbm2(x * 0.06, z * 0.06, 3, 91)
}

fn hills(x: f32, z: f32) -> f32 {
    1.6 + 3.2 * fbm2(x * 0.012, z * 0.012, 4, 11) + 0.5 * fbm2(x * 0.07, z * 0.07, 3, 23)
}

/// Ground height at (x, z). Inside the lake: a shallow beach down to 1 m under water (walkable test fails there).
pub fn ground(x: f32, z: f32) -> f32 {
    let mut h = hills(x, z) + 0.06 * fbm2(x * 0.6, z * 0.6, 2, 31);
    let r = x.abs().max(z.abs());
    if r > 85.0 {
        h += (r - 85.0).powi(2) * 0.012;
    }
    // clearing around the cabin: flat, at the cabin's height
    let hc = cabin_floor() - 0.05;
    let dc = ((x - CABIN[0]).powi(2) + (z - CABIN[1]).powi(2)).sqrt();
    h = lerp(h, hc + 0.03 * fbm2(x * 0.5, z * 0.5, 2, 5), smooth(15.0, 6.5, dc));
    // lake shore: low banks, then a beach down to under the water
    let e = lake_e(x, z);
    let shore = WATER + 0.45 + 0.2 * fbm2(x * 0.2, z * 0.2, 2, 3);
    h = lerp(shore, h.max(shore), smooth(1.0, 1.6, e));
    if e < 1.0 {
        h = lerp(WATER - 1.0, shore, smooth(HOLE_E, 1.0, e));
    }
    h
}

/// Cabin floor height (the clearing is flattened to it).
pub fn cabin_floor() -> f32 {
    hills(CABIN[0], CABIN[1]).max(WATER + 0.9) + 0.1
}
