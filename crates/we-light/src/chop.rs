//! The small waves of the sea as one looping texture (decision 0042).
//!
//! A wind-sea spectrum (random phases, deep-water dispersion ω² = g·k, directions spread around the wind) on a square
//! patch of [`PATCH_M`] metres is summed by inverse FFT into [`FRAMES`] frames of a loop of [`LOOP_S`] seconds: slope x,
//! slope z, height, and how much the crests fold (small whitecaps). Tessendorf, "Simulating Ocean Water" (SIGGRAPH
//! 2001), with the frequencies rounded to the loop. The shader reads it at two or three patch sizes; a patch `s` times
//! smaller runs `sqrt(s)` times faster, which is the same dispersion law, so one texture serves all of them.

use bevy::asset::RenderAssetUsages;
use bevy::image::{Image, ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::prelude::Vec2;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat, TextureViewDescriptor, TextureViewDimension};
use std::f32::consts::PI;

/// Texels per side.
pub const SIZE: usize = 128;
pub const FRAMES: usize = 48;
/// Patch size the loop was computed for, m.
pub const PATCH_M: f32 = 24.0;
pub const LOOP_S: f32 = 6.0;
/// Texture value 1 = this many standard deviations.
pub const RANGE: f32 = 3.5;
/// Waves per patch: shorter ones belong to the next smaller patch.
const K_MIN: f32 = 2.0;
const K_MAX: f32 = 15.0;

#[derive(Clone, Copy, Default)]
struct C(f32, f32);

/// In-place inverse FFT of a power-of-two row (no scaling).
fn ifft(a: &mut [C], tw: &[C]) {
    let n = a.len();
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if j > i {
            a.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let step = n / len;
        for s in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (w, x, y) = (tw[k * step], a[s + k], a[s + k + len / 2]);
                let t = C(y.0 * w.0 - y.1 * w.1, y.0 * w.1 + y.1 * w.0);
                a[s + k] = C(x.0 + t.0, x.1 + t.1);
                a[s + k + len / 2] = C(x.0 - t.0, x.1 - t.1);
            }
        }
        len *= 2;
    }
}

fn ifft2(a: &mut [C], tw: &[C]) {
    for row in a.chunks_exact_mut(SIZE) {
        ifft(row, tw);
    }
    let mut col = [C::default(); SIZE];
    for x in 0..SIZE {
        for y in 0..SIZE {
            col[y] = a[y * SIZE + x];
        }
        ifft(&mut col, tw);
        for y in 0..SIZE {
            a[y * SIZE + x] = col[y];
        }
    }
}

struct Wavelet {
    at: usize,
    k: Vec2,
    amp: f32,
    phase: f32,
    omega: f32,
}

/// The baked loop: texels (RGBA8, frame after frame) and the height deviation over the slope deviation of a 1 m patch.
pub struct Chop {
    pub texels: Vec<u8>,
    pub height_per_slope: f32,
}

