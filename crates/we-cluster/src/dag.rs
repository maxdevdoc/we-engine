//! Cluster LOD DAG builder on top of meshoptimizer's `clusterlod` (MIT, vendored by the `meshopt` crate).
//!
//! Algorithm (Karis, "Nanite: A Deep Dive", 2021; meshoptimizer `demo/clusterlod.h`):
//! 1. split the mesh into clusters (≤ `max_triangles`, ≤ `max_vertices`);
//! 2. repeat: partition clusters into groups of ~`partition_size` by shared edges + locality
//!    (`meshopt_partitionClusters`), lock vertices on group borders, merge each group,
//!    simplify it to ~half the triangles (quadric error, attribute-aware), and re-split into clusters;
//! 3. stop when one cluster is left or simplification gets stuck (terminal groups).
//!
//! Every cluster gets two LOD spheres + errors:
//! * `lod` — the error/bounds of the simplification that *produced* it (0 for source clusters);
//! * `parent` — the error/bounds of the group it is a *member* of (= what its coarser replacement
//!   would cost; `f32::MAX` if nothing coarser exists).
//!
//! Both are monotonic along the DAG (`parent.error ≥ lod.error`, and `parent` sphere contains
//! the `lod` sphere), so the per-cluster test of [`crate::cut`] selects a consistent cut.

use crate::foliage::{self, FoliageOptions, FoliageStats};
use crate::card::{CardInfo, CardOptions};
use crate::impostor::ImpostorBake;
use crate::mesh::SourceMesh;
use meshopt::{ClodMesh, SimplifyVertex, VertexDataAdapter, clod_build, clod_default_config};
use std::time::Instant;

/// Builder parameters.
#[derive(Clone, Debug)]
pub struct BuildOptions {
    /// Maximum triangles per cluster (≤ 255; we use 128).
    pub max_triangles: usize,
    /// Maximum unique vertices per cluster (≤ 255 because the format uses 8-bit local indices).
    pub max_vertices: usize,
    /// Target clusters per group (meshoptimizer: actual groups may be up to 1/3 larger).
    pub partition_size: usize,
    /// Weight of normals in attribute-aware simplification.
    pub normal_weight: f32,
    /// Weight of UVs in attribute-aware simplification.
    pub uv_weight: f32,
    /// Do not collapse across UV seams (protect bits). Turning it off simplifies further but may smear textures.
    pub protect_uv_seams: bool,
    /// Foliage branch (cards thinned with area preservation + impostor root), see [`crate::foliage`].
    pub foliage: FoliageOptions,
    /// Far picture of the whole model, see [`crate::card`].
    pub card: CardOptions,
}

impl Default for BuildOptions {
    fn default() -> Self {
        BuildOptions {
            max_triangles: 128,
            max_vertices: 128,
            partition_size: 16,
            normal_weight: 0.5,
            uv_weight: 0.5,
            protect_uv_seams: true,
            foliage: FoliageOptions::default(),
            card: CardOptions::default(),
        }
    }
}

/// A sphere with an error in mesh units (the error is a world-space distance).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LodBounds {
    pub center: [f32; 3],
    pub radius: f32,
    pub error: f32,
}

#[derive(Clone, Debug)]
pub struct DagGroup {
    /// DAG level the group was formed at (its member clusters have this `level`).
    pub depth: u32,
    /// Bounds + error of the simplified version of this group (`f32::MAX` error = terminal).
    pub simplified: LodBounds,
    /// Member clusters: `clusters[first..first + count]`.
    pub first_cluster: u32,
    pub cluster_count: u32,
}

#[derive(Clone, Debug)]
pub struct DagCluster {
    /// Group this cluster is a member of.
    pub group: u32,
    /// Group whose simplification produced this cluster, or -1 for source geometry.
    pub refined: i32,
    /// LOD level: 0 = source geometry.
    pub level: u32,
    /// Own LOD bounds (`refined` group's simplified bounds, or tight bounds with error 0).
    pub lod: LodBounds,
    /// Parent LOD bounds (member group's simplified bounds).
    pub parent: LodBounds,
    /// Tight culling sphere `[x, y, z, r]` of the cluster's own triangles.
    pub cull: [f32; 4],
    /// Backface cone (meshoptimizer `cone_axis_s8` xyz + `cone_cutoff_s8`).
    pub cone: [i8; 4],
    /// Range into [`ClusterDag::indices`] (global source-vertex indices, triangle list).
    pub index_offset: u32,
    pub index_count: u32,
    pub vertex_count: u32,
    /// `foliage::FLAG_*` bits (0 = solid geometry).
    pub flags: u8,
}

