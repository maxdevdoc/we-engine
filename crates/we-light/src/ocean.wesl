// we-light ocean + sky (one file, entry points picked by the materials' `specialize`).
//
// Ocean: camera-centred polar grid displaced by a sum of Gerstner waves in the vertex shader (Tessendorf,
// "Simulating Ocean Water", SIGGRAPH 2001 course notes, §3; Finch, "Effective Water Simulation from Physical
// Models", GPU Gems ch. 1, 2004: positions, analytic normals, steepness Q). Every wave fades out where the grid
// spacing (vertex) or the pixel footprint (fragment) can no longer carry it; the slope variance it loses goes
// into the specular lobe width (the "glitter path" of the sun/moon widens with distance, as in LEAN mapping,
// Olano & Baker 2010). Foam where the surface is compressed (Jacobian of the horizontal displacement,
// Tessendorf §4.6) × a procedural foam texture. Light through thin crests: subsurface term after the
// "Atlas" water talk (Gonzalez-Ochoa, GDC 2019): height × view-toward-light × back-face wrap.
// Sky: gradient + sun/moon glow + one 2D cloud layer (procedural fbm texture) lit from behind (silver
// lining: thin parts and sun-facing edges) + crepuscular rays (a few cloud taps toward the sun).
//
// WebGPU rules: never `let x = <texture|sampler>` (WE-0002); only textureSampleLevel (WE-0003).

import bevy_pbr::render::mesh_view_bindings::{view, globals};
import bevy_pbr::render::view_transformations::position_world_to_clip;
@if(TONEMAP_IN_SHADER) import bevy_core_pipeline::tonemapping::tone_mapping;

