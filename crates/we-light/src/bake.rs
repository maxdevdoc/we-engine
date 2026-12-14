//! Offline light baker (native, CPU, deterministic) + the runtime loader for its output.
//!
//! What is baked: **indirect diffuse** for lightmapped meshes — sky light with visibility (= ambient
//! occlusion from terrain, cabin, trees, rocks) plus one bounce of the moon and of static warm lights
//! (window), stored as irradiance/π so it plugs into Bevy's `Lightmap` (`indirect += lightmap · albedo`).
//! Direct light stays dynamic (moon shadows, flashlight, window light) — only its bounce is baked.
//!
//! Method: per lightmap texel (rasterised in lightmap-UV space, texel centres), N cosine-weighted
//! hemisphere rays through a BVH of all scene triangles. A ray that escapes sees the sky model; a ray
//! that hits a surface gets that surface's albedo × (moon + static lights, each with a shadow ray, +
//! an un-occluded sky term × 0.5). Foliage is semi-transparent for rays (stochastic `opacity`).
//! RNG: PCG hash of (mesh, texel, sample, seed) → bit-identical output for any thread count.
//!
//! File format `.welm` (little endian): `b"WELM"`, u32 version=1, u32 width, u32 height, then
//! width×height `u32` texels in `Rgb9e5Ufloat` (GPU-native, 4 B/texel, filterable on WebGPU).

use bevy::asset::{io::Reader, AssetLoader, LoadContext, RenderAssetUsages};
use bevy::image::Image;
use bevy::math::{Vec2, Vec3};
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};

// ----------------------------------------------------------------------------- scene input

/// One triangle mesh in world space.
#[derive(Clone, Debug, Default)]
pub struct BakeMesh {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub indices: Vec<u32>,
    /// Lightmap UVs in 0..1 (present = this mesh gets a lightmap).
    pub lightmap_uvs: Option<Vec<Vec2>>,
    /// Lightmap resolution if `lightmap_uvs` is set.
    pub lightmap_size: (u32, u32),
    /// Diffuse albedo (linear) for bounces.
    pub albedo: Vec3,
    /// Probability that a ray is blocked by this surface (1 = solid, <1 = foliage).
    pub opacity: f32,
}

/// Static light used for the baked bounce (its direct term stays dynamic at runtime).
#[derive(Clone, Copy, Debug)]
pub enum BakeLight {
    /// Direction *towards* the light, irradiance (lux-like units, linear RGB).
    Directional { dir: Vec3, irradiance: Vec3 },
    /// Point light: position, radiant intensity per steradian (RGB), range.
    Point { pos: Vec3, intensity: Vec3, range: f32 },
}

/// Night sky radiance model (linear RGB).
#[derive(Clone, Copy, Debug)]
pub struct Sky {
    pub zenith: Vec3,
    pub horizon: Vec3,
    pub ground: Vec3,
}

impl Sky {
    pub fn radiance(&self, d: Vec3) -> Vec3 {
        if d.y >= 0.0 {
            self.horizon.lerp(self.zenith, d.y.powf(0.5))
        } else {
            self.ground
        }
    }
}

#[derive(Clone, Debug)]
pub struct BakeSettings {
    pub samples: u32,
    pub seed: u32,
    pub threads: usize,
    /// Ray origin offset along the normal, metres.
    pub bias: f32,
}

impl Default for BakeSettings {
    fn default() -> Self {
        Self { samples: 256, seed: 1, threads: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4), bias: 0.02 }
    }
}

/// Result for one lightmapped mesh: linear RGB, `irradiance / π`.
#[derive(Clone, Debug)]
pub struct BakedLightmap {
    pub mesh: usize,
    pub width: u32,
    pub height: u32,
    pub texels: Vec<Vec3>,
}

// ----------------------------------------------------------------------------- BVH

#[derive(Clone, Copy)]
struct Tri {
    v0: Vec3,
    e1: Vec3,
    e2: Vec3,
    n: Vec3,
    mesh: u32,
}

#[derive(Clone, Copy)]
struct Node {
    min: Vec3,
    max: Vec3,
    /// leaf: first tri index; inner: right child index.
    a: u32,
    /// leaf: tri count (>0); inner: 0.
    count: u32,
}

