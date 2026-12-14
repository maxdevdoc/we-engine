//! Procedural night clearing: terrain with a lake basin, cabin, fir forest, rocks.
//! CPU geometry is shared by the runtime (Bevy meshes) and the offline baker (we_light::bake), so the
//! baked lightmaps always match what is rendered.

use bevy::asset::RenderAssetUsages;
use bevy::math::{Quat, Vec2, Vec3};
use bevy::mesh::{Indices, Mesh, PrimitiveTopology};
use we_light::bake::BakeMesh;

pub const TERRAIN_SIZE: f32 = 160.0;
pub const TERRAIN_CELLS: u32 = 160;
pub const TERRAIN_LM: u32 = 256;
pub const CABIN_LM: u32 = 512;
pub const LAKE_CENTER: Vec2 = Vec2::new(-26.0, 12.0);
pub const LAKE_RADIUS: f32 = 14.0;
pub const WATER_LEVEL: f32 = -0.35;
pub const CABIN_HALF: Vec2 = Vec2::new(3.0, 2.25);
pub const WALL_H: f32 = 2.6;

#[derive(Clone, Default)]
pub struct MeshData {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub uv0: Vec<Vec2>,
    pub uv1: Option<Vec<Vec2>>,
    pub indices: Vec<u32>,
}

impl MeshData {
    pub fn to_mesh(&self) -> Mesh {
        let mut m = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
        m.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions.iter().map(|p| p.to_array()).collect::<Vec<_>>());
        m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals.iter().map(|p| p.to_array()).collect::<Vec<_>>());
        m.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uv0.iter().map(|p| p.to_array()).collect::<Vec<_>>());
        if let Some(uv1) = &self.uv1 {
            m.insert_attribute(Mesh::ATTRIBUTE_UV_1, uv1.iter().map(|p| p.to_array()).collect::<Vec<_>>());
        }
        m.insert_indices(Indices::U32(self.indices.clone()));
        m
    }

    pub fn tri_count(&self) -> usize {
        self.indices.len() / 3
    }

    fn append(&mut self, o: &MeshData, xf: impl Fn(Vec3) -> Vec3, nf: impl Fn(Vec3) -> Vec3) {
        let base = self.positions.len() as u32;
        self.positions.extend(o.positions.iter().map(|p| xf(*p)));
        self.normals.extend(o.normals.iter().map(|n| nf(*n).normalize()));
        self.uv0.extend(o.uv0.iter().copied());
        self.indices.extend(o.indices.iter().map(|i| i + base));
    }

    /// World-space copy for the baker.
    pub fn bake(&self, xf: Option<(Vec3, Quat, Vec3)>, albedo: Vec3, opacity: f32, lm: Option<u32>) -> BakeMesh {
        let (t, r, s) = xf.unwrap_or((Vec3::ZERO, Quat::IDENTITY, Vec3::ONE));
        BakeMesh {
            positions: self.positions.iter().map(|p| t + r * (*p * s)).collect(),
            normals: self.normals.iter().map(|n| (r * (*n / s)).normalize()).collect(),
            indices: self.indices.clone(),
            lightmap_uvs: if lm.is_some() { self.uv1.clone() } else { None },
            lightmap_size: lm.map(|n| (n, n)).unwrap_or((0, 0)),
            albedo,
            opacity,
        }
    }
}

// ------------------------------------------------------------------ noise / height

fn hash2(x: i32, z: i32) -> f32 {
    let mut h = (x as u32).wrapping_mul(374761393) ^ (z as u32).wrapping_mul(668265263);
    h = (h ^ (h >> 13)).wrapping_mul(1274126177);
    ((h ^ (h >> 16)) & 0xffff) as f32 / 65535.0
}

