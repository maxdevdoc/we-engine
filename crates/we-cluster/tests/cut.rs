//! Spec tests of the cluster DAG, the `.wecl` format and the CPU reference cut.
//! The GPU LOD-selection shader must reproduce `select_cut` exactly.
#![allow(clippy::chunks_exact_to_as_chunks)]

use std::collections::HashMap;
use we_cluster::cut::{View, cut_triangles, lod_selected, lod_selected_streaming, path_coverage, projected_error_px, select_cut};
use we_cluster::format::{ERROR_INFINITE, WeclFile};
use we_cluster::mesh::{add, length, normalize_or, scale, sub};
use we_cluster::procgen::{Kind, Rng, generate};
use we_cluster::{BuildOptions, SourceMesh, build_wecl};

fn build(kind: Kind, tris: usize) -> (SourceMesh, WeclFile) {
    let mut mesh = generate(kind, tris, 7);
    let (bytes, _) = build_wecl(&mut mesh, &BuildOptions::default()).unwrap();
    let f = WeclFile::parse(&bytes).unwrap();
    (mesh, f)
}

/// Views around and inside the mesh: many distances and directions, some with the eye inside bounds.
fn views(f: &WeclFile, n: usize) -> Vec<View> {
    let b = f.header.bounds;
    let c = [b[0], b[1], b[2]];
    let mut rng = Rng::new(42);
    (0..n)
        .map(|i| {
            let dir = normalize_or([rng.range(-1.0, 1.0), rng.range(-1.0, 1.0), rng.range(-1.0, 1.0)], [0.0, 0.0, 1.0]);
            let d = b[3] * 2f32.powf(rng.range(-3.0, 9.0)); // 1/8 .. 512 radii
            let fovy = rng.range(30.0, 90.0).to_radians();
            let h = [720.0, 1080.0, 1792.0][i % 3];
            View::new(add(c, scale(dir, d)), fovy, h)
        })
        .collect()
}

#[test]
fn dag_invariants_and_error_monotonicity() {
    for kind in [Kind::Rock, Kind::Terrain, Kind::Tree] {
        let (_, f) = build(kind, 60_000);
        assert!(f.header.level_count >= 6, "{kind:?}: only {} levels", f.header.level_count);
        let eps = f.header.bounds[3] * 1e-5;
        for (i, c) in f.clusters.iter().enumerate() {
            let g = &f.groups[c.group as usize];
            assert_eq!(c.level as u32, g.depth, "cluster {i}: level != member group depth");
            assert_eq!(c.parent, g.simplified, "cluster {i}: parent bounds must be the member group's");
            assert!(c.triangle_count as u32 <= f.header.max_cluster_triangles && c.triangle_count > 0);
            if c.refined >= 0 {
                let r = &f.groups[c.refined as usize];
                assert_eq!(r.depth + 1, c.level as u32, "cluster {i}: produced one level below");
                assert_eq!(c.lod, r.simplified, "cluster {i}: lod bounds must be the producing group's");
            } else {
                assert_eq!(c.level, 0);
                assert_eq!(c.lod.error, 0.0);
            }
            // (c) monotonic error and nested spheres => projected error monotonic for every eye.
            assert!(c.lod.error <= c.parent.error, "{kind:?} cluster {i}: error not monotonic");
            if c.parent.error < ERROR_INFINITE && c.refined >= 0 {
                let d = length(sub(c.lod.center, c.parent.center));
                assert!(d + c.lod.radius <= c.parent.radius + eps, "{kind:?} cluster {i}: lod sphere not inside parent sphere");
            }
        }
        for v in views(&f, 50) {
            for c in &f.clusters {
                assert!(projected_error_px(&v, &c.lod) <= projected_error_px(&v, &c.parent));
            }
        }
        // Median error grows with level.
        let mut prev = -1.0f32;
        for l in f.levels.iter().rev().skip(1) {
            let mut e: Vec<f32> = f.clusters[l.cluster_first as usize..(l.cluster_first + l.cluster_count) as usize]
                .iter()
                .map(|c| c.lod.error)
                .collect();
            e.sort_by(f32::total_cmp);
            let med = e[e.len() / 2];
            assert!(med >= prev, "{kind:?}: median error decreases at level {}", l.level);
            prev = med;
        }
    }
}

#[test]
fn cut_covers_every_source_cluster_exactly_once() {
    for kind in [Kind::Rock, Kind::Terrain, Kind::Tree] {
        let (_, f) = build(kind, 60_000);
        for (vi, v) in views(&f, 200).iter().enumerate() {
            for t in [0.5f32, 1.0, 4.0] {
                let sel: Vec<bool> = f.clusters.iter().map(|c| lod_selected(v, c, t)).collect();
                let cov = path_coverage(&f, &sel);
                for (i, c) in f.clusters.iter().enumerate() {
                    if c.level == 0 {
                        // (a) exactly one selected cluster on every path to a root: no hole, no overlap
                        // (an ancestor and a descendant are never drawn together).
                        assert_eq!(cov[i], (1, 1), "{kind:?} view {vi} threshold {t}: source cluster {i} covered {:?}", cov[i]);
                    }
                }
            }
        }
    }
}

