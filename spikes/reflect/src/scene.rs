//! Cabin interior at night: log room (6 × 5 × 2.6 m) with a window in the back wall, a wall mirror, a table
//! with a chrome kettle, a chrome desk lamp (warm bulb), a glass bottle and a mug; moonlit clearing with firs
//! outside. Everything is primitives (no assets), deterministic.

use bevy::prelude::*;

pub const ROOM_HALF: Vec3 = Vec3::new(3.0, 1.3, 2.5);
pub const ROOM_CENTER: Vec3 = Vec3::new(0.0, 1.3, 0.0);
pub const WALL: f32 = 0.15;
/// Window opening in the back wall (z = -2.5): x range, y range.
pub const WIN_X: (f32, f32) = (-0.75, 0.75);
pub const WIN_Y: (f32, f32) = (0.9, 2.0);
pub const TABLE: Vec3 = Vec3::new(0.2, 0.75, -1.0);
pub const LAMP_BULB: Vec3 = Vec3::new(0.78, 1.17, -1.22);
pub const MIRROR_CENTER: Vec3 = Vec3::new(-2.99, 1.45, -0.3);

/// Named snapshot poses: (name, eye, look-at).
pub const POSES: &[(&str, [f32; 3], [f32; 3])] = &[
    ("room", [2.45, 1.62, 2.05], [-0.9, 1.15, -1.3]),
    ("mirror", [0.9, 1.55, 1.3], [-2.99, 1.4, -0.45]),
    ("kettle", [0.85, 1.18, -0.15], [0.0, 0.9, -1.0]),
    ("window", [0.1, 1.5, -0.4], [0.0, 1.3, -8.0]),
    ("corner", [-2.5, 1.7, 2.1], [1.2, 1.0, -1.6]),
];

pub fn pose(name: &str) -> Option<(Vec3, Vec3)> {
    POSES.iter().find(|p| p.0 == name).map(|p| (Vec3::from_array(p.1), Vec3::from_array(p.2)))
}

/// A box given by min/max corners.
pub struct Slab {
    pub min: Vec3,
    pub max: Vec3,
}

impl Slab {
    pub fn new(min: [f32; 3], max: [f32; 3]) -> Self {
        Slab { min: Vec3::from_array(min), max: Vec3::from_array(max) }
    }
    pub fn mesh(&self) -> Mesh {
        let s = self.max - self.min;
        Cuboid::new(s.x, s.y, s.z).into()
    }
    pub fn transform(&self) -> Transform {
        Transform::from_translation((self.min + self.max) * 0.5)
    }
}

/// Walls, floor, ceiling (with the window hole).
pub fn shell() -> Vec<Slab> {
    let (hx, hz, h, w) = (ROOM_HALF.x, ROOM_HALF.z, ROOM_HALF.y * 2.0, WALL);
    vec![
        // floor and ceiling
        Slab::new([-hx - w, -0.12, -hz - w], [hx + w, 0.0, hz + w]),
        Slab::new([-hx - w, h, -hz - w], [hx + w, h + 0.14, hz + w]),
        // front (+z), left (-x), right (+x)
        Slab::new([-hx - w, 0.0, hz], [hx + w, h, hz + w]),
        Slab::new([-hx - w, 0.0, -hz], [-hx, h, hz]),
        Slab::new([hx, 0.0, -hz], [hx + w, h, hz]),
        // back (-z) around the window
        Slab::new([-hx - w, 0.0, -hz - w], [WIN_X.0, h, -hz]),
        Slab::new([WIN_X.1, 0.0, -hz - w], [hx + w, h, -hz]),
        Slab::new([WIN_X.0, 0.0, -hz - w], [WIN_X.1, WIN_Y.0, -hz]),
        Slab::new([WIN_X.0, WIN_Y.1, -hz - w], [WIN_X.1, h, -hz]),
    ]
}

/// Table top + legs, a chair, a shelf.
pub fn furniture() -> Vec<Slab> {
    let t = TABLE;
    let mut v = vec![Slab::new([t.x - 0.75, t.y - 0.05, t.z - 0.45], [t.x + 0.75, t.y, t.z + 0.45])];
    for (dx, dz) in [(-0.68, -0.38), (0.68, -0.38), (-0.68, 0.38), (0.68, 0.38)] {
        v.push(Slab::new([t.x + dx - 0.035, 0.0, t.z + dz - 0.035], [t.x + dx + 0.035, t.y - 0.05, t.z + dz + 0.035]));
    }
    // chair
    let c = Vec3::new(0.3, 0.0, -0.1);
    v.push(Slab::new([c.x - 0.22, 0.44, c.z - 0.22], [c.x + 0.22, 0.48, c.z + 0.22]));
    for (dx, dz) in [(-0.19, -0.19), (0.19, -0.19), (-0.19, 0.19), (0.19, 0.19)] {
        v.push(Slab::new([c.x + dx - 0.025, 0.0, c.z + dz - 0.025], [c.x + dx + 0.025, 0.44, c.z + dz + 0.025]));
    }
    v.push(Slab::new([c.x - 0.22, 0.48, c.z + 0.18], [c.x + 0.22, 0.95, c.z + 0.22]));
    // shelf on the right wall with a cabinet below
    v.push(Slab::new([2.45, 0.0, -1.9], [2.98, 0.9, -0.7]));
    v.push(Slab::new([2.7, 1.6, -2.2], [2.98, 1.63, -0.4]));
    v
}

/// Books on the shelf: (slab, colour).
pub fn books() -> Vec<(Slab, Color)> {
    let cols = [Color::srgb(0.55, 0.1, 0.08), Color::srgb(0.12, 0.25, 0.5), Color::srgb(0.6, 0.5, 0.15), Color::srgb(0.15, 0.4, 0.2), Color::srgb(0.45, 0.12, 0.35)];
    let mut v = vec![];
    let mut z = -2.15;
    for (i, c) in cols.iter().cycle().take(11).enumerate() {
        let w = 0.04 + 0.015 * ((i * 7) % 3) as f32;
        let hgt = 0.2 + 0.04 * ((i * 5) % 4) as f32;
        v.push((Slab::new([2.75, 1.63, z], [2.95, 1.63 + hgt, z + w]), *c));
        z += w + 0.01;
    }
    v
}

/// Fir trees outside: (position, height).
pub fn trees() -> Vec<(Vec3, f32)> {
    let mut v = vec![];
    let mut s = 12345u32;
    let mut r = || {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        (s % 10000) as f32 / 10000.0
    };
    for _ in 0..70 {
        let x = -24.0 + 48.0 * r();
        let z = -5.0 - 30.0 * r();
        let z2 = if r() > 0.75 { -z } else { z };
        if x.abs() < 4.5 && z2.abs() < 4.5 {
            continue;
        }
        v.push((Vec3::new(x, 0.0, z2), 4.0 + 5.0 * r()));
    }
    v
}
