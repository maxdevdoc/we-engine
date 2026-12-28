//! Decision 0026 (fewer bytes before scene-ready): impostor atlases as `.wetex` with prebuilt mips, PNG atlases of
//! older files renamed in place, the terrain height grid (`.wehf`) built offline from the finest level.

#[path = "../../we-clusters-bevy/src/wecl_layout.rs"]
#[allow(dead_code)]
mod wecl_layout;

use we_cluster::format::{WeclFile, set_impostor_names};
use we_cluster::heightgrid::HeightGrid;
use we_cluster::impostor;
use we_cluster::procgen::{Kind, generate};
use we_cluster::tex::{TexOptions, parse_wetex};
use we_cluster::{BuildOptions, build_wecl, height_grid};

/// The impostor of the crown alone (no card of the whole model, `tests/card.rs`).
fn crown_only() -> BuildOptions {
    let mut o = BuildOptions::default();
    o.card.enabled = false;
    o
}

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("we-startbytes-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn small_tree() -> (Vec<u8>, we_cluster::ClusterDag) {
    let mut opts = crown_only();
    opts.foliage.impostor_grid = 4;
    opts.foliage.impostor_tile = 16;
    let mut mesh = generate(Kind::Tree, 20_000, 5);
    build_wecl(&mut mesh, &opts).unwrap()
}

#[test]
fn atlas_mips_are_box_filtered_down_to_one_texel_per_frame() {
    // 2 x 2 frames of 4 texels: levels 8, 4, 2 (= one texel per frame), not further.
    let mut px = vec![0u8; 8 * 8 * 4];
    for (k, p) in px.chunks_exact_mut(4).enumerate() {
        let (x, y) = (k % 8, k / 8);
        p.copy_from_slice(&[if x < 4 { 200 } else { 0 }, (x * 30) as u8, (y * 30) as u8, if (x + y) % 2 == 0 { 255 } else { 0 }]);
    }
    let m = impostor::atlas_mips(8, 8, &px, 4);
    assert_eq!(m.iter().map(|l| (l.w, l.h)).collect::<Vec<_>>(), vec![(8, 8), (4, 4), (2, 2)]);
    // frames never mix: the left frames keep red 200, the right ones 0; coverage of a checkerboard averages to 1/2
    for l in &m[1..] {
        for y in 0..l.h {
            for x in 0..l.w {
                let p = l.get(x, y);
                assert_eq!(p[0], if x < l.w / 2 { 200 } else { 0 });
                assert_eq!(p[3], 128);
            }
        }
    }
}

