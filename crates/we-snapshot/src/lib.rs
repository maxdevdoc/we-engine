//! `we-snapshot`: frame snapshots and perceptual comparison for the `we` engine.
//!
//! * PNG encode/decode of 8-bit frames ([`Rgb8Image`], [`encode_png`], [`load_png`]).
//! * Perceptual diff: NVIDIA FLIP (LDR) mean/median/p95 + heatmap ([`flip`]), PSNR,
//!   and the share of pixels whose FLIP error exceeds a threshold ([`diff`]).
//!
//! The whole crate is pure Rust (only `png`), so it builds for native and `wasm32`.

pub mod flip;

use std::io::Cursor;
use std::path::Path;

/// Tightly packed 8-bit sRGB image (alpha dropped).
#[derive(Clone, Debug, PartialEq)]
pub struct Rgb8Image {
    pub width: u32,
    pub height: u32,
    /// `width * height * 3` bytes, row-major RGB.
    pub data: Vec<u8>,
}

impl Rgb8Image {
    pub fn new(width: u32, height: u32, data: Vec<u8>) -> Self {
        assert_eq!(data.len(), (width * height * 3) as usize);
        Self { width, height, data }
    }
    /// From tightly packed RGBA8 (alpha ignored). `bgra = true` swaps R and B.
    pub fn from_rgba8(width: u32, height: u32, rgba: &[u8], bgra: bool) -> Self {
        assert_eq!(rgba.len(), (width * height * 4) as usize);
        let mut data = Vec::with_capacity((width * height * 3) as usize);
        for p in rgba.chunks_exact(4) {
            if bgra { data.extend_from_slice(&[p[2], p[1], p[0]]) } else { data.extend_from_slice(&p[..3]) }
        }
        Self { width, height, data }
    }
    #[inline]
    pub fn pixel(&self, i: usize) -> [u8; 3] {
        [self.data[3 * i], self.data[3 * i + 1], self.data[3 * i + 2]]
    }

    /// Bilinear resample to `w`×`h` with pixel-centre alignment, filtered in linear light like a GPU sampler
    /// on an sRGB texture (what the engine's upscale pass does with a resolution-scaled frame).
    pub fn resize_bilinear(&self, w: u32, h: u32) -> Rgb8Image {
        if (w, h) == (self.width, self.height) {
            return self.clone();
        }
        let lin: Vec<f32> = (0..256).map(|i| srgb_to_linear(i as f32 / 255.0)).collect();
        let (sw, sh) = (self.width as usize, self.height as usize);
        let mut out = Vec::with_capacity((w * h * 3) as usize);
        for y in 0..h as usize {
            let fy = ((y as f32 + 0.5) * sh as f32 / h as f32 - 0.5).clamp(0.0, (sh - 1) as f32);
            let (y0, ty) = (fy.floor() as usize, fy.fract());
            let y1 = (y0 + 1).min(sh - 1);
            for x in 0..w as usize {
                let fx = ((x as f32 + 0.5) * sw as f32 / w as f32 - 0.5).clamp(0.0, (sw - 1) as f32);
                let (x0, tx) = (fx.floor() as usize, fx.fract());
                let x1 = (x0 + 1).min(sw - 1);
                for c in 0..3 {
                    let p = |xx: usize, yy: usize| lin[self.data[3 * (yy * sw + xx) + c] as usize];
                    let top = p(x0, y0) * (1.0 - tx) + p(x1, y0) * tx;
                    let bot = p(x0, y1) * (1.0 - tx) + p(x1, y1) * tx;
                    let v = linear_to_srgb(top * (1.0 - ty) + bot * ty);
                    out.push((v * 255.0 + 0.5).clamp(0.0, 255.0) as u8);
                }
            }
        }
        Rgb8Image::new(w, h, out)
    }
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Png(String),
    SizeMismatch { a: (u32, u32), b: (u32, u32) },
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "io: {e}"),
            Error::Png(e) => write!(f, "png: {e}"),
            Error::SizeMismatch { a, b } => write!(f, "WE-0101 image sizes differ: {}x{} vs {}x{}", a.0, a.1, b.0, b.1),
        }
    }
}
impl std::error::Error for Error {}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self { Error::Io(e) }
}

