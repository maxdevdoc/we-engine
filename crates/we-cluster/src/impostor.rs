//! Canopy impostor: a hemi-octahedral billboard impostor ("Octahedral Impostors", Ryan Brucks 2018;
//! public technique) baked offline by a small CPU rasterizer.
//!
//! * **Frames.** `grid × grid` view directions over the upper hemisphere, hemi-octahedral mapping
//!   (see [`hemi_oct_decode`]); frame `(i, j)` is an orthographic picture of the full-detail canopy
//!   seen from direction `d(i, j)`, covering the canopy bounding sphere (`centre`, `radius`) with
//!   axes [`frame_axes`]. 4 × 4 supersampling.
//! * **Atlas.** Frames are tiles of `tile²` texels in a `grid × grid` atlas (frame `(i, j)` at
//!   column `i`, row `j`); two RGBA8 images written as `.wetex` textures (KTX2 per GPU format, UASTC
//!   encoded, decision 0026) with box-filtered mips that stop at one texel per frame (hashed alpha needs the
//!   averaged coverage, and frames must not bleed into each other); the runtime does no CPU work on them:
//!   - `<stem>.albedo.wetex`: rgb = 255 (the leaf material colour is applied at runtime; source meshes
//!     carry no textures yet — TODO: bake the base-colour texture), a = coverage (fraction of the 16
//!     subsamples covered);
//!   - `<stem>.normal.wetex`: rgb = mesh-space normal × 0.5 + 0.5 of the front-most card (turned to
//!     face the viewer), a = its depth along the view direction, `(depth + radius) / (2 radius)`.
//! * **DAG.** The impostor is one cluster (one quad, flag `FLAG_IMPOSTOR`) at the root of the foliage
//!   branch, so the LOD cut needs no special case. Only drawing is special: the vertex shader turns
//!   the quad into a camera-facing billboard of half-size `radius` around `centre` (corner = `uv × 2 − 1`),
//!   picks the frame nearest to the direction centre → eye, and the fragment shader intersects the
//!   view ray with that frame's plane and samples the atlas with a *hashed* alpha test (expected
//!   coverage = baked coverage at any distance / mip level). See `shaders/cluster_draw_foliage.wgsl`.
//!
//! Why a CPU rasterizer and not a headless wgpu pass: the bake is ~0.5 M tiny triangles into 64
//! small frames (~1 s on 8 threads), bit-deterministic across machines (assets are content-hashed),
//! and the builder stays free of a GPU dependency (it runs in CI and on headless boxes).

use crate::foliage::FLAG_FOLIAGE;
use crate::format::WeclFile;
use crate::mesh::{SourceMesh, add, cross, dot, length, normalize_or, scale, sub};
use std::path::Path;

/// Impostor kind stored in the `.wecl` impostor section.
pub const KIND_HEMI_OCTAHEDRAL: u32 = 1;

/// Frame layout of an impostor.
#[derive(Clone, Debug, PartialEq)]
pub struct ImpostorLayout {
    pub kind: u32,
    /// Frames per atlas side.
    pub grid: u32,
    /// Texels per frame side.
    pub tile: u32,
    /// Canopy bounding sphere (frames cover `[-radius, radius]²` around `centre`).
    pub centre: [f32; 3],
    pub radius: f32,
}

impl ImpostorLayout {
    pub fn atlas_size(&self) -> u32 {
        self.grid * self.tile
    }
    /// View direction (unit, from the centre towards the viewer) of frame `(i, j)`.
    pub fn frame_dir(&self, i: u32, j: u32) -> [f32; 3] {
        let n = (self.grid.max(2) - 1) as f32;
        hemi_oct_decode([i as f32 / n * 2.0 - 1.0, j as f32 / n * 2.0 - 1.0])
    }
    /// Frame nearest to direction `d` (from the centre towards the viewer).
    pub fn nearest_frame(&self, d: [f32; 3]) -> (u32, u32) {
        let e = hemi_oct_encode(d);
        let n = (self.grid.max(2) - 1) as f32;
        let k = |v: f32| (((v + 1.0) * 0.5 * n).round() as i64).clamp(0, n as i64) as u32;
        (k(e[0]), k(e[1]))
    }
}