pub fn bake(seed: u32) -> Chop {
    let tw: Vec<C> = (0..SIZE / 2).map(|k| (2.0 * PI * k as f32 / SIZE as f32).sin_cos()).map(|(s, c)| C(c, s)).collect();
    let mut rng = seed;
    let mut rnd = || {
        rng = rng.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
        let mut x = rng ^ (rng >> 16);
        x = x.wrapping_mul(0x7feb_352d);
        ((x ^ (x >> 15)) >> 8) as f32 / (1u32 << 24) as f32
    };
    let mut waves = vec![];
    let m = K_MAX as i32;
    for j in -m..=m {
        for i in -m..=m {
            let n = Vec2::new(i as f32, j as f32);
            let (len, a, b) = (n.length(), rnd(), rnd());
            if !(K_MIN..=K_MAX).contains(&len) {
                continue;
            }
            // waves run along +x, most of them within ±60°, a few against the wind
            let along = n.x / len;
            let spread = if along > 0.0 { 0.12 + along * along } else { 0.05 };
            let k = n * (2.0 * PI / PATCH_M);
            let quantum = 2.0 * PI / LOOP_S;
            waves.push(Wavelet {
                at: j.rem_euclid(SIZE as i32) as usize * SIZE + i.rem_euclid(SIZE as i32) as usize,
                k,
                // equal slope variance per octave: amplitude ~ k⁻² in two dimensions
                amp: spread * (-2.0 * a.max(1.0e-6).ln()).sqrt() / k.length_squared(),
                phase: b * 2.0 * PI,
                omega: ((9.81 * k.length()).sqrt() / quantum).round().max(1.0) * quantum,
            });
        }
    }
    // three complex transforms carry five real fields: slope x + i·slope z, height, horizontal strain xx + i·zz
    let n = SIZE * SIZE;
    let mut fields = vec![[0.0f32; 5]; n * FRAMES];
    let (mut s, mut h, mut j) = (vec![C::default(); n], vec![C::default(); n], vec![C::default(); n]);
    for f in 0..FRAMES {
        for v in [&mut s, &mut h, &mut j] {
            v.fill(C::default());
        }
        let t = f as f32 / FRAMES as f32 * LOOP_S;
        for w in &waves {
            // real field = the wave and its mirror; both are written so that real + i·real separate again
            let (sn, cs) = (w.phase - w.omega * t).sin_cos();
            let (re, im) = (w.amp * cs * 0.5, w.amp * sn * 0.5);
            let mirror = ((SIZE - w.at / SIZE) % SIZE) * SIZE + (SIZE - w.at % SIZE) % SIZE;
            let dir = w.k / w.k.length();
            // height a·cos → slope −k·a·sin, i.e. the spectrum times i·k; strain of the crests −k·dir²·a·cos
            let (sx, sz) = (C(-im * w.k.x, re * w.k.x), C(-im * w.k.y, re * w.k.y));
            s[w.at] = C(s[w.at].0 + sx.0 - sz.1, s[w.at].1 + sx.1 + sz.0);
            s[mirror] = C(s[mirror].0 + sx.0 + sz.1, s[mirror].1 - sx.1 + sz.0);
            h[w.at] = C(h[w.at].0 + re, h[w.at].1 + im);
            h[mirror] = C(h[mirror].0 + re, h[mirror].1 - im);
            let (xx, zz) = (w.k.length() * dir.x * dir.x, w.k.length() * dir.y * dir.y);
            j[w.at] = C(j[w.at].0 + re * xx - im * zz, j[w.at].1 + im * xx + re * zz);
            j[mirror] = C(j[mirror].0 + re * xx + im * zz, j[mirror].1 - im * xx + re * zz);
        }
        for v in [&mut s, &mut h, &mut j] {
            ifft2(v, &tw);
        }
        for i in 0..n {
            fields[f * n + i] = [s[i].0, s[i].1, h[i].0, j[i].0, j[i].1];
        }
    }
    let rms = |c: usize| (fields.iter().map(|v| v[c] * v[c]).sum::<f32>() / fields.len() as f32).sqrt();
    let slope = ((rms(0).powi(2) + rms(1).powi(2)) * 0.5).sqrt().max(1.0e-9);
    let height = rms(2).max(1.0e-9);
    let byte = |v: f32| ((v / RANGE).clamp(-1.0, 1.0) * 127.0 + 128.0).round() as u8;
    let mut texels = Vec::with_capacity(fields.len() * 4);
    for v in &fields {
        // the crest folds where both strains add up: 0 on ordinary water, 1 on the sharpest few per cent
        let fold = ((v[3] + v[4]) / slope - 1.3) / 2.2;
        texels.extend_from_slice(&[byte(v[0] / slope), byte(v[1] / slope), byte(v[2] / height), (fold.clamp(0.0, 1.0) * 255.0) as u8]);
    }
    Chop { texels, height_per_slope: height / slope / PATCH_M }
}

