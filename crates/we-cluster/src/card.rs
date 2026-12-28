//! Model card: the far picture of a whole model (decision 0039). Every built model gets one unless it cannot
//! pay for itself, see [`make`].
//!
//! * **Pictures.** The hemi-octahedral frames of [`crate::impostor`] (`grid²` directions above the horizon), but of
//!   the whole model and in its own colours: base colour factor × texture × vertex colour, alpha mask applied.
//!   A model without materials is painted by the game: r, g, b then say where its slots 0, 1, 2 are.
//!   Atlas 1 (`albedo`): rgb = √(linear colour), a = coverage. Atlas 2 (`normal`): rg = normal along the frame's
//!   right/up axes (z ≥ 0 follows), b = height above the frame plane `h / radius · 0.5 + 0.5`, a = ambient occlusion, or
//!   the emissive mask of a model that glows.
//!   Texels outside the outline are filled from their neighbours, so filtering never mixes in a background.
//! * **Outline.** The card is not a square: 8 strips per frame ([`STRIPS`]) hug the silhouette, so the GPU does not
//!   shade the empty corners. [`OUTLINE_WORDS`] words per frame.
//! * **When.** Whole instances switch, not clusters: the runtime (CPU, `card_active` in `we-clusters-bevy`) draws the
//!   card alone once `error` projects to less than the limit. The DAG knows nothing about it, so without a card, or
//!   when its atlas fails to load, the mesh stays.

use crate::dag::ClusterDag;
use crate::foliage::FLAG_FOLIAGE;
use crate::format::{ERROR_INFINITE, WeclFile};
use crate::impostor::{ImpostorBake, ImpostorLayout, frame_axes, parallax_proxy, plan};
use crate::material::{Material, SLOT_FLAG_TRIPLANAR};
use crate::mesh::{SourceMesh, cross, dot, normalize_or, scale, sub};
use crate::tex::{Rgba8, srgb_to_linear};

/// Impostor section kind of a whole-model card.
pub const KIND_MODEL_CARD: u32 = 2;
/// Horizontal strips of the outline.
pub const STRIPS: usize = 8;
/// Outline words per frame: bytes `top, bottom, left[9], right[9]` in 1/255 of the frame side, from its top left.
pub const OUTLINE_WORDS: usize = 5;
/// Triangles of a drawn card.
pub const CARD_TRIANGLES: u64 = 2 * STRIPS as u64;
/// Screen pixels per card texel at which a solid model may turn into its card.
const SOLID_PX_LIMIT: f32 = 1.0;
/// A card must replace at least this many triangles where it takes over (phone LOD threshold, 3 px).
const MIN_REPLACED: u64 = 4 * CARD_TRIANGLES;
/// Models flatter than this (height / width: floors, roads, ground) never get a card.
const FLAT: f32 = 0.05;
const SS: usize = 4; // subsamples per texel side

#[derive(Clone, Debug)]
pub struct CardOptions {
    pub enabled: bool,
    /// Frames per atlas side.
    pub grid: u32,
    /// Texels per frame side; `None` = chosen by what the card replaces.
    pub tile: Option<u32>,
    /// File stem of the atlases.
    pub atlas_stem: String,
}

impl Default for CardOptions {
    fn default() -> Self {
        CardOptions { enabled: true, grid: 8, tile: None, atlas_stem: "card".into() }
    }
}

/// What the runtime needs beyond the pictures (stored in the impostor section).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CardInfo {
    /// Error of the card in mesh units, projected like a cluster's.
    pub error: f32,
    /// Upper bound of the projected error in pixels whatever the LOD threshold is (0 = the threshold alone).
    pub px_limit: f32,
    /// Material slot with the largest area (tint of instances with their own `ClusterMaterial`).
    pub slot: u32,
    pub roughness: f32,
    pub metallic: f32,
    pub reflectance: f32,
    /// How far in front of the centre (mesh units, towards the viewer) the card stands: about where a solid model
    /// meets the ground; 0 for leaves (the trunk stands in the middle).
    pub reach: f32,
    /// Emissive colour at mask 1.
    pub emissive: [f32; 3],
    /// `grid² × OUTLINE_WORDS`, frame `(i, j)` at `j · grid + i`.
    pub outline: Vec<u32>,
}

