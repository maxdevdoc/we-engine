//! `.wecl` streaming layout (base + pages, ADR 0025): the split done by `we build` and the merge / evict done by
//! the runtime are byte functions in `we-clusters-bevy/src/wecl_layout.rs` (no Bevy); tested here on real DAGs.

#[path = "../../we-clusters-bevy/src/wecl_layout.rs"]
#[allow(dead_code)]
mod wecl_layout;

use we_cluster::cut::{View, lod_selected, lod_selected_streaming, path_coverage};
use we_cluster::format::WeclFile;
use we_cluster::mesh::{add, normalize_or, scale};
use we_cluster::procgen::{Kind, Rng, generate};
use we_cluster::{BuildOptions, build_wecl};

fn views(f: &WeclFile, n: usize) -> Vec<View> {
    let b = f.header.bounds;
    let mut rng = Rng::new(9);
    (0..n)
        .map(|i| {
            let dir = normalize_or([rng.range(-1.0, 1.0), rng.range(-1.0, 1.0), rng.range(-1.0, 1.0)], [0.0, 0.0, 1.0]);
            let d = b[3] * 2f32.powf(rng.range(-3.0, 8.0));
            View::new(add([b[0], b[1], b[2]], scale(dir, d)), 1.0, [720.0, 1080.0][i % 2])
        })
        .collect()
}

#[test]
fn split_merge_evict_round_trip() {
    for kind in [Kind::Terrain, Kind::Rock, Kind::Tree] {
        let mut mesh = generate(kind, 40_000, 3);
        let (full, _) = build_wecl(&mut mesh, &BuildOptions::default()).unwrap();
        let ff = WeclFile::parse(&full).unwrap();
        let (base, pages) = wecl_layout::split(&full, 1.0 / 16.0).unwrap().expect("something to stream");
        let s = wecl_layout::sections(&base).unwrap();
        let info = wecl_layout::stream_info(&base, &s).unwrap().unwrap();
        assert_eq!(info.levels.len(), ff.levels.len());
        assert_eq!(info.base_levels as usize, s.level_count as usize);
        assert_eq!(pages.len() + s.level_count as usize, ff.levels.len());
        // The base is a valid .wecl (the old parser reads it) with a small share of the bytes, all roots resident.
        let fb = WeclFile::parse(&base).unwrap();
        assert!(base.len() * 4 < full.len(), "{kind:?}: base {} of {}", base.len(), full.len());
        assert!(fb.clusters.iter().filter(|c| c.parent.error >= 3.0e38).count() == ff.clusters.iter().filter(|c| c.parent.error >= 3.0e38).count());
        assert_eq!(fb.impostor.is_some(), ff.impostor.is_some());
        // Every intermediate state is valid; its streaming cut covers every resident path exactly once.
        let mut cur = base.clone();
        let mut states = vec![cur.clone()];
        for (l, p) in &pages {
            assert_eq!(wecl_layout::sections(&cur).unwrap().level_count as usize, *l);
            cur = wecl_layout::rebuild(&cur, &info.levels, l + 1, Some(p), None).unwrap();
            let f = WeclFile::parse(&cur).unwrap();
            let finest = f.levels.last().unwrap().level as u8;
            for v in views(&f, 12) {
                let sel: Vec<bool> = f.clusters.iter().map(|c| lod_selected_streaming(&v, c, 1.0, finest)).collect();
                let cov = path_coverage(&f, &sel);
                for (i, c) in f.clusters.iter().enumerate() {
                    if c.level == finest {
                        assert_eq!(cov[i], (1, 1), "{kind:?} finest {finest}: cluster {i}");
                    }
                }
            }
            states.push(cur.clone());
        }
        // Fully streamed = the original sections bit for bit, and the same cut as the original file.
        let f = WeclFile::parse(&cur).unwrap();
        assert_eq!(f.clusters, ff.clusters);
        assert_eq!(f.vertex_words, ff.vertex_words);
        assert_eq!(f.index_bytes, ff.index_bytes);
        assert_eq!(f.attr_words, ff.attr_words);
        assert_eq!(f.levels, ff.levels);
        for v in views(&ff, 20) {
            let a: Vec<bool> = ff.clusters.iter().map(|c| lod_selected(&v, c, 1.0)).collect();
            let b: Vec<bool> = f.clusters.iter().map(|c| lod_selected_streaming(&v, c, 1.0, 0)).collect();
            assert_eq!(a, b);
        }
        // Evicting the finest level gives back the previous state byte for byte.
        for n in (s.level_count as usize..ff.levels.len()).rev() {
            cur = wecl_layout::rebuild(&cur, &info.levels, n, None, None).unwrap();
            assert_eq!(cur, states[n - s.level_count as usize], "{kind:?}: evict to {n}");
        }
        // A page of the wrong level is refused.
        assert!(wecl_layout::rebuild(&base, &info.levels, s.level_count as usize + 1, Some(&pages[1].1), None).is_err());
        // A base is not split again.
        assert!(wecl_layout::split(&base, 1.0 / 16.0).unwrap().is_none());
    }
}

#[test]
fn page_names() {
    assert_eq!(wecl_layout::page_name("tree-1.wecl", 3), "tree-1.L3.weclp");
}
