//! `we-cluster` CLI.
//!
//! ```text
//! we-cluster build in.glb -o out.wecl [--json] [--max-tris 128] [--max-verts 128] [--group 16] [foliage options]
//! we-cluster gen --kind tree|terrain|rock|bulb --tris N [--seed S] -o out.glb [--wecl out.wecl] [--json] [foliage options]
//! we-cluster info file.wecl [--json]
//! we-cluster cut file.wecl [--threshold 1] [--height 1080] [--fov 60] [--json]
//! we-cluster bake-impostor file.wecl [--tile 256]
//! we-cluster atlas file.wecl...            (PNG impostor atlases of older files -> .wetex, names updated in the .wecl)
//! we-cluster heightfield terrain.wecl...   (<stem>.wehf: the walkable height grid, decision 0026)
//! we-cluster tex <in.png|jpg>... -o <dir/stem> --kind color|normal|data [--size N] [--quality 1]
//! we-cluster texgen --preset bark[,leaf...] -o <dir> --name <stem> [--size 512] [--seed 1] [--png]
//! we-cluster character body.gltf [more.gltf...] --clips lib.glb[,lib2.glb] --keep Idle_Loop,Walk_Loop -o <dir/stem.glb>
//! ```
//! we-cluster prop sword.gltf -o <dir/sword.glb> [--origin x,y,z] [--rotate rx,ry,rz] [--scale s]   (static .glb for `Prop`)
//! `character`: skinned meshes + an animation library -> one `.glb` (one skeleton, only the kept clips, retargeted
//! by joint name) + `<stem>.<material>.base|normal|orm.wetex` for the facade's `Character` (see `character.rs`).
//! Textures: `build` carries the glTF materials' textures through (`<out>.base|normal|orm|emissive.wetex`
//! next to the `.wecl`, one array layer per material slot; `--max-texture 2048`, `--no-textures`);
//! `gen --texgen bark,leaf [--tex-size 512] [--uv-scale 1] [--triplanar]` gives a generated mesh
//! procedural CC0 materials the same way (one preset per slot: tree slot 0 = bark, 1 = leaf cards).
//! Foliage options: `--foliage <glob>` (glTF mesh/node/material names that are foliage; also
//! `extras.we_foliage`), `--grass <glob>` (those cards are grass blades: see `FoliageOptions::blades`),
//! `--max-card-radius <fraction>`, `--no-foliage`, `--no-impostor`, `--foliage-error <scale>`,
//! `--impostor-grid <frames per side>`, `--impostor-tile <texels>`. The impostor atlases are written next to the `.wecl` as
//! `<stem>.impostor.albedo|normal.wetex` (KTX2 with prebuilt mips, decision 0026). Terrain: `gen --kind terrain` and
//! `build --heightfield` also write `<stem>.wehf` (height grid of the finest level; the facade's `Heightfield` loads it
//! instead of the whole terrain mesh).

use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;
use we_cluster::material::{self, Material, SLOT_FLAG_DOUBLE_SIDED, SLOT_FLAG_TRIPLANAR};
use we_cluster::tex::{self, TexKind, TexOptions};
use we_cluster::{CardOptions, BuildOptions, WeclFile, build_wecl, cut_curve, file_stats, gltf_io, procgen, texgen};