#[test]
fn impostor_atlas_is_written_as_wetex_with_prebuilt_mips() {
    let (bytes, dag) = small_tree();
    let b = dag.impostor.as_ref().expect("tree has an impostor");
    assert!(b.albedo_name.ends_with(".albedo.wetex") && b.normal_name.ends_with(".normal.wetex"));
    let f = WeclFile::parse(&bytes).unwrap();
    assert_eq!(f.impostor.as_ref().unwrap().albedo_name, b.albedo_name);
    let dir = tmp("atlas");
    impostor::write_atlas(&dir, b, &TexOptions { quality: 0, threads: 2 }).unwrap();
    let size = b.width();
    let mips = (b.layout.tile.trailing_zeros() + 1) as usize; // tile 16: 5 levels, the last one texel per frame
    for name in [&b.albedo_name, &b.normal_name] {
        let m = parse_wetex(&std::fs::read_to_string(dir.join(name)).unwrap()).unwrap();
        let get = |k: &str| m.iter().find(|(kk, _)| kk == k).map(|(_, v)| v.clone());
        assert_eq!(get("kind").as_deref(), Some("data"));
        assert_eq!(get("sampler").as_deref(), Some("clamp"));
        assert_eq!(get("alpha").as_deref(), Some("1"), "coverage / depth live in alpha: the ETC2 variant must keep it");
        assert_eq!(get("mips"), Some(mips.to_string()));
        for key in ["astc", "bc7", "etc2", "rgba"] {
            let data = std::fs::read(dir.join(get(key).unwrap())).unwrap();
            let r = ktx2::Reader::new(&data[..]).expect("valid ktx2");
            let h = r.header();
            assert_eq!((h.pixel_width, h.pixel_height, h.level_count as usize), (size, size, mips), "{key}");
            let lv: Vec<usize> = r.levels().map(|l| l.data.len()).collect();
            for (l, n) in lv.iter().enumerate() {
                let s = (size >> l) as usize;
                let expect = if key == "rgba" { s * s * 4 } else { s.div_ceil(4) * s.div_ceil(4) * 16 };
                assert_eq!(*n, expect, "{key} level {l}");
            }
        }
        // the uncompressed variant decodes UASTC of our own mips: the coverage of level 1 is the box average
        let rgba = std::fs::read(dir.join(get("rgba").unwrap())).unwrap();
        let r = ktx2::Reader::new(&rgba[..]).unwrap();
        let l1 = r.levels().nth(1).unwrap().data.to_vec();
        let px = if name == &b.albedo_name { &b.albedo } else { &b.normal_depth };
        let want = &impostor::atlas_mips(size, size, px, b.layout.tile)[1].px;
        // UASTC is lossy: coverage (albedo alpha, rgb constant) stays close; per-texel leaf normals + depth are noise
        // to a block coder (quality 0 here; `we-cluster` defaults to 1)
        let err = l1.iter().zip(want).map(|(a, b)| (*a as i32 - *b as i32).abs() as f64).sum::<f64>() / want.len() as f64;
        let limit = if name == &b.albedo_name { 1.0 } else { 12.0 };
        assert!(err < limit, "{name}: UASTC level 1 differs from the box mip by {err:.2} on average");
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn png_atlas_names_are_renamed_in_place() {
    let (bytes, _) = small_tree();
    let f = WeclFile::parse(&bytes).unwrap();
    let out = set_impostor_names(&bytes, "a-much-longer-name.impostor.albedo.wetex", "x.wetex").unwrap();
    let g = WeclFile::parse(&out).unwrap();
    let (i, j) = (f.impostor.as_ref().unwrap(), g.impostor.as_ref().unwrap());
    assert_eq!((j.albedo_name.as_str(), j.normal_name.as_str()), ("a-much-longer-name.impostor.albedo.wetex", "x.wetex"));
    assert_eq!((&i.layout, i.cluster_first, i.cluster_count), (&j.layout, j.cluster_first, j.cluster_count));
    assert_eq!(f.clusters, g.clusters);
    assert_eq!(f.vertex_words, g.vertex_words);
    assert_eq!(f.index_bytes, g.index_bytes);
    // `we build` still splits it, and the base carries the new names
    let (base, pages) = wecl_layout::split(&out, 1.0 / 16.0).unwrap().expect("streams");
    assert!(!pages.is_empty());
    assert_eq!(WeclFile::parse(&base).unwrap().impostor.unwrap().albedo_name, "a-much-longer-name.impostor.albedo.wetex");
    // a streaming base is refused (rename the source)
    assert!(set_impostor_names(&base, "a", "b").is_err());
}

#[test]
fn terrain_height_grid_matches_the_finest_level() {
    let mut mesh = generate(Kind::Terrain, 30_000, 2);
    let (bytes, _) = build_wecl(&mut mesh, &crown_only()).unwrap();
    let f = WeclFile::parse(&bytes).unwrap();
    let g = height_grid(&f).unwrap();
    assert!(g.n >= 16 && g.n <= 512 && g.h.iter().all(|v| v.is_finite()));
    // every finest-level vertex lies close to the grid (bilinear between nodes over a smooth procedural terrain)
    let l = f.levels.iter().find(|l| l.level == 0).unwrap();
    let span = f.header.bounds[3];
    let mut worst = 0.0f32;
    for v in l.vertex_first..l.vertex_first + l.vertex_count {
        let p = f.vertex(v as usize).position;
        worst = worst.max((g.height(p[0], p[2]) - p[1]).abs());
    }
    assert!(worst < span * 0.02, "grid off by {worst} (terrain radius {span})");
    // file round trip; the stream base (what `we build` ships) has no level 0, the .wehf replaces it
    let d = HeightGrid::decode(&g.encode()).unwrap();
    assert_eq!(d.n, g.n);
    let (base, _) = wecl_layout::split(&bytes, 1.0 / 16.0).unwrap().unwrap();
    assert!(WeclFile::parse(&base).unwrap().levels.iter().all(|l| l.level != 0));
}
