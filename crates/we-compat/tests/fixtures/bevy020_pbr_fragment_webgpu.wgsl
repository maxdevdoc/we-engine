@fragment
fn fragment(vertex_output: _1bevy_pbr_render__1forward_io_VertexOutput, @builtin(front_facing) is_front: bool) -> _1bevy_pbr_render__1forward_io_FragmentOutput {
    var in = vertex_output;
    var pbr_input = _1bevy_pbr_render__1pbr_fragment__4pbr_input_from_standard_material(in, is_front);
    pbr_input.material.base_color = _1bevy_pbr_render__1pbr_functions__1alpha_discard(pbr_input.material.flags, pbr_input.material.alpha_cutoff, pbr_input.material.base_color);
    _1bevy_pbr_decal_clustered__1apply_decals(&pbr_input);
    var out: _1bevy_pbr_render__1forward_io_FragmentOutput;
    if (pbr_input.material.flags & _1bevy_pbr_render__1pbr_types__4STANDARD_MATERIAL_FLAGS_UNLIT_BIT) == 0u {
        out.color = _1bevy_pbr_render__1pbr_functions__2apply_pbr_lighting(pbr_input);
    }
    else {
        out.color = pbr_input.material.base_color;
    }
    out.color = _1bevy_pbr_render__1pbr_functions__4main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}

struct _1bevy_pbr_render__1pbr_types_StandardMaterial {
    base_color: vec4<f32>,
    emissive: vec4<f32>,
    attenuation_color: vec4<f32>,
    uv_transform: mat3x3<f32>,
    reflectance: vec3<f32>,
    perceptual_roughness: f32,
    metallic: f32,
    diffuse_transmission: f32,
    specular_transmission: f32,
    thickness: f32,
    ior: f32,
    attenuation_distance: f32,
    clearcoat: f32,
    clearcoat_perceptual_roughness: f32,
    anisotropy_strength: f32,
    anisotropy_rotation: vec2<f32>,
    flags: u32,
    alpha_cutoff: f32,
    parallax_depth_scale: f32,
    max_parallax_layer_count: f32,
    lightmap_exposure: f32,
    max_relief_mapping_search_steps: u32,
    deferred_lighting_pass_id: u32
}

const _1bevy_pbr_render__1pbr_types__6STANDARD_MATERIAL_FLAGS_BASE_COLOR_TEXTURE_BIT: u32 = 1u << 0u;

const _1bevy_pbr_render__1pbr_types__5STANDARD_MATERIAL_FLAGS_EMISSIVE_TEXTURE_BIT: u32 = 1u << 1u;

const _1bevy_pbr_render__1pbr_types__6STANDARD_MATERIAL_FLAGS_METALLIC_ROUGHNESS_TEXTURE_BIT: u32 = 1u << 2u;

const _1bevy_pbr_render__1pbr_types__5STANDARD_MATERIAL_FLAGS_OCCLUSION_TEXTURE_BIT: u32 = 1u << 3u;

const _1bevy_pbr_render__1pbr_types__5STANDARD_MATERIAL_FLAGS_DOUBLE_SIDED_BIT: u32 = 1u << 4u;

const _1bevy_pbr_render__1pbr_types__4STANDARD_MATERIAL_FLAGS_UNLIT_BIT: u32 = 1u << 5u;

const _1bevy_pbr_render__1pbr_types__5STANDARD_MATERIAL_FLAGS_FOG_ENABLED_BIT: u32 = 1u << 8u;

const _1bevy_pbr_render__1pbr_types__6STANDARD_MATERIAL_FLAGS_METALLIC_ROUGHNESS_RG_BIT: u32 = 1u << 20u;

const _1bevy_pbr_render__1pbr_types__6STANDARD_MATERIAL_FLAGS_ALPHA_MODE_RESERVED_BITS: u32 = 7u << 29u;

const _1bevy_pbr_render__1pbr_types__5STANDARD_MATERIAL_FLAGS_ALPHA_MODE_OPAQUE: u32 = 0u << 29u;

fn _1bevy_pbr_render__1pbr_types__2standard_material_new() -> _1bevy_pbr_render__1pbr_types_StandardMaterial {
    var material: _1bevy_pbr_render__1pbr_types_StandardMaterial;
    material.base_color = vec4<f32>(1.0, 1.0, 1.0, 1.0);
    material.emissive = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    material.perceptual_roughness = 0.5;
    material.metallic = 0.0;
    material.reflectance = vec3<f32>(0.5);
    material.diffuse_transmission = 0.0;
    material.specular_transmission = 0.0;
    material.thickness = 0.0;
    material.ior = 1.5;
    material.attenuation_distance = 1.0;
    material.attenuation_color = vec4<f32>(1.0, 1.0, 1.0, 1.0);
    material.clearcoat = 0.0;
    material.clearcoat_perceptual_roughness = 0.0;
    material.flags = _1bevy_pbr_render__1pbr_types__5STANDARD_MATERIAL_FLAGS_ALPHA_MODE_OPAQUE;
    material.alpha_cutoff = 0.5;
    material.parallax_depth_scale = 0.1;
    material.max_parallax_layer_count = 16.0;
    material.max_relief_mapping_search_steps = 5u;
    material.deferred_lighting_pass_id = 1u;
    material.uv_transform = mat3x3<f32>(1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0);
    return material;
}

struct _1bevy_pbr_render__1pbr_types_PbrInput {
    material: _1bevy_pbr_render__1pbr_types_StandardMaterial,
    diffuse_occlusion: vec3<f32>,
    specular_occlusion: f32,
    frag_coord: vec4<f32>,
    world_position: vec4<f32>,
    world_normal: vec3<f32>,
    N: vec3<f32>,
    V: vec3<f32>,
    lightmap_light: vec3<f32>,
    clearcoat_N: vec3<f32>,
    anisotropy_strength: f32,
    anisotropy_T: vec3<f32>,
    anisotropy_B: vec3<f32>,
    is_orthographic: bool,
    flags: u32,
    directional_shadow_factor: f32
}

fn _1bevy_pbr_render__1pbr_types__2pbr_input_new() -> _1bevy_pbr_render__1pbr_types_PbrInput {
    var pbr_input: _1bevy_pbr_render__1pbr_types_PbrInput;
    pbr_input.material = _1bevy_pbr_render__1pbr_types__2standard_material_new();
    pbr_input.diffuse_occlusion = vec3<f32>(1.0);
    pbr_input.specular_occlusion = 1.0;
    pbr_input.frag_coord = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    pbr_input.world_position = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    pbr_input.world_normal = vec3<f32>(0.0, 0.0, 1.0);
    pbr_input.is_orthographic = false;
    pbr_input.N = vec3<f32>(0.0, 0.0, 1.0);
    pbr_input.V = vec3<f32>(1.0, 0.0, 0.0);
    pbr_input.clearcoat_N = vec3<f32>(0.0);
    pbr_input.anisotropy_T = vec3<f32>(0.0);
    pbr_input.anisotropy_B = vec3<f32>(0.0);
    pbr_input.lightmap_light = vec3<f32>(0.0);
    pbr_input.flags = 0u;
    pbr_input.directional_shadow_factor = 1.0;
    return pbr_input;
}

struct _1bevy_pbr_render__1forward_io_VertexOutput {
    @builtin(position)
    position: vec4<f32>,
    @location(0)
    world_position: vec4<f32>,
    @location(1)
    world_normal: vec3<f32>,
    @location(2)
    uv: vec2<f32>,
    @location(6) @interpolate(flat)
    instance_index: u32
}

struct _1bevy_pbr_render__1forward_io_FragmentOutput {
    @location(0)
    color: vec4<f32>
}

fn _1bevy_pbr_render__1pbr_fragment__4pbr_input_from_vertex_output(in: _1bevy_pbr_render__1forward_io_VertexOutput, is_front: bool, double_sided: bool) -> _1bevy_pbr_render__1pbr_types_PbrInput {
    var pbr_input: _1bevy_pbr_render__1pbr_types_PbrInput = _1bevy_pbr_render__1pbr_types__2pbr_input_new();
    pbr_input.flags = _1bevy_pbr_render__1mesh_bindings_mesh[in.instance_index].flags;
    pbr_input.is_orthographic = _1bevy_pbr_render__2mesh_view_bindings_view.clip_from_view[3].w == 1.0;
    pbr_input.V = _1bevy_pbr_render__1pbr_functions__1calculate_view(in.world_position, pbr_input.is_orthographic);
    pbr_input.frag_coord = in.position;
    pbr_input.world_position = in.world_position;
    let is_logically_front = _1bevy_pbr_render__1pbr_functions__3winding_corrected_front_facing(pbr_input.flags, is_front);
    pbr_input.world_normal = _1bevy_pbr_render__1pbr_functions__2prepare_world_normal(in.world_normal, double_sided, is_logically_front);
    pbr_input.N = normalize(pbr_input.world_normal);
    return pbr_input;
}

fn _1bevy_pbr_render__1pbr_fragment__4pbr_input_from_standard_material(in: _1bevy_pbr_render__1forward_io_VertexOutput, is_front: bool) -> _1bevy_pbr_render__1pbr_types_PbrInput {
    let slot = _1bevy_pbr_render__1mesh_bindings_mesh[in.instance_index].material_and_lightmap_bind_group_slot & 65535u;
    let flags = _1bevy_pbr_render__1pbr_bindings_material.flags;
    let base_color = _1bevy_pbr_render__1pbr_bindings_material.base_color;
    let deferred_lighting_pass_id = _1bevy_pbr_render__1pbr_bindings_material.deferred_lighting_pass_id;
    let alpha_cutoff = _1bevy_pbr_render__1pbr_bindings_material.alpha_cutoff;
    let double_sided = (flags & _1bevy_pbr_render__1pbr_types__5STANDARD_MATERIAL_FLAGS_DOUBLE_SIDED_BIT) != 0u;
    var pbr_input: _1bevy_pbr_render__1pbr_types_PbrInput = _1bevy_pbr_render__1pbr_fragment__4pbr_input_from_vertex_output(in, is_front, double_sided);
    pbr_input.material.flags = flags;
    pbr_input.material.base_color *= base_color;
    pbr_input.material.deferred_lighting_pass_id = deferred_lighting_pass_id;
    let is_logically_front = _1bevy_pbr_render__1pbr_functions__3winding_corrected_front_facing(pbr_input.flags, is_front);
    let NdotV = max(dot(pbr_input.N, pbr_input.V), 0.0001);
    var bias: _1bevy_pbr_render__1pbr_functions_SampleBias;
    bias.mip_bias = _1bevy_pbr_render__2mesh_view_bindings_view.mip_bias;
    let uv_transform = _1bevy_pbr_render__1pbr_bindings_material.uv_transform;
    pbr_input.material.uv_transform = uv_transform;
    var uv = (uv_transform * vec3(in.uv, 1.0)).xy;
    var uv_b = uv;
    if ((flags & _1bevy_pbr_render__1pbr_types__6STANDARD_MATERIAL_FLAGS_BASE_COLOR_TEXTURE_BIT) != 0u) {
        let texture = _1bevy_pbr_render__1pbr_bindings__2base_color_texture;
        let sampler_ = _1bevy_pbr_render__1pbr_bindings__2base_color_sampler;
        let coords = uv;
        pbr_input.material.base_color *= textureSampleBias(texture, sampler_, coords, bias.mip_bias);
    }
    pbr_input.material.flags = flags;
    pbr_input.material.alpha_cutoff = alpha_cutoff;
    if ((flags & _1bevy_pbr_render__1pbr_types__4STANDARD_MATERIAL_FLAGS_UNLIT_BIT) == 0u) {
        pbr_input.material.ior = _1bevy_pbr_render__1pbr_bindings_material.ior;
        pbr_input.material.attenuation_color = _1bevy_pbr_render__1pbr_bindings_material.attenuation_color;
        pbr_input.material.attenuation_distance = _1bevy_pbr_render__1pbr_bindings_material.attenuation_distance;
        pbr_input.material.reflectance = _1bevy_pbr_render__1pbr_bindings_material.reflectance;
        var emissive: vec4<f32> = _1bevy_pbr_render__1pbr_bindings_material.emissive;
        if ((flags & _1bevy_pbr_render__1pbr_types__5STANDARD_MATERIAL_FLAGS_EMISSIVE_TEXTURE_BIT) != 0u) {
            let texture = _1bevy_pbr_render__1pbr_bindings__1emissive_texture;
            let sampler_ = _1bevy_pbr_render__1pbr_bindings__1emissive_sampler;
            let coords = uv;
            emissive = vec4<f32>(emissive.rgb * textureSampleBias(texture, sampler_, coords, bias.mip_bias).rgb, emissive.a);
        }
        pbr_input.material.emissive = emissive;
        var metallic: f32 = _1bevy_pbr_render__1pbr_bindings_material.metallic;
        var perceptual_roughness: f32 = _1bevy_pbr_render__1pbr_bindings_material.perceptual_roughness;
        if ((flags & _1bevy_pbr_render__1pbr_types__6STANDARD_MATERIAL_FLAGS_METALLIC_ROUGHNESS_TEXTURE_BIT) != 0u) {
            let texture = _1bevy_pbr_render__1pbr_bindings__2metallic_roughness_texture;
            let sampler_ = _1bevy_pbr_render__1pbr_bindings__2metallic_roughness_sampler;
            let coords = uv;
            let metallic_roughness = textureSampleBias(texture, sampler_, coords, bias.mip_bias);
            if ((flags & _1bevy_pbr_render__1pbr_types__6STANDARD_MATERIAL_FLAGS_METALLIC_ROUGHNESS_RG_BIT) != 0u) {
                perceptual_roughness *= metallic_roughness.r;
                metallic *= metallic_roughness.g;
            }
            else {
                perceptual_roughness *= metallic_roughness.g;
                metallic *= metallic_roughness.b;
            }
        }
        pbr_input.material.metallic = metallic;
        pbr_input.material.perceptual_roughness = perceptual_roughness;
        pbr_input.material.clearcoat = _1bevy_pbr_render__1pbr_bindings_material.clearcoat;
        pbr_input.material.clearcoat_perceptual_roughness = _1bevy_pbr_render__1pbr_bindings_material.clearcoat_perceptual_roughness;
        var specular_transmission: f32 = _1bevy_pbr_render__1pbr_bindings_material.specular_transmission;
        pbr_input.material.specular_transmission = specular_transmission;
        var thickness: f32 = _1bevy_pbr_render__1pbr_bindings_material.thickness;
        thickness *= length((transpose(_1bevy_pbr_render__1mesh_bindings_mesh[in.instance_index].world_from_local) * vec4(pbr_input.N, 0.0)).xyz);
        pbr_input.material.thickness = thickness;
        var diffuse_transmission = _1bevy_pbr_render__1pbr_bindings_material.diffuse_transmission;
        pbr_input.material.diffuse_transmission = diffuse_transmission;
        var diffuse_occlusion: vec3<f32> = vec3(1.0);
        var specular_occlusion: f32 = 1.0;
        if ((flags & _1bevy_pbr_render__1pbr_types__5STANDARD_MATERIAL_FLAGS_OCCLUSION_TEXTURE_BIT) != 0u) {
            let texture = _1bevy_pbr_render__1pbr_bindings__1occlusion_texture;
            let sampler_ = _1bevy_pbr_render__1pbr_bindings__1occlusion_sampler;
            let coords = uv;
            diffuse_occlusion *= textureSampleBias(texture, sampler_, coords, bias.mip_bias).r;
        }
        pbr_input.diffuse_occlusion = diffuse_occlusion;
        pbr_input.specular_occlusion = specular_occlusion;
        pbr_input.N = normalize(pbr_input.world_normal);
        pbr_input.clearcoat_N = pbr_input.N;
    }
    return pbr_input;
}

