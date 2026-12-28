//! `.wecl` — cluster LOD runtime format, versions 1, 2 and 3. Spec: `docs/formats/wecl.md`.
//!
//! v2 = v1 + a 160-byte header (impostor section offset, foliage stats) + cluster flags
//! (`foliage::FLAG_*` in byte 3 of cluster word 2) + an optional impostor section.
//! v3 = v2 + an optional vertex attribute section (one word per vertex: sRGB colour + material slot)
//! and an optional material section (slot records + texture array names). The encoder writes the
//! lowest version that holds the mesh (v1 for plain meshes, bit-identical to before); the parser
//! reads all three.
//!
//! Little-endian; every section is 16-byte aligned and made of 32-bit words, so each one can be
//! uploaded to a GPU storage buffer as-is (`array<u32>` / `array<Cluster>`). Clusters (and their
//! vertices / indices) are ordered coarse → fine, so a file prefix holds the coarsest levels.

use crate::dag::{ClusterDag, LodBounds};
use crate::card::{CardInfo, KIND_MODEL_CARD, OUTLINE_WORDS};
use crate::impostor::ImpostorLayout;
use crate::mesh::SourceMesh;

pub const MAGIC: [u8; 4] = *b"WECL";
/// Latest version (written when the mesh has vertex colours / material slots / a material table).
pub const VERSION: u32 = 3;
/// Written when the mesh has a foliage branch but no v3 data.
pub const VERSION_V2: u32 = 2;
pub const VERSION_V1: u32 = 1;
/// v1 header size (v2: [`HEADER_BYTES_V2`]).
pub const HEADER_BYTES: usize = 128;
pub const HEADER_BYTES_V2: usize = 160;
/// Impostor section: fixed part and per-plane record sizes.
pub const IMPOSTOR_HEAD_BYTES: usize = 64;
pub const LEVEL_BYTES: usize = 48;
pub const CLUSTER_BYTES: usize = 80;
pub const GROUP_BYTES: usize = 32;
pub const VERTEX_BYTES: usize = 12;

pub const FLAG_HAS_UV: u32 = 1;
/// v3: the attribute section carries vertex colours (else they are white).
pub const FLAG_HAS_COLOR: u32 = 2;
/// v3: the attribute section carries material slots (else all 0).
pub const FLAG_HAS_SLOTS: u32 = 4;
/// v3: a material section is present.
pub const FLAG_HAS_MATERIALS: u32 = 8;
/// v3: material slots are stored per cluster (bits 2..7 of the cluster flags byte, slot < 64) because
/// every cluster has one slot and there are no vertex colours: no attribute section needed.
pub const FLAG_CLUSTER_SLOTS: u32 = 16;
/// Cluster flags byte: bits 2..7 = material slot (with [`FLAG_CLUSTER_SLOTS`]).
pub const CLUSTER_SLOT_SHIFT: u32 = 2;

/// Error value meaning "no coarser LOD exists" (terminal group).
pub const ERROR_INFINITE: f32 = f32::MAX;

#[derive(Clone, Debug, PartialEq)]
pub struct Header {
    pub version: u32,
    pub flags: u32,
    /// 128 (v1) or 160 (v2).
    pub header_bytes: u32,
    pub source_triangles: u32,
    pub source_vertices: u32,
    pub level_count: u32,
    pub cluster_count: u32,
    pub group_count: u32,
    pub vertex_count: u32,
    pub index_bytes: u32,
    pub max_cluster_triangles: u32,
    /// position = pos_origin + q * pos_step (per axis, q = u16)
    pub pos_origin: [f32; 3],
    pub pos_step: [f32; 3],
    /// uv = uv_origin + q * uv_step (q = u16)
    pub uv_origin: [f32; 2],
    pub uv_step: [f32; 2],
    /// Bounding sphere of the whole mesh.
    pub bounds: [f32; 4],
    pub levels_offset: u32,
    pub clusters_offset: u32,
    pub groups_offset: u32,
    pub vertices_offset: u32,
    pub indices_offset: u32,
    pub file_bytes: u32,
    /// v2: impostor section offset (0 = none) and size.
    pub impostor_offset: u32,
    pub impostor_bytes: u32,
    /// v2: source triangles classified as foliage cards.
    pub foliage_triangles: u32,
    /// v3: vertex attribute section (`vertex_count` words; 0 = none).
    pub attrs_offset: u32,
    /// v3: material section offset (0 = none) and size.
    pub materials_offset: u32,
    pub materials_bytes: u32,
    /// Streaming base (`we build`, ADR 0025): stream section offset (word 38, 0 = complete file). Cluster
    /// `refined` groups of the finest resident level then point past the resident group table.
    pub stream_offset: u32,
}

/// One LOD level's contiguous ranges. Levels are stored coarse first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LevelEntry {
    pub level: u32,
    pub cluster_first: u32,
    pub cluster_count: u32,
    pub group_first: u32,
    pub group_count: u32,
    pub vertex_first: u32,
    pub vertex_count: u32,
    pub index_byte_first: u32,
    pub index_byte_count: u32,
    pub triangle_count: u32,
}

