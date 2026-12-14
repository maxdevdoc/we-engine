// we-probes: incremental GPU ray tracer that fills the probe cache (reflection cubemaps + irradiance grid).
// One invocation = one work item (a cubemap texel of one mip, or one direction of one irradiance probe);
// it traces `spp` rays through a BVH of the simplified static scene, adds them to its running sum in `acc`
// and writes the running mean to the output texture. Items, ranges and sample counts come from the CPU
// scheduler (lib.rs), which spends at most `ReflectionQuality::probe_rays` rays per frame and stops once
// every item has its target sample count (= memoized until the scene changes).
//
// Plain WGSL (no Bevy imports), no textures sampled (bounce light is read from `acc`), so no uniformity rules
// are involved; no 64-bit atomics; no `let x = <texture>` (WE-0002).

struct Batch {
    // x: kind (0 reflection, 1 irradiance), y: volume, z: first item, w: item count
    a: vec4<u32>,
    // x: samples this pass, y: samples already accumulated (0 = reset), z: acc offset, w: mip
    b: vec4<u32>,
    // x: face size of this mip, y: mip count, z: frame seed, w: unused
    c: vec4<u32>,
    // x: roughness of this mip (perceptual), y: unused
    d: vec4<f32>,
}

struct Light {
    // xyz position (point/spot) or direction *to* the light (directional); w: kind 0 point, 1 spot, 2 dir
    pos: vec4<f32>,
    // rgb: intensity (cd for point/spot = lm/4π, lux for directional); w: range
    color: vec4<f32>,
    // spot: xyz direction the spot points to, w: cos outer;
    dir: vec4<f32>,
    // x: cos inner
    spot: vec4<f32>,
}

struct Volume {
    // xyz centre, w: irradiance acc offset (items)
    center: vec4<f32>,
    // xyz half extents, w: reflection acc offset of mip 0 (items)
    half: vec4<f32>,
    // xyz irradiance grid dims, w: 1 if the volume exists
    grid: vec4<u32>,
}

struct Scene {
    lights: array<Light, 16>,
    volumes: array<Volume, 4>,
    // x: light count, y: node count, z: irradiance atlas max dims x, w: ... (packed in grid_max)
    counts: vec4<u32>,
    // xyz: max grid dims per volume (atlas layout), w: unused
    grid_max: vec4<u32>,
    sky_zenith: vec4<f32>,
    sky_horizon: vec4<f32>,
    // rgb ground radiance, w: ray bias (m)
    sky_ground: vec4<f32>,
}

@group(0) @binding(0) var<uniform> batch: Batch;
@group(0) @binding(1) var<storage, read> nodes: array<vec4<u32>>;
@group(0) @binding(2) var<storage, read> tris: array<vec4<u32>>;
@group(0) @binding(3) var<storage, read> mats: array<vec4<f32>>;
@group(0) @binding(4) var<uniform> scene: Scene;
@group(0) @binding(5) var<storage, read_write> acc: array<vec4<f32>>;

const PI: f32 = 3.14159265;
const FAR: f32 = 1.0e30;

fn pcg(v: u32) -> u32 {
    let s = v * 747796405u + 2891336453u;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}

struct Rng { s: u32 }

fn rnd(r: ptr<function, Rng>) -> f32 {
    (*r).s = pcg((*r).s);
    return f32((*r).s >> 8u) / 16777216.0;
}

fn onb(n: vec3<f32>) -> mat3x3<f32> {
    let s = select(-1.0, 1.0, n.z >= 0.0);
    let a = -1.0 / (s + n.z);
    let b = n.x * n.y * a;
    let t = vec3(1.0 + s * n.x * n.x * a, s * b, -s * n.x);
    let bt = vec3(b, s + n.y * n.y * a, -n.y);
    return mat3x3<f32>(t, bt, n);
}

fn cosine_dir(n: vec3<f32>, u1: f32, u2: f32) -> vec3<f32> {
    let r = sqrt(u1);
    let phi = 2.0 * PI * u2;
    let l = vec3(r * cos(phi), r * sin(phi), sqrt(max(0.0, 1.0 - u1)));
    return normalize(onb(n) * l);
}