struct _1bevy_pbr_render__1pbr_functions_SampleBias {
    mip_bias: f32
}

fn _1bevy_pbr_render__1pbr_functions__1alpha_discard(material_flags: u32, alpha_cutoff: f32, output_color: vec4<f32>) -> vec4<f32> {
    var color = output_color;
    let alpha_mode = material_flags & _1bevy_pbr_render__1pbr_types__6STANDARD_MATERIAL_FLAGS_ALPHA_MODE_RESERVED_BITS;
    if alpha_mode == _1bevy_pbr_render__1pbr_types__5STANDARD_MATERIAL_FLAGS_ALPHA_MODE_OPAQUE {
        color.a = 1.0;
    }
    else {
    
    }
    return color;
}

fn _1bevy_pbr_render__1pbr_functions__2prepare_world_normal(world_normal: vec3<f32>, double_sided: bool, is_front: bool) -> vec3<f32> {
    var output: vec3<f32> = world_normal;
    output = (f32(!double_sided || is_front) * 2.0 - 1.0) * output;
    return output;
}

fn _1bevy_pbr_render__1pbr_functions__3winding_corrected_front_facing(mesh_flags: u32, is_front: bool) -> bool {
    let positive_determinant = (mesh_flags & _1bevy_pbr_render__1mesh_types__6MESH_FLAGS_SIGN_DETERMINANT_MODEL_3X3_BIT) != 0u;
    return is_front == positive_determinant;
}

fn _1bevy_pbr_render__1pbr_functions__1calculate_view(world_position: vec4<f32>, is_orthographic: bool) -> vec3<f32> {
    var V: vec3<f32>;
    if is_orthographic {
        V = normalize(vec3<f32>(_1bevy_pbr_render__2mesh_view_bindings_view.clip_from_world[0].z, _1bevy_pbr_render__2mesh_view_bindings_view.clip_from_world[1].z, _1bevy_pbr_render__2mesh_view_bindings_view.clip_from_world[2].z));
    }
    else {
        V = normalize(_1bevy_pbr_render__2mesh_view_bindings_view.world_position.xyz - world_position.xyz);
    }
    return V;
}

fn _1bevy_pbr_render__1pbr_functions__2calculate_diffuse_color(base_color: vec3<f32>, metallic: f32, specular_transmission: f32, diffuse_transmission: f32) -> vec3<f32> {
    return base_color * (1.0 - metallic) * (1.0 - specular_transmission) * (1.0 - diffuse_transmission);
}

fn _1bevy_pbr_render__1pbr_functions__2calculate_F0_dielectric(reflectance: vec3<f32>) -> vec3<f32> {
    return 0.16 * reflectance * reflectance;
}

fn _1bevy_pbr_render__1pbr_functions__1calculate_F0(base_color: vec3<f32>, metallic: f32, reflectance: vec3<f32>) -> vec3<f32> {
    return mix(_1bevy_pbr_render__1pbr_functions__2calculate_F0_dielectric(reflectance), base_color, metallic);
}

fn _1bevy_pbr_render__1pbr_functions__2apply_pbr_lighting(in: _1bevy_pbr_render__1pbr_types_PbrInput) -> vec4<f32> {
    var output_color: vec4<f32> = in.material.base_color;
    let emissive = in.material.emissive;
    let metallic = in.material.metallic;
    let perceptual_roughness = in.material.perceptual_roughness;
    let roughness = _1bevy_pbr_render__1pbr_lighting_perceptualRoughnessToRoughness(perceptual_roughness);
    let ior = in.material.ior;
    let thickness = in.material.thickness;
    let reflectance = in.material.reflectance;
    let diffuse_transmission = in.material.diffuse_transmission;
    let specular_transmission = in.material.specular_transmission;
    let specular_transmissive_color = specular_transmission * in.material.base_color.rgb;
    let diffuse_occlusion = in.diffuse_occlusion;
    let specular_occlusion = in.specular_occlusion;
    let NdotV = max(dot(in.N, in.V), 0.0001);
    let R = reflect(-in.V, in.N);
    let diffuse_color = _1bevy_pbr_render__1pbr_functions__2calculate_diffuse_color(output_color.rgb, metallic, specular_transmission, diffuse_transmission);
    let diffuse_transmissive_color = output_color.rgb * (1.0 - metallic) * (1.0 - specular_transmission) * diffuse_transmission;
    let diffuse_transmissive_lobe_world_position = in.world_position - vec4<f32>(in.world_normal, 0.0) * thickness;
    let F0 = _1bevy_pbr_render__1pbr_functions__1calculate_F0(output_color.rgb, metallic, reflectance);
    let F_ab = _1bevy_pbr_render__1pbr_lighting__1F_AB(perceptual_roughness, NdotV);
    var direct_light: vec3<f32> = vec3<f32>(0.0);
    var transmitted_light: vec3<f32> = vec3<f32>(0.0);
    var lighting_input: _1bevy_pbr_render__1pbr_lighting_LightingInput;
    lighting_input.layers[_1bevy_pbr_render__1pbr_lighting__1LAYER_BASE].NdotV = NdotV;
    lighting_input.layers[_1bevy_pbr_render__1pbr_lighting__1LAYER_BASE].N = in.N;
    lighting_input.layers[_1bevy_pbr_render__1pbr_lighting__1LAYER_BASE].R = R;
    lighting_input.layers[_1bevy_pbr_render__1pbr_lighting__1LAYER_BASE].perceptual_roughness = perceptual_roughness;
    lighting_input.layers[_1bevy_pbr_render__1pbr_lighting__1LAYER_BASE].roughness = roughness;
    lighting_input.P = in.world_position.xyz;
    lighting_input.V = in.V;
    lighting_input.diffuse_color = diffuse_color;
    lighting_input.metallic = metallic;
    lighting_input.F0_dielectric = _1bevy_pbr_render__1pbr_functions__2calculate_F0_dielectric(reflectance);
    lighting_input.F0_metallic = output_color.rgb;
    lighting_input.F_ab = F_ab;
    let view_z = dot(vec4<f32>(_1bevy_pbr_render__2mesh_view_bindings_view.view_from_world[0].z, _1bevy_pbr_render__2mesh_view_bindings_view.view_from_world[1].z, _1bevy_pbr_render__2mesh_view_bindings_view.view_from_world[2].z, _1bevy_pbr_render__2mesh_view_bindings_view.view_from_world[3].z), in.world_position);
    let cluster_index = _1bevy_pbr_render__1clustered_forward__3view_fragment_cluster_index(in.frag_coord.xy, view_z, in.is_orthographic);
    var clusterable_object_index_ranges = _1bevy_pbr_render__1clustered_forward__4unpack_clusterable_object_index_ranges(cluster_index);
    for (var i: u32 = clusterable_object_index_ranges.first_point_light_index_offset; i < clusterable_object_index_ranges.first_spot_light_index_offset; i = i + 1u) {
        let light_id = _1bevy_pbr_render__1clustered_forward__3get_clusterable_object_id(i);
        let enable_diffuse = true;
        var shadow: f32 = 1.0;
        if ((in.flags & _1bevy_pbr_render__1mesh_types__4MESH_FLAGS_SHADOW_RECEIVER_BIT) != 0u && (_1bevy_pbr_render__2mesh_view_bindings__1clustered_lights.data[light_id].flags & _1bevy_pbr_render__2mesh_view_types__5POINT_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) != 0u) {
            shadow = _1bevy_pbr_render_shadows__2fetch_point_shadow(light_id, in.world_position, in.world_normal, in.frag_coord.xy);
        }
        let light_contrib = _1bevy_pbr_render__1pbr_lighting__1point_light(light_id, &lighting_input, enable_diffuse, true);
        direct_light += light_contrib * shadow;
    }
    for (var i: u32 = clusterable_object_index_ranges.first_spot_light_index_offset; i < clusterable_object_index_ranges.first_rect_light_index_offset; i = i + 1u) {
        let light_id = _1bevy_pbr_render__1clustered_forward__3get_clusterable_object_id(i);
        let enable_diffuse = true;
        var shadow: f32 = 1.0;
        if ((in.flags & _1bevy_pbr_render__1mesh_types__4MESH_FLAGS_SHADOW_RECEIVER_BIT) != 0u && (_1bevy_pbr_render__2mesh_view_bindings__1clustered_lights.data[light_id].flags & _1bevy_pbr_render__2mesh_view_types__5POINT_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) != 0u) {
            shadow = _1bevy_pbr_render_shadows__2fetch_spot_shadow(light_id, in.world_position, in.world_normal, _1bevy_pbr_render__2mesh_view_bindings__1clustered_lights.data[light_id].shadow_map_near_z, in.frag_coord.xy);
        }
        let light_contrib = _1bevy_pbr_render__1pbr_lighting__1spot_light(light_id, &lighting_input, enable_diffuse);
        direct_light += light_contrib * shadow;
    }
    let n_directional_lights = _1bevy_pbr_render__2mesh_view_bindings_lights.n_directional_lights;
    for (var i: u32 = 0u; i < n_directional_lights; i = i + 1u) {
        let light = &_1bevy_pbr_render__2mesh_view_bindings_lights.directional_lights[i];
        let enable_diffuse = true;
        var shadow: f32 = 1.0;
        if ((in.flags & _1bevy_pbr_render__1mesh_types__4MESH_FLAGS_SHADOW_RECEIVER_BIT) != 0u && (_1bevy_pbr_render__2mesh_view_bindings_lights.directional_lights[i].flags & _1bevy_pbr_render__2mesh_view_types__5DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) != 0u) {
            shadow = _1bevy_pbr_render_shadows__2fetch_directional_shadow(i, in.world_position, in.world_normal, view_z, in.frag_coord.xy);
            shadow *= in.directional_shadow_factor;
        }
        var light_contrib = _1bevy_pbr_render__1pbr_lighting__1directional_light(i, &lighting_input, enable_diffuse);
        direct_light += light_contrib * shadow;
    }
    var indirect_light = vec3(0f);
    var found_diffuse_indirect = false;
    let enable_ambient = true;
    if (enable_ambient) {
        indirect_light += _1bevy_pbr_render__1pbr_ambient__1ambient_light(in.world_position, in.N, in.V, NdotV, diffuse_color, F0, perceptual_roughness, diffuse_occlusion);
    }
    var specular_transmitted_environment_light = vec3<f32>(0.0);
    var emissive_light = emissive.rgb * output_color.a;
    emissive_light = emissive_light * mix(1.0, _1bevy_pbr_render__2mesh_view_bindings_view.exposure, emissive.a);
    output_color = vec4<f32>((_1bevy_pbr_render__2mesh_view_bindings_view.exposure * (transmitted_light + direct_light + indirect_light)) + emissive_light, output_color.a);
    output_color = _1bevy_pbr_render__1clustered_forward__2cluster_debug_visualization(output_color, view_z, in.is_orthographic, clusterable_object_index_ranges, cluster_index);
    return output_color;
}

