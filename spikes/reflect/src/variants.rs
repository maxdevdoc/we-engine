//! Shader bisect for the Safari cost of probe-lit walls (`?pl=`): each variant is its own `ExtendedMaterial`
//! over `StandardMaterial` with its own fragment shader (no uniform branches, so the compiler sees only that code).
//! `std` = plain StandardMaterial, `full` = `we_probes::ProbeLit`; the others are in `variants/*.wesl`.

use bevy::asset::embedded_asset;
use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, ShaderType};
use bevy::shader::ShaderRef;
use std::collections::HashMap;
use we_probes::{ProbeTextures, ProbeVolumes};

#[derive(Clone, Copy, Debug, Default, ShaderType, Reflect, PartialEq)]
pub struct VParams {
    pub center: Vec4,
    pub half: Vec4,
    pub grid: Vec4,
    pub misc: Vec4,
}

macro_rules! variant_uniform {
    ($name:ident, $file:literal) => {
        #[derive(Asset, AsBindGroup, Reflect, Clone, Debug)]
        pub struct $name {
            #[uniform(100)]
            pub params: VParams,
        }
        impl MaterialExtension for $name {
            fn fragment_shader() -> ShaderRef {
                concat!("embedded://reflect/variants/", $file).into()
            }
        }
        impl VariantExt for $name {
            fn new(p: VParams, _r: Option<Handle<Image>>, _i: Option<Handle<Image>>) -> Self {
                Self { params: p }
            }
            fn update(&mut self, p: VParams, _r: Option<Handle<Image>>, _i: Option<Handle<Image>>) -> bool {
                let ch = self.params != p;
                self.params = p;
                ch
            }
        }
    };
}

macro_rules! variant_tex {
    ($name:ident, $file:literal) => {
        #[derive(Asset, AsBindGroup, Reflect, Clone, Debug)]
        pub struct $name {
            #[uniform(100)]
            pub params: VParams,
            #[texture(101, dimension = "cube_array")]
            #[sampler(102)]
            pub reflection: Option<Handle<Image>>,
            #[texture(103, dimension = "3d")]
            #[sampler(104)]
            pub irradiance: Option<Handle<Image>>,
        }
        impl MaterialExtension for $name {
            fn fragment_shader() -> ShaderRef {
                concat!("embedded://reflect/variants/", $file).into()
            }
        }
        impl VariantExt for $name {
            fn new(p: VParams, r: Option<Handle<Image>>, i: Option<Handle<Image>>) -> Self {
                Self { params: p, reflection: r, irradiance: i }
            }
            fn update(&mut self, p: VParams, r: Option<Handle<Image>>, i: Option<Handle<Image>>) -> bool {
                let ch = self.params != p || self.reflection != r || self.irradiance != i;
                self.params = p;
                self.reflection = r;
                self.irradiance = i;
                ch
            }
        }
    };
}

pub trait VariantExt: MaterialExtension + Sized {
    fn new(p: VParams, r: Option<Handle<Image>>, i: Option<Handle<Image>>) -> Self;
    fn update(&mut self, p: VParams, r: Option<Handle<Image>>, i: Option<Handle<Image>>) -> bool;
}

variant_uniform!(VMin, "v_min.wesl");
variant_uniform!(VAlu, "v_alu.wesl");
variant_tex!(VBind, "v_bind.wesl");
variant_tex!(VIrr, "v_irr.wesl");
variant_tex!(VIrr1, "v_irr1.wesl");
variant_tex!(VCube, "v_cube.wesl");

/// Marks a wall that gets the `?pl=` variant.
#[derive(Component)]
pub struct PlWall;

#[derive(Resource, Clone)]
pub struct PlVariant(pub String);

pub struct VariantsPlugin(pub String);

impl Plugin for VariantsPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "variants/v_min.wesl");
        embedded_asset!(app, "variants/v_alu.wesl");
        embedded_asset!(app, "variants/v_bind.wesl");
        embedded_asset!(app, "variants/v_irr.wesl");
        embedded_asset!(app, "variants/v_irr1.wesl");
        embedded_asset!(app, "variants/v_cube.wesl");
        app.insert_resource(PlVariant(self.0.clone()));
        macro_rules! reg {
            ($($t:ty),*) => { $(
                app.add_plugins(MaterialPlugin::<ExtendedMaterial<StandardMaterial, $t>>::default())
                    .add_systems(PostUpdate, (convert::<$t>, sync::<$t>).chain());
            )* };
        }
        reg!(VMin, VAlu, VBind, VIrr, VIrr1, VCube);
    }
}

fn want<E: 'static>(v: &str) -> bool {
    let n = std::any::type_name::<E>().rsplit("::").next().unwrap_or("");
    n.eq_ignore_ascii_case(&format!("v{v}"))
}

fn params(tex: &Option<Res<ProbeTextures>>, vols: &ProbeVolumes) -> (VParams, Option<Handle<Image>>, Option<Handle<Image>>) {
    let v = vols.0.first().copied().unwrap_or_default();
    let p = VParams {
        center: v.center.extend(1.0),
        half: v.half.max(Vec3::splat(0.01)).extend(0.0),
        grid: v.grid.max(UVec3::ONE).as_vec3().extend(0.0),
        misc: Vec4::new(tex.as_ref().map_or(1.0, |t| t.slots as f32), tex.as_ref().map_or(1.0, |t| t.mips as f32), 0.0, 0.0),
    };
    (p, tex.as_ref().map(|t| t.reflection.clone()), tex.as_ref().map(|t| t.irradiance.clone()))
}

#[allow(clippy::type_complexity)]
fn convert<E: VariantExt + Asset + AsBindGroup + Clone>(
    mut commands: Commands,
    v: Res<PlVariant>,
    walls: Query<(Entity, &MeshMaterial3d<StandardMaterial>), With<PlWall>>,
    std_mats: Res<Assets<StandardMaterial>>,
    mut mats: ResMut<Assets<ExtendedMaterial<StandardMaterial, E>>>,
    tex: Option<Res<ProbeTextures>>,
    vols: Res<ProbeVolumes>,
    mut cache: Local<HashMap<AssetId<StandardMaterial>, Handle<ExtendedMaterial<StandardMaterial, E>>>>,
) {
    if !want::<E>(&v.0) {
        return;
    }
    let (p, r, i) = params(&tex, &vols);
    for (e, h) in &walls {
        let Some(base) = std_mats.get(&h.0) else { continue };
        let m = cache.entry(h.0.id()).or_insert_with(|| mats.add(ExtendedMaterial { base: base.clone(), extension: E::new(p, r.clone(), i.clone()) })).clone();
        commands.entity(e).remove::<MeshMaterial3d<StandardMaterial>>().insert(MeshMaterial3d(m));
    }
}

fn sync<E: VariantExt + Asset + AsBindGroup + Clone>(
    v: Res<PlVariant>,
    mut mats: ResMut<Assets<ExtendedMaterial<StandardMaterial, E>>>,
    tex: Option<Res<ProbeTextures>>,
    vols: Res<ProbeVolumes>,
) {
    if !want::<E>(&v.0) {
        return;
    }
    let (p, r, i) = params(&tex, &vols);
    let ids: Vec<_> = mats.ids().collect();
    for id in ids {
        let changed = mats.get(id).is_some_and(|m| {
            let mut c = m.extension.clone();
            c.update(p, r.clone(), i.clone())
        });
        if changed && let Some(mut m) = mats.get_mut(id) {
            m.extension.update(p, r.clone(), i.clone());
        }
    }
}
