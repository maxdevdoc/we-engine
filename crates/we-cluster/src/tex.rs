//! Textures for cluster meshes: decode (PNG/JPEG), resize, encode once to **UASTC** (Basis Universal,
//! Apache-2.0) and transcode offline to the GPU formats a browser may have — ASTC 4×4 (iPhone, Apple
//! silicon, Android), BC7 (desktop), ETC2 (older Android/iOS) and uncompressed RGBA8 (fallback) — each
//! a KTX2 file with the full mip chain. A tiny text manifest `.wetex` lists them; the runtime loader
//! (`we-clusters-bevy`) picks the variant the device supports, so the wasm needs no transcoder.
//!
//! A `.wetex` holds one 2D texture or a 2D array (one layer per material slot of a `.wecl`); all layers
//! share size and format. Spec: `docs/formats/wecl.md#текстуры-wetex`.

use basis_universal::{
    BasisTextureFormat, ColorSpace, Compressor, CompressorParams, TranscodeParameters, Transcoder, TranscoderTextureFormat,
};
use serde_json::{Value, json};
use std::path::Path;

/// 8-bit RGBA image, rows top to bottom.
#[derive(Clone, Debug, PartialEq)]
pub struct Rgba8 {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

impl Rgba8 {
    pub fn new(w: u32, h: u32, fill: [u8; 4]) -> Rgba8 {
        Rgba8 { w, h, px: fill.repeat((w * h) as usize) }
    }

    pub fn get(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.w + x) * 4) as usize;
        [self.px[i], self.px[i + 1], self.px[i + 2], self.px[i + 3]]
    }

    pub fn set(&mut self, x: u32, y: u32, c: [u8; 4]) {
        let i = ((y * self.w + x) * 4) as usize;
        self.px[i..i + 4].copy_from_slice(&c);
    }

    pub fn has_alpha(&self) -> bool {
        self.px.chunks_exact(4).any(|p| p[3] < 255)
    }

    /// PNG or JPEG (by magic bytes) to RGBA8.
    pub fn decode(bytes: &[u8]) -> Result<Rgba8, String> {
        if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
            decode_png(bytes)
        } else if bytes.starts_with(&[0xFF, 0xD8]) {
            decode_jpeg(bytes)
        } else {
            Err("unsupported image (PNG and JPEG are read)".into())
        }
    }

    pub fn load(path: &Path) -> Result<Rgba8, String> {
        let b = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Rgba8::decode(&b).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Resampled copy: box filter when shrinking (area average), bilinear when growing. `srgb`:
    /// average in linear light (colour textures).
    pub fn resized(&self, w: u32, h: u32, srgb: bool) -> Rgba8 {
        if w == self.w && h == self.h {
            return self.clone();
        }
        let to_lin = |v: u8| if srgb { srgb_to_linear(v as f32 / 255.0) } else { v as f32 / 255.0 };
        let to_u8 = |v: f32| ((if srgb { linear_to_srgb(v) } else { v }).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        let mut out = Rgba8::new(w, h, [0; 4]);
        let (sx, sy) = (self.w as f32 / w as f32, self.h as f32 / h as f32);
        for y in 0..h {
            for x in 0..w {
                let mut acc = [0.0f32; 4];
                let mut n = 0.0;
                if sx >= 1.0 && sy >= 1.0 {
                    let (x0, x1) = ((x as f32 * sx) as u32, (((x + 1) as f32 * sx).ceil() as u32).min(self.w));
                    let (y0, y1) = ((y as f32 * sy) as u32, (((y + 1) as f32 * sy).ceil() as u32).min(self.h));
                    for yy in y0..y1.max(y0 + 1) {
                        for xx in x0..x1.max(x0 + 1) {
                            let p = self.get(xx.min(self.w - 1), yy.min(self.h - 1));
                            for c in 0..4 {
                                acc[c] += if c < 3 { to_lin(p[c]) } else { p[c] as f32 / 255.0 };
                            }
                            n += 1.0;
                        }
                    }
                } else {
                    // bilinear, wrapping (textures tile)
                    let fx = (x as f32 + 0.5) * sx - 0.5;
                    let fy = (y as f32 + 0.5) * sy - 0.5;
                    let (ix, iy) = (fx.floor(), fy.floor());
                    let (tx, ty) = (fx - ix, fy - iy);
                    for (dx, dy, wgt) in [(0, 0, (1.0 - tx) * (1.0 - ty)), (1, 0, tx * (1.0 - ty)), (0, 1, (1.0 - tx) * ty), (1, 1, tx * ty)] {
                        let xx = (ix as i64 + dx).rem_euclid(self.w as i64) as u32;
                        let yy = (iy as i64 + dy).rem_euclid(self.h as i64) as u32;
                        let p = self.get(xx, yy);
                        for c in 0..4 {
                            acc[c] += wgt * if c < 3 { to_lin(p[c]) } else { p[c] as f32 / 255.0 };
                        }
                    }
                    n = 1.0;
                }
                let c = [to_u8(acc[0] / n), to_u8(acc[1] / n), to_u8(acc[2] / n), ((acc[3] / n).clamp(0.0, 1.0) * 255.0 + 0.5) as u8];
                out.set(x, y, c);
            }
        }
        out
    }

    pub fn write_png(&self, path: &Path) -> Result<(), String> {
        let f = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut enc = png::Encoder::new(std::io::BufWriter::new(f), self.w, self.h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().map_err(|e| e.to_string())?;
        w.write_image_data(&self.px).map_err(|e| e.to_string())
    }
}

pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}
pub fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.max(0.0).powf(1.0 / 2.4) - 0.055 }
}

