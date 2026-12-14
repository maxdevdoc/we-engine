//! `we build` streaming pass (ADR 0025): after the web shell and assets are copied to dist and before brotli,
//! - every `.wecl` becomes a coarse *base* (coarsest levels + stream section, an ordinary `.wecl`) and one page per
//!   finer level, `<stem>.L<level>.weclp` (layout code shared with the runtime: `we-clusters-bevy/src/wecl_layout.rs`);
//! - every `.wetex` variant gets a *low* KTX2 (`*.low.ktx2`: top mips dropped down to [`StreamOpts::tex_low_max`]
//!   px); the manifest then lists the low files and names the original as `full <stem>.full.wetex`.
//!
//! Per-page files, not HTTP ranges: every page is brotli-compressed like the rest of dist (ranges over a
//! precompressed file do not work) and cacheable by the service worker. The runtime loads the base and the low
//! textures, then pages and full textures by visibility; `?stream=0` loads everything up front (A/B).

#[path = "../../we-clusters-bevy/src/wecl_layout.rs"]
#[allow(dead_code)]
mod wecl_layout;

use crate::errors::{WeError, WeResult};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Debug, Clone)]
pub struct StreamOpts {
    /// Share of a mesh's GPU bytes kept in the base (plus whatever the DAG roots need).
    pub base_fraction: f64,
    /// Low texture variant: largest side in px.
    pub tex_low_max: u32,
    /// Files smaller than this are left whole.
    pub min_bytes: u64,
}

impl Default for StreamOpts {
    fn default() -> Self {
        StreamOpts { base_fraction: 1.0 / 16.0, tex_low_max: 128, min_bytes: 96 << 10 }
    }
}

/// Splits the `.wecl` files and adds low variants of the `.wetex` textures under `dist` (recursively).
pub fn prepare_dist(dist: &Path, o: &StreamOpts) -> WeResult<Value> {
    let err = |e: String| WeError::new("WE-0106", format!("streaming pass: {e}"));
    let (mut meshes, mut pages, mut base_bytes, mut full_bytes) = (0u64, 0u64, 0u64, 0u64);
    let (mut textures, mut low_bytes, mut tex_bytes) = (0u64, 0u64, 0u64);
    for p in crate::build::list_files(dist) {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        if name.ends_with(".wecl") {
            let full = std::fs::read(&p).map_err(|e| err(format!("{}: {e}", p.display())))?;
            if (full.len() as u64) < o.min_bytes {
                continue;
            }
            let Some((base, pg)) = wecl_layout::split(&full, o.base_fraction).map_err(|e| err(format!("{}: {e}", p.display())))? else {
                continue;
            };
            let s = wecl_layout::sections(&full).map_err(err)?;
            let levels = wecl_layout::level_table(&full, &s);
            for (l, bytes) in &pg {
                let pp = p.with_file_name(wecl_layout::page_name(&name, levels[*l][0]));
                std::fs::write(&pp, bytes).map_err(|e| err(format!("{}: {e}", pp.display())))?;
                pages += 1;
            }
            meshes += 1;
            base_bytes += base.len() as u64;
            full_bytes += full.len() as u64;
            std::fs::write(&p, &base).map_err(|e| err(format!("{}: {e}", p.display())))?;
        } else if name.ends_with(".wetex") && !name.ends_with(".full.wetex") {
            let text = std::fs::read_to_string(&p).map_err(|e| err(format!("{}: {e}", p.display())))?;
            if text.lines().any(|l| l.starts_with("full ")) {
                continue;
            }
            let mut out = vec![];
            let mut any = false;
            let mut low_size = None;
            let mut dropped = 0;
            for line in text.lines() {
                let Some((k, v)) = line.trim().split_once(' ') else {
                    out.push(line.to_string());
                    continue;
                };
                if ["astc", "bc7", "etc2", "rgba"].contains(&k) {
                    let src = p.with_file_name(v.trim());
                    let data = std::fs::read(&src).map_err(|e| err(format!("{}: {e}", src.display())))?;
                    let Some((low, w, h, n)) = ktx2_drop_mips(&data, o.tex_low_max).map_err(|e| err(format!("{}: {e}", src.display())))? else {
                        out.push(line.to_string());
                        continue;
                    };
                    let low_name = v.trim().strip_suffix(".ktx2").map_or_else(|| format!("{}.low", v.trim()), |s| format!("{s}.low.ktx2"));
                    std::fs::write(p.with_file_name(&low_name), &low).map_err(|e| err(format!("{low_name}: {e}")))?;
                    low_bytes += low.len() as u64;
                    tex_bytes += data.len() as u64;
                    out.push(format!("{k} {low_name}"));
                    low_size = Some((w, h));
                    dropped = n;
                    any = true;
                } else {
                    out.push(line.to_string());
                }
            }
            if !any {
                continue;
            }
            let stem = name.strip_suffix(".wetex").unwrap_or(&name);
            let full_name = format!("{stem}.full.wetex");
            std::fs::write(p.with_file_name(&full_name), &text).map_err(|e| err(format!("{full_name}: {e}")))?;
            let out: Vec<String> = out
                .into_iter()
                .map(|l| match (l.split_once(' '), low_size) {
                    (Some(("size", _)), Some((w, h))) => format!("size {w} {h}"),
                    (Some(("mips", m)), _) => format!("mips {}", m.trim().parse::<u32>().map_or(1, |m| m.saturating_sub(dropped).max(1))),
                    _ => l,
                })
                .collect();
            std::fs::write(&p, format!("{}\nfull {full_name}\n", out.join("\n"))).map_err(|e| err(format!("{}: {e}", p.display())))?;
            textures += 1;
        }
    }
    let mb = |b: u64| (b as f64 / 1048576.0 * 100.0).round() / 100.0;
    Ok(json!({
        "meshes": meshes, "pages": pages, "base_mb": mb(base_bytes), "full_mb": mb(full_bytes),
        "textures": textures, "texture_low_mb_all_formats": mb(low_bytes), "texture_full_mb_all_formats": mb(tex_bytes),
        "base_fraction": o.base_fraction, "texture_low_max_px": o.tex_low_max,
    }))
}

