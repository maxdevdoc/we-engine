//! `we-cluster`: offline cluster LOD DAG builder ("Nanite-lite" for WebGPU without 64-bit atomics)
//! and the `.wecl` runtime format.
//!
//! Pipeline: [`SourceMesh`] (glTF or [`procgen`]) → [`build_dag`] → [`format::encode`] → `.wecl`
//! → [`format::WeclFile::parse`] → [`cut::select_cut`] (CPU reference of the GPU LOD selection).

#![allow(clippy::chunks_exact_to_as_chunks)]

pub mod card;
pub mod character;
pub mod collider;
pub mod cut;
pub mod dag;
pub mod foliage;
pub mod format;
pub mod impostor;
pub mod material;
pub mod procgen;
pub mod tex;
pub mod texgen;
pub mod gltf_io;
pub mod mesh;
/// Terrain height grid and its `.wehf` file (shared with the runtime, decision 0026).
#[path = "../../we-clusters-bevy/src/heightgrid.rs"]
pub mod heightgrid;
/// Collision mesh file `.wecol` (shared with the runtime, decision 0035).
#[path = "../../we-physics/src/wecol.rs"]
pub mod wecol;

pub use card::CardOptions;
pub use cut::{View, select_cut};
pub use dag::{BuildOptions, ClusterDag, build_dag, build_dag_foliage};
pub use foliage::{FoliageHint, FoliageOptions};
pub use format::WeclFile;
pub use mesh::SourceMesh;

use serde_json::{Value, json};

/// Builds (with the foliage branch if the mesh has cards, see [`foliage`]) and encodes in one go.
/// Returns `(bytes, dag)`; `dag.impostor` holds the atlas pixels to write next to the file
/// ([`impostor::write_atlas`]): the card of the whole model ([`card`]), or without one that of the crown. Derived vertices are appended to `mesh`.
pub fn build_wecl(mesh: &mut SourceMesh, opts: &BuildOptions) -> Result<(Vec<u8>, ClusterDag), String> {
    mesh.remove_degenerate();
    mesh.ensure_normals();
    let mut opts = opts.clone();
    // the card of the whole model stands in for the crown too
    opts.foliage.impostor &= !opts.card.enabled;
    let mut dag = build_dag_foliage(mesh, &opts)?;
    let mut bytes = format::encode(mesh, &dag)?;
    match card::make(mesh, &dag, &WeclFile::parse(&bytes)?, &opts.card) {
        Ok((bake, info)) => {
            (dag.impostor, dag.card) = (Some(bake), Some(info));
            bytes = format::encode(mesh, &dag)?;
        }
        Err(why) => dag.no_card = why,
    }
    Ok((bytes, dag))
}

/// Height grid of a terrain from its finest LOD level (mesh space): what the facade's `Heightfield` stands on.
/// Written as `<stem>.wehf` next to the `.wecl` (`we-cluster heightfield`, `gen --kind terrain`, `build
/// --heightfield`), so the runtime need not download the finest level before scene-ready (decision 0026).
pub fn height_grid(f: &WeclFile) -> Result<heightgrid::HeightGrid, String> {
    let l = f.levels.iter().find(|l| l.level == 0).ok_or("no level 0")?;
    let pts: Vec<[f32; 3]> = (l.vertex_first..l.vertex_first + l.vertex_count).map(|v| f.vertex(v as usize).position).collect();
    if pts.is_empty() {
        return Err("level 0 has no vertices".into());
    }
    Ok(heightgrid::HeightGrid::from_points(&pts, heightgrid::grid_side(pts.len())))
}

/// Writes `<stem>.wehf` next to `wecl` (see [`height_grid`]). Returns a JSON summary.
pub fn write_height_grid(wecl: &std::path::Path) -> Result<Value, String> {
    let bytes = std::fs::read(wecl).map_err(|e| format!("{}: {e}", wecl.display()))?;
    let f = WeclFile::parse(&bytes)?;
    let g = height_grid(&f)?;
    let out = wecl.with_extension("wehf");
    let b = g.encode();
    std::fs::write(&out, &b).map_err(|e| format!("{}: {e}", out.display()))?;
    let (lo, hi) = g.h.iter().fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
    // how far the finest-level vertices are from the grid as the runtime reads it back (decoded file, bilinear)
    let d = heightgrid::HeightGrid::decode(&b)?;
    let l = f.levels.iter().find(|l| l.level == 0).ok_or("no level 0")?;
    let (mut worst, mut sum) = (0.0f32, 0.0f64);
    for v in l.vertex_first..l.vertex_first + l.vertex_count {
        let p = f.vertex(v as usize).position;
        let e = (d.height(p[0], p[2]) - p[1]).abs();
        worst = worst.max(e);
        sum += e as f64;
    }
    Ok(json!({ "wehf": out.display().to_string(), "bytes": b.len(), "grid": g.n, "cell": g.cell, "height_range": [lo, hi],
               "vertex_offset_max": worst, "vertex_offset_mean": sum / l.vertex_count.max(1) as f64 }))
}

