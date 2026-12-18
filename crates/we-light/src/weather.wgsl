// Weather and fire particles (decision 0032): rain streaks, snowflakes, splashes/ripples, flames, embers and
// smoke in ONE pipeline. No vertex buffers, no simulation, no colour textures:
//
// * Stateless particles: a particle's position is a closed-form function of its index and the time (hash →
//   start, velocity, phase), so there is nothing to simulate or store (the classic "stateless particle
//   system": Latta, "Building a Million Particle System", GDC 2004, §2 describes it as the baseline).
// * Rain and snow live in a box that wraps around the camera (`fract` of the world position), so the same few
//   thousand particles follow the player forever (Tatarchuk, "Artist-Directable Real-Time Rain Rendering in
//   City Environments", SIGGRAPH 2006 course; Tariq, "Rain", NVIDIA 2007: streaks stretched along the fall
//   velocity).
// * Flames: a few camera-facing "tongues" whose outline is eaten by upward-scrolling value noise and whose
//   colour follows a heat ramp (the look of Lamorlette & Foster, "Structural Modeling of Flames for a
//   Production Environment", SIGGRAPH 2002: a flame profile broken up by procedural noise), added on top of
//   each other so the overlap at the base burns to white-yellow.
// * Lighting per vertex from the sun/moon, the ambient light and the four lights nearest the camera (the
//   flashlight cone picks rain out of the dark; the fire lights its own smoke from below); fog per vertex with
//   the camera's distance fog and the height fog of `NightFog` (transmittance only), so particles sink into
//   the same fog as the scene behind them.
// * Depth: no depth attachment. The fragment reads the scene depth and fades the particle out where it meets
//   geometry (soft particles: Lorach, "Soft Particles", NVIDIA 2007), which also is the depth test.
//
// Output is premultiplied (`One, OneMinusSrcAlpha`): alpha 0 = additive (flames, embers), alpha > 0 = cover.
// The only texture type used is the depth buffer (WebKit pipeline cost, decision 0027).
// WE-0002: no texture handle is ever bound to a `let`.

struct Light {
    // xyz position, w range
    pos_range: vec4<f32>,
    // rgb luminous intensity × exposure / π, a cos(inner cone)
    color: vec4<f32>,
    // xyz spot direction, w cos(outer cone); a point light has w = -2
    dir_cone: vec4<f32>,
}

struct View {
    clip_from_world: mat4x4<f32>,
    // xyz camera position, w time (s)
    cam_pos: vec4<f32>,
    // xyz camera right, w near plane
    right: vec4<f32>,
    // xyz camera up, w pixels per metre at 1 m
    up: vec4<f32>,
    // target width, height, 1 = HDR target (0 = display-referred: soft clip here), 1 = write the reactive mask
    screen: vec4<f32>,
    // rgb ambient radiance × exposure, a exposure
    ambient: vec4<f32>,
    // xyz direction to the sun/moon
    sun_dir: vec4<f32>,
    // rgb sun illuminance × exposure / π
    sun_color: vec4<f32>,
    // rgb distance fog colour, a density (1/m)
    fog_color: vec4<f32>,
    // volumetric fog: extinction (1/m), base height, falloff above it (1/m), 0
    fog_vol: vec4<f32>,
    // ground grid: min x, min z, 1/cell, 1 = valid
    grid: vec4<f32>,
    // one bit per grid cell: water
    water: array<vec4<u32>, 2>,
    lights: array<Light, 4>,
    // 16 × 16 ground heights (row = z)
    heights: array<vec4<f32>, 64>,
}

struct Emitter {
    // xyz origin (fires), w kind
    origin: vec4<f32>,
    p0: vec4<f32>,
    p1: vec4<f32>,
    p2: vec4<f32>,
    // rgb tint, a alpha
    color: vec4<f32>,
}

@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var<uniform> em: Emitter;
#ifdef MULTISAMPLED
@group(0) @binding(2) var depth_tex: texture_depth_multisampled_2d;
#else
@group(0) @binding(2) var depth_tex: texture_depth_2d;
#endif