/// Bakes the card of a built model, or says why it has none.
pub fn make(m: &SourceMesh, dag: &ClusterDag, file: &WeclFile, o: &CardOptions) -> Result<(ImpostorBake, CardInfo), &'static str> {
    if !o.enabled {
        return Err("switched off");
    }
    let (lo, hi) = m.aabb();
    let e = sub(hi, lo);
    if e[1] < FLAT * e[0].max(e[2]) {
        return Err("flat");
    }
    let foliage = dag.foliage_triangles as usize * 3 > m.triangle_count();
    let info = |tile: u32| -> (ImpostorLayout, CardInfo) {
        let mut l = plan(m, &m.indices, o.grid, tile);
        l.kind = KIND_MODEL_CARD;
        let texel = 2.0 * l.radius / l.tile as f32;
        let level0 = dag.clusters.iter().filter(|c| c.level == 0);
        let proxy = 0.1 * parallax_proxy(&l, level0.map(|c| [c.cull[0], c.cull[1], c.cull[2]]));
        let (error, px_limit) = if foliage {
            // leaves hide a coarse picture: half a texel, but every thinned level gets its distance first
            let top = dag.clusters.iter().filter(|c| c.flags & FLAG_FOLIAGE != 0 && c.parent.error >= ERROR_INFINITE).map(|c| c.lod.error).fold(0.0, f32::max);
            ((0.5 * texel).max(proxy).max(1.5 * top), 0.0)
        } else {
            (texel.max(proxy), SOLID_PX_LIMIT)
        };
        let across = m.indices.iter().map(|&v| sub(m.positions[v as usize], l.centre)).map(|p| p[0].hypot(p[2])).fold(0.0, f32::max);
        (l, CardInfo { error, px_limit, reach: if foliage { 0.0 } else { 0.7 * across }, ..Default::default() })
    };
    let replaced = |tile: u32| {
        let (l, c) = info(tile);
        let limit = if c.px_limit > 0.0 { c.px_limit } else { 3.0 };
        // straight ahead at 1080 px, 60°
        let k = 540.0 / 30f32.to_radians().tan();
        let eye = [l.centre[0], l.centre[1], l.centre[2] + l.radius + c.error * k / limit];
        let cut = crate::cut::select_cut(file, &crate::cut::View::new(eye, 60f32.to_radians(), 1080.0), 3.0);
        crate::cut::cut_triangles(file, &cut)
    };
    let tile = match o.tile {
        Some(t) => t,
        None if foliage || replaced(128) >= 4 * MIN_REPLACED => 128,
        None if replaced(64) >= MIN_REPLACED => 64,
        None => return Err("too simple"),
    };
    let (layout, card) = info(tile);
    Ok(bake(m, layout, card, &o.atlas_stem))
}

/// Linear RGBA image with box mips.
struct Mips(Vec<(usize, usize, Vec<[f32; 4]>)>);

impl Mips {
    fn new(i: &Rgba8, srgb: bool) -> Mips {
        let dec = |v: u8| if srgb { srgb_to_linear(v as f32 / 255.0) } else { v as f32 / 255.0 };
        let px: Vec<[f32; 4]> = i.px.chunks_exact(4).map(|p| [dec(p[0]), dec(p[1]), dec(p[2]), p[3] as f32 / 255.0]).collect();
        let mut v = vec![(i.w as usize, i.h as usize, px)];
        while v.last().is_some_and(|l| l.0 > 1 || l.1 > 1) {
            let (w, h, p) = v.last().unwrap();
            let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
            let mut n = Vec::with_capacity(nw * nh);
            for y in 0..nh {
                for x in 0..nw {
                    let at = |dx: usize, dy: usize| p[(y * 2 + dy).min(h - 1) * w + (x * 2 + dx).min(w - 1)];
                    let q = [at(0, 0), at(1, 0), at(0, 1), at(1, 1)];
                    n.push(std::array::from_fn(|c| q.iter().map(|s| s[c]).sum::<f32>() * 0.25));
                }
            }
            v.push((nw, nh, n));
        }
        Mips(v)
    }
    /// Nearest texel of the mip where `step` (uv per sample) is about one texel.
    fn at(&self, uv: [f32; 2], step: f32) -> [f32; 4] {
        let side = self.0[0].0.max(self.0[0].1) as f32;
        let l = ((step * side).max(1.0).log2().round() as usize).min(self.0.len() - 1);
        let (w, h, p) = &self.0[l];
        let k = |v: f32, n: usize| (((v - v.floor()) * n as f32) as usize).min(n - 1);
        p[k(uv[1], *h) * w + k(uv[0], *w)]
    }
}