// GGX half-vector around n (Karis 2013, "Real Shading in Unreal Engine 4", importance sampling).
fn ggx_half(n: vec3<f32>, alpha: f32, u1: f32, u2: f32) -> vec3<f32> {
    let a2 = alpha * alpha;
    let phi = 2.0 * PI * u1;
    let ct = sqrt((1.0 - u2) / (1.0 + (a2 - 1.0) * u2));
    let st = sqrt(max(0.0, 1.0 - ct * ct));
    return normalize(onb(n) * vec3(st * cos(phi), st * sin(phi), ct));
}

// WebGPU cube face convention: +X, -X, +Y, -Y, +Z, -Z; (s, t) in [-1, 1], t down.
fn face_dir(face: u32, s: f32, t: f32) -> vec3<f32> {
    switch face {
        case 0u: { return normalize(vec3(1.0, -t, -s)); }
        case 1u: { return normalize(vec3(-1.0, -t, s)); }
        case 2u: { return normalize(vec3(s, 1.0, t)); }
        case 3u: { return normalize(vec3(s, -1.0, -t)); }
        case 4u: { return normalize(vec3(s, -t, 1.0)); }
        default: { return normalize(vec3(-s, -t, -1.0)); }
    }
}

fn sky(d: vec3<f32>) -> vec3<f32> {
    if (d.y < 0.0) {
        return scene.sky_ground.rgb;
    }
    return mix(scene.sky_horizon.rgb, scene.sky_zenith.rgb, sqrt(d.y));
}

struct Hit {
    t: f32,
    tri: u32,
}

fn safe_inv(d: vec3<f32>) -> vec3<f32> {
    let e = vec3(1.0e-8);
    let dd = select(d, select(-e, e, d >= vec3(0.0)), abs(d) < e);
    return 1.0 / dd;
}

fn slab(o: vec3<f32>, inv: vec3<f32>, mn: vec3<f32>, mx: vec3<f32>, tmax: f32) -> bool {
    let t0 = (mn - o) * inv;
    let t1 = (mx - o) * inv;
    let tn = min(t0, t1);
    let tf = max(t0, t1);
    let a = max(max(tn.x, tn.y), max(tn.z, 0.0));
    let b = min(min(tf.x, tf.y), tf.z);
    return b >= a && a < tmax;
}

// Entry distance of the ray into node `idx`'s box, or FAR when it misses (or starts beyond tmax).
fn node_t(o: vec3<f32>, inv: vec3<f32>, idx: u32, tmax: f32) -> f32 {
    let n0 = nodes[idx * 2u];
    let n1 = nodes[idx * 2u + 1u];
    let t0 = (bitcast<vec3<f32>>(n0.xyz) - o) * inv;
    let t1 = (bitcast<vec3<f32>>(n1.xyz) - o) * inv;
    let tn = min(t0, t1);
    let tf = max(t0, t1);
    let a = max(max(tn.x, tn.y), max(tn.z, 0.0));
    let b = min(min(tf.x, tf.y), tf.z);
    return select(FAR, a, b >= a && a < tmax);
}

// Closest hit (any_hit = true: stop at the first opaque hit, for shadow rays).
fn trace(o: vec3<f32>, d: vec3<f32>, tmax: f32, any_hit: bool) -> Hit {
    var hit = Hit(tmax, 0xffffffffu);
    if (scene.counts.y == 0u) {
        return hit;
    }
    let inv = safe_inv(d);
    // Ordered traversal: near child first; entry distances kept on the stack to skip boxes behind the hit.
    var stack: array<u32, 40>;
    var stack_t: array<f32, 40>;
    var sp = 0u;
    let t_root = node_t(o, inv, 0u, hit.t);
    if (t_root < FAR) {
        stack[0] = 0u;
        stack_t[0] = t_root;
        sp = 1u;
    }
    loop {
        if (sp == 0u) { break; }
        sp -= 1u;
        let idx = stack[sp];
        if (stack_t[sp] >= hit.t) { continue; }
        let n0 = nodes[idx * 2u];
        let n1 = nodes[idx * 2u + 1u];
        let a = n0.w;
        let count = n1.w;
        if (count > 0u) {
            for (var i = a; i < a + count; i += 1u) {
                let v0 = bitcast<vec3<f32>>(tris[i * 3u].xyz);
                let e1 = bitcast<vec3<f32>>(tris[i * 3u + 1u].xyz);
                let e2 = bitcast<vec3<f32>>(tris[i * 3u + 2u].xyz);
                // Möller–Trumbore
                let p = cross(d, e2);
                let det = dot(e1, p);
                if (abs(det) < 1.0e-12) { continue; }
                let id = 1.0 / det;
                let s = o - v0;
                let u = dot(s, p) * id;
                if (u < 0.0 || u > 1.0) { continue; }
                let q = cross(s, e1);
                let v = dot(d, q) * id;
                if (v < 0.0 || u + v > 1.0) { continue; }
                let tt = dot(e2, q) * id;
                if (tt > 1.0e-4 && tt < hit.t) {
                    // Shadow rays pass through emitters (a bulb around its own light).
                    if (any_hit && mats[tris[i * 3u].w * 2u].w > 0.5) { continue; }
                    hit.t = tt;
                    hit.tri = i;
                    if (any_hit) { return hit; }
                }
            }
        } else if (sp + 2u <= 40u) {
            let l = idx + 1u;
            let tl = node_t(o, inv, l, hit.t);
            let tr = node_t(o, inv, a, hit.t);
            if (tl < FAR && tr < FAR) {
                // push the far child first so the near one is popped next
                let near_l = tl <= tr;
                stack[sp] = select(l, a, near_l);
                stack_t[sp] = select(tl, tr, near_l);
                stack[sp + 1u] = select(a, l, near_l);
                stack_t[sp + 1u] = select(tr, tl, near_l);
                sp += 2u;
            } else if (tl < FAR) {
                stack[sp] = l;
                stack_t[sp] = tl;
                sp += 1u;
            } else if (tr < FAR) {
                stack[sp] = a;
                stack_t[sp] = tr;
                sp += 1u;
            }
        }
    }
    return hit;
}

