// we-light film pass (film.rs): one full-screen pass instead of Bevy's tonemapping, for cameras with `Film`.
// Scene light (linear, HDR) -> exposure, white balance, vignette -> AgX curve -> grade (contrast, saturation, tints
// of shadows and highlights) -> grain, black bars. No LUT, no sampler: one pipeline with one 2D texture.
// AgX: Troy Sobotka; the matrices and the polynomial are Benjamin Wrensch's "Minimal AgX Implementation" (MIT).

struct Film {
    // rgb: exposure x white balance, w: contrast
    gain: vec4<f32>,
    // rgb: tint of the shadows (offset around 0), w: saturation
    shadows: vec4<f32>,
    // rgb: tint of the highlights (offset around 0), w: vignette 0..1
    highlights: vec4<f32>,
    // x: grain, y: half height of the picture between the bars (0..1, 1 = no bars), z: noise seed, w: unused
    misc: vec4<f32>,
}

@group(0) @binding(0) var<uniform> film: Film;
@group(0) @binding(1) var scene: texture_2d<f32>;

const LUMA: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

fn agx(c: vec3<f32>) -> vec3<f32> {
    let m = mat3x3<f32>(
        0.842479062253094, 0.0423282422610123, 0.0423756549057051,
        0.0784335999999992, 0.878468636469772, 0.0784336,
        0.0792237451477643, 0.0791661274605434, 0.879142973793104,
    );
    let ev = clamp(log2(max(m * c, vec3<f32>(1.0e-10))), vec3<f32>(-12.47393), vec3<f32>(4.026069));
    let x = (ev + 12.47393) / 16.499999;
    let x2 = x * x;
    let x4 = x2 * x2;
    return 15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x + 0.4298 * x2 + 0.1191 * x - 0.00232;
}

fn agx_out(c: vec3<f32>) -> vec3<f32> {
    let m = mat3x3<f32>(
        1.19687900512017, -0.0528968517574562, -0.0529716355144438,
        -0.0980208811401368, 1.15190312990417, -0.0980434501171241,
        -0.0990297440797205, -0.0989611768448433, 1.15107367264116,
    );
    return m * c;
}

fn hash(p: vec2<f32>) -> f32 {
    var q = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    q += dot(q, q.yzx + 33.33);
    return fract((q.x + q.y) * q.z);
}

@fragment
fn fragment(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let src = textureLoad(scene, vec2<i32>(position.xy), 0);
    let size = vec2<f32>(textureDimensions(scene));
    let at = position.xy / size * 2.0 - 1.0;

    // the lens darkens the light itself, before the curve: lamps in the corners stay lamps
    let edge = smoothstep(0.35, 1.9, dot(at, at));
    var c = max(src.rgb, vec3<f32>(0.0)) * film.gain.rgb * (1.0 - film.highlights.w * edge);

    c = max(agx(c), vec3<f32>(0.0));
    c = pow(c, vec3<f32>(film.gain.w));
    let l = dot(c, LUMA);
    c = max(l + (c - l) * film.shadows.w, vec3<f32>(0.0));
    // split tone: black stays nearly black and white stays white
    let dark = (1.0 - smoothstep(0.0, 0.55, l)) * smoothstep(0.0, 0.12, l);
    let bright = smoothstep(0.3, 0.75, l) * (1.0 - smoothstep(0.8, 1.0, l));
    c += film.shadows.rgb * dark + film.highlights.rgb * bright;
    c = agx_out(c);

    let noise = hash(position.xy + film.misc.z * vec2<f32>(37.0, 17.0)) - 0.5;
    c += noise * film.misc.x * (1.0 - 0.7 * l);
    if (abs(at.y) > film.misc.y) {
        c = vec3<f32>(0.0);
    }
    // the target is linear (16-bit float); alpha is the upscaler's reactive mask: passed on
    return vec4<f32>(pow(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(2.2)), src.a);
}
