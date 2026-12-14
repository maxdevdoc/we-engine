//! `.wetex` loader: a tiny text manifest (written by `we-cluster tex|texgen|build`) listing the same
//! texture — 2D or a 2D array (layer = material slot), full mip chain — transcoded offline from UASTC to
//! every GPU format a browser may expose. The loader picks the first one this device supports:
//! ASTC 4×4 (iPhone, Apple silicon, most Android) → BC7 (desktop) → ETC2 → uncompressed RGBA8, then
//! decodes that `.ktx2` with Bevy's KTX2 reader. No transcoder ships in the wasm. The result is an
//! ordinary `Image` (usable by `StandardMaterial` too when it has one layer).
//!
//! ```text
//! wetex 1
//! kind color|normal|data
//! size 512 512
//! layers 2
//! mips 10
//! alpha 1
//! astc bark.base.astc.ktx2
//! bc7 bark.base.bc7.ktx2
//! etc2 bark.base.etc2.ktx2
//! rgba bark.base.rgba.ktx2
//! ```
//! Optional `sampler clamp`: edge-clamped, no anisotropy (impostor atlases, decision 0026); default tiling.

use bevy::asset::{AssetLoader, LoadContext, io::Reader};
use bevy::image::{CompressedImageFormatSupport, CompressedImageFormats, ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::prelude::*;

#[derive(TypePath)]
pub struct WetexLoader {
    formats: CompressedImageFormats,
}

impl FromWorld for WetexLoader {
    fn from_world(world: &mut World) -> Self {
        let formats = world.get_resource::<CompressedImageFormatSupport>().map_or(CompressedImageFormats::NONE, |f| f.0);
        WetexLoader { formats }
    }
}

#[derive(Debug)]
pub struct WetexError(pub String);
impl core::fmt::Display for WetexError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "wetex: {}", self.0)
    }
}
impl std::error::Error for WetexError {}

/// Which variant of a manifest this device takes (`astc`, `bc7`, `etc2` or `rgba`).
pub fn pick_variant(formats: CompressedImageFormats, available: &[(String, String)]) -> Option<(String, String)> {
    let order: [(&str, CompressedImageFormats); 4] = [
        ("astc", CompressedImageFormats::ASTC_LDR),
        ("bc7", CompressedImageFormats::BC),
        ("etc2", CompressedImageFormats::ETC2),
        ("rgba", CompressedImageFormats::NONE),
    ];
    order
        .iter()
        .filter(|(_, f)| f.is_empty() || formats.contains(*f))
        .find_map(|(k, _)| available.iter().find(|(kk, _)| kk == k).cloned())
}

/// Variant forced for every `.wetex` (`?texfmt=astc|bc7|etc2|rgba`, set by the facade before the app
/// builds): A/B of the texture format (`we report --profile`). Ignored when the device cannot sample it.
pub static FORCE_VARIANT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
/// Variants actually loaded so far (`scene.texture_format` in the report).
pub static LOADED_VARIANTS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// [`pick_variant`] honouring [`FORCE_VARIANT`] when the device supports it.
pub fn pick_variant_forced(formats: CompressedImageFormats, available: &[(String, String)], force: Option<&str>) -> Option<(String, String)> {
    let supported = |k: &str| match k {
        "astc" => formats.contains(CompressedImageFormats::ASTC_LDR),
        "bc7" => formats.contains(CompressedImageFormats::BC),
        "etc2" => formats.contains(CompressedImageFormats::ETC2),
        "rgba" => true,
        _ => false,
    };
    force
        .filter(|f| supported(f))
        .and_then(|f| available.iter().find(|(k, _)| k == f).cloned())
        .or_else(|| pick_variant(formats, available))
}

impl AssetLoader for WetexLoader {
    type Asset = Image;
    type Settings = ();
    type Error = WetexError;