fn visible(o: vec3<f32>, d: vec3<f32>, dist: f32) -> bool {
    return trace(o, d, dist, true).tri == 0xffffffffu;
}

// Direct irradiance / π from the static lights at p (normal n), with BVH shadow rays.
fn direct(p: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    var e = vec3(0.0);
    let bias = scene.sky_ground.w;
    for (var i = 0u; i < scene.counts.x; i += 1u) {
        let l = scene.lights[i];
        let kind = u32(l.pos.w);
        var ldir: vec3<f32>;
        var dist: f32;
        var irr: vec3<f32>;
        if (kind == 2u) {
            ldir = normalize(l.pos.xyz);
            dist = FAR;
            irr = l.color.rgb;
        } else {
            let v = l.pos.xyz - p;
            dist = length(v);
            ldir = v / max(dist, 1.0e-4);
            // Bevy's range window: (1 - (d/r)^4)^2 / d^2
            let r = l.color.w;
            let f = saturate(1.0 - pow(dist / r, 4.0));
            irr = l.color.rgb * f * f / max(dist * dist, 1.0e-4);
            if (kind == 1u) {
                let c = dot(-ldir, normalize(l.dir.xyz));
                let st = saturate((c - l.dir.w) / max(l.spot.x - l.dir.w, 1.0e-4));
                irr *= st * st;
            }
        }
        let ndl = dot(n, ldir);
        if (ndl <= 0.0 || max(irr.r, max(irr.g, irr.b)) <= 0.0) { continue; }
        if (visible(p + n * bias, ldir, dist - 2.0 * bias)) {
            e += irr * ndl;
        }
    }
    return e / PI;
}

// Irradiance/π from the grid of `vol` at p (normal n), trilinear over the accumulating sums (bounce light).
fn grid_irradiance(vol: u32, p: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let v = scene.volumes[vol];
    let g = vec3<f32>(v.grid.xyz);
    let local = (p - v.center.xyz) / (2.0 * v.half.xyz) + 0.5;
    let gp = clamp(local * g - 0.5, vec3(0.0), g - 1.0);
    let i0 = vec3<u32>(floor(gp));
    let f = gp - floor(gp);
    let base = u32(v.center.w);
    let n2 = n * n;
    var sum = vec3(0.0);
    for (var c = 0u; c < 8u; c += 1u) {
        let o = vec3<u32>(c & 1u, (c >> 1u) & 1u, (c >> 2u) & 1u);
        let ii = min(i0 + o, v.grid.xyz - 1u);
        let w3 = select(1.0 - f, f, o == vec3(1u));
        let w = w3.x * w3.y * w3.z;
        if (w <= 0.0) { continue; }
        let probe = (ii.z * v.grid.y + ii.y) * v.grid.x + ii.x;
        let px = acc[base + probe * 6u + select(1u, 0u, n.x >= 0.0)];
        let py = acc[base + probe * 6u + select(3u, 2u, n.y >= 0.0)];
        let pz = acc[base + probe * 6u + select(5u, 4u, n.z >= 0.0)];
        let mx = px.rgb / max(px.w, 1.0);
        let my = py.rgb / max(py.w, 1.0);
        let mz = pz.rgb / max(pz.w, 1.0);
        sum += w * (mx * n2.x + my * n2.y + mz * n2.z);
    }
    return sum;
}

