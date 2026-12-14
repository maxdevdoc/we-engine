//! Source mesh: indexed triangles with positions, normals and (optional) UVs, vertex colours and
//! material slots, plus the material table (with decoded texture images) it was loaded with.

use crate::foliage::FoliageHint;
use crate::material::Material;

/// An indexed triangle mesh, the input of the cluster builder.
#[derive(Clone, Debug, Default)]
pub struct SourceMesh {
    pub positions: Vec<[f32; 3]>,
    /// Unit normals, one per vertex. Empty = computed by [`SourceMesh::ensure_normals`].
    pub normals: Vec<[f32; 3]>,
    /// Texture coordinates, one per vertex, or empty if the mesh has none.
    pub uvs: Vec<[f32; 2]>,
    /// Triangle list, `3 * triangle_count` entries.
    pub indices: Vec<u32>,
    /// Optional per-triangle foliage classification hint (empty = all [`FoliageHint::Auto`]).
    pub foliage_hints: Vec<FoliageHint>,
    /// Linear RGBA vertex colours (glTF `COLOR_0`), one per vertex, or empty (= white).
    pub colors: Vec<[f32; 4]>,
    /// Material slot per vertex (index into [`SourceMesh::materials`]), or empty (= slot 0).
    pub slots: Vec<u8>,
    /// Material table (glTF materials, or `--material` presets); empty = the runtime default.
    pub materials: Vec<Material>,
    /// `.wetex` names of the texture arrays (base colour, normal, ORM, emissive; layer = slot), written
    /// into the `.wecl` material section. Filled by the builder once the textures are encoded.
    pub texture_names: [String; 4],
}