fn _1bevy_pbr_render__1pbr_functions__1apply_fog(fog_params: _1bevy_pbr_render__2mesh_view_types_Fog, input_color: vec4<f32>, fragment_world_position: vec3<f32>, view_world_position: vec3<f32>, frag_coord_xy: vec2<f32>) -> vec4<f32> {
    let view_to_world = fragment_world_position.xyz - view_world_position.xyz;
    let distance = length(view_to_world);
    let view_pos = _1bevy_pbr_render__1view_transformations__3position_world_to_view(fragment_world_position);
    let view_z = view_pos.z;
    let view_direction_normal = normalize(-view_to_world);
    let fragment_world_position_vec4 = vec4<f32>(fragment_world_position, 1.0);
    var scattering = vec3<f32>(0.0);
    if fog_params.directional_light_color.a > 0.0 {
        let view_to_world_normalized = view_to_world / distance;
        let n_directional_lights = _1bevy_pbr_render__2mesh_view_bindings_lights.n_directional_lights;
        for (var i: u32 = 0u; i < n_directional_lights; i = i + 1u) {
            let light = _1bevy_pbr_render__2mesh_view_bindings_lights.directional_lights[i];
            let scattering_contribution = pow(max(dot(view_to_world_normalized, light.direction_to_light), 0.0), fog_params.directional_light_exponent) * light.color.rgb * _1bevy_pbr_render__2mesh_view_bindings_view.exposure;
            var shadow: f32 = 1.0;
            if ((light.flags & _1bevy_pbr_render__2mesh_view_types__5DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) != 0u) {
                shadow = _1bevy_pbr_render_shadows__2fetch_directional_shadow(i, fragment_world_position_vec4, view_direction_normal, view_z, frag_coord_xy);
            }
            scattering += scattering_contribution * shadow;
        }
    }
    if fog_params.mode == _1bevy_pbr_render__2mesh_view_types__2FOG_MODE_LINEAR {
        return _1bevy_pbr_render_fog__1linear_fog(fog_params, input_color, distance, scattering);
    }
    else if fog_params.mode == _1bevy_pbr_render__2mesh_view_types__2FOG_MODE_EXPONENTIAL {
        return _1bevy_pbr_render_fog__1exponential_fog(fog_params, input_color, distance, scattering);
    }
    else if fog_params.mode == _1bevy_pbr_render__2mesh_view_types__3FOG_MODE_EXPONENTIAL_SQUARED {
        return _1bevy_pbr_render_fog__2exponential_squared_fog(fog_params, input_color, distance, scattering);
    }
    else if fog_params.mode == _1bevy_pbr_render__2mesh_view_types__2FOG_MODE_ATMOSPHERIC {
        return _1bevy_pbr_render_fog__1atmospheric_fog(fog_params, input_color, distance, scattering);
    }
    else {
        return input_color;
    }
}

fn _1bevy_pbr_render__1pbr_functions__4main_pass_post_lighting_processing(pbr_input: _1bevy_pbr_render__1pbr_types_PbrInput, input_color: vec4<f32>) -> vec4<f32> {
    var output_color = input_color;
    if ((pbr_input.material.flags & _1bevy_pbr_render__1pbr_types__5STANDARD_MATERIAL_FLAGS_FOG_ENABLED_BIT) != 0u) {
        output_color = _1bevy_pbr_render__1pbr_functions__1apply_fog(_1bevy_pbr_render__2mesh_view_bindings_fog, output_color, pbr_input.world_position.xyz, _1bevy_pbr_render__2mesh_view_bindings_view.world_position.xyz, pbr_input.frag_coord.xy);
    }
    output_color = _2bevy_core_pipeline_tonemapping__1tone_mapping(output_color, _1bevy_pbr_render__2mesh_view_bindings_view.color_grading);
    var output_rgb = output_color.rgb;
    output_rgb = _1bevy_render_maths_powsafe(output_rgb, 1.0 / 2.2);
    output_rgb += _2bevy_core_pipeline_tonemapping__2screen_space_dither(pbr_input.frag_coord.xy);
    output_rgb = _1bevy_render_maths_powsafe(output_rgb, 2.2);
    output_color = vec4(output_rgb, output_color.a);
    return output_color;
}

fn _1bevy_pbr_decal_clustered__1apply_decals(pbr_input: ptr<function, _1bevy_pbr_render__1pbr_types_PbrInput>) {
    let world_position = (*pbr_input).world_position.xyz;
    let world_normal = (*pbr_input).world_normal;
    let frag_coord = (*pbr_input).frag_coord.xy;
    var base_color = (*pbr_input).material.base_color;
    var emissive = (*pbr_input).material.emissive;
    var Nt = (*pbr_input).N;
    var metallic = (*pbr_input).material.metallic;
    var perceptual_roughness = (*pbr_input).material.perceptual_roughness;
    (*pbr_input).material.base_color = base_color;
    (*pbr_input).material.emissive = emissive;
    (*pbr_input).N = normalize(Nt);
    (*pbr_input).material.metallic = metallic;
    (*pbr_input).material.perceptual_roughness = perceptual_roughness;
}

@group(constants__2MATERIAL_BIND_GROUP) @binding(0)
var<uniform> _1bevy_pbr_render__1pbr_bindings_material: _1bevy_pbr_render__1pbr_types_StandardMaterial;

@group(constants__2MATERIAL_BIND_GROUP) @binding(1)
var _1bevy_pbr_render__1pbr_bindings__2base_color_texture: texture_2d<f32>;

@group(constants__2MATERIAL_BIND_GROUP) @binding(2)
var _1bevy_pbr_render__1pbr_bindings__2base_color_sampler: sampler;

@group(constants__2MATERIAL_BIND_GROUP) @binding(3)
var _1bevy_pbr_render__1pbr_bindings__1emissive_texture: texture_2d<f32>;

@group(constants__2MATERIAL_BIND_GROUP) @binding(4)
var _1bevy_pbr_render__1pbr_bindings__1emissive_sampler: sampler;

@group(constants__2MATERIAL_BIND_GROUP) @binding(5)
var _1bevy_pbr_render__1pbr_bindings__2metallic_roughness_texture: texture_2d<f32>;

@group(constants__2MATERIAL_BIND_GROUP) @binding(6)
var _1bevy_pbr_render__1pbr_bindings__2metallic_roughness_sampler: sampler;

@group(constants__2MATERIAL_BIND_GROUP) @binding(7)
var _1bevy_pbr_render__1pbr_bindings__1occlusion_texture: texture_2d<f32>;

@group(constants__2MATERIAL_BIND_GROUP) @binding(8)
var _1bevy_pbr_render__1pbr_bindings__1occlusion_sampler: sampler;

const _1bevy_pbr_render_shadows__1flip_z: vec3<f32> = vec3<f32>(1.0, 1.0, -1.0);

fn _1bevy_pbr_render_shadows__2fetch_point_shadow(light_id: u32, frag_position: vec4<f32>, surface_normal: vec3<f32>, frag_coord_xy: vec2<f32>) -> f32 {
    let light = &_1bevy_pbr_render__2mesh_view_bindings__1clustered_lights.data[light_id];
    let surface_to_light = (*light).position_radius.xyz - frag_position.xyz;
    let surface_to_light_abs = abs(surface_to_light);
    let distance_to_light = max(surface_to_light_abs.x, max(surface_to_light_abs.y, surface_to_light_abs.z));
    let normal_offset = (*light).shadow_normal_bias * distance_to_light * surface_normal.xyz;
    let depth_offset = (*light).shadow_depth_bias * normalize(surface_to_light.xyz);
    let offset_position = frag_position.xyz + normal_offset + depth_offset;
    let frag_ls = offset_position.xyz - (*light).position_radius.xyz;
    let abs_position_ls = abs(frag_ls);
    let major_axis_magnitude = max(abs_position_ls.x, max(abs_position_ls.y, abs_position_ls.z));
    let zw = -major_axis_magnitude * (*light).light_custom_data.xy + (*light).light_custom_data.zw;
    let depth = zw.x / zw.y;
    if ((*light).soft_shadow_size > 0.0) {
        return _1bevy_pbr_render__1shadow_sampling__3sample_shadow_cubemap_pcss(frag_ls * _1bevy_pbr_render_shadows__1flip_z, distance_to_light, depth, light_id, (*light).soft_shadow_size, frag_coord_xy);
    }
    return _1bevy_pbr_render__1shadow_sampling__2sample_shadow_cubemap(frag_ls * _1bevy_pbr_render_shadows__1flip_z, distance_to_light, depth, light_id, frag_coord_xy);
}

fn _1bevy_pbr_render_shadows__2fetch_spot_shadow(light_id: u32, frag_position: vec4<f32>, surface_normal: vec3<f32>, near_z: f32, frag_coord_xy: vec2<f32>) -> f32 {
    let light = &_1bevy_pbr_render__2mesh_view_bindings__1clustered_lights.data[light_id];
    let surface_to_light = (*light).position_radius.xyz - frag_position.xyz;
    var spot_dir = vec3<f32>((*light).light_custom_data.x, 0.0, (*light).light_custom_data.y);
    spot_dir.y = sqrt(max(0.0, 1.0 - spot_dir.x * spot_dir.x - spot_dir.z * spot_dir.z));
    if (((*light).flags & _1bevy_pbr_render__2mesh_view_types__6POINT_LIGHT_FLAGS_SPOT_LIGHT_Y_NEGATIVE) != 0u) {
        spot_dir.y = -spot_dir.y;
    }
    let fwd = -spot_dir;
    let distance_to_light = dot(fwd, surface_to_light);
    let offset_position = -surface_to_light + ((*light).shadow_depth_bias * normalize(surface_to_light)) + (surface_normal.xyz * (*light).shadow_normal_bias) * distance_to_light;
    let light_inv_rot = _1bevy_render_maths_orthonormalize(fwd);
    let projected_position = offset_position * light_inv_rot;
    let f_div_minus_z = 1.0 / ((*light).spot_light_tan_angle * -projected_position.z);
    let shadow_xy_ndc = projected_position.xy * f_div_minus_z;
    let shadow_uv = shadow_xy_ndc * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5, 0.5);
    let depth = near_z / -projected_position.z;
    let array_index = i32(light_id) + _1bevy_pbr_render__2mesh_view_bindings_lights.spot_light_shadowmap_offset;
    if ((*light).soft_shadow_size > 0.0) {
        return _1bevy_pbr_render__1shadow_sampling__3sample_shadow_map_pcss(shadow_uv, depth, array_index, frag_coord_xy, _1bevy_pbr_render__1shadow_sampling__3SPOT_SHADOW_TEXEL_SIZE, (*light).soft_shadow_size);
    }
    return _1bevy_pbr_render__1shadow_sampling__2sample_shadow_map(shadow_uv, depth, array_index, frag_coord_xy, _1bevy_pbr_render__1shadow_sampling__3SPOT_SHADOW_TEXEL_SIZE);
}

fn _1bevy_pbr_render_shadows__2get_cascade_index(light_id: u32, view_z: f32) -> u32 {
    let light = &_1bevy_pbr_render__2mesh_view_bindings_lights.directional_lights[light_id];
    for (var i: u32 = 0u; i < (*light).num_cascades; i = i + 1u) {
        if (-view_z < (*light).cascades[i].far_bound) {
            return i;
        }
    }
    return (*light).num_cascades;
}