pub struct Bvh {
    nodes: Vec<Node>,
    tris: Vec<Tri>,
}

pub struct Hit {
    pub t: f32,
    pub n: Vec3,
    pub mesh: u32,
}

impl Bvh {
    pub fn build(meshes: &[BakeMesh]) -> Self {
        let mut tris = Vec::new();
        for (mi, m) in meshes.iter().enumerate() {
            for c in m.indices.chunks_exact(3) {
                let (a, b, cc) = (m.positions[c[0] as usize], m.positions[c[1] as usize], m.positions[c[2] as usize]);
                let n = (b - a).cross(cc - a);
                if n.length_squared() < 1e-14 {
                    continue;
                }
                tris.push(Tri { v0: a, e1: b - a, e2: cc - a, n: n.normalize(), mesh: mi as u32 });
            }
        }
        let mut bvh = Bvh { nodes: Vec::with_capacity(tris.len() * 2 / 3 + 1), tris };
        let n = bvh.tris.len();
        let mut centroids: Vec<Vec3> = bvh.tris.iter().map(|t| t.v0 + (t.e1 + t.e2) / 3.0).collect();
        bvh.nodes.push(Node { min: Vec3::ZERO, max: Vec3::ZERO, a: 0, count: 0 });
        bvh.build_node(0, 0, n, &mut centroids);
        bvh
    }

    fn bounds(&self, lo: usize, hi: usize) -> (Vec3, Vec3) {
        let mut mn = Vec3::splat(f32::MAX);
        let mut mx = Vec3::splat(f32::MIN);
        for t in &self.tris[lo..hi] {
            for p in [t.v0, t.v0 + t.e1, t.v0 + t.e2] {
                mn = mn.min(p);
                mx = mx.max(p);
            }
        }
        (mn, mx)
    }

    fn build_node(&mut self, idx: usize, lo: usize, hi: usize, c: &mut [Vec3]) {
        let (mn, mx) = self.bounds(lo, hi);
        self.nodes[idx].min = mn;
        self.nodes[idx].max = mx;
        if hi - lo <= 4 {
            self.nodes[idx].a = lo as u32;
            self.nodes[idx].count = (hi - lo) as u32;
            return;
        }
        // Median split along the longest centroid axis (deterministic: stable sort by key then index).
        let (mut cmn, mut cmx) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        for p in &c[lo..hi] {
            cmn = cmn.min(*p);
            cmx = cmx.max(*p);
        }
        let ext = cmx - cmn;
        let axis = if ext.x >= ext.y && ext.x >= ext.z { 0 } else if ext.y >= ext.z { 1 } else { 2 };
        let mut order: Vec<usize> = (lo..hi).collect();
        order.sort_by(|&i, &j| c[i][axis].partial_cmp(&c[j][axis]).unwrap_or(std::cmp::Ordering::Equal).then(i.cmp(&j)));
        let tris: Vec<Tri> = order.iter().map(|&i| self.tris[i]).collect();
        let cs: Vec<Vec3> = order.iter().map(|&i| c[i]).collect();
        self.tris[lo..hi].copy_from_slice(&tris);
        c[lo..hi].copy_from_slice(&cs);
        let mid = (lo + hi) / 2;
        let left = self.nodes.len();
        self.nodes.push(Node { min: Vec3::ZERO, max: Vec3::ZERO, a: 0, count: 0 });
        self.build_node(left, lo, mid, c);
        let right = self.nodes.len();
        self.nodes.push(Node { min: Vec3::ZERO, max: Vec3::ZERO, a: 0, count: 0 });
        self.build_node(right, mid, hi, c);
        self.nodes[idx].a = right as u32;
        self.nodes[idx].count = 0;
        debug_assert_eq!(left, idx + 1);
    }

    #[inline]
    fn slab(o: Vec3, inv: Vec3, mn: Vec3, mx: Vec3, tmax: f32) -> bool {
        let t0 = (mn - o) * inv;
        let t1 = (mx - o) * inv;
        let tn = t0.min(t1).max_element();
        let tf = t0.max(t1).min_element();
        tf >= tn.max(0.0) && tn < tmax
    }