fn edge_counts(f: &WeclFile, cut: &[u32]) -> HashMap<([u16; 3], [u16; 3]), i32> {
    // Per undirected edge: 1000 * (uses a→b − uses b→a) + total uses.
    let mut m: HashMap<([u16; 3], [u16; 3]), i32> = HashMap::new();
    for &ci in cut {
        let c = &f.clusters[ci as usize];
        for t in 0..c.triangle_count as usize {
            let tri = f.triangle(c, t);
            let q = tri.map(|v| f.vertex_qpos(v as usize));
            for e in 0..3 {
                let (a, b) = (q[e], q[(e + 1) % 3]);
                let (key, s) = if a < b { ((a, b), 1) } else { ((b, a), -1) };
                *m.entry(key).or_insert(0) += s * 1000 + 1; // low part: count, high part: orientation sum
            }
        }
    }
    m
}

#[test]
fn cut_is_watertight_on_closed_mesh() {
    // The rock is a closed 2-manifold. Any consistent cut must stay closed and consistently oriented:
    // for every edge (by quantized position) the uses in both directions cancel out (a closed 2-cycle):
    // no boundary edge anywhere. This catches cracks at LOD transitions (borders are locked during
    // simplification and vertices are shared bit-exactly). Edges used 4x (fins left by the simplifier
    // inside one group) are closed too; we only bound how many there are.
    let (_, f) = build(Kind::Rock, 60_000);
    let b = f.header.bounds;
    let mut checked = 0;
    let mut max_nonmanifold = 0;
    for v in views(&f, 60) {
        for t in [1.0f32, 8.0] {
            let cut = select_cut(&f, &v, t);
            let edges = edge_counts(&f, &cut);
            let (mut open, mut nonmanifold) = (0, 0);
            for &val in edges.values() {
                let orient = (val as f64 / 1000.0).round() as i32;
                let count = val - orient * 1000;
                if orient != 0 || count < 2 {
                    open += 1; // a boundary edge: a crack or hole
                } else if count != 2 {
                    nonmanifold += 1; // closed but a fin/fold left by simplification (not a crack)
                }
            }
            let dist = length(sub(v.eye, [b[0], b[1], b[2]])) / b[3];
            assert_eq!(open, 0, "eye at {dist:.1} radii, t={t}: {open} open edges ({} tris)", cut_triangles(&f, &cut));
            assert!(nonmanifold * 2000 <= edges.len(), "eye at {dist:.1} radii, t={t}: {nonmanifold} non-manifold edges");
            max_nonmanifold = max_nonmanifold.max(nonmanifold);
            checked += 1;
        }
    }
    assert_eq!(checked, 120);
    eprintln!("watertight: 120 cuts, 0 open edges, worst non-manifold (closed fin) edges per cut: {max_nonmanifold}");
}

#[test]
fn triangles_drop_with_distance() {
    for kind in [Kind::Rock, Kind::Terrain] {
        let (_, f) = build(kind, 200_000);
        let b = f.header.bounds;
        let dir = normalize_or([0.3, 0.6, 1.0], [0.0, 0.0, 1.0]);
        let tris_at = |d: f32| {
            let v = View::new(add([b[0], b[1], b[2]], scale(dir, d * b[3])), 60f32.to_radians(), 1080.0);
            cut_triangles(&f, &select_cut(&f, &v, 1.0))
        };
        let src = f.header.source_triangles as u64;
        let ds = [1.2f32, 2.0, 4.0, 8.0, 16.0, 32.0, 64.0, 128.0, 1e4];
        let t: Vec<u64> = ds.iter().map(|&d| tris_at(d)).collect();
        eprintln!("{kind:?}: {:?}", ds.iter().zip(&t).collect::<Vec<_>>());
        // (b) monotone, near ≈ full detail, each 4x of distance removes ≥ 3x triangles in the
        // mid range (surface: ~d^-2 for rough, ~d^-1 for smooth; ours is in between), far = root only.
        assert!(t.windows(2).all(|w| w[1] <= w[0]), "{kind:?}: not monotone {t:?}");
        assert!(t[0] as f64 >= 0.4 * src as f64, "{kind:?}: too coarse up close {t:?}");
        for i in 2..6 {
            assert!(t[i] as f64 >= 3.0 * t[i + 2] as f64, "{kind:?}: weak reduction {} -> {}", t[i], t[i + 2]);
        }
        let root_tris: u64 =
            f.clusters.iter().filter(|c| c.parent.error >= ERROR_INFINITE).map(|c| c.triangle_count as u64).sum();
        assert_eq!(*t.last().unwrap(), root_tris, "{kind:?}: far away must draw only the roots");
        assert!(root_tris <= 256);
    }
}