impl SourceMesh {
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }

    pub fn has_uvs(&self) -> bool {
        !self.uvs.is_empty()
    }

    /// Copies vertex `v`'s colour and slot to a new vertex just pushed by a builder (foliage cards,
    /// impostor quad), keeping the optional attribute arrays in step with `positions`.
    pub fn push_attrs_like(&mut self, v: Option<u32>) {
        if !self.colors.is_empty() {
            let c = v.map_or([1.0; 4], |v| self.colors[v as usize]);
            self.colors.push(c);
        }
        if !self.slots.is_empty() {
            let s = v.map_or(0, |v| self.slots[v as usize]);
            self.slots.push(s);
        }
    }

    /// Vertex attributes beyond position/normal/uv that need the `.wecl` v3 attribute section.
    pub fn has_vertex_attrs(&self) -> bool {
        !self.colors.is_empty() || self.slots.iter().any(|&s| s != 0)
    }

    /// Checks index bounds and attribute array lengths.
    pub fn validate(&self) -> Result<(), String> {
        let n = self.positions.len();
        if !self.indices.len().is_multiple_of(3) {
            return Err(format!("index count {} is not a multiple of 3", self.indices.len()));
        }
        if !self.normals.is_empty() && self.normals.len() != n {
            return Err(format!("{} normals for {} positions", self.normals.len(), n));
        }
        if !self.uvs.is_empty() && self.uvs.len() != n {
            return Err(format!("{} uvs for {} positions", self.uvs.len(), n));
        }
        if !self.colors.is_empty() && self.colors.len() != n {
            return Err(format!("{} colours for {} positions", self.colors.len(), n));
        }
        if !self.slots.is_empty() && self.slots.len() != n {
            return Err(format!("{} slots for {} positions", self.slots.len(), n));
        }
        if !self.foliage_hints.is_empty() && self.foliage_hints.len() != self.indices.len() / 3 {
            return Err(format!("{} foliage hints for {} triangles", self.foliage_hints.len(), self.indices.len() / 3));
        }
        if let Some(&bad) = self.indices.iter().find(|&&i| i as usize >= n) {
            return Err(format!("index {bad} out of range (vertex count {n})"));
        }
        if self.positions.iter().flatten().any(|v| !v.is_finite()) {
            return Err("non-finite vertex position".into());
        }
        Ok(())
    }

    /// Computes area-weighted smooth normals if the mesh has none (or a wrong number).
    pub fn ensure_normals(&mut self) {
        if self.normals.len() == self.positions.len() {
            for n in &mut self.normals {
                *n = normalize_or(*n, [0.0, 1.0, 0.0]);
            }
            return;
        }
        self.normals = compute_normals(&self.positions, &self.indices);
    }

    /// Axis-aligned bounds `(min, max)`.
    pub fn aabb(&self) -> ([f32; 3], [f32; 3]) {
        aabb(&self.positions)
    }

    /// Appends another mesh (indices are rebased).
    pub fn append(&mut self, other: &SourceMesh) {
        let base = self.positions.len() as u32;
        let had_uvs = self.has_uvs() || self.positions.is_empty();
        let (n0, n1) = (self.positions.len(), other.positions.len());
        if !self.colors.is_empty() || !other.colors.is_empty() {
            self.colors.resize(n0, [1.0; 4]);
            if other.colors.is_empty() {
                self.colors.resize(n0 + n1, [1.0; 4]);
            } else {
                self.colors.extend_from_slice(&other.colors);
            }
        }
        if !self.slots.is_empty() || !other.slots.is_empty() {
            self.slots.resize(n0, 0);
            if other.slots.is_empty() {
                self.slots.resize(n0 + n1, 0);
            } else {
                self.slots.extend_from_slice(&other.slots);
            }
        }
        self.positions.extend_from_slice(&other.positions);
        self.normals.extend_from_slice(&other.normals);
        if had_uvs && other.has_uvs() {
            self.uvs.extend_from_slice(&other.uvs);
        } else {
            self.uvs.clear();
        }
        let (mine, theirs) = (self.indices.len() / 3, other.indices.len() / 3);
        if !self.foliage_hints.is_empty() || !other.foliage_hints.is_empty() {
            self.foliage_hints.resize(mine, FoliageHint::Auto);
            if other.foliage_hints.is_empty() {
                self.foliage_hints.resize(mine + theirs, FoliageHint::Auto);
            } else {
                self.foliage_hints.extend_from_slice(&other.foliage_hints);
            }
        }
        self.indices.extend(other.indices.iter().map(|i| i + base));
    }

    /// Drops zero-area triangles (repeated index) which break cluster topology.
    pub fn remove_degenerate(&mut self) -> usize {
        let before = self.indices.len() / 3;
        let mut out = Vec::with_capacity(self.indices.len());
        let mut hints = Vec::new();
        for (i, t) in self.indices.chunks_exact(3).enumerate() {
            if t[0] != t[1] && t[1] != t[2] && t[0] != t[2] {
                out.extend_from_slice(t);
                if let Some(&h) = self.foliage_hints.get(i) {
                    hints.push(h);
                }
            }
        }
        self.indices = out;
        self.foliage_hints = hints;
        before - self.indices.len() / 3
    }
}

pub fn aabb(points: &[[f32; 3]]) -> ([f32; 3], [f32; 3]) {
    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    for p in points {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    if points.is_empty() {
        return ([0.0; 3], [0.0; 3]);
    }
    (lo, hi)
}

pub fn compute_normals(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
    let mut acc = vec![[0.0f32; 3]; positions.len()];
    for t in indices.chunks_exact(3) {
        let (a, b, c) = (positions[t[0] as usize], positions[t[1] as usize], positions[t[2] as usize]);
        let n = cross(sub(b, a), sub(c, a)); // length = 2 * area: area weighting
        for &i in t {
            let v = &mut acc[i as usize];
            v[0] += n[0];
            v[1] += n[1];
            v[2] += n[2];
        }
    }
    acc.into_iter().map(|n| normalize_or(n, [0.0, 1.0, 0.0])).collect()
}

#[inline]
pub fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
#[inline]
pub fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
#[inline]
pub fn scale(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}
#[inline]
pub fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
#[inline]
pub fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
#[inline]
pub fn length(a: [f32; 3]) -> f32 {
    dot(a, a).sqrt()
}
#[inline]
pub fn normalize_or(a: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let l = length(a);
    if l > 1e-20 && l.is_finite() { scale(a, 1.0 / l) } else { fallback }
}