    /// Closest hit along `o + t d`, `t in (0, tmax)`.
    pub fn intersect(&self, o: Vec3, d: Vec3, tmax: f32) -> Option<Hit> {
        if self.tris.is_empty() {
            return None;
        }
        let inv = Vec3::ONE / d;
        let mut best: Option<Hit> = None;
        let mut tbest = tmax;
        let mut stack = [0u32; 64];
        let mut sp = 1;
        while sp > 0 {
            sp -= 1;
            let idx = stack[sp];
            let node = self.nodes[idx as usize];
            if !Self::slab(o, inv, node.min, node.max, tbest) {
                continue;
            }
            if node.count > 0 {
                for t in &self.tris[node.a as usize..(node.a + node.count) as usize] {
                    // Möller–Trumbore
                    let p = d.cross(t.e2);
                    let det = t.e1.dot(p);
                    if det.abs() < 1e-12 {
                        continue;
                    }
                    let id = 1.0 / det;
                    let s = o - t.v0;
                    let u = s.dot(p) * id;
                    if !(0.0..=1.0).contains(&u) {
                        continue;
                    }
                    let q = s.cross(t.e1);
                    let v = d.dot(q) * id;
                    if v < 0.0 || u + v > 1.0 {
                        continue;
                    }
                    let tt = t.e2.dot(q) * id;
                    if tt > 1e-4 && tt < tbest {
                        tbest = tt;
                        best = Some(Hit { t: tt, n: t.n, mesh: t.mesh });
                    }
                }
            } else if sp + 2 <= stack.len() {
                // left child is stored right after its parent
                stack[sp] = node.a;
                stack[sp + 1] = idx + 1;
                sp += 2;
            }
        }
        best
    }
}

// ----------------------------------------------------------------------------- RNG

#[inline]
fn pcg(mut v: u32) -> u32 {
    v = v.wrapping_mul(747796405).wrapping_add(2891336453);
    let w = ((v >> ((v >> 28) + 4)) ^ v).wrapping_mul(277803737);
    (w >> 22) ^ w
}

struct Rng(u32);
impl Rng {
    fn new(a: u32, b: u32, c: u32) -> Self {
        Rng(pcg(a ^ pcg(b ^ pcg(c))))
    }
    fn f(&mut self) -> f32 {
        self.0 = pcg(self.0);
        (self.0 >> 8) as f32 / 16_777_216.0
    }
}

fn onb(n: Vec3) -> (Vec3, Vec3) {
    let s = if n.z >= 0.0 { 1.0 } else { -1.0 };
    let a = -1.0 / (s + n.z);
    let b = n.x * n.y * a;
    (Vec3::new(1.0 + s * n.x * n.x * a, s * b, -s * n.x), Vec3::new(b, s + n.y * n.y * a, -n.y))
}

fn cosine_dir(n: Vec3, u1: f32, u2: f32) -> Vec3 {
    let r = u1.sqrt();
    let phi = std::f32::consts::TAU * u2;
    let (t, b) = onb(n);
    (t * (r * phi.cos()) + b * (r * phi.sin()) + n * (1.0 - u1).max(0.0).sqrt()).normalize()
}

// ----------------------------------------------------------------------------- baking

struct Ctx<'a> {
    meshes: &'a [BakeMesh],
    bvh: &'a Bvh,
    lights: &'a [BakeLight],
    sky: Sky,
    bias: f32,
}

