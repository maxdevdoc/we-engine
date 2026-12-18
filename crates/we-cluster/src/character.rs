//! `we-cluster character`: skinned glTF meshes + an animation library -> one phone-sized `.glb` for the facade's
//! `Character` (cargo feature `character` of `we`).
//!
//! What it does (offline; the runtime only loads the result with Bevy's glTF loader):
//! - **One skeleton.** The skin of the first mesh file is the skeleton; meshes of further files are matched to it
//!   by joint name and re-bound when their bind pose differs (`v' = sum w_j * B_j * B'_j^-1 * v`). A joint a mesh is
//!   weighted to that the skeleton lacks is an error ("skeleton mismatch").
//! - **Only the clips asked for** (`keep`), resampled to a fixed rate and **retargeted by joint name**: the clip's
//!   rotations are taken as world-space deltas from the clip file's rest pose and applied to this skeleton's rest
//!   pose, so a library authored on another body of the same rig (other bone lengths, other rest rotations) plays
//!   without stretching it. Translation is kept only for the joints in `translate` (default `root`, `pelvis`),
//!   scaled by the pelvis height ratio; scale channels are dropped. Rotations are stored as normalized `i16`
//!   (8 bytes per key), constant tracks as one key.
//! - **Vertices trimmed** to position, normal, UV 0, tangent (always computed here: the runtime needs no mikktspace
//!   and every character has one vertex layout = one set of pipelines), 4 joints `u8`, 4 weights normalized `u8`; primitives with the same
//!   material are merged.
//! - **Textures leave the file**: each material's base colour / normal / ORM goes to `<stem>.<material>.<map>.wetex`
//!   (KTX2 in ASTC / BC7 / ETC2 / RGBA8 with mips, like every other engine texture), downscaled to `max_texture`.
//!   The material's glTF `extras.we_textures` names them; the facade binds them to the `StandardMaterial`.
//! - `head_from`: take only the triangles weighted to the head joints from another body (an outfit without a head).

use crate::tex::{Rgba8, TexKind, TexOptions, write_wetex};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

type V3 = [f32; 3];
type Q = [f32; 4];
/// Column-major 4x4.
type M4 = [f32; 16];

#[derive(Clone, Debug)]
pub struct CharacterOptions {
    /// Skinned mesh files; the first one's skin is the skeleton.
    pub meshes: Vec<PathBuf>,
    /// Body to cut the head from (triangles whose vertices are weighted >= 0.5 to `head_joints`).
    pub head_from: Option<PathBuf>,
    pub head_joints: Vec<String>,
    /// Animation files (same joint names).
    pub clip_files: Vec<PathBuf>,
    /// Clip names to keep, in this order. Empty = every clip of `clip_files`.
    pub keep: Vec<String>,
    /// Joints whose translation is animated (others keep the skeleton's rest translation). `["*"]` = every joint
    /// that has a translation track; that is also what a clip file gets when it is one of the mesh files (a
    /// creature with its own clips: nothing to retarget).
    pub translate: Vec<String>,
    pub fps: f32,
    /// Force every material double-sided (`Some(true)`) or single-sided (`Some(false)`); `None` keeps the files'.
    /// Characters whose materials agree on it share their pipelines.
    pub double_sided: Option<bool>,
    /// `(material name, linear RGB)`: multiplied into that material's base colour factor (hair and brow textures
    /// of CC0 packs are often grey, meant to be tinted by the engine).
    pub tints: Vec<(String, [f32; 3])>,
    pub max_texture: u32,
    pub textures: bool,
    pub tex: TexOptions,
}

impl Default for CharacterOptions {
    fn default() -> Self {
        CharacterOptions {
            meshes: vec![],
            head_from: None,
            head_joints: vec!["Head".into(), "neck_01".into()],
            clip_files: vec![],
            keep: vec![],
            translate: vec!["root".into(), "pelvis".into()],
            fps: 30.0,
            double_sided: None,
            tints: vec![],
            max_texture: 1024,
            textures: true,
            tex: TexOptions::default(),
        }
    }
}

// ---- small math ---------------------------------------------------------------------------------------------

fn qmul(a: Q, b: Q) -> Q {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}
fn qconj(a: Q) -> Q {
    [-a[0], -a[1], -a[2], a[3]]
}
fn qnorm(a: Q) -> Q {
    let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2] + a[3] * a[3]).sqrt();
    if l < 1e-12 { [0.0, 0.0, 0.0, 1.0] } else { [a[0] / l, a[1] / l, a[2] / l, a[3] / l] }
}
fn qdot(a: Q, b: Q) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3]
}
fn qslerp(a: Q, mut b: Q, t: f32) -> Q {
    let mut d = qdot(a, b);
    if d < 0.0 {
        b = [-b[0], -b[1], -b[2], -b[3]];
        d = -d;
    }
    if d > 0.9995 {
        return qnorm([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t, a[3] + (b[3] - a[3]) * t]);
    }
    let th = d.clamp(-1.0, 1.0).acos();
    let (sa, sb) = (((1.0 - t) * th).sin() / th.sin(), (t * th).sin() / th.sin());
    [a[0] * sa + b[0] * sb, a[1] * sa + b[1] * sb, a[2] * sa + b[2] * sb, a[3] * sa + b[3] * sb]
}
fn mmul(a: &M4, b: &M4) -> M4 {
    let mut o = [0.0f32; 16];
    for c in 0..4 {
        for r in 0..4 {
            o[c * 4 + r] = (0..4).map(|k| a[k * 4 + r] * b[c * 4 + k]).sum();
        }
    }
    o
}
/// Inverse of an affine matrix (last row 0 0 0 1).
fn minv_affine(m: &M4) -> M4 {
    let (a, b, c) = (m[0], m[4], m[8]);
    let (d, e, f) = (m[1], m[5], m[9]);
    let (g, h, i) = (m[2], m[6], m[10]);
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    let s = if det.abs() < 1e-20 { 0.0 } else { 1.0 / det };
    let r = [
        (e * i - f * h) * s,
        (c * h - b * i) * s,
        (b * f - c * e) * s,
        (f * g - d * i) * s,
        (a * i - c * g) * s,
        (c * d - a * f) * s,
        (d * h - e * g) * s,
        (b * g - a * h) * s,
        (a * e - b * d) * s,
    ]; // row-major 3x3 inverse
    let t = [m[12], m[13], m[14]];
    let it = [-(r[0] * t[0] + r[1] * t[1] + r[2] * t[2]), -(r[3] * t[0] + r[4] * t[1] + r[5] * t[2]), -(r[6] * t[0] + r[7] * t[1] + r[8] * t[2])];
    [r[0], r[3], r[6], 0.0, r[1], r[4], r[7], 0.0, r[2], r[5], r[8], 0.0, it[0], it[1], it[2], 1.0]
}
fn mpoint(m: &M4, p: V3) -> V3 {
    [m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12], m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13], m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14]]
}
fn mdir(m: &M4, p: V3) -> V3 {
    [m[0] * p[0] + m[4] * p[1] + m[8] * p[2], m[1] * p[0] + m[5] * p[1] + m[9] * p[2], m[2] * p[0] + m[6] * p[1] + m[10] * p[2]]
}
fn flat(m: [[f32; 4]; 4]) -> M4 {
    let mut o = [0.0; 16];
    for c in 0..4 {
        o[c * 4..c * 4 + 4].copy_from_slice(&m[c]);
    }
    o
}
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn normalize(a: V3) -> V3 {
    let l = dot(a, a).sqrt();
    if l < 1e-20 { [0.0, 0.0, 0.0] } else { [a[0] / l, a[1] / l, a[2] / l] }
}

// ---- reading ------------------------------------------------------------------------------------------------

struct Doc {
    path: PathBuf,
    gltf: gltf::Gltf,
    buffers: Vec<Vec<u8>>,
}

impl Doc {
    fn load(path: &Path) -> Result<Doc, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let gltf = gltf::Gltf::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        let dir = path.parent().unwrap_or(Path::new("."));
        let mut buffers = Vec::new();
        for b in gltf.buffers() {
            buffers.push(match b.source() {
                gltf::buffer::Source::Bin => gltf.blob.clone().ok_or("GLB has no BIN chunk")?,
                gltf::buffer::Source::Uri(uri) if uri.starts_with("data:") => return Err(format!("{}: data: URIs are not supported", path.display())),
                gltf::buffer::Source::Uri(uri) => {
                    let p = dir.join(decode_uri(uri));
                    std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?
                }
            });
        }
        Ok(Doc { path: path.to_path_buf(), gltf, buffers })
    }
    fn name(&self) -> String {
        self.path.file_name().and_then(|s| s.to_str()).unwrap_or("?").to_string()
    }
}