fn vnoise(x: f32, z: f32) -> f32 {
    let (xi, zi) = (x.floor() as i32, z.floor() as i32);
    let (fx, fz) = (x - xi as f32, z - zi as f32);
    let (ux, uz) = (fx * fx * (3.0 - 2.0 * fx), fz * fz * (3.0 - 2.0 * fz));
    let a = hash2(xi, zi) + (hash2(xi + 1, zi) - hash2(xi, zi)) * ux;
    let b = hash2(xi, zi + 1) + (hash2(xi + 1, zi + 1) - hash2(xi, zi + 1)) * ux;
    a + (b - a) * uz
}

fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Terrain height at (x, z).
pub fn height(x: f32, z: f32) -> f32 {
    let mut h = 0.0;
    let mut amp = 1.6;
    let mut f = 0.025;
    for _ in 0..4 {
        h += (vnoise(x * f, z * f) - 0.5) * amp;
        amp *= 0.45;
        f *= 2.2;
    }
    // Flat clearing around the cabin.
    let r_cabin = Vec2::new(x, z).length();
    h *= smooth(9.0, 18.0, r_cabin);
    // Lake basin.
    let d = (Vec2::new(x, z) - LAKE_CENTER).length();
    let basin = 1.0 - smooth(LAKE_RADIUS - 6.0, LAKE_RADIUS + 1.5, d);
    h = h * (1.0 - basin) + (-2.4) * basin + 0.25 * (1.0 - basin) * smooth(LAKE_RADIUS + 1.5, LAKE_RADIUS + 6.0, d);
    // Rising ground at the edges hides the world border.
    let e = (x.abs().max(z.abs()) - 55.0).max(0.0);
    h + e * e * 0.02
}

fn height_normal(x: f32, z: f32) -> Vec3 {
    let e = 0.25;
    let dx = height(x + e, z) - height(x - e, z);
    let dz = height(x, z + e) - height(x, z - e);
    Vec3::new(-dx, 2.0 * e, -dz).normalize()
}

pub fn terrain() -> MeshData {
    let n = TERRAIN_CELLS;
    let s = TERRAIN_SIZE;
    let mut m = MeshData { uv1: Some(vec![]), ..default() };
    for j in 0..=n {
        for i in 0..=n {
            let u = i as f32 / n as f32;
            let v = j as f32 / n as f32;
            let (x, z) = ((u - 0.5) * s, (v - 0.5) * s);
            m.positions.push(Vec3::new(x, height(x, z), z));
            m.normals.push(height_normal(x, z));
            m.uv0.push(Vec2::new(x, z) * 0.25);
            m.uv1.as_mut().unwrap().push(Vec2::new(u, v));
        }
    }
    for j in 0..n {
        for i in 0..n {
            let a = j * (n + 1) + i;
            let (b, c, d) = (a + 1, a + n + 1, a + n + 2);
            m.indices.extend([a, c, b, b, c, d]);
        }
    }
    m
}

fn default() -> MeshData {
    MeshData::default()
}

// ------------------------------------------------------------------ boxes with lightmap atlas

/// Axis-aligned box faces with per-face lightmap cells allocated from `atlas`.
struct Atlas {
    cells: u32,
    next: u32,
}

impl Atlas {
    fn cell(&mut self) -> (Vec2, f32) {
        let i = self.next;
        self.next += 1;
        assert!(i < self.cells * self.cells, "cabin lightmap atlas full");
        let sz = 1.0 / self.cells as f32;
        (Vec2::new((i % self.cells) as f32 * sz, (i / self.cells) as f32 * sz), sz)
    }
}

fn push_quad(m: &mut MeshData, atlas: &mut Atlas, c: [Vec3; 4], n: Vec3, uvscale: Vec2) {
    let base = m.positions.len() as u32;
    let (o, sz) = atlas.cell();
    // half-texel-ish inset so bilinear sampling stays inside the cell
    let pad = sz * 0.06;
    let uv1 = [Vec2::new(0.0, 0.0), Vec2::new(1.0, 0.0), Vec2::new(1.0, 1.0), Vec2::new(0.0, 1.0)];
    for k in 0..4 {
        m.positions.push(c[k]);
        m.normals.push(n);
        m.uv0.push(uv1[k] * uvscale);
        m.uv1.as_mut().unwrap().push(o + Vec2::splat(pad) + uv1[k] * (sz - 2.0 * pad));
    }
    m.indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
}

