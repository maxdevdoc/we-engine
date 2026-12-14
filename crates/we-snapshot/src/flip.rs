//! LDR-FLIP: a Rust port of NVIDIA's FLIP image-difference evaluator (LDR variant).
//!
//! Ported from the reference Python/C++ implementation in <https://github.com/NVlabs/flip>
//! (Andersson et al., "FLIP: A Difference Evaluator for Alternating Images", HPG 2020).
//! The algorithm structure, constants and colour transforms follow that implementation;
//! the code is a from-scratch Rust transcription. The original licence notice is kept below.
//!
//! ```text
//! BSD 3-Clause License
//!
//! Copyright (c) 2020-2024, NVIDIA Corporation & AFFILIATES. All rights reserved.
//!
//! Redistribution and use in source and binary forms, with or without
//! modification, are permitted provided that the following conditions are met:
//!
//! 1. Redistributions of source code must retain the above copyright notice, this
//!    list of conditions and the following disclaimer.
//!
//! 2. Redistributions in binary form must reproduce the above copyright notice,
//!    this list of conditions and the following disclaimer in the documentation
//!    and/or other materials provided with the distribution.
//!
//! 3. Neither the name of the copyright holder nor the names of its
//!    contributors may be used to endorse or promote products derived from
//!    this software without specific prior written permission.
//!
//! THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
//! AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
//! IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
//! DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
//! FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
//! DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
//! SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
//! CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
//! OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
//! OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
//! ```
//!
//! Differences from the reference: borders are handled by clamping (same as the
//! reference's `edge`/`nearest` padding); math is done in `f32`, so values can differ
//! from the reference in the last few decimal places.

use crate::Rgb8Image;

/// Default viewing condition of the reference: 0.7 m from a 0.7 m wide 3840 px monitor.
pub const DEFAULT_PPD: f32 = 0.7 * (3840.0 / 0.7) * core::f32::consts::PI / 180.0;

const QC: f32 = 0.7;
const QF: f32 = 0.5;
const PC: f32 = 0.4;
const PT: f32 = 0.95;
const GW: f32 = 0.082;

type Px = [f32; 3];

/// Per-pixel FLIP error map in `[0, 1]`, row-major.
pub struct FlipMap {
    pub width: u32,
    pub height: u32,
    pub values: Vec<f32>,
}