fn _1bevy_pbr_render_shadows__4world_to_directional_light_local(light_id: u32, cascade_index: u32, offset_position: vec4<f32>) -> vec4<f32> {
    let light = &_1bevy_pbr_render__2mesh_view_bindings_lights.directional_lights[light_id];
    let cascade = &(*light).cascades[cascade_index];
    let offset_position_clip = (*cascade).clip_from_world * offset_position;
    if (offset_position_clip.w <= 0.0) {
        return vec4(0.0);
    }
    let offset_position_ndc = offset_position_clip.xyz / offset_position_clip.w;
    if (any(offset_position_ndc.xy < vec2<f32>(-1.0)) || offset_position_ndc.z < 0.0 || any(offset_position_ndc > vec3<f32>(1.0))) {
        return vec4(0.0);
    }
    let flip_correction = vec2<f32>(0.5, -0.5);
    let light_local = offset_position_ndc.xy * flip_correction + vec2<f32>(0.5, 0.5);
    let depth = offset_position_ndc.z;
    return vec4(light_local, depth, 1.0);
}

fn _1bevy_pbr_render_shadows__2sample_directional_cascade(light_id: u32, cascade_index: u32, frag_position: vec4<f32>, surface_normal: vec3<f32>, frag_coord_xy: vec2<f32>) -> f32 {
    let light = &_1bevy_pbr_render__2mesh_view_bindings_lights.directional_lights[light_id];
    let cascade = &(*light).cascades[cascade_index];
    let normal_offset = (*light).shadow_normal_bias * (*cascade).texel_size * surface_normal.xyz;
    let depth_offset = (*light).shadow_depth_bias * (*light).direction_to_light.xyz;
    let offset_position = vec4<f32>(frag_position.xyz + normal_offset + depth_offset, frag_position.w);
    let light_local = _1bevy_pbr_render_shadows__4world_to_directional_light_local(light_id, cascade_index, offset_position);
    if (light_local.w == 0.0) {
        return 1.0;
    }
    let array_index = i32((*light).depth_texture_base_index + cascade_index);
    let texel_size = (*cascade).texel_size;
    if ((*light).soft_shadow_size > 0.0) {
        return _1bevy_pbr_render__1shadow_sampling__3sample_shadow_map_pcss(light_local.xy, light_local.z, array_index, frag_coord_xy, texel_size, (*light).soft_shadow_size);
    }
    return _1bevy_pbr_render__1shadow_sampling__2sample_shadow_map(light_local.xy, light_local.z, array_index, frag_coord_xy, texel_size);
}

fn _1bevy_pbr_render_shadows__2fetch_directional_shadow(light_id: u32, frag_position: vec4<f32>, surface_normal: vec3<f32>, view_z: f32, frag_coord_xy: vec2<f32>) -> f32 {
    let light = &_1bevy_pbr_render__2mesh_view_bindings_lights.directional_lights[light_id];
    let cascade_index = _1bevy_pbr_render_shadows__2get_cascade_index(light_id, view_z);
    if (cascade_index >= (*light).num_cascades) {
        return 1.0;
    }
    var shadow = _1bevy_pbr_render_shadows__2sample_directional_cascade(light_id, cascade_index, frag_position, surface_normal, frag_coord_xy);
    let next_cascade_index = cascade_index + 1u;
    if (next_cascade_index < (*light).num_cascades) {
        let this_far_bound = (*light).cascades[cascade_index].far_bound;
        let next_near_bound = (1.0 - (*light).cascades_overlap_proportion) * this_far_bound;
        if (-view_z >= next_near_bound) {
            let next_shadow = _1bevy_pbr_render_shadows__2sample_directional_cascade(light_id, next_cascade_index, frag_position, surface_normal, frag_coord_xy);
            shadow = mix(shadow, next_shadow, (-view_z - next_near_bound) / (this_far_bound - next_near_bound));
        }
    }
    return shadow;
}

const _1bevy_pbr_render__1pbr_lighting__1LAYER_BASE: u32 = 0;

struct _1bevy_pbr_render__1pbr_lighting_LayerLightingInput {
    N: vec3<f32>,
    R: vec3<f32>,
    NdotV: f32,
    perceptual_roughness: f32,
    roughness: f32
}

struct _1bevy_pbr_render__1pbr_lighting_LightingInput {
    layers: array<_1bevy_pbr_render__1pbr_lighting_LayerLightingInput, 1>,
    P: vec3<f32>,
    V: vec3<f32>,
    diffuse_color: vec3<f32>,
    metallic: f32,
    F0_dielectric: vec3<f32>,
    F0_metallic: vec3<f32>,
    F_ab: vec2<f32>
}

struct _1bevy_pbr_render__1pbr_lighting_DerivedLightingInput {
    H: vec3<f32>,
    NdotL: f32,
    NdotH: f32,
    LdotH: f32
}

fn _1bevy_pbr_render__1pbr_lighting_getDistanceAttenuation(distanceSquare: f32, inverseRangeSquared: f32) -> f32 {
    return _1bevy_pbr_render__1pbr_lighting_getRangeFalloff(distanceSquare, inverseRangeSquared) * 1.0 / max(distanceSquare, 0.0001);
}

fn _1bevy_pbr_render__1pbr_lighting_getRangeFalloff(distanceSquare: f32, inverseRangeSquared: f32) -> f32 {
    let factor = distanceSquare * inverseRangeSquared;
    let smoothFactor = saturate(1.0 - factor * factor);
    return smoothFactor * smoothFactor;
}

fn _1bevy_pbr_render__1pbr_lighting__1D_GGX(roughness: f32, NdotH: f32) -> f32 {
    let oneMinusNdotHSquared = 1.0 - NdotH * NdotH;
    let a = NdotH * roughness;
    let k = roughness / (oneMinusNdotHSquared + a * a);
    let d = k * k * (1.0 / _1bevy_render_maths_PI);
    return d;
}

fn _1bevy_pbr_render__1pbr_lighting__1V_SmithGGXCorrelated(roughness: f32, NdotV: f32, NdotL: f32) -> f32 {
    let a2 = roughness * roughness;
    let lambdaV = NdotL * sqrt((NdotV - a2 * NdotV) * NdotV + a2);
    let lambdaL = NdotV * sqrt((NdotL - a2 * NdotL) * NdotL + a2);
    let v = 0.5 / (lambdaV + lambdaL);
    return v;
}

fn _1bevy_pbr_render__1pbr_lighting__2F_Schlick_vec(f0: vec3<f32>, f90: f32, VdotH: f32) -> vec3<f32> {
    return f0 + (f90 - f0) * pow(1.0 - VdotH, 5.0);
}

fn _1bevy_pbr_render__1pbr_lighting__1F_Schlick(f0: f32, f90: f32, VdotH: f32) -> f32 {
    return f0 + (f90 - f0) * pow(1.0 - VdotH, 5.0);
}

fn _1bevy_pbr_render__1pbr_lighting_fresnel(f0: vec3<f32>, LdotH: f32) -> vec3<f32> {
    let f90 = saturate(dot(f0, vec3<f32>(50.0 * 0.33)));
    return _1bevy_pbr_render__1pbr_lighting__2F_Schlick_vec(f0, f90, LdotH);
}

fn _1bevy_pbr_render__1pbr_lighting__1specular_multiscatter(D: f32, V: f32, F: vec3<f32>, F0: vec3<f32>, F_ab: vec2<f32>, specular_intensity: f32) -> vec3<f32> {
    var Fr = (specular_intensity * D * V) * F;
    Fr *= 1.0 + F0 * (1.0 / (F_ab.x + F_ab.y) - 1.0);
    return Fr;
}

fn _1bevy_pbr_render__1pbr_lighting__2derive_lighting_input(N: vec3<f32>, V: vec3<f32>, L: vec3<f32>) -> _1bevy_pbr_render__1pbr_lighting_DerivedLightingInput {
    var input: _1bevy_pbr_render__1pbr_lighting_DerivedLightingInput;
    var H: vec3<f32> = normalize(L + V);
    input.H = H;
    input.NdotL = saturate(dot(N, L));
    input.NdotH = saturate(dot(N, H));
    input.LdotH = saturate(dot(L, H));
    return input;
}

fn _1bevy_pbr_render__1pbr_lighting__6compute_specular_layer_values_for_point_light(input: ptr<function, _1bevy_pbr_render__1pbr_lighting_LightingInput>, layer: u32, V: vec3<f32>, light_to_frag: vec3<f32>, light_radius: f32, distance: f32) -> vec4<f32> {
    let R = (*input).layers[layer].R;
    let a = (*input).layers[layer].roughness;
    var LtFdotR = dot(light_to_frag, R);
    LtFdotR = max(0.0001, LtFdotR);
    let centerToRay = LtFdotR * R - light_to_frag;
    let closestPoint = light_to_frag + centerToRay * saturate(light_radius * inverseSqrt(dot(centerToRay, centerToRay)));
    let LspecLengthInverse = inverseSqrt(dot(closestPoint, closestPoint));
    let a_prime = saturate(a + light_radius / (2.0 * distance));
    let L: vec3<f32> = closestPoint * LspecLengthInverse;
    return vec4(L, a_prime);
}

fn _1bevy_pbr_render__1pbr_lighting_specular(input: ptr<function, _1bevy_pbr_render__1pbr_lighting_LightingInput>, derived_input: ptr<function, _1bevy_pbr_render__1pbr_lighting_DerivedLightingInput>, roughness: f32, specular_intensity: f32) -> vec3<f32> {
    let NdotV = (*input).layers[_1bevy_pbr_render__1pbr_lighting__1LAYER_BASE].NdotV;
    let F0 = mix((*input).F0_dielectric, (*input).F0_metallic, (*input).metallic);
    let NdotL = (*derived_input).NdotL;
    let NdotH = (*derived_input).NdotH;
    let LdotH = (*derived_input).LdotH;
    let D = _1bevy_pbr_render__1pbr_lighting__1D_GGX(roughness, NdotH);
    let V = _1bevy_pbr_render__1pbr_lighting__1V_SmithGGXCorrelated(roughness, NdotV, NdotL);
    let F = _1bevy_pbr_render__1pbr_lighting_fresnel(F0, LdotH);
    let Fr = _1bevy_pbr_render__1pbr_lighting__1specular_multiscatter(D, V, F, F0, (*input).F_ab, specular_intensity);
    return Fr;
}

fn _1bevy_pbr_render__1pbr_lighting__1Fd_Burley(input: ptr<function, _1bevy_pbr_render__1pbr_lighting_LightingInput>, derived_input: ptr<function, _1bevy_pbr_render__1pbr_lighting_DerivedLightingInput>) -> f32 {
    let roughness = (*input).layers[_1bevy_pbr_render__1pbr_lighting__1LAYER_BASE].roughness;
    let NdotV = (*input).layers[_1bevy_pbr_render__1pbr_lighting__1LAYER_BASE].NdotV;
    let NdotL = (*derived_input).NdotL;
    let LdotH = (*derived_input).LdotH;
    let f90 = 0.5 + 2.0 * roughness * LdotH * LdotH;
    let lightScatter = _1bevy_pbr_render__1pbr_lighting__1F_Schlick(1.0, f90, NdotL);
    let viewScatter = _1bevy_pbr_render__1pbr_lighting__1F_Schlick(1.0, f90, NdotV);
    return lightScatter * viewScatter * (1.0 / _1bevy_render_maths_PI);
}

fn _1bevy_pbr_render__1pbr_lighting__1F_AB(perceptual_roughness: f32, NdotV: f32) -> vec2<f32> {
    let c0 = vec4<f32>(-1.0, -0.0275, -0.572, 0.022);
    let c1 = vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let r = perceptual_roughness * c0 + c1;
    let a004 = min(r.x * r.x, exp2(-9.28 * NdotV)) * r.x + r.y;
    let f_ab_epsilon = 5e-5;
    return max(vec2<f32>(-1.04, 1.04) * a004 + r.zw, vec2<f32>(f_ab_epsilon));
}

fn _1bevy_pbr_render__1pbr_lighting_EnvBRDFApprox(F0: vec3<f32>, F_ab: vec2<f32>) -> vec3<f32> {
    return F0 * F_ab.x + F_ab.y;
}

fn _1bevy_pbr_render__1pbr_lighting_perceptualRoughnessToRoughness(perceptualRoughness: f32) -> f32 {
    let clampedPerceptualRoughness = clamp(perceptualRoughness, 0.089, 1.0);
    return clampedPerceptualRoughness * clampedPerceptualRoughness;
}

fn _1bevy_pbr_render__1pbr_lighting__2specular_fix_remap(a: f32) -> f32 {
    let inv_a_sq = (1.0 - a) * (1.0 - a);
    return 1.0 - inv_a_sq * inv_a_sq;
}

