//! Terrain height grid and its `.wehf` file (decision 0026). Shared, like `wecl_layout.rs`, by the offline builder
//! (`we-cluster` writes `<stem>.wehf` next to a terrain's `.wecl`, `#[path]`-included there) and the runtime (the
//! facade's `Heightfield`). Pure Rust, no Bevy.
//!
//! The grid is what the walker, physics ground and scatter stand on. It used to be built at runtime from the
//! terrain's finest LOD level, so the whole terrain mesh had to download before scene-ready (ADR 0025 pinned it,
//! 3.3 MB of benchmark B2). Built offline from the same finest positions and the same averaging, it is a small
//! separate file and the terrain mesh streams by visibility like every other mesh.
//!
//! `.wehf` v1 (little-endian):
//! ```text
//!  0  "WEHF"   4  u32 version = 1   8  u32 n (grid side, >= 2)   12  u32 0
//! 16  f32 min x, min z, cell x, cell z   (node (i, j) at min + (i, j) * cell, mesh space)
//! 32  f32 h origin, h step              (height = origin + q * step)
//! 40  n * n u16 q, row-major (z rows of x), each stored as the wrapping difference to the previous value
//!     (smooth ground -> small numbers -> brotli packs it to a fraction)
//! ```

/// `n × n` heights over a regular grid: node `(i, j)` at `min + (i, j) * cell`, height `h[j * n + i]`.
#[derive(Clone, Debug, PartialEq)]
pub struct HeightGrid {
    pub n: usize,
    pub min: [f32; 2],
    pub cell: [f32; 2],
    pub h: Vec<f32>,
}

pub const MAGIC: [u8; 4] = *b"WEHF";
pub const VERSION: u32 = 1;
const HEAD: usize = 40;

/// Grid side for a terrain with `points` finest-level vertices (what the runtime used before the file existed).
pub fn grid_side(points: usize) -> usize {
    ((points as f32).sqrt() as usize).clamp(16, 512)
}

impl HeightGrid {
    /// Flat ground at `y` over `[-half, half]²`.
    pub fn flat(y: f32, half: f32) -> HeightGrid {
        HeightGrid { n: 2, min: [-half, -half], cell: [2.0 * half, 2.0 * half], h: vec![y; 4] }
    }

    /// From positions (any order), averaged into an `n × n` grid over their xz bounds; empty cells take the mean of
    /// their filled neighbours (8 passes), the rest 0.
    pub fn from_points(pos: &[[f32; 3]], n: usize) -> HeightGrid {
        let n = n.max(2);
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        for p in pos {
            lo = [lo[0].min(p[0]), lo[1].min(p[2])];
            hi = [hi[0].max(p[0]), hi[1].max(p[2])];
        }
        if pos.is_empty() || hi[0] <= lo[0] || hi[1] <= lo[1] {
            return HeightGrid::flat(pos.first().map_or(0.0, |p| p[1]), 1.0);
        }
        let cell = [(hi[0] - lo[0]) / (n - 1) as f32, (hi[1] - lo[1]) / (n - 1) as f32];
        let (mut sum, mut cnt) = (vec![0.0f32; n * n], vec![0u32; n * n]);
        for p in pos {
            let gx = ((p[0] - lo[0]) / cell[0]).round();
            let gz = ((p[2] - lo[1]) / cell[1]).round();
            let i = (gz as usize).min(n - 1) * n + (gx as usize).min(n - 1);
            sum[i] += p[1];
            cnt[i] += 1;
        }
        let mut h: Vec<f32> = sum.iter().zip(&cnt).map(|(s, c)| if *c > 0 { s / *c as f32 } else { f32::NAN }).collect();
        for _ in 0..8 {
            if !h.iter().any(|v| v.is_nan()) {
                break;
            }
            let prev = h.clone();
            for j in 0..n {
                for i in 0..n {
                    if prev[j * n + i].is_nan() {
                        let nb = [(i.wrapping_sub(1), j), (i + 1, j), (i, j.wrapping_sub(1)), (i, j + 1)];
                        let v: Vec<f32> = nb.iter().filter(|(x, y)| *x < n && *y < n).map(|(x, y)| prev[y * n + x]).filter(|v| !v.is_nan()).collect();
                        if !v.is_empty() {
                            h[j * n + i] = v.iter().sum::<f32>() / v.len() as f32;
                        }
                    }
                }
            }
        }
        h.iter_mut().filter(|v| v.is_nan()).for_each(|v| *v = 0.0);
        HeightGrid { n, min: lo, cell, h }
    }