const KIND_RAIN: u32 = 0u;
const KIND_SNOW: u32 = 1u;
const KIND_SPLASH: u32 = 2u;
const KIND_FLAME: u32 = 3u;
const KIND_EMBER: u32 = 4u;
const KIND_SMOKE: u32 = 5u;
const TAU: f32 = 6.2831853;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    // rgb radiance (already × strength and fog transmittance), a coverage
    @location(1) color: vec4<f32>,
    // kind, seed 0..1, age 0..1, variant
    @location(2) data: vec4<f32>,
    // rgb fog colour × fog amount (× coverage in the fragment), a unused
    @location(3) fog: vec4<f32>,
    // view depth of the particle, soft-fade distance
    @location(4) zsoft: vec2<f32>,
}

// PCG hash (O'Neill 2014; the 32-bit output permutation as in Jarzynski & Olano, "Hash Functions for GPU
// Rendering", JCGT 2020).
fn pcg(v: u32) -> u32 {
    let s = v * 747796405u + 2891336453u;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}

fn rnd(id: u32, k: u32) -> f32 {
    return f32(pcg(id * 16u + k) >> 8u) / 16777216.0;
}

fn rnd2(id: u32, cycle: f32, k: u32) -> f32 {
    return f32(pcg(pcg(id * 16u + k) + u32(i32(cycle))) >> 8u) / 16777216.0;
}

fn vnoise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = p - i;
    let u = f * f * (3.0 - 2.0 * f);
    let ix = u32(i32(i.x));
    let iy = u32(i32(i.y));
    let a = f32(pcg(ix + pcg(iy)) >> 8u) / 16777216.0;
    let b = f32(pcg(ix + 1u + pcg(iy)) >> 8u) / 16777216.0;
    let c = f32(pcg(ix + pcg(iy + 1u)) >> 8u) / 16777216.0;
    let d = f32(pcg(ix + 1u + pcg(iy + 1u)) >> 8u) / 16777216.0;
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn fbm(p: vec2<f32>) -> f32 {
    return vnoise(p) * 0.6 + vnoise(p * 2.13 + vec2<f32>(17.3, 5.1)) * 0.4;
}

// Light arriving at `p` from every side (particles are tiny diffuse scatterers): ambient + sun + local lights.
// `forward` > 0 adds a forward-scattering lobe for lights behind the particle (rain and snow glitter against a
// lamp or the fire). `size2` = the particle's radius², the closest a light can effectively be to it (a smoke
// puff around the flame is not a point).
fn lit(p: vec3<f32>, forward: f32, size2: f32) -> vec3<f32> {
    let to_cam = normalize(view.cam_pos.xyz - p);
    let sun_fwd = pow(max(dot(-to_cam, view.sun_dir.xyz), 0.0), 8.0);
    var c = view.ambient.rgb + view.sun_color.rgb * (0.35 + forward * 2.0 * sun_fwd);
    for (var i = 0u; i < 4u; i++) {
        let l = view.lights[i];
        let d = l.pos_range.xyz - p;
        let d2 = dot(d, d);
        let r2 = l.pos_range.w * l.pos_range.w;
        if d2 >= r2 {
            continue;
        }
        let k = d2 / r2;
        let w = 1.0 - k * k;
        var att = w * w / max(d2, size2);
        let dir = d * inverseSqrt(max(d2, 1e-6));
        if l.dir_cone.w > -1.5 {
            att *= smoothstep(l.dir_cone.w, l.color.a, dot(-dir, l.dir_cone.xyz));
        }
        let fwd = pow(max(dot(-to_cam, dir), 0.0), 6.0);
        c += l.color.rgb * att * (1.0 + forward * 3.0 * fwd);
    }
    return c;
}

