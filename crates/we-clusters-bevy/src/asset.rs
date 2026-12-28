//! `.wecl` as a Bevy asset: the file bytes are kept as-is (they are uploaded to storage buffers
//! unchanged, see docs/formats/wecl.md); only the header, level table, impostor and material sections
//! are parsed on the CPU.

use bevy::asset::{AssetLoader, LoadContext, io::Reader};
use bevy::prelude::*;
use std::sync::Arc;

pub const WECL_MAGIC: u32 = u32::from_le_bytes(*b"WECL");
/// Versions read: 1 (128-byte header), 2 (160-byte header: foliage flags + impostor section) and
/// 3 (v2 + vertex attribute section: colour + material slot, and a material section).
pub const WECL_VERSIONS: [u32; 3] = [1, 2, 3];
/// Header flags.
pub const FLAG_HAS_UV: u32 = 1;
pub const FLAG_HAS_COLOR: u32 = 2;
pub const FLAG_HAS_SLOTS: u32 = 4;
pub const FLAG_HAS_MATERIALS: u32 = 8;
/// Slots stored per cluster (bits 2..7 of the cluster flags byte), no attribute section.
pub const FLAG_CLUSTER_SLOTS: u32 = 16;
/// Material slot flags (v3).
pub const SLOT_FLAG_DOUBLE_SIDED: u32 = 1;
pub const SLOT_FLAG_TRIPLANAR: u32 = 2;
pub const HEADER_BYTES: usize = 128;
pub const HEADER_BYTES_V2: usize = 160;
/// Cluster flags (byte 3 of word 2, v2).
pub const CLUSTER_FLAG_FOLIAGE: u32 = 1;
pub const CLUSTER_FLAG_IMPOSTOR: u32 = 2;
pub const CLUSTER_WORDS: usize = 20;
pub const LEVEL_WORDS: usize = 12;

/// Parsed header of a `.wecl` file (all fields from the 32-word header).
#[derive(Clone, Debug, Default)]
pub struct WeclHeader {
    pub version: u32,
    pub flags: u32,
    pub source_triangles: u32,
    pub source_vertices: u32,
    pub level_count: u32,
    pub cluster_count: u32,
    pub group_count: u32,
    pub vertex_count: u32,
    pub index_bytes: u32,
    pub max_cluster_triangles: u32,
    pub pos_origin: Vec3,
    pub pos_step: Vec3,
    pub uv_origin: Vec2,
    pub uv_step: Vec2,
    /// Bounding sphere of the whole mesh (mesh space): center, radius.
    pub bounds: Vec4,
    pub levels_offset: u32,
    pub clusters_offset: u32,
    pub groups_offset: u32,
    pub vertices_offset: u32,
    pub indices_offset: u32,
    pub file_bytes: u32,
    /// v2: impostor section (0 = none) and source triangles classified as foliage cards.
    pub impostor_offset: u32,
    pub impostor_bytes: u32,
    pub foliage_triangles: u32,
    /// v3: vertex attribute section (one word per vertex: sRGB colour rgb | slot << 24), 0 = none.
    pub attrs_offset: u32,
    /// v3: material section, 0 = none.
    pub materials_offset: u32,
    pub materials_bytes: u32,
}

/// One material slot of a `.wecl` v3 (glTF metallic-roughness factors, linear).
#[derive(Clone, Debug, PartialEq)]
pub struct WeclSlot {
    pub base_color: Vec4,
    pub emissive: Vec3,
    /// 0 = opaque, > 0 = alpha mask cutoff.
    pub alpha_cutoff: f32,
    pub roughness: f32,
    pub metallic: f32,
    pub reflectance: f32,
    pub normal_scale: f32,
    pub occlusion_strength: f32,
    pub uv_scale: f32,
    pub flags: u32,
}

/// `.wecl` v3 material section: slots + `.wetex` texture arrays (relative to the file; layer = slot).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WeclMaterials {
    pub slots: Vec<WeclSlot>,
    /// base colour, normal, ORM, emissive (empty = none)
    pub textures: [String; 4],
}