struct OceanUniform {
    // xyz: direction to the sun/moon, w: cos of the disc radius
    sun: vec4<f32>,
    // rgb: light colour (unit max), w: disc radiance (× light units)
    sun_color: vec4<f32>,
    // rgb: zenith, w: glow strength
    zenith: vec4<f32>,
    // rgb: horizon, w: gradient exponent
    horizon: vec4<f32>,
    // rgb: glow tint around the sun, w: glow exponent (narrow = large)
    glow: vec4<f32>,
    // rgb: cloud body (unlit side), w: coverage 0..1
    cloud_dark: vec4<f32>,
    // rgb: silver lining tint, w: crepuscular ray strength
    cloud_lit: vec4<f32>,
    // x: cloud uv scale (1/unit plane), y/z: wind (uv/s), w: cloud softness
    cloud: vec4<f32>,
    // rgb: deep water body colour, w: haze density (1/m)
    deep: vec4<f32>,
    // rgb: light-through-crests colour, w: strength
    scatter: vec4<f32>,
    // x: sea level, y: wave time scale, z: foam amount, w: stars
    misc: vec4<f32>,
    // x: light scale (illuminance/π), y: wave height scale (m), z: grid radial step (fraction of r), w: base slope variance
    light: vec4<f32>,
    // x: geometric waves, y: unused, z: ray steps, w: flags (1 foam texture, 2 cloud edge light)
    counts: vec4<u32>,
    // x: spray cells per side, y: cell size (m), z: strength, w: droplets per cell
    spray: vec4<f32>,
    // small waves (chop texture): x: slope deviation of one patch, y: height deviation / slope deviation of a 1 m patch,
    // z: largest patch (m), w: patches read per pixel
    chop: vec4<f32>,
    // xy: wind, z: foam left behind the crests 0..1, w: moments it is looked up at
    wind: vec4<f32>,
    // x: lamps, y: wakes
    extra: vec4<u32>,
    // lamps: xyz position, w: 1/range²
    lamp_pos: array<vec4<f32>, 8>,
    // rgb: intensity / light scale, w: cos of the outer cone (-2 = every way)
    lamp_col: array<vec4<f32>, 8>,
    // xyz: where a spot points, w: cos of the inner cone
    lamp_dir: array<vec4<f32>, 8>,
    // wakes: xy position (world x, z), zw heading
    wake_at: array<vec4<f32>, 4>,
    // x: length, y: beam, z: speed (m/s), w: unused
    wake_size: array<vec4<f32>, 4>,
    // dir.xy, k (rad/m), amplitude (m)
    waves: array<vec4<f32>, 16>,
    // omega (rad/s), phase, Q (Gerstner steepness), unused
    waves_b: array<vec4<f32>, 16>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var<uniform> ocean: OceanUniform;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var noise_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var noise_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(3) var chop_texture: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(4) var chop_sampler: sampler;

const PI: f32 = 3.14159265;
const NOISE_SIZE: f32 = 512.0;
// chop.rs: texels per side, frames, frames per second of a 24 m patch, range of a texture value in deviations
const CHOP_SIZE: f32 = 128.0;
const CHOP_FRAMES: f32 = 48.0;
const CHOP_RATE: f32 = 8.0;
const CHOP_PATCH: f32 = 24.0;
const CHOP_RANGE: f32 = 3.5;

// ---------------------------------------------------------------------------------------------------------
// Sky
// ---------------------------------------------------------------------------------------------------------

// Gradient + glow around the sun, no clouds. `d.y` is clamped to the horizon (the sea's haze below it).
fn sky_base(d: vec3<f32>) -> vec3<f32> {
    let y = max(d.y, 0.0);
    // the horizon is warm toward the sun, cooler (toward the zenith colour) away from it
    let az = dot(normalize(d.xz + vec2(1.0e-5)), normalize(ocean.sun.xz + vec2(1.0e-5))) * 0.5 + 0.5;
    let hor = mix(ocean.horizon.rgb * 0.35 + ocean.zenith.rgb * 0.65, ocean.horizon.rgb, az * az * az);
    var c = mix(hor, ocean.zenith.rgb, pow(y, ocean.horizon.w));
    let cs = max(dot(normalize(vec3(d.x, y, d.z)), ocean.sun.xyz), 0.0);
    // warm band along the horizon on the sun side + halo + hot core
    let wide = pow(cs, 8.0) * (1.0 - y) * (1.0 - y);
    let halo = pow(cs, ocean.glow.w);
    c += ocean.glow.rgb * ocean.zenith.w * (0.45 * wide + 1.4 * halo) + ocean.sun_color.rgb * pow(cs, ocean.glow.w * 10.0) * ocean.zenith.w * 3.0;
    return c;
}

// Where a view direction hits the cloud plane, in noise uv.
fn cloud_uv(d: vec3<f32>) -> vec2<f32> {
    let y = max(d.y, 0.0) + 0.045;
    return d.xz / y * ocean.cloud.x + ocean.cloud.yz * globals.time;
}

// Cloud density 0..1 at uv (R: large fbm, G: detail fbm) at a mip level.
fn cloud_density(uv: vec2<f32>, lod: f32) -> f32 {
    let n = textureSampleLevel(noise_texture, noise_sampler, uv, lod);
    let f = n.r * 0.65 + n.g * 0.35;
    let cov = ocean.cloud_dark.w;
    let lo = 1.0 - cov;
    return smoothstep(lo - ocean.cloud.w * 0.5, lo + ocean.cloud.w, f);
}

// Full sky for a direction. `rays_on`: crepuscular rays + sun/moon disc (off in reflections: the water's
// specular lobe draws the disc reflection).
fn sky_color(d: vec3<f32>, lod_bias: f32, direct: bool) -> vec3<f32> {
    var c = sky_base(d);
    let y = d.y;
    let cs = dot(d, ocean.sun.xyz);
    var shade = 0.0;
    if (ocean.cloud_dark.w > 0.001 && y > 0.0) {
        let uv = cloud_uv(d);
        let yy = y + 0.045;
        // footprint of a pixel on the cloud plane grows ~1/y²
        let lod = clamp(log2(max(0.0022 * ocean.cloud.x * NOISE_SIZE / (yy * yy), 1.0)) + lod_bias, 0.0, 8.0);
        let dens = cloud_density(uv, lod);
        // sun-ward neighbour: an edge facing the sun lights up (2D "silver lining")
        let suv = cloud_uv(ocean.sun.xyz);
        let toward = normalize(suv - uv + vec2(1.0e-5));
        var edge = 0.0;
        if ((ocean.counts.w & 2u) != 0u) {
            let d2 = cloud_density(uv + toward * 0.035, lod);
            edge = saturate((dens - d2) * 2.5);
        }
        // strongly forward-peaked scattering (cloud phase function ≈ Henyey-Greenstein g 0.8)
        let cs0 = max(cs, 0.0);
        let fwd = 0.75 * pow(cs0, 48.0) + 0.25 * pow(cs0, 20.0);
        let thin = (1.0 - dens) * dens * 4.0;
        // horizon: clouds thin out into the haze
        let fade = smoothstep(0.0, 0.12, y);
        let a = dens * fade;
        // unlit side: own tint + a little skylight from above
        let body = ocean.cloud_dark.rgb * (0.6 + 0.4 * y) + ocean.zenith.rgb * 0.35;
        let lit = ocean.cloud_lit.rgb * ocean.sun_color.rgb * ocean.zenith.w * (edge * (0.06 + 2.8 * fwd) + thin * (0.02 + 3.0 * fwd) + 0.04);
        c = mix(c, body + lit, a);
        shade = a;
        // crepuscular rays: transmittance from this point toward the sun across the cloud plane
        let steps = ocean.counts.z;
        if (direct && steps > 0u && cs > 0.2) {
            var tr = 0.0;
            let span = suv - uv;
            for (var i = 1u; i <= steps; i += 1u) {
                let t = f32(i) / f32(steps + 1u);
                tr += 1.0 - cloud_density(uv + span * t, lod + 1.0);
            }
            tr /= f32(steps);
            let w = pow(saturate((cs - 0.5) / 0.5), 3.0);
            c += ocean.sun_color.rgb * ocean.glow.rgb * ocean.cloud_lit.w * w * tr * (1.0 - a) * ocean.zenith.w;
        }
    }
    if (direct) {
        // disc, behind the clouds
        let disc = smoothstep(ocean.sun.w - 0.00025, ocean.sun.w + 0.00006, cs);
        c += ocean.sun_color.rgb * ocean.sun_color.w * disc * (1.0 - 0.92 * shade);
        // stars: sparse hashed cells, hidden by clouds and by the glow
        if (ocean.misc.w > 0.0 && y > 0.0) {
            let g = floor(d * 420.0);
            let h = fract(sin(dot(g, vec3(12.9898, 78.233, 37.719))) * 43758.5453);
            let s = smoothstep(0.9985, 1.0, h) * smoothstep(0.02, 0.25, y);
            c += vec3(0.8, 0.85, 1.0) * s * ocean.misc.w * (1.0 - shade);
        }
    }
    return c;
}

// Horizon haze of the sea in a direction: the sky's gradient + glow at the horizon line.
fn haze_color(d: vec3<f32>) -> vec3<f32> {
    return sky_base(normalize(vec3(d.x, 0.0, d.z)));
}

fn finish(c: vec3<f32>) -> vec4<f32> {
    var out = vec4(c * ocean.light.x * view.exposure, 1.0);
@if(TONEMAP_IN_SHADER) {
    out = tone_mapping(out, view.color_grading);
}
    return out;
}

struct SkyOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) dir: vec3<f32>,
}