#[test]
fn format_roundtrip_matches_source() {
    let (mesh, f) = build(Kind::Terrain, 30_000);
    let h = &f.header;
    assert_eq!(h.source_triangles as usize, mesh.triangle_count());
    // Level 0 holds exactly the source triangles (as quantized positions, rotation-normalized).
    let q = |p: [f32; 3]| -> [u16; 3] {
        [0, 1, 2].map(|k| ((p[k] - h.pos_origin[k]) / h.pos_step[k]).round().clamp(0.0, 65535.0) as u16)
    };
    let norm = |t: [[u16; 3]; 3]| {
        let i = (0..3).min_by_key(|&i| t[i]).unwrap();
        [t[i], t[(i + 1) % 3], t[(i + 2) % 3]]
    };
    let mut src: Vec<[[u16; 3]; 3]> =
        mesh.indices.as_chunks::<3>().0.iter().map(|t| norm([0, 1, 2].map(|k| q(mesh.positions[t[k] as usize])))).collect();
    let mut lvl0: Vec<[[u16; 3]; 3]> = Vec::new();
    let mut max_pos_err = 0.0f32;
    let mut max_n_err = 1.0f32;
    for c in f.clusters.iter().filter(|c| c.level == 0) {
        for t in 0..c.triangle_count as usize {
            let tri = f.triangle(c, t);
            lvl0.push(norm(tri.map(|v| f.vertex_qpos(v as usize))));
        }
    }
    src.sort();
    lvl0.sort();
    assert_eq!(src, lvl0);
    // Decoded attributes are close to the source (positions within half a step, normals within ~1.5°).
    let mut by_q: HashMap<[u16; 3], usize> = HashMap::new();
    for (i, p) in mesh.positions.iter().enumerate() {
        by_q.insert(q(*p), i);
    }
    for v in 0..h.vertex_count as usize {
        let d = f.vertex(v);
        let s = by_q[&f.vertex_qpos(v)];
        for k in 0..3 {
            max_pos_err = max_pos_err.max((d.position[k] - mesh.positions[s][k]).abs() / h.pos_step[k]);
        }
        max_n_err = max_n_err.min(we_cluster::mesh::dot(d.normal, mesh.normals[s]));
        assert!((d.uv[0] - mesh.uvs[s][0]).abs() <= h.uv_step[0] * 0.51 + 1e-6);
    }
    assert!(max_pos_err <= 0.51, "position error {max_pos_err} steps");
    assert!(max_n_err.acos().to_degrees() < 1.5);

    // Level table: coarse first, contiguous ranges.
    let mut next_cluster = 0;
    let mut next_vertex = 0;
    for w in f.levels.windows(2) {
        assert!(w[0].level > w[1].level);
    }
    for l in &f.levels {
        assert_eq!(l.cluster_first, next_cluster);
        assert_eq!(l.vertex_first, next_vertex);
        next_cluster += l.cluster_count;
        next_vertex += l.vertex_count;
    }
    assert_eq!(next_cluster, h.cluster_count);
    assert_eq!(next_vertex, h.vertex_count);
    // Rejects garbage.
    assert!(WeclFile::parse(b"nope").is_err());
}