fn mat_mul(m: &[[f32; 3]; 3], v: Px) -> Px {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

const LIN2XYZ: [[f32; 3]; 3] = [
    [10135552.0 / 24577794.0, 8788810.0 / 24577794.0, 4435075.0 / 24577794.0],
    [2613072.0 / 12288897.0, 8788810.0 / 12288897.0, 887015.0 / 12288897.0],
    [1425312.0 / 73733382.0, 8788810.0 / 73733382.0, 70074185.0 / 73733382.0],
];
const XYZ2LIN: [[f32; 3]; 3] = [
    [3.241003275, -1.537398934, -0.498615861],
    [-0.969224334, 1.875930071, 0.041554224],
    [0.055639423, -0.204011202, 1.057148933],
];

struct Colors {
    white: Px, // linrgb2xyz(1,1,1): reference illuminant
}

impl Colors {
    fn new() -> Self {
        Self { white: mat_mul(&LIN2XYZ, [1.0, 1.0, 1.0]) }
    }
    fn srgb_to_lin(c: f32) -> f32 {
        if c > 0.04045 { ((c + 0.055) / 1.055).powf(2.4) } else { c / 12.92 }
    }
    fn xyz_to_ycxcz(&self, x: Px) -> Px {
        let (x0, y0, z0) = (x[0] / self.white[0], x[1] / self.white[1], x[2] / self.white[2]);
        [116.0 * y0 - 16.0, 500.0 * (x0 - y0), 200.0 * (y0 - z0)]
    }
    fn ycxcz_to_xyz(&self, c: Px) -> Px {
        let y = (c[0] + 16.0) / 116.0;
        let cx = c[1] / 500.0;
        let cz = c[2] / 200.0;
        [(y + cx) * self.white[0], y * self.white[1], (y - cz) * self.white[2]]
    }
    fn xyz_to_lab(&self, x: Px) -> Px {
        const D: f32 = 6.0 / 29.0;
        let f = |t: f32| if t > D * D * D { t.cbrt() } else { t / (3.0 * D * D) + 4.0 / 29.0 };
        let (fx, fy, fz) = (f(x[0] / self.white[0]), f(x[1] / self.white[1]), f(x[2] / self.white[2]));
        [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
    }
    fn srgb_to_ycxcz(&self, p: [u8; 3]) -> Px {
        let lin = p.map(|c| Self::srgb_to_lin(c as f32 / 255.0));
        self.xyz_to_ycxcz(mat_mul(&LIN2XYZ, lin))
    }
    fn lin_to_hunt_lab(&self, lin: Px) -> Px {
        let lab = self.xyz_to_lab(mat_mul(&LIN2XYZ, lin));
        [lab[0], 0.01 * lab[0] * lab[1], 0.01 * lab[0] * lab[2]]
    }
}

fn hyab(a: Px, b: Px) -> f32 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    d[0].abs() + (d[1] * d[1] + d[2] * d[2]).sqrt()
}

/// Square kernel of side `2r+1`, row-major.
struct Kernel {
    r: i32,
    w: Vec<f32>,
}

/// Contrast-sensitivity filters for the A, RG and BY channels (YCxCz).
fn csf_kernels(ppd: f32) -> [Kernel; 3] {
    // (a1, b1, a2, b2) per channel; b2 = 1e-5 avoids division by zero.
    let params = [(1.0f32, 0.0047f32, 0.0f32, 1e-5f32), (1.0, 0.0053, 0.0, 1e-5), (34.1, 0.04, 13.5, 0.025)];
    let max_b = 0.04f32;
    let r = (3.0 * (max_b / (2.0 * core::f32::consts::PI.powi(2))).sqrt() * ppd).ceil() as i32;
    let dx = 1.0 / ppd;
    let pi = core::f32::consts::PI;
    params.map(|(a1, b1, a2, b2)| {
        let mut w = Vec::with_capacity(((2 * r + 1) * (2 * r + 1)) as usize);
        for y in -r..=r {
            for x in -r..=r {
                let z = (x as f32 * dx).powi(2) + (y as f32 * dx).powi(2);
                w.push(a1 * (pi / b1).sqrt() * (-pi * pi * z / b1).exp() + a2 * (pi / b2).sqrt() * (-pi * pi * z / b2).exp());
            }
        }
        let s: f32 = w.iter().sum();
        w.iter_mut().for_each(|v| *v /= s);
        Kernel { r, w }
    })
}

/// 1D factors of the separable edge (first derivative) and point (second derivative)
/// Gaussian detectors: `G(x, y) = h(x) * g(y)` where `h` is normalised so that its positive
/// weights and its negative weights each sum to one in 2D (as in the reference).
fn feature_kernels(ppd: f32) -> (i32, Vec<f32>, Vec<f32>, Vec<f32>) {
    let sd = 0.5 * GW * ppd;
    let r = (3.0 * sd).ceil() as i32;
    let g: Vec<f32> = (-r..=r).map(|x| (-(x * x) as f32 / (2.0 * sd * sd)).exp()).collect();
    let gsum: f32 = g.iter().sum();
    let norm = |h: Vec<f32>| -> Vec<f32> {
        // 2D sums factorise: sum_{x,y} h(x) g(y) over h<0 = (sum_{h<0} h) * gsum.
        let neg: f32 = -h.iter().filter(|v| **v < 0.0).sum::<f32>() * gsum;
        let pos: f32 = h.iter().filter(|v| **v > 0.0).sum::<f32>() * gsum;
        h.into_iter().map(|v| if v < 0.0 { v / neg } else { v / pos }).collect()
    };
    let edge = norm((-r..=r).zip(&g).map(|(x, gv)| -(x as f32) * gv).collect());
    let point = norm((-r..=r).zip(&g).map(|(x, gv)| ((x * x) as f32 / (sd * sd) - 1.0) * gv).collect());
    (r, g, edge, point)
}

fn clampi(v: i32, hi: i32) -> usize {
    v.clamp(0, hi - 1) as usize
}

/// Separable convolution with clamped borders: horizontal kernel `kx`, vertical `ky`.
fn conv_sep(src: &[f32], w: i32, h: i32, kx: &[f32], ky: &[f32]) -> Vec<f32> {
    let r = (kx.len() / 2) as i32;
    let mut tmp = vec![0.0f32; src.len()];
    for y in 0..h {
        let row = &src[(y * w) as usize..((y + 1) * w) as usize];
        for x in 0..w {
            let mut s = 0.0;
            for (i, k) in kx.iter().enumerate() {
                s += k * row[clampi(x + i as i32 - r, w)];
            }
            tmp[(y * w + x) as usize] = s;
        }
    }
    let mut out = vec![0.0f32; src.len()];
    for y in 0..h {
        for (i, k) in ky.iter().enumerate() {
            let sy = clampi(y + i as i32 - r, h);
            let srow = &tmp[sy * w as usize..(sy + 1) * w as usize];
            let orow = &mut out[(y * w) as usize..((y + 1) * w) as usize];
            for x in 0..w as usize {
                orow[x] += k * srow[x];
            }
        }
    }
    out
}

/// Full 2D convolution with clamped borders (CSF kernels are sums of Gaussians and not separable for BY).
fn conv2d(src: &[f32], w: i32, h: i32, k: &Kernel) -> Vec<f32> {
    let r = k.r;
    let side = (2 * r + 1) as usize;
    let mut out = vec![0.0f32; src.len()];
    for y in 0..h {
        for ky in 0..side {
            let sy = clampi(y + ky as i32 - r, h);
            let srow = &src[sy * w as usize..(sy + 1) * w as usize];
            let krow = &k.w[ky * side..(ky + 1) * side];
            let orow = &mut out[(y * w) as usize..((y + 1) * w) as usize];
            // interior fast path
            for x in 0..w {
                let mut s = 0.0;
                if x >= r && x + r < w {
                    let base = (x - r) as usize;
                    for (i, kv) in krow.iter().enumerate() {
                        s += kv * srow[base + i];
                    }
                } else {
                    for (i, kv) in krow.iter().enumerate() {
                        s += kv * srow[clampi(x + i as i32 - r, w)];
                    }
                }
                orow[x as usize] += s;
            }
        }
    }
    out
}

struct Prepared {
    lab: Vec<Px>,
    edge: Vec<f32>,
    point: Vec<f32>,
}

fn prepare(img: &Rgb8Image, ppd: f32, cs: &Colors, csf: &[Kernel; 3]) -> Prepared {
    let (w, h) = (img.width as i32, img.height as i32);
    let n = (w * h) as usize;
    let mut ch = [vec![0.0f32; n], vec![0.0f32; n], vec![0.0f32; n]];
    for i in 0..n {
        let p = img.pixel(i);
        let c = cs.srgb_to_ycxcz(p);
        ch[0][i] = c[0];
        ch[1][i] = c[1];
        ch[2][i] = c[2];
    }
    // Colour pipeline: CSF filtering in YCxCz, back to linear RGB, clamp, Hunt-adjusted L*a*b*.
    let f: Vec<Vec<f32>> = (0..3).map(|c| conv2d(&ch[c], w, h, &csf[c])).collect();
    let lab = (0..n)
        .map(|i| {
            let lin = mat_mul(&XYZ2LIN, cs.ycxcz_to_xyz([f[0][i], f[1][i], f[2][i]])).map(|v| v.clamp(0.0, 1.0));
            cs.lin_to_hunt_lab(lin)
        })
        .collect();
    // Feature pipeline on normalised achromatic channel.
    let y: Vec<f32> = ch[0].iter().map(|v| (v + 16.0) / 116.0).collect();
    let (_r, g, ek, pk) = feature_kernels(ppd);
    let ex = conv_sep(&y, w, h, &ek, &g);
    let ey = conv_sep(&y, w, h, &g, &ek);
    let px = conv_sep(&y, w, h, &pk, &g);
    let py = conv_sep(&y, w, h, &g, &pk);
    let edge = ex.iter().zip(&ey).map(|(a, b)| (a * a + b * b).sqrt()).collect();
    let point = px.iter().zip(&py).map(|(a, b)| (a * a + b * b).sqrt()).collect();
    Prepared { lab, edge, point }
}

/// Compute the LDR-FLIP error map between `reference` and `test` (same size, sRGB 8-bit).
pub fn flip(reference: &Rgb8Image, test: &Rgb8Image, ppd: f32) -> FlipMap {
    assert_eq!((reference.width, reference.height), (test.width, test.height), "image sizes differ");
    let cs = Colors::new();
    let csf = csf_kernels(ppd);
    let a = prepare(reference, ppd, &cs, &csf);
    let b = prepare(test, ppd, &cs, &csf);
    let cmax = hyab(cs.lin_to_hunt_lab([0.0, 1.0, 0.0]), cs.lin_to_hunt_lab([0.0, 0.0, 1.0])).powf(QC);
    let pccmax = PC * cmax;
    let values = (0..a.lab.len())
        .map(|i| {
            let pe = hyab(a.lab[i], b.lab[i]).powf(QC);
            let de_c = if pe < pccmax { (PT / pccmax) * pe } else { PT + ((pe - pccmax) / (cmax - pccmax)) * (1.0 - PT) };
            let de_f = (a.edge[i] - b.edge[i]).abs().max((a.point[i] - b.point[i]).abs());
            let de_f = (core::f32::consts::FRAC_1_SQRT_2 * de_f).powf(QF);
            de_c.powf(1.0 - de_f).clamp(0.0, 1.0)
        })
        .collect();
    FlipMap { width: reference.width, height: reference.height, values }
}

/// Polynomial approximation of matplotlib's "magma" colormap (the colormap FLIP uses for
/// its error maps). Coefficients by Matt Zucker, released as CC0.
pub fn magma(t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    const C: [[f32; 3]; 7] = [
        [-0.002136485053939582, -0.000749655052795221, -0.005386127855323933],
        [0.2516605407371642, 0.6775232436837668, 2.494026599312351],
        [8.353717279216625, -3.577719514958484, 0.3144679030132573],
        [-27.66873308576866, 14.26473078096533, -13.64921318813922],
        [52.17613981234068, -27.94360607168351, 12.94416944238394],
        [-50.76852536473588, 29.04658282127291, 4.23415299384598],
        [18.65570506591883, -11.48977351997711, -5.601961508734096],
    ];
    let mut out = [0u8; 3];
    for c in 0..3 {
        let mut v = C[6][c];
        for k in (0..6).rev() {
            v = C[k][c] + t * v;
        }
        out[c] = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    }
    out
}
