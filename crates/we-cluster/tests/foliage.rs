//! Foliage branch of the cluster DAG: classification, area-preserving thinning, impostor root,
//! `.wecl` v2 (and v1 still written/read for meshes without foliage).
//! The generic DAG/cut tests in `tests/cut.rs` also run on the tree (with its foliage branch).
#![allow(clippy::chunks_exact_to_as_chunks)]

use we_cluster::cut::{View, cut_triangles, lod_selected, lod_selected_streaming, path_coverage, select_cut};
use we_cluster::foliage::{FLAG_FOLIAGE, FLAG_IMPOSTOR, FoliageHint, FoliageOptions, classify};
use we_cluster::format::{CLUSTER_SLOT_SHIFT, ERROR_INFINITE, FLAG_CLUSTER_SLOTS, HEADER_BYTES, HEADER_BYTES_V2, WeclFile};
use we_cluster::impostor::{self, hemi_oct_decode, hemi_oct_encode, ortho_coverage};
use we_cluster::mesh::{add, cross, length, normalize_or, scale, sub};
use we_cluster::procgen::{Kind, Rng, generate};
use we_cluster::{BuildOptions, ClusterDag, SourceMesh, build_wecl, gltf_io};

/// The impostor of the crown alone (no card of the whole model, `tests/card.rs`).
fn crown_only() -> BuildOptions {
    let mut o = BuildOptions::default();
    o.card.enabled = false;
    o
}

fn build(kind: Kind, tris: usize, opts: &BuildOptions) -> (SourceMesh, WeclFile, ClusterDag) {
    let mut mesh = generate(kind, tris, 7);
    let (bytes, dag) = build_wecl(&mut mesh, opts).unwrap();
    (mesh, WeclFile::parse(&bytes).unwrap(), dag)
}

/// Triangles of the given clusters as a standalone mesh (decoded positions) + triangle list.
fn decode(f: &WeclFile, clusters: impl Iterator<Item = usize>) -> (SourceMesh, Vec<u32>) {
    let mut m = SourceMesh::default();
    let mut tris = Vec::new();
    for ci in clusters {
        let c = &f.clusters[ci];
        for t in 0..c.triangle_count as usize {
            for v in f.triangle(c, t) {
                m.positions.push(f.vertex(v as usize).position);
                tris.push((m.positions.len() - 1) as u32);
            }
        }
    }
    (m, tris)
}

#[test]
fn classification_finds_cards_only_in_the_tree() {
    let opts = FoliageOptions::default();
    let tree = generate(Kind::Tree, 60_000, 3);
    let c = classify(&tree, &opts, 128);
    // procgen tree: ~55 % of triangles are 2-triangle leaf cards, the rest are bark tubes.
    let leaves = c.foliage_triangles();
    // (At this low detail a few thin twig tubes are ≤ 8 triangles and count as cards too.)
    let quads = c.cards.iter().filter(|k| k.len() == 2).count();
    assert!(quads as f64 >= 0.97 * c.cards.len() as f64, "{quads} quads of {} cards", c.cards.len());
    assert!((leaves as f64 / tree.triangle_count() as f64 - 0.55).abs() < 0.1, "{leaves} foliage of {}", tree.triangle_count());
    assert_eq!(leaves + c.solid.len(), tree.triangle_count());
    for kind in [Kind::Rock, Kind::Terrain] {
        let m = generate(kind, 30_000, 3);
        assert!(classify(&m, &opts, 128).cards.is_empty(), "{kind:?} has no cards");
    }
    // Hints: forcing solid removes the branch; disabled → nothing.
    let mut forced = tree.clone();
    forced.foliage_hints = vec![FoliageHint::Solid; forced.triangle_count()];
    assert!(classify(&forced, &opts, 128).cards.is_empty());
    assert!(classify(&tree, &FoliageOptions { enabled: false, ..opts.clone() }, 128).cards.is_empty());
}