struct PosIn {
    @location(0) position: vec3<f32>,
}

@vertex
fn sky_vertex(v: PosIn) -> SkyOut {
    var out: SkyOut;
    let w = view.world_position + v.position * 40000.0;
    out.clip = position_world_to_clip(w);
    out.dir = v.position;
    return out;
}

@fragment
fn sky_fragment(in: SkyOut) -> @location(0) vec4<f32> {
    let d = normalize(in.dir);
    var c: vec3<f32>;
    if (d.y < 0.0) {
        c = haze_color(d);
    } else {
        c = sky_color(d, 0.0, true);
    }
    return finish(c);
}

// ---------------------------------------------------------------------------------------------------------
// Ocean
// ---------------------------------------------------------------------------------------------------------

struct OceanOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    // undisplaced xz (the wave field parameter) and distance to the camera
    @location(1) p0: vec3<f32>,
    @location(2) normal: vec3<f32>,
    // x: Jacobian, y: height above sea level, z: slope variance of faded waves, w: foam left by a passed crest
    @location(3) misc: vec4<f32>,
}

struct Surface {
    disp: vec3<f32>,
    normal: vec3<f32>,
    jac: f32,
    // slope variance of the waves faded out at this grid spacing
    lost: f32,
}

fn chop_size(i: u32) -> f32 {
    return ocean.chop.z * pow(0.29, f32(i));
}

// One patch of small waves at rest position p: slope (world x, z), height (all in deviations of that patch) and how
// much its crests fold. A smaller patch runs faster (deep water: speed ~ sqrt of the size).
fn chop_patch(p: vec2<f32>, t: f32, i: u32, lod: f32) -> vec4<f32> {
    let size = chop_size(i);
    // the texture's waves run along +x: turn them into the wind, each patch a little differently (hides the tiling)
    let a = 0.25 - 0.65 * f32(i & 1u) - 0.05 * f32(i);
    let turn = vec2(cos(a), sin(a));
    let w = ocean.wind.xy;
    let d = vec2(w.x * turn.x - w.y * turn.y, w.x * turn.y + w.y * turn.x);
    let uv = vec2(dot(p, d), dot(p, vec2(-d.y, d.x))) / size + turn.yx * 0.37;
    let f = t * CHOP_RATE * sqrt(CHOP_PATCH / size);
    let f0 = floor(f);
    let i0 = i32(f0 - CHOP_FRAMES * floor(f0 / CHOP_FRAMES));
    let i1 = select(i0 + 1, 0, i0 + 1 >= i32(CHOP_FRAMES));
    let v0 = textureSampleLevel(chop_texture, chop_sampler, uv, i0, lod);
    let v = mix(v0, textureSampleLevel(chop_texture, chop_sampler, uv, i1, lod), f - f0);
    let s = (v.xyz * 2.0 - vec3(1.0)) * CHOP_RANGE;
    return vec4(d * s.x + vec2(-d.y, d.x) * s.y, s.z, v.w);
}