/// The loop as a mipmapped texture array.
pub fn image(chop: &Chop) -> Image {
    let mut data = Vec::with_capacity(chop.texels.len() * 4 / 3 + 1024);
    for frame in chop.texels.chunks_exact(SIZE * SIZE * 4) {
        let (mut cur, mut s) = (frame.to_vec(), SIZE);
        data.extend_from_slice(&cur);
        while s > 1 {
            let h = s / 2;
            let mut next = vec![0u8; h * h * 4];
            for (i, v) in next.iter_mut().enumerate() {
                let (c, x, y) = (i % 4, i / 4 % h, i / 4 / h);
                let at = |xx: usize, yy: usize| cur[(yy * s + xx) * 4 + c] as u32;
                *v = ((at(2 * x, 2 * y) + at(2 * x + 1, 2 * y) + at(2 * x, 2 * y + 1) + at(2 * x + 1, 2 * y + 1) + 2) / 4) as u8;
            }
            data.extend_from_slice(&next);
            (cur, s) = (next, h);
        }
    }
    let mut img = Image::new_uninit(
        Extent3d { width: SIZE as u32, height: SIZE as u32, depth_or_array_layers: FRAMES as u32 },
        TextureDimension::D2,
        TextureFormat::Rgba8Unorm,
        RenderAssetUsages::RENDER_WORLD,
    );
    img.texture_descriptor.mip_level_count = SIZE.trailing_zeros() + 1;
    img.texture_view_descriptor = Some(TextureViewDescriptor { dimension: Some(TextureViewDimension::D2Array), ..Default::default() });
    img.data = Some(data);
    img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        label: Some("we_ocean_chop".into()),
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: ImageFilterMode::Linear,
        ..Default::default()
    });
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(c: &Chop, f: usize, x: usize, y: usize, ch: usize) -> f32 {
        c.texels[((f % FRAMES * SIZE + y % SIZE) * SIZE + x % SIZE) * 4 + ch] as f32
    }

    #[test]
    fn the_loop_is_a_moving_sea() {
        let t = std::time::Instant::now();
        let c = bake(7);
        eprintln!("bake {:?}, height/slope {}", t.elapsed(), c.height_per_slope);
        // slopes are the derivative of the height
        let texel = PATCH_M / SIZE as f32;
        let (mut dot, mut a2, mut b2) = (0.0f64, 0.0f64, 0.0f64);
        for y in 0..SIZE {
            for x in 0..SIZE {
                let dh = (at(&c, 5, x + 1, y, 2) - at(&c, 5, x + SIZE - 1, y, 2)) * c.height_per_slope * PATCH_M / (2.0 * texel);
                let s = at(&c, 5, x, y, 0) - 128.0;
                dot += (dh * s) as f64;
                a2 += (dh * dh) as f64;
                b2 += (s * s) as f64;
            }
        }
        let (corr, gain) = (dot / (a2 * b2).sqrt(), (a2 / b2).sqrt());
        assert!(corr > 0.97 && (0.85..1.1).contains(&gain), "corr {corr} gain {gain}");
        // neighbouring frames differ a little, also across the seam of the loop; frames far apart are unrelated
        let diff = |f: usize, g: usize| (0..SIZE * SIZE).map(|i| (at(&c, f, i % SIZE, i / SIZE, 0) - at(&c, g, i % SIZE, i / SIZE, 0)).abs()).sum::<f32>() / (SIZE * SIZE) as f32;
        let (near, seam, far) = (diff(10, 11), diff(FRAMES - 1, 0), diff(0, FRAMES / 2));
        assert!(near < far * 0.75 && (seam / near - 1.0).abs() < 0.3, "{near} {seam} {far}");
        // it runs along +x: the frame shifted downwind matches the next one better than shifted upwind
        let shift = |d: usize| (0..SIZE * SIZE).map(|i| (at(&c, 0, i % SIZE + d, i / SIZE, 2) - at(&c, 1, i % SIZE, i / SIZE, 2)).abs()).sum::<f32>();
        assert!(shift(SIZE - 1) < shift(1));
        // whitecaps are rare
        let caps = (0..SIZE * SIZE).filter(|i| at(&c, 3, i % SIZE, i / SIZE, 3) > 127.0).count() as f32 / (SIZE * SIZE) as f32;
        assert!((0.001..0.15).contains(&caps), "caps {caps}");
        assert_eq!(image(&c).data.unwrap().len(), FRAMES * 4 * (SIZE * SIZE * 4 - 1) / 3);
    }
}