/// Oriented box (rotation about Y + optional tilt about X) appended to `m`.
fn push_box(m: &mut MeshData, atlas: &mut Atlas, center: Vec3, half: Vec3, rot: Quat) {
    let h = half;
    let corners = |sx: f32, sy: f32, sz: f32| center + rot * Vec3::new(sx * h.x, sy * h.y, sz * h.z);
    let faces: [(Vec3, [Vec3; 4], Vec2); 6] = [
        (Vec3::X, [corners(1., -1., 1.), corners(1., -1., -1.), corners(1., 1., -1.), corners(1., 1., 1.)], Vec2::new(h.z, h.y)),
        (Vec3::NEG_X, [corners(-1., -1., -1.), corners(-1., -1., 1.), corners(-1., 1., 1.), corners(-1., 1., -1.)], Vec2::new(h.z, h.y)),
        (Vec3::Y, [corners(-1., 1., 1.), corners(1., 1., 1.), corners(1., 1., -1.), corners(-1., 1., -1.)], Vec2::new(h.x, h.z)),
        (Vec3::NEG_Y, [corners(-1., -1., -1.), corners(1., -1., -1.), corners(1., -1., 1.), corners(-1., -1., 1.)], Vec2::new(h.x, h.z)),
        (Vec3::Z, [corners(-1., -1., 1.), corners(1., -1., 1.), corners(1., 1., 1.), corners(-1., 1., 1.)], Vec2::new(h.x, h.y)),
        (Vec3::NEG_Z, [corners(1., -1., -1.), corners(-1., -1., -1.), corners(-1., 1., -1.), corners(1., 1., -1.)], Vec2::new(h.x, h.y)),
    ];
    for (n, c, s) in faces {
        push_quad(m, atlas, c, rot * n, s);
    }
}