struct Slot<'a> {
    m: &'a Material,
    base: Option<Mips>,
    orm: Option<Mips>,
    emissive: Option<Mips>,
}

/// One subsample of a frame.
#[derive(Clone, Copy)]
struct Hit {
    z: f32,
    n: [f32; 3],
    color: [f32; 3],
    emissive: [f32; 3],
    rough: f32,
    metal: f32,
    occlusion: f32,
}
const MISS: Hit = Hit { z: f32::MIN, n: [0.0; 3], color: [0.0; 3], emissive: [0.0; 3], rough: 0.0, metal: 0.0, occlusion: 1.0 };

/// A frame resolved to texels: colour, coverage, frame-space normal xy, height, emissive colour, occlusion.
struct Frame {
    texels: Vec<([f32; 3], f32, [f32; 2], f32, [f32; 3], f32)>,
    outline: [u32; OUTLINE_WORDS],
    /// Sums over the subsamples: roughness, metallic, count.
    pbr: [f64; 3],
}

fn raster(m: &SourceMesh, slots: &[Slot], l: &ImpostorLayout, d: [f32; 3]) -> Frame {
    let t = l.tile as usize;
    let n = t * SS;
    let (right, up) = frame_axes(d);
    let k = n as f32 * 0.5 / l.radius;
    let mut buf = vec![MISS; n * n];
    let proj = |p: [f32; 3]| {
        let q = sub(p, l.centre);
        [dot(q, right) * k + n as f32 * 0.5, n as f32 * 0.5 - dot(q, up) * k, dot(q, d)]
    };
    for tri in m.indices.chunks_exact(3) {
        let v = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
        let q = v.map(|i| proj(m.positions[i]));
        let area = (q[1][0] - q[0][0]) * (q[2][1] - q[0][1]) - (q[2][0] - q[0][0]) * (q[1][1] - q[0][1]);
        if area.abs() < 1e-12 {
            continue;
        }
        let lohi = |a: usize| {
            let (lo, hi) = q.iter().fold((f32::MAX, f32::MIN), |(l, h), p| (l.min(p[a]), h.max(p[a])));
            // samples sit at k + 0.5
            (((lo - 0.5).ceil().max(0.0)) as usize, ((hi - 0.5).floor() + 1.0).clamp(0.0, n as f32) as usize)
        };
        let ((x0, x1), (y0, y1)) = (lohi(0), lohi(1));
        if x0 >= x1 || y0 >= y1 {
            continue;
        }
        let face = normalize_or(cross(sub(m.positions[v[1]], m.positions[v[0]]), sub(m.positions[v[2]], m.positions[v[0]])), d);
        let side = if dot(face, d) < 0.0 { -1.0 } else { 1.0 };
        let slot = slots.get(m.slots.get(v[0]).copied().unwrap_or(0) as usize).or(slots.last());
        let uv = v.map(|i| m.uvs.get(i).copied().unwrap_or([0.0; 2]));
        let uv_area = ((uv[1][0] - uv[0][0]) * (uv[2][1] - uv[0][1]) - (uv[2][0] - uv[0][0]) * (uv[1][1] - uv[0][1])).abs();
        let inv = 1.0 / area;
        for y in y0..y1 {
            for x in x0..x1 {
                let p = [x as f32 + 0.5, y as f32 + 0.5];
                let e = |a: [f32; 3], b: [f32; 3]| ((b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])) * inv;
                let w = [e(q[1], q[2]), e(q[2], q[0]), e(q[0], q[1])];
                if w.iter().any(|&w| w < 0.0) {
                    continue;
                }
                let z = w[0] * q[0][2] + w[1] * q[1][2] + w[2] * q[2][2];
                let at = &mut buf[y * n + x];
                if z <= at.z {
                    continue;
                }
                let mix = |f: &dyn Fn(usize) -> [f32; 3]| -> [f32; 3] {
                    let a = v.map(f);
                    std::array::from_fn(|c| a[0][c] * w[0] + a[1][c] * w[1] + a[2][c] * w[2])
                };
                let nrm = scale(normalize_or(mix(&|i| m.normals[i]), face), side);
                let mut h = Hit { z, n: nrm, color: [1.0; 3], emissive: [0.0; 3], rough: 1.0, metal: 0.0, occlusion: 1.0 };
                if let Some(s) = slot {
                    let sample = |t: &Option<Mips>| -> [f32; 4] {
                        let Some(t) = t else { return [1.0; 4] };
                        let us = s.m.uv_scale;
                        if s.m.flags & SLOT_FLAG_TRIPLANAR != 0 {
                            let p = scale(mix(&|i| m.positions[i]), us);
                            let a = nrm.map(|c| c.abs().powi(4));
                            let sum = (a[0] + a[1] + a[2]).max(1e-9);
                            let c = [t.at([p[2], p[1]], us / k), t.at([p[0], p[2]], us / k), t.at([p[0], p[1]], us / k)];
                            std::array::from_fn(|i| (c[0][i] * a[0] + c[1][i] * a[1] + c[2][i] * a[2]) / sum)
                        } else {
                            let c: [f32; 2] = std::array::from_fn(|c| (uv[0][c] * w[0] + uv[1][c] * w[1] + uv[2][c] * w[2]) * us);
                            t.at(c, (uv_area * inv.abs()).sqrt() * us)
                        }
                    };
                    let b = sample(&s.base);
                    if s.m.alpha_cutoff > 0.0 && b[3] * s.m.base_color[3] < s.m.alpha_cutoff {
                        continue;
                    }
                    let orm = sample(&s.orm);
                    let em = sample(&s.emissive);
                    h.color = std::array::from_fn(|c| b[c] * s.m.base_color[c]);
                    h.emissive = std::array::from_fn(|c| em[c] * s.m.emissive[c]);
                    h.rough = s.m.roughness * orm[1];
                    h.metal = s.m.metallic * orm[2];
                    h.occlusion = 1.0 + s.m.occlusion_strength * (orm[0] - 1.0);
                }
                if slots.is_empty() {
                    // the game paints it: remember which slot is where
                    h.color = [0.0; 3];
                    h.color[m.slots.get(v[0]).map_or(0, |s| (*s).min(2)) as usize] = 1.0;
                } else if !m.colors.is_empty() {
                    let c = mix(&|i| [m.colors[i][0], m.colors[i][1], m.colors[i][2]]);
                    h.color = std::array::from_fn(|i| h.color[i] * c[i]);
                }
                *at = h;
            }
        }
    }
    let mut pbr = [0.0f64; 3];
    let mut texels = Vec::with_capacity(t * t);
    for y in 0..t {
        for x in 0..t {
            let (mut c, mut nrm, mut z, mut em, mut ao, mut cnt) = ([0.0f32; 3], [0.0f32; 3], 0.0, [0.0f32; 3], 0.0f32, 0.0f32);
            for s in 0..SS * SS {
                let h = &buf[(y * SS + s / SS) * n + x * SS + s % SS];
                if h.z == f32::MIN {
                    continue;
                }
                cnt += 1.0;
                z += h.z;
                ao += h.occlusion;
                for i in 0..3 {
                    c[i] += h.color[i];
                    nrm[i] += h.n[i];
                    em[i] += h.emissive[i];
                }
                pbr[0] += h.rough as f64;
                pbr[1] += h.metal as f64;
                pbr[2] += 1.0;
            }
            let i = 1.0 / cnt.max(1.0);
            // a normal leaning away from the viewer is laid onto the rim
            let (nx, ny, nz) = (dot(nrm, right), dot(nrm, up), dot(nrm, d).max(0.0));
            let nl = 1.0 / (nx * nx + ny * ny + nz * nz).sqrt().max(1e-9);
            // mean length of the normals: see `mips`
            let agree = (crate::mesh::length(nrm) * i).min(1.0);
            texels.push((scale(c, i * agree), cnt / (SS * SS) as f32, [nx * nl, ny * nl], z * i / l.radius, scale(em, i), ao * i));
        }
    }
    let outline = outline(&(0..t).map(|y| {
        let row = &texels[y * t..(y + 1) * t];
        let a = row.iter().position(|p| p.1 > 0.0)?;
        Some((a, row.iter().rposition(|p| p.1 > 0.0)? + 1))
    }).collect::<Vec<_>>());
    Frame { texels, outline, pbr }
}