/// GPU cluster record (80 bytes, 20 words). Field order = word order.
#[derive(Clone, Debug, PartialEq)]
pub struct ClusterRecord {
    /// w0: byte offset of the cluster's local indices in the index section (multiple of 4).
    pub index_byte_offset: u32,
    /// w1: first vertex (in vertices, not bytes) in the vertex section.
    pub vertex_offset: u32,
    /// w2: triangle_count | vertex_count << 8 | level << 16 | flags << 24
    pub triangle_count: u8,
    pub vertex_count: u8,
    pub level: u8,
    /// `foliage::FLAG_*` (byte 3 of w2; always 0 in v1).
    pub flags: u8,
    /// w3: member group (index into the group table).
    pub group: u32,
    /// w4..7: tight culling sphere.
    pub cull: [f32; 4],
    /// w8..11 + w12: own LOD sphere and error.
    pub lod: LodBounds,
    /// w13 + w14..17: parent LOD error and sphere (`ERROR_INFINITE` = none).
    pub parent: LodBounds,
    /// w18: backface cone axis xyz (snorm8) | cutoff (snorm8) << 24
    pub cone: [i8; 4],
    /// w19: group that produced this cluster (-1 = source geometry).
    pub refined: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GroupRecord {
    pub simplified: LodBounds,
    pub depth: u32,
    pub cluster_first: u32,
    pub cluster_count: u32,
}

/// A decoded `.wecl` file (sections kept as raw words for GPU upload).
#[derive(Clone, Debug)]
pub struct WeclFile {
    pub header: Header,
    pub levels: Vec<LevelEntry>,
    pub clusters: Vec<ClusterRecord>,
    pub groups: Vec<GroupRecord>,
    /// 3 words per vertex.
    pub vertex_words: Vec<u32>,
    pub index_bytes: Vec<u8>,
    /// v2: impostor of the foliage branch.
    pub impostor: Option<ImpostorInfo>,
    /// v3: one word per vertex (`colour sRGB8 rgb | slot << 24`), empty if the file has none.
    pub attr_words: Vec<u32>,
    /// v3: material slots and texture array names.
    pub materials: Option<crate::material::MaterialTable>,
}

/// v2 impostor section: atlas reference + plane layout. The impostor quads themselves are ordinary
/// clusters (flag `FLAG_IMPOSTOR`, UVs = atlas coordinates) at the root of the foliage branch.
#[derive(Clone, Debug, PartialEq)]
pub struct ImpostorInfo {
    /// Frame layout (kind, grid, tile, canopy sphere); atlas = `grid · tile` texels square.
    pub layout: ImpostorLayout,
    /// Impostor clusters: `clusters[cluster_first..cluster_first + cluster_count]`.
    pub cluster_first: u32,
    pub cluster_count: u32,
    /// Atlas file names, relative to the `.wecl` file's directory.
    pub albedo_name: String,
    pub normal_name: String,
    /// Kind 2: the pictures show the whole model; no cluster of its own ([`crate::card`]).
    pub card: Option<CardInfo>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    /// v3: linear vertex colour (white without the attribute section) and material slot.
    pub color: [f32; 3],
    pub slot: u8,
}

/// Packs a linear colour + slot into an attribute word (sRGB 8-bit rgb, slot in the top byte).
pub fn pack_attr(color: [f32; 4], slot: u8) -> u32 {
    let q = |c: f32| (crate::tex::linear_to_srgb(c.clamp(0.0, 1.0)) * 255.0 + 0.5) as u32;
    q(color[0]) | q(color[1]) << 8 | q(color[2]) << 16 | (slot as u32) << 24
}

// ------------------------------------------------------------------ encoding helpers

fn oct_encode(n: [f32; 3]) -> [u8; 2] {
    let l1 = n[0].abs() + n[1].abs() + n[2].abs();
    let (mut x, mut y) = if l1 > 0.0 { (n[0] / l1, n[1] / l1) } else { (0.0, 0.0) };
    if n[2] < 0.0 {
        let (ox, oy) = (x, y);
        x = (1.0 - oy.abs()) * if ox >= 0.0 { 1.0 } else { -1.0 };
        y = (1.0 - ox.abs()) * if oy >= 0.0 { 1.0 } else { -1.0 };
    }
    let q = |v: f32| ((v.clamp(-1.0, 1.0) * 127.0).round() as i8) as u8;
    [q(x), q(y)]
}

/// Octahedral decode of two snorm8 values (same math the shader uses).
pub fn oct_decode(e: [u8; 2]) -> [f32; 3] {
    let x = (e[0] as i8 as f32 / 127.0).max(-1.0);
    let y = (e[1] as i8 as f32 / 127.0).max(-1.0);
    let z = 1.0 - x.abs() - y.abs();
    let t = (-z).max(0.0);
    let x = x + if x >= 0.0 { -t } else { t };
    let y = y + if y >= 0.0 { -t } else { t };
    crate::mesh::normalize_or([x, y, z], [0.0, 0.0, 1.0])
}

fn quant_params(lo: f32, hi: f32) -> (f32, f32) {
    let ext = hi - lo;
    (lo, if ext > 0.0 { ext / 65535.0 } else { 1.0 })
}

fn quantize(v: f32, origin: f32, step: f32) -> u16 {
    ((v - origin) / step).round().clamp(0.0, 65535.0) as u16
}

struct W(Vec<u8>);
impl W {
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn f32(&mut self, v: f32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn align16(&mut self) {
        while !self.0.len().is_multiple_of(16) {
            self.0.push(0);
        }
    }
}

fn bounding_sphere(points: &[[f32; 3]]) -> [f32; 4] {
    let (lo, hi) = crate::mesh::aabb(points);
    let c = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, (lo[2] + hi[2]) * 0.5];
    let r = points.iter().map(|p| crate::mesh::length(crate::mesh::sub(*p, c))).fold(0.0f32, f32::max);
    [c[0], c[1], c[2], r]
}

/// Serializes a built DAG + its source mesh into `.wecl` bytes.
pub fn encode(mesh: &SourceMesh, dag: &ClusterDag) -> Result<Vec<u8>, String> {
    let (lo, hi) = mesh.aabb();
    let pq: [(f32, f32); 3] = [0, 1, 2].map(|k| quant_params(lo[k], hi[k]));
    let has_uv = mesh.has_uvs();
    let (uq0, uq1) = if has_uv {
        let mut ulo = [f32::MAX; 2];
        let mut uhi = [f32::MIN; 2];
        for uv in &mesh.uvs {
            for k in 0..2 {
                ulo[k] = ulo[k].min(uv[k]);
                uhi[k] = uhi[k].max(uv[k]);
            }
        }
        (quant_params(ulo[0], uhi[0]), quant_params(ulo[1], uhi[1]))
    } else {
        ((0.0, 1.0), (0.0, 1.0))
    };

    // Quantize every source vertex once: a vertex shared by clusters of different LODs decodes to
    // bit-identical positions everywhere (no cracks from quantization).
    let qverts: Vec<[u32; 3]> = (0..mesh.positions.len())
        .map(|i| {
            let p = mesh.positions[i];
            let q = [0, 1, 2].map(|k| quantize(p[k], pq[k].0, pq[k].1) as u32);
            let o = oct_encode(mesh.normals[i]);
            let uv = if has_uv {
                [quantize(mesh.uvs[i][0], uq0.0, uq0.1) as u32, quantize(mesh.uvs[i][1], uq1.0, uq1.1) as u32]
            } else {
                [0, 0]
            };
            [q[0] | q[1] << 16, q[2] | (o[0] as u32) << 16 | (o[1] as u32) << 24, uv[0] | uv[1] << 16]
        })
        .collect();

    // v3: slots per cluster when every cluster has one slot (< 64) and there are no colours (no
    // attribute section, 0 bytes per vertex); else an attribute word per vertex.
    let cluster_slot = |c: &crate::dag::DagCluster| -> Option<u8> {
        let idx = dag.cluster_indices(c);
        let s0 = mesh.slots.get(*idx.first()? as usize).copied().unwrap_or(0);
        idx.iter().all(|&v| mesh.slots.get(v as usize).copied().unwrap_or(0) == s0).then_some(s0)
    };
    let per_cluster_slots = mesh.colors.is_empty()
        && mesh.slots.iter().any(|&s| s != 0)
        && dag.clusters.iter().all(|c| cluster_slot(c).is_some_and(|s| s < 64));
    let has_attrs = mesh.has_vertex_attrs() && !per_cluster_slots;
    let qattrs: Vec<u32> = if has_attrs {
        (0..mesh.positions.len())
            .map(|i| pack_attr(mesh.colors.get(i).copied().unwrap_or([1.0; 4]), mesh.slots.get(i).copied().unwrap_or(0)))
            .collect()
    } else {
        vec![]
    };
    let materials_section = (!mesh.materials.is_empty()).then(|| crate::material::encode_section(&mesh.materials, &mesh.texture_names));

    // Order: coarse levels first; groups by (depth desc, build order); clusters follow their groups.
    let mut group_order: Vec<u32> = (0..dag.groups.len() as u32).collect();
    group_order.sort_by_key(|&g| std::cmp::Reverse(dag.groups[g as usize].depth));
    let mut group_new = vec![0u32; dag.groups.len()];
    for (new, &old) in group_order.iter().enumerate() {
        group_new[old as usize] = new as u32;
    }

    let mut clusters = Vec::with_capacity(dag.clusters.len());
    let mut groups = Vec::with_capacity(dag.groups.len());
    let mut vwords: Vec<u32> = Vec::new();
    let mut awords: Vec<u32> = Vec::new();
    let mut ibytes: Vec<u8> = Vec::new();
    for &g in &group_order {
        let grp = &dag.groups[g as usize];
        let first = clusters.len() as u32;
        for ci in grp.first_cluster..grp.first_cluster + grp.cluster_count {
            let c = &dag.clusters[ci as usize];
            if c.level != grp.depth {
                return Err(format!("cluster {ci} level {} != group depth {}", c.level, grp.depth));
            }
            let (verts, local) = meshopt::clod_local_indices(dag.cluster_indices(c));
            if verts.len() > 255 || local.len() / 3 > 255 || c.level > 255 {
                return Err(format!("cluster {ci} exceeds 8-bit limits"));
            }
            let vertex_offset = (vwords.len() / 3) as u32;
            for &v in &verts {
                vwords.extend_from_slice(&qverts[v as usize]);
                if has_attrs {
                    awords.push(qattrs[v as usize]);
                }
            }
            let index_byte_offset = ibytes.len() as u32;
            ibytes.extend_from_slice(&local);
            while !ibytes.len().is_multiple_of(4) {
                ibytes.push(0);
            }
            clusters.push(ClusterRecord {
                index_byte_offset,
                vertex_offset,
                triangle_count: (local.len() / 3) as u8,
                vertex_count: verts.len() as u8,
                level: c.level as u8,
                flags: c.flags | if per_cluster_slots { cluster_slot(c).unwrap_or(0) << CLUSTER_SLOT_SHIFT } else { 0 },
                group: group_new[c.group as usize],
                cull: c.cull,
                lod: c.lod,
                parent: c.parent,
                cone: c.cone,
                refined: if c.refined < 0 { -1 } else { group_new[c.refined as usize] as i32 },
            });
        }
        groups.push(GroupRecord {
            simplified: grp.simplified,
            depth: grp.depth,
            cluster_first: first,
            cluster_count: clusters.len() as u32 - first,
        });
    }

    // Level table (coarse first).
    let mut levels: Vec<LevelEntry> = Vec::new();
    for (gi, g) in groups.iter().enumerate() {
        if levels.last().is_none_or(|l: &LevelEntry| l.level != g.depth) {
            levels.push(LevelEntry {
                level: g.depth,
                cluster_first: g.cluster_first,
                cluster_count: 0,
                group_first: gi as u32,
                group_count: 0,
                vertex_first: clusters.get(g.cluster_first as usize).map_or(0, |c: &ClusterRecord| c.vertex_offset),
                vertex_count: 0,
                index_byte_first: clusters.get(g.cluster_first as usize).map_or(0, |c: &ClusterRecord| c.index_byte_offset),
                index_byte_count: 0,
                triangle_count: 0,
            });
        }
        let l = levels.last_mut().unwrap();
        l.group_count += 1;
        l.cluster_count += g.cluster_count;
        for c in &clusters[g.cluster_first as usize..(g.cluster_first + g.cluster_count) as usize] {
            l.triangle_count += c.triangle_count as u32;
        }
    }
    let total_vertices = (vwords.len() / 3) as u32;
    for i in 0..levels.len() {
        let (next_v, next_i) = match levels.get(i + 1) {
            Some(n) => (n.vertex_first, n.index_byte_first),
            None => (total_vertices, ibytes.len() as u32),
        };
        levels[i].vertex_count = next_v - levels[i].vertex_first;
        levels[i].index_byte_count = next_i - levels[i].index_byte_first;
    }

    // v2/v3 only when needed: meshes without foliage or materials stay byte-identical to v1.
    let v3 = has_attrs || per_cluster_slots || materials_section.is_some();
    let v2 = v3 || dag.impostor.is_some() || clusters.iter().any(|c| c.flags != 0);
    let version = if v3 { VERSION } else if v2 { VERSION_V2 } else { VERSION_V1 };
    let header_bytes = if v2 { HEADER_BYTES_V2 } else { HEADER_BYTES };
    let impostor_section = dag.impostor.as_ref().map(|b| {
        let first = clusters.iter().position(|c| c.flags & crate::foliage::FLAG_IMPOSTOR != 0).unwrap_or(0) as u32;
        let count = clusters.iter().filter(|c| c.flags & crate::foliage::FLAG_IMPOSTOR != 0).count() as u32;
        encode_impostor(&ImpostorInfo {
            layout: b.layout.clone(),
            cluster_first: first,
            cluster_count: count,
            albedo_name: b.albedo_name.clone(),
            normal_name: b.normal_name.clone(),
            card: dag.card.clone(),
        })
    });

    // Layout.
    let align = |x: usize| x.div_ceil(16) * 16;
    let levels_offset = header_bytes;
    let clusters_offset = align(levels_offset + levels.len() * LEVEL_BYTES);
    let groups_offset = align(clusters_offset + clusters.len() * CLUSTER_BYTES);
    let vertices_offset = align(groups_offset + groups.len() * GROUP_BYTES);
    let indices_offset = align(vertices_offset + vwords.len() * 4);
    let impostor_offset = align(indices_offset + ibytes.len());
    let impostor_len = impostor_section.as_ref().map_or(0, Vec::len);
    let attrs_offset = align(impostor_offset + impostor_len);
    let materials_offset = align(attrs_offset + awords.len() * 4);
    let materials_len = materials_section.as_ref().map_or(0, Vec::len);
    let file_bytes = align(materials_offset + materials_len);
    if file_bytes > u32::MAX as usize {
        return Err("mesh too large for .wecl v1 (4 GiB); split it".into());
    }

    let mut w = W(Vec::with_capacity(file_bytes));
    w.0.extend_from_slice(&MAGIC);
    w.u32(version);
    let mut flags = if has_uv { FLAG_HAS_UV } else { 0 };
    if has_attrs {
        flags |= if mesh.colors.is_empty() { 0 } else { FLAG_HAS_COLOR };
        flags |= if mesh.slots.iter().any(|&s| s != 0) { FLAG_HAS_SLOTS } else { 0 };
    }
    if materials_section.is_some() {
        flags |= FLAG_HAS_MATERIALS;
    }
    if per_cluster_slots {
        flags |= FLAG_CLUSTER_SLOTS;
    }
    w.u32(flags);
    w.u32(header_bytes as u32);
    w.u32(mesh.triangle_count() as u32);
    w.u32(dag.source_vertices);
    w.u32(levels.len() as u32);
    w.u32(clusters.len() as u32);
    w.u32(groups.len() as u32);
    w.u32(total_vertices);
    w.u32(ibytes.len() as u32);
    w.u32(dag.options.max_triangles as u32);
    for q in &pq {
        w.f32(q.0);
    }
    for q in &pq {
        w.f32(q.1);
    }
    w.f32(uq0.0);
    w.f32(uq1.0);
    w.f32(uq0.1);
    w.f32(uq1.1);
    for v in bounding_sphere(&mesh.positions) {
        w.f32(v);
    }
    for v in [levels_offset, clusters_offset, groups_offset, vertices_offset, indices_offset, file_bytes] {
        w.u32(v as u32);
    }
    assert_eq!(w.0.len(), HEADER_BYTES);
    if v2 {
        let (io, il) = if impostor_section.is_some() { (impostor_offset as u32, impostor_len as u32) } else { (0, 0) };
        let ao = if has_attrs { attrs_offset as u32 } else { 0 };
        let (mo, ml) = if materials_section.is_some() { (materials_offset as u32, materials_len as u32) } else { (0, 0) };
        for v in [io, il, dag.foliage_triangles, ao, mo, ml, 0, 0] {
            w.u32(v);
        }
        assert_eq!(w.0.len(), HEADER_BYTES_V2);
    }

    for l in &levels {
        for v in [
            l.level, l.cluster_first, l.cluster_count, l.group_first, l.group_count, l.vertex_first,
            l.vertex_count, l.index_byte_first, l.index_byte_count, l.triangle_count, 0, 0,
        ] {
            w.u32(v);
        }
    }
    w.align16();
    for c in &clusters {
        w.u32(c.index_byte_offset);
        w.u32(c.vertex_offset);
        w.u32(c.triangle_count as u32 | (c.vertex_count as u32) << 8 | (c.level as u32) << 16 | (c.flags as u32) << 24);
        w.u32(c.group);
        for v in c.cull {
            w.f32(v);
        }
        for v in c.lod.center {
            w.f32(v);
        }
        w.f32(c.lod.radius);
        w.f32(c.lod.error);
        w.f32(c.parent.error);
        for v in c.parent.center {
            w.f32(v);
        }
        w.f32(c.parent.radius);
        w.u32(u32::from_le_bytes(c.cone.map(|b| b as u8)));
        w.u32(c.refined as u32);
    }
    w.align16();
    for g in &groups {
        for v in g.simplified.center {
            w.f32(v);
        }
        w.f32(g.simplified.radius);
        w.f32(g.simplified.error);
        w.u32(g.depth);
        w.u32(g.cluster_first);
        w.u32(g.cluster_count);
    }
    w.align16();
    for v in &vwords {
        w.u32(*v);
    }
    w.align16();
    w.0.extend_from_slice(&ibytes);
    w.align16();
    if let Some(sec) = &impostor_section {
        debug_assert_eq!(w.0.len(), impostor_offset);
        w.0.extend_from_slice(sec);
        w.align16();
    }
    if has_attrs {
        debug_assert_eq!(w.0.len(), attrs_offset);
        for v in &awords {
            w.u32(*v);
        }
        w.align16();
    }
    if let Some(sec) = &materials_section {
        debug_assert_eq!(w.0.len(), materials_offset);
        w.0.extend_from_slice(sec);
        w.align16();
    }
    debug_assert_eq!(w.0.len(), file_bytes);
    Ok(w.0)
}

fn put_str(w: &mut W, s: &str) {
    w.u32(s.len() as u32);
    w.0.extend_from_slice(s.as_bytes());
    while !w.0.len().is_multiple_of(4) {
        w.0.push(0);
    }
}

fn encode_impostor(info: &ImpostorInfo) -> Vec<u8> {
    let mut w = W(Vec::new());
    let l = &info.layout;
    for v in [l.kind, l.grid, l.tile, l.atlas_size(), l.atlas_size(), info.cluster_first, info.cluster_count, 0] {
        w.u32(v);
    }
    for v in [l.centre[0], l.centre[1], l.centre[2], l.radius] {
        w.f32(v);
    }
    let c = info.card.clone().unwrap_or_default();
    w.f32(c.error);
    w.f32(c.px_limit);
    w.u32(c.outline.len() as u32);
    w.u32(c.slot);
    debug_assert_eq!(w.0.len(), IMPOSTOR_HEAD_BYTES);
    put_str(&mut w, &info.albedo_name);
    put_str(&mut w, &info.normal_name);
    if info.card.is_some() {
        for v in [c.roughness, c.metallic, c.reflectance, c.reach, c.emissive[0], c.emissive[1], c.emissive[2]] {
            w.f32(v);
        }
        for v in &c.outline {
            w.u32(*v);
        }
    }
    w.0
}

/// The file with its impostor atlas names replaced (e.g. PNG → `.wetex`, decision 0026). The new impostor section
/// is appended at the end (16-aligned) and the header points at it; the old one stays as unused bytes, so every
/// other section keeps its offset. Only for unsplit files (no stream section).
pub fn set_impostor_names(bytes: &[u8], albedo: &str, normal: &str) -> Result<Vec<u8>, String> {
    let f = WeclFile::parse(bytes)?;
    let info = f.impostor.as_ref().ok_or("file has no impostor section")?;
    if f.header.stream_offset != 0 {
        return Err("a streaming base (split by `we build`): rename the atlases in the source .wecl".into());
    }
    let mut n = info.clone();
    n.albedo_name = albedo.to_string();
    n.normal_name = normal.to_string();
    let sec = encode_impostor(&n);
    let mut out = bytes[..f.header.file_bytes as usize].to_vec();
    out.resize(out.len().next_multiple_of(16), 0);
    let at = out.len() as u32;
    out.extend_from_slice(&sec);
    out.resize(out.len().next_multiple_of(16), 0);
    let len = out.len() as u32;
    out[124..128].copy_from_slice(&len.to_le_bytes()); // file_bytes (word 31)
    out[128..132].copy_from_slice(&at.to_le_bytes()); // impostor_offset (word 32)
    out[132..136].copy_from_slice(&(sec.len() as u32).to_le_bytes()); // impostor_bytes (word 33)
    let g = WeclFile::parse(&out)?;
    if g.impostor.as_ref() != Some(&n) {
        return Err("impostor rename did not round-trip".into());
    }
    Ok(out)
}

fn decode_impostor(bytes: &[u8]) -> Result<ImpostorInfo, String> {
    let mut r = R(bytes, 0);
    let (kind, grid, tile, aw, ah, cluster_first, cluster_count, _) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?, r.u32()?, r.u32()?, r.u32()?, r.u32()?);
    let centre = r.f3()?;
    let radius = r.f32()?;
    let (error, px_limit, words, slot) = (r.f32()?, r.f32()?, r.u32()?, r.u32()?);
    let whole = kind == KIND_MODEL_CARD;
    if whole && words as usize != (grid * grid) as usize * OUTLINE_WORDS {
        return Err(format!("card outline: {words} words for a {grid}x{grid} grid"));
    }
    if (kind != crate::impostor::KIND_HEMI_OCTAHEDRAL && !whole) || aw != grid * tile || ah != aw {
        return Err(format!("unsupported impostor (kind {kind}, grid {grid}, tile {tile}, atlas {aw}x{ah})"));
    }
    let get_str = |r: &mut R| -> Result<String, String> {
        let len = r.u32()? as usize;
        let b = r.0.get(r.1..r.1 + len).ok_or("truncated impostor name")?;
        r.1 += len.div_ceil(4) * 4;
        String::from_utf8(b.to_vec()).map_err(|_| "impostor name is not UTF-8".to_string())
    };
    let albedo_name = get_str(&mut r)?;
    let normal_name = get_str(&mut r)?;
    let layout = ImpostorLayout { kind, grid, tile, centre, radius };
    let card = if whole {
        let (roughness, metallic, reflectance, reach, emissive) = (r.f32()?, r.f32()?, r.f32()?, r.f32()?, r.f3()?);
        let outline = (0..words).map(|_| r.u32()).collect::<Result<_, _>>()?;
        Some(CardInfo { error, px_limit, slot, roughness, metallic, reflectance, reach, emissive, outline })
    } else {
        None
    };
    Ok(ImpostorInfo { layout, cluster_first, cluster_count, albedo_name, normal_name, card })
}