fn inside(vol: u32, p: vec3<f32>) -> bool {
    let v = scene.volumes[vol];
    return v.grid.w == 1u && all(abs(p - v.center.xyz) <= v.half.xyz);
}

// Radiance arriving at o from direction d.
fn radiance(o: vec3<f32>, d: vec3<f32>, vol: u32) -> vec3<f32> {
    let h = trace(o, d, FAR, false);
    if (h.tri == 0xffffffffu) {
        return sky(d);
    }
    let e1 = bitcast<vec3<f32>>(tris[h.tri * 3u + 1u].xyz);
    let e2 = bitcast<vec3<f32>>(tris[h.tri * 3u + 2u].xyz);
    let mi = tris[h.tri * 3u].w;
    var n = normalize(cross(e1, e2));
    if (dot(n, d) > 0.0) { n = -n; }
    let p = o + d * h.t;
    let albedo = mats[mi * 2u].rgb;
    let emissive = mats[mi * 2u + 1u].rgb;
    var indirect = vec3(0.0);
    // Bounce light: from the hit's own volume grid (memoized multi-bounce, DDGI-style feedback).
    for (var k = 0u; k < 4u; k += 1u) {
        if (inside(k, p)) {
            indirect = grid_irradiance(k, p, n);
            break;
        }
    }
    return emissive + albedo * (direct(p, n) + indirect);
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= batch.a.w) { return; }
    let item = batch.a.z + gid.x;
    let vol = batch.a.y;
    let v = scene.volumes[vol];
    let spp = batch.b.x;
    let done = batch.b.y;
    let slot = batch.b.z + item;
    var rng = Rng(pcg(item * 9781u + batch.c.z * 6271u + vol * 7919u + batch.b.w * 104729u));
    var sum = vec4(0.0);
    if (done > 0u) {
        sum = acc[slot];
    }
    if (batch.a.x == 0u) {
        // Reflection texel: (face, y, x) of this mip.
        let size = batch.c.x;
        let face = item / (size * size);
        let rem = item % (size * size);
        let px = vec2<f32>(f32(rem % size), f32(rem / size));
        let rough = batch.d.x;
        let alpha = max(rough * rough, 1.0e-3);
        for (var s = 0u; s < spp; s += 1u) {
            let j = vec2(rnd(&rng), rnd(&rng));
            let st = (px + j) / f32(size) * 2.0 - 1.0;
            let n = face_dir(face, st.x, st.y);
            var l = n;
            var w = 1.0;
            if (rough > 0.0) {
                // Prefiltered (split-sum) lobe with V = N: L = reflect(-N, H), weight N·L.
                let h = ggx_half(n, alpha, rnd(&rng), rnd(&rng));
                l = normalize(2.0 * dot(n, h) * h - n);
                w = dot(n, l);
                if (w <= 0.0) { continue; }
            }
            sum += vec4(radiance(v.center.xyz, l, vol) * w, w);
        }
    } else {
        // Irradiance probe direction: ambient cube axis (+X, -X, +Y, -Y, +Z, -Z), cosine-weighted rays.
        let probe = item / 6u;
        let axis = item % 6u;
        let g = v.grid.xyz;
        let ip = vec3<u32>(probe % g.x, (probe / g.x) % g.y, probe / (g.x * g.y));
        let pos = v.center.xyz + ((vec3<f32>(ip) + 0.5) / vec3<f32>(g) - 0.5) * 2.0 * v.half.xyz;
        var n = vec3(0.0);
        let sgn = select(-1.0, 1.0, (axis & 1u) == 0u);
        if (axis < 2u) { n.x = sgn; } else if (axis < 4u) { n.y = sgn; } else { n.z = sgn; }
        for (var s = 0u; s < spp; s += 1u) {
            let d = cosine_dir(n, rnd(&rng), rnd(&rng));
            sum += vec4(radiance(pos, d, vol), 1.0);
        }
    }
    acc[slot] = sum;
    let mean = sum.rgb / max(sum.w, 1.0e-6);
    store(item, vol, mean);
}