fn decode_png(bytes: &[u8]) -> Result<Rgba8, String> {
    let mut d = png::Decoder::new(std::io::Cursor::new(bytes));
    d.set_transformations(png::Transformations::normalize_to_color8());
    let mut r = d.read_info().map_err(|e| format!("png: {e}"))?;
    let mut buf = vec![0u8; r.output_buffer_size().ok_or("png: too large")?];
    let info = r.next_frame(&mut buf).map_err(|e| format!("png: {e}"))?;
    let (w, h) = (info.width, info.height);
    let n = (w * h) as usize;
    let mut px = Vec::with_capacity(n * 4);
    let src = &buf[..info.buffer_size()];
    match info.color_type {
        png::ColorType::Rgba => px.extend_from_slice(&src[..n * 4]),
        png::ColorType::Rgb => src.chunks_exact(3).take(n).for_each(|p| px.extend_from_slice(&[p[0], p[1], p[2], 255])),
        png::ColorType::GrayscaleAlpha => src.chunks_exact(2).take(n).for_each(|p| px.extend_from_slice(&[p[0], p[0], p[0], p[1]])),
        png::ColorType::Grayscale => src.iter().take(n).for_each(|&g| px.extend_from_slice(&[g, g, g, 255])),
        png::ColorType::Indexed => return Err("png: indexed colour after expansion".into()),
    }
    Ok(Rgba8 { w, h, px })
}

fn decode_jpeg(bytes: &[u8]) -> Result<Rgba8, String> {
    use zune_core::colorspace::ColorSpace as ZColor;
    use zune_core::options::DecoderOptions;
    let opts = DecoderOptions::default().jpeg_set_out_colorspace(ZColor::RGBA);
    let mut d = zune_jpeg::JpegDecoder::new_with_options(bytes, opts);
    let px = d.decode().map_err(|e| format!("jpeg: {e:?}"))?;
    let (w, h) = d.dimensions().ok_or("jpeg: no dimensions")?;
    if px.len() != w * h * 4 {
        return Err(format!("jpeg: unexpected output {} bytes for {w}x{h}", px.len()));
    }
    Ok(Rgba8 { w: w as u32, h: h as u32, px })
}

/// What the texels mean (colour space, compressor tuning, neutral value for missing layers).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TexKind {
    /// sRGB colour (base colour, emissive). Alpha = coverage for masked materials.
    Color,
    /// Tangent-space normal map, glTF convention (+Y = up in the image), linear.
    Normal,
    /// Linear data: occlusion (R), roughness (G), metallic (B) — glTF metallicRoughness + occlusion packed.
    Data,
}

