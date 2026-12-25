//! `.wecol`: the collision mesh of a model (what the player walks on and bumps into), written by
//! `we-cluster build house.glb --collider` next to the `.wecl`. Pure Rust, no Bevy: shared by the offline builder
//! (`#[path]`-included there) and the runtime ([`crate::SolidMesh`]).
//!
//! v1 (little-endian):
//! ```text
//!  0  "WECO"   4  u32 version = 1   8  u32 vertices   12  u32 triangles
//! 16  f32 origin xyz, f32 step xyz       (position = origin + q * step)
//! 40  vertices * 3 u16 q, then triangles * 3 u32 indices
//! ```

#[derive(Clone, Debug, PartialEq, Default)]
pub struct ColliderData {
    pub points: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
}

const MAGIC: [u8; 4] = *b"WECO";
const VERSION: u32 = 1;
const HEAD: usize = 40;

impl ColliderData {
    pub fn encode(&self) -> Vec<u8> {
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for p in &self.points {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        let step: [f32; 3] = std::array::from_fn(|k| if hi[k] > lo[k] { (hi[k] - lo[k]) / 65535.0 } else { 1.0 });
        let mut out = Vec::with_capacity(HEAD + self.points.len() * 6 + self.triangles.len() * 12);
        out.extend_from_slice(&MAGIC);
        for v in [VERSION, self.points.len() as u32, self.triangles.len() as u32] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for v in lo.into_iter().chain(step) {
            out.extend_from_slice(&(if self.points.is_empty() { 0.0 } else { v }).to_le_bytes());
        }
        for p in &self.points {
            for k in 0..3 {
                out.extend_from_slice(&(((p[k] - lo[k]) / step[k]).round().clamp(0.0, 65535.0) as u16).to_le_bytes());
            }
        }
        for i in self.triangles.iter().flatten() {
            out.extend_from_slice(&i.to_le_bytes());
        }
        out
    }

    pub fn decode(b: &[u8]) -> Result<ColliderData, String> {
        if b.len() < HEAD || b[..4] != MAGIC {
            return Err("not a .wecol collision mesh".into());
        }
        let u = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        let f = |o: usize| f32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        if u(4) != VERSION {
            return Err(format!(".wecol version {} unsupported (expected {VERSION})", u(4)));
        }
        let (nv, nt) = (u(8) as usize, u(12) as usize);
        let tris = HEAD as u64 + nv as u64 * 6;
        if (b.len() as u64) < tris + nt as u64 * 12 {
            return Err(format!(".wecol truncated ({} bytes for {nv} vertices, {nt} triangles)", b.len()));
        }
        let points = (0..nv)
            .map(|i| std::array::from_fn(|k| f(16 + 4 * k) + u16::from_le_bytes([b[HEAD + i * 6 + k * 2], b[HEAD + i * 6 + k * 2 + 1]]) as f32 * f(28 + 4 * k)))
            .collect();
        let triangles: Vec<[u32; 3]> = (0..nt).map(|t| std::array::from_fn(|k| u(tris as usize + t * 12 + k * 4))).collect();
        if triangles.iter().flatten().any(|i| *i as usize >= nv) {
            return Err(".wecol: index out of range".into());
        }
        Ok(ColliderData { points, triangles })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_bad_files() {
        let d = ColliderData { points: vec![[0.0, 1.0, -4.0], [10.0, 1.0, 3.0], [2.5, 1.0, 0.1]], triangles: vec![[0, 1, 2]] };
        let b = d.encode();
        let r = ColliderData::decode(&b).unwrap();
        assert_eq!(r.triangles, d.triangles);
        for (a, c) in r.points.iter().flatten().zip(d.points.iter().flatten()) {
            assert!((a - c).abs() < 2e-4, "{a} vs {c}");
        }
        assert!(ColliderData::decode(&b[..b.len() - 1]).is_err());
        assert!(ColliderData::decode(b"WECO").is_err());
        let mut bad = b.clone();
        let n = bad.len();
        bad[n - 4..].copy_from_slice(&9u32.to_le_bytes());
        assert!(ColliderData::decode(&bad).is_err());
    }
}