// Fog between the camera and `p`: x = what is left of the particle's light, y = share of distance-fog colour.
fn fog_at(p: vec3<f32>) -> vec2<f32> {
    let d = distance(p, view.cam_pos.xyz);
    let fd = 1.0 - exp(-view.fog_color.a * d);
    // height fog: density σ·exp(-k·max(y − base, 0)); Simpson's rule over the segment
    let y0 = view.cam_pos.y;
    let y1 = p.y;
    let k = view.fog_vol.z;
    let b = view.fog_vol.y;
    let e0 = exp(-k * max(y0 - b, 0.0));
    let e1 = exp(-k * max(y1 - b, 0.0));
    let em_ = exp(-k * max((y0 + y1) * 0.5 - b, 0.0));
    let t = exp(-view.fog_vol.x * d * (e0 + 4.0 * em_ + e1) / 6.0);
    return vec2<f32>((1.0 - fd) * t, fd);
}

fn ground_height(xz: vec2<f32>) -> f32 {
    let g = clamp((xz - view.grid.xy) * view.grid.z, vec2<f32>(0.0), vec2<f32>(14.999));
    let i = vec2<u32>(g);
    let f = g - vec2<f32>(i);
    let a = i.x + i.y * 16u;
    let h00 = view.heights[a >> 2u][a & 3u];
    let h10 = view.heights[(a + 1u) >> 2u][(a + 1u) & 3u];
    let h01 = view.heights[(a + 16u) >> 2u][(a + 16u) & 3u];
    let h11 = view.heights[(a + 17u) >> 2u][(a + 17u) & 3u];
    return mix(mix(h00, h10, f.x), mix(h01, h11, f.x), f.y);
}

fn is_water(xz: vec2<f32>) -> bool {
    let g = clamp((xz - view.grid.xy) * view.grid.z, vec2<f32>(0.0), vec2<f32>(14.999));
    let i = vec2<u32>(g);
    let a = i.x + i.y * 16u;
    return ((view.water[a >> 7u][(a >> 5u) & 3u] >> (a & 31u)) & 1u) == 1u;
}

// Centre of the rain/snow box: around the camera, pushed toward where it looks.
fn box_centre(r: f32, h: f32) -> vec3<f32> {
    let fwd = cross(view.up.xyz, view.right.xyz);
    let f = normalize(vec3<f32>(fwd.x, 0.0, fwd.z) + vec3<f32>(1e-5, 0.0, 0.0));
    return view.cam_pos.xyz + f * (r * 0.6) + vec3<f32>(0.0, h * 0.12, 0.0);
}