/// `.wecl` v2 impostor section (hemi-octahedral billboard atlas, docs/formats/wecl.md).
#[derive(Clone, Debug, Default)]
pub struct WeclImpostor {
    pub kind: u32,
    /// Frames per atlas side (`grid²` view directions) and texels per frame side.
    pub grid: u32,
    pub tile: u32,
    pub atlas_width: u32,
    pub atlas_height: u32,
    pub cluster_first: u32,
    pub cluster_count: u32,
    /// Canopy sphere (mesh space): frames cover `[-radius, radius]²` around `centre`.
    pub centre: Vec3,
    pub radius: f32,
    /// PNG paths relative to the `.wecl` file: rgba = (1, 1, 1, coverage) and (normal * 0.5 + 0.5, depth).
    pub albedo_name: String,
    pub normal_name: String,
    /// Kind 2 (decision 0039): the pictures show the whole model in its own colours.
    pub card: Option<WeclCard>,
}

/// The far picture of a whole model: when it replaces the mesh, its average surface and its outline.
#[derive(Clone, Debug, Default)]
pub struct WeclCard {
    /// Mesh units; projected like a cluster error against the LOD threshold, at most `px_limit` pixels (0 = no limit).
    pub error: f32,
    pub px_limit: f32,
    pub roughness: f32,
    pub metallic: f32,
    pub reflectance: f32,
    /// The card stands this far in front of the centre (mesh units, towards the viewer).
    pub reach: f32,
    pub emissive: Vec3,
    /// 5 words per frame: bytes `top, bottom, left[9], right[9]` in 1/255 of the frame side.
    pub outline: Vec<u32>,
}

/// One LOD level (coarse → fine order in the file).
#[derive(Clone, Copy, Debug, Default)]
pub struct WeclLevel {
    pub level: u32,
    pub cluster_first: u32,
    pub cluster_count: u32,
    pub vertex_first: u32,
    pub vertex_count: u32,
    pub triangle_count: u32,
}

/// A loaded `.wecl` file. `bytes` is shared with the render world (no copy on extraction).
///
/// A streaming base (`we build`, ADR 0025) holds only the coarsest levels plus the full level table
/// ([`WeclAsset::stream`]); the streamer (`crate::stream`) merges finer pages into it with [`WeclAsset::grow`]
/// and drops them again with [`WeclAsset::shrink`]. `header` and `levels` always describe what is resident.
#[derive(Asset, TypePath, Clone, Debug)]
pub struct WeclAsset {
    pub header: WeclHeader,
    pub levels: Vec<WeclLevel>,
    /// v2 impostor section, if any.
    pub impostor: Option<WeclImpostor>,
    /// v3 material section, if any.
    pub materials: Option<WeclMaterials>,
    /// Material slot of the impostor clusters (that of the foliage cards; 0 without slots).
    pub impostor_slot: u32,
    pub bytes: Arc<[u8]>,
    /// Streaming base: the full level table (coarse → fine) and how many levels the base file holds.
    pub stream: Option<Arc<crate::wecl_layout::StreamInfo>>,
}

/// One streaming page of a `.wecl` (`<stem>.L<level>.weclp`, written by `we build`): the clusters, groups,
/// vertices, indices and attributes of one level. Merged into its [`WeclAsset`] by the streamer, then dropped.
#[derive(Asset, TypePath, Clone, Debug)]
pub struct WeclPage {
    pub bytes: Arc<[u8]>,
}

#[derive(Default, TypePath)]
pub struct WeclPageLoader;

impl AssetLoader for WeclPageLoader {
    type Asset = WeclPage;
    type Settings = ();
    type Error = WeclError;

    async fn load(&self, reader: &mut dyn Reader, _settings: &(), _ctx: &mut LoadContext<'_>) -> Result<WeclPage, WeclError> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await.map_err(|e| WeclError(format!("read: {e}")))?;
        if bytes.len() < crate::wecl_layout::PAGE_HEADER_BYTES || word(&bytes, 0) != crate::wecl_layout::PAGE_MAGIC {
            return Err(WeclError("not a .weclp page".into()));
        }
        Ok(WeclPage { bytes: bytes.into() })
    }

    fn extensions(&self) -> &[&str] {
        &["weclp"]
    }
}

/// A terrain height grid (`<stem>.wehf` next to the terrain's `.wecl`, written by `we-cluster`; decision 0026):
/// what the facade's `Heightfield` is built from, so the terrain mesh itself can stream.
#[derive(Asset, TypePath, Clone, Debug)]
pub struct WeclHeights(pub crate::heightgrid::HeightGrid);

#[derive(Default, TypePath)]
pub struct WeclHeightsLoader;

impl AssetLoader for WeclHeightsLoader {
    type Asset = WeclHeights;
    type Settings = ();
    type Error = WeclError;