fn _1bevy_pbr_render__1pbr_lighting__1point_light(light_id: u32, input: ptr<function, _1bevy_pbr_render__1pbr_lighting_LightingInput>, enable_diffuse: bool, enable_texture: bool) -> vec3<f32> {
    let diffuse_color = (*input).diffuse_color;
    let P = (*input).P;
    let N = (*input).layers[_1bevy_pbr_render__1pbr_lighting__1LAYER_BASE].N;
    let V = (*input).V;
    let light = &_1bevy_pbr_render__2mesh_view_bindings__1clustered_lights.data[light_id];
    let light_to_frag = (*light).position_radius.xyz - P;
    let L = normalize(light_to_frag);
    let distance_square = dot(light_to_frag, light_to_frag);
    let distance = sqrt(distance_square);
    let rangeAttenuation = _1bevy_pbr_render__1pbr_lighting_getDistanceAttenuation(distance_square, (*light).color_inverse_square_range.w);
    let a = (*input).layers[_1bevy_pbr_render__1pbr_lighting__1LAYER_BASE].roughness;
    let specular_L_a_prime = _1bevy_pbr_render__1pbr_lighting__6compute_specular_layer_values_for_point_light(input, _1bevy_pbr_render__1pbr_lighting__1LAYER_BASE, V, light_to_frag, (*light).position_radius.w, distance);
    let L_spec = specular_L_a_prime.xyz;
    let a_prime = specular_L_a_prime.w;
    var specular_derived_input = _1bevy_pbr_render__1pbr_lighting__2derive_lighting_input(N, V, L_spec);
    let normalizationFactor = a / a_prime;
    let specular_intensity = normalizationFactor * normalizationFactor;
    let brdf_roughness = mix(a, a_prime, _1bevy_pbr_render__1pbr_lighting__2specular_fix_remap(a));
    var specular_light = _1bevy_pbr_render__1pbr_lighting_specular(input, &specular_derived_input, brdf_roughness, specular_intensity);
    let light_radius = (*light).position_radius.w;
    if light_radius > 0.0 {
        let solid_angle = light_radius * light_radius / (distance * distance);
        specular_light *= saturate(specular_derived_input.NdotL / max(specular_derived_input.NdotL + solid_angle, 0.0001));
    }
    var derived_input = _1bevy_pbr_render__1pbr_lighting__2derive_lighting_input(N, V, L);
    var diffuse = vec3(0.0);
    if (enable_diffuse) {
        diffuse = diffuse_color * _1bevy_pbr_render__1pbr_lighting__1Fd_Burley(input, &derived_input);
    }
    var color_times_NdotL: vec3<f32>;
    color_times_NdotL = diffuse * derived_input.NdotL + specular_light * specular_derived_input.NdotL;
    var texture_sample = 1f;
    return color_times_NdotL * (*light).color_inverse_square_range.rgb * rangeAttenuation * texture_sample;
}

fn _1bevy_pbr_render__1pbr_lighting__1spot_light(light_id: u32, input: ptr<function, _1bevy_pbr_render__1pbr_lighting_LightingInput>, enable_diffuse: bool) -> vec3<f32> {
    let point_light = _1bevy_pbr_render__1pbr_lighting__1point_light(light_id, input, enable_diffuse, false);
    let light = &_1bevy_pbr_render__2mesh_view_bindings__1clustered_lights.data[light_id];
    var spot_dir = vec3<f32>((*light).light_custom_data.x, 0.0, (*light).light_custom_data.y);
    spot_dir.y = sqrt(max(0.0, 1.0 - spot_dir.x * spot_dir.x - spot_dir.z * spot_dir.z));
    if ((*light).flags & _1bevy_pbr_render__2mesh_view_types__6POINT_LIGHT_FLAGS_SPOT_LIGHT_Y_NEGATIVE) != 0u {
        spot_dir.y = -spot_dir.y;
    }
    let light_to_frag = (*light).position_radius.xyz - (*input).P.xyz;
    let cd = dot(-spot_dir, normalize(light_to_frag));
    let attenuation = saturate(cd * (*light).light_custom_data.z + (*light).light_custom_data.w);
    let spot_attenuation = attenuation * attenuation;
    var texture_sample = 1f;
    return point_light * spot_attenuation * texture_sample;
}

fn _1bevy_pbr_render__1pbr_lighting__1directional_light(light_id: u32, input: ptr<function, _1bevy_pbr_render__1pbr_lighting_LightingInput>, enable_diffuse: bool) -> vec3<f32> {
    let diffuse_color = (*input).diffuse_color;
    let NdotV = (*input).layers[_1bevy_pbr_render__1pbr_lighting__1LAYER_BASE].NdotV;
    let N = (*input).layers[_1bevy_pbr_render__1pbr_lighting__1LAYER_BASE].N;
    let V = (*input).V;
    let roughness = (*input).layers[_1bevy_pbr_render__1pbr_lighting__1LAYER_BASE].roughness;
    let light = &_1bevy_pbr_render__2mesh_view_bindings_lights.directional_lights[light_id];
    let L = (*light).direction_to_light.xyz;
    var derived_input = _1bevy_pbr_render__1pbr_lighting__2derive_lighting_input(N, V, L);
    var diffuse = vec3(0.0);
    if (enable_diffuse) {
        diffuse = diffuse_color * _1bevy_pbr_render__1pbr_lighting__1Fd_Burley(input, &derived_input);
    }
    let specular_light = _1bevy_pbr_render__1pbr_lighting_specular(input, &derived_input, roughness, 1.0);
    var color: vec3<f32>;
    color = (diffuse + specular_light) * derived_input.NdotL;
    var texture_sample = 1f;
    color *= (*light).color.rgb * texture_sample;
    return color;
}

@group(0) @binding(0)
var<uniform> _1bevy_pbr_render__2mesh_view_bindings_view: _1bevy_render_view_View;

@group(0) @binding(1)
var<uniform> _1bevy_pbr_render__2mesh_view_bindings_lights: _1bevy_pbr_render__2mesh_view_types_Lights;

@group(0) @binding(2)
var _1bevy_pbr_render__2mesh_view_bindings__2point_shadow_textures: texture_depth_cube_array;

@group(0) @binding(3)
var _1bevy_pbr_render__2mesh_view_bindings__4point_shadow_textures_comparison_sampler: sampler_comparison;

@group(0) @binding(5)
var _1bevy_pbr_render__2mesh_view_bindings__2directional_shadow_textures: texture_depth_2d_array;

@group(0) @binding(6)
var _1bevy_pbr_render__2mesh_view_bindings__4directional_shadow_textures_comparison_sampler: sampler_comparison;

@group(0) @binding(8)
var<storage> _1bevy_pbr_render__2mesh_view_bindings__1clustered_lights: _1bevy_pbr_render__2mesh_view_types_ClusteredLights;

@group(0) @binding(9)
var<storage> _1bevy_pbr_render__2mesh_view_bindings__3clusterable_object_index_lists: _1bevy_pbr_render__2mesh_view_types_ClusterableObjectIndexLists;

@group(0) @binding(10)
var<storage> _1bevy_pbr_render__2mesh_view_bindings__3cluster_offsets_and_counts: _1bevy_pbr_render__2mesh_view_types_ClusterOffsetsAndCounts;

@group(0) @binding(11)
var<uniform> _1bevy_pbr_render__2mesh_view_bindings_globals: _1bevy_render_globals_Globals;

@group(0) @binding(13)
var<uniform> _1bevy_pbr_render__2mesh_view_bindings_fog: _1bevy_pbr_render__2mesh_view_types_Fog;

fn _1bevy_pbr_render__1pbr_ambient__1ambient_light(world_position: vec4<f32>, world_normal: vec3<f32>, V: vec3<f32>, NdotV: f32, diffuse_color: vec3<f32>, specular_color: vec3<f32>, perceptual_roughness: f32, occlusion: vec3<f32>) -> vec3<f32> {
    let diffuse_ambient = _1bevy_pbr_render__1pbr_lighting_EnvBRDFApprox(diffuse_color, _1bevy_pbr_render__1pbr_lighting__1F_AB(1.0, NdotV));
    let specular_ambient = _1bevy_pbr_render__1pbr_lighting_EnvBRDFApprox(specular_color, _1bevy_pbr_render__1pbr_lighting__1F_AB(perceptual_roughness, NdotV));
    let specular_occlusion = saturate(dot(specular_color, vec3(50.0 * 0.33)));
    return (diffuse_ambient + specular_ambient * specular_occlusion) * _1bevy_pbr_render__2mesh_view_bindings_lights.ambient_color.rgb * occlusion;
}

const _1bevy_render_maths_PI: f32 = 3.141592653589793;

fn _1bevy_render_maths_copysign(a: f32, b: f32) -> f32 {
    return bitcast<f32>((bitcast<u32>(a) & 2147483647) | (bitcast<u32>(b) & 2147483648));
}

fn _1bevy_render_maths_orthonormalize(z_basis: vec3<f32>) -> mat3x3<f32> {
    let sign = _1bevy_render_maths_copysign(1.0, z_basis.z);
    let a = -1.0 / (sign + z_basis.z);
    let b = z_basis.x * z_basis.y * a;
    let x_basis = vec3(1.0 + sign * z_basis.x * z_basis.x * a, sign * b, -sign * z_basis.x);
    let y_basis = vec3(b, sign + z_basis.y * z_basis.y * a, -z_basis.y);
    return mat3x3(x_basis, y_basis, z_basis);
}

fn _1bevy_render_maths_powsafe(color: vec3<f32>, power: f32) -> vec3<f32> {
    return pow(abs(color), vec3(power)) * sign(color);
}

fn _2bevy_core_pipeline_tonemapping__2sample_current_lut(p: vec3<f32>) -> vec3<f32> {
    return textureSampleLevel(_2bevy_core_pipeline_tonemapping__1lut_bindings__2dt_lut_texture, _2bevy_core_pipeline_tonemapping__1lut_bindings__2dt_lut_sampler, p, 0.0).rgb;
}

const _2bevy_core_pipeline_tonemapping__4TONY_MC_MAPFACE_LUT_DIMS: f32 = 48.0;

fn _2bevy_core_pipeline_tonemapping__4sample_tony_mc_mapface_lut(stimulus: vec3<f32>) -> vec3<f32> {
    var uv = (stimulus / (stimulus + 1.0)) * (f32(_2bevy_core_pipeline_tonemapping__4TONY_MC_MAPFACE_LUT_DIMS - 1.0) / f32(_2bevy_core_pipeline_tonemapping__4TONY_MC_MAPFACE_LUT_DIMS)) + 0.5 / f32(_2bevy_core_pipeline_tonemapping__4TONY_MC_MAPFACE_LUT_DIMS);
    return _2bevy_core_pipeline_tonemapping__2sample_current_lut(saturate(uv)).rgb;
}

fn _2bevy_core_pipeline_tonemapping_saturation(color: vec3<f32>, saturationAmount: f32) -> vec3<f32> {
    let luma = _2bevy_core_pipeline_tonemapping__1tonemapping_luminance(color);
    return mix(vec3(luma), color, vec3(saturationAmount));
}