@vertex
fn vs(@builtin(vertex_index) vi: u32) -> VOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(-1.0, 1.0),
        vec2<f32>(-1.0, 1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
    );
    let uv = corners[vi % 6u];
    let id = vi / 6u + u32(em.p2.x);
    let kind = u32(em.origin.w);
    let t = view.cam_pos.w;
    let cam = view.cam_pos.xyz;
    let right = view.right.xyz;
    let up = view.up.xyz;
    let px = view.up.w;

    var o: VOut;
    o.uv = uv;
    o.data = vec4<f32>(em.origin.w, rnd(id, 9u), 0.0, 0.0);
    o.fog = vec4<f32>(0.0);
    o.zsoft = vec2<f32>(0.0, 0.05);
    var world = vec3<f32>(0.0);
    // radiance and coverage before fog
    var rgb = vec3<f32>(0.0);
    var cover = 0.0;
    var alive = true;

    if kind == KIND_RAIN || kind == KIND_SNOW {
        let r = em.p0.x;
        let h = em.p0.y;
        let box = vec3<f32>(2.0 * r, h, 2.0 * r);
        let centre = box_centre(r, h);
        let base = vec3<f32>(rnd(id, 0u), rnd(id, 1u), rnd(id, 2u)) * box;
        let wind = vec3<f32>(em.p1.x, 0.0, em.p1.y);
        if kind == KIND_RAIN {
            let vel = wind + vec3<f32>(0.0, -em.p0.z * (0.8 + 0.4 * rnd(id, 3u)), 0.0);
            let rel = fract((base + vel * t - centre) / box + 0.5) * box - 0.5 * box;
            let p = centre + rel;
            let d = distance(p, cam);
            let axis = normalize(vel);
            let side = normalize(cross(axis, p - cam) + vec3<f32>(1e-6, 0.0, 0.0));
            let want = em.p1.z;
            let w = max(want, d * em.p2.y / px);
            let len = em.p0.w * (0.7 + 0.6 * rnd(id, 4u));
            world = p + axis * (uv.y * len * 0.5) + side * (uv.x * w * 0.5);
            let edge = max(abs(rel.x), abs(rel.z)) / r;
            let fade = (1.0 - smoothstep(0.75, 1.0, edge)) * (1.0 - smoothstep(0.8, 1.0, abs(rel.y) * 2.0 / h)) * smoothstep(0.3, 1.2, d);
            let a = em.color.a * fade * min(want / w, 1.0);
            rgb = lit(p, 1.0, 0.04) * em.color.rgb * a * em.p2.z;
            cover = a * 0.25;
            o.zsoft = vec2<f32>(0.0, 0.1);
        } else {
            let vel = wind + vec3<f32>(0.0, -em.p0.z * (0.6 + 0.8 * rnd(id, 3u)), 0.0);
            let rel = fract((base + vel * t - centre) / box + 0.5) * box - 0.5 * box;
            let ph = vec2<f32>(rnd(id, 4u), rnd(id, 5u));
            let wob = vec3<f32>(sin(t * (0.7 + 1.3 * ph.x) + ph.y * TAU), 0.25 * sin(t * (1.1 + ph.y) + ph.x * TAU), cos(t * (0.5 + 1.1 * ph.y) + ph.x * TAU)) * em.p1.z;
            let p = centre + rel + wob;
            let d = distance(p, cam);
            let want = em.p0.w * (0.6 + 0.8 * rnd(id, 6u));
            let s = max(want, d * em.p2.y / px);
            world = p + (right * uv.x + up * uv.y) * s;
            let edge = max(abs(rel.x), abs(rel.z)) / r;
            let fade = (1.0 - smoothstep(0.75, 1.0, edge)) * (1.0 - smoothstep(0.8, 1.0, abs(rel.y) * 2.0 / h)) * smoothstep(0.5, 1.6, d);
            let a = em.color.a * fade * min((want * want) / (s * s), 1.0);
            rgb = lit(p, 0.6, 0.04) * em.color.rgb * a * em.p2.z;
            cover = a * 0.8;
            o.zsoft = vec2<f32>(0.0, 0.05);
        }
    } else if kind == KIND_SPLASH {
        let r = em.p0.x;
        let life = em.p0.y * (0.7 + 0.6 * rnd(id, 0u));
        let ph = t / life + rnd(id, 1u);
        let cycle = floor(ph);
        let age = fract(ph);
        let centre = box_centre(r, 0.0).xz;
        let base = vec2<f32>(rnd2(id, cycle, 2u), rnd2(id, cycle, 3u)) * (2.0 * r);
        let rel = fract((base - centre) / (2.0 * r) + 0.5) * (2.0 * r) - r;
        let xz = centre + rel;
        let y = ground_height(xz);
        let water = is_water(xz);
        let p = vec3<f32>(xz.x, y, xz.y);
        let d = distance(p, cam);
        let edge = max(abs(rel.x), abs(rel.y)) / r;
        var a = em.color.a * (1.0 - smoothstep(0.7, 1.0, edge)) * (1.0 - age) * (1.0 - age);
        let crown = (id & 1u) == 1u && !water;
        if crown {
            // a small upward spray where a drop hits the ground
            let s = em.p0.z * (0.6 + 0.8 * rnd2(id, cycle, 4u)) * (0.4 + 0.6 * sqrt(age));
            let sz = max(s, d * 1.5 / px);
            world = p + right * (uv.x * sz) + vec3<f32>(0.0, (uv.y + 1.0) * sz * 0.6 + 0.01, 0.0);
            o.data.w = 1.0;
        } else {
            // an expanding ring lying on the surface (bigger and slower on water)
            let s0 = select(em.p0.z, em.p0.w, water) * (0.7 + 0.6 * rnd2(id, cycle, 4u));
            let s = s0 * (0.25 + 0.75 * age);
            world = p + vec3<f32>(uv.x * s, 0.015, uv.y * s);
            a *= select(0.7, 1.0, water);
        }
        rgb = lit(p + vec3<f32>(0.0, 0.05, 0.0), 0.5, 0.04) * em.color.rgb * a * em.p2.z;
        cover = a * 0.15;
        o.data.z = age;
        o.zsoft = vec2<f32>(0.03, 0.02);
        alive = view.grid.w > 0.5 && a > 0.002;
    } else if kind == KIND_FLAME {
        let radius = em.p0.x;
        let height = em.p0.y;
        let life = 0.55 + 0.5 * rnd(id, 0u);
        let ph = t * em.p1.z / life + rnd(id, 1u);
        let cycle = floor(ph);
        let age = fract(ph);
        let ang = rnd2(id, cycle, 2u) * TAU;
        let rad = radius * 0.7 * sqrt(rnd2(id, cycle, 3u)) * (1.0 - 0.75 * age);
        let reach = 0.35 + 0.65 * rnd2(id, cycle, 4u);
        let rise = height * reach * pow(age, 0.9) * 0.6;
        let wind = vec3<f32>(em.p1.x, 0.0, em.p1.y);
        let sway = vec3<f32>(sin(t * 5.3 + f32(id)), 0.0, cos(t * 4.1 + f32(id) * 1.7)) * (0.07 * radius + 0.1 * age * radius);
        let p = em.origin.xyz + vec3<f32>(cos(ang) * rad, rise, sin(ang) * rad) + wind * (age * age * life * 0.3) + sway;
        let w = radius * (0.95 - 0.5 * age) * (0.7 + 0.5 * rnd2(id, cycle, 5u));
        let hgt = w * 2.4;
        let axis = normalize(vec3<f32>(wind.x * 0.12, 1.0, wind.z * 0.12));
        world = p + right * (uv.x * w) + axis * ((uv.y + 0.8) * hgt);
        let glow = smoothstep(0.0, 0.1, age) * pow(1.0 - age, 0.9);
        // luminance × exposure; the heat ramp is applied per pixel
        rgb = em.color.rgb * (em.p0.z * view.ambient.a * glow);
        cover = 0.0;
        o.data.z = age;
        o.data.w = glow;
        o.zsoft = vec2<f32>(0.0, 0.15 * radius);
    } else if kind == KIND_EMBER {
        let radius = em.p0.x;
        let life = 1.6 + 1.6 * rnd(id, 0u);
        let ph = t / life + rnd(id, 1u);
        let cycle = floor(ph);
        let age = fract(ph);
        let ang = rnd2(id, cycle, 2u) * TAU;
        let rad = radius * 0.6 * sqrt(rnd2(id, cycle, 3u));
        let speed = 0.7 + 0.9 * rnd2(id, cycle, 4u);
        let rise = em.p0.y * 0.3 + speed * life * age * (1.0 - 0.35 * age);
        let sw = rnd2(id, cycle, 5u) * TAU;
        let curl = vec3<f32>(sin(age * 9.0 + sw), 0.0, cos(age * 7.3 + sw * 1.3)) * (0.1 + 0.25 * age) * (0.5 + rise * 0.4);
        let wind = vec3<f32>(em.p1.x, 0.0, em.p1.y);
        let p = em.origin.xyz + vec3<f32>(cos(ang) * rad, rise, sin(ang) * rad) + curl + wind * (age * life * 0.8);
        let d = distance(p, cam);
        let want = em.p0.w * (0.6 + 0.8 * rnd(id, 6u));
        let s = max(want, d * 1.1 / px);
        world = p + (right * uv.x + up * uv.y) * s;
        let flick = 0.6 + 0.4 * sin(t * (17.0 + 9.0 * rnd(id, 7u)) + sw);
        let glow = smoothstep(0.0, 0.05, age) * (1.0 - age) * (1.0 - age) * flick * min((want * want) / (s * s), 1.0);
        // cooling: yellow → orange → red
        let heat = 1.0 - age;
        rgb = mix(vec3<f32>(1.0, 0.16, 0.02), vec3<f32>(1.0, 0.62, 0.2), heat * heat) * em.color.rgb * (em.p0.z * view.ambient.a * glow);
        cover = 0.0;
        alive = rnd2(id, cycle, 8u) < em.p1.w;
        o.zsoft = vec2<f32>(0.0, 0.03);
    } else {
        // smoke
        let life = 3.5 + 2.0 * rnd(id, 0u);
        let ph = t / life + rnd(id, 1u);
        let cycle = floor(ph);
        let age = fract(ph);
        let ang = rnd2(id, cycle, 2u) * TAU;
        let wind = vec3<f32>(em.p1.x, 0.0, em.p1.y);
        let rise = sqrt(em.p0.y) * 0.75 * life * age * (1.0 - 0.3 * age);
        let size = em.p0.x * (0.7 + em.p0.w * age) * (0.8 + 0.4 * rnd2(id, cycle, 3u));
        let drift = vec3<f32>(cos(ang), 0.0, sin(ang)) * (em.p0.x * 0.5 * age) + vec3<f32>(sin(t * 0.7 + ang), 0.0, cos(t * 0.6 + ang * 1.3)) * (0.12 * age);
        let p = em.origin.xyz + vec3<f32>(0.0, rise, 0.0) + drift + wind * (age * life * 0.7);
        world = p + (right * uv.x + up * uv.y) * size;
        let a = em.color.a * smoothstep(0.0, 0.25, age) * pow(1.0 - age, 1.3);
        rgb = lit(p, 0.0, max(size * size, 0.4)) * em.color.rgb * a;
        cover = a;
        o.data.z = age;
        o.zsoft = vec2<f32>(0.0, size * 0.6);
    }

    let f = fog_at(world);
    o.color = vec4<f32>(rgb * f.x, cover);
    o.fog = vec4<f32>(view.fog_color.rgb * f.y, 0.0);
    var clip = view.clip_from_world * vec4<f32>(world, 1.0);
    o.zsoft.x = clip.w;
    if !alive {
        clip = vec4<f32>(2.0, 2.0, 2.0, 1.0);
    }
    o.pos = clip;
    return o;
}