const USAGE: &str = "usage:
  we-cluster build <in.glb|in.gltf> -o <out.wecl> [--json] [--max-tris 128] [--max-verts 128] [--group 16] [FOLIAGE]
  we-cluster gen --kind tree|terrain|rock|bulb --tris <N> [--seed 1] [-o out.glb] [--wecl out.wecl] [--json] [FOLIAGE]
  we-cluster info <file.wecl> [--json]
  we-cluster cut <file.wecl> [--threshold 1] [--height 1080] [--fov 60] [--json]
  we-cluster bake-impostor <file.wecl> [--tile 256]
  we-cluster atlas <file.wecl>...        PNG impostor atlases (files made before decision 0026) -> .wetex; renames them in the .wecl
  we-cluster heightfield <terrain.wecl>... writes <stem>.wehf (height grid; `gen --kind terrain` and `build --heightfield` do it too)
  we-cluster tex <in.png|in.jpg>... -o <dir/stem> --kind color|normal|data [--size N] [--quality 0..4]
  we-cluster texgen --preset bark|rock|ground|leaf|needles|planks[,...] -o <dir> --name <stem> [--size 512] [--seed 1] [--png]
  we-cluster character <body.gltf|glb> [<more meshes>...] --clips <lib.glb>[,<lib2.glb>] [--keep Idle_Loop,Walk_Loop,...] -o <dir/stem.glb>
         [--head-from <fullbody.gltf>] [--head-joints Head,neck_01] [--translate root,pelvis] [--fps 30] [--max-texture 1024] [--no-textures]
         [--tint <material>=<rrggbb>]... (multiplies that material's base colour: grey hair/brow textures)
         [--double-sided | --single-sided] (all materials; characters that agree on it share their pipelines)
         skinned glTF + animation library -> one .glb for `Character` (first file = skeleton; clips retargeted by joint name)
  we-cluster prop <in.gltf|glb> -o <dir/stem.glb> [--scale 1] [--origin x,y,z] [--rotate rx,ry,rz] [--normal-maps] [--double-sided] [--max-texture 512] [--tint ..]
         static mesh -> one small .glb for `Prop` (grip at --origin, then rotated (degrees), then scaled; textures as .wetex)
TERRAIN (build): [--heightfield]
COLLISION (build): [--collider] [--collider-error 0.02]  writes <stem>.wecol for `SolidMesh` (floors, stairs, doorways; leaves marked with --foliage left out)
TEXTURES (build/gen): [--max-texture 2048] [--no-textures] [--texgen preset,...] [--tex-size 512] [--uv-scale 1] [--triplanar] [--quality 1]
FOLIAGE: [--foliage <name-glob>] [--no-foliage] [--no-impostor] [--foliage-error 0.2] [--impostor-grid 8] [--impostor-tile 128] [--max-card-radius 0.05]
GRASS: [--grass <name-glob>] [--max-blade-aspect 1.5]  (blades thin to fewer, wider single-triangle blades; no card)
CARD: far picture of the whole model, on by default (ground, flat and very simple models get none); [--no-impostor] [--impostor-grid 8] [--impostor-tile 64|128]";

const DISTANCES: [f32; 9] = [1.5, 2.0, 4.0, 8.0, 16.0, 32.0, 64.0, 128.0, 256.0];

struct Args {
    pos: Vec<String>,
    flags: Vec<(String, Option<String>)>,
}

impl Args {
    fn parse() -> Args {
        let mut pos = Vec::new();
        let mut flags = Vec::new();
        let mut it = std::env::args().skip(1);
        while let Some(a) = it.next() {
            if a == "--json" || a == "--no-foliage" || a == "--no-impostor" || a == "--no-textures" || a == "--png" || a == "--triplanar" || a == "--heightfield" || a == "--collider" || a == "--normal-maps" || a == "--double-sided" || a == "--single-sided" {
                flags.push((a, None));
            } else if a.starts_with('-') {
                let v = it.next();
                flags.push((a, v));
            } else {
                pos.push(a);
            }
        }
        Args { pos, flags }
    }
    fn has(&self, k: &str) -> bool {
        self.flags.iter().any(|(f, _)| f == k)
    }
    fn get(&self, k: &str) -> Option<&str> {
        self.flags.iter().find(|(f, _)| f == k).and_then(|(_, v)| v.as_deref())
    }
    fn num<T: std::str::FromStr>(&self, k: &str, default: T) -> Result<T, String> {
        match self.get(k) {
            None => Ok(default),
            Some(v) => v.parse().map_err(|_| format!("bad value for {k}: {v}")),
        }
    }
}

fn build_options(a: &Args, out: &std::path::Path, terrain: bool) -> Result<BuildOptions, String> {
    let d = BuildOptions::default();
    let mut foliage = d.foliage.clone();
    foliage.enabled = !a.has("--no-foliage");
    foliage.impostor = !a.has("--no-impostor");
    foliage.error_scale = a.num("--foliage-error", foliage.error_scale)?;
    foliage.impostor_tile = a.num("--impostor-tile", foliage.impostor_tile)?;
    foliage.impostor_grid = a.num("--impostor-grid", foliage.impostor_grid)?;
    let mut card = CardOptions { enabled: foliage.impostor && !terrain, grid: foliage.impostor_grid, ..d.card };
    if a.get("--impostor-tile").is_some() {
        card.tile = Some(foliage.impostor_tile);
    }
    foliage.max_card_radius = a.num("--max-card-radius", foliage.max_card_radius)?;
    if a.flags.iter().any(|(f, _)| f == "--grass") {
        // grass blades: widen sideways, single-triangle survivors, no impostor root (a flat billboard)
        foliage.blades = true;
        foliage.impostor = false;
        card.enabled = false;
        foliage.max_blade_aspect = a.num("--max-blade-aspect", foliage.max_blade_aspect)?;
    }
    foliage.atlas_stem = format!("{}.impostor", out.file_stem().and_then(|s| s.to_str()).unwrap_or("mesh"));
    card.atlas_stem = foliage.atlas_stem.clone();
    Ok(BuildOptions {
        max_triangles: a.num("--max-tris", d.max_triangles)?,
        max_vertices: a.num("--max-verts", d.max_vertices)?,
        partition_size: a.num("--group", d.partition_size)?,
        foliage,
        card,
        ..d
    })
}

fn out_dir(out: &std::path::Path) -> &std::path::Path {
    out.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."))
}

fn tex_options(a: &Args) -> Result<TexOptions, String> {
    Ok(TexOptions { quality: a.num("--quality", TexOptions::default().quality)?, ..TexOptions::default() })
}

/// Material slot for a texgen preset (factors 1 so the textures speak; leaf cards masked + two-sided).
fn preset_material(p: texgen::Preset, size: u32, seed: u64, uv_scale: f32, triplanar: bool) -> Material {
    let t = texgen::generate(p, size, seed);
    let card = matches!(p, texgen::Preset::Leaf | texgen::Preset::Needles);
    Material {
        name: p.name().into(),
        roughness: 1.0,
        metallic: 0.0,
        alpha_cutoff: if card { 0.5 } else { 0.0 },
        uv_scale: if card { 1.0 } else { uv_scale },
        flags: if card { SLOT_FLAG_DOUBLE_SIDED } else if triplanar { SLOT_FLAG_TRIPLANAR } else { 0 },
        images: [Some(t.base), Some(t.normal), Some(t.orm), None],
        ..Material::default()
    }
}

fn presets(list: &str) -> Result<Vec<texgen::Preset>, String> {
    list.split(',').map(|n| texgen::Preset::parse(n.trim()).ok_or(format!("unknown texture preset `{n}` (bark|rock|ground|leaf|needles|planks)"))).collect()
}

/// `terrain`: also write the `.wehf` height grid (as `--heightfield`).
/// `--tint <material>=<rrggbb>` (sRGB hex) flags as linear multipliers.
fn tints(a: &Args) -> Result<Vec<(String, [f32; 3])>, String> {
    a.flags
        .iter()
        .filter(|(f, _)| f == "--tint")
        .filter_map(|(_, v)| v.as_deref())
        .map(|v| {
            let (name, hex) = v.split_once('=').ok_or(format!("bad --tint '{v}': want <material>=<rrggbb>"))?;
            let n = u32::from_str_radix(hex.trim_start_matches('#'), 16).map_err(|_| format!("bad --tint colour '{hex}'"))?;
            let ch = |s: u32| tex::srgb_to_linear(((n >> s) & 255) as f32 / 255.0);
            Ok((name.to_string(), [ch(16), ch(8), ch(0)]))
        })
        .collect()
}

fn build_and_write(mut mesh: we_cluster::SourceMesh, out: &PathBuf, a: &Args, terrain: bool) -> Result<Value, String> {
    let opts = build_options(a, out, terrain || a.has("--heightfield"))?;
    let t = Instant::now();
    // Textures first: their .wetex names go into the .wecl material section.
    let mut textures = Value::Null;
    if a.has("--no-textures") {
        mesh.materials.iter_mut().for_each(|m| m.images = [None, None, None, None]);
    }
    if mesh.materials.iter().any(|m| m.images.iter().any(Option::is_some)) {
        let stem = out.file_stem().and_then(|s| s.to_str()).unwrap_or("mesh").to_string();
        let mut names: [String; 4] = Default::default();
        textures = material::write_material_textures(out_dir(out), &stem, &mesh.materials, a.num("--max-texture", 2048)?, &tex_options(a)?, &mut names)?;
        mesh.texture_names = names;
    }
    // before the build: it appends derived vertices to the mesh
    let mut collider = Value::Null;
    if a.has("--collider") {
        let c = we_cluster::collider::build_collider(&mesh, a.num("--collider-error", 0.02f32)?)?;
        let (path, b) = (out.with_extension("wecol"), c.encode());
        std::fs::write(&path, &b).map_err(|e| format!("{}: {e}", path.display()))?;
        collider = json!({ "wecol": path.display().to_string(), "bytes": b.len(), "triangles": c.triangles.len() });
    }
    let (bytes, dag) = build_wecl(&mut mesh, &opts)?;
    let total = t.elapsed().as_secs_f64();
    std::fs::write(out, &bytes).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut atlas = Vec::new();
    if let Some(b) = &dag.impostor {
        let dir = out.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
        we_cluster::impostor::write_atlas(dir, b, &tex_options(a)?)?;
        atlas = vec![dir.join(&b.albedo_name).display().to_string(), dir.join(&b.normal_name).display().to_string()];
    }
    let heightfield = if a.has("--heightfield") || terrain { we_cluster::write_height_grid(out)? } else { Value::Null };
    let f = WeclFile::parse(&bytes)?;
    Ok(json!({
        "textures": textures,
        "impostor_atlas": atlas,
        "no_card": dag.no_card,
        "heightfield": heightfield,
        "collider": collider,
        "output": out.display().to_string(),
        "build_seconds": (dag.build_seconds * 1000.0).round() / 1000.0,
        "total_seconds": (total * 1000.0).round() / 1000.0,
        "options": { "max_triangles": opts.max_triangles, "max_vertices": opts.max_vertices, "partition_size": opts.partition_size,
                     "foliage": opts.foliage.enabled, "impostor": opts.foliage.impostor, "foliage_error_scale": opts.foliage.error_scale },
        "stats": file_stats(&f),
        "cut": cut_curve(&f, 1.0, 1080.0, 60.0, &DISTANCES),
    }))
}

fn print_human(v: &Value) {
    let s = v.get("stats").unwrap_or(v);
    if let Some(out) = v.get("output") {
        println!("wrote {}", out.as_str().unwrap_or(""));
    }
    if let Some(c) = v.get("collider").filter(|c| !c.is_null()) {
        println!("wrote {} ({} triangles, {} bytes)", c["wecol"].as_str().unwrap_or(""), c["triangles"], c["bytes"]);
    }
    if let Some(t) = v.get("build_seconds") {
        println!("build: {t} s (total {} s)", v["total_seconds"]);
    }
    println!(
        "source {} tris, {} levels, {} clusters, {} groups, {} bytes ({} B/src tri), DAG/source {}",
        s["source_triangles"], s["levels"], s["clusters"], s["groups"], s["bytes"], s["bytes_per_source_triangle"], s["dag_over_source"]
    );
    if s["foliage_source_triangles"].as_u64().unwrap_or(0) > 0 {
        println!("foliage: {} source triangles as cards", s["foliage_source_triangles"]);
    }
    match v["no_card"].as_str() {
        Some(why) if !why.is_empty() => println!("card: none ({why})"),
        _ => println!("card: {}", s["impostor"]),
    }
    println!("level  clusters   triangles  fill   err_median(rel)  foliage: tris  err_median(rel)");
    for l in s["per_level"].as_array().into_iter().flatten() {
        println!(
            "{:>5} {:>9} {:>11}  {:.2}   {:.3e}        {:>11}  {:.3e}",
            l["level"], l["clusters"], l["triangles"], l["fill"].as_f64().unwrap_or(0.0), l["error_median_rel"].as_f64().unwrap_or(0.0),
            l["foliage_triangles"], l["foliage_error_median_rel"].as_f64().unwrap_or(0.0)
        );
    }
    if let Some(c) = v.get("cut") {
        println!("cut @ {} px, {} px viewport: distance(radii) -> triangles", c["threshold_px"], c["viewport_height"]);
        for r in c["rows"].as_array().into_iter().flatten() {
            println!("  {:>6} -> {:>10} ({} clusters)", r["distance_radii"], r["triangles"], r["clusters"]);
        }
    }
}

fn run() -> Result<(), String> {
    let a = Args::parse();
    let cmd = a.pos.first().map(String::as_str).ok_or(USAGE)?;
    let json_out = a.has("--json");
    let result = match cmd {
        "build" => {
            let input = PathBuf::from(a.pos.get(1).ok_or(USAGE)?);
            let out = PathBuf::from(a.get("-o").ok_or("missing -o <out.wecl>")?);
            let t = Instant::now();
            let globs: Vec<String> = a.flags.iter().filter(|(f, _)| f == "--foliage" || f == "--grass").filter_map(|(_, v)| v.clone()).collect();
            let mesh = gltf_io::load_gltf_with(&input, &globs)?;
            let load = t.elapsed().as_secs_f64();
            let mut v = build_and_write(mesh, &out, &a, false)?;
            v["input"] = json!(input.display().to_string());
            v["load_seconds"] = json!((load * 1000.0).round() / 1000.0);
            v
        }
        "gen" => {
            let kind = procgen::Kind::parse(a.get("--kind").ok_or("missing --kind tree|terrain|rock|bulb")?).ok_or("unknown --kind")?;
            let tris: usize = a.num("--tris", 1_000_000)?;
            let seed: u64 = a.num("--seed", 1)?;
            let t = Instant::now();
            let mut mesh = procgen::generate(kind, tris, seed);
            if let Some(list) = a.get("--texgen") {
                let size = a.num("--tex-size", 512u32)?;
                let (uv, tri) = (a.num("--uv-scale", 1.0f32)?, a.has("--triplanar"));
                mesh.materials = presets(list)?.into_iter().enumerate().map(|(i, p)| preset_material(p, size, seed + i as u64, uv, tri)).collect();
            }
            let gen_s = t.elapsed().as_secs_f64();
            let mut v = json!({ "kind": kind.name(), "seed": seed, "triangles": mesh.triangle_count(), "vertices": mesh.vertex_count(), "gen_seconds": (gen_s * 1000.0).round() / 1000.0 });
            if let Some(o) = a.get("-o") {
                gltf_io::write_glb(&mesh, &PathBuf::from(o))?;
                v["glb"] = json!(o);
            }
            if let Some(w) = a.get("--wecl") {
                let b = build_and_write(mesh, &PathBuf::from(w), &a, kind == procgen::Kind::Terrain)?;
                v["build"] = b;
            }
            v
        }
        "info" | "cut" => {
            let p = PathBuf::from(a.pos.get(1).ok_or(USAGE)?);
            let bytes = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            let f = WeclFile::parse(&bytes)?;
            let mut v = json!({ "stats": file_stats(&f) });
            if cmd == "cut" {
                v["cut"] = cut_curve(&f, a.num("--threshold", 1.0)?, a.num("--height", 1080.0)?, a.num("--fov", 60.0)?, &DISTANCES);
            }
            v
        }
        "bake-impostor" => {
            let p = PathBuf::from(a.pos.get(1).ok_or(USAGE)?);
            let bytes = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            let f = WeclFile::parse(&bytes)?;
            let tile: u32 = a.num("--tile", f.impostor.as_ref().map_or(128, |i| i.layout.tile))?;
            let mut b = we_cluster::impostor::rebake(&f, tile)?;
            let dir = out_dir(&p);
            // files made before decision 0026 name PNG atlases: write .wetex and rename them in the .wecl
            let renamed = rename_atlases(&p, &bytes, &mut b.albedo_name, &mut b.normal_name)?;
            we_cluster::impostor::write_atlas(dir, &b, &tex_options(&a)?)?;
            json!({ "albedo": dir.join(&b.albedo_name).display().to_string(), "normal": dir.join(&b.normal_name).display().to_string(),
                    "size": b.width(), "grid": b.layout.grid, "tile": b.layout.tile, "renamed_in_wecl": renamed })
        }
        "atlas" => {
            let mut done = vec![];
            for p in a.pos[1..].iter().map(PathBuf::from) {
                let bytes = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                let f = WeclFile::parse(&bytes)?;
                let Some(info) = &f.impostor else {
                    done.push(json!({ "wecl": p.display().to_string(), "skipped": "no impostor" }));
                    continue;
                };
                let dir = out_dir(&p);
                let (wa, ha, albedo) = we_cluster::impostor::read_png(&dir.join(&info.albedo_name))?;
                let (_, _, normal_depth) = we_cluster::impostor::read_png(&dir.join(&info.normal_name))?;
                if wa != info.layout.atlas_size() || ha != wa {
                    return Err(format!("{}: atlas is {wa}x{ha}, the .wecl says {}", info.albedo_name, info.layout.atlas_size()));
                }
                let mut b = we_cluster::impostor::ImpostorBake {
                    layout: info.layout.clone(),
                    albedo,
                    normal_depth,
                    albedo_name: info.albedo_name.clone(),
                    normal_name: info.normal_name.clone(),
                };
                let old = [info.albedo_name.clone(), info.normal_name.clone()];
                let renamed = rename_atlases(&p, &bytes, &mut b.albedo_name, &mut b.normal_name)?;
                let enc = we_cluster::impostor::write_atlas(dir, &b, &tex_options(&a)?)?;
                done.push(json!({ "wecl": p.display().to_string(), "atlas": [b.albedo_name, b.normal_name], "renamed_in_wecl": renamed,
                                  "png_no_longer_used": if renamed { json!(old) } else { Value::Null }, "encode": enc }));
            }
            if done.is_empty() {
                return Err(USAGE.into());
            }
            json!({ "files": done })
        }
        "heightfield" => {
            let files: Vec<Value> = a.pos[1..].iter().map(|p| we_cluster::write_height_grid(std::path::Path::new(p))).collect::<Result<_, _>>()?;
            if files.is_empty() {
                return Err(USAGE.into());
            }
            json!({ "files": files })
        }
        "tex" => {
            let out = PathBuf::from(a.get("-o").ok_or("missing -o <dir/stem>")?);
            let kind = TexKind::parse(a.get("--kind").unwrap_or("color")).ok_or("bad --kind (color|normal|data)")?;
            let mut layers = a.pos[1..].iter().map(|p| tex::Rgba8::load(std::path::Path::new(p))).collect::<Result<Vec<_>, _>>()?;
            if layers.is_empty() {
                return Err(USAGE.into());
            }
            let side = |v: u32| v.next_power_of_two().max(4);
            let size: u32 = a.num("--size", side(layers[0].w.max(layers[0].h)))?;
            layers = layers.iter().map(|l| l.resized(side(size), side(size), kind.srgb())).collect();
            let stem = out.file_name().and_then(|s| s.to_str()).ok_or("bad -o")?.to_string();
            tex::write_wetex(out_dir(&out), &stem, kind, &layers, &tex_options(&a)?)?
        }
        "character" => {
            let out = PathBuf::from(a.get("-o").ok_or("missing -o <dir/stem.glb>")?);
            let list = |k: &str| a.get(k).map(|v| v.split(',').filter(|s| !s.is_empty()).map(str::to_string).collect::<Vec<_>>());
            let d = we_cluster::character::CharacterOptions::default();
            let opts = we_cluster::character::CharacterOptions {
                meshes: a.pos[1..].iter().map(PathBuf::from).collect(),
                head_from: a.get("--head-from").map(PathBuf::from),
                head_joints: list("--head-joints").unwrap_or(d.head_joints),
                clip_files: list("--clips").unwrap_or_default().into_iter().map(PathBuf::from).collect(),
                keep: list("--keep").unwrap_or_default(),
                translate: list("--translate").unwrap_or(d.translate),
                fps: a.num("--fps", d.fps)?,
                double_sided: if a.has("--double-sided") { Some(true) } else if a.has("--single-sided") { Some(false) } else { None },
                tints: tints(&a)?,
                max_texture: a.num("--max-texture", d.max_texture)?,
                textures: !a.has("--no-textures"),
                tex: tex_options(&a)?,
            };
            if opts.meshes.is_empty() {
                return Err(USAGE.into());
            }
            we_cluster::character::build_character(&opts, &out)?
        }
        "prop" => {
            let input = PathBuf::from(a.pos.get(1).ok_or(USAGE)?);
            let out = PathBuf::from(a.get("-o").ok_or("missing -o <dir/stem.glb>")?);
            let v3 = |k: &str| -> Result<[f32; 3], String> {
                match a.get(k) {
                    None => Ok([0.0; 3]),
                    Some(v) => {
                        let p: Vec<f32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                        if p.len() == 3 { Ok([p[0], p[1], p[2]]) } else { Err(format!("bad {k} '{v}': want x,y,z")) }
                    }
                }
            };
            let d = we_cluster::character::PropOptions::default();
            let opts = we_cluster::character::PropOptions {
                scale: a.num("--scale", d.scale)?,
                origin: v3("--origin")?,
                rotate: v3("--rotate")?,
                normal_maps: a.has("--normal-maps"),
                double_sided: a.has("--double-sided"),
                max_texture: a.num("--max-texture", d.max_texture)?,
                textures: !a.has("--no-textures"),
                tints: tints(&a)?,
                tex: tex_options(&a)?,
            };
            we_cluster::character::build_prop(&input, &opts, &out)?
        }
        "texgen" => {
            let dir = PathBuf::from(a.get("-o").ok_or("missing -o <dir>")?);
            let list = presets(a.get("--preset").ok_or("missing --preset")?)?;
            let name = a.get("--name").map(str::to_string).unwrap_or_else(|| list.iter().map(|p| p.name()).collect::<Vec<_>>().join("-"));
            let (size, seed): (u32, u64) = (a.num("--size", 512)?, a.num("--seed", 1)?);
            std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let sets: Vec<texgen::TextureSet> = list.iter().enumerate().map(|(i, p)| texgen::generate(*p, size, seed + i as u64)).collect();
            if a.has("--png") {
                for (p, t) in list.iter().zip(&sets) {
                    for (m, img) in [("base", &t.base), ("normal", &t.normal), ("orm", &t.orm)] {
                        img.write_png(&dir.join(format!("{name}.{}.{m}.png", p.name())))?;
                    }
                }
            }
            let topts = tex_options(&a)?;
            let base = tex::write_wetex(&dir, &format!("{name}.base"), TexKind::Color, &sets.iter().map(|t| t.base.clone()).collect::<Vec<_>>(), &topts)?;
            let normal = tex::write_wetex(&dir, &format!("{name}.normal"), TexKind::Normal, &sets.iter().map(|t| t.normal.clone()).collect::<Vec<_>>(), &topts)?;
            let orm = tex::write_wetex(&dir, &format!("{name}.orm"), TexKind::Data, &sets.iter().map(|t| t.orm.clone()).collect::<Vec<_>>(), &topts)?;
            json!({ "presets": list.iter().map(|p| p.name()).collect::<Vec<_>>(), "license": "CC0-1.0 (procedural, we-cluster texgen)", "base": base, "normal": normal, "orm": orm })
        }
        _ => return Err(USAGE.into()),
    };
    if json_out {
        println!("{}", serde_json::to_string_pretty(&result).unwrap());
    } else if let Some(b) = result.get("build") {
        println!("generated {} {} tris", result["kind"], result["triangles"]);
        print_human(b);
    } else if cmd == "gen" || cmd == "character" || cmd == "prop" || cmd == "bake-impostor" || cmd == "tex" || cmd == "texgen" || cmd == "atlas" || cmd == "heightfield" {
        println!("{result}");
    } else {
        print_human(&result);
    }
    Ok(())
}

/// Atlas names not ending in `.wetex` (PNG atlases of files made before decision 0026) become `<stem>.wetex` and
/// the `.wecl` at `path` is rewritten with them. Returns whether it was.
fn rename_atlases(path: &std::path::Path, bytes: &[u8], albedo: &mut String, normal: &mut String) -> Result<bool, String> {
    if albedo.ends_with(".wetex") && normal.ends_with(".wetex") {
        return Ok(false);
    }
    let to = |n: &str| format!("{}.wetex", n.strip_suffix(".png").unwrap_or(n));
    (*albedo, *normal) = (to(albedo), to(normal));
    let out = we_cluster::format::set_impostor_names(bytes, albedo, normal)?;
    std::fs::write(path, out).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(true)
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