fn _2bevy_core_pipeline_tonemapping__1tonemapping_luminance(v: vec3<f32>) -> f32 {
    return dot(v, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn _2bevy_core_pipeline_tonemapping__2screen_space_dither(frag_coord: vec2<f32>) -> vec3<f32> {
    var dither = vec3<f32>(dot(vec2<f32>(171.0, 231.0), frag_coord)).xxx;
    dither = fract(dither.rgb / vec3<f32>(103.0, 71.0, 97.0));
    return (dither - 0.5) / 255.0;
}

fn _2bevy_core_pipeline_tonemapping__1tone_mapping(in: vec4<f32>, in_color_grading: _1bevy_render_view_ColorGrading) -> vec4<f32> {
    var color = max(in.rgb, vec3(0.0));
    var color_grading = in_color_grading;
    color = color * _1bevy_render_maths_powsafe(vec3(2.0), color_grading.exposure);
    color = _2bevy_core_pipeline_tonemapping__4sample_tony_mc_mapface_lut(color);
    color = _2bevy_core_pipeline_tonemapping_saturation(color, color_grading.post_saturation);
    return vec4(color, in.a);
}

fn _1bevy_pbr_render__1view_transformations__3position_world_to_view(world_pos: vec3<f32>) -> vec3<f32> {
    let view_pos = _1bevy_pbr_render__2mesh_view_bindings_view.view_from_world * vec4(world_pos, 1.0);
    return view_pos.xyz;
}

fn _1bevy_pbr_render_fog__3scattering_adjusted_fog_color(fog_params: _1bevy_pbr_render__2mesh_view_types_Fog, scattering: vec3<f32>) -> vec4<f32> {
    if (fog_params.directional_light_color.a > 0.0) {
        return vec4<f32>(fog_params.base_color.rgb + scattering * fog_params.directional_light_color.rgb * fog_params.directional_light_color.a, fog_params.base_color.a);
    }
    else {
        return fog_params.base_color;
    }
}

fn _1bevy_pbr_render_fog__1linear_fog(fog_params: _1bevy_pbr_render__2mesh_view_types_Fog, input_color: vec4<f32>, distance: f32, scattering: vec3<f32>) -> vec4<f32> {
    var fog_color = _1bevy_pbr_render_fog__3scattering_adjusted_fog_color(fog_params, scattering);
    let start = fog_params.be.x;
    let end = fog_params.be.y;
    fog_color.a *= 1.0 - clamp((end - distance) / (end - start), 0.0, 1.0);
    return vec4<f32>(mix(input_color.rgb, fog_color.rgb, fog_color.a), input_color.a);
}

fn _1bevy_pbr_render_fog__1exponential_fog(fog_params: _1bevy_pbr_render__2mesh_view_types_Fog, input_color: vec4<f32>, distance: f32, scattering: vec3<f32>) -> vec4<f32> {
    var fog_color = _1bevy_pbr_render_fog__3scattering_adjusted_fog_color(fog_params, scattering);
    let density = fog_params.be.x;
    fog_color.a *= 1.0 - 1.0 / exp(distance * density);
    return vec4<f32>(mix(input_color.rgb, fog_color.rgb, fog_color.a), input_color.a);
}

fn _1bevy_pbr_render_fog__2exponential_squared_fog(fog_params: _1bevy_pbr_render__2mesh_view_types_Fog, input_color: vec4<f32>, distance: f32, scattering: vec3<f32>) -> vec4<f32> {
    var fog_color = _1bevy_pbr_render_fog__3scattering_adjusted_fog_color(fog_params, scattering);
    let distance_times_density = distance * fog_params.be.x;
    fog_color.a *= 1.0 - 1.0 / exp(distance_times_density * distance_times_density);
    return vec4<f32>(mix(input_color.rgb, fog_color.rgb, fog_color.a), input_color.a);
}

fn _1bevy_pbr_render_fog__1atmospheric_fog(fog_params: _1bevy_pbr_render__2mesh_view_types_Fog, input_color: vec4<f32>, distance: f32, scattering: vec3<f32>) -> vec4<f32> {
    var fog_color = _1bevy_pbr_render_fog__3scattering_adjusted_fog_color(fog_params, scattering);
    let extinction_factor = 1.0 - 1.0 / exp(distance * fog_params.be);
    let inscattering_factor = 1.0 - 1.0 / exp(distance * fog_params.bi);
    return vec4<f32>(input_color.rgb * (1.0 - extinction_factor * fog_color.a) + fog_color.rgb * inscattering_factor * fog_color.a, input_color.a);
}

struct _1bevy_pbr_render__1clustered_forward_ClusterableObjectIndexRanges {
    first_point_light_index_offset: u32,
    first_spot_light_index_offset: u32,
    first_rect_light_index_offset: u32,
    first_reflection_probe_index_offset: u32,
    first_irradiance_volume_index_offset: u32,
    first_decal_offset: u32,
    last_clusterable_object_index_offset: u32
}

fn _1bevy_pbr_render__1clustered_forward__4view_z_to_z_slice(cluster_factors: vec2<f32>, z_slices: u32, view_z: f32, is_orthographic: bool) -> u32 {
    var z_slice: u32 = 0u;
    if is_orthographic {
        z_slice = u32(floor((view_z - cluster_factors.x) * cluster_factors.y));
    }
    else {
        z_slice = u32(log(-view_z) * cluster_factors.x - cluster_factors.y + 1.0);
    }
    return min(z_slice, z_slices - 1u);
}

fn _1bevy_pbr_render__1clustered_forward__3view_fragment_cluster_index(frag_coord: vec2<f32>, view_z: f32, is_orthographic: bool) -> u32 {
    let xy = vec2<u32>(floor((frag_coord - _1bevy_pbr_render__2mesh_view_bindings_view.viewport.xy) * _1bevy_pbr_render__2mesh_view_bindings_lights.cluster_factors.xy));
    let z_slice = _1bevy_pbr_render__1clustered_forward__4view_z_to_z_slice(_1bevy_pbr_render__2mesh_view_bindings_lights.cluster_factors.zw, _1bevy_pbr_render__2mesh_view_bindings_lights.cluster_dimensions.z, view_z, is_orthographic);
    return _1bevy_pbr_render__1clustered_forward__2fragment_cluster_index(vec3(xy, z_slice), _1bevy_pbr_render__2mesh_view_bindings_lights.cluster_dimensions);
}

fn _1bevy_pbr_render__1clustered_forward__2fragment_cluster_index(p: vec3<u32>, cluster_dimensions: vec4<u32>) -> u32 {
    return min((p.y * cluster_dimensions.x + p.x) * cluster_dimensions.z + p.z, cluster_dimensions.w - 1u);
}

fn _1bevy_pbr_render__1clustered_forward__4unpack_clusterable_object_index_ranges(cluster_index: u32) -> _1bevy_pbr_render__1clustered_forward_ClusterableObjectIndexRanges {
    let offset_and_counts_a = _1bevy_pbr_render__2mesh_view_bindings__3cluster_offsets_and_counts.data[cluster_index][0];
    let offset_and_counts_b = _1bevy_pbr_render__2mesh_view_bindings__3cluster_offsets_and_counts.data[cluster_index][1];
    let point_light_offset = offset_and_counts_a.x;
    let spot_light_offset = point_light_offset + offset_and_counts_a.y;
    let rect_light_offset = spot_light_offset + offset_and_counts_a.z;
    let reflection_probe_offset = rect_light_offset + offset_and_counts_a.w;
    let irradiance_volume_offset = reflection_probe_offset + offset_and_counts_b.x;
    let decal_offset = irradiance_volume_offset + offset_and_counts_b.y;
    let last_clusterable_offset = decal_offset + offset_and_counts_b.z;
    return _1bevy_pbr_render__1clustered_forward_ClusterableObjectIndexRanges(point_light_offset, spot_light_offset, rect_light_offset, reflection_probe_offset, irradiance_volume_offset, decal_offset, last_clusterable_offset);
}

fn _1bevy_pbr_render__1clustered_forward__3get_clusterable_object_id(index: u32) -> u32 {
    return _1bevy_pbr_render__2mesh_view_bindings__3clusterable_object_index_lists.data[index];
}

fn _1bevy_pbr_render__1clustered_forward__2cluster_debug_visualization(input_color: vec4<f32>, view_z: f32, is_orthographic: bool, clusterable_object_index_ranges: _1bevy_pbr_render__1clustered_forward_ClusterableObjectIndexRanges, cluster_index: u32) -> vec4<f32> {
    var output_color = input_color;
    return output_color;
}

@group(2) @binding(0)
var<storage> _1bevy_pbr_render__1mesh_bindings_mesh: array<_1bevy_pbr_render__1mesh_types_Mesh>;

struct _1bevy_pbr_render__1mesh_types_Mesh {
    world_from_local: mat3x4<f32>,
    previous_world_from_local: mat3x4<f32>,
    local_from_world_transpose_a: mat2x4<f32>,
    local_from_world_transpose_b: f32,
    flags: u32,
    lightmap_uv_rect: vec2<u32>,
    first_vertex_index: u32,
    current_skin_index: u32,
    material_and_lightmap_bind_group_slot: u32,
    tag: u32,
    morph_descriptor_index: u32,
    metadata_index: u32
}

const _1bevy_pbr_render__1mesh_types__4MESH_FLAGS_SHADOW_RECEIVER_BIT: u32 = 1u << 29u;

const _1bevy_pbr_render__1mesh_types__6MESH_FLAGS_SIGN_DETERMINANT_MODEL_3X3_BIT: u32 = 1u << 31u;

struct _1bevy_pbr_render__2mesh_view_types_ClusteredLight {
    light_custom_data: vec4<f32>,
    color_inverse_square_range: vec4<f32>,
    position_radius: vec4<f32>,
    flags: u32,
    shadow_depth_bias: f32,
    shadow_normal_bias: f32,
    spot_light_tan_angle: f32,
    soft_shadow_size: f32,
    shadow_map_near_z: f32,
    decal_index: u32,
    range: f32
}

const _1bevy_pbr_render__2mesh_view_types__5POINT_LIGHT_FLAGS_SHADOWS_ENABLED_BIT: u32 = 1u << 0u;

const _1bevy_pbr_render__2mesh_view_types__6POINT_LIGHT_FLAGS_SPOT_LIGHT_Y_NEGATIVE: u32 = 1u << 1u;

struct _1bevy_pbr_render__2mesh_view_types_DirectionalCascade {
    clip_from_world: mat4x4<f32>,
    texel_size: f32,
    far_bound: f32
}

struct _1bevy_pbr_render__2mesh_view_types_DirectionalLight {
    cascades: array<_1bevy_pbr_render__2mesh_view_types_DirectionalCascade, constants__3MAX_CASCADES_PER_LIGHT>,
    color: vec4<f32>,
    direction_to_light: vec3<f32>,
    flags: u32,
    soft_shadow_size: f32,
    shadow_depth_bias: f32,
    shadow_normal_bias: f32,
    num_cascades: u32,
    cascades_overlap_proportion: f32,
    depth_texture_base_index: u32,
    decal_index: u32,
    sun_disk_angular_size: f32,
    sun_disk_intensity: f32
}

const _1bevy_pbr_render__2mesh_view_types__5DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT: u32 = 1u << 0u;

struct _1bevy_pbr_render__2mesh_view_types_RectLight {
    color: vec4<f32>,
    position: vec3<f32>,
    width: f32,
    right: vec3<f32>,
    height: f32,
    up: vec3<f32>,
    range: f32
}

struct _1bevy_pbr_render__2mesh_view_types_Lights {
    directional_lights: array<_1bevy_pbr_render__2mesh_view_types_DirectionalLight, u32(constants__2MAX_DIRECTIONAL_LIGHTS)>,
    ambient_color: vec4<f32>,
    cluster_dimensions: vec4<u32>,
    cluster_factors: vec4<f32>,
    n_directional_lights: u32,
    spot_light_shadowmap_offset: i32,
    ambient_light_flags: u32,
    n_rect_lights: u32,
    rect_lights: array<_1bevy_pbr_render__2mesh_view_types_RectLight, u32(constants__2MAX_RECT_LIGHTS)>
}

struct _1bevy_pbr_render__2mesh_view_types_Fog {
    base_color: vec4<f32>,
    directional_light_color: vec4<f32>,
    be: vec3<f32>,
    directional_light_exponent: f32,
    bi: vec3<f32>,
    mode: u32
}

const _1bevy_pbr_render__2mesh_view_types__2FOG_MODE_LINEAR: u32 = 1u;

const _1bevy_pbr_render__2mesh_view_types__2FOG_MODE_EXPONENTIAL: u32 = 2u;

const _1bevy_pbr_render__2mesh_view_types__3FOG_MODE_EXPONENTIAL_SQUARED: u32 = 3u;

const _1bevy_pbr_render__2mesh_view_types__2FOG_MODE_ATMOSPHERIC: u32 = 4u;

struct _1bevy_pbr_render__2mesh_view_types_ClusteredLights {
    data: array<_1bevy_pbr_render__2mesh_view_types_ClusteredLight>
}

struct _1bevy_pbr_render__2mesh_view_types_ClusterableObjectIndexLists {
    data: array<u32>
}

struct _1bevy_pbr_render__2mesh_view_types_ClusterOffsetsAndCounts {
    data: array<array<vec4<u32>, 2>>
}

struct _1bevy_render_view_ColorGrading {
    balance: mat3x3<f32>,
    saturation: vec3<f32>,
    contrast: vec3<f32>,
    gamma: vec3<f32>,
    gain: vec3<f32>,
    lift: vec3<f32>,
    midtone_range: vec2<f32>,
    exposure: f32,
    hue: f32,
    post_saturation: f32
}

struct _1bevy_render_view_View {
    clip_from_world: mat4x4<f32>,
    unjittered_clip_from_world: mat4x4<f32>,
    world_from_clip: mat4x4<f32>,
    world_from_view: mat4x4<f32>,
    view_from_world: mat4x4<f32>,
    clip_from_view: mat4x4<f32>,
    view_from_clip: mat4x4<f32>,
    world_position: vec3<f32>,
    exposure: f32,
    viewport: vec4<f32>,
    main_pass_viewport: vec4<f32>,
    frustum: array<vec4<f32>, 6>,
    lod_view_world_position: vec3<f32>,
    color_grading: _1bevy_render_view_ColorGrading,
    mip_bias: f32,
    frame_count: u32
}

fn _1bevy_pbr_render__1shadow_sampling__3sample_shadow_map_hardware(light_local: vec2<f32>, depth: f32, array_index: i32) -> f32 {
    return textureSampleCompareLevel(_1bevy_pbr_render__2mesh_view_bindings__2directional_shadow_textures, _1bevy_pbr_render__2mesh_view_bindings__4directional_shadow_textures_comparison_sampler, light_local, array_index, depth);
}

fn _1bevy_pbr_render__1shadow_sampling__6search_for_blockers_in_shadow_map_hardware(light_local: vec2<f32>, depth: f32, array_index: i32) -> vec2<f32> {
    return vec2(0.0);
}

const _1bevy_pbr_render__1shadow_sampling__3SPOT_SHADOW_TEXEL_SIZE: f32 = 0.0134277345;

const _1bevy_pbr_render__1shadow_sampling__2POINT_SHADOW_SCALE: f32 = 0.003;

const _1bevy_pbr_render__1shadow_sampling__4POINT_SHADOW_TEMPORAL_OFFSET_SCALE: f32 = 0.5;

const _1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS: array<vec2<f32>, 8> = array(vec2(0.125, -0.375), vec2(-0.125, 0.375), vec2(0.625, 0.125), vec2(-0.375, -0.625), vec2(-0.625, 0.625), vec2(-0.875, -0.125), vec2(0.375, 0.875), vec2(0.875, -0.875));

const _1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_COEFFS: array<f32, 8> = array(0.157112, 0.157112, 0.138651, 0.130251, 0.114946, 0.114946, 0.107982, 0.079001);

fn _1bevy_pbr_render__1shadow_sampling__4sample_shadow_map_castano_thirteen(light_local: vec2<f32>, depth: f32, array_index: i32) -> f32 {
    let shadow_map_size = vec2<f32>(textureDimensions(_1bevy_pbr_render__2mesh_view_bindings__2directional_shadow_textures));
    let inv_shadow_map_size = 1.0 / shadow_map_size;
    let uv = light_local * shadow_map_size;
    var base_uv = floor(uv + 0.5);
    let s = (uv.x + 0.5 - base_uv.x);
    let t = (uv.y + 0.5 - base_uv.y);
    base_uv -= 0.5;
    base_uv *= inv_shadow_map_size;
    let uw0 = (4.0 - 3.0 * s);
    let uw1 = 7.0;
    let uw2 = (1.0 + 3.0 * s);
    let u0 = (3.0 - 2.0 * s) / uw0 - 2.0;
    let u1 = (3.0 + s) / uw1;
    let u2 = s / uw2 + 2.0;
    let vw0 = (4.0 - 3.0 * t);
    let vw1 = 7.0;
    let vw2 = (1.0 + 3.0 * t);
    let v0 = (3.0 - 2.0 * t) / vw0 - 2.0;
    let v1 = (3.0 + t) / vw1;
    let v2 = t / vw2 + 2.0;
    var sum = 0.0;
    sum += uw0 * vw0 * _1bevy_pbr_render__1shadow_sampling__3sample_shadow_map_hardware(base_uv + (vec2(u0, v0) * inv_shadow_map_size), depth, array_index);
    sum += uw1 * vw0 * _1bevy_pbr_render__1shadow_sampling__3sample_shadow_map_hardware(base_uv + (vec2(u1, v0) * inv_shadow_map_size), depth, array_index);
    sum += uw2 * vw0 * _1bevy_pbr_render__1shadow_sampling__3sample_shadow_map_hardware(base_uv + (vec2(u2, v0) * inv_shadow_map_size), depth, array_index);
    sum += uw0 * vw1 * _1bevy_pbr_render__1shadow_sampling__3sample_shadow_map_hardware(base_uv + (vec2(u0, v1) * inv_shadow_map_size), depth, array_index);
    sum += uw1 * vw1 * _1bevy_pbr_render__1shadow_sampling__3sample_shadow_map_hardware(base_uv + (vec2(u1, v1) * inv_shadow_map_size), depth, array_index);
    sum += uw2 * vw1 * _1bevy_pbr_render__1shadow_sampling__3sample_shadow_map_hardware(base_uv + (vec2(u2, v1) * inv_shadow_map_size), depth, array_index);
    sum += uw0 * vw2 * _1bevy_pbr_render__1shadow_sampling__3sample_shadow_map_hardware(base_uv + (vec2(u0, v2) * inv_shadow_map_size), depth, array_index);
    sum += uw1 * vw2 * _1bevy_pbr_render__1shadow_sampling__3sample_shadow_map_hardware(base_uv + (vec2(u1, v2) * inv_shadow_map_size), depth, array_index);
    sum += uw2 * vw2 * _1bevy_pbr_render__1shadow_sampling__3sample_shadow_map_hardware(base_uv + (vec2(u2, v2) * inv_shadow_map_size), depth, array_index);
    return sum * (1.0 / 144.0);
}

fn _1bevy_pbr_render__1shadow_sampling_map(min1: f32, max1: f32, min2: f32, max2: f32, value: f32) -> f32 {
    return min2 + (value - min1) * (max2 - min2) / (max1 - min1);
}

fn _1bevy_pbr_render__1shadow_sampling__2random_rotation_matrix(scale: vec2<f32>, temporal: bool) -> mat2x2<f32> {
    let random_angle = 2.0 * _1bevy_render_maths_PI * _1bevy_pbr_render_utils__2interleaved_gradient_noise(scale, select(1u, _1bevy_pbr_render__2mesh_view_bindings_globals.frame_count, temporal));
    let m = vec2(sin(random_angle), cos(random_angle));
    return mat2x2(m.y, -m.x, m.x, m.y);
}

fn _1bevy_pbr_render__1shadow_sampling__5calculate_uv_offset_scale_jimenez_fourteen(texel_size: f32, blur_size: f32) -> vec2<f32> {
    let shadow_map_size = vec2<f32>(textureDimensions(_1bevy_pbr_render__2mesh_view_bindings__2directional_shadow_textures));
    let f = _1bevy_pbr_render__1shadow_sampling_map(0.00390625, 0.022949219, 0.015, 0.035, texel_size);
    return f * blur_size / (texel_size * shadow_map_size);
}

fn _1bevy_pbr_render__1shadow_sampling__4sample_shadow_map_jimenez_fourteen(light_local: vec2<f32>, depth: f32, array_index: i32, frag_coord_xy: vec2<f32>, texel_size: f32, blur_size: f32, temporal: bool) -> f32 {
    let rotation_matrix = _1bevy_pbr_render__1shadow_sampling__2random_rotation_matrix(frag_coord_xy, temporal);
    let uv_offset_scale = _1bevy_pbr_render__1shadow_sampling__5calculate_uv_offset_scale_jimenez_fourteen(texel_size, blur_size);
    let sample_offset0 = (rotation_matrix * _1bevy_pbr_render_utils__3SPIRAL_OFFSET_0_) * uv_offset_scale;
    let sample_offset1 = (rotation_matrix * _1bevy_pbr_render_utils__3SPIRAL_OFFSET_1_) * uv_offset_scale;
    let sample_offset2 = (rotation_matrix * _1bevy_pbr_render_utils__3SPIRAL_OFFSET_2_) * uv_offset_scale;
    let sample_offset3 = (rotation_matrix * _1bevy_pbr_render_utils__3SPIRAL_OFFSET_3_) * uv_offset_scale;
    let sample_offset4 = (rotation_matrix * _1bevy_pbr_render_utils__3SPIRAL_OFFSET_4_) * uv_offset_scale;
    let sample_offset5 = (rotation_matrix * _1bevy_pbr_render_utils__3SPIRAL_OFFSET_5_) * uv_offset_scale;
    let sample_offset6 = (rotation_matrix * _1bevy_pbr_render_utils__3SPIRAL_OFFSET_6_) * uv_offset_scale;
    let sample_offset7 = (rotation_matrix * _1bevy_pbr_render_utils__3SPIRAL_OFFSET_7_) * uv_offset_scale;
    var sum = 0.0;
    sum += _1bevy_pbr_render__1shadow_sampling__3sample_shadow_map_hardware(light_local + sample_offset0, depth, array_index);
    sum += _1bevy_pbr_render__1shadow_sampling__3sample_shadow_map_hardware(light_local + sample_offset1, depth, array_index);
    sum += _1bevy_pbr_render__1shadow_sampling__3sample_shadow_map_hardware(light_local + sample_offset2, depth, array_index);
    sum += _1bevy_pbr_render__1shadow_sampling__3sample_shadow_map_hardware(light_local + sample_offset3, depth, array_index);
    sum += _1bevy_pbr_render__1shadow_sampling__3sample_shadow_map_hardware(light_local + sample_offset4, depth, array_index);
    sum += _1bevy_pbr_render__1shadow_sampling__3sample_shadow_map_hardware(light_local + sample_offset5, depth, array_index);
    sum += _1bevy_pbr_render__1shadow_sampling__3sample_shadow_map_hardware(light_local + sample_offset6, depth, array_index);
    sum += _1bevy_pbr_render__1shadow_sampling__3sample_shadow_map_hardware(light_local + sample_offset7, depth, array_index);
    return sum / 8.0;
}

fn _1bevy_pbr_render__1shadow_sampling__5search_for_blockers_in_shadow_map(light_local: vec2<f32>, depth: f32, array_index: i32, texel_size: f32, search_size: f32) -> f32 {
    let shadow_map_size = vec2<f32>(textureDimensions(_1bevy_pbr_render__2mesh_view_bindings__2directional_shadow_textures));
    let uv_offset_scale = search_size / (texel_size * shadow_map_size);
    let offset0 = _1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[0] * uv_offset_scale;
    let offset1 = _1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[1] * uv_offset_scale;
    let offset2 = _1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[2] * uv_offset_scale;
    let offset3 = _1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[3] * uv_offset_scale;
    let offset4 = _1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[4] * uv_offset_scale;
    let offset5 = _1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[5] * uv_offset_scale;
    let offset6 = _1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[6] * uv_offset_scale;
    let offset7 = _1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[7] * uv_offset_scale;
    var sum = vec2(0.0);
    sum += _1bevy_pbr_render__1shadow_sampling__6search_for_blockers_in_shadow_map_hardware(light_local + offset0, depth, array_index);
    sum += _1bevy_pbr_render__1shadow_sampling__6search_for_blockers_in_shadow_map_hardware(light_local + offset1, depth, array_index);
    sum += _1bevy_pbr_render__1shadow_sampling__6search_for_blockers_in_shadow_map_hardware(light_local + offset2, depth, array_index);
    sum += _1bevy_pbr_render__1shadow_sampling__6search_for_blockers_in_shadow_map_hardware(light_local + offset3, depth, array_index);
    sum += _1bevy_pbr_render__1shadow_sampling__6search_for_blockers_in_shadow_map_hardware(light_local + offset4, depth, array_index);
    sum += _1bevy_pbr_render__1shadow_sampling__6search_for_blockers_in_shadow_map_hardware(light_local + offset5, depth, array_index);
    sum += _1bevy_pbr_render__1shadow_sampling__6search_for_blockers_in_shadow_map_hardware(light_local + offset6, depth, array_index);
    sum += _1bevy_pbr_render__1shadow_sampling__6search_for_blockers_in_shadow_map_hardware(light_local + offset7, depth, array_index);
    if (sum.y == 0.0) {
        return 0.0;
    }
    return sum.x / sum.y;
}

fn _1bevy_pbr_render__1shadow_sampling__2sample_shadow_map(light_local: vec2<f32>, depth: f32, array_index: i32, frag_coord_xy: vec2<f32>, texel_size: f32) -> f32 {
    return _1bevy_pbr_render__1shadow_sampling__4sample_shadow_map_castano_thirteen(light_local, depth, array_index);
}

fn _1bevy_pbr_render__1shadow_sampling__3sample_shadow_map_pcss(light_local: vec2<f32>, depth: f32, array_index: i32, frag_coord_xy: vec2<f32>, texel_size: f32, light_size: f32) -> f32 {
    let z_blocker = _1bevy_pbr_render__1shadow_sampling__5search_for_blockers_in_shadow_map(light_local, depth, array_index, texel_size, light_size);
    let blur_size = max((z_blocker - depth) * light_size / depth, 0.5);
    return _1bevy_pbr_render__1shadow_sampling__4sample_shadow_map_jimenez_fourteen(light_local, depth, array_index, frag_coord_xy, texel_size, blur_size, false);
}

fn _1bevy_pbr_render__1shadow_sampling__3sample_shadow_cubemap_hardware(light_local: vec3<f32>, depth: f32, light_id: u32) -> f32 {
    return textureSampleCompareLevel(_1bevy_pbr_render__2mesh_view_bindings__2point_shadow_textures, _1bevy_pbr_render__2mesh_view_bindings__4point_shadow_textures_comparison_sampler, light_local, i32(light_id), depth);
}

fn _1bevy_pbr_render__1shadow_sampling__6search_for_blockers_in_shadow_cubemap_hardware(light_local: vec3<f32>, depth: f32, light_id: u32) -> vec2<f32> {
    return vec2(0.0);
}

fn _1bevy_pbr_render__1shadow_sampling__4sample_shadow_cubemap_at_offset(position: vec2<f32>, coeff: f32, x_basis: vec3<f32>, y_basis: vec3<f32>, light_local: vec3<f32>, depth: f32, light_id: u32) -> f32 {
    return _1bevy_pbr_render__1shadow_sampling__3sample_shadow_cubemap_hardware(light_local + position.x * x_basis + position.y * y_basis, depth, light_id) * coeff;
}

fn _1bevy_pbr_render__1shadow_sampling__7search_for_blockers_in_shadow_cubemap_at_offset(position: vec2<f32>, x_basis: vec3<f32>, y_basis: vec3<f32>, light_local: vec3<f32>, depth: f32, light_id: u32) -> vec2<f32> {
    return _1bevy_pbr_render__1shadow_sampling__6search_for_blockers_in_shadow_cubemap_hardware(light_local + position.x * x_basis + position.y * y_basis, depth, light_id);
}

fn _1bevy_pbr_render__1shadow_sampling__3sample_shadow_cubemap_gaussian(light_local: vec3<f32>, depth: f32, scale: f32, distance_to_light: f32, light_id: u32) -> f32 {
    let basis = _1bevy_render_maths_orthonormalize(normalize(light_local)) * scale * distance_to_light;
    var sum: f32 = 0.0;
    sum += _1bevy_pbr_render__1shadow_sampling__4sample_shadow_cubemap_at_offset(_1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[0], _1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_COEFFS[0], basis[0], basis[1], light_local, depth, light_id);
    sum += _1bevy_pbr_render__1shadow_sampling__4sample_shadow_cubemap_at_offset(_1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[1], _1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_COEFFS[1], basis[0], basis[1], light_local, depth, light_id);
    sum += _1bevy_pbr_render__1shadow_sampling__4sample_shadow_cubemap_at_offset(_1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[2], _1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_COEFFS[2], basis[0], basis[1], light_local, depth, light_id);
    sum += _1bevy_pbr_render__1shadow_sampling__4sample_shadow_cubemap_at_offset(_1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[3], _1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_COEFFS[3], basis[0], basis[1], light_local, depth, light_id);
    sum += _1bevy_pbr_render__1shadow_sampling__4sample_shadow_cubemap_at_offset(_1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[4], _1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_COEFFS[4], basis[0], basis[1], light_local, depth, light_id);
    sum += _1bevy_pbr_render__1shadow_sampling__4sample_shadow_cubemap_at_offset(_1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[5], _1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_COEFFS[5], basis[0], basis[1], light_local, depth, light_id);
    sum += _1bevy_pbr_render__1shadow_sampling__4sample_shadow_cubemap_at_offset(_1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[6], _1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_COEFFS[6], basis[0], basis[1], light_local, depth, light_id);
    sum += _1bevy_pbr_render__1shadow_sampling__4sample_shadow_cubemap_at_offset(_1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[7], _1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_COEFFS[7], basis[0], basis[1], light_local, depth, light_id);
    return sum;
}

fn _1bevy_pbr_render__1shadow_sampling__3sample_shadow_cubemap_jittered(light_local: vec3<f32>, depth: f32, frag_coord_xy: vec2<f32>, scale: f32, distance_to_light: f32, light_id: u32, temporal: bool) -> f32 {
    let rotation_matrix = _1bevy_pbr_render__1shadow_sampling__2random_rotation_matrix(frag_coord_xy, temporal);
    let sample_offset0 = rotation_matrix * _1bevy_pbr_render_utils__3SPIRAL_OFFSET_0_ * _1bevy_pbr_render__1shadow_sampling__4POINT_SHADOW_TEMPORAL_OFFSET_SCALE;
    let sample_offset1 = rotation_matrix * _1bevy_pbr_render_utils__3SPIRAL_OFFSET_1_ * _1bevy_pbr_render__1shadow_sampling__4POINT_SHADOW_TEMPORAL_OFFSET_SCALE;
    let sample_offset2 = rotation_matrix * _1bevy_pbr_render_utils__3SPIRAL_OFFSET_2_ * _1bevy_pbr_render__1shadow_sampling__4POINT_SHADOW_TEMPORAL_OFFSET_SCALE;
    let sample_offset3 = rotation_matrix * _1bevy_pbr_render_utils__3SPIRAL_OFFSET_3_ * _1bevy_pbr_render__1shadow_sampling__4POINT_SHADOW_TEMPORAL_OFFSET_SCALE;
    let sample_offset4 = rotation_matrix * _1bevy_pbr_render_utils__3SPIRAL_OFFSET_4_ * _1bevy_pbr_render__1shadow_sampling__4POINT_SHADOW_TEMPORAL_OFFSET_SCALE;
    let sample_offset5 = rotation_matrix * _1bevy_pbr_render_utils__3SPIRAL_OFFSET_5_ * _1bevy_pbr_render__1shadow_sampling__4POINT_SHADOW_TEMPORAL_OFFSET_SCALE;
    let sample_offset6 = rotation_matrix * _1bevy_pbr_render_utils__3SPIRAL_OFFSET_6_ * _1bevy_pbr_render__1shadow_sampling__4POINT_SHADOW_TEMPORAL_OFFSET_SCALE;
    let sample_offset7 = rotation_matrix * _1bevy_pbr_render_utils__3SPIRAL_OFFSET_7_ * _1bevy_pbr_render__1shadow_sampling__4POINT_SHADOW_TEMPORAL_OFFSET_SCALE;
    let basis = _1bevy_render_maths_orthonormalize(normalize(light_local)) * scale * distance_to_light;
    var sum: f32 = 0.0;
    sum += _1bevy_pbr_render__1shadow_sampling__4sample_shadow_cubemap_at_offset(sample_offset0, 0.125, basis[0], basis[1], light_local, depth, light_id);
    sum += _1bevy_pbr_render__1shadow_sampling__4sample_shadow_cubemap_at_offset(sample_offset1, 0.125, basis[0], basis[1], light_local, depth, light_id);
    sum += _1bevy_pbr_render__1shadow_sampling__4sample_shadow_cubemap_at_offset(sample_offset2, 0.125, basis[0], basis[1], light_local, depth, light_id);
    sum += _1bevy_pbr_render__1shadow_sampling__4sample_shadow_cubemap_at_offset(sample_offset3, 0.125, basis[0], basis[1], light_local, depth, light_id);
    sum += _1bevy_pbr_render__1shadow_sampling__4sample_shadow_cubemap_at_offset(sample_offset4, 0.125, basis[0], basis[1], light_local, depth, light_id);
    sum += _1bevy_pbr_render__1shadow_sampling__4sample_shadow_cubemap_at_offset(sample_offset5, 0.125, basis[0], basis[1], light_local, depth, light_id);
    sum += _1bevy_pbr_render__1shadow_sampling__4sample_shadow_cubemap_at_offset(sample_offset6, 0.125, basis[0], basis[1], light_local, depth, light_id);
    sum += _1bevy_pbr_render__1shadow_sampling__4sample_shadow_cubemap_at_offset(sample_offset7, 0.125, basis[0], basis[1], light_local, depth, light_id);
    return sum;
}

fn _1bevy_pbr_render__1shadow_sampling__2sample_shadow_cubemap(light_local: vec3<f32>, distance_to_light: f32, depth: f32, light_id: u32, frag_coord_xy: vec2<f32>) -> f32 {
    return _1bevy_pbr_render__1shadow_sampling__3sample_shadow_cubemap_gaussian(light_local, depth, _1bevy_pbr_render__1shadow_sampling__2POINT_SHADOW_SCALE, distance_to_light, light_id);
}

fn _1bevy_pbr_render__1shadow_sampling__5search_for_blockers_in_shadow_cubemap(light_local: vec3<f32>, depth: f32, scale: f32, distance_to_light: f32, light_id: u32) -> f32 {
    let basis = _1bevy_render_maths_orthonormalize(normalize(light_local)) * scale * distance_to_light;
    var sum: vec2<f32> = vec2(0.0);
    sum += _1bevy_pbr_render__1shadow_sampling__7search_for_blockers_in_shadow_cubemap_at_offset(_1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[0], basis[0], basis[1], light_local, depth, light_id);
    sum += _1bevy_pbr_render__1shadow_sampling__7search_for_blockers_in_shadow_cubemap_at_offset(_1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[1], basis[0], basis[1], light_local, depth, light_id);
    sum += _1bevy_pbr_render__1shadow_sampling__7search_for_blockers_in_shadow_cubemap_at_offset(_1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[2], basis[0], basis[1], light_local, depth, light_id);
    sum += _1bevy_pbr_render__1shadow_sampling__7search_for_blockers_in_shadow_cubemap_at_offset(_1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[3], basis[0], basis[1], light_local, depth, light_id);
    sum += _1bevy_pbr_render__1shadow_sampling__7search_for_blockers_in_shadow_cubemap_at_offset(_1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[4], basis[0], basis[1], light_local, depth, light_id);
    sum += _1bevy_pbr_render__1shadow_sampling__7search_for_blockers_in_shadow_cubemap_at_offset(_1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[5], basis[0], basis[1], light_local, depth, light_id);
    sum += _1bevy_pbr_render__1shadow_sampling__7search_for_blockers_in_shadow_cubemap_at_offset(_1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[6], basis[0], basis[1], light_local, depth, light_id);
    sum += _1bevy_pbr_render__1shadow_sampling__7search_for_blockers_in_shadow_cubemap_at_offset(_1bevy_pbr_render__1shadow_sampling__3D3D_SAMPLE_POINT_POSITIONS[7], basis[0], basis[1], light_local, depth, light_id);
    if (sum.y == 0.0) {
        return 0.0;
    }
    return sum.x / sum.y;
}

fn _1bevy_pbr_render__1shadow_sampling__3sample_shadow_cubemap_pcss(light_local: vec3<f32>, distance_to_light: f32, depth: f32, light_id: u32, light_size: f32, frag_coord_xy: vec2<f32>) -> f32 {
    let z_blocker = _1bevy_pbr_render__1shadow_sampling__5search_for_blockers_in_shadow_cubemap(light_local, depth, light_size, distance_to_light, light_id);
    let blur_size = max((z_blocker - depth) * light_size / depth, 0.5);
    return _1bevy_pbr_render__1shadow_sampling__3sample_shadow_cubemap_jittered(light_local, depth, frag_coord_xy, _1bevy_pbr_render__1shadow_sampling__2POINT_SHADOW_SCALE * blur_size, distance_to_light, light_id, false);
}

@group(0) @binding(constants__4TONEMAPPING_LUT_TEXTURE_BINDING_INDEX)
var _2bevy_core_pipeline_tonemapping__1lut_bindings__2dt_lut_texture: texture_3d<f32>;

@group(0) @binding(constants__4TONEMAPPING_LUT_SAMPLER_BINDING_INDEX)
var _2bevy_core_pipeline_tonemapping__1lut_bindings__2dt_lut_sampler: sampler;

const constants__2MATERIAL_BIND_GROUP = 3;

const constants__3MAX_CASCADES_PER_LIGHT = 4;

const constants__2MAX_DIRECTIONAL_LIGHTS = 10;

const constants__2MAX_RECT_LIGHTS = 8;

const constants__4TONEMAPPING_LUT_SAMPLER_BINDING_INDEX = 19;

const constants__4TONEMAPPING_LUT_TEXTURE_BINDING_INDEX = 18;

fn _1bevy_pbr_render_utils__2interleaved_gradient_noise(pixel_coordinates: vec2<f32>, frame: u32) -> f32 {
    let xy = pixel_coordinates + 5.588238 * f32(frame % 64u);
    return fract(52.9829189 * fract(0.06711056 * xy.x + 0.00583715 * xy.y));
}

const _1bevy_pbr_render_utils__3SPIRAL_OFFSET_0_ = vec2<f32>(-0.7071, 0.7071);

const _1bevy_pbr_render_utils__3SPIRAL_OFFSET_1_ = vec2<f32>(-0.0, -0.875);

const _1bevy_pbr_render_utils__3SPIRAL_OFFSET_2_ = vec2<f32>(0.5303, 0.5303);

const _1bevy_pbr_render_utils__3SPIRAL_OFFSET_3_ = vec2<f32>(-0.625, -0.0);

const _1bevy_pbr_render_utils__3SPIRAL_OFFSET_4_ = vec2<f32>(0.3536, -0.3536);

const _1bevy_pbr_render_utils__3SPIRAL_OFFSET_5_ = vec2<f32>(-0.0, 0.375);

const _1bevy_pbr_render_utils__3SPIRAL_OFFSET_6_ = vec2<f32>(-0.1768, -0.1768);

const _1bevy_pbr_render_utils__3SPIRAL_OFFSET_7_ = vec2<f32>(0.125, 0.0);

struct _1bevy_render_globals_Globals {
    time: f32,
    delta_time: f32,
    frame_count: u32
}
