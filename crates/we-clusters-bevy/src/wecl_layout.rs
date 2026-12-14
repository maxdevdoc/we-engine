//! `.wecl` streaming layout (docs/formats/wecl.md, «Стриминг»): pure byte functions, no Bevy.
//!
//! Shared by the runtime (`asset.rs`: merge a page, drop the finest level) and by `we build` (crates/we-cli,
//! included with `#[path]`: split a full file into a coarse *base* + one page per finer level). A base is an
//! ordinary `.wecl` (v2+) holding the coarsest levels plus a *stream section* (header words 38/39) with the
//! full level table, so every resident state is itself a valid file the old code paths read unchanged.
//!
//! Levels are stored coarse → fine and every section (clusters, groups, vertices, indices, attributes) is a
//! level-ordered concatenation, so a resident set of levels is a prefix of each section: cluster records keep
//! their absolute vertex / index offsets.

/// Stream section magic (`WEST`).
pub const STREAM_MAGIC: u32 = u32::from_le_bytes(*b"WEST");
/// Page file magic (`WEPG`).
pub const PAGE_MAGIC: u32 = u32::from_le_bytes(*b"WEPG");
pub const PAGE_HEADER_BYTES: usize = 16;
const HEADER_V2: usize = 160;
const LEVEL_WORDS: usize = 12;
/// Stream section: fixed words before the level table.
const STREAM_HEAD_WORDS: usize = 8;

fn word(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i * 4], b[i * 4 + 1], b[i * 4 + 2], b[i * 4 + 3]])
}
fn put(b: &mut [u8], i: usize, v: u32) {
    b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
}
fn pad16(v: &mut Vec<u8>) {
    v.resize(v.len().next_multiple_of(16), 0);
}

/// One level table entry (12 words, docs/formats/wecl.md): level, cluster first/count, group first/count,
/// vertex first/count, index byte first/count, triangle count, 0, 0.
pub type LevelWords = [u32; LEVEL_WORDS];

/// Section offsets and resident counts read from a header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sections {
    pub version: u32,
    pub header_bytes: usize,
    pub level_count: u32,
    pub cluster_count: u32,
    pub group_count: u32,
    pub vertex_count: u32,
    pub index_bytes: u32,
    pub levels_offset: u32,
    pub clusters_offset: u32,
    pub groups_offset: u32,
    pub vertices_offset: u32,
    pub indices_offset: u32,
    pub impostor_offset: u32,
    pub impostor_bytes: u32,
    pub attrs_offset: u32,
    pub materials_offset: u32,
    pub materials_bytes: u32,
    pub stream_offset: u32,
    pub stream_bytes: u32,
}

pub fn sections(b: &[u8]) -> Result<Sections, String> {
    if b.len() < 128 || &b[0..4] != b"WECL" {
        return Err("not a .wecl file".into());
    }
    let version = word(b, 1);
    let header_bytes = word(b, 3) as usize;
    if b.len() < header_bytes || !(header_bytes == 128 || header_bytes == HEADER_V2) {
        return Err(format!("bad header size {header_bytes}"));
    }
    let v2 = |i: usize| if header_bytes >= HEADER_V2 { word(b, i) } else { 0 };
    let v3 = |i: usize| if version >= 3 { word(b, i) } else { 0 };
    let s = Sections {
        version,
        header_bytes,
        level_count: word(b, 6),
        cluster_count: word(b, 7),
        group_count: word(b, 8),
        vertex_count: word(b, 9),
        index_bytes: word(b, 10),
        levels_offset: word(b, 26),
        clusters_offset: word(b, 27),
        groups_offset: word(b, 28),
        vertices_offset: word(b, 29),
        indices_offset: word(b, 30),
        impostor_offset: v2(32),
        impostor_bytes: v2(33),
        attrs_offset: v3(35),
        materials_offset: v3(36),
        materials_bytes: v3(37),
        stream_offset: v2(38),
        stream_bytes: v2(39),
    };
    let end = |o: u32, n: u64| o as u64 + n;
    for e in [
        end(s.levels_offset, s.level_count as u64 * 48),
        end(s.clusters_offset, s.cluster_count as u64 * 80),
        end(s.groups_offset, s.group_count as u64 * 32),
        end(s.vertices_offset, s.vertex_count as u64 * 12),
        end(s.indices_offset, s.index_bytes as u64),
        end(s.impostor_offset, s.impostor_bytes as u64),
        end(s.attrs_offset, if s.attrs_offset != 0 { s.vertex_count as u64 * 4 } else { 0 }),
        end(s.materials_offset, s.materials_bytes as u64),
        end(s.stream_offset, s.stream_bytes as u64),
    ] {
        if e > b.len() as u64 {
            return Err(format!("section ends at {e} > file {}", b.len()));
        }
    }
    Ok(s)
}