// ------------------------------------------------------------------ decoding

struct R<'a>(&'a [u8], usize);
impl R<'_> {
    fn u32(&mut self) -> Result<u32, String> {
        let b = self.0.get(self.1..self.1 + 4).ok_or("truncated .wecl")?;
        self.1 += 4;
        Ok(u32::from_le_bytes(b.try_into().unwrap()))
    }
    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_bits(self.u32()?))
    }
    fn f3(&mut self) -> Result<[f32; 3], String> {
        Ok([self.f32()?, self.f32()?, self.f32()?])
    }
}

impl WeclFile {
    pub fn parse(bytes: &[u8]) -> Result<WeclFile, String> {
        if bytes.len() < HEADER_BYTES || bytes[0..4] != MAGIC {
            return Err("not a .wecl file (bad magic)".into());
        }
        let mut r = R(bytes, 4);
        let version = r.u32()?;
        if !(VERSION_V1..=VERSION).contains(&version) {
            return Err(format!(".wecl version {version} unsupported (expected {VERSION_V1}..={VERSION})"));
        }
        let flags = r.u32()?;
        let header_bytes = r.u32()?;
        let expect = if version == VERSION_V1 { HEADER_BYTES } else { HEADER_BYTES_V2 };
        if header_bytes as usize != expect || bytes.len() < expect {
            return Err("bad header size".into());
        }
        let mut h = Header {
            version,
            flags,
            header_bytes,
            source_triangles: r.u32()?,
            source_vertices: r.u32()?,
            level_count: r.u32()?,
            cluster_count: r.u32()?,
            group_count: r.u32()?,
            vertex_count: r.u32()?,
            index_bytes: r.u32()?,
            max_cluster_triangles: r.u32()?,
            pos_origin: r.f3()?,
            pos_step: r.f3()?,
            uv_origin: [0.0; 2],
            uv_step: [0.0; 2],
            bounds: [0.0; 4],
            levels_offset: 0,
            clusters_offset: 0,
            groups_offset: 0,
            vertices_offset: 0,
            indices_offset: 0,
            file_bytes: 0,
            impostor_offset: 0,
            impostor_bytes: 0,
            foliage_triangles: 0,
            attrs_offset: 0,
            materials_offset: 0,
            materials_bytes: 0,
            stream_offset: 0,
        };
        h.uv_origin = [r.f32()?, r.f32()?];
        h.uv_step = [r.f32()?, r.f32()?];
        h.bounds = [r.f32()?, r.f32()?, r.f32()?, r.f32()?];
        h.levels_offset = r.u32()?;
        h.clusters_offset = r.u32()?;
        h.groups_offset = r.u32()?;
        h.vertices_offset = r.u32()?;
        h.indices_offset = r.u32()?;
        h.file_bytes = r.u32()?;
        if version >= 2 {
            h.impostor_offset = r.u32()?;
            h.impostor_bytes = r.u32()?;
            h.foliage_triangles = r.u32()?;
        }
        if version >= 3 {
            h.attrs_offset = r.u32()?;
            h.materials_offset = r.u32()?;
            h.materials_bytes = r.u32()?;
        }
        if version >= 2 && bytes.len() >= HEADER_BYTES_V2 {
            h.stream_offset = u32::from_le_bytes([bytes[152], bytes[153], bytes[154], bytes[155]]);
        }
        if (h.file_bytes as usize) > bytes.len() {
            return Err(format!("truncated .wecl: header says {} bytes, got {}", h.file_bytes, bytes.len()));
        }

        let mut r = R(bytes, h.levels_offset as usize);
        let mut levels = Vec::with_capacity(h.level_count as usize);
        for _ in 0..h.level_count {
            let mut l = [0u32; 12];
            for v in &mut l {
                *v = r.u32()?;
            }
            levels.push(LevelEntry {
                level: l[0],
                cluster_first: l[1],
                cluster_count: l[2],
                group_first: l[3],
                group_count: l[4],
                vertex_first: l[5],
                vertex_count: l[6],
                index_byte_first: l[7],
                index_byte_count: l[8],
                triangle_count: l[9],
            });
        }

        let mut r = R(bytes, h.clusters_offset as usize);
        let mut clusters = Vec::with_capacity(h.cluster_count as usize);
        for _ in 0..h.cluster_count {
            let index_byte_offset = r.u32()?;
            let vertex_offset = r.u32()?;
            let packed = r.u32()?;
            let group = r.u32()?;
            let cull = [r.f32()?, r.f32()?, r.f32()?, r.f32()?];
            let lc = r.f3()?;
            let lr = r.f32()?;
            let le = r.f32()?;
            let pe = r.f32()?;
            let pc = r.f3()?;
            let pr = r.f32()?;
            let cone = r.u32()?.to_le_bytes().map(|b| b as i8);
            let refined = r.u32()? as i32;
            clusters.push(ClusterRecord {
                index_byte_offset,
                vertex_offset,
                triangle_count: packed as u8,
                vertex_count: (packed >> 8) as u8,
                level: (packed >> 16) as u8,
                flags: if version >= 2 { (packed >> 24) as u8 } else { 0 },
                group,
                cull,
                lod: LodBounds { center: lc, radius: lr, error: le },
                parent: LodBounds { center: pc, radius: pr, error: pe },
                cone,
                refined,
            });
        }

        let mut r = R(bytes, h.groups_offset as usize);
        let mut groups = Vec::with_capacity(h.group_count as usize);
        for _ in 0..h.group_count {
            let c = r.f3()?;
            let rad = r.f32()?;
            let e = r.f32()?;
            groups.push(GroupRecord {
                simplified: LodBounds { center: c, radius: rad, error: e },
                depth: r.u32()?,
                cluster_first: r.u32()?,
                cluster_count: r.u32()?,
            });
        }

        let vo = h.vertices_offset as usize;
        let vend = vo + h.vertex_count as usize * VERTEX_BYTES;
        let vertex_words = bytes
            .get(vo..vend)
            .ok_or("truncated vertex section")?
            .chunks_exact(4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            .collect();
        let io = h.indices_offset as usize;
        let index_bytes = bytes.get(io..io + h.index_bytes as usize).ok_or("truncated index section")?.to_vec();

        let impostor = if h.impostor_offset != 0 {
            let s = bytes
                .get(h.impostor_offset as usize..(h.impostor_offset + h.impostor_bytes) as usize)
                .ok_or("truncated impostor section")?;
            Some(decode_impostor(s)?)
        } else {
            None
        };
        let attr_words = if h.attrs_offset != 0 {
            let ao = h.attrs_offset as usize;
            bytes
                .get(ao..ao + h.vertex_count as usize * 4)
                .ok_or("truncated attribute section")?
                .chunks_exact(4)
                .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
                .collect()
        } else {
            vec![]
        };
        let materials = if h.materials_offset != 0 {
            let s = bytes
                .get(h.materials_offset as usize..(h.materials_offset + h.materials_bytes) as usize)
                .ok_or("truncated material section")?;
            Some(crate::material::decode_section(s)?)
        } else {
            None
        };
        let f = WeclFile { header: h, levels, clusters, groups, vertex_words, index_bytes, impostor, attr_words, materials };
        f.validate()?;
        Ok(f)
    }

    /// Structural checks (ranges inside sections, local indices < vertex count).
    pub fn validate(&self) -> Result<(), String> {
        let nv = self.header.vertex_count as usize;
        for (i, c) in self.clusters.iter().enumerate() {
            let vend = c.vertex_offset as usize + c.vertex_count as usize;
            let iend = c.index_byte_offset as usize + c.triangle_count as usize * 3;
            if vend > nv || iend > self.index_bytes.len() || c.group as usize >= self.groups.len() {
                return Err(format!("cluster {i}: range out of bounds"));
            }
            if c.refined >= self.groups.len() as i32 && self.header.stream_offset == 0 {
                return Err(format!("cluster {i}: bad refined group"));
            }
            let local = &self.index_bytes[c.index_byte_offset as usize..iend];
            if local.iter().any(|&b| b >= c.vertex_count) {
                return Err(format!("cluster {i}: local index ≥ vertex count"));
            }
        }
        Ok(())
    }

    /// Source triangles that are foliage cards (v2), 0 for v1 files.
    pub fn foliage_triangles(&self) -> u32 {
        self.header.foliage_triangles
    }

    pub fn has_uv(&self) -> bool {
        self.header.flags & FLAG_HAS_UV != 0
    }

    /// Decodes vertex `i` of the vertex section (same math the shader uses).
    pub fn vertex(&self, i: usize) -> Vertex {
        let w = &self.vertex_words[i * 3..i * 3 + 3];
        let h = &self.header;
        let q = [w[0] & 0xffff, w[0] >> 16, w[1] & 0xffff];
        let position = [0, 1, 2].map(|k| h.pos_origin[k] + q[k] as f32 * h.pos_step[k]);
        let normal = oct_decode([(w[1] >> 16) as u8, (w[1] >> 24) as u8]);
        let uv = [h.uv_origin[0] + (w[2] & 0xffff) as f32 * h.uv_step[0], h.uv_origin[1] + (w[2] >> 16) as f32 * h.uv_step[1]];
        let a = self.attr_words.get(i).copied().unwrap_or(0x00ff_ffff);
        let color = [0, 8, 16].map(|s| crate::tex::srgb_to_linear(((a >> s) & 0xff) as f32 / 255.0));
        Vertex { position, normal, uv, color, slot: (a >> 24) as u8 }
    }

    /// Quantized position words of vertex `i` (for exact crack tests).
    pub fn vertex_qpos(&self, i: usize) -> [u16; 3] {
        let w = &self.vertex_words[i * 3..i * 3 + 3];
        [w[0] as u16, (w[0] >> 16) as u16, w[1] as u16]
    }

    /// Local triangle `t` of cluster `c` as vertex-section indices.
    pub fn triangle(&self, c: &ClusterRecord, t: usize) -> [u32; 3] {
        let b = c.index_byte_offset as usize + t * 3;
        [0, 1, 2].map(|k| c.vertex_offset + self.index_bytes[b + k] as u32)
    }

    pub fn total_triangles(&self) -> u64 {
        self.clusters.iter().map(|c| c.triangle_count as u64).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oct_roundtrip_error_is_small() {
        let mut worst = 1.0f32;
        let mut rng = crate::procgen::Rng::new(3);
        for _ in 0..20000 {
            let n = crate::mesh::normalize_or([rng.range(-1.0, 1.0), rng.range(-1.0, 1.0), rng.range(-1.0, 1.0)], [0.0, 0.0, 1.0]);
            let d = oct_decode(oct_encode(n));
            worst = worst.min(crate::mesh::dot(n, d));
        }
        // 8-bit octahedral: worst angular error ≈ 1.1 degrees.
        assert!(worst.acos().to_degrees() < 1.5, "worst error {} deg", worst.acos().to_degrees());
    }
}
