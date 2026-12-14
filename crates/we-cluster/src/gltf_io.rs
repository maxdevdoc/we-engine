//! glTF 2.0 input (all triangle primitives of the default scene, node transforms baked, merged
//! into one mesh) and a minimal `.glb` writer for generated test meshes.

use crate::foliage::FoliageHint;
use crate::material::{Material, SLOT_FLAG_DOUBLE_SIDED};
use crate::mesh::{SourceMesh, normalize_or};
use crate::tex::Rgba8;
use std::collections::HashMap;
use std::path::Path;

type Mat4 = [[f32; 4]; 4]; // column-major, as glTF

fn mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut r = [[0.0; 4]; 4];
    for c in 0..4 {
        for row in 0..4 {
            r[c][row] = (0..4).map(|k| a[k][row] * b[c][k]).sum();
        }
    }
    r
}

fn xform_point(m: &Mat4, p: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|r| m[0][r] * p[0] + m[1][r] * p[1] + m[2][r] * p[2] + m[3][r])
}

fn xform_normal(m: &Mat4, n: [f32; 3]) -> [f32; 3] {
    // Normal matrix = cofactor(M3) = det * M3^-T; its columns are c1×c2, c2×c0, c0×c1.
    use crate::mesh::{add, cross, dot, scale};
    let c = [0, 1, 2].map(|k| [m[k][0], m[k][1], m[k][2]]);
    let (x, y, z) = (cross(c[1], c[2]), cross(c[2], c[0]), cross(c[0], c[1]));
    let det = dot(c[0], x);
    let v = add(add(scale(x, n[0]), scale(y, n[1])), scale(z, n[2]));
    normalize_or(if det < 0.0 { scale(v, -1.0) } else { v }, n)
}

/// Loads a `.glb` / `.gltf` (buffers embedded in GLB or as relative `.bin` files).
pub fn load_gltf(path: &Path) -> Result<SourceMesh, String> {
    load_gltf_with(path, &[])
}