/// Cabin: log walls with a door and windows, floor, porch, gable roof, chimney. One mesh, one
/// lightmap atlas. Returns (cabin, glass panes, window centres + outward normals).
pub fn cabin() -> (MeshData, MeshData, Vec<(Vec3, Vec3)>) {
    let mut m = MeshData { uv1: Some(vec![]), ..default() };
    let mut atlas = Atlas { cells: 14, next: 0 };
    let (hx, hz) = (CABIN_HALF.x, CABIN_HALF.y);
    let t = 0.12; // wall half-thickness
    let wh = WALL_H;
    let floor_y = 0.35;
    let q = Quat::IDENTITY;
    // Floor platform
    push_box(&mut m, &mut atlas, Vec3::new(0.0, floor_y * 0.5, 0.0), Vec3::new(hx + 0.1, floor_y * 0.5, hz + 0.1), q);
    let y0 = floor_y;
    let ym = |a: f32, b: f32| Vec3::new(0.0, y0 + (a + b) * 0.5, 0.0);
    // Front wall (+Z): door at x in [-0.5, 0.5], window at x in [1.2, 2.2] y in [1.0, 1.9]
    let zf = hz;
    let seg = |m: &mut MeshData, a: &mut Atlas, x0: f32, x1: f32, ya: f32, yb: f32, z: f32| {
        push_box(m, a, Vec3::new((x0 + x1) * 0.5, 0.0, z) + ym(ya, yb), Vec3::new((x1 - x0) * 0.5, (yb - ya) * 0.5, t), q);
    };
    seg(&mut m, &mut atlas, -hx, -0.5, 0.0, wh, zf);
    seg(&mut m, &mut atlas, -0.5, 0.5, 2.05, wh, zf);
    seg(&mut m, &mut atlas, 0.5, 1.2, 0.0, wh, zf);
    seg(&mut m, &mut atlas, 1.2, 2.2, 0.0, 1.0, zf);
    seg(&mut m, &mut atlas, 1.2, 2.2, 1.9, wh, zf);
    seg(&mut m, &mut atlas, 2.2, hx, 0.0, wh, zf);
    // Back wall (-Z), solid
    seg(&mut m, &mut atlas, -hx, hx, 0.0, wh, -zf);
    // Side walls (x = ±hx): window on the lake side (-X) at z in [-0.6, 0.6]
    let side = |m: &mut MeshData, a: &mut Atlas, z0: f32, z1: f32, ya: f32, yb: f32, x: f32| {
        push_box(m, a, Vec3::new(x, 0.0, (z0 + z1) * 0.5) + ym(ya, yb), Vec3::new(t, (yb - ya) * 0.5, (z1 - z0) * 0.5), q);
    };
    side(&mut m, &mut atlas, -hz + t, -0.6, 0.0, wh, -hx);
    side(&mut m, &mut atlas, -0.6, 0.6, 0.0, 1.0, -hx);
    side(&mut m, &mut atlas, -0.6, 0.6, 1.9, wh, -hx);
    side(&mut m, &mut atlas, 0.6, hz - t, 0.0, wh, -hx);
    side(&mut m, &mut atlas, -hz + t, hz - t, 0.0, wh, hx);
    // Gable ends (triangles approximated by stacked boxes) and roof slabs
    let ridge = 1.5;
    for k in 0..3 {
        let f = (k as f32 + 0.5) / 3.0;
        let hh = ridge / 3.0;
        let w = hz * (1.0 - f) + 0.05;
        for x in [-hx, hx] {
            push_box(&mut m, &mut atlas, Vec3::new(x, y0 + wh + hh * (k as f32 + 0.5), 0.0), Vec3::new(t, hh * 0.5, w), q);
        }
    }
    let ang = (ridge / hz).atan();
    let slab_len = (hz * hz + ridge * ridge).sqrt() * 0.5 + 0.35;
    for s in [-1.0f32, 1.0] {
        let rot = Quat::from_rotation_x(-s * ang);
        let c = Vec3::new(0.0, y0 + wh + ridge * 0.5 + 0.08, s * hz * 0.5);
        push_box(&mut m, &mut atlas, c, Vec3::new(hx + 0.45, 0.07, slab_len), rot);
    }
    // Chimney
    push_box(&mut m, &mut atlas, Vec3::new(-1.8, y0 + wh + 1.3, -1.0), Vec3::new(0.3, 1.0, 0.3), q);
    // Porch deck + two posts + steps
    push_box(&mut m, &mut atlas, Vec3::new(0.0, 0.25, hz + 1.1), Vec3::new(hx, 0.08, 1.0), q);
    for x in [-hx + 0.2, hx - 0.2] {
        push_box(&mut m, &mut atlas, Vec3::new(x, 1.5, hz + 1.95), Vec3::new(0.08, 1.2, 0.08), q);
    }
    push_box(&mut m, &mut atlas, Vec3::new(0.0, 2.75, hz + 1.1), Vec3::new(hx + 0.2, 0.05, 1.05), q);
    push_box(&mut m, &mut atlas, Vec3::new(0.0, 0.1, hz + 2.3), Vec3::new(0.7, 0.1, 0.25), q);
    // Interior: table + bed (shadow casters for the lamp, visible through windows)
    push_box(&mut m, &mut atlas, Vec3::new(1.6, y0 + 0.75, 1.2), Vec3::new(0.6, 0.04, 0.4), q);
    push_box(&mut m, &mut atlas, Vec3::new(1.6, y0 + 0.37, 1.2), Vec3::new(0.05, 0.37, 0.05), q);
    push_box(&mut m, &mut atlas, Vec3::new(-1.8, y0 + 0.25, -1.3), Vec3::new(0.9, 0.25, 0.5), q);

    // Glass panes (emissive, warm) + where they are
    let mut glass = MeshData::default();
    let mut wins = vec![];
    let mut gatlas = Atlas { cells: 4, next: 0 };
    glass.uv1 = Some(vec![]);
    push_box(&mut glass, &mut gatlas, Vec3::new(1.7, y0 + 1.45, zf), Vec3::new(0.5, 0.45, 0.02), q);
    wins.push((Vec3::new(1.7, y0 + 1.45, zf + 0.15), Vec3::Z));
    push_box(&mut glass, &mut gatlas, Vec3::new(-hx, y0 + 1.45, 0.0), Vec3::new(0.02, 0.45, 0.6), q);
    wins.push((Vec3::new(-hx - 0.15, y0 + 1.45, 0.0), Vec3::NEG_X));
    glass.uv1 = None;
    (m, glass, wins)
}