/// Encode an RGB image as PNG.
pub fn encode_png(img: &Rgb8Image) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, img.width, img.height);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().expect("png header");
        w.write_image_data(&img.data).expect("png data");
    }
    out
}

/// Decode a PNG (any colour type / bit depth) to 8-bit RGB. Alpha is dropped, not composited.
pub fn decode_png(bytes: &[u8]) -> Result<Rgb8Image, Error> {
    let mut dec = png::Decoder::new(Cursor::new(bytes));
    dec.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = dec.read_info().map_err(|e| Error::Png(e.to_string()))?;
    let mut buf = vec![0; reader.output_buffer_size().ok_or_else(|| Error::Png("too large".into()))?];
    let info = reader.next_frame(&mut buf).map_err(|e| Error::Png(e.to_string()))?;
    let (w, h) = (info.width, info.height);
    let n = (w * h) as usize;
    let src = &buf[..info.buffer_size()];
    let data = match info.color_type {
        png::ColorType::Rgb => src.to_vec(),
        png::ColorType::Rgba => src.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect(),
        png::ColorType::Grayscale => src.iter().flat_map(|v| [*v; 3]).collect(),
        png::ColorType::GrayscaleAlpha => src.chunks_exact(2).flat_map(|p| [p[0]; 3]).collect(),
        png::ColorType::Indexed => return Err(Error::Png("indexed PNG not expanded".into())),
    };
    debug_assert_eq!(data.len(), n * 3);
    Ok(Rgb8Image { width: w, height: h, data })
}

pub fn load_png(path: impl AsRef<Path>) -> Result<Rgb8Image, Error> {
    decode_png(&std::fs::read(path)?)
}

pub fn save_png(path: impl AsRef<Path>, img: &Rgb8Image) -> Result<(), Error> {
    std::fs::write(path, encode_png(img))?;
    Ok(())
}

/// Comparison options.
#[derive(Clone, Copy, Debug)]
pub struct DiffOptions {
    /// Pixels per degree of visual angle (FLIP viewing condition). Default: [`flip::DEFAULT_PPD`] (≈67).
    pub ppd: f32,
    /// A pixel counts as "different" when its FLIP error exceeds this value.
    pub pixel_threshold: f32,
}
impl Default for DiffOptions {
    fn default() -> Self { Self { ppd: flip::DEFAULT_PPD, pixel_threshold: 0.1 } }
}

/// Result of [`diff`].
#[derive(Clone, Debug)]
pub struct DiffReport {
    pub width: u32,
    pub height: u32,
    pub flip_mean: f32,
    pub flip_median: f32,
    pub flip_p95: f32,
    pub flip_max: f32,
    /// PSNR in dB over 8-bit RGB; `f64::INFINITY` for identical images.
    pub psnr_db: f64,
    /// Percentage (0–100) of pixels whose FLIP error exceeds `pixel_threshold`.
    pub pct_over: f32,
    pub pixel_threshold: f32,
    /// Number of pixels whose RGB bytes differ at all.
    pub pixels_changed: u64,
    pub ppd: f32,
}

impl DiffReport {
    /// Stable JSON (no external deps). `psnr_db` is `null` when infinite.
    pub fn to_json(&self) -> String {
        let psnr = if self.psnr_db.is_finite() { format!("{:.4}", self.psnr_db) } else { "null".into() };
        format!(
            "{{\"width\":{},\"height\":{},\"flip_mean\":{:.6},\"flip_median\":{:.6},\"flip_p95\":{:.6},\"flip_max\":{:.6},\"psnr_db\":{},\"pct_over\":{:.4},\"pixel_threshold\":{},\"pixels_changed\":{},\"ppd\":{:.3}}}",
            self.width, self.height, self.flip_mean, self.flip_median, self.flip_p95, self.flip_max, psnr, self.pct_over,
            self.pixel_threshold, self.pixels_changed, self.ppd
        )
    }
}