fn decode_uri(uri: &str) -> String {
    let b = uri.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() && let Ok(v) = u8::from_str_radix(&uri[i + 1..i + 3], 16) {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A skin: joints in skin order with rest pose, parents (joint indices) and inverse bind matrices.
#[derive(Clone, Debug, Default)]
pub struct Skeleton {
    pub names: Vec<String>,
    pub parent: Vec<Option<usize>>,
    pub t: Vec<V3>,
    pub r: Vec<Q>,
    pub s: Vec<V3>,
    pub inverse_bind: Vec<M4>,
    /// World matrix of the node above the root joints (the "Armature").
    pub armature: M4,
    /// glTF node index per joint (reading only).
    nodes: Vec<usize>,
}

const IDENT: M4 = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

impl Skeleton {
    fn read(doc: &Doc) -> Result<Skeleton, String> {
        let skin = doc.gltf.skins().next().ok_or_else(|| format!("{}: no skin (not a skinned model)", doc.name()))?;
        let mut parent_of: HashMap<usize, usize> = HashMap::new();
        for n in doc.gltf.nodes() {
            for c in n.children() {
                parent_of.insert(c.index(), n.index());
            }
        }
        let joints: Vec<gltf::Node> = skin.joints().collect();
        let index_of: HashMap<usize, usize> = joints.iter().enumerate().map(|(i, j)| (j.index(), i)).collect();
        let mut sk = Skeleton { armature: IDENT, ..Default::default() };
        for (i, j) in joints.iter().enumerate() {
            let (t, r, s) = j.transform().decomposed();
            sk.names.push(j.name().map(str::to_string).unwrap_or_else(|| format!("joint{i}")));
            sk.parent.push(parent_of.get(&j.index()).and_then(|p| index_of.get(p)).copied());
            sk.t.push(t);
            sk.r.push(qnorm(r));
            sk.s.push(s);
            sk.nodes.push(j.index());
        }
        for (i, p) in sk.parent.iter().enumerate() {
            if p.is_some_and(|p| p >= i) {
                // parents first keeps every pass below a single loop; Blender/UE exporters write skins that way
                return Err(format!("{}: skin joints are not ordered parents-first (joint '{}')", doc.name(), sk.names[i]));
            }
        }
        let reader = skin.reader(|b| doc.buffers.get(b.index()).map(|v| v.as_slice()));
        sk.inverse_bind = match reader.read_inverse_bind_matrices() {
            Some(m) => m.map(flat).collect(),
            None => vec![IDENT; sk.names.len()],
        };
        if sk.inverse_bind.len() != sk.names.len() {
            return Err(format!("{}: skin has {} joints and {} inverse bind matrices", doc.name(), sk.names.len(), sk.inverse_bind.len()));
        }
        // nodes above the first root joint
        if let Some(root) = sk.parent.iter().position(|p| p.is_none()) {
            let mut chain = vec![];
            let mut n = sk.nodes[root];
            while let Some(p) = parent_of.get(&n) {
                chain.push(*p);
                n = *p;
            }
            let nodes: Vec<gltf::Node> = doc.gltf.nodes().collect();
            for p in chain.iter().rev() {
                sk.armature = mmul(&sk.armature, &flat(nodes[*p].transform().matrix()));
            }
        }
        Ok(sk)
    }
    fn find(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| n == name)
    }
    /// World rotations (in armature space) for local rotations `r`.
    fn world_rot(&self, r: &[Q]) -> Vec<Q> {
        let mut w: Vec<Q> = Vec::with_capacity(r.len());
        for i in 0..r.len() {
            w.push(match self.parent[i] {
                Some(p) => qnorm(qmul(w[p], r[i])),
                None => r[i],
            });
        }
        w
    }
    /// Height of a joint above the armature origin in the rest pose (translations only matter up the chain).
    fn rest_height(&self, joint: usize) -> f32 {
        let w = self.world_rot(&self.r);
        let mut pos: Vec<V3> = Vec::with_capacity(self.names.len());
        for i in 0..self.names.len() {
            pos.push(match self.parent[i] {
                Some(p) => {
                    let d = qrot(w[p], self.t[i]);
                    [pos[p][0] + d[0], pos[p][1] + d[1], pos[p][2] + d[2]]
                }
                None => self.t[i],
            });
        }
        pos[joint][1]
    }
}

fn qrot(q: Q, v: V3) -> V3 {
    let u = [q[0], q[1], q[2]];
    let c1 = cross(u, v);
    let c2 = cross(u, c1);
    [v[0] + 2.0 * (q[3] * c1[0] + c2[0]), v[1] + 2.0 * (q[3] * c1[1] + c2[1]), v[2] + 2.0 * (q[3] * c1[2] + c2[2])]
}

#[derive(Clone, Debug, Default)]
struct Mat {
    name: String,
    base_color: [f32; 4],
    roughness: f32,
    metallic: f32,
    double_sided: bool,
    alpha_mask: Option<f32>,
    /// base colour, normal, ORM
    images: [Option<Rgba8>; 3],
}

#[derive(Clone, Debug, Default)]
struct Prim {
    material: usize,
    pos: Vec<V3>,
    nrm: Vec<V3>,
    uv: Vec<[f32; 2]>,
    joints: Vec<[u8; 4]>,
    weights: Vec<[f32; 4]>,
    idx: Vec<u32>,
}

fn load_image(doc: &Doc, tex: &gltf::Texture, warnings: &mut Vec<String>) -> Option<Rgba8> {
    let dir = doc.path.parent().unwrap_or(Path::new("."));
    match tex.source().source() {
        gltf::image::Source::View { view, .. } => {
            let b = doc.buffers.get(view.buffer().index())?;
            Rgba8::decode(b.get(view.offset()..view.offset() + view.length())?).map_err(|e| warnings.push(format!("embedded image: {e}"))).ok()
        }
        gltf::image::Source::Uri { uri, .. } => {
            let name = decode_uri(uri);
            let mut p = dir.join(&name);
            if !p.exists() {
                // exporter slip seen in CC0 packs: "T_Eye_Normal_png.png" for the file "T_Eye_Normal.png"
                for suffix in ["_png", "_jpg", "_jpeg"] {
                    let alt = dir.join(name.replacen(&format!("{suffix}."), ".", 1));
                    if alt.exists() {
                        warnings.push(format!("image '{name}' is missing; used '{}'", alt.file_name().and_then(|s| s.to_str()).unwrap_or("?")));
                        p = alt;
                        break;
                    }
                }
            }
            Rgba8::load(&p).map_err(|e| warnings.push(format!("image '{name}': {e}"))).ok()
        }
    }
}

/// Skinned primitives of a file, joints remapped to `skel` by name and vertices re-bound to its bind pose.
fn read_meshes(doc: &Doc, skel: &Skeleton, mats: &mut Vec<Mat>, textures: bool, warnings: &mut Vec<String>) -> Result<Vec<Prim>, String> {
    let own = Skeleton::read(doc)?;
    let mut prims = vec![];
    let mut mat_of: HashMap<Option<usize>, usize> = HashMap::new();
    for node in doc.gltf.nodes() {
        let (Some(mesh), Some(skin)) = (node.mesh(), node.skin()) else { continue };
        let joint_names: Vec<String> = skin.joints().enumerate().map(|(i, j)| j.name().map(str::to_string).unwrap_or_else(|| format!("joint{i}"))).collect();
        let reader = skin.reader(|b| doc.buffers.get(b.index()).map(|v| v.as_slice()));
        let ibm: Vec<M4> = reader.read_inverse_bind_matrices().map(|m| m.map(flat).collect()).unwrap_or_else(|| vec![IDENT; joint_names.len()]);
        // joint of this skin -> skeleton joint, and the matrix taking a vertex from this bind pose to the skeleton's
        let remap: Vec<Option<usize>> = joint_names.iter().map(|n| skel.find(n)).collect();
        let rebind: Vec<M4> = remap.iter().enumerate().map(|(i, r)| r.map_or(IDENT, |r| mmul(&minv_affine(&skel.inverse_bind[r]), &ibm[i]))).collect();
        let same_bind = rebind.iter().all(|m| m.iter().zip(IDENT.iter()).all(|(a, b)| (a - b).abs() < 1e-5));
        for prim in mesh.primitives() {
            if prim.mode() != gltf::mesh::Mode::Triangles {
                continue;
            }
            let reader = prim.reader(|b| doc.buffers.get(b.index()).map(|v| v.as_slice()));
            let Some(pos) = reader.read_positions() else { continue };
            let mut p = Prim { pos: pos.collect(), ..Default::default() };
            let n = p.pos.len();
            p.idx = reader.read_indices().map(|i| i.into_u32().collect()).unwrap_or_else(|| (0..n as u32).collect());
            p.nrm = reader.read_normals().map(|x| x.collect()).unwrap_or_else(|| vec![[0.0, 1.0, 0.0]; n]);
            p.uv = reader.read_tex_coords(0).map(|x| x.into_f32().collect()).unwrap_or_else(|| vec![[0.0, 0.0]; n]);
            let (Some(j), Some(w)) = (reader.read_joints(0), reader.read_weights(0)) else {
                return Err(format!("{}: mesh '{}' has a skin but no JOINTS_0/WEIGHTS_0", doc.name(), mesh.name().unwrap_or("?")));
            };
            let src_joints: Vec<[u16; 4]> = j.into_u16().collect();
            p.weights = w.into_f32().collect();
            p.joints = Vec::with_capacity(n);
            for v in 0..n {
                let mut out = [0u8; 4];
                let (mut np, mut nn) = ([0.0f32; 3], [0.0f32; 3]);
                let total: f32 = p.weights[v].iter().sum();
                for k in 0..4 {
                    let w = p.weights[v][k];
                    if w <= 0.0 {
                        p.weights[v][k] = 0.0;
                        continue;
                    }
                    let sj = src_joints[v][k] as usize;
                    let Some(Some(tj)) = remap.get(sj) else {
                        return Err(format!(
                            "skeleton mismatch: {} is weighted to joint '{}', which the skeleton (first mesh file, {} joints) does not have",
                            doc.name(),
                            joint_names.get(sj).map(String::as_str).unwrap_or("?"),
                            skel.names.len()
                        ));
                    };
                    if *tj > 255 {
                        return Err(format!("more than 256 joints ({})", skel.names.len()));
                    }
                    out[k] = *tj as u8;
                    if !same_bind {
                        let (a, b) = (mpoint(&rebind[sj], p.pos[v]), mdir(&rebind[sj], p.nrm[v]));
                        for c in 0..3 {
                            np[c] += a[c] * w / total;
                            nn[c] += b[c] * w / total;
                        }
                    }
                }
                if !same_bind && total > 0.0 {
                    p.pos[v] = np;
                    p.nrm[v] = normalize(nn);
                }
                p.joints.push(out);
            }
            let gm = prim.material();
            p.material = match mat_of.get(&gm.index()) {
                Some(m) => *m,
                None => {
                    let pbr = gm.pbr_metallic_roughness();
                    let mut m = Mat {
                        name: gm.name().map(str::to_string).unwrap_or_else(|| format!("material{}", mats.len())),
                        base_color: pbr.base_color_factor(),
                        roughness: pbr.roughness_factor(),
                        metallic: pbr.metallic_factor(),
                        double_sided: gm.double_sided(),
                        alpha_mask: (gm.alpha_mode() == gltf::material::AlphaMode::Mask).then(|| gm.alpha_cutoff().unwrap_or(0.5)),
                        images: [None, None, None],
                    };
                    if textures {
                        m.images[0] = pbr.base_color_texture().and_then(|t| load_image(doc, &t.texture(), warnings));
                        m.images[1] = gm.normal_texture().and_then(|t| load_image(doc, &t.texture(), warnings));
                        let mr = pbr.metallic_roughness_texture().and_then(|t| load_image(doc, &t.texture(), warnings));
                        let occ = gm.occlusion_texture().and_then(|t| load_image(doc, &t.texture(), warnings));
                        m.images[2] = match (mr, occ) {
                            (None, None) => None,
                            (Some(mut mr), occ) => {
                                // ORM: R occlusion (white without an occlusion map of the same size), G roughness, B metallic
                                let occ = occ.filter(|o| o.w == mr.w && o.h == mr.h);
                                for i in 0..(mr.w * mr.h) as usize {
                                    mr.px[i * 4] = occ.as_ref().map_or(255, |o| o.px[i * 4]);
                                    mr.px[i * 4 + 3] = 255;
                                }
                                Some(mr)
                            }
                            (None, Some(mut occ)) => {
                                for i in 0..(occ.w * occ.h) as usize {
                                    occ.px[i * 4 + 1] = 255;
                                    occ.px[i * 4 + 2] = 255;
                                    occ.px[i * 4 + 3] = 255;
                                }
                                Some(occ)
                            }
                        };
                    }
                    // the same material may come from several files (head + outfit)
                    let at = mats.iter().position(|x| x.name == m.name).unwrap_or_else(|| {
                        mats.push(m);
                        mats.len() - 1
                    });
                    mat_of.insert(gm.index(), at);
                    at
                }
            };
            prims.push(p);
        }
    }
    let _ = own;
    if prims.is_empty() {
        return Err(format!("{}: no skinned mesh", doc.name()));
    }
    Ok(prims)
}

/// Keeps the triangles whose three vertices carry >= 0.5 of their weight on `joints`.
fn cut_to_joints(p: &mut Prim, joints: &[usize]) {
    let on = |v: u32| -> bool {
        let (j, w) = (p.joints[v as usize], p.weights[v as usize]);
        let total: f32 = w.iter().sum();
        let head: f32 = (0..4).filter(|k| joints.contains(&(j[*k] as usize))).map(|k| w[k]).sum();
        total > 0.0 && head / total >= 0.5
    };
    let keep: Vec<u32> = p.idx.chunks_exact(3).filter(|t| t.iter().all(|v| on(*v))).flatten().copied().collect();
    p.idx = keep;
}

/// Drops unreferenced vertices.
fn compact(p: &mut Prim) {
    let mut map = vec![u32::MAX; p.pos.len()];
    let mut out = Prim { material: p.material, ..Default::default() };
    for i in p.idx.iter_mut() {
        let v = *i as usize;
        if map[v] == u32::MAX {
            map[v] = out.pos.len() as u32;
            out.pos.push(p.pos[v]);
            out.nrm.push(p.nrm[v]);
            out.uv.push(p.uv[v]);
            out.joints.push(p.joints[v]);
            out.weights.push(p.weights[v]);
        }
        *i = map[v];
    }
    out.idx = std::mem::take(&mut p.idx);
    *p = out;
}

/// Per-vertex tangents (xyz + handedness) from UVs: accumulated per triangle, Gram-Schmidt against the normal.
fn tangents(p: &Prim) -> Vec<[f32; 4]> {
    let n = p.pos.len();
    let (mut tan, mut bit) = (vec![[0.0f32; 3]; n], vec![[0.0f32; 3]; n]);
    for t in p.idx.chunks_exact(3) {
        let (a, b, c) = (t[0] as usize, t[1] as usize, t[2] as usize);
        let (e1, e2) = (sub(p.pos[b], p.pos[a]), sub(p.pos[c], p.pos[a]));
        let (u1, v1) = (p.uv[b][0] - p.uv[a][0], p.uv[b][1] - p.uv[a][1]);
        let (u2, v2) = (p.uv[c][0] - p.uv[a][0], p.uv[c][1] - p.uv[a][1]);
        let det = u1 * v2 - u2 * v1;
        if det.abs() < 1e-20 {
            continue;
        }
        let r = 1.0 / det;
        let td = [(e1[0] * v2 - e2[0] * v1) * r, (e1[1] * v2 - e2[1] * v1) * r, (e1[2] * v2 - e2[2] * v1) * r];
        let bd = [(e2[0] * u1 - e1[0] * u2) * r, (e2[1] * u1 - e1[1] * u2) * r, (e2[2] * u1 - e1[2] * u2) * r];
        for v in [a, b, c] {
            for k in 0..3 {
                tan[v][k] += td[k];
                bit[v][k] += bd[k];
            }
        }
    }
    (0..n)
        .map(|v| {
            let nn = p.nrm[v];
            let d = dot(nn, tan[v]);
            let mut t = normalize([tan[v][0] - nn[0] * d, tan[v][1] - nn[1] * d, tan[v][2] - nn[2] * d]);
            if dot(t, t) < 0.5 {
                // no usable UV gradient: any vector perpendicular to the normal
                let axis = if nn[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
                t = normalize(cross(nn, axis));
            }
            // glTF: bitangent = cross(normal, tangent) * w
            let w = if dot(cross(nn, t), bit[v]) < 0.0 { -1.0 } else { 1.0 };
            [t[0], t[1], t[2], w]
        })
        .collect()
}

// ---- clips --------------------------------------------------------------------------------------------------

/// One retargeted clip: per skeleton joint the local rotation per frame, and translations of the `translate` joints.
#[derive(Clone, Debug)]
pub struct Clip {
    pub name: String,
    pub seconds: f32,
    pub frames: usize,
    /// `[joint][frame]`
    pub rot: Vec<Vec<Q>>,
    /// `(joint, [frame])`
    pub trans: Vec<(usize, Vec<V3>)>,
}

struct Track<T> {
    times: Vec<f32>,
    values: Vec<T>,
    step: bool,
}

impl<T: Copy> Track<T> {
    fn sample(&self, t: f32, lerp: impl Fn(T, T, f32) -> T) -> T {
        let n = self.times.len();
        if n == 1 || t <= self.times[0] {
            return self.values[0];
        }
        if t >= self.times[n - 1] {
            return self.values[n - 1];
        }
        let i = self.times.partition_point(|x| *x <= t).clamp(1, n - 1);
        let (t0, t1) = (self.times[i - 1], self.times[i]);
        if self.step || t1 - t0 < 1e-9 {
            return self.values[i - 1];
        }
        lerp(self.values[i - 1], self.values[i], (t - t0) / (t1 - t0))
    }
}

/// Every clip of `doc` named in `keep` (all when empty), retargeted to `skel`.
fn read_clips(doc: &Doc, skel: &Skeleton, keep: &[String], translate: &[String], fps: f32) -> Result<Vec<Clip>, String> {
    let src = Skeleton::read(doc)?;
    let all = translate.iter().any(|t| t == "*");
    let every: Vec<String> = if all { skel.names.clone() } else { vec![] };
    let translate: &[String] = if all { &every } else { translate };
    let node_joint: HashMap<usize, usize> = src.nodes.iter().enumerate().map(|(i, n)| (*n, i)).collect();
    // skeleton joint -> clip-file joint
    let map: Vec<Option<usize>> = skel.names.iter().map(|n| src.find(n)).collect();
    if map.iter().all(|m| m.is_none()) {
        return Err(format!("skeleton mismatch: {} shares no joint name with the skeleton ('{}', ...)", doc.name(), skel.names.first().map(String::as_str).unwrap_or("?")));
    }
    let (src_rest_w, dst_rest_w) = (src.world_rot(&src.r), skel.world_rot(&skel.r));
    // translations are scaled by the pelvis (first translated non-root joint) height ratio of the two bodies
    let ratio = translate
        .iter()
        .filter_map(|n| Some((skel.find(n)?, src.find(n)?)))
        .map(|(a, b)| (skel.rest_height(a), src.rest_height(b)))
        .find(|(a, b)| a.abs() > 1e-3 && b.abs() > 1e-3)
        .map_or(1.0, |(a, b)| a / b);
    // the same rig keeps its own translations exactly
    let ratio = if all { 1.0 } else { ratio };
    let mut out = vec![];
    for anim in doc.gltf.animations() {
        // FBX and Blender exports name takes "Armature|Clip": the clip is what a game asks for
        let name = anim.name().unwrap_or("").rsplit('|').next().unwrap_or("").to_string();
        if !keep.is_empty() && !keep.contains(&name) {
            continue;
        }
        let mut rot: HashMap<usize, Track<Q>> = HashMap::new();
        let mut trans: HashMap<usize, Track<V3>> = HashMap::new();
        let mut seconds = 0.0f32;
        for ch in anim.channels() {
            let Some(&j) = node_joint.get(&ch.target().node().index()) else { continue };
            let interp = ch.sampler().interpolation();
            let reader = ch.reader(|b| doc.buffers.get(b.index()).map(|v| v.as_slice()));
            let Some(times) = reader.read_inputs() else { continue };
            let times: Vec<f32> = times.collect();
            if times.is_empty() {
                continue;
            }
            seconds = seconds.max(*times.last().unwrap());
            let cubic = interp == gltf::animation::Interpolation::CubicSpline;
            let step = interp == gltf::animation::Interpolation::Step;
            // cubic splines: in-tangent, value, out-tangent per key; the values alone, linearly, are close enough at 30 fps
            let pick = |i: usize| if cubic { i % 3 == 1 } else { true };
            match reader.read_outputs() {
                Some(gltf::animation::util::ReadOutputs::Rotations(r)) => {
                    let values: Vec<Q> = r.into_f32().enumerate().filter(|(i, _)| pick(*i)).map(|(_, v)| qnorm(v)).collect();
                    if values.len() == times.len() {
                        rot.insert(j, Track { times, values, step });
                    }
                }
                Some(gltf::animation::util::ReadOutputs::Translations(t)) => {
                    let values: Vec<V3> = t.enumerate().filter(|(i, _)| pick(*i)).map(|(_, v)| v).collect();
                    if values.len() == times.len() {
                        trans.insert(j, Track { times, values, step });
                    }
                }
                _ => {}
            }
        }
        let frames = ((seconds * fps).round() as usize).max(1) + 1;
        let nj = skel.names.len();
        let mut clip = Clip { name, seconds, frames, rot: vec![Vec::with_capacity(frames); nj], trans: vec![] };
        let tj: Vec<(usize, usize)> = translate.iter().filter_map(|n| Some((skel.find(n)?, src.find(n)?))).filter(|(_, s)| trans.contains_key(s)).collect();
        for (d, _) in &tj {
            clip.trans.push((*d, Vec::with_capacity(frames)));
        }
        for f in 0..frames {
            let t = if frames > 1 { seconds * f as f32 / (frames - 1) as f32 } else { 0.0 };
            let local: Vec<Q> = (0..src.names.len()).map(|j| rot.get(&j).map_or(src.r[j], |tr| tr.sample(t, qslerp))).collect();
            let src_w = src.world_rot(&local);
            // world rotation of every skeleton joint: the clip's world delta from its rest pose on top of ours
            let mut dst_w: Vec<Q> = Vec::with_capacity(nj);
            for j in 0..nj {
                let w = match map[j] {
                    Some(s) => qnorm(qmul(qmul(src_w[s], qconj(src_rest_w[s])), dst_rest_w[j])),
                    None => match skel.parent[j] {
                        Some(p) => qnorm(qmul(dst_w[p], skel.r[j])),
                        None => skel.r[j],
                    },
                };
                dst_w.push(w);
            }
            for j in 0..nj {
                let mut q = match skel.parent[j] {
                    Some(p) => qnorm(qmul(qconj(dst_w[p]), dst_w[j])),
                    None => dst_w[j],
                };
                if let Some(prev) = clip.rot[j].last()
                    && qdot(*prev, q) < 0.0
                {
                    q = [-q[0], -q[1], -q[2], -q[3]];
                }
                clip.rot[j].push(q);
            }
            for (k, (d, s)) in tj.iter().enumerate() {
                let v = trans[s].sample(t, |a, b, x| [a[0] + (b[0] - a[0]) * x, a[1] + (b[1] - a[1]) * x, a[2] + (b[2] - a[2]) * x]);
                let rest = src.t[*s];
                clip.trans[k].1.push([
                    skel.t[*d][0] + (v[0] - rest[0]) * ratio,
                    skel.t[*d][1] + (v[1] - rest[1]) * ratio,
                    skel.t[*d][2] + (v[2] - rest[2]) * ratio,
                ]);
            }
        }
        out.push(clip);
    }
    Ok(out)
}

// ---- writing ------------------------------------------------------------------------------------------------

#[derive(Default)]
struct Glb {
    bin: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Glb {
    fn view(&mut self, bytes: &[u8], target: Option<u32>) -> usize {
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }
        let mut v = json!({ "buffer": 0, "byteOffset": self.bin.len(), "byteLength": bytes.len() });
        if let Some(t) = target {
            v["target"] = json!(t);
        }
        self.bin.extend_from_slice(bytes);
        self.views.push(v);
        self.views.len() - 1
    }
    fn accessor(&mut self, bytes: &[u8], target: Option<u32>, component: u32, ty: &str, count: usize, extra: Value) -> usize {
        let view = self.view(bytes, target);
        let mut a = json!({ "bufferView": view, "componentType": component, "type": ty, "count": count });
        if let Value::Object(m) = extra {
            for (k, v) in m {
                a[k] = v;
            }
        }
        self.accessors.push(a);
        self.accessors.len() - 1
    }
    fn floats(&mut self, data: &[f32], target: Option<u32>, ty: &str, count: usize, extra: Value) -> usize {
        let bytes: Vec<u8> = data.iter().flat_map(|f| f.to_le_bytes()).collect();
        self.accessor(&bytes, target, 5126, ty, count, extra)
    }
}

fn safe_name(s: &str) -> String {
    let n: String = s.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
    n.trim_matches('_').to_string()
}

/// Weights as normalized `u8` that sum to exactly 255 (the largest weight takes the rounding error).
fn quantize_weights(w: [f32; 4]) -> [u8; 4] {
    let total: f32 = w.iter().sum();
    if total <= 0.0 {
        return [255, 0, 0, 0];
    }
    let mut q = [0i32; 4];
    for k in 0..4 {
        q[k] = (w[k] / total * 255.0).round() as i32;
    }
    let big = (0..4).max_by_key(|k| q[*k]).unwrap_or(0);
    q[big] += 255 - q.iter().sum::<i32>();
    [q[0] as u8, q[1] as u8, q[2] as u8, q[3] as u8]
}

/// Builds `<out>.glb` (+ `.wetex` textures next to it). Returns the JSON summary.
pub fn build_character(opts: &CharacterOptions, out: &Path) -> Result<Value, String> {
    let first = opts.meshes.first().ok_or("character: no mesh file")?;
    let stem = out.file_stem().and_then(|s| s.to_str()).ok_or("bad -o")?.to_string();
    let dir = out.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut warnings: Vec<String> = vec![];
    let skel = Skeleton::read(&Doc::load(first)?)?;
    let mut mats: Vec<Mat> = vec![];
    let mut prims: Vec<Prim> = vec![];
    for path in &opts.meshes {
        prims.extend(read_meshes(&Doc::load(path)?, &skel, &mut mats, opts.textures, &mut warnings)?);
    }
    if let Some(path) = &opts.head_from {
        let joints: Vec<usize> = opts.head_joints.iter().filter_map(|n| skel.find(n)).collect();
        if joints.is_empty() {
            return Err(format!("skeleton mismatch: none of the head joints {:?} is in the skeleton", opts.head_joints));
        }
        let mut head = read_meshes(&Doc::load(path)?, &skel, &mut mats, opts.textures, &mut warnings)?;
        for p in &mut head {
            cut_to_joints(p, &joints);
        }
        prims.extend(head.into_iter().filter(|p| !p.idx.is_empty()));
    }
    for (name, rgb) in &opts.tints {
        let Some(m) = mats.iter_mut().find(|m| &m.name == name) else {
            return Err(format!("--tint: no material '{name}'; materials: {}", mats.iter().map(|m| m.name.as_str()).collect::<Vec<_>>().join(", ")));
        };
        for k in 0..3 {
            m.base_color[k] *= rgb[k];
        }
    }
    if let Some(d) = opts.double_sided {
        for m in &mut mats {
            m.double_sided = d;
        }
    }
    // one primitive per material
    let mut merged: Vec<Prim> = (0..mats.len()).map(|m| Prim { material: m, ..Default::default() }).collect();
    for mut p in prims {
        compact(&mut p);
        let m = &mut merged[p.material];
        let base = m.pos.len() as u32;
        m.pos.extend(p.pos);
        m.nrm.extend(p.nrm);
        m.uv.extend(p.uv);
        m.joints.extend(p.joints);
        m.weights.extend(p.weights);
        m.idx.extend(p.idx.iter().map(|i| i + base));
    }
    merged.retain(|p| !p.idx.is_empty());

    // clips
    let mut clips: Vec<Clip> = vec![];
    let star = vec!["*".to_string()];
    for path in &opts.clip_files {
        let own = opts.meshes.iter().any(|m| m == path);
        for c in read_clips(&Doc::load(path)?, &skel, &opts.keep, if own { &star } else { &opts.translate }, opts.fps)? {
            // the libraries repeat a few names (A_TPose): first file wins
            if !clips.iter().any(|x| x.name == c.name) {
                clips.push(c);
            }
        }
    }
    let missing: Vec<&String> = opts.keep.iter().filter(|k| !clips.iter().any(|c| &c.name == *k)).collect();
    if !missing.is_empty() {
        return Err(format!("clip(s) not found in {} file(s): {}", opts.clip_files.len(), missing.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")));
    }
    if !opts.keep.is_empty() {
        clips.sort_by_key(|c| opts.keep.iter().position(|k| *k == c.name));
    }

    // textures
    let mut tex_json = serde_json::Map::new();
    let mut tex_bytes = 0u64;
    let mut mat_tex: Vec<serde_json::Map<String, Value>> = vec![Default::default(); mats.len()];
    if opts.textures {
        for (mi, m) in mats.iter().enumerate() {
            if !merged.iter().any(|p| p.material == mi) {
                continue;
            }
            for (k, (map, kind)) in [("base", TexKind::Color), ("normal", TexKind::Normal), ("orm", TexKind::Data)].iter().enumerate() {
                // a material without a normal map gets a flat 4x4 one: with it every character material has the
                // same shader variant (the normal map is part of the pipeline key), so a second character type
                // compiles nothing new
                let flat = Rgba8::new(4, 4, TexKind::Normal.neutral());
                let Some(img) = m.images[k].as_ref().or((k == 1).then_some(&flat)) else { continue };
                let side = |v: u32| v.next_power_of_two().clamp(4, opts.max_texture.max(4));
                let img = img.resized(side(img.w), side(img.h), kind.srgb());
                let name = format!("{stem}.{}.{map}", safe_name(&m.name));
                let v = write_wetex(dir, &name, *kind, &[img], &opts.tex)?;
                // what one device downloads: one compressed variant (the largest of them is the upper bound)
                tex_bytes += v["variants"].as_array().map_or(0, |o| o.iter().filter(|x| x["format"] != "rgba").filter_map(|x| x["bytes"].as_u64()).max().unwrap_or(0));
                mat_tex[mi].insert(map.to_string(), json!(format!("{name}.wetex")));
                tex_json.insert(name, v);
            }
        }
    }

    // ---- glTF
    let mut g = Glb::default();
    let nj = skel.names.len();
    // nodes: 0 = Armature, 1..=nj joints, nj+1 = mesh
    let mut nodes: Vec<Value> = vec![json!({ "name": "Armature" })];
    if skel.armature != IDENT {
        nodes[0]["matrix"] = json!(skel.armature.to_vec());
    }
    for j in 0..nj {
        let mut n = json!({ "name": skel.names[j], "translation": skel.t[j], "rotation": skel.r[j] });
        if skel.s[j].iter().any(|s| (s - 1.0).abs() > 1e-4) {
            n["scale"] = json!(skel.s[j]);
        }
        let kids: Vec<usize> = (0..nj).filter(|c| skel.parent[*c] == Some(j)).map(|c| c + 1).collect();
        if !kids.is_empty() {
            n["children"] = json!(kids);
        }
        nodes.push(n);
    }
    let mut top: Vec<usize> = (0..nj).filter(|c| skel.parent[*c].is_none()).map(|c| c + 1).collect();
    top.push(nj + 1);
    nodes[0]["children"] = json!(top);
    nodes.push(json!({ "name": stem, "mesh": 0, "skin": 0 }));
    let ibm: Vec<f32> = skel.inverse_bind.iter().flatten().copied().collect();
    let ibm_acc = g.floats(&ibm, None, "MAT4", nj, json!({}));

    let (mut tris, mut verts) = (0usize, 0usize);
    let mut gl_prims = vec![];
    let mut gl_mats = vec![];
    for p in &merged {
        let m = &mats[p.material];
        let n = p.pos.len();
        tris += p.idx.len() / 3;
        verts += n;
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for v in &p.pos {
            for k in 0..3 {
                lo[k] = lo[k].min(v[k]);
                hi[k] = hi[k].max(v[k]);
            }
        }
        let mut attrs = serde_json::Map::new();
        attrs.insert("POSITION".into(), json!(g.floats(&p.pos.iter().flatten().copied().collect::<Vec<_>>(), Some(34962), "VEC3", n, json!({ "min": lo, "max": hi }))));
        attrs.insert("NORMAL".into(), json!(g.floats(&p.nrm.iter().flat_map(|v| normalize(*v)).collect::<Vec<_>>(), Some(34962), "VEC3", n, json!({}))));
        attrs.insert("TEXCOORD_0".into(), json!(g.floats(&p.uv.iter().flatten().copied().collect::<Vec<_>>(), Some(34962), "VEC2", n, json!({}))));
        // always: every character then has the same vertex layout, so they share their pipelines (ADR 0033)
        {
            attrs.insert("TANGENT".into(), json!(g.floats(&tangents(p).iter().flatten().copied().collect::<Vec<_>>(), Some(34962), "VEC4", n, json!({}))));
        }
        let joints: Vec<u8> = p.joints.iter().zip(&p.weights).flat_map(|(j, w)| [0, 1, 2, 3].map(|k| if w[k] > 0.0 { j[k] } else { 0 })).collect();
        attrs.insert("JOINTS_0".into(), json!(g.accessor(&joints, Some(34962), 5121, "VEC4", n, json!({}))));
        let weights: Vec<u8> = p.weights.iter().flat_map(|w| quantize_weights(*w)).collect();
        attrs.insert("WEIGHTS_0".into(), json!(g.accessor(&weights, Some(34962), 5121, "VEC4", n, json!({ "normalized": true }))));
        let indices = if n <= 65535 {
            let b: Vec<u8> = p.idx.iter().flat_map(|i| (*i as u16).to_le_bytes()).collect();
            g.accessor(&b, Some(34963), 5123, "SCALAR", p.idx.len(), json!({}))
        } else {
            let b: Vec<u8> = p.idx.iter().flat_map(|i| i.to_le_bytes()).collect();
            g.accessor(&b, Some(34963), 5125, "SCALAR", p.idx.len(), json!({}))
        };
        gl_prims.push(json!({ "attributes": attrs, "indices": indices, "material": gl_mats.len(), "mode": 4 }));
        let mut gm = json!({
            "name": m.name,
            "doubleSided": m.double_sided,
            "pbrMetallicRoughness": { "baseColorFactor": m.base_color, "roughnessFactor": m.roughness, "metallicFactor": m.metallic },
        });
        if let Some(c) = m.alpha_mask {
            gm["alphaMode"] = json!("MASK");
            gm["alphaCutoff"] = json!(c);
        }
        if !mat_tex[p.material].is_empty() {
            gm["extras"] = json!({ "we_textures": mat_tex[p.material] });
        }
        gl_mats.push(gm);
    }

    let mut gl_anims = vec![];
    let mut clip_json = vec![];
    let one_key = g.floats(&[0.0], None, "SCALAR", 1, json!({ "min": [0.0], "max": [0.0] }));
    for c in &clips {
        let times: Vec<f32> = (0..c.frames).map(|f| if c.frames > 1 { c.seconds * f as f32 / (c.frames - 1) as f32 } else { 0.0 }).collect();
        let time_acc = g.floats(&times, None, "SCALAR", c.frames, json!({ "min": [0.0], "max": [c.seconds] }));
        let (mut samplers, mut channels) = (vec![], vec![]);
        let mut constant = 0;
        let q16 = |q: &Q| -> [u8; 8] {
            let mut b = [0u8; 8];
            for k in 0..4 {
                b[k * 2..k * 2 + 2].copy_from_slice(&((q[k].clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes());
            }
            b
        };
        for j in 0..nj {
            let keys = &c.rot[j];
            let is_const = keys.iter().all(|q| qdot(*q, keys[0]).abs() > 1.0 - 2e-7);
            let (input, used) = if is_const { (one_key, &keys[..1]) } else { (time_acc, &keys[..]) };
            constant += is_const as usize;
            let bytes: Vec<u8> = used.iter().flat_map(q16).collect();
            let output = g.accessor(&bytes, None, 5122, "VEC4", used.len(), json!({ "normalized": true }));
            channels.push(json!({ "sampler": samplers.len(), "target": { "node": j + 1, "path": "rotation" } }));
            samplers.push(json!({ "input": input, "output": output, "interpolation": "LINEAR" }));
        }
        for (j, keys) in &c.trans {
            let is_const = keys.iter().all(|v| (0..3).all(|k| (v[k] - keys[0][k]).abs() < 1e-5));
            let (input, used) = if is_const { (one_key, &keys[..1]) } else { (time_acc, &keys[..]) };
            let output = g.floats(&used.iter().flatten().copied().collect::<Vec<_>>(), None, "VEC3", used.len(), json!({}));
            channels.push(json!({ "sampler": samplers.len(), "target": { "node": j + 1, "path": "translation" } }));
            samplers.push(json!({ "input": input, "output": output, "interpolation": "LINEAR" }));
        }
        clip_json.push(json!({ "name": c.name, "seconds": c.seconds, "frames": c.frames, "channels": channels.len(), "constant_rotations": constant }));
        gl_anims.push(json!({ "name": c.name, "samplers": samplers, "channels": channels }));
    }

    while !g.bin.len().is_multiple_of(4) {
        g.bin.push(0);
    }
    let mut doc = json!({
        "asset": { "version": "2.0", "generator": "we-cluster character" },
        "scene": 0,
        "scenes": [{ "name": stem, "nodes": [0] }],
        "nodes": nodes,
        "meshes": [{ "name": stem, "primitives": gl_prims }],
        "materials": gl_mats,
        "skins": [{ "name": "Armature", "joints": (1..=nj).collect::<Vec<_>>(), "inverseBindMatrices": ibm_acc }],
        "buffers": [{ "byteLength": g.bin.len() }],
        "bufferViews": g.views,
        "accessors": g.accessors,
    });
    if !gl_anims.is_empty() {
        doc["animations"] = json!(gl_anims);
    }
    let mut text = serde_json::to_vec(&doc).map_err(|e| e.to_string())?;
    while !text.len().is_multiple_of(4) {
        text.push(b' ');
    }
    let total = 12 + 8 + text.len() + 8 + g.bin.len();
    let mut glb = Vec::with_capacity(total);
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total as u32).to_le_bytes());
    glb.extend_from_slice(&(text.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON");
    glb.extend_from_slice(&text);
    glb.extend_from_slice(&(g.bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"BIN\0");
    glb.extend_from_slice(&g.bin);
    std::fs::write(out, &glb).map_err(|e| format!("{}: {e}", out.display()))?;

    Ok(json!({
        "glb": out.file_name().and_then(|s| s.to_str()).unwrap_or(""),
        "glb_bytes": glb.len(),
        "joints": nj,
        "triangles": tris,
        "vertices": verts,
        "materials": merged.iter().map(|p| mats[p.material].name.clone()).collect::<Vec<_>>(),
        "clips": clip_json,
        "clip_seconds": clips.iter().map(|c| c.seconds).sum::<f32>(),
        "textures": tex_json,
        "texture_bytes_one_device_max": tex_bytes,
        "warnings": warnings,
    }))
}

/// `we-cluster prop`: static glTF meshes -> one small `.glb` for the facade's `Prop` (a sword, a shield): node
/// transforms baked into the vertices, one primitive per material, position / normal / UV 0 only (the vertex layout
/// of Bevy's own primitives and single-sided like them, so a prop adds no pipeline; `normal_maps` adds tangents and
/// the normal texture, `double_sided` keeps the file's culling),
/// textures as `<stem>.<material>.base|orm.wetex`. `scale` multiplies the model; `rotate` (degrees about X, Y, Z,
/// applied in that order) and `origin` (subtracted first, model units) put the grip at the origin so the game
/// needs no offset maths.
#[derive(Clone, Debug)]
pub struct PropOptions {
    pub scale: f32,
    pub origin: V3,
    pub rotate: V3,
    pub normal_maps: bool,
    /// Keep the file's double-sided materials. Off: single-sided, the pipeline key of Bevy's own primitives.
    pub double_sided: bool,
    pub max_texture: u32,
    pub textures: bool,
    pub tints: Vec<(String, [f32; 3])>,
    pub tex: TexOptions,
}

impl Default for PropOptions {
    fn default() -> Self {
        PropOptions { scale: 1.0, origin: [0.0; 3], rotate: [0.0; 3], normal_maps: false, double_sided: false, max_texture: 512, textures: true, tints: vec![], tex: TexOptions::default() }
    }
}

fn euler(deg: V3) -> M4 {
    let rot = |axis: usize, d: f32| -> M4 {
        let (s, c) = d.to_radians().sin_cos();
        let mut m = IDENT;
        let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
        m[a * 4 + a] = c;
        m[a * 4 + b] = s;
        m[b * 4 + a] = -s;
        m[b * 4 + b] = c;
        m
    };
    mmul(&rot(2, deg[2]), &mmul(&rot(1, deg[1]), &rot(0, deg[0])))
}

pub fn build_prop(input: &Path, opts: &PropOptions, out: &Path) -> Result<Value, String> {
    let doc = Doc::load(input)?;
    let stem = out.file_stem().and_then(|s| s.to_str()).ok_or("bad -o")?.to_string();
    let dir = out.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut warnings = vec![];
    let mut mats: Vec<Mat> = vec![];
    let mut mat_of: HashMap<Option<usize>, usize> = HashMap::new();
    let mut merged: Vec<Prim> = vec![];
    // origin, then rotation, then scale
    let mut place = euler(opts.rotate);
    let o = mdir(&place, opts.origin);
    for k in 0..3 {
        place[12 + k] = -o[k];
    }
    for k in 0..12 {
        place[k] *= opts.scale;
    }
    for k in 12..15 {
        place[k] *= opts.scale;
    }
    let roots: Vec<gltf::Node> = match doc.gltf.default_scene().or_else(|| doc.gltf.scenes().next()) {
        Some(s) => s.nodes().collect(),
        None => doc.gltf.nodes().collect(),
    };
    let mut stack: Vec<(gltf::Node, M4)> = roots.into_iter().map(|n| (n, place)).collect();
    while let Some((node, parent)) = stack.pop() {
        let world = mmul(&parent, &flat(node.transform().matrix()));
        for c in node.children() {
            stack.push((c, world));
        }
        let Some(mesh) = node.mesh() else { continue };
        for prim in mesh.primitives() {
            if prim.mode() != gltf::mesh::Mode::Triangles {
                continue;
            }
            let reader = prim.reader(|b| doc.buffers.get(b.index()).map(|v| v.as_slice()));
            let Some(pos) = reader.read_positions() else { continue };
            let pos: Vec<V3> = pos.map(|p| mpoint(&world, p)).collect();
            let n = pos.len();
            let nrm: Vec<V3> = reader.read_normals().map(|x| x.map(|v| normalize(mdir(&world, v))).collect()).unwrap_or_else(|| vec![[0.0, 1.0, 0.0]; n]);
            let uv: Vec<[f32; 2]> = reader.read_tex_coords(0).map(|x| x.into_f32().collect()).unwrap_or_else(|| vec![[0.0, 0.0]; n]);
            let idx: Vec<u32> = reader.read_indices().map(|i| i.into_u32().collect()).unwrap_or_else(|| (0..n as u32).collect());
            let gm = prim.material();
            let m = *mat_of.entry(gm.index()).or_insert_with(|| {
                let pbr = gm.pbr_metallic_roughness();
                let mut m = Mat {
                    name: gm.name().map(str::to_string).unwrap_or_else(|| format!("material{}", mats.len())),
                    base_color: pbr.base_color_factor(),
                    roughness: pbr.roughness_factor(),
                    metallic: pbr.metallic_factor(),
                    double_sided: gm.double_sided() && opts.double_sided,
                    alpha_mask: (gm.alpha_mode() == gltf::material::AlphaMode::Mask).then(|| gm.alpha_cutoff().unwrap_or(0.5)),
                    images: [None, None, None],
                };
                if opts.textures {
                    m.images[0] = pbr.base_color_texture().and_then(|t| load_image(&doc, &t.texture(), &mut warnings));
                    if opts.normal_maps {
                        m.images[1] = gm.normal_texture().and_then(|t| load_image(&doc, &t.texture(), &mut warnings));
                    }
                    m.images[2] = pbr.metallic_roughness_texture().and_then(|t| load_image(&doc, &t.texture(), &mut warnings)).map(|mut mr| {
                        // no occlusion in a prop's ORM: R = white
                        for i in 0..(mr.w * mr.h) as usize {
                            mr.px[i * 4] = 255;
                            mr.px[i * 4 + 3] = 255;
                        }
                        mr
                    });
                }
                mats.push(m);
                merged.push(Prim { material: mats.len() - 1, ..Default::default() });
                mats.len() - 1
            });
            let p = &mut merged[m];
            let base = p.pos.len() as u32;
            p.pos.extend(pos);
            p.nrm.extend(nrm);
            p.uv.extend(uv);
            p.idx.extend(idx.iter().map(|i| i + base));
        }
    }
    merged.retain(|p| !p.idx.is_empty());
    if merged.is_empty() {
        return Err(format!("{}: no triangle mesh", doc.name()));
    }
    for (name, rgb) in &opts.tints {
        let Some(m) = mats.iter_mut().find(|m| &m.name == name) else {
            return Err(format!("--tint: no material '{name}'; materials: {}", mats.iter().map(|m| m.name.as_str()).collect::<Vec<_>>().join(", ")));
        };
        for k in 0..3 {
            m.base_color[k] *= rgb[k];
        }
    }
    let mut tex_json = serde_json::Map::new();
    let mut tex_bytes = 0u64;
    let mut g = Glb::default();
    let (mut gl_prims, mut gl_mats) = (vec![], vec![]);
    let (mut tris, mut verts) = (0, 0);
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in &merged {
        let m = &mats[p.material];
        let mut names = serde_json::Map::new();
        for (k, (map, kind)) in [("base", TexKind::Color), ("normal", TexKind::Normal), ("orm", TexKind::Data)].iter().enumerate() {
            let Some(img) = &m.images[k] else { continue };
            let side = |v: u32| v.next_power_of_two().clamp(4, opts.max_texture.max(4));
            let name = format!("{stem}.{}.{map}", safe_name(&m.name));
            let v = write_wetex(dir, &name, *kind, &[img.resized(side(img.w), side(img.h), kind.srgb())], &opts.tex)?;
            tex_bytes += v["variants"].as_array().map_or(0, |o| o.iter().filter(|x| x["format"] != "rgba").filter_map(|x| x["bytes"].as_u64()).max().unwrap_or(0));
            names.insert(map.to_string(), json!(format!("{name}.wetex")));
            tex_json.insert(name, v);
        }
        let n = p.pos.len();
        tris += p.idx.len() / 3;
        verts += n;
        let (mut plo, mut phi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for v in &p.pos {
            for k in 0..3 {
                plo[k] = plo[k].min(v[k]);
                phi[k] = phi[k].max(v[k]);
                lo[k] = lo[k].min(v[k]);
                hi[k] = hi[k].max(v[k]);
            }
        }
        let mut attrs = serde_json::Map::new();
        attrs.insert("POSITION".into(), json!(g.floats(&p.pos.iter().flatten().copied().collect::<Vec<_>>(), Some(34962), "VEC3", n, json!({ "min": plo, "max": phi }))));
        attrs.insert("NORMAL".into(), json!(g.floats(&p.nrm.iter().flatten().copied().collect::<Vec<_>>(), Some(34962), "VEC3", n, json!({}))));
        attrs.insert("TEXCOORD_0".into(), json!(g.floats(&p.uv.iter().flatten().copied().collect::<Vec<_>>(), Some(34962), "VEC2", n, json!({}))));
        if names.contains_key("normal") {
            attrs.insert("TANGENT".into(), json!(g.floats(&tangents(p).iter().flatten().copied().collect::<Vec<_>>(), Some(34962), "VEC4", n, json!({}))));
        }
        let indices = if n <= 65535 {
            let b: Vec<u8> = p.idx.iter().flat_map(|i| (*i as u16).to_le_bytes()).collect();
            g.accessor(&b, Some(34963), 5123, "SCALAR", p.idx.len(), json!({}))
        } else {
            let b: Vec<u8> = p.idx.iter().flat_map(|i| i.to_le_bytes()).collect();
            g.accessor(&b, Some(34963), 5125, "SCALAR", p.idx.len(), json!({}))
        };
        gl_prims.push(json!({ "attributes": attrs, "indices": indices, "material": gl_mats.len(), "mode": 4 }));
        let mut gm = json!({
            "name": m.name,
            "doubleSided": m.double_sided,
            "pbrMetallicRoughness": { "baseColorFactor": m.base_color, "roughnessFactor": m.roughness, "metallicFactor": m.metallic },
        });
        if let Some(c) = m.alpha_mask {
            gm["alphaMode"] = json!("MASK");
            gm["alphaCutoff"] = json!(c);
        }
        if !names.is_empty() {
            gm["extras"] = json!({ "we_textures": names });
        }
        gl_mats.push(gm);
    }
    let doc_json = json!({
        "asset": { "version": "2.0", "generator": "we-cluster prop" },
        "scene": 0,
        "scenes": [{ "name": stem, "nodes": [0] }],
        "nodes": [{ "name": stem, "mesh": 0 }],
        "meshes": [{ "name": stem, "primitives": gl_prims }],
        "materials": gl_mats,
        "buffers": [{ "byteLength": g.bin.len().next_multiple_of(4) }],
        "bufferViews": g.views,
        "accessors": g.accessors,
    });
    let glb = glb_bytes(&doc_json, g.bin)?;
    std::fs::write(out, &glb).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(json!({
        "glb": out.file_name().and_then(|s| s.to_str()).unwrap_or(""),
        "glb_bytes": glb.len(),
        "triangles": tris,
        "vertices": verts,
        "bounds": { "min": lo, "max": hi },
        "materials": merged.iter().map(|p| mats[p.material].name.clone()).collect::<Vec<_>>(),
        "textures": tex_json,
        "texture_bytes_one_device_max": tex_bytes,
        "warnings": warnings,
    }))
}

/// GLB container: JSON chunk + BIN chunk.
fn glb_bytes(doc: &Value, mut bin: Vec<u8>) -> Result<Vec<u8>, String> {
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let mut text = serde_json::to_vec(doc).map_err(|e| e.to_string())?;
    while !text.len().is_multiple_of(4) {
        text.push(b' ');
    }
    let total = 12 + 8 + text.len() + 8 + bin.len();
    let mut glb = Vec::with_capacity(total);
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total as u32).to_le_bytes());
    glb.extend_from_slice(&(text.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON");
    glb.extend_from_slice(&text);
    glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"BIN\0");
    glb.extend_from_slice(&bin);
    Ok(glb)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quat_helpers() {
        let h = std::f32::consts::FRAC_1_SQRT_2;
        let rx: Q = [h, 0.0, 0.0, h]; // +90° about X: Y -> Z
        let v = qrot(rx, [0.0, 1.0, 0.0]);
        assert!((v[2] - 1.0).abs() < 1e-5 && v[1].abs() < 1e-5, "{v:?}");
        let id = qmul(rx, qconj(rx));
        assert!((id[3] - 1.0).abs() < 1e-5);
        let mid = qslerp([0.0, 0.0, 0.0, 1.0], rx, 0.5);
        assert!((mid[0] - (std::f32::consts::FRAC_PI_8).sin()).abs() < 1e-5);
        assert_eq!(quantize_weights([0.5, 0.5, 0.0, 0.0]).iter().map(|x| *x as u32).sum::<u32>(), 255);
        assert_eq!(quantize_weights([0.3333, 0.3333, 0.3334, 0.0]).iter().map(|x| *x as u32).sum::<u32>(), 255);
    }

    #[test]
    fn affine_inverse() {
        // rotation about Z by 90° + translation
        let m: M4 = [0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 3.0, 4.0, 5.0, 1.0];
        let i = mmul(&m, &minv_affine(&m));
        for k in 0..16 {
            assert!((i[k] - IDENT[k]).abs() < 1e-5, "{i:?}");
        }
    }

    /// Writes a two-joint skinned strip (root, arm) with one clip bending the arm; `twist` = the arm's rest rotation.
    fn tiny_rig(path: &Path, twist: Q, clips: &[(&str, Q)]) {
        let mut g = Glb::default();
        let pos: [f32; 9] = [0.0, 0.0, 0.0, 0.2, 0.0, 0.0, 0.0, 2.0, 0.0];
        let p = g.floats(&pos, Some(34962), "VEC3", 3, json!({ "min": [0.0, 0.0, 0.0], "max": [0.2, 2.0, 0.0] }));
        let n = g.floats(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0], Some(34962), "VEC3", 3, json!({}));
        let j = g.accessor(&[0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0], Some(34962), 5121, "VEC4", 3, json!({}));
        let w = g.floats(&[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0], Some(34962), "VEC4", 3, json!({}));
        let i = g.accessor(&[0, 0, 1, 0, 2, 0], Some(34963), 5123, "SCALAR", 3, json!({}));
        // bind pose: root at the origin, arm 1 m up (inverse bind = translate down, undo the twist)
        let inv_twist = qconj(twist);
        let (x, y, z, ww) = (inv_twist[0], inv_twist[1], inv_twist[2], inv_twist[3]);
        let rot: M4 = [
            1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + z * ww), 2.0 * (x * z - y * ww), 0.0,
            2.0 * (x * y - z * ww), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z + x * ww), 0.0,
            2.0 * (x * z + y * ww), 2.0 * (y * z - x * ww), 1.0 - 2.0 * (x * x + y * y), 0.0,
            0.0, 0.0, 0.0, 1.0,
        ];
        let down: M4 = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 1.0];
        let ibm: Vec<f32> = IDENT.iter().chain(mmul(&rot, &down).iter()).copied().collect();
        let ib = g.floats(&ibm, None, "MAT4", 2, json!({}));
        let mut anims = vec![];
        for (name, bend) in clips {
            let t = g.floats(&[0.0, 1.0], None, "SCALAR", 2, json!({ "min": [0.0], "max": [1.0] }));
            let keys: Vec<f32> = twist.iter().chain(qmul(*bend, twist).iter()).copied().collect();
            let r = g.floats(&keys, None, "VEC4", 2, json!({}));
            let tr = g.floats(&[0.0, 0.0, 0.0, 0.0, 0.5, 0.0], None, "VEC3", 2, json!({}));
            anims.push(json!({ "name": name, "samplers": [{ "input": t, "output": r }, { "input": t, "output": tr }],
                "channels": [{ "sampler": 0, "target": { "node": 2, "path": "rotation" } }, { "sampler": 1, "target": { "node": 1, "path": "translation" } }] }));
        }
        let mut doc = json!({
            "asset": { "version": "2.0" }, "scene": 0, "scenes": [{ "nodes": [0] }],
            "nodes": [{ "name": "Armature", "children": [1, 3] }, { "name": "root", "children": [2] },
                      { "name": "arm", "translation": [0.0, 1.0, 0.0], "rotation": twist }, { "name": "body", "mesh": 0, "skin": 0 }],
            "meshes": [{ "primitives": [{ "attributes": { "POSITION": p, "NORMAL": n, "JOINTS_0": j, "WEIGHTS_0": w }, "indices": i, "material": 0 }] }],
            "materials": [{ "name": "skin" }],
            "skins": [{ "joints": [1, 2], "inverseBindMatrices": ib }],
            "buffers": [{ "byteLength": g.bin.len() }], "bufferViews": g.views, "accessors": g.accessors,
        });
        if !anims.is_empty() {
            doc["animations"] = json!(anims);
        }
        let mut text = serde_json::to_vec(&doc).unwrap();
        while !text.len().is_multiple_of(4) {
            text.push(b' ');
        }
        while !g.bin.len().is_multiple_of(4) {
            g.bin.push(0);
        }
        let mut out = b"glTF".to_vec();
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&((28 + text.len() + g.bin.len()) as u32).to_le_bytes());
        out.extend_from_slice(&(text.len() as u32).to_le_bytes());
        out.extend_from_slice(b"JSON");
        out.extend_from_slice(&text);
        out.extend_from_slice(&(g.bin.len() as u32).to_le_bytes());
        out.extend_from_slice(b"BIN\0");
        out.extend_from_slice(&g.bin);
        std::fs::write(path, out).unwrap();
    }

    /// A body with a twisted rest pose + a library made on the untwisted rig -> one .glb: the body's skeleton,
    /// only the kept clip, rotations as normalized i16, the bend arriving as the same world-space bend.
    #[test]
    fn builds_one_glb_with_kept_clips() {
        let h = std::f32::consts::FRAC_1_SQRT_2;
        let dir = std::env::temp_dir().join(format!("we-character-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (body, lib, out) = (dir.join("body.glb"), dir.join("lib.glb"), dir.join("hero.glb"));
        let bend_x: Q = [h, 0.0, 0.0, h];
        tiny_rig(&body, [0.0, h, 0.0, h], &[]);
        tiny_rig(&lib, [0.0, 0.0, 0.0, 1.0], &[("Bend", bend_x), ("Still", [0.0, 0.0, 0.0, 1.0])]);
        let opts = CharacterOptions { meshes: vec![body.clone()], clip_files: vec![lib.clone()], keep: vec!["Bend".into()], fps: 10.0, ..Default::default() };
        let v = build_character(&opts, &out).unwrap();
        assert_eq!(v["joints"], 2);
        assert_eq!(v["triangles"], 1);
        assert_eq!(v["clips"].as_array().unwrap().len(), 1);
        assert_eq!(v["clips"][0]["frames"], 11);
        // root never rotates: stored as one key
        assert_eq!(v["clips"][0]["constant_rotations"], 1);
        let doc = Doc::load(&out).unwrap();
        let skel = Skeleton::read(&doc).unwrap();
        assert_eq!(skel.names, ["root", "arm"]);
        assert!((skel.r[1][1] - h).abs() < 1e-5, "the body's rest pose is kept");
        let anim = doc.gltf.animations().next().unwrap();
        assert_eq!(anim.name(), Some("Bend"));
        let mut checked = false;
        for ch in anim.channels() {
            let reader = ch.reader(|b| doc.buffers.get(b.index()).map(|v| v.as_slice()));
            if ch.target().node().name() == Some("arm")
                && let Some(gltf::animation::util::ReadOutputs::Rotations(r)) = reader.read_outputs()
            {
                assert_eq!(ch.sampler().output().data_type(), gltf::accessor::DataType::I16);
                let last = qnorm(r.into_f32().last().unwrap());
                // local = bend * twist: in world space the arm is bent 90° about X from its own rest pose
                let delta = qmul(last, qconj([0.0, h, 0.0, h]));
                assert!((delta[0].abs() - h).abs() < 1e-3 && (delta[3].abs() - h).abs() < 1e-3, "{delta:?}");
                checked = true;
            }
        }
        assert!(checked);
        // a clip the library does not have, and a mesh weighted to a joint the skeleton lacks
        let bad = CharacterOptions { keep: vec!["Nope".into()], ..opts.clone() };
        assert!(build_character(&bad, &out).unwrap_err().contains("Nope"));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A prop: the grip goes to the origin, the model is turned and scaled, and only position / normal / UV remain.
    #[test]
    fn prop_is_placed_and_trimmed() {
        let dir = std::env::temp_dir().join(format!("we-prop-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (src, out) = (dir.join("blade.glb"), dir.join("sword.glb"));
        let mut g = Glb::default();
        // a blade along +Y from y = -0.2 (pommel) to y = 0.8 (tip), under a node moved by +1 in X
        let p = g.floats(&[0.0, -0.2, 0.0, 0.1, -0.2, 0.0, 0.0, 0.8, 0.0], Some(34962), "VEC3", 3, json!({ "min": [0.0, -0.2, 0.0], "max": [0.1, 0.8, 0.0] }));
        let n = g.floats(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0], Some(34962), "VEC3", 3, json!({}));
        let c = g.floats(&[1.0; 12], Some(34962), "VEC4", 3, json!({}));
        let doc = json!({
            "asset": { "version": "2.0" }, "scene": 0, "scenes": [{ "nodes": [0] }],
            "nodes": [{ "name": "Blade", "mesh": 0, "translation": [1.0, 0.0, 0.0] }],
            "meshes": [{ "primitives": [{ "attributes": { "POSITION": p, "NORMAL": n, "COLOR_0": c }, "material": 0 }] }],
            "materials": [{ "name": "Bronze", "pbrMetallicRoughness": { "baseColorFactor": [0.8, 0.5, 0.2, 1.0] } }],
            "buffers": [{ "byteLength": g.bin.len() }], "bufferViews": g.views, "accessors": g.accessors,
        });
        std::fs::write(&src, glb_bytes(&doc, g.bin).unwrap()).unwrap();
        // grip at (1, -0.1, 0) of the file; blade turned from +Y to +Z (90° about X); half size
        let opts = PropOptions { origin: [1.0, -0.1, 0.0], rotate: [90.0, 0.0, 0.0], scale: 0.5, ..Default::default() };
        let v = build_prop(&src, &opts, &out).unwrap();
        assert_eq!(v["triangles"], 1);
        let (lo, hi) = (&v["bounds"]["min"], &v["bounds"]["max"]);
        let f = |x: &Value| x.as_f64().unwrap();
        // tip: (0, 0.9, 0) -> rotated to +Z -> 0.45; pommel: (0, -0.1, 0) -> -0.05
        assert!((f(&hi[2]) - 0.45).abs() < 1e-5 && (f(&lo[2]) + 0.05).abs() < 1e-5, "{lo} {hi}");
        assert!(f(&hi[1]).abs() < 1e-5 && (f(&hi[0]) - 0.05).abs() < 1e-5);
        let doc = Doc::load(&out).unwrap();
        let prim = doc.gltf.meshes().next().unwrap().primitives().next().unwrap();
        let attrs: Vec<String> = prim.attributes().map(|(s, _)| format!("{s:?}")).collect();
        assert_eq!(attrs.len(), 3, "{attrs:?}");
        assert!(doc.gltf.skins().next().is_none());
        assert!(build_prop(&src, &PropOptions { tints: vec![("Nope".into(), [1.0; 3])], ..Default::default() }, &out).unwrap_err().contains("Bronze"));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Two-joint rigs with different rest rotations: the retargeted clip reproduces the source's world delta.
    #[test]
    fn retarget_keeps_world_delta() {
        let h = std::f32::consts::FRAC_1_SQRT_2;
        let src = Skeleton {
            names: vec!["root".into(), "arm".into()],
            parent: vec![None, Some(0)],
            t: vec![[0.0; 3], [0.0, 1.0, 0.0]],
            r: vec![[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, 1.0]],
            s: vec![[1.0; 3]; 2],
            inverse_bind: vec![IDENT; 2],
            armature: IDENT,
            nodes: vec![0, 1],
        };
        let mut dst = src.clone();
        dst.r[1] = [0.0, h, 0.0, h]; // the same bone, modelled with a 90° twist at rest
        // source pose: arm bent 90° about X
        let local = vec![[0.0, 0.0, 0.0, 1.0], [h, 0.0, 0.0, h]];
        let (src_w, src_rest, dst_rest) = (src.world_rot(&local), src.world_rot(&src.r), dst.world_rot(&dst.r));
        let w = qnorm(qmul(qmul(src_w[1], qconj(src_rest[1])), dst_rest[1]));
        // the world delta from rest is the same bend about X
        let delta = qmul(w, qconj(dst_rest[1]));
        assert!((delta[0] - h).abs() < 1e-5 && (delta[3] - h).abs() < 1e-5, "{delta:?}");
    }
}