// ------------------------------------------------------------------ trees and rocks

fn cylinder(r0: f32, r1: f32, y0: f32, y1: f32, sides: u32, cap: bool) -> MeshData {
    let mut m = MeshData::default();
    let slope = (r0 - r1) / (y1 - y0);
    for i in 0..=sides {
        let a = i as f32 / sides as f32 * std::f32::consts::TAU;
        let (s, c) = a.sin_cos();
        let n = Vec3::new(c, slope, s).normalize();
        m.positions.push(Vec3::new(c * r0, y0, s * r0));
        m.positions.push(Vec3::new(c * r1, y1, s * r1));
        m.normals.push(n);
        m.normals.push(n);
        let u = i as f32 / sides as f32;
        m.uv0.push(Vec2::new(u, 0.0));
        m.uv0.push(Vec2::new(u, 1.0));
    }
    for i in 0..sides {
        let a = i * 2;
        m.indices.extend([a, a + 1, a + 2, a + 2, a + 1, a + 3]);
    }
    if cap {
        let c = m.positions.len() as u32;
        m.positions.push(Vec3::new(0.0, y0, 0.0));
        m.normals.push(Vec3::NEG_Y);
        m.uv0.push(Vec2::splat(0.5));
        for i in 0..=sides {
            let a = i as f32 / sides as f32 * std::f32::consts::TAU;
            m.positions.push(Vec3::new(a.cos() * r0, y0, a.sin() * r0));
            m.normals.push(Vec3::NEG_Y);
            m.uv0.push(Vec2::splat(0.5));
        }
        for i in 0..sides {
            m.indices.extend([c, c + 1 + i, c + 2 + i]);
        }
    }
    m
}

/// Fir: trunk + crown of 4 stacked, slightly jagged cones. Heights ~ 11 m at scale 1.
pub fn fir() -> (MeshData, MeshData) {
    let trunk = cylinder(0.22, 0.08, -0.3, 9.0, 7, false);
    let mut crown = MeshData::default();
    let tiers = [(1.6, 2.3, 5.2), (3.6, 1.9, 7.0), (5.6, 1.45, 8.8), (7.6, 0.95, 10.8)];
    for (k, (y, r, top)) in tiers.iter().enumerate() {
        let c = cylinder(*r, 0.02, *y, *top, 11, true);
        let twist = k as f32 * 0.7;
        let rot = Quat::from_rotation_y(twist);
        crown.append(&c, |p| rot * p, |n| rot * n);
    }
    (trunk, crown)
}