/// The level table of a file (resident levels, coarse → fine).
pub fn level_table(b: &[u8], s: &Sections) -> Vec<LevelWords> {
    (0..s.level_count as usize)
        .map(|l| {
            let o = s.levels_offset as usize / 4 + l * LEVEL_WORDS;
            core::array::from_fn(|k| word(b, o + k))
        })
        .collect()
}

/// Stream section of a base file: the full level table (coarse → fine) and the full section sizes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamInfo {
    pub levels: Vec<LevelWords>,
    /// Levels stored in the base file itself (never evicted).
    pub base_levels: u32,
}

impl StreamInfo {
    /// Bytes of level `i` in a page file (without the page header).
    pub fn page_bytes(&self, i: usize, has_attrs: bool) -> u64 {
        let l = &self.levels[i];
        l[2] as u64 * 80 + l[4] as u64 * 32 + l[6] as u64 * 12 + l[8] as u64 + if has_attrs { l[6] as u64 * 4 } else { 0 }
    }
    /// GPU bytes (clusters + vertices + attributes + indices) of the first `n` levels.
    pub fn resident_bytes(&self, n: usize, has_attrs: bool) -> u64 {
        self.levels[..n.min(self.levels.len())]
            .iter()
            .map(|l| l[2] as u64 * 80 + l[6] as u64 * (12 + if has_attrs { 4 } else { 0 }) + l[8] as u64)
            .sum()
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity((STREAM_HEAD_WORDS + self.levels.len() * LEVEL_WORDS) * 4);
        for w in [STREAM_MAGIC, 1, self.levels.len() as u32, self.base_levels, 0, 0, 0, 0] {
            v.extend_from_slice(&w.to_le_bytes());
        }
        for l in &self.levels {
            for w in l {
                v.extend_from_slice(&w.to_le_bytes());
            }
        }
        v
    }

    pub fn parse(s: &[u8]) -> Result<StreamInfo, String> {
        if s.len() < STREAM_HEAD_WORDS * 4 || word(s, 0) != STREAM_MAGIC || word(s, 1) != 1 {
            return Err("bad stream section".into());
        }
        let n = word(s, 2) as usize;
        if s.len() < (STREAM_HEAD_WORDS + n * LEVEL_WORDS) * 4 {
            return Err("stream section truncated".into());
        }
        let levels = (0..n).map(|l| core::array::from_fn(|k| word(s, STREAM_HEAD_WORDS + l * LEVEL_WORDS + k))).collect();
        Ok(StreamInfo { levels, base_levels: word(s, 3) })
    }
}

/// The stream section of a file, if it has one.
pub fn stream_info(b: &[u8], s: &Sections) -> Result<Option<StreamInfo>, String> {
    if s.stream_offset == 0 || s.stream_bytes == 0 {
        return Ok(None);
    }
    StreamInfo::parse(&b[s.stream_offset as usize..(s.stream_offset + s.stream_bytes) as usize]).map(Some)
}

/// Data of one level as it appears in each section (borrowed from a file or a page).
struct LevelData<'a> {
    clusters: &'a [u8],
    groups: &'a [u8],
    vertices: &'a [u8],
    indices: &'a [u8],
    attrs: &'a [u8],
}

/// Page file of level `l` (index into `full`) cut from a full file: 16-byte header (`WEPG`, level index,
/// payload bytes, 0) + clusters, groups, vertices, indices, attributes of that level.
pub fn page_of(full: &[u8], s: &Sections, levels: &[LevelWords], l: usize) -> Vec<u8> {
    let e = &levels[l];
    let sl = |off: u32, first: u32, count: u32, size: u32| &full[(off + first * size) as usize..(off + (first + count) * size) as usize];
    let parts = [
        sl(s.clusters_offset, e[1], e[2], 80),
        sl(s.groups_offset, e[3], e[4], 32),
        sl(s.vertices_offset, e[5], e[6], 12),
        &full[(s.indices_offset + e[7]) as usize..(s.indices_offset + e[7] + e[8]) as usize],
        if s.attrs_offset != 0 { sl(s.attrs_offset, e[5], e[6], 4) } else { &[] },
    ];
    let n: usize = parts.iter().map(|p| p.len()).sum();
    let mut v = Vec::with_capacity(PAGE_HEADER_BYTES + n);
    for w in [PAGE_MAGIC, l as u32, n as u32, 0] {
        v.extend_from_slice(&w.to_le_bytes());
    }
    for p in parts {
        v.extend_from_slice(p);
    }
    v
}