impl TexKind {
    pub fn parse(s: &str) -> Option<TexKind> {
        Some(match s {
            "color" | "base" | "emissive" | "srgb" => TexKind::Color,
            "normal" => TexKind::Normal,
            "data" | "orm" | "linear" => TexKind::Data,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            TexKind::Color => "color",
            TexKind::Normal => "normal",
            TexKind::Data => "data",
        }
    }
    /// Texel for a layer whose material has no such texture (factors then act alone).
    pub fn neutral(self) -> [u8; 4] {
        match self {
            TexKind::Color | TexKind::Data => [255, 255, 255, 255],
            TexKind::Normal => [128, 128, 255, 255],
        }
    }
    pub fn srgb(self) -> bool {
        self == TexKind::Color
    }
}

/// One GPU format variant written next to the `.wetex`.
#[derive(Clone, Copy, Debug)]
struct Variant {
    key: &'static str,
    basis: TranscoderTextureFormat,
    /// vkFormat (linear, sRGB)
    vk: (u32, u32),
    block: u32,
    block_bytes: u32,
    model: u8,
}

const ASTC: Variant = Variant { key: "astc", basis: TranscoderTextureFormat::ASTC_4x4_RGBA, vk: (157, 158), block: 4, block_bytes: 16, model: 162 };
const BC7: Variant = Variant { key: "bc7", basis: TranscoderTextureFormat::BC7_RGBA, vk: (145, 146), block: 4, block_bytes: 16, model: 134 };
const ETC2_RGBA: Variant = Variant { key: "etc2", basis: TranscoderTextureFormat::ETC2_RGBA, vk: (151, 152), block: 4, block_bytes: 16, model: 161 };
/// ETC1 is a subset of ETC2 RGB8: opaque textures take half the bytes.
const ETC2_RGB: Variant = Variant { key: "etc2", basis: TranscoderTextureFormat::ETC1_RGB, vk: (147, 148), block: 4, block_bytes: 8, model: 161 };
const RGBA: Variant = Variant { key: "rgba", basis: TranscoderTextureFormat::RGBA32, vk: (37, 43), block: 1, block_bytes: 4, model: 1 };

#[derive(Clone, Debug)]
pub struct TexOptions {
    /// UASTC pack level 0 (fastest) .. 4 (slowest); 2 = default.
    pub quality: u32,
    pub threads: u32,
}

impl Default for TexOptions {
    fn default() -> Self {
        TexOptions { quality: 1, threads: std::thread::available_parallelism().map_or(4, |n| n.get() as u32).min(8) }
    }
}

/// Encodes `layers` (same size, power of two ≥ 4) as `<dir>/<stem>.wetex` + four `.ktx2` variants.
/// Returns JSON with file names and byte sizes.
pub fn write_wetex(dir: &Path, stem: &str, kind: TexKind, layers: &[Rgba8], opts: &TexOptions) -> Result<Value, String> {
    let first = layers.first().ok_or("no layers")?;
    let (w, h) = (first.w, first.h);
    if layers.iter().any(|l| l.w != w || l.h != h) {
        return Err("all layers of a .wetex must have the same size".into());
    }
    if !w.is_power_of_two() || !h.is_power_of_two() || w < 4 || h < 4 {
        return Err(format!("texture size {w}x{h}: must be powers of two ≥ 4"));
    }
    let t = std::time::Instant::now();
    let alpha = kind == TexKind::Color && layers.iter().any(Rgba8::has_alpha);
    let basis = encode_uastc(kind, layers, true, opts)?;
    let encode_s = t.elapsed().as_secs_f64();
    let mut tr = Transcoder::new();
    tr.prepare_transcoding(&basis).map_err(|_| "basisu: prepare_transcoding failed")?;
    let levels = tr.image_level_count(&basis, 0);
    // KTX2 level l, layer i = basis image i, level l
    let out = write_variants(dir, stem, kind, (w, h, layers.len() as u32, levels), alpha, &[], &mut tr, &basis, |l, i| (i, l));
    tr.end_transcoding();
    let (files, basis_len) = (out?, basis.len());
    Ok(json!({ "wetex": format!("{stem}.wetex"), "kind": kind.name(), "size": [w, h], "layers": layers.len(), "mips": levels, "alpha": alpha,
               "uastc_bytes": basis_len, "encode_seconds": (encode_s * 1000.0).round() / 1000.0, "variants": files }))
}

/// Like [`write_wetex`] for one 2D image whose mip chain is given: `mips[0]` is the full image (power-of-two
/// sides), every next one half the size. For images whose mips must not be the encoder's (impostor atlases: box
/// filtered coverage, the chain stops at one texel per frame so frames never bleed). Every level is encoded to
/// UASTC as its own image; alpha is kept whatever the kind. `extra` = more manifest lines (e.g. `sampler clamp`).
pub fn write_wetex_mips(dir: &Path, stem: &str, kind: TexKind, mips: &[Rgba8], extra: &[&str], opts: &TexOptions) -> Result<Value, String> {
    let first = mips.first().ok_or("no mip levels")?;
    let (w, h) = (first.w, first.h);
    if !w.is_power_of_two() || !h.is_power_of_two() || w < 4 || h < 4 {
        return Err(format!("texture size {w}x{h}: must be powers of two ≥ 4"));
    }
    for (l, m) in mips.iter().enumerate() {
        if m.w != (w >> l).max(1) || m.h != (h >> l).max(1) {
            return Err(format!("mip {l} is {}x{}, expected {}x{}", m.w, m.h, (w >> l).max(1), (h >> l).max(1)));
        }
    }
    let t = std::time::Instant::now();
    let alpha = mips.iter().any(Rgba8::has_alpha);
    let basis = encode_uastc(kind, mips, false, opts)?;
    let encode_s = t.elapsed().as_secs_f64();
    let mut tr = Transcoder::new();
    tr.prepare_transcoding(&basis).map_err(|_| "basisu: prepare_transcoding failed")?;
    // KTX2 level l = basis image l (its only level)
    let out = write_variants(dir, stem, kind, (w, h, 1, mips.len() as u32), alpha, extra, &mut tr, &basis, |l, _| (l, 0));
    tr.end_transcoding();
    let (files, basis_len) = (out?, basis.len());
    Ok(json!({ "wetex": format!("{stem}.wetex"), "kind": kind.name(), "size": [w, h], "layers": 1, "mips": mips.len(), "alpha": alpha,
               "uastc_bytes": basis_len, "encode_seconds": (encode_s * 1000.0).round() / 1000.0, "variants": files }))
}

/// Transcodes `basis` to every variant and writes `<stem>.<variant>.ktx2` + the `<stem>.wetex` manifest.
/// `src(level, layer)` = (basis image, basis level) of a KTX2 level and layer.
#[allow(clippy::too_many_arguments)]
fn write_variants(
    dir: &Path,
    stem: &str,
    kind: TexKind,
    (w, h, layers, levels): (u32, u32, u32, u32),
    alpha: bool,
    extra: &[&str],
    tr: &mut Transcoder,
    basis: &[u8],
    src: impl Fn(u32, u32) -> (u32, u32),
) -> Result<Vec<Value>, String> {
    let mut files = vec![];
    let mut manifest = format!("wetex 1\nkind {}\nsize {w} {h}\nlayers {layers}\nmips {levels}\nalpha {}\n", kind.name(), alpha as u32);
    for e in extra {
        manifest.push_str(e);
        manifest.push('\n');
    }
    for v in [ASTC, BC7, if alpha { ETC2_RGBA } else { ETC2_RGB }, RGBA] {
        let mut level_data: Vec<Vec<u8>> = vec![];
        for l in 0..levels {
            let mut d = vec![];
            for i in 0..layers {
                let (image_index, level_index) = src(l, i);
                let p = TranscodeParameters { image_index, level_index, ..Default::default() };
                let bytes = tr.transcode_image_level(basis, v.basis, p).map_err(|e| format!("basisu: transcode {} level {l}: {e:?}", v.key))?;
                d.extend_from_slice(&bytes);
            }
            level_data.push(d);
        }
        let ktx = ktx2_bytes(&v, kind.srgb(), w, h, layers, &level_data, alpha);
        let name = format!("{stem}.{}.ktx2", v.key);
        std::fs::write(dir.join(&name), &ktx).map_err(|e| format!("{name}: {e}"))?;
        manifest.push_str(&format!("{} {name}\n", v.key));
        files.push(json!({ "format": v.key, "file": name, "bytes": ktx.len() }));
    }
    let wname = format!("{stem}.wetex");
    std::fs::write(dir.join(&wname), manifest).map_err(|e| format!("{wname}: {e}"))?;
    Ok(files)
}

fn encode_uastc(kind: TexKind, layers: &[Rgba8], mipmaps: bool, opts: &TexOptions) -> Result<Vec<u8>, String> {
    let mut p = CompressorParams::new();
    p.set_basis_format(BasisTextureFormat::UASTC4x4);
    p.set_uastc_quality_level(opts.quality.clamp(basis_universal::UASTC_QUALITY_MIN, basis_universal::UASTC_QUALITY_MAX));
    p.set_generate_mipmaps(mipmaps);
    let cs = if kind.srgb() { ColorSpace::Srgb } else { ColorSpace::Linear };
    p.set_color_space(cs);
    p.set_mip_color_space(cs);
    if kind == TexKind::Normal {
        p.tune_for_normal_maps();
    }
    p.resize_source_image_list(layers.len() as u32);
    for (i, l) in layers.iter().enumerate() {
        p.source_image_mut(i as u32).init(&l.px, l.w, l.h, 4);
    }
    let mut c = Compressor::new(opts.threads.max(1));
    // SAFETY: parameters are fully initialised above (format, quality, colour space, images).
    unsafe {
        if !c.init(&p) {
            return Err("basisu: compressor init failed".into());
        }
        c.process().map_err(|e| format!("basisu: compress failed: {e:?}"))?;
    }
    Ok(c.basis_file().to_vec())
}

/// KTX2 container (no supercompression: `we build` brotli-compresses the file for the wire).
fn ktx2_bytes(v: &Variant, srgb: bool, w: u32, h: u32, layers: u32, levels: &[Vec<u8>], alpha: bool) -> Vec<u8> {
    let vk = if srgb { v.vk.1 } else { v.vk.0 };
    // DFD: one basic descriptor block.
    let samples: Vec<[u32; 4]> = match v.key {
        // [bit offset, bit length - 1, channel type, upper]
        "rgba" => vec![[0, 7, 0, 255], [8, 7, 1, 255], [16, 7, 2, 255], [24, 7, 15, 255]],
        "etc2" if alpha => vec![[0, 63, 15, u32::MAX], [64, 63, 2, u32::MAX]],
        "etc2" => vec![[0, 63, 0, u32::MAX]],
        _ => vec![[0, 127, 0, u32::MAX]],
    };
    let block_size = 24 + 16 * samples.len() as u32;
    let mut dfd = vec![];
    let put = |b: &mut Vec<u8>, x: u32| b.extend_from_slice(&x.to_le_bytes());
    put(&mut dfd, 4 + block_size);
    put(&mut dfd, 0); // vendor 0, type 0
    put(&mut dfd, 2 | (block_size << 16)); // version 2
    dfd.extend_from_slice(&[v.model, 1, if srgb { 2 } else { 1 }, 0]); // model, BT709, transfer, straight alpha
    let bd = (v.block - 1) as u8;
    dfd.extend_from_slice(&[bd, bd, 0, 0]);
    dfd.extend_from_slice(&[v.block_bytes as u8, 0, 0, 0, 0, 0, 0, 0]);
    for s in &samples {
        dfd.extend_from_slice(&(s[0] as u16).to_le_bytes());
        dfd.push(s[1] as u8);
        // sRGB: alpha stays linear (KHR_DF_SAMPLE_DATATYPE_LINEAR = 0x10 on the alpha channel).
        dfd.push(s[2] as u8 | if srgb && s[2] == 15 { 0x10 } else { 0 });
        dfd.extend_from_slice(&[0, 0, 0, 0]);
        put(&mut dfd, 0);
        put(&mut dfd, s[3]);
    }
    let n = levels.len();
    let header = 80 + 24 * n;
    let dfd_off = header;
    let mut data_off = (dfd_off + dfd.len()).next_multiple_of(16);
    // Level data: smallest mip first (KTX2 order), offsets aligned to 16 (lcm of block sizes and 4).
    let mut placed = vec![0usize; n];
    for l in (0..n).rev() {
        placed[l] = data_off;
        data_off = (data_off + levels[l].len()).next_multiple_of(16);
    }
    let mut out = vec![0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A];
    for x in [vk, 1, w, h, 0, if layers > 1 { layers } else { 0 }, 1, n as u32, 0] {
        put(&mut out, x);
    }
    put(&mut out, dfd_off as u32);
    put(&mut out, dfd.len() as u32);
    put(&mut out, 0);
    put(&mut out, 0);
    out.extend_from_slice(&0u64.to_le_bytes());
    out.extend_from_slice(&0u64.to_le_bytes());
    for l in 0..n {
        out.extend_from_slice(&(placed[l] as u64).to_le_bytes());
        out.extend_from_slice(&(levels[l].len() as u64).to_le_bytes());
        out.extend_from_slice(&(levels[l].len() as u64).to_le_bytes());
    }
    debug_assert_eq!(out.len(), header);
    out.extend_from_slice(&dfd);
    for l in (0..n).rev() {
        out.resize(placed[l], 0);
        out.extend_from_slice(&levels[l]);
    }
    out.resize(out.len().next_multiple_of(4), 0);
    out
}

/// Parses a `.wetex` manifest: `(key, value)` lines.
pub fn parse_wetex(text: &str) -> Result<Vec<(String, String)>, String> {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("wetex 1") {
        return Err("not a .wetex v1 manifest".into());
    }
    Ok(lines
        .filter_map(|l| {
            let l = l.trim();
            let (k, v) = l.split_once(' ')?;
            Some((k.to_string(), v.trim().to_string()))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wetex_roundtrip_variants() {
        let dir = std::env::temp_dir().join(format!("we-tex-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut a = Rgba8::new(16, 16, [200, 100, 50, 255]);
        a.set(3, 3, [0, 255, 0, 128]);
        let b = Rgba8::new(16, 16, [10, 20, 30, 255]);
        let v = write_wetex(&dir, "t", TexKind::Color, &[a, b], &TexOptions { quality: 0, threads: 1 }).unwrap();
        assert_eq!(v["layers"], 2);
        assert_eq!(v["mips"], 5);
        assert_eq!(v["alpha"], true);
        let m = parse_wetex(&std::fs::read_to_string(dir.join("t.wetex")).unwrap()).unwrap();
        for key in ["astc", "bc7", "etc2", "rgba"] {
            let name = &m.iter().find(|(k, _)| k == key).unwrap().1;
            let bytes = std::fs::read(dir.join(name)).unwrap();
            let r = ktx2::Reader::new(&bytes[..]).expect("valid ktx2");
            let h = r.header();
            assert_eq!((h.pixel_width, h.pixel_height, h.layer_count, h.level_count), (16, 16, 2, 5));
            let l0 = r.levels().next().unwrap().data.len();
            let expect = if key == "rgba" { 16 * 16 * 4 * 2 } else { 16 * 16 * 2 }; // 16 B per 4x4 block = 1 B/texel
            assert_eq!(l0, expect, "{key}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn resize_box_average() {
        let mut a = Rgba8::new(4, 4, [0, 0, 0, 255]);
        for y in 0..4 {
            a.set(0, y, [255, 255, 255, 255]);
            a.set(1, y, [255, 255, 255, 255]);
        }
        let r = a.resized(2, 2, false);
        assert_eq!(r.get(0, 0), [255, 255, 255, 255]);
        assert_eq!(r.get(1, 1), [0, 0, 0, 255]);
    }
}