/// Tightest simple hull of the covered rows (`[first, end)` texel per row) in [`STRIPS`] strips of equal height:
/// the edges between neighbouring lines never cut a covered texel.
fn outline(rows: &[Option<(usize, usize)>]) -> [u32; OUTLINE_WORDS] {
    let t = rows.len() as f32;
    let (Some(y0), Some(y1)) = (rows.iter().position(Option::is_some), rows.iter().rposition(Option::is_some)) else { return [0; OUTLINE_WORDS] };
    // one texel of slack for bilinear filtering
    let (top, bottom) = ((y0 as f32 - 1.0).max(0.0), (y1 as f32 + 2.0).min(t));
    // Both edges as "distance the line may move inwards": left edge x, right edge t - x.
    let edge = |right: bool| -> [f32; STRIPS + 1] {
        let h = (bottom - top) / STRIPS as f32;
        // free space at the top and bottom of every row, in line units
        let pts: Vec<(f32, f32)> = rows.iter().enumerate().filter_map(|(y, r)| r.map(|(a, b)| (y as f32, (if right { t - b as f32 } else { a as f32 } - 1.0).max(0.0))))
            .flat_map(|(y, x)| [((y - top) / h, x), ((y + 1.0 - top) / h, x)]).collect();
        let mut line = [0.0f32; STRIPS + 1];
        for (k, l) in line.iter_mut().enumerate() {
            let near = pts.iter().filter(|p| (p.0 - k as f32).abs() <= 1.0 + 1e-4).map(|p| p.1);
            *l = near.fold(f32::MAX, f32::min);
        }
        // lines next to empty rows only: the nearest covered value
        let any = line.iter().copied().filter(|v| *v < f32::MAX).fold(0.0, f32::max);
        line.iter_mut().filter(|v| **v == f32::MAX).for_each(|v| *v = any);
        for _ in 0..3 {
            for k in 0..=STRIPS {
                let mut best = t;
                for &(y, x) in &pts {
                    let f = y - k as f32;
                    let other = if f < 0.0 { k.checked_sub(1) } else { Some(k + 1).filter(|&o| o <= STRIPS) };
                    let a = 1.0 - f.abs();
                    if a <= 1e-3 {
                        continue;
                    }
                    let o = other.map_or(x, |o| line[o]);
                    best = best.min((x - o * (1.0 - a)) / a);
                }
                line[k] = best.max(line[k]).min(t);
            }
        }
        line
    };
    let (mut l, mut r) = (edge(false), edge(true));
    for (l, r) in l.iter_mut().zip(&mut r) {
        // edges that met beyond a tip: back to one point
        let over = (*l + *r - t).max(0.0) * 0.5;
        (*l, *r) = (*l - over, *r - over);
    }
    let mut b = [0u8; OUTLINE_WORDS * 4];
    let q = |v: f32| v / t * 255.0;
    b[0] = q(top).floor() as u8;
    b[1] = q(bottom).ceil().min(255.0) as u8;
    for k in 0..=STRIPS {
        b[2 + k] = q(l[k]).floor().clamp(0.0, 255.0) as u8;
        b[11 + k] = (255.0 - q(r[k]).floor()).clamp(0.0, 255.0) as u8;
    }
    std::array::from_fn(|i| u32::from_le_bytes([b[i * 4], b[i * 4 + 1], b[i * 4 + 2], b[i * 4 + 3]]))
}