/// Hemi-octahedral encoding of a direction (y up; directions below the horizon are clamped to it).
pub fn hemi_oct_encode(d: [f32; 3]) -> [f32; 2] {
    let d = [d[0], d[1].max(0.0), d[2]];
    let s = (d[0].abs() + d[1].abs() + d[2].abs()).max(1e-20);
    let (px, pz) = (d[0] / s, d[2] / s);
    [px + pz, px - pz]
}

/// Inverse of [`hemi_oct_encode`] for `e` in `[-1, 1]²`.
pub fn hemi_oct_decode(e: [f32; 2]) -> [f32; 3] {
    let (px, pz) = ((e[0] + e[1]) * 0.5, (e[0] - e[1]) * 0.5);
    normalize_or([px, (1.0 - px.abs() - pz.abs()).max(0.0), pz], [0.0, 1.0, 0.0])
}

/// Right / up axes of the frame looking along `-d` (same formulas in the shader).
pub fn frame_axes(d: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let right = if d[1].abs() < 0.999 { normalize_or(cross([0.0, 1.0, 0.0], d), [1.0, 0.0, 0.0]) } else { [1.0, 0.0, 0.0] };
    (right, cross(d, right))
}

/// A baked impostor: layout + atlas pixels (RGBA8, row-major, top row first).
#[derive(Clone, Debug)]
pub struct ImpostorBake {
    pub layout: ImpostorLayout,
    pub albedo: Vec<u8>,
    pub normal_depth: Vec<u8>,
    pub albedo_name: String,
    pub normal_name: String,
}

impl ImpostorBake {
    pub fn width(&self) -> u32 {
        self.layout.atlas_size()
    }
    pub fn height(&self) -> u32 {
        self.layout.atlas_size()
    }
}

/// Layout around the canopy formed by `tris` (global vertex indices).
pub fn plan(m: &SourceMesh, tris: &[u32], grid: u32, tile: u32) -> ImpostorLayout {
    let s = crate::foliage::sphere_of(tris.iter().map(|&v| m.positions[v as usize]));
    ImpostorLayout { kind: KIND_HEMI_OCTAHEDRAL, grid: grid.max(2), tile: tile.max(4), centre: [s[0], s[1], s[2]], radius: s[3].max(1e-6) }
}

/// Impostor error proxy: points are flattened onto the frame plane, so a view `Δθ` away from the
/// nearest frame shifts them by `|depth| · sin Δθ`; mean card distance from the centre times the
/// sine of half the worst angular frame spacing.
pub fn parallax_proxy(layout: &ImpostorLayout, centres: impl Iterator<Item = [f32; 3]>) -> f32 {
    let (mut sum, mut n) = (0.0f64, 0usize);
    for c in centres {
        sum += length(sub(c, layout.centre)) as f64;
        n += 1;
    }
    let mean = if n == 0 { 0.0 } else { (sum / n as f64) as f32 };
    // Worst spacing: between diagonal neighbours at the top of the hemisphere.
    let half_step = {
        let (a, b) = (layout.frame_dir(0, 0), layout.frame_dir(1, 1));
        dot(a, b).clamp(-1.0, 1.0).acos() * 0.5
    };
    mean * half_step.sin()
}

/// Appends the impostor quad (4 vertices, 2 triangles; facing +z, corners `centre ± radius`,
/// uv = corner in `[0, 1]²`) to `m`; returns its triangle list. A mesh without UVs gets zero UVs.
pub fn append_quad(m: &mut SourceMesh, layout: &ImpostorLayout) -> Vec<u32> {
    if m.uvs.is_empty() {
        m.uvs = vec![[0.0, 0.0]; m.positions.len()];
    }
    let base = m.positions.len() as u32;
    // Material slot of the impostor = that of the foliage (the last vertex is a card's).
    let like = m.positions.len().checked_sub(1).map(|v| v as u32);
    for (su, sv) in [(0.0f32, 0.0f32), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
        let off = [(su * 2.0 - 1.0) * layout.radius, (sv * 2.0 - 1.0) * layout.radius, 0.0];
        m.positions.push(add(layout.centre, off));
        m.normals.push([0.0, 0.0, 1.0]);
        m.uvs.push([su, sv]);
        m.push_attrs_like(like);
    }
    vec![base, base + 1, base + 2, base, base + 2, base + 3]
}

