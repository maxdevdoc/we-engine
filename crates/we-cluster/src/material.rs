//! Material slots of a `.wecl` v3 (glTF metallic-roughness, one record per slot) and their texture
//! images before encoding. The runtime multiplies factor × texture × vertex colour × instance tint;
//! textures are 2D arrays with one layer per slot (`.wetex`, see [`crate::tex`]).

use crate::tex::{Rgba8, TexKind, TexOptions, write_wetex};
use serde_json::{Value, json};
use std::path::Path;

/// Bytes per slot record in the material section.
pub const SLOT_BYTES: usize = 64;
pub const SLOT_FLAG_DOUBLE_SIDED: u32 = 1;
/// The slot uses triplanar mapping (mesh-space position × uv_scale) instead of UV 0.
pub const SLOT_FLAG_TRIPLANAR: u32 = 2;
/// Texture array order in the section and in [`crate::SourceMesh::texture_names`].
pub const TEXTURES: [(&str, TexKind); 4] = [("base", TexKind::Color), ("normal", TexKind::Normal), ("orm", TexKind::Data), ("emissive", TexKind::Color)];

/// One material slot (linear factors, glTF semantics).
#[derive(Clone, Debug, PartialEq)]
pub struct Material {
    pub name: String,
    pub base_color: [f32; 4],
    pub emissive: [f32; 3],
    /// 0 = opaque; > 0 = alpha mask cutoff (glTF `MASK`).
    pub alpha_cutoff: f32,
    pub roughness: f32,
    pub metallic: f32,
    /// Bevy's `reflectance` (F0 = 0.16 r² for dielectrics); glTF has none -> 0.5.
    pub reflectance: f32,
    pub normal_scale: f32,
    pub occlusion_strength: f32,
    /// Texture coordinate multiplier (tiling).
    pub uv_scale: f32,
    pub flags: u32,
    /// Images before encoding (not stored in the `.wecl`): base colour (sRGB, alpha), normal,
    /// ORM (R occlusion, G roughness, B metallic), emissive (sRGB).
    pub images: [Option<Rgba8>; 4],
}

impl Default for Material {
    fn default() -> Self {
        Material {
            name: String::new(),
            base_color: [1.0; 4],
            emissive: [0.0; 3],
            alpha_cutoff: 0.0,
            roughness: 1.0,
            metallic: 1.0,
            reflectance: 0.5,
            normal_scale: 1.0,
            occlusion_strength: 1.0,
            uv_scale: 1.0,
            flags: 0,
            images: [None, None, None, None],
        }
    }
}

/// Decoded material section.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MaterialTable {
    pub slots: Vec<Material>,
    /// `.wetex` names (relative to the `.wecl`), empty = none: base, normal, orm, emissive.
    pub textures: [String; 4],
}

fn put_str(b: &mut Vec<u8>, s: &str) {
    b.extend_from_slice(&(s.len() as u32).to_le_bytes());
    b.extend_from_slice(s.as_bytes());
    while !b.len().is_multiple_of(4) {
        b.push(0);
    }
}