/// The built DAG; indices reference the source mesh vertex buffer.
#[derive(Clone, Debug)]
pub struct ClusterDag {
    pub groups: Vec<DagGroup>,
    pub clusters: Vec<DagCluster>,
    pub indices: Vec<u32>,
    pub build_seconds: f64,
    pub options: BuildOptions,
    /// Vertex count of the source mesh before the builder appended derived vertices (scaled cards,
    /// impostor quads). Indices `>= source_vertices` are builder-made.
    pub source_vertices: u32,
    /// Source triangles classified as foliage cards (0 = no foliage branch).
    pub foliage_triangles: u32,
    pub foliage_stats: Option<FoliageStats>,
    /// Baked pictures: of the whole model (then `card` is set) or of the foliage branch root.
    pub impostor: Option<ImpostorBake>,
    pub card: Option<CardInfo>,
    /// Why [`crate::build_wecl`] made no card.
    pub no_card: &'static str,
}

impl ClusterDag {
    pub fn level_count(&self) -> u32 {
        self.clusters.iter().map(|c| c.level).max().map_or(0, |l| l + 1)
    }

    pub fn cluster_indices(&self, c: &DagCluster) -> &[u32] {
        &self.indices[c.index_offset as usize..(c.index_offset + c.index_count) as usize]
    }
}

/// Builds the cluster DAG of the whole mesh with meshoptimizer only (no foliage branch, the
/// mesh is not modified). The mesh must have normals (see [`SourceMesh::ensure_normals`]).
pub fn build_dag(mesh: &SourceMesh, opts: &BuildOptions) -> Result<ClusterDag, String> {
    let t0 = Instant::now();
    let mut dag = empty_dag(mesh, opts);
    build_meshopt(mesh, &mesh.indices, opts, &mut dag)?;
    dag.build_seconds = t0.elapsed().as_secs_f64();
    Ok(dag)
}

fn empty_dag(mesh: &SourceMesh, opts: &BuildOptions) -> ClusterDag {
    ClusterDag {
        groups: Vec::new(),
        clusters: Vec::new(),
        indices: Vec::with_capacity(mesh.indices.len() * 2),
        build_seconds: 0.0,
        options: opts.clone(),
        source_vertices: mesh.positions.len() as u32,
        foliage_triangles: 0,
        foliage_stats: None,
        impostor: None,
        card: None,
        no_card: "",
    }
}

/// Builds the DAG with a foliage branch: cards (see [`foliage::classify`]) get area-preserving
/// thinning and an impostor root, the rest goes through meshoptimizer. Appends derived vertices
/// (scaled cards, impostor quads) to `mesh`; `mesh.indices` stays the source triangle list.
/// Without enough cards (or with `opts.foliage.enabled == false`) this equals [`build_dag`].
pub fn build_dag_foliage(mesh: &mut SourceMesh, opts: &BuildOptions) -> Result<ClusterDag, String> {
    let t0 = Instant::now();
    check(mesh, opts)?;
    let class = foliage::classify(mesh, &opts.foliage, opts.max_triangles);
    let mut dag = empty_dag(mesh, opts);
    if class.cards.is_empty() {
        build_meshopt(mesh, &mesh.indices, opts, &mut dag)?;
    } else {
        if !class.solid.is_empty() {
            let solid: Vec<u32> = class.solid.iter().flat_map(|&t| mesh.indices[t as usize * 3..t as usize * 3 + 3].iter().copied()).collect();
            build_meshopt(mesh, &solid, opts, &mut dag)?;
        }
        let (c0, g0) = (dag.clusters.len(), dag.groups.len());
        let stats = foliage::build_foliage(mesh, &class.cards, &mut dag, opts.max_triangles, opts.partition_size, &opts.foliage);
        foliage::make_groups_contiguous(&mut dag, c0, g0);
        dag.foliage_triangles = stats.triangles as u32;
        dag.foliage_stats = Some(stats);
    }
    dag.build_seconds = t0.elapsed().as_secs_f64();
    Ok(dag)
}

fn check(mesh: &SourceMesh, opts: &BuildOptions) -> Result<(), String> {
    mesh.validate()?;
    if mesh.normals.len() != mesh.positions.len() {
        return Err("mesh has no normals; call ensure_normals()".into());
    }
    if !(4..=255).contains(&opts.max_triangles) || !(3..=255).contains(&opts.max_vertices) {
        return Err("max_triangles must be in 4..=255 and max_vertices in 3..=255 (8-bit local indices)".into());
    }
    if mesh.indices.is_empty() {
        return Err("mesh has no triangles".into());
    }
    Ok(())
}