/// `*` / `?` glob match (case-sensitive).
pub fn glob_match(pattern: &str, s: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), s.chars().collect());
    let (mut pi, mut ti, mut star, mut mark) = (0, 0, usize::MAX, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = pi;
            mark = ti;
            pi += 1;
        } else if star != usize::MAX {
            pi = star + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

/// `extras.we_foliage`: `true` → foliage, `false` → solid.
fn extras_hint(e: &gltf::json::Extras) -> Option<FoliageHint> {
    let raw = e.as_ref()?;
    let v: serde_json::Value = serde_json::from_str(raw.get()).ok()?;
    match v.get("we_foliage")?.as_bool()? {
        true => Some(FoliageHint::Foliage),
        false => Some(FoliageHint::Solid),
    }
}

/// Like [`load_gltf`], with foliage hints: primitives whose mesh, node or material name matches one
/// of `foliage_globs`, or that carry `extras: {"we_foliage": true}` on the primitive, mesh, node or
/// material, are foliage (`false` forces solid). Everything else is classified automatically.
pub fn load_gltf_with(path: &Path, foliage_globs: &[String]) -> Result<SourceMesh, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let gltf = gltf::Gltf::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut buffers: Vec<Vec<u8>> = Vec::new();
    for b in gltf.buffers() {
        let data = match b.source() {
            gltf::buffer::Source::Bin => gltf.blob.clone().ok_or("GLB has no BIN chunk")?,
            gltf::buffer::Source::Uri(uri) => {
                if uri.starts_with("data:") {
                    return Err("data: URIs are not supported; convert to .glb".into());
                }
                std::fs::read(dir.join(uri)).map_err(|e| format!("buffer {uri}: {e}"))?
            }
        };
        buffers.push(data);
    }

    let mut out = SourceMesh::default();
    let mut first = true;
    // glTF material index (None = default material) -> slot; decoded images by glTF image index.
    let mut slot_of: HashMap<Option<usize>, u8> = HashMap::new();
    let mut materials: Vec<Material> = Vec::new();
    let mut images: HashMap<usize, Option<Rgba8>> = HashMap::new();
    let has_materials = gltf.materials().len() > 0;
    let identity: Mat4 = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
    let roots: Vec<gltf::Node> = match gltf.default_scene().or_else(|| gltf.scenes().next()) {
        Some(s) => s.nodes().collect(),
        None => gltf.nodes().collect(),
    };
    let mut stack: Vec<(gltf::Node, Mat4)> = roots.into_iter().map(|n| (n, identity)).collect();
    while let Some((node, parent)) = stack.pop() {
        let world = mul(&parent, &node.transform().matrix());
        if let Some(mesh) = node.mesh() {
            for prim in mesh.primitives() {
                if prim.mode() != gltf::mesh::Mode::Triangles {
                    continue;
                }
                let reader = prim.reader(|b| buffers.get(b.index()).map(|v| v.as_slice()));
                let Some(pos) = reader.read_positions() else { continue };
                let positions: Vec<[f32; 3]> = pos.map(|p| xform_point(&world, p)).collect();
                let n = positions.len();
                let indices: Vec<u32> = match reader.read_indices() {
                    Some(i) => i.into_u32().collect(),
                    None => (0..n as u32).collect(),
                };
                let names = [mesh.name(), node.name(), prim.material().name()];
                let by_name = names.iter().flatten().any(|n| foliage_globs.iter().any(|g| glob_match(g, n)));
                let hint = [prim.extras(), mesh.extras(), node.extras(), prim.material().extras()]
                    .into_iter()
                    .find_map(extras_hint)
                    .unwrap_or(if by_name { FoliageHint::Foliage } else { FoliageHint::Auto });
                let ntri = indices.len() / 3;
                let mut part = SourceMesh { positions, indices, ..Default::default() };
                if hint != FoliageHint::Auto {
                    part.foliage_hints = vec![hint; ntri];
                }
                if let Some(nr) = reader.read_normals() {
                    part.normals = nr.map(|v| xform_normal(&world, v)).collect();
                }
                part.ensure_normals();
                if let Some(uv) = reader.read_tex_coords(0) {
                    part.uvs = uv.into_f32().collect();
                }
                if let Some(c) = reader.read_colors(0) {
                    part.colors = c.into_rgba_f32().collect();
                }
                if has_materials {
                    let gm = prim.material();
                    let key = gm.index();
                    let slot = match slot_of.get(&key) {
                        Some(&s) => s,
                        None => {
                            if materials.len() >= 255 {
                                return Err(format!("{}: more than 255 materials", path.display()));
                            }
                            materials.push(material_from(&gm, &buffers, dir, &mut images));
                            let s = (materials.len() - 1) as u8;
                            slot_of.insert(key, s);
                            s
                        }
                    };
                    part.slots = vec![slot; part.positions.len()];
                }
                if first {
                    out = part;
                    first = false;
                } else {
                    out.append(&part);
                }
            }
        }
        for c in node.children() {
            stack.push((c, world));
        }
    }
    if out.indices.is_empty() {
        return Err(format!("{}: no triangle primitives", path.display()));
    }
    out.remove_degenerate();
    out.materials = materials;
    if out.materials.len() <= 1 && out.slots.iter().all(|&s| s == 0) {
        out.slots.clear();
    }
    out.validate()?;
    Ok(out)
}

/// glTF metallic-roughness material -> slot (factors + decoded images; ORM packed from occlusion R and
/// metallicRoughness G/B). Only TEXCOORD_0 is supported; texture transforms are ignored.
fn material_from(m: &gltf::Material, buffers: &[Vec<u8>], dir: &Path, cache: &mut HashMap<usize, Option<Rgba8>>) -> Material {
    let pbr = m.pbr_metallic_roughness();
    let mut image = |t: gltf::texture::Texture| -> Option<Rgba8> {
        let img = t.source();
        cache
            .entry(img.index())
            .or_insert_with(|| {
                let bytes = match img.source() {
                    gltf::image::Source::View { view, .. } => {
                        let b = buffers.get(view.buffer().index())?;
                        b.get(view.offset()..view.offset() + view.length())?.to_vec()
                    }
                    gltf::image::Source::Uri { uri, .. } => {
                        if uri.starts_with("data:") {
                            eprintln!("warning: data: URI images are not supported; convert to .glb");
                            return None;
                        }
                        std::fs::read(dir.join(uri)).map_err(|e| eprintln!("warning: image {uri}: {e}")).ok()?
                    }
                };
                Rgba8::decode(&bytes).map_err(|e| eprintln!("warning: image {}: {e}", img.index())).ok()
            })
            .clone()
    };
    let base = pbr.base_color_texture().and_then(|t| image(t.texture()));
    let normal = m.normal_texture().and_then(|t| image(t.texture()));
    let mr = pbr.metallic_roughness_texture().and_then(|t| image(t.texture()));
    let occ = m.occlusion_texture().and_then(|t| image(t.texture()));
    let emissive = m.emissive_texture().and_then(|t| image(t.texture()));
    let orm = match (occ, mr) {
        (None, None) => None,
        (o, r) => {
            let w = o.as_ref().map_or(0, |i| i.w).max(r.as_ref().map_or(0, |i| i.w));
            let h = o.as_ref().map_or(0, |i| i.h).max(r.as_ref().map_or(0, |i| i.h));
            let o = o.map(|i| i.resized(w, h, false));
            let r = r.map(|i| i.resized(w, h, false));
            let mut out = Rgba8::new(w, h, [255; 4]);
            for y in 0..h {
                for x in 0..w {
                    let oc = o.as_ref().map_or(255, |i| i.get(x, y)[0]);
                    let rm = r.as_ref().map_or([255; 4], |i| i.get(x, y));
                    out.set(x, y, [oc, rm[1], rm[2], 255]);
                }
            }
            Some(out)
        }
    };
    let cutoff = match m.alpha_mode() {
        gltf::material::AlphaMode::Mask => m.alpha_cutoff().unwrap_or(0.5).max(1e-3),
        _ => 0.0,
    };
    let e = m.emissive_factor();
    Material {
        name: m.name().unwrap_or_default().to_string(),
        base_color: pbr.base_color_factor(),
        emissive: e,
        alpha_cutoff: cutoff,
        roughness: pbr.roughness_factor(),
        metallic: pbr.metallic_factor(),
        reflectance: 0.5,
        normal_scale: m.normal_texture().map_or(1.0, |t| t.scale()),
        occlusion_strength: m.occlusion_texture().map_or(1.0, |t| t.strength()),
        uv_scale: 1.0,
        flags: if m.double_sided() { SLOT_FLAG_DOUBLE_SIDED } else { 0 },
        images: [base, normal, orm, emissive],
    }
}