// Compression of the long waves (1 − Jacobian) at a moment: where a crest breaks.
fn squeeze(p0: vec2<f32>, t: f32) -> f32 {
    var jxx = 0.0;
    var jzz = 0.0;
    let n = min(ocean.counts.x, 6u);
    for (var i = 0u; i < n; i += 1u) {
        let w = ocean.waves[i];
        let wb = ocean.waves_b[i];
        let s = wb.z * w.z * w.w * sin(w.z * dot(w.xy, p0) - wb.x * t + wb.y);
        jxx += w.x * w.x * s;
        jzz += w.y * w.y * s;
    }
    return 1.0 - (1.0 - jxx) * (1.0 - jzz);
}

// Lamp i seen from a point: direction to it and its irradiance there (0 out of its range or cone).
fn lamp_at(i: u32, world: vec3<f32>) -> vec4<f32> {
    let p = ocean.lamp_pos[i];
    let d = p.xyz - world;
    let d2 = max(dot(d, d), 0.25);
    let l = d / sqrt(d2);
    let x = d2 * p.w;
    let window = saturate(1.0 - x * x);
    var e = window * window / d2;
    let outer = ocean.lamp_col[i].w;
    if (outer > -1.5) {
        e *= smoothstep(outer, ocean.lamp_dir[i].w, dot(-l, ocean.lamp_dir[i].xyz));
    }
    return vec4(l, e);
}

// Foam of the boats at a point: churned water around the hull, a trail behind it, two arms spreading from the bow.
fn wake_foam(p: vec2<f32>) -> f32 {
    var f = 0.0;
    for (var i = 0u; i < ocean.extra.y; i += 1u) {
        let at = ocean.wake_at[i];
        let s = ocean.wake_size[i];
        let rel = p - at.xy;
        // metres behind the bow, metres off the centre line
        let back = s.x * 0.5 - dot(rel, at.zw);
        let off = abs(dot(rel, vec2(-at.w, at.z)));
        let go = saturate(s.z * 0.25);
        let far = s.z * 5.0 + s.x;
        if (back < -s.y || back > far || off > far) {
            continue;
        }
        let half_beam = s.y * 0.5;
        // the hull is pointed at the bow
        let hull = half_beam * saturate(back / (s.x * 0.4) + 0.25);
        let edge = (1.0 - smoothstep(0.0, 0.5 + half_beam * 0.7, off - hull)) * step(back, s.x + half_beam);
        let fade = exp(-max(back - s.x, 0.0) / (0.4 * far));
        let trail = (1.0 - smoothstep(0.6, 1.3, off / (half_beam * 0.8 + max(back, 0.0) * 0.05))) * step(s.x * 0.6, back);
        let arm = 1.0 - smoothstep(0.0, 0.35 + back * 0.05, abs(off - hull - max(back, 0.0) * 0.3));
        f = max(f, max(edge * (0.35 + 0.65 * go), go * fade * max(trail * 0.95, arm * 0.8)));
    }
    return f;
}

// Σ Gerstner at rest position p0, waves shorter than ~4 grid spacings faded out.
fn gerstner(p0: vec2<f32>, t: f32, spacing: f32) -> Surface {
    var disp = vec3(0.0);
    // normal and Jacobian accumulators (GPU Gems ch.1 eq. 12; Tessendorf §4.6)
    var nx = 0.0;
    var nz = 0.0;
    var ny = 0.0;
    var jxx = 0.0;
    var jzz = 0.0;
    var jxz = 0.0;
    var lost = 0.0;
    let n = ocean.counts.x;
    for (var i = 0u; i < n; i += 1u) {
        let w = ocean.waves[i];
        let wb = ocean.waves_b[i];
        let lambda = 2.0 * PI / w.z;
        let fade = smoothstep(2.5, 5.0, lambda / spacing);
        let a = w.w * fade;
        let ph = w.z * dot(w.xy, p0) - wb.x * t + wb.y;
        let s = sin(ph);
        let c = cos(ph);
        let qa = wb.z * a;
        disp += vec3(qa * w.x * c, a * s, qa * w.y * c);
        let wa = w.z * a;
        nx += w.x * wa * c;
        nz += w.y * wa * c;
        ny += wb.z * wa * s;
        jxx += wb.z * wa * w.x * w.x * s;
        jzz += wb.z * wa * w.y * w.y * s;
        jxz += wb.z * wa * w.x * w.y * s;
        let sl = w.z * w.w * (1.0 - fade);
        lost += 0.5 * sl * sl;
    }
    var out: Surface;
    out.disp = disp;
    out.normal = vec3(-nx, 1.0 - ny, -nz);
    out.jac = (1.0 - jxx) * (1.0 - jzz) - jxz * jxz;
    out.lost = lost;
    return out;
}