/// Per-level statistics and the error curve, from a decoded file.
pub fn file_stats(f: &WeclFile) -> Value {
    let radius = f.header.bounds[3].max(1e-9);
    let levels: Vec<Value> = f
        .levels
        .iter()
        .rev() // fine → coarse reads naturally
        .map(|l| {
            let cl = &f.clusters[l.cluster_first as usize..(l.cluster_first + l.cluster_count) as usize];
            let mut errs: Vec<f32> = cl.iter().map(|c| c.lod.error).collect();
            errs.sort_by(f32::total_cmp);
            let med = errs.get(errs.len() / 2).copied().unwrap_or(0.0);
            let max = errs.last().copied().unwrap_or(0.0);
            let mut ferrs: Vec<f32> = cl.iter().filter(|c| c.flags & 3 != 0).map(|c| c.lod.error).collect();
            ferrs.sort_by(f32::total_cmp);
            let ftris: u64 = cl.iter().filter(|c| c.flags & 3 != 0).map(|c| c.triangle_count as u64).sum();
            let fmed = ferrs.get(ferrs.len() / 2).copied().unwrap_or(0.0);
            let fill = l.triangle_count as f64 / (l.cluster_count.max(1) as f64 * f.header.max_cluster_triangles as f64);
            json!({
                "level": l.level,
                "clusters": l.cluster_count,
                "groups": l.group_count,
                "triangles": l.triangle_count,
                "fill": round3(fill),
                "error_median": med,
                "error_max": max,
                "error_median_rel": med / radius,
                "foliage_clusters": ferrs.len(),
                "foliage_triangles": ftris,
                "foliage_error_median_rel": fmed / radius,
            })
        })
        .collect();
    let total_tris = f.total_triangles();
    let terminal_groups = f.groups.iter().filter(|g| g.simplified.error >= format::ERROR_INFINITE).count();
    let roots = f.clusters.iter().filter(|c| c.parent.error >= format::ERROR_INFINITE).count();
    let root_tris: u64 = f.clusters.iter().filter(|c| c.parent.error >= format::ERROR_INFINITE).map(|c| c.triangle_count as u64).sum();
    json!({
        "source_triangles": f.header.source_triangles,
        "source_vertices": f.header.source_vertices,
        "levels": f.header.level_count,
        "clusters": f.header.cluster_count,
        "groups": f.header.group_count,
        "terminal_groups": terminal_groups,
        "root_clusters": roots,
        "root_triangles": root_tris,
        "dag_triangles": total_tris,
        "dag_over_source": round3(total_tris as f64 / f.header.source_triangles.max(1) as f64),
        "stored_vertices": f.header.vertex_count,
        "bytes": f.header.file_bytes,
        "bytes_per_source_triangle": round3(f.header.file_bytes as f64 / f.header.source_triangles.max(1) as f64),
        "bounds_radius": radius,
        "foliage_source_triangles": f.header.foliage_triangles,
        "vertex_attributes": { "colors": f.header.flags & format::FLAG_HAS_COLOR != 0, "slots": f.header.flags & format::FLAG_HAS_SLOTS != 0, "cluster_slots": f.header.flags & format::FLAG_CLUSTER_SLOTS != 0 },
        "materials": f.materials.as_ref().map(material::table_json),
        "impostor": f.impostor.as_ref().map(|i| json!({ "atlas": [i.albedo_name, i.normal_name], "size": i.layout.atlas_size(), "grid": i.layout.grid, "tile": i.layout.tile, "radius": i.layout.radius, "clusters": i.cluster_count,
            "whole_model": i.card.is_some(), "error": i.card.as_ref().map(|c| c.error),
            "outline_area_mean": i.card.as_ref().map(|c| { let n = c.outline.len() / card::OUTLINE_WORDS; round3(c.outline.chunks(card::OUTLINE_WORDS).map(card::outline_area).sum::<f32>() as f64 / n.max(1) as f64) }) })),
        "per_level": levels,
    })
}

/// Triangles drawn vs camera distance (in mesh radii) for a pixel threshold at a given viewport.
pub fn cut_curve(f: &WeclFile, threshold_px: f32, viewport_height: f32, fovy_deg: f32, distances: &[f32]) -> Value {
    let b = f.header.bounds;
    let dir = mesh::normalize_or([0.35, 0.55, 1.0], [0.0, 0.0, 1.0]);
    let rows: Vec<Value> = distances
        .iter()
        .map(|&d| {
            let eye = mesh::add([b[0], b[1], b[2]], mesh::scale(dir, d * b[3]));
            let view = View::new(eye, fovy_deg.to_radians(), viewport_height);
            let cut = select_cut(f, &view, threshold_px);
            let tris = cut::cut_triangles(f, &cut);
            json!({
                "distance_radii": d,
                "clusters": cut.len(),
                "triangles": tris,
                "fraction_of_source": round3(tris as f64 / f.header.source_triangles.max(1) as f64),
            })
        })
        .collect();
    json!({ "threshold_px": threshold_px, "viewport_height": viewport_height, "fovy_deg": fovy_deg, "rows": rows })
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}