/// Area of an outline as a fraction of its frame (tests, statistics).
pub fn outline_area(w: &[u32]) -> f32 {
    let b: Vec<f32> = w.iter().flat_map(|w| w.to_le_bytes()).map(|b| b as f32 / 255.0).collect();
    let width = |k: usize| (b[11 + k] - b[2 + k]).max(0.0);
    (0..STRIPS).map(|k| (width(k) + width(k + 1)) * 0.5).sum::<f32>() * (b[1] - b[0]) / STRIPS as f32
}

fn bake(m: &SourceMesh, layout: ImpostorLayout, mut card: CardInfo, stem: &str) -> (ImpostorBake, CardInfo) {
    let slots: Vec<Slot> = m
        .materials
        .iter()
        .map(|s| {
            let mip = |k: usize, srgb: bool| s.images[k].as_ref().map(|i| Mips::new(i, srgb));
            Slot { m: s, base: mip(0, true), orm: mip(2, false), emissive: mip(3, true) }
        })
        .collect();
    let g = layout.grid;
    let count = (g * g) as usize;
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(count);
    let mut frames: Vec<(usize, Frame)> = std::thread::scope(|sc| {
        let work: Vec<_> = (0..threads)
            .map(|_| {
                sc.spawn(|| {
                    let mut out = Vec::new();
                    loop {
                        let f = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if f >= count {
                            return out;
                        }
                        out.push((f, raster(m, &slots, &layout, layout.frame_dir(f as u32 % g, f as u32 / g))));
                    }
                })
            })
            .collect();
        work.into_iter().flat_map(|h| h.join().expect("card raster thread")).collect()
    });
    frames.sort_by_key(|f| f.0);

    let mut area = vec![0.0f32; m.materials.len().max(1)];
    for t in m.indices.chunks_exact(3) {
        let p = [0, 1, 2].map(|i| m.positions[t[i] as usize]);
        let s = m.slots.get(t[0] as usize).copied().unwrap_or(0) as usize;
        if let Some(a) = area.get_mut(s) {
            *a += crate::mesh::length(cross(sub(p[1], p[0]), sub(p[2], p[0])));
        }
    }
    let slot = (0..area.len()).max_by(|&a, &b| area[a].total_cmp(&area[b])).unwrap_or(0);
    let sum = frames.iter().fold([0.0f64; 3], |s, f| std::array::from_fn(|i| s[i] + f.1.pbr[i]));
    card.slot = slot as u32;
    card.roughness = (sum[0] / sum[2].max(1.0)) as f32;
    card.metallic = (sum[1] / sum[2].max(1.0)) as f32;
    card.reflectance = m.materials.get(slot).map_or(0.5, |m| m.reflectance);
    let lum = |e: [f32; 3]| e[0].max(e[1]).max(e[2]);
    // colour of the glow = its average, strength = its brightest texel
    let (mut glow, mut peak) = ([0.0f32; 3], 0.0f32);
    for t in frames.iter().flat_map(|f| &f.1.texels) {
        peak = peak.max(lum(t.4));
        glow = std::array::from_fn(|i| glow[i] + t.4[i]);
    }
    if peak > 0.0 {
        card.emissive = scale(glow, peak / lum(glow));
    }
    card.outline = frames.iter().flat_map(|f| f.1.outline).collect();

    let (t, aw) = (layout.tile as usize, layout.atlas_size() as usize);
    let mut albedo = vec![0u8; aw * aw * 4];
    let mut normal = vec![0u8; aw * aw * 4];
    let u = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    for (f, fr) in &frames {
        let (fx, fy) = (f % g as usize * t, f / g as usize * t);
        for (i, p) in fr.texels.iter().enumerate() {
            let o = ((fy + i / t) * aw + fx + i % t) * 4;
            let c = p.0.map(|c| u(c.max(0.0).sqrt()));
            albedo[o..o + 4].copy_from_slice(&[c[0], c[1], c[2], u(p.1)]);
            let e = if peak > 0.0 { lum(p.4) / peak } else { p.5 };
            normal[o..o + 4].copy_from_slice(&[u(p.2[0] * 0.5 + 0.5), u(p.2[1] * 0.5 + 0.5), u(p.3 * 0.5 + 0.5), u(e)]);
        }
    }
    let bake = ImpostorBake { layout, albedo, normal_depth: normal, albedo_name: format!("{stem}.albedo.wetex"), normal_name: format!("{stem}.normal.wetex") };
    (bake, card)
}