/// Section layout: `slot_count, 0, 0, 0`, then `slot_count × 64 B` records, then 4 strings
/// (`u32` length + UTF-8, padded to 4): texture array names.
pub fn encode_section(slots: &[Material], textures: &[String; 4]) -> Vec<u8> {
    let mut b = Vec::new();
    for v in [slots.len() as u32, 0, 0, 0] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for m in slots {
        let f = [
            m.base_color[0], m.base_color[1], m.base_color[2], m.base_color[3],
            m.emissive[0], m.emissive[1], m.emissive[2], m.alpha_cutoff,
            m.roughness, m.metallic, m.reflectance, m.normal_scale,
            m.occlusion_strength, m.uv_scale,
        ];
        for x in f {
            b.extend_from_slice(&x.to_le_bytes());
        }
        b.extend_from_slice(&m.flags.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
    }
    for t in textures {
        put_str(&mut b, t);
    }
    b
}

pub fn decode_section(s: &[u8]) -> Result<MaterialTable, String> {
    let w = |i: usize| -> Result<u32, String> {
        s.get(i * 4..i * 4 + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or_else(|| "truncated material section".to_string())
    };
    let f = |i: usize| -> Result<f32, String> { w(i).map(f32::from_bits) };
    let n = w(0)? as usize;
    if n > 255 {
        return Err(format!("material section: {n} slots (max 255)"));
    }
    let mut slots = Vec::with_capacity(n);
    for k in 0..n {
        let o = 4 + k * 16;
        slots.push(Material {
            name: String::new(),
            base_color: [f(o)?, f(o + 1)?, f(o + 2)?, f(o + 3)?],
            emissive: [f(o + 4)?, f(o + 5)?, f(o + 6)?],
            alpha_cutoff: f(o + 7)?,
            roughness: f(o + 8)?,
            metallic: f(o + 9)?,
            reflectance: f(o + 10)?,
            normal_scale: f(o + 11)?,
            occlusion_strength: f(o + 12)?,
            uv_scale: f(o + 13)?,
            flags: w(o + 14)?,
            images: [None, None, None, None],
        });
    }
    let mut at = (4 + n * 16) * 4;
    let mut textures: [String; 4] = Default::default();
    for t in &mut textures {
        let len = s.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize).ok_or("truncated texture name")?;
        let b = s.get(at + 4..at + 4 + len).ok_or("truncated texture name")?;
        *t = String::from_utf8(b.to_vec()).map_err(|_| "texture name is not UTF-8")?;
        at = (at + 4 + len).next_multiple_of(4);
    }
    Ok(MaterialTable { slots, textures })
}

/// Encodes the slots' images into up to four `.wetex` arrays next to the `.wecl` (`<stem>.<map>.wetex`):
/// all layers resized to one power-of-two size (the largest image, ≤ `max_size`); slots without an
/// image get the neutral texel. Maps that no slot has are skipped (the runtime binds a neutral 1×1).
/// Fills `names` with the `.wetex` file names; returns per-map JSON.
pub fn write_material_textures(dir: &Path, stem: &str, slots: &[Material], max_size: u32, opts: &TexOptions, names: &mut [String; 4]) -> Result<Value, String> {
    let mut out = serde_json::Map::new();
    for (k, (map, kind)) in TEXTURES.iter().enumerate() {
        let imgs: Vec<&Rgba8> = slots.iter().filter_map(|m| m.images[k].as_ref()).collect();
        if imgs.is_empty() {
            continue;
        }
        let side = |v: u32| v.next_power_of_two().clamp(4, max_size.max(4));
        let w = imgs.iter().map(|i| side(i.w)).max().unwrap_or(4);
        let h = imgs.iter().map(|i| side(i.h)).max().unwrap_or(4);
        let layers: Vec<Rgba8> =
            slots.iter().map(|m| m.images[k].as_ref().map_or_else(|| Rgba8::new(w, h, kind.neutral()), |i| i.resized(w, h, kind.srgb()))).collect();
        let v = write_wetex(dir, &format!("{stem}.{map}"), *kind, &layers, opts)?;
        names[k] = v["wetex"].as_str().unwrap_or_default().to_string();
        out.insert(map.to_string(), v);
    }
    Ok(Value::Object(out))
}

/// JSON summary of a table (for `we-cluster info`).
pub fn table_json(t: &MaterialTable) -> Value {
    json!({
        "textures": t.textures,
        "slots": t.slots.iter().map(|m| json!({
            "base_color": m.base_color, "emissive": m.emissive, "alpha_cutoff": m.alpha_cutoff, "roughness": m.roughness,
            "metallic": m.metallic, "reflectance": m.reflectance, "normal_scale": m.normal_scale,
            "occlusion_strength": m.occlusion_strength, "uv_scale": m.uv_scale, "flags": m.flags,
        })).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_roundtrip() {
        let slots = vec![
            Material { base_color: [0.5, 0.25, 0.125, 1.0], roughness: 0.7, metallic: 0.0, ..Default::default() },
            Material { alpha_cutoff: 0.5, flags: SLOT_FLAG_DOUBLE_SIDED, emissive: [1.0, 2.0, 3.0], ..Default::default() },
        ];
        let names = ["a.base.wetex".to_string(), String::new(), "a.orm.wetex".to_string(), String::new()];
        let t = decode_section(&encode_section(&slots, &names)).unwrap();
        assert_eq!(t.textures, names);
        assert_eq!(t.slots, slots);
    }
}