/// PSNR (dB) over all RGB samples.
pub fn psnr(a: &Rgb8Image, b: &Rgb8Image) -> f64 {
    let se: f64 = a.data.iter().zip(&b.data).map(|(x, y)| { let d = *x as f64 - *y as f64; d * d }).sum();
    if se == 0.0 { return f64::INFINITY; }
    let mse = se / a.data.len() as f64;
    10.0 * (255.0f64 * 255.0 / mse).log10()
}

/// Compare `test` against `reference`. Returns the report and the per-pixel FLIP map.
pub fn diff(reference: &Rgb8Image, test: &Rgb8Image, opt: DiffOptions) -> Result<(DiffReport, flip::FlipMap), Error> {
    if (reference.width, reference.height) != (test.width, test.height) {
        return Err(Error::SizeMismatch { a: (reference.width, reference.height), b: (test.width, test.height) });
    }
    let map = flip::flip(reference, test, opt.ppd);
    let n = map.values.len().max(1);
    let mut sorted = map.values.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let q = |p: f32| sorted.get(((sorted.len().saturating_sub(1)) as f32 * p).round() as usize).copied().unwrap_or(0.0);
    let mean = (map.values.iter().map(|v| *v as f64).sum::<f64>() / n as f64) as f32;
    let over = map.values.iter().filter(|v| **v > opt.pixel_threshold).count();
    let changed = (0..(reference.width * reference.height) as usize).filter(|i| reference.pixel(*i) != test.pixel(*i)).count();
    let report = DiffReport {
        width: reference.width,
        height: reference.height,
        flip_mean: mean,
        flip_median: q(0.5),
        flip_p95: q(0.95),
        flip_max: q(1.0),
        psnr_db: psnr(reference, test),
        pct_over: 100.0 * over as f32 / n as f32,
        pixel_threshold: opt.pixel_threshold,
        pixels_changed: changed as u64,
        ppd: opt.ppd,
    };
    Ok((report, map))
}