#[test]
fn glb_roundtrip() {
    let mesh = generate(Kind::Tree, 5_000, 3);
    let dir = std::env::temp_dir().join(format!("we-cluster-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("t.glb");
    we_cluster::gltf_io::write_glb(&mesh, &p).unwrap();
    let back = we_cluster::gltf_io::load_gltf(&p).unwrap();
    std::fs::remove_dir_all(&dir).ok();
    assert_eq!(back.positions, mesh.positions);
    assert_eq!(back.indices, mesh.indices);
    assert_eq!(back.uvs, mesh.uvs);
}

#[test]
fn streaming_prefix_cut_is_consistent() {
    // With only the coarse levels L_max..k loaded, the finest resident level acts as leaves; the cut
    // must still cover every resident path exactly once.
    let (_, f) = build(Kind::Terrain, 60_000);
    for k in 0..f.header.level_count as u8 {
        for v in views(&f, 40) {
            let sel: Vec<bool> = f.clusters.iter().map(|c| lod_selected_streaming(&v, c, 1.0, k)).collect();
            let cov = path_coverage(&f, &sel);
            for (i, c) in f.clusters.iter().enumerate() {
                if c.level == k {
                    assert_eq!(cov[i], (1, 1), "finest loaded {k}: cluster {i}");
                }
            }
            if k == 0 {
                let full: Vec<bool> = f.clusters.iter().map(|c| lod_selected(&v, c, 1.0)).collect();
                assert_eq!(sel, full);
            }
        }
    }
}

/// glTF materials survive `build`: one slot per material (per-vertex or per-cluster slots), factors in
/// the material section, the base colour PNG encoded into a 2-layer `.wetex` array next to the `.wecl`.
#[test]
fn gltf_materials_carried_through() {
    use we_cluster::material::{Material, write_material_textures};
    use we_cluster::tex::{Rgba8, TexOptions, parse_wetex};
    let dir = std::env::temp_dir().join(format!("we-mat-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // A rock with its upper half in material 1 (vertex slots), UVs from procgen.
    let mut mesh = we_cluster::procgen::generate(we_cluster::procgen::Kind::Rock, 8_000, 3);
    mesh.normals = we_cluster::mesh::compute_normals(&mesh.positions, &mesh.indices);
    let ny = mesh.positions.len();
    mesh.slots = (0..ny).map(|v| (mesh.positions[v][1] > 0.0) as u8).collect();
    // Split shared vertices at the slot border: every triangle takes the slot of its first vertex.
    let mut tris = mesh.indices.clone();
    for t in tris.chunks_exact_mut(3) {
        let s0 = mesh.slots[t[0] as usize];
        for k in 1..3 {
            if mesh.slots[t[k] as usize] != s0 {
                let v = t[k] as usize;
                mesh.positions.push(mesh.positions[v]);
                mesh.normals.push(mesh.normals[v]);
                mesh.uvs.push(mesh.uvs[v]);
                mesh.slots.push(s0);
                t[k] = (mesh.positions.len() - 1) as u32;
            }
        }
    }
    mesh.indices = tris;
    mesh.materials = vec![
        Material { name: "stone".into(), base_color: [0.5, 0.5, 0.5, 1.0], roughness: 0.8, metallic: 0.0, ..Default::default() },
        Material { name: "moss".into(), base_color: [0.2, 0.4, 0.1, 1.0], roughness: 1.0, metallic: 0.0, ..Default::default() },
    ];
    let png = dir.join("tex.png");
    let mut img = Rgba8::new(8, 8, [200, 100, 50, 255]);
    img.set(1, 1, [10, 20, 30, 255]);
    img.write_png(&png).unwrap();
    let glb = dir.join("m.glb");
    we_cluster::gltf_io::write_glb_materials(&mesh, &glb, &[Some(std::fs::read(&png).unwrap()), None]).unwrap();

    let mut back = we_cluster::gltf_io::load_gltf(&glb).unwrap();
    assert_eq!(back.materials.len(), 2);
    assert_eq!(back.materials[1].base_color, [0.2, 0.4, 0.1, 1.0]);
    assert_eq!(back.materials[0].images[0].as_ref().unwrap(), &img);
    assert!(back.materials[1].images[0].is_none());
    assert!(back.slots.iter().any(|&s| s == 1) && back.slots.iter().any(|&s| s == 0));
    let mut names: [String; 4] = Default::default();
    let tex = write_material_textures(&dir, "m", &back.materials, 2048, &TexOptions { quality: 0, threads: 1 }, &mut names).unwrap();
    assert_eq!(names[0], "m.base.wetex");
    assert!(names[1].is_empty() && tex.get("normal").is_none());
    back.texture_names = names;
    let (bytes, _) = build_wecl(&mut back, &BuildOptions::default()).unwrap();
    let f = WeclFile::parse(&bytes).unwrap();
    assert_eq!(f.header.version, 3);
    let t = f.materials.as_ref().unwrap();
    assert_eq!(t.textures[0], "m.base.wetex");
    assert_eq!(t.slots[0].roughness, 0.8);
    let m = parse_wetex(&std::fs::read_to_string(dir.join("m.base.wetex")).unwrap()).unwrap();
    assert!(m.iter().any(|(k, v)| k == "layers" && v == "2"));
    // Every stored triangle keeps one slot: decode the slots of the cut at the finest level.
    let per_cluster = f.header.flags & we_cluster::format::FLAG_CLUSTER_SLOTS != 0;
    let mut seen = [false; 2];
    for c in f.clusters.iter().filter(|c| c.level == 0) {
        for tri in 0..c.triangle_count as usize {
            let v = f.triangle(c, tri);
            let s = if per_cluster { (c.flags >> we_cluster::format::CLUSTER_SLOT_SHIFT) as usize } else { f.vertex(v[0] as usize).slot as usize };
            seen[s.min(1)] = true;
            if !per_cluster {
                assert!(v.iter().all(|&x| f.vertex(x as usize).slot as usize == s), "mixed slots in a triangle");
            }
        }
    }
    assert_eq!(seen, [true, true]);
    std::fs::remove_dir_all(&dir).ok();
}
