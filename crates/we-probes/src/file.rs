//! `.weprobe`: the probe cache on disk (offline bake → runtime upload).
//!
//! Little endian: `b"WEPR"`, u32 version = 1, u64 scene hash, u32 size, u32 mips, u32 slots, u32 grid_max x/y/z,
//! then for each mip `m`: u32 byte length + `Rgba16Float` texels of the cube array (6 × slots layers of
//! `(size >> m)²`, layer-major, rows tight), then u32 byte length + the irradiance atlas (`Rgba16Float`,
//! `grid_max.x × slots` × `grid_max.y` × `grid_max.z × 6`). `we build` brotli-compresses it.
//! The hash covers geometry, materials, lights, sky, volume boxes and quality (size, spp): a bake only loads
//! into the scene it was made from.

use bevy::asset::{io::Reader, Asset, AssetLoader, LoadContext};
use bevy::math::UVec3;
use bevy::reflect::TypePath;

#[derive(Asset, TypePath, Clone, Debug, Default)]
pub struct ProbeBake {
    pub hash: u64,
    pub size: u32,
    pub mips: u32,
    pub slots: u32,
    pub grid_max: UVec3,
    pub refl: Vec<Vec<u8>>,
    pub irr: Vec<u8>,
}

const MAGIC: &[u8; 4] = b"WEPR";

pub fn encode(b: &ProbeBake) -> Vec<u8> {
    let mut o = Vec::with_capacity(64 + b.irr.len() + b.refl.iter().map(Vec::len).sum::<usize>());
    o.extend_from_slice(MAGIC);
    o.extend_from_slice(&1u32.to_le_bytes());
    o.extend_from_slice(&b.hash.to_le_bytes());
    for v in [b.size, b.mips, b.slots, b.grid_max.x, b.grid_max.y, b.grid_max.z] {
        o.extend_from_slice(&v.to_le_bytes());
    }
    for m in &b.refl {
        o.extend_from_slice(&(m.len() as u32).to_le_bytes());
        o.extend_from_slice(m);
    }
    o.extend_from_slice(&(b.irr.len() as u32).to_le_bytes());
    o.extend_from_slice(&b.irr);
    o
}

pub fn decode(d: &[u8]) -> Result<ProbeBake, String> {
    let mut p = 0usize;
    let mut take = |n: usize| -> Result<&[u8], String> {
        let s = d.get(p..p + n).ok_or_else(|| format!("weprobe: truncated at {p}"))?;
        p += n;
        Ok(s)
    };
    if take(4)? != MAGIC {
        return Err("weprobe: bad magic".into());
    }
    let u = |s: &[u8]| u32::from_le_bytes(s.try_into().unwrap());
    let ver = u(take(4)?);
    if ver != 1 {
        return Err(format!("weprobe: version {ver}"));
    }
    let hash = u64::from_le_bytes(take(8)?.try_into().unwrap());
    let mut h = [0u32; 6];
    for v in &mut h {
        *v = u(take(4)?);
    }
    let [size, mips, slots, gx, gy, gz] = h;
    let mut refl = vec![];
    for m in 0..mips {
        let n = u(take(4)?) as usize;
        let expect = ((size >> m) as usize).pow(2) * 6 * slots as usize * 8;
        if n != expect {
            return Err(format!("weprobe: mip {m} has {n} bytes, expected {expect}"));
        }
        refl.push(take(n)?.to_vec());
    }
    let n = u(take(4)?) as usize;
    let irr = take(n)?.to_vec();
    Ok(ProbeBake { hash, size, mips, slots, grid_max: UVec3::new(gx, gy, gz), refl, irr })
}

#[derive(Default, TypePath)]
pub struct ProbeBakeLoader;

impl AssetLoader for ProbeBakeLoader {
    type Asset = ProbeBake;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(&self, reader: &mut dyn Reader, _s: &(), _ctx: &mut LoadContext<'_>) -> Result<ProbeBake, Self::Error> {
        let mut bytes = vec![];
        reader.read_to_end(&mut bytes).await?;
        decode(&bytes).map_err(std::io::Error::other)
    }

    fn extensions(&self) -> &[&str] {
        &["weprobe"]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let b = ProbeBake {
            hash: 0x1234_5678_9abc_def0,
            size: 8,
            mips: 2,
            slots: 1,
            grid_max: UVec3::new(16, 8, 16),
            refl: vec![vec![1; 8 * 8 * 6 * 8], vec![2; 4 * 4 * 6 * 8]],
            irr: vec![3; 100],
        };
        let d = decode(&encode(&b)).unwrap();
        assert_eq!(d.hash, b.hash);
        assert_eq!(d.refl, b.refl);
        assert_eq!(d.irr, b.irr);
    }
}