@vertex
fn ocean_vertex(v: PosIn) -> OceanOut {
    var out: OceanOut;
    let cam = view.world_position;
    let r = length(v.position.xz);
    let p0 = v.position.xz + cam.xz;
    let t = globals.time * ocean.misc.y;
    // grid spacing here (polar rings grow geometrically)
    let spacing = max(r * ocean.light.z, 0.05);
    let g = gerstner(p0, t, spacing);
    // the largest patch of small waves moves the surface too, where the grid can carry it
    var small = 0.0;
    let lod = log2(spacing / ocean.chop.z * CHOP_SIZE) + 1.0;
    if (ocean.chop.w > 0.5 && lod < 5.0) {
        small = chop_patch(p0, t, 0u, max(lod, 0.0)).z * ocean.chop.x * ocean.chop.y * ocean.chop.z;
    }
    let world = vec3(p0.x + g.disp.x, ocean.misc.x + g.disp.y + small, p0.y + g.disp.z);
    out.clip = position_world_to_clip(world);
    out.world = world;
    out.p0 = vec3(p0, r);
    out.normal = g.normal;
    // p0 travels with the water: a crest that broke here a moment ago left its foam here
    var left = 0.0;
    if (ocean.wind.z > 0.0 && ocean.misc.z > 0.0 && r < 1500.0) {
        let n = u32(ocean.wind.w);
        for (var i = 1u; i <= n; i += 1u) {
            let ago = 0.55 * f32(i) * (1.0 + 0.25 * f32(i));
            left = max(left, smoothstep(0.4, 1.0, squeeze(p0, t - ago)) * exp(-ago * 0.3));
        }
    }
    out.misc = vec4(g.jac, g.disp.y, g.lost, left * ocean.wind.z);
    return out;
}

// Gaussian (Beckmann) slope distribution with variance `s2` (both axes), normalised: ∫ D cosθh dω = 1.
fn d_slope(ndh: f32, s2: f32) -> f32 {
    let c2 = max(ndh * ndh, 1.0e-4);
    let tan2 = (1.0 - c2) / c2;
    return exp(-tan2 / (2.0 * s2)) / (2.0 * PI * s2 * c2 * c2);
}