    async fn load(&self, reader: &mut dyn Reader, _settings: &(), ctx: &mut LoadContext<'_>) -> Result<Image, WetexError> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await.map_err(|e| WetexError(format!("read: {e}")))?;
        let text = String::from_utf8(bytes).map_err(|_| WetexError("manifest is not UTF-8".into()))?;
        let mut lines = text.lines();
        if lines.next().map(str::trim) != Some("wetex 1") {
            return Err(WetexError("not a `wetex 1` manifest".into()));
        }
        let mut kv: Vec<(String, String)> =
            lines.filter_map(|l| l.trim().split_once(' ').map(|(k, v)| (k.to_string(), v.trim().to_string()))).collect();
        // Streaming (`we build`, ADR 0025): the variants listed are the low ones (top mips dropped) and `full`
        // names the full-resolution manifest. Streaming on: load the low one now, the streamer swaps in the full one
        // when the screen needs it. Off: load the full one right away.
        if let Some((_, full)) = kv.iter().find(|(k, _)| k == "full").cloned() {
            let fpath = ctx.path().resolve_embed_str(&full).map_err(|e| WetexError(format!("{full}: {e}")))?;
            if crate::stream::STREAMING.load(std::sync::atomic::Ordering::Relaxed) {
                if let Ok(mut r) = crate::stream::STREAM_TEXTURES.lock() {
                    let me = ctx.path().to_string();
                    if !r.iter().any(|(k, _, _)| *k == me) {
                        r.push((me, fpath.to_string(), 0));
                    }
                }
            } else {
                let data = ctx.read_asset_bytes(fpath.clone()).await.map_err(|e| WetexError(format!("{full}: {e}")))?;
                let text = String::from_utf8(data).map_err(|_| WetexError("full manifest is not UTF-8".into()))?;
                kv = text.lines().skip(1).filter_map(|l| l.trim().split_once(' ').map(|(k, v)| (k.to_string(), v.trim().to_string()))).collect();
                return load_variant(self.formats, &kv, &fpath, ctx).await;
            }
        }
        let me = ctx.path().clone_owned();
        load_variant(self.formats, &kv, &me, ctx).await
    }

    fn extensions(&self) -> &[&str] {
        &["wetex"]
    }
}

/// Picks the variant of a parsed manifest and decodes its KTX2 (paths relative to `base`).
async fn load_variant(formats: CompressedImageFormats, kv: &[(String, String)], base: &bevy::asset::AssetPath<'static>, ctx: &mut LoadContext<'_>) -> Result<Image, WetexError> {
        let kind = kv.iter().find(|(k, _)| k == "kind").map_or("color", |(_, v)| v.as_str()).to_string();
        let (key, file) = pick_variant_forced(formats, kv, FORCE_VARIANT.get().map(String::as_str))
            .ok_or_else(|| WetexError("no variant this device can use".into()))?;
        if let Ok(mut v) = LOADED_VARIANTS.lock()
            && !v.contains(&key)
        {
            v.push(key.clone());
        }
        let path = base.resolve_embed_str(&file).map_err(|e| WetexError(format!("{file}: {e}")))?;
        let data = ctx.read_asset_bytes(path).await.map_err(|e| WetexError(format!("{file}: {e}")))?;
        let mut img = bevy::image::ktx2_buffer_to_image(&data, formats, kind == "color")
            .map_err(|e| WetexError(format!("{file} ({key}): {e}")))?;
        // Tiling, trilinear, anisotropic: the cluster pipeline uses its own sampler with the same settings;
        // this one is for StandardMaterial users of single-layer textures.
        let clamp = kv.iter().any(|(k, v)| k == "sampler" && v == "clamp");
        img.sampler = ImageSampler::Descriptor(if clamp {
            // impostor atlases: frames are separate pictures (the same sampler the PNG atlases had)
            ImageSamplerDescriptor {
                address_mode_u: ImageAddressMode::ClampToEdge,
                address_mode_v: ImageAddressMode::ClampToEdge,
                mag_filter: ImageFilterMode::Linear,
                min_filter: ImageFilterMode::Linear,
                mipmap_filter: ImageFilterMode::Linear,
                ..default()
            }
        } else {
            ImageSamplerDescriptor {
                address_mode_u: ImageAddressMode::Repeat,
                address_mode_v: ImageAddressMode::Repeat,
                mag_filter: ImageFilterMode::Linear,
                min_filter: ImageFilterMode::Linear,
                mipmap_filter: ImageFilterMode::Linear,
                anisotropy_clamp: 8,
                ..default()
            }
        });
        Ok(img)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_best_supported_variant() {
        let all: Vec<(String, String)> = ["astc", "bc7", "etc2", "rgba"].iter().map(|k| (k.to_string(), format!("t.{k}.ktx2"))).collect();
        let pick = |f| pick_variant(f, &all).map(|(k, _)| k);
        assert_eq!(pick(CompressedImageFormats::ASTC_LDR | CompressedImageFormats::BC | CompressedImageFormats::ETC2).as_deref(), Some("astc"));
        assert_eq!(pick(CompressedImageFormats::BC).as_deref(), Some("bc7"));
        assert_eq!(pick(CompressedImageFormats::ETC2).as_deref(), Some("etc2"));
        assert_eq!(pick(CompressedImageFormats::NONE).as_deref(), Some("rgba"));
        let only_bc: Vec<(String, String)> = vec![("bc7".into(), "x".into())];
        assert!(pick_variant(CompressedImageFormats::ETC2, &only_bc).is_none());
        let forced = |f, force| pick_variant_forced(f, &all, Some(force)).map(|(k, _)| k);
        assert_eq!(forced(CompressedImageFormats::ASTC_LDR, "rgba").as_deref(), Some("rgba"));
        assert_eq!(forced(CompressedImageFormats::ASTC_LDR, "bc7").as_deref(), Some("astc")); // unsupported: normal pick
    }
}