/// Lumpy rock (icosphere-ish via subdivided octahedron + noise), radius ~1.
pub fn rock() -> MeshData {
    let mut m = MeshData::default();
    let lat = 8;
    let lon = 12;
    for j in 0..=lat {
        let v = j as f32 / lat as f32;
        let th = v * std::f32::consts::PI;
        for i in 0..=lon {
            let u = i as f32 / lon as f32;
            let ph = u * std::f32::consts::TAU;
            let d = Vec3::new(th.sin() * ph.cos(), th.cos(), th.sin() * ph.sin());
            let i_wrap = i % lon;
            let r = 1.0 + (hash2(i_wrap as i32 * 7 + j as i32, j as i32 * 13) - 0.5) * 0.35;
            let r = if j == 0 || j == lat { 1.0 } else { r };
            m.positions.push(d * r * Vec3::new(1.0, 0.7, 1.0));
            m.normals.push(d);
            m.uv0.push(Vec2::new(u, v));
        }
    }
    for j in 0..lat {
        for i in 0..lon {
            let a = j * (lon + 1) + i;
            let (b, c, d) = (a + 1, a + lon + 1, a + lon + 2);
            m.indices.extend([a, b, c, b, d, c]);
        }
    }
    // Flat-ish normals from geometry
    let mut acc = vec![Vec3::ZERO; m.positions.len()];
    for t in m.indices.chunks_exact(3) {
        let (p0, p1, p2) = (m.positions[t[0] as usize], m.positions[t[1] as usize], m.positions[t[2] as usize]);
        let n = (p1 - p0).cross(p2 - p0);
        for k in t {
            acc[*k as usize] += n;
        }
    }
    // seam: average duplicates at u=0/1
    for j in 0..=lat {
        let a = (j * (lon + 1)) as usize;
        let b = a + lon as usize;
        let s = acc[a] + acc[b];
        acc[a] = s;
        acc[b] = s;
    }
    m.normals = acc.iter().map(|n| n.normalize_or(Vec3::Y)).collect();
    // outward winding check: the cross above gives inward for this ordering → flip
    if m.normals[lon as usize + 2].dot(m.positions[lon as usize + 2]) < 0.0 {
        for n in &mut m.normals {
            *n = -*n;
        }
        for t in m.indices.chunks_exact_mut(3) {
            t.swap(1, 2);
        }
    }
    m
}

#[derive(Clone, Copy, Debug)]
pub struct Instance {
    pub pos: Vec3,
    pub rot: Quat,
    pub scale: Vec3,
}

/// Deterministic tree and rock placement.
pub fn scatter() -> (Vec<Instance>, Vec<Instance>) {
    let mut seed: u32 = 0x9e3779b9;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f32 / u32::MAX as f32
    };
    let mut trees: Vec<Instance> = vec![];
    let mut tries = 0;
    while trees.len() < 700 && tries < 20000 {
        tries += 1;
        let (x, z) = ((rnd() - 0.5) * 140.0, (rnd() - 0.5) * 140.0);
        let p = Vec2::new(x, z);
        if p.length() < 13.0 + rnd() * 4.0 {
            continue; // clearing
        }
        if (p - LAKE_CENTER).length() < LAKE_RADIUS + 2.5 {
            continue;
        }
        // path from the cabin towards +Z (start pose walks along it)
        if x.abs() < 2.5 && z > 0.0 && z < 40.0 {
            continue;
        }
        // keep the named camera poses out of tree crowns
        if POSES.iter().any(|(_, e, _)| Vec2::new(e[0], e[2]).distance(p) < 4.5) {
            continue;
        }
        if trees.iter().any(|t| Vec2::new(t.pos.x, t.pos.z).distance_squared(p) < 2.6 * 2.6) {
            continue;
        }
        let s = 0.75 + rnd() * 0.6;
        trees.push(Instance {
            pos: Vec3::new(x, height(x, z), z),
            rot: Quat::from_rotation_y(rnd() * std::f32::consts::TAU),
            scale: Vec3::new(s * (0.9 + rnd() * 0.2), s, s * (0.9 + rnd() * 0.2)),
        });
    }
    let mut rocks = vec![];
    while rocks.len() < 60 {
        let a = rnd() * std::f32::consts::TAU;
        let near_lake = rocks.len() < 25;
        let p = if near_lake {
            LAKE_CENTER + Vec2::new(a.cos(), a.sin()) * (LAKE_RADIUS + 0.5 + rnd() * 3.0)
        } else {
            Vec2::new((rnd() - 0.5) * 110.0, (rnd() - 0.5) * 110.0)
        };
        if p.length() < 8.0 || (!near_lake && (p - LAKE_CENTER).length() < LAKE_RADIUS + 1.0) {
            continue;
        }
        let s = 0.3 + rnd() * rnd() * 1.4;
        rocks.push(Instance {
            pos: Vec3::new(p.x, height(p.x, p.y) - s * 0.25, p.y),
            rot: Quat::from_rotation_y(rnd() * 6.28) * Quat::from_rotation_x((rnd() - 0.5) * 0.4),
            scale: Vec3::new(s * (0.8 + rnd() * 0.6), s, s * (0.8 + rnd() * 0.6)),
        });
    }
    (trees, rocks)
}