@fragment
fn ocean_fragment(in: OceanOut) -> @location(0) vec4<f32> {
    let cam = view.world_position;
    let to_cam = cam - in.world;
    let dist = length(to_cam);
    let V = to_cam / max(dist, 1.0e-4);
    let t = globals.time * ocean.misc.y;
    let p0 = in.p0.xy;

    let ng = normalize(in.normal);
    // pixel footprint (m), stretched at grazing angles (of the wave, not of the horizon)
    let px = 2.0 / (view.clip_from_view[1][1] * view.viewport.w);
    let fp = dist * px / pow(clamp(dot(ng, V), 0.02, 1.0), 0.65);

    // procedural noise taps first (uniform flow; explicit LOD anyway)
    let foam_scale = 0.06;
    let foam_lod = clamp(log2(max(fp * foam_scale * NOISE_SIZE, 1.0)), 0.0, 8.0);
    let drift = vec2(0.013, 0.007) * t;
    // foam is drawn out along the wind
    let ww = ocean.wind.xy;
    let foam_uv = vec2(dot(p0, ww) * 0.55, dot(p0, vec2(-ww.y, ww.x))) * foam_scale;
    let tex_a = textureSampleLevel(noise_texture, noise_sampler, foam_uv + drift, foam_lod);
    let tex_f = textureSampleLevel(noise_texture, noise_sampler, foam_uv * 3.3 - drift * 1.7, min(foam_lod + 1.7, 8.0));
    let tex_b = textureSampleLevel(noise_texture, noise_sampler, p0 * (foam_scale * 0.27) - drift * 0.5, max(foam_lod - 1.9, 0.0));
    // wind streaks: the blotch channel stretched along the main wave direction
    let wd = ocean.waves[0].xy;
    let su = vec2(dot(p0, wd), dot(p0, vec2(-wd.y, wd.x)));
    let streak_lod = clamp(log2(max(fp * 0.09 * NOISE_SIZE, 1.0)), 0.0, 8.0);
    let tex_s = textureSampleLevel(noise_texture, noise_sampler, vec2(su.x * 0.021, su.y * 0.047) + drift * 0.2, streak_lod);

    // small waves: two or three patches of the chop texture; what a pixel cannot carry widens the specular lobe.
    // Gusts: the wind ruffles some areas more than others
    let gust = 0.45 + 1.1 * tex_b.a;
    var slope = vec2(0.0);
    var fold = 0.0;
    var lost = in.misc.z;
    let s_patch = ocean.chop.x * gust;
    for (var i = 0u; i < 3u; i += 1u) {
        let lod = log2(max(fp / chop_size(i) * CHOP_SIZE, 1.0));
        var keep = 1.0 - smoothstep(1.5, 5.0, lod);
        if (f32(i) < ocean.chop.w && keep > 0.0) {
            let v = chop_patch(p0, t, i, lod);
            slope += v.xy * s_patch;
            fold = max(fold, v.w * (1.0 - 0.3 * f32(i)));
        } else {
            keep = 0.0;
        }
        lost += s_patch * s_patch * (1.0 - keep);
    }
    let sx = slope.x;
    let sz = slope.y;
    var N = normalize(vec3(ng.x - sx * ng.y, ng.y, ng.z - sz * ng.y));
    // far away the mean normal tends to up
    N = normalize(mix(N, vec3(0.0, 1.0, 0.0), smoothstep(3000.0, 9000.0, dist)));

    // a facet that faces away is hidden behind its neighbour: what the pixel shows there is seen edge-on, not mirrored
    N = normalize(N + V * max(0.06 - dot(N, V), 0.0) * 1.1);

    let L = ocean.sun.xyz;
    let ndv = max(dot(N, V), 0.0);
    let fresnel = 0.02 + 0.98 * pow(1.0 - ndv, 5.0);

    // sky reflection (no disc: the lobe below draws it)
    var R = reflect(-V, N);
    R.y = abs(R.y);
    let refl = sky_color(R, 1.0 + min(lost * 40.0, 3.0), false);

    // sun/moon glitter: slope-variance lobe
    let s2 = ocean.light.w + lost;
    let H = normalize(L + V);
    let ndl = dot(N, L);
    let fh = 0.02 + 0.98 * pow(1.0 - max(dot(H, V), 0.0), 5.0);
    let spec = PI * d_slope(max(dot(N, H), 0.0), s2) * fh / (4.0 * max(ndv, 0.08)) * step(0.0, ndl) * smoothstep(-0.02, 0.06, L.y);
    let sun_rad = ocean.sun_color.rgb;

    // water body: ambient from the sky + light through the crests
    let amb = mix(ocean.horizon.rgb, ocean.zenith.rgb, 0.5) + ocean.glow.rgb * ocean.zenith.w * 0.15;
    let hs = max(ocean.light.y, 0.01);
    // 0 in the troughs, 1 at the highest crests: thin water near the top lets the light through
    let h = saturate(in.misc.y / (hs * 0.55) * 0.5 + 0.5);
    // troughs are darker (deep water, light from the sky only), crests lighter
    var body = ocean.deep.rgb * amb * (0.45 + 0.9 * h);
    let Lh = normalize(vec3(L.x, min(L.y, 0.35), L.z));
    let toward = pow(saturate(dot(-V, Lh)), 4.0);
    let back = pow(saturate(0.5 - 0.5 * dot(L, N)), 2.0);
    let facing = pow(saturate(dot(V, N)), 2.0);
    let sss = ocean.scatter.w * (1.0 * h * h * h * toward * back + 0.12 * h * h * facing * (0.3 + toward)) + 0.12 * saturate(ndl);
    body += ocean.scatter.rgb * sun_rad * sss;

    var col = body * (1.0 - fresnel) + refl * fresnel + sun_rad * spec;

    // lamps of the scene: glitter on every facet that mirrors them, a little light in the water
    var lamp_sum = vec3(0.0);
    for (var i = 0u; i < ocean.extra.x; i += 1u) {
        let l = lamp_at(i, in.world);
        if (l.w <= 0.0) {
            continue;
        }
        let c = ocean.lamp_col[i].rgb * l.w;
        let hl = normalize(l.xyz + V);
        let f = 0.02 + 0.98 * pow(1.0 - max(dot(hl, V), 0.0), 5.0);
        let lobe = PI * d_slope(max(dot(N, hl), 0.0), s2 + 0.001) * f / (4.0 * max(ndv, 0.08));
        let wrap = saturate(dot(N, l.xyz) * 0.8 + 0.2);
        col += c * (lobe * step(0.0, dot(N, l.xyz)) + ocean.scatter.rgb * wrap * 0.05);
        lamp_sum += c * wrap;
    }

    // foam: compressed surface (Jacobian) + crests, broken up by the texture (B: cellular web, A: blotches)
    if (ocean.misc.z > 0.0 || ocean.extra.y > 0u) {
        let jac = in.misc.x;
        let crest = saturate((in.misc.y / (hs * 0.55) - 0.75) * 3.0);
        var f = smoothstep(0.2, 0.95, 1.0 - jac) * 0.9 + crest * 0.35;
        // small crests break too, first where the long wave already lifts and squeezes the water
        f += fold * gust * (0.25 + 0.9 * h * h);
        f = saturate(f * ocean.misc.z);
        // what a passed crest left: thinner, torn by the web
        f = max(f, in.misc.w * (0.5 + 0.35 * tex_a.b));
        f = max(f, wake_foam(in.world.xz));
        // lace: blotches carry the shape, two scales of cell borders tear it: thin threads where little foam is
        // left, a closed white cap where the crest breaks now
        var pattern = tex_b.a * 0.35 + tex_a.b * 0.45 + tex_f.b * 0.5 + tex_f.g * 0.25;
        if ((ocean.counts.w & 1u) == 0u) {
            pattern = 0.6;
        }
        let edge = 1.12 - f * 1.05;
        // long foam streaks along the wind on the backs of the waves (storm: sea "marbled" with foam)
        let streaks = smoothstep(0.5, 0.95, tex_s.a) * smoothstep(0.3, 0.75, tex_b.r) * saturate(ocean.misc.z - 0.3) * 0.6 * smoothstep(0.3, 0.8, tex_f.b + tex_a.b * 0.5);
        let foam = saturate(smoothstep(edge, edge + 0.45, pattern) * (0.3 + 0.7 * f) + streaks) * 0.9;
        // foam scatters light diffusely (lit by the sun from any side, a little light through it too)
        let sun_w = mix(sun_rad, vec3(dot(sun_rad, vec3(0.333))), 0.5);
        let foam_col = vec3(0.92, 0.95, 0.97) * (amb * 1.1 + sun_w * (0.5 * saturate(ndl) + 0.3 * toward + 0.1) + lamp_sum * 0.8);
        col = mix(col, foam_col, foam);
    }

    // horizon haze
    let haze = 1.0 - exp(-dist * ocean.deep.w);
    col = mix(col, haze_color(-V), haze);
    return finish(col);
}