/// Render a FLIP map as a magma heatmap (black = no difference, yellow-white = max).
pub fn heatmap(map: &flip::FlipMap) -> Rgb8Image {
    let data = map.values.iter().flat_map(|v| flip::magma(*v)).collect();
    Rgb8Image { width: map.width, height: map.height, data }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic test picture: gradient + checker + a few shapes.
    fn scene(w: u32, h: u32) -> Rgb8Image {
        let mut d = Vec::with_capacity((w * h * 3) as usize);
        for y in 0..h {
            for x in 0..w {
                let c = ((x / 8 + y / 8) % 2) as u8 * 60;
                let r = (x * 255 / w) as u8 / 2 + c;
                let g = (y * 255 / h) as u8 / 2 + c;
                let dx = x as i32 - w as i32 / 2;
                let dy = y as i32 - h as i32 / 2;
                let b = if dx * dx + dy * dy < (h as i32 / 4).pow(2) { 220 } else { 40 };
                d.extend_from_slice(&[r, g, b]);
            }
        }
        Rgb8Image::new(w, h, d)
    }

    #[test]
    fn resize_keeps_flat_colour_and_scales_detail_loss() {
        let flat = Rgb8Image::new(4, 2, [10u8, 128, 250].repeat(8));
        let up = flat.resize_bilinear(8, 4);
        assert_eq!((up.width, up.height), (8, 4));
        assert!(up.data.chunks(3).all(|p| p == [10, 128, 250]), "{:?}", &up.data[..6]);
        // a downscale→upscale round trip loses detail: FLIP grows as the scale drops
        let img = scene(160, 90);
        let f = |s: f32| {
            let small = img.resize_bilinear((160.0 * s) as u32, (90.0 * s) as u32);
            diff(&img, &small.resize_bilinear(160, 90), DiffOptions::default()).unwrap().0.flip_mean
        };
        let (a, b) = (f(0.75), f(0.5));
        assert!(a > 0.0 && b > a, "{a} {b}");
    }

    /// Add `amp`-strength deterministic noise.
    fn perturb(img: &Rgb8Image, amp: f32) -> Rgb8Image {
        let mut s: u32 = 0x9E3779B9;
        let data = img
            .data
            .iter()
            .map(|v| {
                s ^= s << 13; s ^= s >> 17; s ^= s << 5;
                let n = (s as f32 / u32::MAX as f32) * 2.0 - 1.0;
                (*v as f32 + n * amp).round().clamp(0.0, 255.0) as u8
            })
            .collect();
        Rgb8Image { data, ..img.clone() }
    }

    #[test]
    fn identical_is_zero() {
        let a = scene(64, 48);
        let (r, map) = diff(&a, &a.clone(), DiffOptions::default()).unwrap();
        assert_eq!(r.flip_mean, 0.0);
        assert_eq!(r.flip_max, 0.0);
        assert!(r.psnr_db.is_infinite());
        assert_eq!(r.pixels_changed, 0);
        assert!(map.values.iter().all(|v| *v == 0.0));
    }

    #[test]
    fn monotone_in_perturbation() {
        let a = scene(96, 64);
        let mut prev_flip = 0.0;
        let mut prev_psnr = f64::INFINITY;
        for amp in [2.0, 6.0, 16.0, 40.0, 100.0] {
            let (r, _) = diff(&a, &perturb(&a, amp), DiffOptions::default()).unwrap();
            assert!(r.flip_mean > prev_flip, "amp {amp}: flip {} !> {prev_flip}", r.flip_mean);
            assert!(r.psnr_db < prev_psnr, "amp {amp}: psnr {} !< {prev_psnr}", r.psnr_db);
            assert!(r.flip_mean <= 1.0 && r.flip_p95 <= 1.0);
            prev_flip = r.flip_mean;
            prev_psnr = r.psnr_db;
        }
    }

    #[test]
    fn monotone_in_shift_and_symmetric_size() {
        // Shifting a feature further away changes more pixels -> larger mean error.
        let a = scene(80, 60);
        let shift = |k: u32| {
            let mut d = a.data.clone();
            for y in 0..a.height {
                for x in 0..a.width {
                    let sx = x.saturating_sub(k);
                    let i = ((y * a.width + x) * 3) as usize;
                    let j = ((y * a.width + sx) * 3) as usize;
                    d[i..i + 3].copy_from_slice(&a.data[j..j + 3]);
                }
            }
            Rgb8Image { data: d, ..a.clone() }
        };
        let m1 = diff(&a, &shift(1), DiffOptions::default()).unwrap().0.flip_mean;
        let m4 = diff(&a, &shift(4), DiffOptions::default()).unwrap().0.flip_mean;
        assert!(m1 > 0.0 && m4 > m1, "{m1} {m4}");
    }

    #[test]
    fn black_vs_white_is_large() {
        let a = Rgb8Image::new(32, 32, vec![0; 32 * 32 * 3]);
        let b = Rgb8Image::new(32, 32, vec![255; 32 * 32 * 3]);
        let (r, _) = diff(&a, &b, DiffOptions::default()).unwrap();
        assert!(r.flip_mean > 0.9, "{}", r.flip_mean);
    }

    #[test]
    fn size_mismatch_errors() {
        assert!(matches!(diff(&scene(8, 8), &scene(8, 9), DiffOptions::default()), Err(Error::SizeMismatch { .. })));
    }

    #[test]
    fn png_roundtrip() {
        let a = scene(33, 17);
        assert_eq!(decode_png(&encode_png(&a)).unwrap(), a);
        let rgba: Vec<u8> = a.data.chunks_exact(3).flat_map(|p| [p[2], p[1], p[0], 255]).collect();
        assert_eq!(Rgb8Image::from_rgba8(33, 17, &rgba, true), a);
    }
}

/// Content stamp of the engine sources this crate was compiled from (`WE_ENGINE_REV`, set by `we build`;
/// reading it makes cargo recompile the crate when it changes, even in a target dir shared by several
/// checkouts — docs/decisions/0016-water-cost.md). `"unstamped"` = built by plain cargo.
pub const ENGINE_REV: &str = match option_env!("WE_ENGINE_REV") {
    Some(v) => v,
    None => "unstamped",
};
