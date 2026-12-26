//! Baked indirect light of a room (`.wegi`, docs/formats/wegi.md): an irradiance grid (ambient cubes) and one
//! prefiltered reflection cubemap, made offline (a path tracer) and read by the cluster shader instead of the
//! flat ambient light. Decision 0037.
//!
//! ```ignore
//! app.insert_resource(BakedLight::new(assets.load("kitchen.wegi")));
//! ```
//! The two cubemaps are ordinary `Image`s, so the camera's `EnvironmentMapLight` can use them for
//! `StandardMaterial` meshes ([`BakedLightAsset::diffuse`], [`BakedLightAsset::specular`]).

use bevy::asset::{AssetLoader, LoadContext, RenderAssetUsages, io::Reader};
use bevy::image::{ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat, TextureViewDescriptor, TextureViewDimension};

/// Turns baked light on for cluster meshes. Until the file is loaded they keep the flat ambient light.
#[derive(Resource, Clone, Debug)]
pub struct BakedLight {
    pub asset: Handle<BakedLightAsset>,
    /// Multiplier on the diffuse part.
    pub intensity: f32,
    /// Multiplier on the reflections.
    pub reflections: f32,
}

impl BakedLight {
    pub fn new(asset: Handle<BakedLightAsset>) -> Self {
        Self { asset, intensity: 1.0, reflections: 1.0 }
    }
}

#[derive(Asset, TypePath, Clone, Debug)]
pub struct BakedLightAsset {
    /// The box the grid covers, world space; reflections are parallax-corrected against it.
    pub min: Vec3,
    pub max: Vec3,
    pub grid: UVec3,
    /// Where the cubemap was taken.
    pub eye: Vec3,
    /// Mean luminance of the irradiance at `eye`: reflections are scaled by the local irradiance against it.
    pub mean: f32,
    pub mips: u32,
    /// `grid.x * grid.y * (6 grid.z)`: axis blocks +x −x +y −y +z −z along z. Irradiance / π.
    pub irradiance: Handle<Image>,
    pub specular: Handle<Image>,
    pub diffuse: Handle<Image>,
}

#[derive(Default, TypePath)]
pub struct WegiLoader;

struct Words<'a>(&'a [u8]);
impl<'a> Words<'a> {
    fn take(&mut self, n: usize) -> std::io::Result<&'a [u8]> {
        if self.0.len() < n {
            return Err(std::io::Error::other("wegi: file too short"));
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn u(&mut self) -> std::io::Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn f(&mut self) -> std::io::Result<f32> {
        Ok(f32::from_bits(self.u()?))
    }
    fn v3(&mut self) -> std::io::Result<Vec3> {
        Ok(Vec3::new(self.f()?, self.f()?, self.f()?))
    }
}

/// Everything of a `.wegi` but the handles: header and texel blocks.
struct Parsed {
    min: Vec3,
    max: Vec3,
    grid: UVec3,
    eye: Vec3,
    mean: f32,
    faces: [u32; 2],
    mips: u32,
    texels: [Vec<u8>; 3],
}

fn parse(bytes: &[u8]) -> std::io::Result<Parsed> {
    let bad = |m: &str| std::io::Error::other(format!("wegi: {m}"));
    let mut w = Words(bytes);
    if w.take(4)? != b"WEGI" || w.u()? != 1 {
        return Err(bad("not a version 1 file"));
    }
    let (min, max, eye, mean) = (w.v3()?, w.v3()?, w.v3()?, w.f()?);
    let grid = UVec3::new(w.u()?, w.u()?, w.u()?);
    let (face, mips, small) = (w.u()?, w.u()?, w.u()?);
    if grid.min_element() < 2 || grid.max_element() > 256 || !face.is_power_of_two() || face > 1024 || mips == 0 || mips > face.ilog2() + 1 || small == 0 || small > 64 || !(max - min).cmpgt(Vec3::ZERO).all() {
        return Err(bad("sizes out of range"));
    }
    let cube: usize = (0..mips).map(|m| ((face >> m) as usize).pow(2) * 24).sum();
    let texels = [w.take((grid.x * grid.y * grid.z) as usize * 24)?.to_vec(), w.take(cube)?.to_vec(), w.take((small * small) as usize * 24)?.to_vec()];
    if !w.0.is_empty() {
        return Err(bad("trailing bytes"));
    }
    Ok(Parsed { min, max, grid, eye, mean, faces: [face, small], mips, texels })
}

fn image(size: Extent3d, dim: TextureDimension, mips: u32, data: Vec<u8>) -> Image {
    // `Image::new` checks the size of one mip only
    let mut i = Image::new_uninit(size, dim, TextureFormat::Rgb9e5Ufloat, RenderAssetUsages::RENDER_WORLD);
    i.data = Some(data);
    i.texture_descriptor.mip_level_count = mips;
    i.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor { mipmap_filter: ImageFilterMode::Linear, ..ImageSamplerDescriptor::linear() });
    if dim == TextureDimension::D2 {
        i.texture_view_descriptor = Some(TextureViewDescriptor { dimension: Some(TextureViewDimension::Cube), ..default() });
    }
    i
}