impl Ctx<'_> {
    /// Closest hit with stochastic pass-through of semi-transparent meshes.
    fn trace(&self, mut o: Vec3, d: Vec3, mut tmax: f32, rng: &mut Rng) -> Option<Hit> {
        for _ in 0..8 {
            let h = self.bvh.intersect(o, d, tmax)?;
            let op = self.meshes[h.mesh as usize].opacity;
            if op >= 1.0 || rng.f() < op {
                return Some(h);
            }
            o += d * (h.t + 1e-3);
            tmax -= h.t + 1e-3;
            if tmax <= 0.0 {
                return None;
            }
        }
        None
    }

    fn visible(&self, o: Vec3, d: Vec3, dist: f32, rng: &mut Rng) -> bool {
        self.trace(o, d, dist, rng).is_none()
    }

    /// Outgoing diffuse radiance of a hit surface (one bounce of static lights + sky).
    fn bounce(&self, p: Vec3, n: Vec3, albedo: Vec3, rng: &mut Rng) -> Vec3 {
        let o = p + n * self.bias;
        let mut e = Vec3::ZERO;
        for l in self.lights {
            match *l {
                BakeLight::Directional { dir, irradiance } => {
                    let c = n.dot(dir);
                    if c > 0.0 && self.visible(o, dir, 1e4, rng) {
                        e += irradiance * c;
                    }
                }
                BakeLight::Point { pos, intensity, range } => {
                    let v = pos - o;
                    let d2 = v.length_squared();
                    let d = d2.sqrt();
                    if d > range || d < 1e-3 {
                        continue;
                    }
                    let l = v / d;
                    let c = n.dot(l);
                    if c > 0.0 && self.visible(o, l, d - 0.05, rng) {
                        let win = (1.0 - (d / range).powi(4)).clamp(0.0, 1.0);
                        e += intensity * (c * win * win / d2.max(0.01));
                    }
                }
            }
        }
        // Unoccluded sky on the hit surface, half-weighted as a cheap stand-in for its own AO.
        let sky_e = (self.sky.zenith * (0.5 + 0.5 * n.y) + self.sky.ground * (0.5 - 0.5 * n.y)) * std::f32::consts::PI * 0.5;
        albedo * (e + sky_e) / std::f32::consts::PI
    }

    /// irradiance/π at a lightmap texel.
    fn texel(&self, p: Vec3, n: Vec3, samples: u32, rng: &mut Rng) -> Vec3 {
        let o = p + n * self.bias;
        let mut acc = Vec3::ZERO;
        for _ in 0..samples {
            let d = cosine_dir(n, rng.f(), rng.f());
            match self.trace(o, d, 1e4, rng) {
                None => acc += self.sky.radiance(d),
                Some(h) => {
                    let hp = o + d * h.t;
                    let mut hn = h.n;
                    if hn.dot(d) > 0.0 {
                        hn = -hn;
                    }
                    acc += self.bounce(hp, hn, self.meshes[h.mesh as usize].albedo, rng);
                }
            }
        }
        // E = π/N Σ L  →  E/π = Σ L / N
        acc / samples as f32
    }
}

/// Texel → (world position, normal) samples for a lightmapped mesh (texel centres inside triangles).
fn rasterize(m: &BakeMesh) -> Vec<Option<(Vec3, Vec3)>> {
    let (w, h) = m.lightmap_size;
    let uvs = m.lightmap_uvs.as_ref().expect("lightmap uvs");
    let mut out = vec![None; (w * h) as usize];
    for c in m.indices.chunks_exact(3) {
        let (i0, i1, i2) = (c[0] as usize, c[1] as usize, c[2] as usize);
        let s = Vec2::new(w as f32, h as f32);
        let (a, b, cc) = (uvs[i0] * s, uvs[i1] * s, uvs[i2] * s);
        let mn = a.min(b).min(cc).floor().max(Vec2::ZERO);
        let mx = a.max(b).max(cc).ceil().min(s);
        let area = (b - a).perp_dot(cc - a);
        if area.abs() < 1e-12 {
            continue;
        }
        for y in mn.y as u32..mx.y as u32 {
            for x in mn.x as u32..mx.x as u32 {
                let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                let w0 = (b - p).perp_dot(cc - p) / area;
                let w1 = (cc - p).perp_dot(a - p) / area;
                let w2 = 1.0 - w0 - w1;
                // small tolerance so edges shared by two triangles are covered
                if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                    continue;
                }
                let pos = m.positions[i0] * w0 + m.positions[i1] * w1 + m.positions[i2] * w2;
                let nrm = (m.normals[i0] * w0 + m.normals[i1] * w1 + m.normals[i2] * w2).normalize_or_zero();
                out[(y * w + x) as usize] = Some((pos, nrm));
            }
        }
    }
    out
}