/// Writes a single-primitive `.glb` (positions, normals, uv0 if present, u32 indices).
pub fn write_glb(mesh: &SourceMesh, path: &Path) -> Result<(), String> {
    write_glb_named(mesh, path, None, None)
}

/// Writes a `.glb` with one primitive per material slot of `mesh` (`mesh.slots` per vertex) and a
/// glTF material per slot: factors from `mesh.materials`, base colour image (PNG bytes) embedded when
/// given. For tests and tools (round trip of the material path of `we-cluster build`).
pub fn write_glb_materials(mesh: &SourceMesh, path: &Path, base_png: &[Option<Vec<u8>>]) -> Result<(), String> {
    use serde_json::json;
    let mut bin: Vec<u8> = Vec::new();
    let mut views = vec![];
    let mut push = |bin: &mut Vec<u8>, data: &[u8], target: Option<u32>| -> usize {
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let mut v = json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": data.len()});
        if let Some(t) = target {
            v["target"] = json!(t);
        }
        views.push(v);
        bin.extend_from_slice(data);
        views.len() - 1
    };
    let f32s = |v: &[[f32; 3]]| v.iter().flatten().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>();
    let n = mesh.positions.len();
    let (lo, hi) = mesh.aabb();
    let pv = push(&mut bin, &f32s(&mesh.positions), Some(34962));
    let nv = push(&mut bin, &f32s(&mesh.normals), Some(34962));
    let uv = push(&mut bin, &mesh.uvs.iter().flatten().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>(), Some(34962));
    let mut accessors = vec![
        json!({"bufferView": pv, "componentType": 5126, "count": n, "type": "VEC3", "min": lo, "max": hi}),
        json!({"bufferView": nv, "componentType": 5126, "count": n, "type": "VEC3"}),
        json!({"bufferView": uv, "componentType": 5126, "count": n, "type": "VEC2"}),
    ];
    let slot_of = |v: u32| mesh.slots.get(v as usize).copied().unwrap_or(0) as usize;
    let (mut prims, mut materials, mut images, mut textures) = (vec![], vec![], vec![], vec![]);
    for (k, m) in mesh.materials.iter().enumerate() {
        let idx: Vec<u32> = mesh.indices.chunks_exact(3).filter(|t| slot_of(t[0]) == k).flatten().copied().collect();
        let iv = push(&mut bin, &idx.iter().flat_map(|i| i.to_le_bytes()).collect::<Vec<u8>>(), Some(34963));
        accessors.push(json!({"bufferView": iv, "componentType": 5125, "count": idx.len(), "type": "SCALAR"}));
        prims.push(json!({"attributes": {"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2}, "indices": accessors.len() - 1, "material": k}));
        let mut pbr = json!({"baseColorFactor": m.base_color, "metallicFactor": m.metallic, "roughnessFactor": m.roughness});
        if let Some(Some(png)) = base_png.get(k) {
            let v = push(&mut bin, png, None);
            images.push(json!({"bufferView": v, "mimeType": "image/png"}));
            textures.push(json!({"source": images.len() - 1}));
            pbr["baseColorTexture"] = json!({"index": textures.len() - 1});
        }
        let mut mat = json!({"name": m.name, "pbrMetallicRoughness": pbr, "doubleSided": m.flags & crate::material::SLOT_FLAG_DOUBLE_SIDED != 0});
        if m.alpha_cutoff > 0.0 {
            mat["alphaMode"] = json!("MASK");
            mat["alphaCutoff"] = json!(m.alpha_cutoff);
        }
        materials.push(mat);
    }
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let doc = json!({
        "asset": {"version": "2.0", "generator": "we-cluster"}, "scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": prims}], "materials": materials, "images": images, "textures": textures,
        "buffers": [{"byteLength": bin.len()}], "bufferViews": views, "accessors": accessors,
    });
    let mut jb = serde_json::to_vec(&doc).map_err(|e| e.to_string())?;
    while !jb.len().is_multiple_of(4) {
        jb.push(b' ');
    }
    let total = 12 + 8 + jb.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(jb.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&jb);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    std::fs::write(path, out).map_err(|e| format!("{}: {e}", path.display()))
}

/// [`write_glb`] with an optional mesh name and raw JSON `extras` on the mesh (for tests/tools).
pub fn write_glb_named(mesh: &SourceMesh, path: &Path, name: Option<&str>, extras: Option<&str>) -> Result<(), String> {
    let mut bin: Vec<u8> = Vec::new();
    let mut views = Vec::new(); // (offset, len, target)
    let mut push = |bin: &mut Vec<u8>, data: &[u8], target: u32| {
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        views.push((bin.len(), data.len(), target));
        bin.extend_from_slice(data);
    };
    let f32s = |v: &[[f32; 3]]| v.iter().flatten().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>();
    push(&mut bin, &f32s(&mesh.positions), 34962);
    push(&mut bin, &f32s(&mesh.normals), 34962);
    if mesh.has_uvs() {
        push(&mut bin, &mesh.uvs.iter().flatten().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>(), 34962);
    }
    push(&mut bin, &mesh.indices.iter().flat_map(|i| i.to_le_bytes()).collect::<Vec<u8>>(), 34963);
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let (lo, hi) = mesh.aabb();
    let n = mesh.positions.len();
    let views_json: Vec<String> = views
        .iter()
        .map(|(o, l, t)| format!(r#"{{"buffer":0,"byteOffset":{o},"byteLength":{l},"target":{t}}}"#))
        .collect();
    let mut accessors = vec![
        format!(r#"{{"bufferView":0,"componentType":5126,"count":{n},"type":"VEC3","min":[{},{},{}],"max":[{},{},{}]}}"#, lo[0], lo[1], lo[2], hi[0], hi[1], hi[2]),
        format!(r#"{{"bufferView":1,"componentType":5126,"count":{n},"type":"VEC3"}}"#),
    ];
    let mut attrs = r#""POSITION":0,"NORMAL":1"#.to_string();
    if mesh.has_uvs() {
        accessors.push(format!(r#"{{"bufferView":2,"componentType":5126,"count":{n},"type":"VEC2"}}"#));
        attrs.push_str(r#","TEXCOORD_0":2"#);
    }
    let iview = views.len() - 1;
    let mut mesh_extra = String::new();
    if let Some(n) = name {
        mesh_extra.push_str(&format!("\"name\":{},", serde_json::to_string(n).unwrap()));
    }
    if let Some(e) = extras {
        mesh_extra.push_str(&format!("\"extras\":{e},"));
    }
    accessors.push(format!(r#"{{"bufferView":{iview},"componentType":5125,"count":{},"type":"SCALAR"}}"#, mesh.indices.len()));
    let json = format!(
        r#"{{"asset":{{"version":"2.0","generator":"we-cluster"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0}}],"meshes":[{{{mesh_extra}"primitives":[{{"attributes":{{{attrs}}},"indices":{}}}]}}],"buffers":[{{"byteLength":{}}}],"bufferViews":[{}],"accessors":[{}]}}"#,
        accessors.len() - 1,
        bin.len(),
        views_json.join(","),
        accessors.join(",")
    );
    let mut jb = json.into_bytes();
    while jb.len() % 4 != 0 {
        jb.push(b' ');
    }
    let total = 12 + 8 + jb.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(jb.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&jb);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    std::fs::write(path, out).map_err(|e| format!("{}: {e}", path.display()))
}