    async fn load(&self, reader: &mut dyn Reader, _settings: &(), _ctx: &mut LoadContext<'_>) -> Result<WeclHeights, WeclError> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await.map_err(|e| WeclError(format!("read: {e}")))?;
        crate::heightgrid::HeightGrid::decode(&bytes).map(WeclHeights).map_err(WeclError)
    }

    fn extensions(&self) -> &[&str] {
        &["wehf"]
    }
}

#[derive(Debug)]
pub struct WeclError(pub String);
impl core::fmt::Display for WeclError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "wecl: {}", self.0)
    }
}
impl std::error::Error for WeclError {}

fn word(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i * 4], b[i * 4 + 1], b[i * 4 + 2], b[i * 4 + 3]])
}
fn fword(b: &[u8], i: usize) -> f32 {
    f32::from_bits(word(b, i))
}

impl WeclAsset {
    /// Validates the header and section layout; keeps the bytes as they are.
    pub fn parse(bytes: Vec<u8>) -> Result<WeclAsset, WeclError> {
        let b = &bytes[..];
        if b.len() < HEADER_BYTES {
            return Err(WeclError(format!("file too small ({} bytes)", b.len())));
        }
        if word(b, 0) != WECL_MAGIC {
            return Err(WeclError("bad magic (not a .wecl file)".into()));
        }
        let version = word(b, 1);
        if !WECL_VERSIONS.contains(&version) {
            return Err(WeclError(format!("unsupported .wecl version {version} (this runtime reads 1 and 2)")));
        }
        let header_bytes = if version >= 2 { HEADER_BYTES_V2 } else { HEADER_BYTES };
        if word(b, 3) as usize != header_bytes || b.len() < header_bytes {
            return Err(WeclError(format!("v{version}: header_bytes {} != {header_bytes}", word(b, 3))));
        }
        let v2 = |i: usize| if version >= 2 { word(b, i) } else { 0 };
        let v3 = |i: usize| if version >= 3 { word(b, i) } else { 0 };
        let h = WeclHeader {
            version,
            flags: word(b, 2),
            source_triangles: word(b, 4),
            source_vertices: word(b, 5),
            level_count: word(b, 6),
            cluster_count: word(b, 7),
            group_count: word(b, 8),
            vertex_count: word(b, 9),
            index_bytes: word(b, 10),
            max_cluster_triangles: word(b, 11),
            pos_origin: Vec3::new(fword(b, 12), fword(b, 13), fword(b, 14)),
            pos_step: Vec3::new(fword(b, 15), fword(b, 16), fword(b, 17)),
            uv_origin: Vec2::new(fword(b, 18), fword(b, 19)),
            uv_step: Vec2::new(fword(b, 20), fword(b, 21)),
            bounds: Vec4::new(fword(b, 22), fword(b, 23), fword(b, 24), fword(b, 25)),
            levels_offset: word(b, 26),
            clusters_offset: word(b, 27),
            groups_offset: word(b, 28),
            vertices_offset: word(b, 29),
            indices_offset: word(b, 30),
            file_bytes: word(b, 31),
            impostor_offset: v2(32),
            impostor_bytes: v2(33),
            foliage_triangles: v2(34),
            attrs_offset: v3(35),
            materials_offset: v3(36),
            materials_bytes: v3(37),
        };
        let end = |off: u32, n: u64| off as u64 + n;
        let checks = [
            ("levels", end(h.levels_offset, h.level_count as u64 * 48)),
            ("clusters", end(h.clusters_offset, h.cluster_count as u64 * 80)),
            ("groups", end(h.groups_offset, h.group_count as u64 * 32)),
            ("vertices", end(h.vertices_offset, h.vertex_count as u64 * 12)),
            ("indices", end(h.indices_offset, h.index_bytes as u64)),
            ("impostor", end(h.impostor_offset, h.impostor_bytes as u64)),
            ("attributes", end(h.attrs_offset, if h.attrs_offset != 0 { h.vertex_count as u64 * 4 } else { 0 })),
            ("materials", end(h.materials_offset, h.materials_bytes as u64)),
        ];
        for (name, e) in checks {
            if e > b.len() as u64 {
                return Err(WeclError(format!("section {name} ends at {e} > file {}", b.len())));
            }
        }
        if h.clusters_offset % 16 != 0 || h.vertices_offset % 16 != 0 || h.indices_offset % 16 != 0 || h.attrs_offset % 16 != 0 {
            return Err(WeclError("sections not 16-byte aligned".into()));
        }
        if h.max_cluster_triangles == 0 || h.max_cluster_triangles > 255 {
            return Err(WeclError(format!("bad max_cluster_triangles {}", h.max_cluster_triangles)));
        }
        let levels = (0..h.level_count as usize)
            .map(|l| {
                let o = h.levels_offset as usize / 4 + l * LEVEL_WORDS;
                WeclLevel {
                    level: word(b, o),
                    cluster_first: word(b, o + 1),
                    cluster_count: word(b, o + 2),
                    vertex_first: word(b, o + 5),
                    vertex_count: word(b, o + 6),
                    triangle_count: word(b, o + 9),
                }
            })
            .collect();
        let impostor = if h.impostor_offset != 0 && h.impostor_bytes >= 64 {
            Some(parse_impostor(&b[h.impostor_offset as usize..(h.impostor_offset + h.impostor_bytes) as usize])?)
        } else {
            None
        };
        let materials = if h.materials_offset != 0 && h.materials_bytes >= 16 {
            Some(parse_materials(&b[h.materials_offset as usize..(h.materials_offset + h.materials_bytes) as usize])?)
        } else {
            None
        };
        // Impostor slot: from the impostor cluster (flags bits 2..7) or its first vertex's attribute word.
        let mut impostor_slot = 0;
        if impostor.as_ref().is_some_and(|i| i.card.is_some()) {
            impostor_slot = word(b, h.impostor_offset as usize / 4 + 15);
        } else if let Some(imp) = &impostor
            && imp.cluster_first < h.cluster_count
        {
            let cw = h.clusters_offset as usize / 4 + imp.cluster_first as usize * CLUSTER_WORDS;
            impostor_slot = (word(b, cw + 2) >> 26) & 63;
            let vo = word(b, cw + 1);
            if h.attrs_offset != 0 && vo < h.vertex_count {
                impostor_slot = word(b, h.attrs_offset as usize / 4 + vo as usize) >> 24;
            }
        }
        let stream = crate::wecl_layout::sections(b)
            .and_then(|s| crate::wecl_layout::stream_info(b, &s))
            .map_err(WeclError)?
            .filter(|i| i.levels.len() >= h.level_count as usize)
            .map(Arc::new);
        Ok(WeclAsset { header: h, levels, impostor, materials, impostor_slot, bytes: bytes.into(), stream })
    }