const SS: u32 = 4; // subsamples per texel side

/// Per texel of one frame: coverage bits (4 × 4 subsamples), front-most depth, its normal.
type Raster = (Vec<u16>, Vec<f32>, Vec<[f32; 3]>);

/// Rasterizes one frame: (coverage masks, depth, normal) per texel.
fn raster_frame(m: &SourceMesh, tris: &[u32], l: &ImpostorLayout, d: [f32; 3]) -> Raster {
    let t = l.tile;
    let (right, up) = frame_axes(d);
    let mut mask = vec![0u16; (t * t) as usize];
    let mut depth = vec![f32::MIN; (t * t) as usize];
    let mut normal = vec![[0.0f32; 3]; (t * t) as usize];
    let k = (t * SS) as f32 * 0.5 / l.radius;
    let proj = |p: [f32; 3]| {
        let q = sub(p, l.centre);
        // Subsample units, y down (row 0 = top).
        [(dot(q, right)) * k + (t * SS) as f32 * 0.5, (t * SS) as f32 * 0.5 - dot(q, up) * k, dot(q, d)]
    };
    let lim = (t * SS) as i64;
    for tri in tris.chunks_exact(3) {
        let q = [0, 1, 2].map(|i| proj(m.positions[tri[i] as usize]));
        let area = (q[1][0] - q[0][0]) * (q[2][1] - q[0][1]) - (q[2][0] - q[0][0]) * (q[1][1] - q[0][1]);
        if area.abs() < 1e-12 {
            continue;
        }
        let (pa, pb, pc) = (m.positions[tri[0] as usize], m.positions[tri[1] as usize], m.positions[tri[2] as usize]);
        let mut tn = normalize_or(cross(sub(pb, pa), sub(pc, pa)), d);
        if dot(tn, d) < 0.0 {
            tn = scale(tn, -1.0);
        }
        let x0 = (q.iter().map(|v| v[0]).fold(f32::MAX, f32::min).floor() as i64).clamp(0, lim) as u32;
        let x1 = (q.iter().map(|v| v[0]).fold(f32::MIN, f32::max).ceil() as i64).clamp(0, lim) as u32;
        let y0 = (q.iter().map(|v| v[1]).fold(f32::MAX, f32::min).floor() as i64).clamp(0, lim) as u32;
        let y1 = (q.iter().map(|v| v[1]).fold(f32::MIN, f32::max).ceil() as i64).clamp(0, lim) as u32;
        // Edge functions e(p) = A x + B y + C, oriented so that inside is >= 0; stepped per sample.
        let sgn = area.signum();
        let edge = |a: [f32; 3], b: [f32; 3]| {
            let (ea, eb) = (-(b[1] - a[1]) * sgn, (b[0] - a[0]) * sgn);
            (ea, eb, -(ea * a[0] + eb * a[1]))
        };
        let es = [edge(q[1], q[2]), edge(q[2], q[0]), edge(q[0], q[1])];
        let inv = 1.0 / area.abs();
        for sy in y0..y1 {
            let py = sy as f32 + 0.5;
            let px0 = x0 as f32 + 0.5;
            let mut w = es.map(|(ea, eb, ec)| ea * px0 + eb * py + ec);
            for sx in x0..x1 {
                if w[0] >= 0.0 && w[1] >= 0.0 && w[2] >= 0.0 {
                    let z = (w[0] * q[0][2] + w[1] * q[1][2] + w[2] * q[2][2]) * inv;
                    let ti = ((sy / SS) * t + sx / SS) as usize;
                    mask[ti] |= 1 << ((sy % SS) * SS + sx % SS);
                    if z > depth[ti] {
                        depth[ti] = z;
                        normal[ti] = tn;
                    }
                }
                for e in 0..3 {
                    w[e] += es[e].0;
                }
            }
        }
    }
    (mask, depth, normal)
}