impl AssetLoader for WegiLoader {
    type Asset = BakedLightAsset;
    type Settings = ();
    type Error = std::io::Error;
    async fn load(&self, reader: &mut dyn Reader, _s: &(), ctx: &mut LoadContext<'_>) -> Result<BakedLightAsset, Self::Error> {
        let mut bytes = vec![];
        reader.read_to_end(&mut bytes).await?;
        let p = parse(&bytes)?;
        let [grid, spec, diff] = p.texels;
        let cube = |s: u32| Extent3d { width: s, height: s, depth_or_array_layers: 6 };
        let volume = Extent3d { width: p.grid.x, height: p.grid.y, depth_or_array_layers: p.grid.z * 6 };
        Ok(BakedLightAsset {
            irradiance: ctx.add_labeled_asset("irradiance", image(volume, TextureDimension::D3, 1, grid)),
            specular: ctx.add_labeled_asset("specular", image(cube(p.faces[0]), TextureDimension::D2, p.mips, spec)),
            diffuse: ctx.add_labeled_asset("diffuse", image(cube(p.faces[1]), TextureDimension::D2, 1, diff)),
            min: p.min,
            max: p.max,
            grid: p.grid,
            eye: p.eye,
            mean: p.mean,
            mips: p.mips,
        })
    }
    fn extensions(&self) -> &[&str] {
        &["wegi"]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(grid: [u32; 3], face: u32, mips: u32, small: u32) -> Vec<u8> {
        let mut b = b"WEGI".to_vec();
        b.extend(1u32.to_le_bytes());
        for f in [0.0f32, 0.0, 0.0, 4.0, 3.0, 5.0, 2.0, 1.5, 2.5, 0.7] {
            b.extend(f.to_le_bytes());
        }
        for u in [grid[0], grid[1], grid[2], face, mips, small] {
            b.extend(u.to_le_bytes());
        }
        let cube: u32 = (0..mips).map(|m| (face >> m).pow(2) * 24).sum();
        b.resize(b.len() + (grid.iter().product::<u32>() * 24 + cube + small * small * 24) as usize, 0);
        b
    }

    #[test]
    fn reads_what_it_should_and_refuses_the_rest() {
        let ok = file([4, 3, 5], 8, 3, 2);
        let p = parse(&ok).unwrap();
        assert_eq!((p.grid, p.faces, p.mips, p.mean), (UVec3::new(4, 3, 5), [8, 2], 3, 0.7));
        assert_eq!(p.texels[1].len(), (64 + 16 + 4) * 24);
        assert!(parse(&ok[..ok.len() - 1]).is_err());
        assert!(parse(&[ok.clone(), vec![0]].concat()).is_err());
        assert!(parse(&file([4, 3, 5], 8, 5, 2)).is_err(), "more mips than the face has");
        assert!(parse(b"WELM").is_err());
    }
}