    /// Resident levels (coarse → fine) and all levels of the full mesh.
    pub fn resident_levels(&self) -> usize {
        self.levels.len()
    }
    pub fn full_levels(&self) -> usize {
        self.stream.as_ref().map_or(self.levels.len(), |s| s.levels.len())
    }
    /// Every level resident (always true for a file that is not a streaming base).
    pub fn is_complete(&self) -> bool {
        self.resident_levels() >= self.full_levels()
    }
    /// Levels the base file holds (never evicted).
    pub fn base_levels(&self) -> usize {
        self.stream.as_ref().map_or(self.levels.len(), |s| s.base_levels as usize)
    }
    /// Level number of the finest resident level (0 = source geometry): the selection shader treats its
    /// clusters as leaves (docs/formats/wecl.md, streaming rule).
    pub fn finest_level(&self) -> u32 {
        self.levels.last().map_or(0, |l| l.level)
    }
    /// GPU bytes of the resident data (clusters, vertices, attributes, indices).
    pub fn gpu_bytes(&self) -> u64 {
        let h = &self.header;
        h.cluster_count as u64 * 80 + h.vertex_count as u64 * if h.attrs_offset != 0 { 16 } else { 12 } + h.index_bytes as u64
    }
    /// GPU bytes once every level is resident.
    pub fn full_gpu_bytes(&self) -> u64 {
        match &self.stream {
            Some(s) => s.resident_bytes(s.levels.len(), self.header.attrs_offset != 0),
            None => self.gpu_bytes(),
        }
    }
    /// Bytes of the next finer level's page (None when complete).
    pub fn next_page_bytes(&self) -> Option<u64> {
        let s = self.stream.as_ref()?;
        (self.levels.len() < s.levels.len()).then(|| s.page_bytes(self.levels.len(), self.header.attrs_offset != 0))
    }
    /// Level number of the next finer level (its page file is `<stem>.L<n>.weclp`).
    pub fn next_level_number(&self) -> Option<u32> {
        let s = self.stream.as_ref()?;
        s.levels.get(self.levels.len()).map(|l| l[0])
    }

