//! Model cards (decision 0039): who gets one, what is in the pictures, the outline and the file section.

use we_cluster::card::{self, OUTLINE_WORDS, STRIPS};
use we_cluster::material::Material;
use we_cluster::{BuildOptions, SourceMesh, WeclFile, build_wecl, procgen};

fn built(kind: procgen::Kind, tris: usize, tile: Option<u32>) -> (Vec<u8>, we_cluster::ClusterDag, SourceMesh) {
    let mut m = procgen::generate(kind, tris, 1);
    let mut o = BuildOptions::default();
    o.card.tile = tile;
    let (b, d) = build_wecl(&mut m, &o).unwrap();
    (b, d, m)
}

/// Left and right end of the outline of frame `f` at texel row `y` (centre), in texels.
fn span(words: &[u32], f: usize, y: f32, tile: f32) -> Option<(f32, f32)> {
    let b: Vec<f32> = words[f * OUTLINE_WORDS..][..OUTLINE_WORDS].iter().flat_map(|w| w.to_le_bytes()).map(|b| b as f32 / 255.0 * tile).collect();
    let k = (y - b[0]) / (b[1] - b[0]) * STRIPS as f32;
    if !(0.0..=STRIPS as f32).contains(&k) {
        return None;
    }
    let (i, t) = ((k as usize).min(STRIPS - 1), k - (k as usize).min(STRIPS - 1) as f32);
    let mix = |o: usize| b[o + i] * (1.0 - t) + b[o + i + 1] * t;
    Some((mix(2), mix(11)))
}

#[test]
fn outline_covers_every_drawn_texel_and_saves_area() {
    for (kind, tris, most) in [(procgen::Kind::Tree, 20_000, 0.75), (procgen::Kind::Rock, 20_000, 0.85)] {
        let (_, dag, _) = built(kind, tris, Some(64));
        let (b, c) = (dag.impostor.unwrap(), dag.card.unwrap());
        let (g, t, w) = (b.layout.grid as usize, b.layout.tile as usize, b.width() as usize);
        assert_eq!(c.outline.len(), g * g * OUTLINE_WORDS);
        let mut mean = 0.0;
        for f in 0..g * g {
            for y in 0..t {
                for x in 0..t {
                    if b.albedo[((f / g * t + y) * w + f % g * t + x) * 4 + 3] == 0 {
                        continue;
                    }
                    let (l, r) = span(&c.outline, f, y as f32 + 0.5, t as f32).unwrap_or_else(|| panic!("frame {f}: row {y} above or below the outline"));
                    assert!(l <= x as f32 + 0.01 && r >= x as f32 + 0.99, "frame {f}: texel {x},{y} outside {l}..{r}");
                }
            }
            mean += card::outline_area(&c.outline[f * OUTLINE_WORDS..][..OUTLINE_WORDS]) / (g * g) as f32;
        }
        assert!(mean > 0.1 && mean < most, "mean outline area {mean}");
    }
}

#[test]
fn section_round_trips_and_leaves_the_dag_alone() {
    let (bytes, dag, m) = built(procgen::Kind::Tree, 20_000, Some(16));
    let f = WeclFile::parse(&bytes).unwrap();
    let i = f.impostor.unwrap();
    assert_eq!(i.card, dag.card);
    assert_eq!((i.cluster_count, i.layout.tile), (0, 16));
    assert!(i.card.unwrap().error > 0.0);
    assert!(f.clusters.iter().all(|c| c.flags & we_cluster::foliage::FLAG_IMPOSTOR == 0));
    // the picture shows the trunk too: the sphere holds the whole model
    let far = m.indices.iter().map(|&v| we_cluster::mesh::length(we_cluster::mesh::sub(m.positions[v as usize], i.layout.centre))).fold(0.0, f32::max);
    assert!(far <= i.layout.radius * 1.001);
}

#[test]
fn ground_and_simple_models_have_no_card() {
    let mut m = procgen::generate(procgen::Kind::Terrain, 20_000, 1);
    m.positions.iter_mut().for_each(|p| p[1] *= 0.1);
    let (_, dag) = build_wecl(&mut m, &BuildOptions::default()).unwrap();
    assert!(dag.card.is_none() && dag.impostor.is_none());
    assert_eq!(dag.no_card, "flat");
    let (_, dag, _) = built(procgen::Kind::Rock, 60, None);
    assert_eq!(dag.no_card, "too simple");
}

