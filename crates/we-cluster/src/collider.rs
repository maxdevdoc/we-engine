//! Collision mesh of a model (`build --collider` -> `<stem>.wecol`, decision 0035): the source geometry welded by
//! position and simplified to an absolute error, without leaves and grass. Doorways, floors and stairs stay.

use crate::foliage::FoliageHint;
use crate::mesh::SourceMesh;
use crate::wecol::ColliderData;
use meshopt::{SimplifyOptions, VertexDataAdapter};
use std::collections::HashMap;

/// `error`: how far (in model units, normally metres) the collision surface may be from the drawn one.
pub fn build_collider(mesh: &SourceMesh, error: f32) -> Result<ColliderData, String> {
    let mut ids: HashMap<[u32; 3], u32> = HashMap::new();
    let mut points: Vec<[f32; 3]> = Vec::new();
    let mut idx: Vec<u32> = Vec::new();
    for (t, tri) in mesh.indices.chunks_exact(3).enumerate() {
        if mesh.foliage_hints.get(t) == Some(&FoliageHint::Foliage) {
            continue;
        }
        let w: [u32; 3] = std::array::from_fn(|k| {
            let p = mesh.positions[tri[k] as usize];
            *ids.entry(p.map(|v| (v + 0.0).to_bits())).or_insert_with(|| {
                points.push(p);
                points.len() as u32 - 1
            })
        });
        if w[0] != w[1] && w[1] != w[2] && w[0] != w[2] {
            idx.extend(w);
        }
    }
    if idx.is_empty() {
        return Err("--collider: no solid triangles (all of the mesh is foliage)".into());
    }
    let adapter = VertexDataAdapter::new(meshopt::typed_to_bytes(&points), 12, 0).map_err(|e| e.to_string())?;
    let idx = meshopt::simplify(&idx, &adapter, 0, error.max(0.0), SimplifyOptions::ErrorAbsolute, None);
    // only the vertices still in use
    let mut to = vec![u32::MAX; points.len()];
    let mut used = Vec::new();
    let triangles = idx
        .chunks_exact(3)
        .map(|t| {
            std::array::from_fn(|k| {
                let v = t[k] as usize;
                if to[v] == u32::MAX {
                    to[v] = used.len() as u32;
                    used.push(points[v]);
                }
                to[v]
            })
        })
        .collect();
    Ok(ColliderData { points: used, triangles })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flat plate of `n` x `n` cells, 10 m wide, with a hole of one quarter in the middle.
    fn plate(n: usize, hint: FoliageHint) -> SourceMesh {
        let mut m = SourceMesh::default();
        for z in 0..=n {
            for x in 0..=n {
                m.positions.push([10.0 * x as f32 / n as f32, 0.0, 10.0 * z as f32 / n as f32]);
            }
        }
        let hole = n * 3 / 8..n * 5 / 8;
        for z in 0..n {
            for x in (0..n).filter(|x| !(hole.contains(x) && hole.contains(&z))) {
                let a = (z * (n + 1) + x) as u32;
                let b = a + n as u32 + 1;
                m.indices.extend([a, b, a + 1, a + 1, b, b + 1]);
                m.foliage_hints.extend([hint, hint]);
            }
        }
        m
    }

    #[test]
    fn simplifies_and_keeps_the_hole() {
        let m = plate(32, FoliageHint::Auto);
        let c = build_collider(&m, 0.02).unwrap();
        assert!(c.triangles.len() < 40, "{} of {}", c.triangles.len(), m.triangle_count());
        let area: f32 = c
            .triangles
            .iter()
            .map(|t| {
                let [a, b, d] = t.map(|i| c.points[i as usize]);
                0.5 * ((b[0] - a[0]) * (d[2] - a[2]) - (b[2] - a[2]) * (d[0] - a[0])).abs()
            })
            .sum();
        assert!((area - (100.0 - 6.25)).abs() < 0.5, "{area}");
    }

    #[test]
    fn leaves_are_not_walls() {
        let mut m = plate(8, FoliageHint::Solid);
        let solid = build_collider(&m, 0.0).unwrap();
        m.append(&plate(8, FoliageHint::Foliage));
        assert_eq!(build_collider(&m, 0.0).unwrap(), solid);
        assert!(build_collider(&plate(8, FoliageHint::Foliage), 0.0).is_err());
    }
}