    /// This asset with the next finer level (`page`) merged in.
    pub fn grow(&self, page: &[u8]) -> Result<WeclAsset, WeclError> {
        let s = self.stream.as_ref().ok_or_else(|| WeclError("not a streaming base".into()))?;
        let b = crate::wecl_layout::rebuild(&self.bytes, &s.levels, self.levels.len() + 1, Some(page), None).map_err(WeclError)?;
        WeclAsset::parse(b)
    }

    /// This asset with only the first `n` levels resident (n >= the base levels).
    pub fn shrink(&self, n: usize) -> Result<WeclAsset, WeclError> {
        let s = self.stream.as_ref().ok_or_else(|| WeclError("not a streaming base".into()))?;
        let b = crate::wecl_layout::rebuild(&self.bytes, &s.levels, n.max(s.base_levels as usize).min(self.levels.len()), None, None).map_err(WeclError)?;
        WeclAsset::parse(b)
    }

    /// The vertex section followed by the attribute section (v3), as one storage buffer; returns the
    /// bytes and the first attribute word (None without attributes).
    pub fn vertex_buffer_bytes(&self) -> (Vec<u8>, Option<u32>) {
        let mut v = self.vertices_bytes().to_vec();
        if self.header.attrs_offset == 0 {
            return (v, None);
        }
        let first = (v.len() / 4) as u32;
        v.extend_from_slice(self.section(self.header.attrs_offset, self.header.vertex_count as u64 * 4));
        (v, Some(first))
    }

    /// v2 meshes with a foliage branch whose root is an impostor billboard (drawn with the atlas PNGs
    /// next to the file once they are loaded; until then the impostor clusters are skipped).
    pub fn has_impostor(&self) -> bool {
        self.header.impostor_offset != 0 && self.header.impostor_bytes != 0
    }

    pub fn section(&self, offset: u32, len: u64) -> &[u8] {
        &self.bytes[offset as usize..offset as usize + len as usize]
    }
    pub fn clusters_bytes(&self) -> &[u8] {
        self.section(self.header.clusters_offset, self.header.cluster_count as u64 * 80)
    }
    pub fn vertices_bytes(&self) -> &[u8] {
        self.section(self.header.vertices_offset, self.header.vertex_count as u64 * 12)
    }
    pub fn indices_bytes(&self) -> &[u8] {
        self.section(self.header.indices_offset, self.header.index_bytes as u64)
    }

    /// Decoded mesh-space positions of the finest level (level 0, the source geometry). CPU helper
    /// for gameplay (height sampling, placement, physics proxies); vertices shared between clusters repeat.
    pub fn finest_positions(&self) -> Vec<Vec3> {
        let Some(l) = self.levels.iter().find(|l| l.level == 0) else { return vec![] };
        let vb = self.vertices_bytes();
        let h = &self.header;
        (l.vertex_first..l.vertex_first + l.vertex_count)
            .map(|v| {
                let w0 = word(vb, v as usize * 3);
                let w1 = word(vb, v as usize * 3 + 1);
                let q = Vec3::new((w0 & 0xffff) as f32, (w0 >> 16) as f32, (w1 & 0xffff) as f32);
                h.pos_origin + q * h.pos_step
            })
            .collect()
    }
}

fn parse_materials(s: &[u8]) -> Result<WeclMaterials, WeclError> {
    let w = |i: usize| -> Result<u32, WeclError> {
        if i * 4 + 4 > s.len() {
            return Err(WeclError("materials: truncated".into()));
        }
        Ok(word(s, i))
    };
    let f = |i: usize| w(i).map(f32::from_bits);
    let n = w(0)? as usize;
    if n > 255 {
        return Err(WeclError(format!("materials: {n} slots (max 255)")));
    }
    let mut slots = Vec::with_capacity(n);
    for k in 0..n {
        let o = 4 + k * 16;
        slots.push(WeclSlot {
            base_color: Vec4::new(f(o)?, f(o + 1)?, f(o + 2)?, f(o + 3)?),
            emissive: Vec3::new(f(o + 4)?, f(o + 5)?, f(o + 6)?),
            alpha_cutoff: f(o + 7)?,
            roughness: f(o + 8)?,
            metallic: f(o + 9)?,
            reflectance: f(o + 10)?,
            normal_scale: f(o + 11)?,
            occlusion_strength: f(o + 12)?,
            uv_scale: f(o + 13)?,
            flags: w(o + 14)?,
        });
    }
    let mut at = (4 + n * 16) * 4;
    let mut textures: [String; 4] = Default::default();
    for t in &mut textures {
        let len = w(at / 4)? as usize;
        let b = s.get(at + 4..at + 4 + len).ok_or_else(|| WeclError("materials: truncated texture name".into()))?;
        *t = String::from_utf8_lossy(b).into_owned();
        at = (at + 4 + len).next_multiple_of(4);
    }
    Ok(WeclMaterials { slots, textures })
}