pub fn water_plane() -> MeshData {
    let r = LAKE_RADIUS + 3.0;
    let mut m = MeshData::default();
    let n = 24u32;
    m.positions.push(Vec3::new(LAKE_CENTER.x, WATER_LEVEL, LAKE_CENTER.y));
    m.normals.push(Vec3::Y);
    m.uv0.push(Vec2::ZERO);
    for i in 0..=n {
        let a = i as f32 / n as f32 * std::f32::consts::TAU;
        m.positions.push(Vec3::new(LAKE_CENTER.x + a.cos() * r, WATER_LEVEL, LAKE_CENTER.y + a.sin() * r));
        m.normals.push(Vec3::Y);
        m.uv0.push(Vec2::new(a.cos(), a.sin()));
    }
    for i in 0..n {
        m.indices.extend([0, i + 2, i + 1]);
    }
    m
}

/// Albedos shared by the runtime materials and the baker (linear).
pub const ALBEDO_GROUND: Vec3 = Vec3::new(0.10, 0.11, 0.07);
pub const ALBEDO_LOGS: Vec3 = Vec3::new(0.20, 0.13, 0.08);
pub const ALBEDO_BARK: Vec3 = Vec3::new(0.09, 0.06, 0.04);
pub const ALBEDO_NEEDLES: Vec3 = Vec3::new(0.035, 0.07, 0.04);
pub const ALBEDO_ROCK: Vec3 = Vec3::new(0.16, 0.16, 0.15);

/// Named camera poses: (name, eye xz + height above ground, look-at).
pub const POSES: &[(&str, [f32; 3], [f32; 3])] = &[
    ("start", [6.0, 1.7, 26.0], [0.0, 1.4, 0.0]),
    ("porch", [0.6, 1.95, 5.6], [-26.0, -0.4, 12.0]),
    ("shore", [-38.5, 1.5, 23.0], [0.0, 1.6, 0.0]),
    ("forest", [24.0, 1.7, -26.0], [34.0, 1.8, -40.0]),
    ("cabin", [5.5, 1.7, 9.0], [0.8, 1.5, 1.0]),
];

pub fn pose(name: &str) -> Option<(Vec3, Vec3)> {
    POSES.iter().find(|p| p.0 == name).map(|(_, e, t)| {
        let eye = Vec3::new(e[0], height(e[0], e[2]).max(if Vec2::new(e[0], e[2]).length() < 6.0 { 0.0 } else { -10.0 }) + e[1], e[2]);
        (eye, Vec3::from(*t))
    })
}

/// Everything the baker needs, in world space.
pub fn bake_scene() -> (Vec<BakeMesh>, usize, usize) {
    let mut out = vec![];
    let t = terrain();
    let terrain_idx = out.len();
    out.push(t.bake(None, ALBEDO_GROUND, 1.0, Some(TERRAIN_LM)));
    let (cab, _glass, _) = cabin();
    let cabin_idx = out.len();
    out.push(cab.bake(None, ALBEDO_LOGS, 1.0, Some(CABIN_LM)));
    let (trunk, crown) = fir();
    let (trees, rocks) = scatter();
    // merge instances into one mesh per kind (fewer BakeMesh entries)
    let merge = |src: &MeshData, inst: &[Instance]| {
        let mut m = MeshData::default();
        for i in inst {
            m.append(src, |p| i.pos + i.rot * (p * i.scale), |n| i.rot * (n / i.scale));
        }
        m
    };
    out.push(merge(&trunk, &trees).bake(None, ALBEDO_BARK, 1.0, None));
    out.push(merge(&crown, &trees).bake(None, ALBEDO_NEEDLES, 0.75, None));
    out.push(merge(&rock(), &rocks).bake(None, ALBEDO_ROCK, 1.0, None));
    (out, terrain_idx, cabin_idx)
}