/// Fill uncovered texels from covered neighbours (so bilinear sampling at chart edges doesn't
/// fetch black). `passes` rings.
pub fn dilate(lm: &mut BakedLightmap, covered: &mut [bool], passes: u32) {
    let (w, h) = (lm.width as i32, lm.height as i32);
    for _ in 0..passes {
        let snap = covered.to_vec();
        let src = lm.texels.clone();
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize;
                if snap[i] {
                    continue;
                }
                let (mut acc, mut n) = (Vec3::ZERO, 0);
                for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, 1), (-1, 1), (1, -1)] {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx >= 0 && ny >= 0 && nx < w && ny < h && snap[(ny * w + nx) as usize] {
                        acc += src[(ny * w + nx) as usize];
                        n += 1;
                    }
                }
                if n > 0 {
                    lm.texels[i] = acc / n as f32;
                    covered[i] = true;
                }
            }
        }
    }
}

/// Bake every mesh that has lightmap UVs. Deterministic for a given input + `seed`.
pub fn bake(meshes: &[BakeMesh], lights: &[BakeLight], sky: Sky, settings: &BakeSettings) -> Vec<BakedLightmap> {
    let bvh = Bvh::build(meshes);
    let ctx = Ctx { meshes, bvh: &bvh, lights, sky, bias: settings.bias };
    let mut out = vec![];
    for (mi, m) in meshes.iter().enumerate() {
        if m.lightmap_uvs.is_none() {
            continue;
        }
        let (w, h) = m.lightmap_size;
        let pts = rasterize(m);
        let mut texels = vec![Vec3::ZERO; pts.len()];
        let threads = settings.threads.max(1);
        let rows_per = (h as usize).div_ceil(threads);
        std::thread::scope(|s| {
            for (ti, chunk) in texels.chunks_mut(rows_per * w as usize).enumerate() {
                let ctx = &ctx;
                let pts = &pts;
                s.spawn(move || {
                    let base = ti * rows_per * w as usize;
                    for (k, t) in chunk.iter_mut().enumerate() {
                        let i = base + k;
                        if let Some((p, n)) = pts[i] {
                            let mut rng = Rng::new(mi as u32, i as u32, settings.seed);
                            *t = ctx.texel(p, n, settings.samples, &mut rng);
                        }
                    }
                });
            }
        });
        let mut covered: Vec<bool> = pts.iter().map(|p| p.is_some()).collect();
        let mut lm = BakedLightmap { mesh: mi, width: w, height: h, texels };
        dilate(&mut lm, &mut covered, 3);
        out.push(lm);
    }
    out
}

// ----------------------------------------------------------------------------- encoding

/// Pack linear RGB into `Rgb9e5Ufloat` (same rule as the GPU / D3D shared-exponent format).
pub fn to_rgb9e5(c: Vec3) -> u32 {
    const N: i32 = 9;
    const B: i32 = 15;
    const EMAX: i32 = 31;
    let max_val = ((1 << N) - 1) as f32 / (1 << N) as f32 * 2f32.powi(EMAX - B);
    let r = c.x.clamp(0.0, max_val);
    let g = c.y.clamp(0.0, max_val);
    let b = c.z.clamp(0.0, max_val);
    let m = r.max(g).max(b);
    let mut e = (m.max(2f32.powi(-B - 1)).log2().floor() as i32).max(-B - 1) + 1 + B;
    let mut denom = 2f32.powi(e - B - N);
    let maxm = (m / denom + 0.5).floor() as i32;
    if maxm == 1 << N {
        denom *= 2.0;
        e += 1;
    }
    let q = |v: f32| ((v / denom + 0.5).floor() as u32).min((1 << N) - 1);
    q(r) | (q(g) << 9) | (q(b) << 18) | ((e.clamp(0, EMAX) as u32) << 27)
}

pub fn from_rgb9e5(v: u32) -> Vec3 {
    let e = (v >> 27) as i32 - 15 - 9;
    let s = 2f32.powi(e);
    Vec3::new((v & 511) as f32 * s, ((v >> 9) & 511) as f32 * s, ((v >> 18) & 511) as f32 * s)
}

pub fn encode_welm(lm: &BakedLightmap) -> Vec<u8> {
    let mut b = Vec::with_capacity(16 + lm.texels.len() * 4);
    b.extend_from_slice(b"WELM");
    for v in [1u32, lm.width, lm.height] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for t in &lm.texels {
        b.extend_from_slice(&to_rgb9e5(*t).to_le_bytes());
    }
    b
}