fn parse_impostor(s: &[u8]) -> Result<WeclImpostor, WeclError> {
    let mut i = WeclImpostor {
        kind: word(s, 0),
        grid: word(s, 1),
        tile: word(s, 2),
        atlas_width: word(s, 3),
        atlas_height: word(s, 4),
        cluster_first: word(s, 5),
        cluster_count: word(s, 6),
        centre: Vec3::new(fword(s, 8), fword(s, 9), fword(s, 10)),
        radius: fword(s, 11),
        ..default()
    };
    let mut o = 64usize;
    let mut name = || -> Result<String, WeclError> {
        if o + 4 > s.len() {
            return Err(WeclError("impostor: truncated name".into()));
        }
        let n = u32::from_le_bytes([s[o], s[o + 1], s[o + 2], s[o + 3]]) as usize;
        if o + 4 + n > s.len() {
            return Err(WeclError("impostor: truncated name".into()));
        }
        let v = String::from_utf8_lossy(&s[o + 4..o + 4 + n]).into_owned();
        o = (o + 4 + n).next_multiple_of(4);
        Ok(v)
    };
    i.albedo_name = name()?;
    i.normal_name = name()?;
    if i.kind == 2 {
        let (at, n) = (o / 4, word(s, 14) as usize);
        if n != (i.grid * i.grid) as usize * 5 || s.len() < (at + 7 + n) * 4 {
            return Err(WeclError(format!("impostor: bad card outline ({n} words, grid {})", i.grid)));
        }
        let f = |k: usize| fword(s, at + k);
        i.card = Some(WeclCard {
            error: fword(s, 12),
            px_limit: fword(s, 13),
            roughness: f(0),
            metallic: f(1),
            reflectance: f(2),
            reach: f(3),
            emissive: Vec3::new(f(4), f(5), f(6)),
            outline: (0..n).map(|k| word(s, at + 7 + k)).collect(),
        });
    }
    if !(1..=2).contains(&i.kind) || i.grid < 2 || i.tile == 0 || i.radius <= 0.0 {
        return Err(WeclError(format!("impostor: unsupported kind {} / grid {} / tile {}", i.kind, i.grid, i.tile)));
    }
    Ok(i)
}

#[derive(Default, TypePath)]
pub struct WeclLoader;

impl AssetLoader for WeclLoader {
    type Asset = WeclAsset;
    type Settings = ();
    type Error = WeclError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _settings: &(),
        _load_context: &mut LoadContext<'_>,
    ) -> Result<WeclAsset, WeclError> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await.map_err(|e| WeclError(format!("read: {e}")))?;
        WeclAsset::parse(bytes)
    }

    fn extensions(&self) -> &[&str] {
        &["wecl"]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_section_parses() {
        let mut s: Vec<u8> = vec![];
        fn put(s: &mut Vec<u8>, v: u32) {
            s.extend_from_slice(&v.to_le_bytes());
        }
        put(&mut s, 1);
        put(&mut s, 0);
        put(&mut s, 0);
        put(&mut s, 0);
        let f = [0.5f32, 0.25, 0.125, 1.0, 1.0, 2.0, 3.0, 0.5, 0.7, 0.0, 0.5, 1.0, 1.0, 6.0];
        for x in f {
            put(&mut s, x.to_bits());
        }
        put(&mut s, SLOT_FLAG_DOUBLE_SIDED | SLOT_FLAG_TRIPLANAR);
        put(&mut s, 0);
        for name in ["a.base.wetex", "", "a.orm.wetex", ""] {
            put(&mut s, name.len() as u32);
            s.extend_from_slice(name.as_bytes());
            while s.len() % 4 != 0 {
                s.push(0);
            }
        }
        let m = parse_materials(&s).unwrap();
        assert_eq!(m.slots.len(), 1);
        assert_eq!(m.slots[0].base_color, Vec4::new(0.5, 0.25, 0.125, 1.0));
        assert_eq!((m.slots[0].alpha_cutoff, m.slots[0].roughness, m.slots[0].uv_scale), (0.5, 0.7, 6.0));
        assert_eq!(m.textures[0], "a.base.wetex");
        assert!(m.textures[1].is_empty());
        assert!(parse_materials(&s[..40]).is_err());
    }
}