fn split_page<'a>(page: &'a [u8], e: &LevelWords, l: usize, has_attrs: bool) -> Result<LevelData<'a>, String> {
    if page.len() < PAGE_HEADER_BYTES || word(page, 0) != PAGE_MAGIC {
        return Err("not a .wecl page".into());
    }
    if word(page, 1) as usize != l {
        return Err(format!("page holds level {} (want {l})", word(page, 1)));
    }
    let sizes = [e[2] as usize * 80, e[4] as usize * 32, e[6] as usize * 12, e[8] as usize, if has_attrs { e[6] as usize * 4 } else { 0 }];
    let n: usize = sizes.iter().sum();
    if word(page, 2) as usize != n || page.len() < PAGE_HEADER_BYTES + n {
        return Err(format!("page size {} != {n}", page.len() - PAGE_HEADER_BYTES));
    }
    let mut o = PAGE_HEADER_BYTES;
    let mut take = |k: usize| {
        let r = &page[o..o + sizes[k]];
        o += sizes[k];
        r
    };
    Ok(LevelData { clusters: take(0), groups: take(1), vertices: take(2), indices: take(3), attrs: take(4) })
}

/// A new file with the first `n` levels of `full_levels` resident. `src` holds the first `r` of them
/// (`r = src.level_count`); `n <= r` drops the finest ones, `n == r + 1` appends `page` (level `r`).
/// `stream` is the stream section to embed (None: keep the one of `src`). The output is always v2+.
pub fn rebuild(src: &[u8], full_levels: &[LevelWords], n: usize, page: Option<&[u8]>, stream: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let s = sections(src)?;
    let r = s.level_count as usize;
    if n == 0 || n > full_levels.len() || n > r + 1 || (n == r + 1) != page.is_some() {
        return Err(format!("cannot go from {r} to {n} resident levels"));
    }
    let has_attrs = s.attrs_offset != 0;
    // resident ranges (prefix sums; the level table is contiguous from 0)
    let (mut nc, mut ng, mut nv, mut ni) = (0u32, 0u32, 0u32, 0u32);
    for (k, e) in full_levels[..n].iter().enumerate() {
        if e[1] != nc || e[3] != ng || e[5] != nv || e[7] != ni {
            return Err(format!("level {k} is not contiguous with the coarser ones"));
        }
        nc += e[2];
        ng += e[4];
        nv += e[6];
        ni += e[8];
    }
    let keep = n.min(r);
    let (kc, kg, kv, ki) = full_levels[..keep].iter().fold((0, 0, 0, 0), |a, e| (a.0 + e[2], a.1 + e[4], a.2 + e[6], a.3 + e[8]));
    let extra = match page {
        Some(p) => Some(split_page(p, &full_levels[r], r, has_attrs)?),
        None => None,
    };
    let sec = |off: u32, len: u32| &src[off as usize..(off + len) as usize];
    let stream_bytes: Vec<u8> = match stream {
        Some(x) => x.to_vec(),
        None if s.stream_offset != 0 => sec(s.stream_offset, s.stream_bytes).to_vec(),
        None => vec![],
    };

    let mut out = vec![0u8; HEADER_V2];
    out[..s.header_bytes.min(HEADER_V2)].copy_from_slice(&src[..s.header_bytes.min(HEADER_V2)]);
    let mut hw: Vec<(usize, u32)> = vec![(1, s.version.max(2)), (3, HEADER_V2 as u32), (6, n as u32), (7, nc), (8, ng), (9, nv), (10, ni)];
    // levels
    hw.push((26, out.len() as u32));
    for e in &full_levels[..n] {
        for w in e {
            out.extend_from_slice(&w.to_le_bytes());
        }
    }
    pad16(&mut out);
    let mut section = |out: &mut Vec<u8>, word_idx: Option<usize>, kept: &[u8], add: Option<&[u8]>| -> u32 {
        let at = out.len() as u32;
        if let Some(w) = word_idx {
            hw.push((w, at));
        }
        out.extend_from_slice(kept);
        if let Some(a) = add {
            out.extend_from_slice(a);
        }
        pad16(out);
        at
    };
    section(&mut out, Some(27), sec(s.clusters_offset, kc * 80), extra.as_ref().map(|x| x.clusters));
    section(&mut out, Some(28), sec(s.groups_offset, kg * 32), extra.as_ref().map(|x| x.groups));
    section(&mut out, Some(29), sec(s.vertices_offset, kv * 12), extra.as_ref().map(|x| x.vertices));
    section(&mut out, Some(30), sec(s.indices_offset, ki), extra.as_ref().map(|x| x.indices));
    let attrs_at = if has_attrs { section(&mut out, None, sec(s.attrs_offset, kv * 4), extra.as_ref().map(|x| x.attrs)) } else { 0 };
    let imp_at = if s.impostor_offset != 0 { section(&mut out, None, sec(s.impostor_offset, s.impostor_bytes), None) } else { 0 };
    let mat_at = if s.materials_offset != 0 { section(&mut out, None, sec(s.materials_offset, s.materials_bytes), None) } else { 0 };
    let stream_at = if stream_bytes.is_empty() { 0 } else { section(&mut out, None, &stream_bytes, None) };
    let total = out.len() as u32;
    for (w, v) in hw {
        put(&mut out, w, v);
    }
    put(&mut out, 31, total);
    put(&mut out, 32, imp_at);
    put(&mut out, 33, if imp_at != 0 { s.impostor_bytes } else { 0 });
    put(&mut out, 35, attrs_at);
    put(&mut out, 36, mat_at);
    put(&mut out, 37, if mat_at != 0 { s.materials_bytes } else { 0 });
    put(&mut out, 38, stream_at);
    put(&mut out, 39, stream_bytes.len() as u32);
    Ok(out)
}