/// 300 big (non-card-sized) quads: auto classification says solid, a name glob / extras say foliage.
fn big_quads() -> SourceMesh {
    let mut m = SourceMesh::default();
    let mut rng = Rng::new(5);
    for _ in 0..300 {
        let c = [rng.range(-1.0, 1.0), rng.range(-1.0, 1.0), rng.range(-1.0, 1.0)];
        let n = normalize_or([rng.range(-1.0, 1.0), rng.range(-1.0, 1.0), rng.range(-1.0, 1.0)], [0.0, 1.0, 0.0]);
        let t1 = normalize_or(cross(n, [0.3, 0.1, 0.9]), [1.0, 0.0, 0.0]);
        let t2 = cross(n, t1);
        let base = m.positions.len() as u32;
        for (u, v) in [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            m.positions.push(add(c, add(scale(t1, u * 0.4), scale(t2, v * 0.4))));
            m.normals.push(n);
            m.uvs.push([u * 0.5 + 0.5, v * 0.5 + 0.5]);
        }
        m.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    m
}

#[test]
fn gltf_names_and_extras_force_foliage() {
    let dir = std::env::temp_dir().join(format!("we-cluster-foliage-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let opts = FoliageOptions::default();
    let m = big_quads();
    let p = dir.join("leaves.glb");
    gltf_io::write_glb_named(&m, &p, Some("Leaves_Oak"), None).unwrap();
    let auto = gltf_io::load_gltf(&p).unwrap();
    assert!(classify(&auto, &opts, 128).cards.is_empty(), "big quads are not cards by size");
    let named = gltf_io::load_gltf_with(&p, &["Leaves_*".to_string()]).unwrap();
    assert_eq!(classify(&named, &opts, 128).cards.len(), 300);
    assert!(classify(&gltf_io::load_gltf_with(&p, &["Bark*".to_string()]).unwrap(), &opts, 128).cards.is_empty());
    let q = dir.join("extras.glb");
    gltf_io::write_glb_named(&m, &q, None, Some(r#"{"we_foliage":true}"#)).unwrap();
    assert_eq!(classify(&gltf_io::load_gltf(&q).unwrap(), &opts, 128).cards.len(), 300);
    // extras false wins over a matching name.
    gltf_io::write_glb_named(&m, &q, Some("Leaves_Oak"), Some(r#"{"we_foliage":false}"#)).unwrap();
    assert!(classify(&gltf_io::load_gltf_with(&q, &["Leaves*".to_string()]).unwrap(), &opts, 128).cards.is_empty());
    std::fs::remove_dir_all(&dir).ok();
    assert!(gltf_io::glob_match("*leaf*", "big_leaf_02") && gltf_io::glob_match("a?c", "abc") && !gltf_io::glob_match("a*d", "abc"));
}

#[test]
fn thinning_preserves_area_and_halves_cards() {
    let (_, f, dag) = build(Kind::Tree, 100_000, &crown_only());
    let st = dag.foliage_stats.as_ref().expect("tree has a foliage branch");
    assert_eq!(f.header.foliage_triangles as usize, st.triangles);
    assert!(st.levels.len() >= 3, "thinning levels: {:?}", st.levels);
    let a0 = st.levels[0].1;
    for (k, w) in st.levels.windows(2).enumerate() {
        // Exactly the same total card area on every level (up to float summation).
        assert!((w[1].1 / a0 - 1.0).abs() < 1e-3, "level {}: area {} vs {a0}", k + 1, w[1].1);
        // Half the cards (rounded up per group).
        let ratio = w[1].0 as f64 / w[0].0 as f64;
        assert!((0.5..0.53).contains(&ratio), "level {}: {} -> {} cards", k + 1, w[0].0, w[1].0);
        // Error grows level by level.
        if k + 2 < st.levels.len() {
            assert!(st.levels[k + 1].2 >= w[0].2, "error median not monotonic: {:?}", st.levels);
        }
    }
    // Every foliage cluster is flagged; exactly one impostor cluster, a DAG root.
    let imp: Vec<_> = f.clusters.iter().filter(|c| c.flags & FLAG_IMPOSTOR != 0).collect();
    assert_eq!(imp.len(), 1);
    assert_eq!(imp[0].parent.error, ERROR_INFINITE);
    assert!(imp[0].flags & FLAG_FOLIAGE != 0 && imp[0].triangle_count == 2);
    let info = f.impostor.as_ref().unwrap();
    assert_eq!(&f.clusters[info.cluster_first as usize], imp[0]);
    assert_eq!(info.cluster_count, 1);
    let foliage_src: u64 = f.clusters.iter().filter(|c| c.level == 0 && c.flags & 3 != 0).map(|c| c.triangle_count as u64).sum();
    assert_eq!(foliage_src as usize, st.triangles);
    // Foliage clusters pack 63 quads (255 vertices): fill ~98 % on thinned levels.
    let lvl1: Vec<_> = f.clusters.iter().filter(|c| c.level == 1 && c.flags & 3 == FLAG_FOLIAGE).collect();
    let fill = lvl1.iter().map(|c| c.triangle_count as f64).sum::<f64>() / (lvl1.len() as f64 * 128.0);
    assert!(fill > 0.9, "foliage cluster fill {fill}");
}

#[test]
fn foliage_cut_is_consistent_and_streams() {
    let (_, f, _) = build(Kind::Tree, 60_000, &crown_only());
    let b = f.header.bounds;
    let c = [b[0], b[1], b[2]];
    let mut rng = Rng::new(9);
    for i in 0..120 {
        let dir = normalize_or([rng.range(-1.0, 1.0), rng.range(-1.0, 1.0), rng.range(-1.0, 1.0)], [0.0, 0.0, 1.0]);
        let v = View::new(add(c, scale(dir, b[3] * 2f32.powf(rng.range(-2.0, 9.0)))), 1.0, [720.0, 1080.0][i % 2]);
        for t in [0.5f32, 1.0, 4.0] {
            let sel: Vec<bool> = f.clusters.iter().map(|c| lod_selected(&v, c, t)).collect();
            let cov = path_coverage(&f, &sel);
            for (k, cl) in f.clusters.iter().enumerate() {
                if cl.level == 0 {
                    assert_eq!(cov[k], (1, 1), "view {i} t {t}: source cluster {k} (flags {})", cl.flags);
                }
            }
        }
        for finest in [0u8, 2, 5] {
            let sel: Vec<bool> = f.clusters.iter().map(|c| lod_selected_streaming(&v, c, 1.0, finest)).collect();
            let cov = path_coverage(&f, &sel);
            for (k, cl) in f.clusters.iter().enumerate() {
                if cl.level == finest {
                    assert_eq!(cov[k], (1, 1), "streaming finest {finest}: cluster {k}");
                }
            }
        }
    }
}

#[test]
fn tree_triangles_fall_with_distance() {
    // The benchmark criterion (decision 0006): beyond ~4 R every doubling of the distance at least
    // halves the triangles; far away only the roots (trunk root + one impostor quad) are drawn.
    let (_, f, _) = build(Kind::Tree, 300_000, &crown_only());
    let b = f.header.bounds;
    let dir = normalize_or([0.35, 0.55, 1.0], [0.0, 0.0, 1.0]);
    let tris_at = |d: f32| {
        let v = View::new(add([b[0], b[1], b[2]], scale(dir, d * b[3])), 60f32.to_radians(), 1080.0);
        cut_triangles(&f, &select_cut(&f, &v, 1.0))
    };
    let ds = [1.5f32, 2.0, 4.0, 8.0, 16.0, 32.0, 64.0, 1e5];
    let t: Vec<u64> = ds.iter().map(|&d| tris_at(d)).collect();
    eprintln!("tree 300K: {:?}", ds.iter().zip(&t).collect::<Vec<_>>());
    assert!(t.windows(2).all(|w| w[1] <= w[0]), "not monotone {t:?}");
    for i in 2..6 {
        assert!(t[i] >= 2 * t[i + 1], "{} R -> {} R: {} -> {} triangles", ds[i], ds[i + 1], t[i], t[i + 1]);
    }
    let roots: u64 = f.clusters.iter().filter(|c| c.parent.error >= ERROR_INFINITE).map(|c| c.triangle_count as u64).sum();
    assert_eq!(*t.last().unwrap(), roots);
    assert!(roots <= 256);
}

#[test]
fn every_card_level_keeps_coverage() {
    // Orthographic coverage of each full foliage level vs the source cards, from several directions,
    // at a resolution where a source card is ~1 px: within 5 % on all levels the cut can select.
    let (_, f, _) = build(Kind::Tree, 200_000, &crown_only());
    let top = f.clusters.iter().filter(|c| c.flags & 3 == FLAG_FOLIAGE).map(|c| c.level).max().unwrap();
    let info = f.impostor.as_ref().unwrap();
    let (centre, radius) = (info.layout.centre, info.layout.radius);
    let dirs = [[0.35f32, 0.55, 1.0], [1.0, 0.1, 0.0], [-0.5, 0.9, -0.3], [0.0, 1.0, 0.0]].map(|d| normalize_or(d, [0.0, 1.0, 0.0]));
    let level = |l: u8| f.clusters.iter().enumerate().filter(move |(_, c)| c.level == l && c.flags & 3 == FLAG_FOLIAGE).map(|(i, _)| i);
    let (m0, t0) = decode(&f, level(0));
    for d in dirs {
        let c0 = ortho_coverage(&m0, &t0, centre, radius, d, 192);
        assert!(c0 > 0.1, "canopy covers {c0}");
        for l in 1..=top {
            let (m, t) = decode(&f, level(l));
            let c = ortho_coverage(&m, &t, centre, radius, d, 192);
            assert!((c / c0 - 1.0).abs() < 0.05, "level {l} dir {d:?}: coverage {c:.4} vs {c0:.4}");
        }
    }
}

#[test]
fn impostor_atlas_matches_canopy_coverage() {
    let (_, f, dag) = build(Kind::Tree, 100_000, &crown_only());
    let bake = dag.impostor.as_ref().unwrap();
    let l = &bake.layout;
    assert_eq!(bake.albedo.len() as u32, l.atlas_size() * l.atlas_size() * 4);
    // Each frame's mean alpha = the canopy's orthographic coverage from that frame's direction.
    let (m0, t0) = decode(&f, f.clusters.iter().enumerate().filter(|(_, c)| c.level == 0 && c.flags & 3 != 0).map(|(i, _)| i));
    for (i, j) in [(0u32, 0u32), (3, 4), (7, 7), (2, 6)] {
        let d = l.frame_dir(i, j);
        let mut sum = 0u64;
        for y in 0..l.tile {
            for x in 0..l.tile {
                sum += bake.albedo[(((j * l.tile + y) * l.atlas_size() + i * l.tile + x) * 4 + 3) as usize] as u64;
            }
        }
        let alpha = sum as f64 / 255.0 / (l.tile * l.tile) as f64;
        let cov = ortho_coverage(&m0, &t0, l.centre, l.radius, d, l.tile);
        assert!((alpha / cov - 1.0).abs() < 0.03, "frame ({i},{j}): alpha {alpha:.4} vs coverage {cov:.4}");
    }
    // Re-baking from the file (quantized positions) reproduces the atlas closely.
    let re = impostor::rebake(&f, l.tile).unwrap();
    let mean = |v: &[u8]| v.chunks_exact(4).map(|p| p[3] as f64).sum::<f64>() / (v.len() / 4) as f64;
    assert!((mean(&re.albedo) / mean(&bake.albedo) - 1.0).abs() < 0.01);
    assert_eq!(re.albedo_name, bake.albedo_name);
    // Frame directions round-trip through the hemi-octahedral mapping.
    for j in 0..l.grid {
        for i in 0..l.grid {
            let d = l.frame_dir(i, j);
            assert!((length(d) - 1.0).abs() < 1e-5 && d[1] >= 0.0);
            assert_eq!(l.nearest_frame(d), (i, j));
            let e = hemi_oct_encode(d);
            assert!(length(sub(hemi_oct_decode(e), d)) < 1e-5);
        }
    }
}

#[test]
fn wecl_v1_without_foliage_v2_with() {
    // Rock: no foliage → byte-identical to the v1 builder path (version 1, 128-byte header).
    let mut rock = generate(Kind::Rock, 20_000, 2);
    let (bytes, _) = build_wecl(&mut rock, &crown_only()).unwrap();
    let f = WeclFile::parse(&bytes).unwrap();
    assert_eq!((f.header.version, f.header.header_bytes as usize, f.header.levels_offset as usize), (1, HEADER_BYTES, HEADER_BYTES));
    assert!(f.impostor.is_none() && f.clusters.iter().all(|c| c.flags == 0));
    let mut rock2 = generate(Kind::Rock, 20_000, 2);
    rock2.remove_degenerate();
    rock2.ensure_normals();
    let dag = we_cluster::build_dag(&rock2, &crown_only()).unwrap();
    assert_eq!(we_cluster::format::encode(&rock2, &dag).unwrap(), bytes);

    // Tree: v3 (material slots per cluster: 0 bark, 1 leaf cards; no attribute section) with an impostor
    // section that round-trips; without slots v2; foliage off and no slots → v1 again.
    let (_, t, dag) = build(Kind::Tree, 30_000, &crown_only());
    assert_eq!((t.header.version, t.header.header_bytes as usize), (3, HEADER_BYTES_V2));
    assert!(t.header.flags & FLAG_CLUSTER_SLOTS != 0 && t.attr_words.is_empty());
    let slot = |c: &we_cluster::format::ClusterRecord| c.flags >> CLUSTER_SLOT_SHIFT;
    assert!(t.clusters.iter().filter(|c| c.flags & FLAG_FOLIAGE != 0).all(|c| slot(c) == 1));
    assert!(t.clusters.iter().filter(|c| c.flags & (FLAG_FOLIAGE | FLAG_IMPOSTOR) == 0).all(|c| slot(c) == 0));
    let mut plain = generate(Kind::Tree, 30_000, 7);
    plain.slots.clear();
    let (pb, _) = build_wecl(&mut plain, &crown_only()).unwrap();
    assert_eq!(WeclFile::parse(&pb).unwrap().header.version, 2);
    let info = t.impostor.as_ref().unwrap();
    assert_eq!(info.layout, dag.impostor.as_ref().unwrap().layout);
    assert!(info.albedo_name.ends_with(".albedo.wetex") && info.normal_name.ends_with(".normal.wetex"));
    assert_eq!(t.header.source_vertices as usize, generate(Kind::Tree, 30_000, 7).vertex_count());
    let mut no = crown_only();
    no.foliage.enabled = false;
    let mut plain = generate(Kind::Tree, 30_000, 7);
    plain.slots.clear();
    let (b1, _) = build_wecl(&mut plain, &no).unwrap();
    assert_eq!(WeclFile::parse(&b1).unwrap().header.version, 1);
    // Foliage off with slots: bark and cards share clusters -> per-vertex attribute words (v3).
    let (_, t3, _) = build(Kind::Tree, 30_000, &no);
    assert_eq!(t3.header.version, 3);
    assert_eq!(t3.attr_words.len(), t3.header.vertex_count as usize);
    assert!((0..t3.header.vertex_count as usize).any(|v| t3.vertex(v).slot == 1));

    // A corrupted impostor section is rejected, a truncated file too.
    let mut tree = generate(Kind::Tree, 30_000, 7);
    let (mut bytes, _) = build_wecl(&mut tree, &crown_only()).unwrap();
    let off = t.header.impostor_offset as usize;
    bytes[off..off + 4].copy_from_slice(&99u32.to_le_bytes());
    assert!(WeclFile::parse(&bytes).is_err());
    assert!(WeclFile::parse(&bytes[..HEADER_BYTES_V2 - 4]).is_err());
}

/// A 3 x 3 m patch of 600 tapered grass blades (4 segments = 8 triangles, 0.25-0.7 m tall, 3.5-7 cm wide).
fn grass_patch() -> SourceMesh {
    let mut m = SourceMesh::default();
    let mut rng = Rng::new(3);
    for _ in 0..600 {
        let (x, z) = (rng.range(-1.5, 1.5), rng.range(-1.5, 1.5));
        let a = rng.range(0.0, std::f32::consts::TAU);
        let (dx, dz) = (a.cos(), a.sin());
        let (h, w, bend) = (rng.range(0.25, 0.7), rng.range(0.035, 0.07), rng.range(0.1, 0.4));
        let base = m.positions.len() as u32;
        for s in 0..=4 {
            let t = s as f32 / 4.0;
            let off = bend * h * t * t;
            let half = w * (1.0 - t).powf(0.8) * 0.5 + 0.002;
            for sg in [-1.0f32, 1.0] {
                m.positions.push([x + dx * off - dz * half * sg, h * t, z + dz * off + dx * half * sg]);
                m.normals.push([0.0, 1.0, 0.0]);
                m.uvs.push([0.5 + 0.5 * sg, t]);
            }
        }
        for s in 0..4u32 {
            let q = base + s * 2;
            m.indices.extend_from_slice(&[q, q + 1, q + 3, q, q + 3, q + 2]);
        }
    }
    m.foliage_hints = vec![FoliageHint::Foliage; m.triangle_count()];
    m
}

#[test]
fn grass_blades_thin_to_wider_single_triangles() {
    // Default foliage: blades are long relative to the patch, `max_card_radius` stops at once (one level).
    let (_, dag) = build_wecl(&mut grass_patch(), &crown_only()).unwrap();
    assert_eq!(dag.foliage_stats.as_ref().unwrap().levels.len(), 1);
    // Blade mode (`--grass`): halves per level, total blade area kept, coarse levels are 1 triangle per blade,
    // heights unchanged (the patch does not grow taller), no impostor.
    let mut o = crown_only();
    o.foliage.blades = true;
    o.foliage.impostor = false;
    let src = grass_patch();
    let src_top = src.positions.iter().map(|p| p[1]).fold(0.0f32, f32::max);
    let (bytes, dag) = build_wecl(&mut src.clone(), &o).unwrap();
    let st = dag.foliage_stats.as_ref().unwrap();
    assert!(st.levels.len() >= 3, "{:?}", st.levels);
    let a0 = st.levels[0].1;
    for (k, l) in st.levels.iter().enumerate().skip(1) {
        assert!((l.1 / a0 - 1.0).abs() < 0.02, "level {k}: area {} vs {a0}", l.1);
    }
    let f = WeclFile::parse(&bytes).unwrap();
    let top = f.clusters.iter().map(|c| c.level).max().unwrap();
    let root: u32 = f.clusters.iter().filter(|c| c.level == top).map(|c| c.triangle_count as u32).sum();
    assert_eq!(root as usize, st.levels.last().unwrap().0, "one triangle per blade at the root");
    assert!(root >= 40 && root <= 160, "root {root} triangles");
    assert!(f.impostor.is_none());
    let (m, _) = decode(&f, 0..f.clusters.len());
    let max_y = m.positions.iter().map(|p| p[1]).fold(0.0f32, f32::max);
    assert!(max_y <= src_top + 1e-3, "blades grew taller: {max_y} > {src_top}");
}