// ---------------------------------------------------------------------------------------------------------
// Spray: one soft billboard per cell of a camera-snapped grid; it rises off the water particle of its cell
// while that particle rides a high, compressed crest (backlit by a low sun it glows like the painted spray).
// ---------------------------------------------------------------------------------------------------------

struct SprayOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) world: vec3<f32>,
    // x: opacity, y: seed, z: 1 = droplet
    @location(2) misc: vec4<f32>,
    // lamps
    @location(3) lamps: vec3<f32>,
}

fn hash12(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453);
}

@vertex
fn spray_vertex(v: PosIn) -> SprayOut {
    var out: SprayOut;
    let grid = ocean.spray.x;
    let cells = grid * grid;
    // quads: one wisp per cell, then the droplets
    let k = floor(v.position.z / cells);
    let id = v.position.z - k * cells;
    let gz = floor(id / grid);
    let gx = id - gz * grid;
    let cam = view.world_position;
    // droplets stay near: too small to see far away
    let cell = select(ocean.spray.y, ocean.spray.y * 0.5, k > 0.5);
    let c = floor(cam.xz / cell) - vec2(grid * 0.5) + vec2(gx, gz);
    let seed = hash12(c + k * 57.0);
    let t = globals.time * ocean.misc.y;
    let hs = max(ocean.light.y, 0.01);
    let wind = ocean.waves[0].xy;
    let right = view.world_from_view[0].xyz;
    let up = view.world_from_view[1].xyz;
    var world: vec3<f32>;
    var alpha: f32;
    if (k > 0.5) {
        // thrown off a crest: up, forward, down again; it leaves the water where the crest was at the start
        let rate = 0.8;
        let phase = t * rate + seed * 7.0;
        let age = fract(phase) / rate;
        let q = c + floor(phase) * 13.0 + k * 31.0;
        let p0 = (c + vec2(hash12(q + 17.0), hash12(q + 31.0))) * cell;
        let g = gerstner(p0, t - age, 0.5);
        let crest = saturate((g.disp.y / (hs * 0.55) - 0.35) * 3.0) * saturate((1.0 - g.jac) * 2.0 - 0.2);
        let toss = (1.2 + 3.2 * hash12(q + 5.0)) * (0.5 + 0.5 * crest);
        let at = vec3(p0.x + g.disp.x, ocean.misc.x + g.disp.y + toss * age - 4.9 * age * age, p0.y + g.disp.z)
            + vec3(wind.x, 0.0, wind.y) * age * (3.0 + 4.0 * hash12(q + 9.0)) + vec3(hash12(q + 3.0) - 0.5, 0.0, hash12(q + 4.0) - 0.5) * age * 2.0;
        let dist = distance(at, cam);
        let px = 2.0 / (view.clip_from_view[1][1] * view.viewport.w) * dist;
        let real = 0.012 + 0.03 * hash12(q + 6.0) * hash12(q + 7.0);
        // never smaller than a pixel: a droplet that would be is fainter instead
        let size = max(real, px * 0.7);
        alpha = step(0.02, crest) * ocean.spray.z * smoothstep(0.6, 1.5, dist) * min(real * real / (size * size) * 2.0, 1.0);
        // a short streak along the flight
        let streak = 1.0 + 1.5 * step(px * 1.5, real);
        world = at + (right * v.position.x + up * v.position.y * streak) * select(0.0, size, alpha > 0.02);
        out.misc = vec4(alpha, seed, 1.0, 0.0);
    } else {
        let p0 = (c + vec2(hash12(c + 17.0), hash12(c + 31.0))) * cell;
        let g = gerstner(p0, t, 0.5);
        let crest = saturate((g.disp.y / (hs * 0.55) - 0.4) * 2.5) * saturate((1.0 - g.jac) * 1.5);
        let life = fract(t * 0.3 + seed * 7.0);
        let size = cell * (0.14 + 0.3 * life) * (0.6 + 0.6 * crest);
        let center = vec3(p0.x + g.disp.x, ocean.misc.x + g.disp.y + size * 0.85 + life * cell * 0.12, p0.y + g.disp.z)
            + vec3(wind.x, 0.0, wind.y) * life * cell * 0.6;
        // never in the camera's face
        let far = distance(center, cam);
        let near = smoothstep(10.0, 30.0, far) * (1.0 - smoothstep(0.25, 0.5, far / (grid * cell)));
        alpha = crest * sin(life * PI) * ocean.spray.z * near;
        // wind-blown sheet: wide and low, leaning with the wind
        world = center + (right * v.position.x * 2.2 + up * v.position.y * 0.8) * select(0.0, size, alpha > 0.01);
        out.misc = vec4(alpha, seed, 0.0, 0.0);
    }
    out.lamps = vec3(0.0);
    if (alpha > 0.01) {
        for (var i = 0u; i < ocean.extra.x; i += 1u) {
            out.lamps += ocean.lamp_col[i].rgb * lamp_at(i, world).w;
        }
        // thin mist: it never outshines the foam below
        out.lamps = out.lamps / (1.0 + max(out.lamps.r, max(out.lamps.g, out.lamps.b)));
    }
    out.clip = position_world_to_clip(world);
    out.uv = v.position.xy;
    out.world = world;
    return out;
}