@fragment
fn fs(in: VOut) -> @location(0) vec4<f32> {
    // sample 0 of a multisampled depth buffer, mip 0 otherwise: the same call
    let d = textureLoad(depth_tex, vec2<i32>(in.pos.xy), 0);
    // infinite reverse-z perspective: ndc depth = near / view distance (0 = nothing drawn)
    let scene_z = view.right.w / max(d, 1e-7);
    let soft = clamp((scene_z - in.zsoft.x) / max(in.zsoft.y, 1e-4), 0.0, 1.0);
    if soft <= 0.0 {
        discard;
    }
    let kind = u32(in.data.x + 0.5);
    let uv = in.uv;
    let r = length(uv);
    var rgb = vec3<f32>(0.0);
    var a = 0.0;
    // how much this pixel is "a thing that moves": the reactive mask for a temporal resolve (see `fs` end)
    var mask = 0.0;
    if kind == KIND_RAIN {
        // bright head, fading tail (uv.y = +1 is the upper end)
        let m = (1.0 - uv.x * uv.x) * smoothstep(-1.0, -0.7, uv.y) * (1.0 - smoothstep(-0.4, 1.0, uv.y) * 0.85);
        rgb = in.color.rgb * m;
        a = in.color.a * m;
        mask = a * 3.0;
    } else if kind == KIND_SNOW {
        let m = 1.0 - smoothstep(0.25, 1.0, r);
        rgb = in.color.rgb * m;
        a = in.color.a * m;
    } else if kind == KIND_SPLASH {
        var m = 0.0;
        if in.data.w > 0.5 {
            // a short soft jet, widest at the ground
            let y = uv.y * 0.5 + 0.5;
            m = (1.0 - smoothstep(0.0, 1.0, abs(uv.x) * (1.0 + 2.5 * y))) * (1.0 - y) * (1.0 - y);
        } else {
            let thick = 0.28 - 0.18 * in.data.z;
            m = (1.0 - smoothstep(0.0, thick, abs(r - 0.72))) + 0.35 * (1.0 - smoothstep(0.0, thick * 0.8, abs(r - 0.35))) * in.data.z;
        }
        rgb = in.color.rgb * m;
        a = in.color.a * m;
    } else if kind == KIND_FLAME {
        // a teardrop eaten by noise that scrolls upward faster than the tongue rises
        let t = view.cam_pos.w;
        let seed = in.data.y * 37.0;
        let y01 = uv.y * 0.5 + 0.5;
        let n = fbm(vec2<f32>(uv.x * 1.7 + seed, uv.y * 1.3 - t * 2.6 + seed * 3.1));
        let n2 = vnoise(vec2<f32>(uv.x * 4.3 - seed, uv.y * 3.1 - t * 4.7));
        let wide = 1.0 + 2.4 * y01 * y01;
        let shape = length(vec2<f32>(uv.x * wide + (n - 0.5) * 0.9 * y01, uv.y * 0.95 + 0.05));
        let body = 1.0 - smoothstep(0.2, 1.0, shape + (n - 0.5) * 0.7 + (n2 - 0.5) * 0.45 * y01 + 0.12 * y01);
        let heat = body * in.data.w * (1.15 - 0.55 * y01);
        // heat ramp: deep red → orange → yellow → near white
        let c = mix(mix(vec3<f32>(0.75, 0.05, 0.0), vec3<f32>(1.0, 0.33, 0.03), smoothstep(0.0, 0.35, heat)), mix(vec3<f32>(1.0, 0.6, 0.1), vec3<f32>(1.0, 0.85, 0.42), smoothstep(0.6, 1.0, heat)), smoothstep(0.25, 0.6, heat));
        rgb = in.color.rgb * c * heat * heat;
        a = 0.0;
        mask = heat * 0.25;
    } else if kind == KIND_EMBER {
        let m = 1.0 - smoothstep(0.0, 1.0, r);
        rgb = in.color.rgb * m * m;
        a = 0.0;
        mask = m;
    } else {
        // smoke puff: soft disc with a ragged edge that drifts slowly
        let t = view.cam_pos.w;
        let seed = in.data.y * 53.0;
        let n = fbm(uv * 1.6 + vec2<f32>(seed, seed * 1.7 - t * 0.25));
        let m = 1.0 - smoothstep(0.15, 1.0, r + (n - 0.5) * 0.7);
        rgb = in.color.rgb * m * (0.75 + 0.5 * n);
        a = in.color.a * m;
    }
    rgb = (rgb + in.fog.rgb * a) * soft;
    a *= soft;
    // Under a temporal resolve the target's alpha is cleared by `dst.a × (1 − a)` (the pipeline's alpha blend):
    // additive particles get a little coverage there so the resolve sees them (FSR 2 calls this a reactive mask).
    a = mix(a, max(a, clamp(mask, 0.0, 1.0) * soft), view.screen.w);
    if view.screen.z < 0.5 {
        // display-referred target (the camera tone-maps in its draw shaders): soft clip instead of bloom
        rgb = vec3<f32>(1.0) - exp(-rgb);
    }
    return vec4<f32>(rgb, a);
}