/// A red box with a lamp: colour, normal, height and glow of the picture from the side.
#[test]
fn pictures_carry_the_models_own_colours() {
    let mut m = SourceMesh::default();
    for (slot, z) in [(0u8, 0.0f32), (1, 0.5)] {
        let s = if slot == 0 { 1.0 } else { 0.2 };
        for axis in 0..3 {
            for sign in [-1.0f32, 1.0] {
                let base = m.positions.len() as u32;
                for (u, v) in [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                    let mut p = [0.0f32; 3];
                    let mut n = [0.0f32; 3];
                    (p[axis], p[(axis + 1) % 3], p[(axis + 2) % 3]) = (sign * s, u * s, v * s);
                    n[axis] = sign;
                    p[2] += z * 2.0;
                    m.positions.push(p);
                    m.normals.push(n);
                    m.slots.push(slot);
                }
                let q = if sign > 0.0 { [0, 1, 2, 0, 2, 3] } else { [0, 2, 1, 0, 3, 2] };
                m.indices.extend(q.map(|i| base + i));
            }
        }
    }
    m.materials = vec![
        Material { base_color: [0.64, 0.04, 0.0, 1.0], roughness: 0.5, metallic: 0.0, ..Default::default() },
        Material { base_color: [0.0, 0.0, 0.0, 1.0], emissive: [4.0, 2.0, 0.0], roughness: 0.5, metallic: 0.0, ..Default::default() },
    ];
    let mut o = BuildOptions::default();
    o.card.tile = Some(32);
    let (_, dag) = build_wecl(&mut m, &o).unwrap();
    let (b, c) = (dag.impostor.unwrap(), dag.card.unwrap());
    // the frame that looks along -z most directly
    let (i, j) = b.layout.nearest_frame([0.0, 0.0, 1.0]);
    let at = |x: u32, y: u32| ((j * 32 + y) * b.width() + i * 32 + x) as usize * 4;
    let (lamp, wall) = (at(16, 16), at(12, 16));
    let near = |a: u8, b: f32| assert!((a as f32 / 255.0 - b).abs() < 0.05, "{a} is not {b}");
    near(b.albedo[wall], 0.8); // sqrt(0.64)
    near(b.albedo[wall + 1], 0.2);
    assert_eq!((b.albedo[wall + 3], b.normal_depth[wall + 3], b.normal_depth[lamp + 3]), (255, 0, 255));
    assert!(b.normal_depth[lamp + 2] > b.normal_depth[wall + 2], "the lamp stands out");
    assert!((c.emissive[0] - 4.0).abs() < 0.1 && (c.emissive[1] - 2.0).abs() < 0.1, "{:?}", c.emissive);
    assert_eq!((c.slot, c.metallic), (0, 0.0));
    // mips: coverage averaged, colour kept
    let mips = card::mips(&b);
    let last = mips[0].last().unwrap();
    assert_eq!((last.w, mips[0].len()), (b.layout.grid, 6));
    near(last.px[((j * last.w + i) * 4) as usize], 0.78);
}

#[test]
fn pictures_keep_the_occlusion_of_the_texture() {
    let orm = |r: u8| Some(we_cluster::tex::Rgba8 { w: 1, h: 1, px: vec![r, 255, 255, 255] });
    for (glow, want) in [([0.0; 3], 64u8), ([1.0; 3], 255)] {
        let mut m = procgen::generate(procgen::Kind::Rock, 20_000, 1);
        let mut s = Material { base_color: [1.0; 4], emissive: glow, ..Default::default() };
        s.images[2] = orm(64);
        m.materials = vec![s];
        let mut o = BuildOptions::default();
        o.card.tile = Some(16);
        let b = build_wecl(&mut m, &o).unwrap().1.impostor.unwrap();
        // alpha of the second atlas: occlusion, or where a glowing model glows
        for (a, n) in b.albedo.chunks_exact(4).zip(b.normal_depth.chunks_exact(4)).filter(|(a, _)| a[3] == 255) {
            assert_eq!(n[3], want, "coverage {}", a[3]);
        }
    }
}
