//! The one tonemapping LUT the engine ships (ADR 0029).
//!
//! Bevy's `tonemapping_luts` feature embeds three LUTs (Tony McMapface 354 KB, Blender Filmic 309 KB, AgX 18 KB;
//! zstd KTX2, so brotli cannot shrink them). The engine tonemaps with Tony McMapface only, so the workspace Bevy
//! has that feature off and this plugin provides `TonemappingLuts` itself: the real Tony LUT, and Bevy's 1x1
//! placeholder for the other two. `Tonemapping::AgX` and `Tonemapping::BlenderFilmic` therefore do not work
//! (they sample the placeholder); every LUT-free method does.
use bevy::asset::{uuid_handle, Assets, Handle, RenderAssetUsages};
use bevy::core_pipeline::tonemapping::{lut_placeholder, TonemappingLuts};
use bevy::image::{
    CompressedImageFormats, Image, ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor, ImageType,
};

const TONY: Handle<Image> = uuid_handle!("7b1d1f0c-52a3-4d1e-9a64-0c3d5e8f2a11");
const PLACEHOLDER: Handle<Image> = uuid_handle!("7b1d1f0c-52a3-4d1e-9a64-0c3d5e8f2a12");

/// Provides `TonemappingLuts` with only the Tony McMapface LUT. Must be added before Bevy's `DefaultPlugins`
/// (`TonemappingPlugin` keeps a `TonemappingLuts` that already exists); [`crate::WeCompatPlugin`] adds it.
pub struct TonyLutPlugin;

impl bevy_app::Plugin for TonyLutPlugin {
    fn build(&self, app: &mut bevy_app::App) {
        if !app.world().contains_resource::<TonemappingLuts>() {
            app.insert_resource(TonemappingLuts { blender_filmic: PLACEHOLDER, agx: PLACEHOLDER, tony_mc_mapface: TONY });
        }
    }

    // the images go in once `ImagePlugin` has created `Assets<Image>` (all plugins are built by now)
    fn finish(&self, app: &mut bevy_app::App) {
        let Some(mut images) = app.world_mut().get_resource_mut::<Assets<Image>>() else { return };
        if images.contains(&TONY) {
            return;
        }
        let _ = images.insert(&TONY, tony_lut());
        let _ = images.insert(&PLACEHOLDER, lut_placeholder());
    }
}

/// The LUT as Bevy sets it up (`setup_tonemapping_lut_image`): clamped, trilinear, kept in the main world.
fn tony_lut() -> Image {
    let sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        label: Some("Tonemapping LUT sampler".to_string()),
        address_mode_u: ImageAddressMode::ClampToEdge,
        address_mode_v: ImageAddressMode::ClampToEdge,
        address_mode_w: ImageAddressMode::ClampToEdge,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: ImageFilterMode::Linear,
        ..Default::default()
    });
    Image::from_buffer(
        include_bytes!("../assets/tony_mc_mapface.ktx2"),
        ImageType::Extension("ktx2"),
        CompressedImageFormats::NONE,
        false,
        sampler,
        RenderAssetUsages::default(),
    )
    .expect("the embedded Tony McMapface LUT decodes")
}

#[cfg(test)]
mod tests {
    #[test]
    fn tony_lut_decodes_to_a_48_cube() {
        let img = super::tony_lut();
        let s = img.texture_descriptor.size;
        assert_eq!((s.width, s.height, s.depth_or_array_layers), (48, 48, 48));
    }
}