/// How many levels (coarse → fine) a base keeps: every DAG root (a cluster whose parent error is "infinite")
/// must be resident, then levels are added until the base holds at least `fraction` of the GPU bytes.
pub fn base_level_count(full: &[u8], s: &Sections, levels: &[LevelWords], fraction: f64) -> usize {
    let has_attrs = s.attrs_offset != 0;
    let mut need = 1usize;
    for (i, e) in levels.iter().enumerate() {
        for c in e[1]..e[1] + e[2] {
            let o = s.clusters_offset as usize / 4 + c as usize * 20;
            if f32::from_bits(word(full, o + 13)) >= 3.0e38 {
                need = need.max(i + 1);
            }
        }
    }
    let info = StreamInfo { levels: levels.to_vec(), base_levels: 0 };
    let total = info.resident_bytes(levels.len(), has_attrs) as f64;
    while need < levels.len() && (info.resident_bytes(need, has_attrs) as f64) < total * fraction {
        need += 1;
    }
    need
}

/// Splits a full `.wecl` into a base (first `base` levels + stream section) and the pages of the other levels
/// (index `base..`). None when there is nothing to stream (one level, or the base would hold everything).
pub fn split(full: &[u8], fraction: f64) -> Result<Option<(Vec<u8>, Vec<(usize, Vec<u8>)>)>, String> {
    let s = sections(full)?;
    if s.stream_offset != 0 {
        return Ok(None); // already a base
    }
    let levels = level_table(full, &s);
    let base = base_level_count(full, &s, &levels, fraction);
    if base >= levels.len() {
        return Ok(None);
    }
    let info = StreamInfo { levels: levels.clone(), base_levels: base as u32 };
    let enc = info.encode();
    // Shrink: start from the full file (r = all levels) and keep `base`.
    let b = rebuild(full, &levels, base, None, Some(&enc))?;
    let pages = (base..levels.len()).map(|l| (l, page_of(full, &s, &levels, l))).collect();
    Ok(Some((b, pages)))
}

/// Page file name of level index `l` next to `<stem>.wecl`: `<stem>.L<level number>.weclp`.
pub fn page_name(file_name: &str, level_number: u32) -> String {
    let stem = file_name.strip_suffix(".wecl").unwrap_or(file_name);
    format!("{stem}.L{level_number}.weclp")
}