/// Orthographic coverage (fraction of the `res² · 16` subsamples covered) of `tris` seen from
/// direction `d` (unit, towards the viewer) inside the square `[-radius, radius]²` around `centre`.
/// Used by tests and tools to compare LOD levels without a GPU.
pub fn ortho_coverage(m: &SourceMesh, tris: &[u32], centre: [f32; 3], radius: f32, d: [f32; 3], res: u32) -> f64 {
    let l = ImpostorLayout { kind: KIND_HEMI_OCTAHEDRAL, grid: 2, tile: res, centre, radius };
    let (mask, _, _) = raster_frame(m, tris, &l, d);
    mask.iter().map(|b| b.count_ones() as u64).sum::<u64>() as f64 / (mask.len() as f64 * (SS * SS) as f64)
}

/// Bakes all frames of `layout` from `tris` (global vertex indices, full detail), multithreaded.
/// Atlas files are named `<stem>.albedo.png` / `<stem>.normal.png`.
pub fn bake(m: &SourceMesh, tris: &[u32], layout: ImpostorLayout, stem: &str) -> ImpostorBake {
    let (g, t) = (layout.grid, layout.tile);
    let aw = layout.atlas_size();
    let mut albedo = vec![0u8; (aw * aw * 4) as usize];
    let mut normal_depth = vec![0u8; (aw * aw * 4) as usize];
    let frames: Vec<(u32, u32)> = (0..g).flat_map(|j| (0..g).map(move |i| (i, j))).collect();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(frames.len());
    let rasters: Vec<Vec<(u32, u32, Raster)>> = std::thread::scope(|sc| {
        let handles: Vec<_> = frames
            .chunks(frames.len().div_ceil(threads))
            .map(|chunk| {
                let layout = &layout;
                sc.spawn(move || chunk.iter().map(|&(i, j)| (i, j, raster_frame(m, tris, layout, layout.frame_dir(i, j)))).collect::<Vec<_>>())
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("impostor raster thread")).collect()
    });
    let r = layout.radius;
    for (i, j, (mask, depth, normal)) in rasters.into_iter().flatten() {
        let d = layout.frame_dir(i, j);
        for y in 0..t {
            for x in 0..t {
                let ti = (y * t + x) as usize;
                let o = (((j * t + y) * aw + i * t + x) * 4) as usize;
                let cov = mask[ti].count_ones();
                albedo[o..o + 4].copy_from_slice(&[255, 255, 255, ((cov * 255 + 8) / 16) as u8]);
                let (n, dep) = if cov > 0 { (normal[ti], (depth[ti] + r) / (2.0 * r)) } else { (d, 0.0) };
                let n8 = n.map(|c| ((c * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8);
                normal_depth[o..o + 4].copy_from_slice(&[n8[0], n8[1], n8[2], (dep * 255.0).round().clamp(0.0, 255.0) as u8]);
            }
        }
    }
    ImpostorBake { layout, albedo, normal_depth, albedo_name: format!("{stem}.albedo.wetex"), normal_name: format!("{stem}.normal.wetex") }
}

/// Re-bakes the atlas of a `.wecl` v2 file from its level-0 foliage clusters (decoded positions),
/// keeping the stored layout and file names; `tile` may change the frame resolution.
pub fn rebake(f: &WeclFile, tile: u32) -> Result<ImpostorBake, String> {
    let info = f.impostor.as_ref().ok_or("file has no impostor section")?;
    if info.card.is_some() {
        return Err("the card of a whole model needs the source model: run `we-cluster build` again with --impostor-tile".into());
    }
    let mut m = SourceMesh::default();
    let mut tris = Vec::new();
    for c in f.clusters.iter().filter(|c| c.level == 0 && c.flags & FLAG_FOLIAGE != 0) {
        for t in 0..c.triangle_count as usize {
            for v in f.triangle(c, t) {
                m.positions.push(f.vertex(v as usize).position);
                tris.push((m.positions.len() - 1) as u32);
            }
        }
    }
    let layout = ImpostorLayout { tile, ..info.layout.clone() };
    let mut b = bake(&m, &tris, layout, "");
    b.albedo_name = info.albedo_name.clone();
    b.normal_name = info.normal_name.clone();
    Ok(b)
}

/// Writes an RGBA8 image as PNG.
pub fn write_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut e = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().and_then(|mut w| w.write_image_data(rgba)).map_err(|e| format!("{}: {e}", path.display()))
}

/// Reads an RGBA8 (or RGB8) PNG.
pub fn read_png(path: &Path) -> Result<(u32, u32, Vec<u8>), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut d = png::Decoder::new(std::io::BufReader::new(file));
    d.set_transformations(png::Transformations::EXPAND);
    let mut r = d.read_info().map_err(|e| format!("{}: {e}", path.display()))?;
    let mut buf = vec![0; r.output_buffer_size().ok_or("png too large")?];
    let info = r.next_frame(&mut buf).map_err(|e| format!("{}: {e}", path.display()))?;
    buf.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf.chunks_exact(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
        other => return Err(format!("{}: unsupported PNG color type {other:?}", path.display())),
    };
    Ok((info.width, info.height, rgba))
}

/// Box-filtered mip chain of an atlas (`rgba` = level 0): 2×2 averages of all four channels, down to one texel
/// per frame (frames are `tile`-aligned and `tile` is a power of two, so a frame never bleeds into its neighbour).
/// The runtime did this on the CPU before decision 0026; the same filter, now offline.
pub fn atlas_mips(width: u32, height: u32, rgba: &[u8], tile: u32) -> Vec<crate::tex::Rgba8> {
    let mut out = vec![crate::tex::Rgba8 { w: width, h: height, px: rgba.to_vec() }];
    let mut t = tile.max(1);
    while t > 1 {
        let prev = out.last().unwrap();
        let (w, h) = (prev.w as usize, prev.h as usize);
        if w % 2 != 0 || h % 2 != 0 {
            break;
        }
        let (nw, nh) = (w / 2, h / 2);
        let mut next = vec![0u8; nw * nh * 4];
        for y in 0..nh {
            for x in 0..nw {
                for c in 0..4 {
                    let at = |xx: usize, yy: usize| prev.px[(yy * w + xx) * 4 + c] as u32;
                    let s = at(2 * x, 2 * y) + at(2 * x + 1, 2 * y) + at(2 * x, 2 * y + 1) + at(2 * x + 1, 2 * y + 1);
                    next[(y * nw + x) * 4 + c] = ((s + 2) / 4) as u8;
                }
            }
        }
        out.push(crate::tex::Rgba8 { w: nw as u32, h: nh as u32, px: next });
        t /= 2;
    }
    out
}

/// Manifest lines of an atlas `.wetex`: edge-clamped, trilinear, no anisotropy (frames are separate pictures).
pub const ATLAS_MANIFEST_EXTRA: &[&str] = &["sampler clamp"];

/// Writes both atlases into `dir` as `.wetex` textures (`<name>.wetex` + four `.ktx2` variants each) with the
/// mips of [`atlas_mips`]. The names must end in `.wetex`. Returns the encoder reports.
pub fn write_atlas(dir: &Path, b: &ImpostorBake, opts: &crate::tex::TexOptions) -> Result<serde_json::Value, String> {
    let mut out = vec![];
    let whole = (b.layout.kind == crate::card::KIND_MODEL_CARD).then(|| crate::card::mips(b));
    for (k, (name, px)) in [(&b.albedo_name, &b.albedo), (&b.normal_name, &b.normal_depth)].into_iter().enumerate() {
        let stem = name.strip_suffix(".wetex").ok_or_else(|| format!("impostor atlas name `{name}` does not end in .wetex"))?;
        let mips = whole.as_ref().map_or_else(|| atlas_mips(b.width(), b.height(), px, b.layout.tile), |w| w[k].clone());
        out.push(crate::tex::write_wetex_mips(dir, stem, crate::tex::TexKind::Data, &mips, ATLAS_MANIFEST_EXTRA, opts)?);
    }
    Ok(serde_json::Value::Array(out))
}

/// Writes both atlases as PNGs (debugging; `.wecl` files before decision 0026 referenced PNG atlases).
pub fn write_atlas_png(dir: &Path, b: &ImpostorBake) -> Result<(), String> {
    let png = |n: &str| n.strip_suffix(".wetex").map_or_else(|| n.to_string(), |s| format!("{s}.png"));
    write_png(&dir.join(png(&b.albedo_name)), b.width(), b.height(), &b.albedo)?;
    write_png(&dir.join(png(&b.normal_name)), b.width(), b.height(), &b.normal_depth)
}