    /// Height at (x, z), bilinear between nodes, clamped at the edges.
    pub fn height(&self, x: f32, z: f32) -> f32 {
        let m = (self.n - 1) as f32 - 0.001;
        let (gx, gz) = (((x - self.min[0]) / self.cell[0]).clamp(0.0, m), ((z - self.min[1]) / self.cell[1]).clamp(0.0, m));
        let (i, j) = (gx as usize, gz as usize);
        let (tx, tz) = (gx - i as f32, gz - j as f32);
        let h = |i: usize, j: usize| self.h[j * self.n + i];
        (h(i, j) * (1.0 - tx) + h(i + 1, j) * tx) * (1.0 - tz) + (h(i, j + 1) * (1.0 - tx) + h(i + 1, j + 1) * tx) * tz
    }

    /// Grid nodes as points `[x, h, z]` (row-major).
    pub fn nodes(&self) -> impl Iterator<Item = [f32; 3]> + '_ {
        (0..self.n * self.n).map(|k| {
            let (i, j) = (k % self.n, k / self.n);
            [self.min[0] + i as f32 * self.cell[0], self.h[k], self.min[1] + j as f32 * self.cell[1]]
        })
    }

    /// `.wehf` bytes (heights quantized to 16 bits over their range: < 0.5 mm for 60 m of relief).
    pub fn encode(&self) -> Vec<u8> {
        let (lo, hi) = self.h.iter().fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
        let (lo, hi) = if self.h.is_empty() { (0.0, 0.0) } else { (lo, hi) };
        let step = if hi > lo { (hi - lo) / 65535.0 } else { 1.0 };
        let mut out = Vec::with_capacity(HEAD + self.h.len() * 2);
        out.extend_from_slice(&MAGIC);
        for v in [VERSION, self.n as u32, 0] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for v in [self.min[0], self.min[1], self.cell[0], self.cell[1], lo, step] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        let mut prev = 0u16;
        for &v in &self.h {
            let q = ((v - lo) / step).round().clamp(0.0, 65535.0) as u16;
            out.extend_from_slice(&q.wrapping_sub(prev).to_le_bytes());
            prev = q;
        }
        out
    }

    pub fn decode(b: &[u8]) -> Result<HeightGrid, String> {
        if b.len() < HEAD || b[..4] != MAGIC {
            return Err("not a .wehf height grid".into());
        }
        let u = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        let f = |o: usize| f32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        if u(4) != VERSION {
            return Err(format!(".wehf version {} unsupported (expected {VERSION})", u(4)));
        }
        let n = u(8) as usize;
        if !(2..=4096).contains(&n) || b.len() < HEAD + n * n * 2 {
            return Err(format!(".wehf: bad grid side {n} or truncated ({} bytes)", b.len()));
        }
        let (lo, step) = (f(32), f(36));
        let mut q = 0u16;
        let h = (0..n * n)
            .map(|k| {
                q = q.wrapping_add(u16::from_le_bytes([b[HEAD + 2 * k], b[HEAD + 2 * k + 1]]));
                lo + q as f32 * step
            })
            .collect();
        Ok(HeightGrid { n, min: [f(16), f(20)], cell: [f(24), f(28)], h })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_round_trips_within_quantization() {
        let mut pts = vec![];
        for j in 0..40 {
            for i in 0..40 {
                let (x, z) = (i as f32 * 0.5 - 10.0, j as f32 * 0.5 - 7.0);
                pts.push([x, (x * 0.3).sin() * 4.0 + z * 0.1, z]);
            }
        }
        let g = HeightGrid::from_points(&pts, grid_side(pts.len()));
        assert_eq!(g.n, 40);
        assert!(g.h.iter().all(|v| v.is_finite()));
        let b = g.encode();
        assert_eq!(b.len(), 40 + 40 * 40 * 2);
        let d = HeightGrid::decode(&b).unwrap();
        assert_eq!((d.n, d.min, d.cell), (g.n, g.min, g.cell));
        let range = 8.0 + 3.9;
        for (a, b) in g.h.iter().zip(&d.h) {
            assert!((a - b).abs() <= range / 65535.0, "{a} vs {b}");
        }
        // The nodes of a grid rebuild the same grid (the runtime path for a transformed terrain).
        let again = HeightGrid::from_points(&d.nodes().collect::<Vec<_>>(), d.n);
        assert_eq!((again.n, again.min), (d.n, d.min));
        assert!((again.cell[0] - d.cell[0]).abs() < 1e-5 && (again.cell[1] - d.cell[1]).abs() < 1e-5);
        for (a, b) in again.h.iter().zip(&d.h) {
            assert!((a - b).abs() < 1e-5);
        }
        assert!(HeightGrid::decode(b"WEHF").is_err());
        let flat = HeightGrid::flat(2.0, 5.0);
        assert_eq!(HeightGrid::decode(&flat.encode()).unwrap(), flat);
    }
}