fn rd32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn rd64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

const KTX2_ID: [u8; 12] = [0xAB, b'K', b'T', b'X', b' ', b'2', b'0', 0xBB, b'\r', b'\n', 0x1A, b'\n'];

/// A KTX2 without its top mips, so that the largest side is <= `max_px`: `(file, width, height, mips dropped)`.
/// None when it is already that small. Only uncompressed-container files (no supercompression) are handled;
/// mip data keeps its order (smallest first) with 16-byte alignment (a multiple of every block size we write).
pub fn ktx2_drop_mips(b: &[u8], max_px: u32) -> Result<Option<(Vec<u8>, u32, u32, u32)>, String> {
    if b.len() < 80 || b[..12] != KTX2_ID {
        return Err("not a KTX2 file".into());
    }
    let (w, h, levels, sc) = (rd32(b, 20), rd32(b, 24), rd32(b, 40), rd32(b, 44));
    if sc != 0 {
        return Ok(None); // supercompressed: leave it whole
    }
    if rd32(b, 28) > 1 || rd32(b, 36) != 1 {
        return Ok(None); // 3D or cube maps: not handled
    }
    let mut drop = 0u32;
    while (w >> drop).max(h >> drop) > max_px.max(1) && drop + 1 < levels {
        drop += 1;
    }
    if drop == 0 {
        return Ok(None);
    }
    let (dfd_off, dfd_len, kvd_off, kvd_len) = (rd32(b, 48) as usize, rd32(b, 52) as usize, rd32(b, 56) as usize, rd32(b, 60) as usize);
    let index = |l: u32| -> (u64, u64, u64) {
        let o = 80 + l as usize * 24;
        (rd64(b, o), rd64(b, o + 8), rd64(b, o + 16))
    };
    if 80 + levels as usize * 24 > b.len() || dfd_off + dfd_len > b.len() || kvd_off + kvd_len > b.len() {
        return Err("truncated KTX2".into());
    }
    let nl = levels - drop;
    let mut out = b[..80].to_vec();
    out[20..24].copy_from_slice(&(w >> drop).max(1).to_le_bytes());
    out[24..28].copy_from_slice(&if h == 0 { 0 } else { (h >> drop).max(1) }.to_le_bytes());
    out[40..44].copy_from_slice(&nl.to_le_bytes());
    out.resize(80 + nl as usize * 24, 0);
    let dfd_at = out.len();
    out.extend_from_slice(&b[dfd_off..dfd_off + dfd_len]);
    let kvd_at = if kvd_len > 0 {
        out.resize(out.len().next_multiple_of(4), 0);
        let at = out.len();
        out.extend_from_slice(&b[kvd_off..kvd_off + kvd_len]);
        at
    } else {
        0
    };
    out[48..52].copy_from_slice(&(dfd_at as u32).to_le_bytes());
    out[56..60].copy_from_slice(&(kvd_at as u32).to_le_bytes());
    out[64..80].fill(0); // no supercompression global data
    // physical order of the kept levels: by their original offset (smallest mip first)
    let mut kept: Vec<u32> = (drop..levels).collect();
    kept.sort_by_key(|l| index(*l).0);
    for l in kept {
        let (off, len, ulen) = index(l);
        if (off + len) as usize > b.len() {
            return Err(format!("level {l} out of bounds"));
        }
        out.resize(out.len().next_multiple_of(16), 0);
        let at = out.len() as u64;
        out.extend_from_slice(&b[off as usize..(off + len) as usize]);
        let o = 80 + (l - drop) as usize * 24;
        out[o..o + 8].copy_from_slice(&at.to_le_bytes());
        out[o + 8..o + 16].copy_from_slice(&len.to_le_bytes());
        out[o + 16..o + 24].copy_from_slice(&ulen.to_le_bytes());
    }
    Ok(Some((out, (w >> drop).max(1), (h >> drop).max(1), drop)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake 4-level RGBA8 KTX2 (64² → 8²), levels stored smallest first.
    fn ktx2(w: u32, levels: u32) -> Vec<u8> {
        let mut b = KTX2_ID.to_vec();
        for v in [37u32 /* R8G8B8A8_UNORM */, 1, w, w, 0, 0, 1, levels, 0] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        let dfd = [44u32, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        b.resize(80 + levels as usize * 24, 0);
        let dfd_at = b.len();
        for v in dfd {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b[48..52].copy_from_slice(&(dfd_at as u32).to_le_bytes());
        b[52..56].copy_from_slice(&44u32.to_le_bytes());
        for l in (0..levels).rev() {
            b.resize(b.len().next_multiple_of(16), 0);
            let s = (w >> l).max(1);
            let n = (s * s * 4) as usize;
            let at = b.len() as u64;
            b.extend(std::iter::repeat_n(l as u8 + 1, n));
            let o = 80 + l as usize * 24;
            b[o..o + 8].copy_from_slice(&at.to_le_bytes());
            b[o + 8..o + 16].copy_from_slice(&(n as u64).to_le_bytes());
            b[o + 16..o + 24].copy_from_slice(&(n as u64).to_le_bytes());
        }
        b
    }

    #[test]
    fn drops_top_mips() {
        let full = ktx2(64, 7);
        let (low, w, h, n) = ktx2_drop_mips(&full, 16).unwrap().unwrap();
        assert_eq!((w, h, n), (16, 16, 2));
        assert_eq!(rd32(&low, 40), 5);
        assert_eq!((rd32(&low, 20), rd32(&low, 24)), (16, 16));
        for l in 0..5u32 {
            let o = 80 + l as usize * 24;
            let (off, len) = (rd64(&low, o) as usize, rd64(&low, o + 8) as usize);
            let s = (16 >> l).max(1) as usize;
            assert_eq!(len, s * s * 4);
            assert_eq!(off % 16, 0);
            assert!(low[off..off + len].iter().all(|&x| x == (l + 3) as u8), "level {l} = old level {}", l + 2);
        }
        let dfd = rd32(&low, 48) as usize;
        assert_eq!(rd32(&low, dfd), 44);
        assert!(ktx2_drop_mips(&low, 16).unwrap().is_none());
        assert!(ktx2_drop_mips(b"nope", 16).is_err());
    }
}