/// Mips of both atlases down to one texel per frame. Coverage is averaged as it is, everything else is weighted by
/// coverage; then empty texels take the value of the next coarser mip, so nothing bleeds in from outside. Normals that
/// disagree shorten their mean: leaves pointing every way catch less light than one smooth surface, so the colour is
/// darkened by that length (level 0 has this from [`raster`]).
pub fn mips(b: &ImpostorBake) -> [Vec<Rgba8>; 2] {
    type Px = [f32; 9]; // linear colour, coverage, normal xyz, height, occlusion or glow
    let w = b.width() as usize;
    let first = b.albedo.chunks_exact(4).zip(b.normal_depth.chunks_exact(4)).map(|(a, n)| {
        let f = |v: u8| v as f32 / 255.0;
        let (x, y) = (f(n[0]) * 2.0 - 1.0, f(n[1]) * 2.0 - 1.0);
        [f(a[0]).powi(2), f(a[1]).powi(2), f(a[2]).powi(2), f(a[3]), x, y, (1.0 - x * x - y * y).max(0.0).sqrt(), f(n[2]), f(n[3])]
    });
    let mut levels: Vec<(usize, Vec<Px>)> = vec![(w, first.collect())];
    let mut t = b.layout.tile;
    while t > 1 {
        let (w, p) = levels.last().unwrap();
        let h = w / 2;
        let mut n = Vec::with_capacity(h * h);
        for i in 0..h * h {
            let (x, y) = (i % h * 2, i / h * 2);
            let q = [p[y * w + x], p[y * w + x + 1], p[(y + 1) * w + x], p[(y + 1) * w + x + 1]];
            let a: f32 = q.iter().map(|q| q[3]).sum();
            n.push(std::array::from_fn(|c| if c == 3 { a * 0.25 } else if a > 0.0 { q.iter().map(|q| q[c] * q[3]).sum::<f32>() / a } else { 0.0 }));
        }
        levels.push((h, n));
        t /= 2;
    }
    for k in (0..levels.len() - 1).rev() {
        let (fine, coarse) = levels.split_at_mut(k + 1);
        let ((w, p), (cw, c)) = (&mut fine[k], &coarse[0]);
        for (i, px) in p.iter_mut().enumerate().filter(|(_, px)| px[3] <= 0.0) {
            *px = c[i / *w / 2 * cw + i % *w / 2];
            px[3] = 0.0;
        }
    }
    let u = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    let texel = |p: &Px| {
        let l = (p[4] * p[4] + p[5] * p[5] + p[6] * p[6]).sqrt().clamp(1e-6, 1.0);
        let c = |i: usize| u((p[i] * l).sqrt());
        ([c(0), c(1), c(2), u(p[3])], [u(p[4] / l * 0.5 + 0.5), u(p[5] / l * 0.5 + 0.5), u(p[7]), u(p[8])])
    };
    let mut out = [vec![], vec![]];
    for (w, p) in &levels {
        let (a, n): (Vec<_>, Vec<_>) = p.iter().map(texel).unzip();
        out[0].push(Rgba8 { w: *w as u32, h: *w as u32, px: a.concat() });
        out[1].push(Rgba8 { w: *w as u32, h: *w as u32, px: n.concat() });
    }
    out
}