/// meshoptimizer clusterlod over `indices` (a subset of the mesh's triangles), appended to `dag`.
fn build_meshopt(mesh: &SourceMesh, indices_in: &[u32], opts: &BuildOptions, dag: &mut ClusterDag) -> Result<(), String> {
    check(mesh, opts)?;

    let pos_bytes: &[u8] = unsafe {
        std::slice::from_raw_parts(mesh.positions.as_ptr().cast::<u8>(), mesh.positions.len() * 12)
    };
    let adapter = VertexDataAdapter::new(pos_bytes, 12, 0).map_err(|e| e.to_string())?;

    // Attribute stream: normal xyz, uv xy (if present).
    let has_uv = mesh.has_uvs();
    // Vertex colours steer the simplifier a little; material slots are protected like UV seams
    // (a slot border is a hard attribute discontinuity, docs/formats/wecl.md v3).
    let has_color = !mesh.colors.is_empty();
    let has_slots = mesh.slots.iter().any(|&s| s != mesh.slots[0]);
    let stride_f = 3 + if has_uv { 2 } else { 0 } + if has_color { 3 } else { 0 } + has_slots as usize;
    let mut attrs = Vec::with_capacity(mesh.positions.len() * stride_f);
    for i in 0..mesh.positions.len() {
        attrs.extend_from_slice(&mesh.normals[i]);
        if has_uv {
            attrs.extend_from_slice(&mesh.uvs[i]);
        }
        if has_color {
            attrs.extend_from_slice(&mesh.colors[i][..3]);
        }
        if has_slots {
            attrs.push(mesh.slots[i] as f32);
        }
    }
    let mut weights = vec![opts.normal_weight; 3];
    let mut protect = 0u32;
    if has_uv {
        weights.extend_from_slice(&[opts.uv_weight, opts.uv_weight]);
        if opts.protect_uv_seams {
            protect = (1 << 3) | (1 << 4);
        }
    }
    if has_color {
        weights.extend_from_slice(&[0.25, 0.25, 0.25]);
    }
    if has_slots {
        protect |= 1 << weights.len();
        weights.push(1.0);
    }

    let mut config = clod_default_config(opts.max_triangles);
    config.max_vertices = opts.max_vertices;
    config.partition_size = opts.partition_size;
    // Tight per-cluster spheres are computed below for culling; the LOD spheres must stay the
    // group-merged (conservative) ones to keep the projected error monotonic.
    config.optimize_bounds = false;
    if !has_uv && !has_slots {
        // Permissive mode needs a protect mask to keep seams; without UVs there are no seams to keep.
        config.simplify_permissive = false;
        config.simplify_fallback_permissive = true;
    }

    let locks: Option<Vec<SimplifyVertex>> = None;
    let clod_mesh = ClodMesh {
        indices: indices_in,
        vertices: &adapter,
        vertex_attributes: &attrs,
        vertex_attributes_stride: stride_f * 4,
        vertex_lock: locks.as_deref(),
        attribute_weights: &weights,
        attribute_protect_mask: protect,
    };

    let group_base = dag.groups.len() as i32;
    let groups = &mut dag.groups;
    let clusters = &mut dag.clusters;
    let indices = &mut dag.indices;

    clod_build(config, &clod_mesh, |group, cl| {
        let gid = groups.len() as u32;
        let local_gid = gid as i32 - group_base;
        let s = group.simplified;
        groups.push(DagGroup {
            depth: group.depth as u32,
            simplified: LodBounds { center: s.center, radius: s.radius, error: s.error },
            first_cluster: clusters.len() as u32,
            cluster_count: cl.len() as u32,
        });
        for c in cl {
            let tight = meshopt::compute_cluster_bounds(c.indices, &adapter);
            let index_offset = indices.len() as u32;
            indices.extend_from_slice(c.indices);
            clusters.push(DagCluster {
                group: gid,
                refined: if c.refined < 0 { -1 } else { c.refined + group_base },
                level: group.depth as u32,
                lod: LodBounds { center: c.bounds.center, radius: c.bounds.radius, error: c.bounds.error },
                parent: LodBounds { center: s.center, radius: s.radius, error: s.error },
                cull: [tight.center[0], tight.center[1], tight.center[2], tight.radius],
                cone: [tight.cone_axis_s8[0], tight.cone_axis_s8[1], tight.cone_axis_s8[2], tight.cone_cutoff_s8],
                index_offset,
                index_count: c.indices.len() as u32,
                vertex_count: c.vertex_count as u32,
                flags: 0,
            });
        }
        local_gid
    });

    // Source clusters (refined == -1) carry their tight bounds with error 0 as `lod`; that is fine:
    // error 0 always projects to 0 px.
    Ok(())
}