/// Decode a `.welm` into a Bevy image (`Rgb9e5Ufloat`, linear sampler by default).
pub fn decode_welm(bytes: &[u8]) -> Result<Image, String> {
    if bytes.len() < 16 || &bytes[0..4] != b"WELM" {
        return Err("not a WELM file".into());
    }
    let rd = |o: usize| u32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());
    let (ver, w, h) = (rd(4), rd(8), rd(12));
    if ver != 1 {
        return Err(format!("WELM version {ver} unsupported"));
    }
    let need = 16 + (w * h * 4) as usize;
    if bytes.len() < need {
        return Err(format!("WELM truncated: {} < {need}", bytes.len()));
    }
    let mut img = Image::new(
        Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        TextureDimension::D2,
        bytes[16..need].to_vec(),
        TextureFormat::Rgb9e5Ufloat,
        RenderAssetUsages::RENDER_WORLD,
    );
    img.sampler = bevy::image::ImageSampler::linear();
    Ok(img)
}

/// Asset loader for `.welm` lightmaps (runtime side of the baker).
#[derive(Default, bevy::reflect::TypePath)]
pub struct WelmLoader;

impl AssetLoader for WelmLoader {
    type Asset = Image;
    type Settings = ();
    type Error = std::io::Error;
    async fn load(&self, reader: &mut dyn Reader, _s: &(), _ctx: &mut LoadContext<'_>) -> Result<Image, Self::Error> {
        let mut bytes = vec![];
        reader.read_to_end(&mut bytes).await?;
        decode_welm(&bytes).map_err(std::io::Error::other)
    }
    fn extensions(&self) -> &[&str] {
        &["welm"]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb9e5_roundtrip() {
        for c in [Vec3::new(0.01, 0.02, 0.5), Vec3::new(3.0, 0.0, 1e-4), Vec3::ZERO, Vec3::splat(100.0)] {
            let d = from_rgb9e5(to_rgb9e5(c));
            assert!((d - c).abs().max_element() <= c.max_element() / 256.0 + 1e-6, "{c} -> {d}");
        }
    }

    fn quad(y: f32, s: f32, lm: bool) -> BakeMesh {
        BakeMesh {
            positions: vec![Vec3::new(-s, y, -s), Vec3::new(s, y, -s), Vec3::new(s, y, s), Vec3::new(-s, y, s)],
            normals: vec![Vec3::Y; 4],
            indices: vec![0, 2, 1, 0, 3, 2],
            lightmap_uvs: lm.then(|| vec![Vec2::new(0.0, 0.0), Vec2::new(1.0, 0.0), Vec2::new(1.0, 1.0), Vec2::new(0.0, 1.0)]),
            lightmap_size: (8, 8),
            albedo: Vec3::splat(0.5),
            opacity: 1.0,
        }
    }

    #[test]
    fn open_sky_and_occluder() {
        let sky = Sky { zenith: Vec3::ONE, horizon: Vec3::ONE, ground: Vec3::ZERO };
        let s = BakeSettings { samples: 64, seed: 3, threads: 3, bias: 0.01 };
        // Uniform white sky over an open plane: E/π = 1.
        let open = bake(&[quad(0.0, 1.0, true)], &[], sky, &s);
        let m = open[0].texels.iter().copied().sum::<Vec3>() / 64.0;
        assert!((m.x - 1.0).abs() < 0.02, "open sky {m}");
        // A roof 0.2 m above a 2×2 m plane blocks most of the sky.
        let roofed = bake(&[quad(0.0, 1.0, true), quad(0.2, 3.0, false)], &[], sky, &s);
        let c = roofed[0].texels[(4 * 8 + 4) as usize];
        assert!(c.x < 0.2, "under roof {c}");
        // Deterministic and thread-count independent.
        let s1 = BakeSettings { threads: 1, ..s.clone() };
        let again = bake(&[quad(0.0, 1.0, true), quad(0.2, 3.0, false)], &[], sky, &s1);
        assert_eq!(roofed[0].texels, again[0].texels);
    }
}