@fragment
fn spray_fragment(in: SprayOut) -> @location(0) vec4<f32> {
    // streaky wisps: detail noise stretched sideways
    let n = textureSampleLevel(noise_texture, noise_sampler, in.uv * vec2(0.08, 0.3) + vec2(in.misc.y * 5.0, in.misc.y * 3.0), 0.0);
    let r = length(in.uv);
    let soft = saturate(1.0 - r);
    let wisp = 0.5 * soft * smoothstep(0.35, 0.9, n.g * 0.8 + n.b * 0.4 + soft * 0.25);
    let a = in.misc.x * select(wisp, smoothstep(0.0, 0.5, soft), in.misc.z > 0.5);
    let to_cam = view.world_position - in.world;
    let dist = length(to_cam);
    let V = to_cam / max(dist, 1.0e-4);
    let L = ocean.sun.xyz;
    let toward = pow(saturate(dot(-V, normalize(vec3(L.x, min(L.y, 0.3), L.z)))), 6.0);
    let amb = mix(ocean.horizon.rgb, ocean.zenith.rgb, 0.5) + ocean.glow.rgb * ocean.zenith.w * 0.15;
    var col = vec3(0.93, 0.96, 1.0) * (amb * 0.8 + ocean.sun_color.rgb * (0.3 + 3.0 * toward) + in.lamps * 0.6);
    col = mix(col, haze_color(-V), 1.0 - exp(-dist * ocean.deep.w));
    var o = finish(col);
    o.a = saturate(a);
    return o;
}
