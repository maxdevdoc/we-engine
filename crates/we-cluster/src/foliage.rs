//! Foliage-aware LOD: leaf cards (small disconnected components) cannot be simplified by edge
//! collapse, so they get their own branch of the cluster DAG built here instead of by meshoptimizer.
//!
//! 1. **Classify** triangles into cards (connected components, welded by exact position, that are
//!    small: ≤ [`FoliageOptions::max_card_triangles`] triangles and ≤ [`FoliageOptions::max_card_extent`]
//!    of the mesh radius) and solid geometry. Per-triangle hints ([`FoliageHint`], from glTF names /
//!    extras or the CLI) force either side.
//! 2. **Thin** cards level by level with area preservation: inside each group (~16 spatially
//!    adjacent clusters) keep a spatially stratified half of the cards (farthest-point sampling of
//!    card centres: a deterministic Poisson-disc-like subset that keeps the outline first), give every
//!    removed card to its nearest survivor and scale each survivor about its centre so that it carries
//!    the total area of its Voronoi cell. Total card area (≈ coverage of a canopy whose cards are small
//!    relative to the canopy) is preserved exactly per group.
//! 3. The group error is a geometric displacement + coverage-change proxy: per card, how far its
//!    surface moves (a removed card: how far it sticks out of its survivor's grown card; a survivor:
//!    how much its edge grows), 90th percentile over the group, times [`FoliageOptions::error_scale`],
//!    then made monotonic (≥ every member's own error). Group spheres enclose the member LOD spheres,
//!    so the runtime rule `proj(lod) ≤ t < proj(parent)` gives a consistent cut with no special case.
//! 4. Thinning stops when the cards would grow beyond [`FoliageOptions::max_card_radius`] of the
//!    canopy radius (or one cluster is left); the remaining canopy is replaced by an impostor
//!    (hemi-octahedral billboard, [`crate::impostor`]) that becomes the root of the foliage branch.

use crate::dag::{ClusterDag, DagCluster, DagGroup, LodBounds};
use crate::format::ERROR_INFINITE;
use crate::impostor;
use crate::mesh::{SourceMesh, add, cross, dot, length, scale, sub};
use std::collections::HashMap;

/// Cluster flag (byte 3 of cluster word 2): the cluster holds foliage cards.
pub const FLAG_FOLIAGE: u8 = 1;
/// Cluster flag: the cluster is an impostor (textured quads, atlas UVs, alpha test).
pub const FLAG_IMPOSTOR: u8 = 2;

/// Per-triangle classification hint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FoliageHint {
    /// Decide by connectivity (small disconnected component = card).
    #[default]
    Auto,
    /// Force foliage (glTF `extras.we_foliage = true`, `--foliage <glob>`): every connected
    /// component that fits a cluster becomes a card regardless of its size.
    Foliage,
    /// Never foliage (`extras.we_foliage = false`).
    Solid,
}

#[derive(Clone, Debug)]
pub struct FoliageOptions {
    /// Build a foliage branch at all (off = whole mesh through meshoptimizer, as `.wecl` v1).
    pub enabled: bool,
    /// Auto classification: a component with at most this many triangles may be a card.
    pub max_card_triangles: usize,
    /// Auto classification: card bounding-box diagonal ≤ this fraction of the mesh bounding radius.
    pub max_card_extent: f32,
    /// Fewer cards than this → treat everything as solid (not worth a separate branch).
    pub min_cards: usize,
    /// Vertex limit of foliage clusters (≤ 255, the format's 8-bit local index). Cards are 4 vertices
    /// per 2 triangles, so 255 lets a cluster hold 63 quads = 126 triangles (fill 98 % instead of 50 %).
    pub max_cluster_vertices: usize,
    /// Fraction of cards kept per level (0.5: triangles halve per level, card area doubles).
    pub keep_ratio: f32,
    /// Survivor choice: `true` = farthest-point sampling (blue noise, keeps the outline, but less
    /// overlap than the source → coverage grows level by level); `false` = hash-random (Poisson-like:
    /// expected coverage preserved).
    pub stratified: bool,
    /// Move each grown survivor to the area centroid of the cards it replaces.
    pub recentre: bool,
    /// Multiplier of the geometric thinning error (lower = keep detail longer).
    pub error_scale: f32,
    /// Stop thinning when cards would exceed this fraction of the canopy radius; the impostor
    /// (or a terminal group) takes over.
    pub max_card_radius: f32,
    /// Cards are grass blades (`--grass <glob>`): thinning keeps the blade height and widens the survivors
    /// sideways about their base (area preserved), and from the first coarser level on each survivor is a single
    /// triangle (base corners + tip). Without this, blades grow uniformly (taller) and `max_card_radius` stops the
    /// thinning at once for blades that are long relative to the patch.
    pub blades: bool,
    /// Blade mode: stop thinning when the median blade would be wider than this × its height (a tuft).
    pub max_blade_aspect: f32,
    /// Bake an impostor as the root of the foliage branch.
    pub impostor: bool,
    /// Impostor frame size in texels.
    pub impostor_tile: u32,
    /// Impostor frames per atlas side (hemi-octahedral grid: `grid²` view directions).
    pub impostor_grid: u32,
    /// Impostor error = max(this × [`crate::impostor::parallax_proxy`], half a texel, 1.5 × top error).
    pub impostor_error_scale: f32,
    /// File stem of the atlas PNGs referenced from the `.wecl` (`<stem>.albedo.png`, `<stem>.normal.png`).
    pub atlas_stem: String,
}

impl Default for FoliageOptions {
    fn default() -> Self {
        FoliageOptions {
            enabled: true,
            max_card_triangles: 8,
            max_card_extent: 0.1,
            min_cards: 64,
            max_cluster_vertices: 255,
            keep_ratio: 0.5,
            stratified: true,
            recentre: true,
            error_scale: 0.2,
            max_card_radius: 0.05,
            blades: false,
            max_blade_aspect: 1.5,
            impostor: true,
            impostor_tile: 128,
            impostor_grid: 8,
            impostor_error_scale: 0.1,
            atlas_stem: "impostor".into(),
        }
    }
}

/// Result of [`classify`].
#[derive(Clone, Debug, Default)]
pub struct Classification {
    /// Cards: triangle ids (into `mesh.indices / 3`) of each card component.
    pub cards: Vec<Vec<u32>>,
    /// Triangle ids of solid geometry.
    pub solid: Vec<u32>,
}

impl Classification {
    pub fn foliage_triangles(&self) -> usize {
        self.cards.iter().map(Vec::len).sum()
    }
}

fn find(p: &mut [u32], mut x: u32) -> u32 {
    while p[x as usize] != x {
        p[x as usize] = p[p[x as usize] as usize];
        x = p[x as usize];
    }
    x
}

fn union(p: &mut [u32], a: u32, b: u32) {
    let (ra, rb) = (find(p, a), find(p, b));
    if ra != rb {
        let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
        p[hi as usize] = lo;
    }
}

/// Splits the mesh into cards and solid triangles (see the module docs). Deterministic.
pub fn classify(mesh: &SourceMesh, opts: &FoliageOptions, max_cluster_triangles: usize) -> Classification {
    let ntri = mesh.triangle_count();
    let all_solid = || Classification { cards: Vec::new(), solid: (0..ntri as u32).collect() };
    if !opts.enabled || ntri == 0 {
        return all_solid();
    }
    // Connectivity: shared indices + vertices at bit-identical positions (split UV seams / normals).
    let mut parent: Vec<u32> = (0..mesh.positions.len() as u32).collect();
    let mut by_pos: HashMap<[u32; 3], u32> = HashMap::with_capacity(mesh.positions.len());
    for (i, p) in mesh.positions.iter().enumerate() {
        let key = p.map(|v| if v == 0.0 { 0 } else { v.to_bits() });
        let first = *by_pos.entry(key).or_insert(i as u32);
        union(&mut parent, first, i as u32);
    }
    for t in mesh.indices.chunks_exact(3) {
        union(&mut parent, t[0], t[1]);
        union(&mut parent, t[1], t[2]);
    }
    let mut comp_of_root: HashMap<u32, u32> = HashMap::new();
    let mut comps: Vec<Vec<u32>> = Vec::new();
    for (ti, t) in mesh.indices.chunks_exact(3).enumerate() {
        let r = find(&mut parent, t[0]);
        let c = *comp_of_root.entry(r).or_insert_with(|| {
            comps.push(Vec::new());
            (comps.len() - 1) as u32
        });
        comps[c as usize].push(ti as u32);
    }
    let (lo, hi) = mesh.aabb();
    let mesh_radius = length(sub(hi, lo)) * 0.5;
    let hint = |t: u32| mesh.foliage_hints.get(t as usize).copied().unwrap_or_default();

    let mut out = Classification::default();
    for comp in comps {
        let forced_solid = comp.iter().any(|&t| hint(t) == FoliageHint::Solid);
        let forced = comp.iter().any(|&t| hint(t) == FoliageHint::Foliage);
        let mut verts: Vec<u32> = comp.iter().flat_map(|&t| mesh.indices[t as usize * 3..t as usize * 3 + 3].iter().copied()).collect();
        verts.sort_unstable();
        verts.dedup();
        let fits = comp.len() <= max_cluster_triangles && verts.len() <= opts.max_cluster_vertices;
        let small = || {
            let pts: Vec<[f32; 3]> = verts.iter().map(|&v| mesh.positions[v as usize]).collect();
            let (a, b) = crate::mesh::aabb(&pts);
            comp.len() <= opts.max_card_triangles && length(sub(b, a)) <= opts.max_card_extent * mesh_radius
        };
        if !forced_solid && fits && (forced || small()) {
            out.cards.push(comp);
        } else {
            out.solid.extend_from_slice(&comp);
        }
    }
    // Cards share one material slot (the most common among them): foliage clusters then stay
    // single-slot, so the .wecl can store slots per cluster. Small pieces of other slots stay solid.
    if !mesh.slots.is_empty() && !out.cards.is_empty() {
        let slot_of = |c: &Vec<u32>| mesh.slots[mesh.indices[c[0] as usize * 3] as usize];
        let mut tris = [0usize; 256];
        for c in &out.cards {
            tris[slot_of(c) as usize] += c.len();
        }
        let main = (0..256).max_by_key(|&s| tris[s]).unwrap_or(0) as u8;
        let (keep, other): (Vec<Vec<u32>>, Vec<Vec<u32>>) = std::mem::take(&mut out.cards).into_iter().partition(|c| slot_of(c) == main);
        out.cards = keep;
        for c in other {
            out.solid.extend_from_slice(&c);
        }
    }
    if out.cards.len() < opts.min_cards {
        return all_solid();
    }
    out.solid.sort_unstable();
    out
}

// ------------------------------------------------------------------ cards

/// A card: a few triangles moved/scaled as one rigid unit.
#[derive(Clone, Debug)]
struct Card {
    /// Global vertex indices, triangle list.
    tris: Vec<u32>,
    centre: [f32; 3],
    area: f32,
    /// Max distance of a vertex from `centre`.
    radius: f32,
}

fn tri_area(m: &SourceMesh, t: &[u32]) -> f32 {
    let (a, b, c) = (m.positions[t[0] as usize], m.positions[t[1] as usize], m.positions[t[2] as usize]);
    length(cross(sub(b, a), sub(c, a))) * 0.5
}

fn make_card(m: &SourceMesh, tris: Vec<u32>) -> Card {
    let (mut area, mut acc) = (0.0f32, [0.0f32; 3]);
    for t in tris.chunks_exact(3) {
        let a = tri_area(m, t);
        let c = scale(add(add(m.positions[t[0] as usize], m.positions[t[1] as usize]), m.positions[t[2] as usize]), 1.0 / 3.0);
        acc = add(acc, scale(c, a));
        area += a;
    }
    let centre = if area > 0.0 {
        scale(acc, 1.0 / area)
    } else {
        let n = tris.len() as f32;
        scale(tris.iter().fold([0.0; 3], |s, &v| add(s, m.positions[v as usize])), 1.0 / n)
    };
    let radius = tris.iter().map(|&v| length(sub(m.positions[v as usize], centre))).fold(0.0f32, f32::max);
    Card { tris, centre, area, radius }
}

fn unique_vertices(tris: &[u32]) -> usize {
    let mut v = tris.to_vec();
    v.sort_unstable();
    v.dedup();
    v.len()
}

/// Recursive median split (longest axis): a spatially coherent order of `points`.
fn kd_order(points: &[[f32; 3]]) -> Vec<u32> {
    let mut idx: Vec<u32> = (0..points.len() as u32).collect();
    let mut stack = vec![(0usize, idx.len())];
    while let Some((a, b)) = stack.pop() {
        if b - a <= 2 {
            continue;
        }
        let s = &mut idx[a..b];
        let (lo, hi) = crate::mesh::aabb(&s.iter().map(|&i| points[i as usize]).collect::<Vec<_>>());
        let ext = sub(hi, lo);
        let axis = if ext[0] >= ext[1] && ext[0] >= ext[2] { 0 } else if ext[1] >= ext[2] { 1 } else { 2 };
        let mid = s.len() / 2;
        s.select_nth_unstable_by(mid, |&x, &y| points[x as usize][axis].total_cmp(&points[y as usize][axis]).then(x.cmp(&y)));
        stack.push((a, a + mid));
        stack.push((a + mid, b));
    }
    idx
}

/// Packs cards (in kd order) into clusters within the triangle/vertex limits.
fn pack(cards: Vec<Card>, max_tris: usize, max_verts: usize) -> Vec<Vec<Card>> {
    let order = kd_order(&cards.iter().map(|c| c.centre).collect::<Vec<_>>());
    let mut slots: Vec<Option<Card>> = cards.into_iter().map(Some).collect();
    let mut out: Vec<Vec<Card>> = Vec::new();
    let (mut tris, mut verts) = (0usize, 0usize);
    for i in order {
        let c = slots[i as usize].take().unwrap();
        let (ct, cv) = (c.tris.len() / 3, unique_vertices(&c.tris));
        if out.is_empty() || tris + ct > max_tris || verts + cv > max_verts {
            out.push(Vec::new());
            tris = 0;
            verts = 0;
        }
        tris += ct;
        verts += cv;
        out.last_mut().unwrap().push(c);
    }
    out
}

/// Bounding sphere `[x, y, z, r]` of points (AABB centre; exact max distance).
pub(crate) fn sphere_of(points: impl Iterator<Item = [f32; 3]> + Clone) -> [f32; 4] {
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in points.clone() {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let c = scale(add(lo, hi), 0.5);
    let r = points.map(|p| length(sub(p, c))).fold(0.0f32, f32::max);
    [c[0], c[1], c[2], r]
}

/// Sphere enclosing spheres (conservative, with a tiny float margin so containment tests hold).
fn merge_spheres(s: &[[f32; 4]]) -> [f32; 4] {
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for b in s {
        for k in 0..3 {
            lo[k] = lo[k].min(b[k] - b[3]);
            hi[k] = hi[k].max(b[k] + b[3]);
        }
    }
    let c = scale(add(lo, hi), 0.5);
    let r = s.iter().map(|b| length(sub([b[0], b[1], b[2]], c)) + b[3]).fold(0.0f32, f32::max);
    [c[0], c[1], c[2], r * (1.0 + 1e-6) + 1e-7]
}

fn cards_sphere(m: &SourceMesh, cards: &[Card]) -> [f32; 4] {
    sphere_of(cards.iter().flat_map(move |c| c.tris.iter().map(move |&v| m.positions[v as usize])))
}

/// Keeps a stratified `keep` fraction of `cards`, scaling survivors to preserve their cell's area.
/// New (scaled) vertices are appended to `m`. Returns the new cards and the raw group error.
fn thin(m: &mut SourceMesh, cards: &[Card], keep: f32, stratified: bool, recentre: bool, blades: bool) -> (Vec<Card>, f32) {
    let n = cards.len();
    let k = ((n as f32 * keep).ceil() as usize).clamp(1, n);
    if k == n {
        return (cards.to_vec(), 0.0);
    }
    let total_area: f32 = cards.iter().map(|c| c.area).sum();
    let centroid = if total_area > 0.0 {
        scale(cards.iter().fold([0.0; 3], |s, c| add(s, scale(c.centre, c.area))), 1.0 / total_area)
    } else {
        scale(cards.iter().fold([0.0; 3], |s, c| add(s, c.centre)), 1.0 / n as f32)
    };
    let d2 = |a: [f32; 3], b: [f32; 3]| {
        let d = sub(a, b);
        dot(d, d)
    };
    // Farthest-point sampling, seeded with the outermost card: survivors are spread evenly and
    // the outline is kept first. `near[i]` tracks the nearest survivor of every card.
    let first = (0..n).max_by(|&a, &b| d2(cards[a].centre, centroid).total_cmp(&d2(cards[b].centre, centroid)).then(b.cmp(&a))).unwrap();
    let mut chosen = vec![first];
    let mut is_chosen = vec![false; n];
    is_chosen[first] = true;
    let mut dist: Vec<f32> = cards.iter().map(|c| d2(c.centre, cards[first].centre)).collect();
    let mut near = vec![0u32; n];
    if !stratified {
        // Independent (hash-random) thinning: survivors stay a Poisson-like process, so the expected
        // coverage of the area-preserved cards is unchanged (Boolean model: 1 − exp(−λ·E[area])).
        let key = |c: &Card| {
            let h = c.centre.iter().fold(0x9E37_79B9_7F4A_7C15u64, |h, v| (h ^ v.to_bits() as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9));
            (h ^ (h >> 31)).wrapping_mul(0x94D0_49BB_1331_11EB)
        };
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by_key(|&i| (key(&cards[i]), i));
        chosen = order[..k].to_vec();
        is_chosen = vec![false; n];
        for &c in &chosen {
            is_chosen[c] = true;
        }
        for i in 0..n {
            let (mut bd, mut bs) = (f32::MAX, 0u32);
            for (s, &c) in chosen.iter().enumerate() {
                let d = d2(cards[i].centre, cards[c].centre);
                if d < bd {
                    bd = d;
                    bs = s as u32;
                }
            }
            near[i] = bs;
        }
    }
    while chosen.len() < k {
        let mut best = usize::MAX;
        let mut bd = -1.0f32;
        for i in 0..n {
            if !is_chosen[i] && dist[i] > bd {
                bd = dist[i];
                best = i;
            }
        }
        let s = chosen.len() as u32;
        chosen.push(best);
        is_chosen[best] = true;
        let cb = cards[best].centre;
        for i in 0..n {
            let d = d2(cards[i].centre, cb);
            if d < dist[i] {
                dist[i] = d;
                near[i] = s;
            }
        }
        near[best] = s;
    }
    let mut cell_area: Vec<f32> = chosen.iter().map(|&i| cards[i].area).collect();
    let mut cell_moment: Vec<[f32; 3]> = chosen.iter().map(|&i| scale(cards[i].centre, cards[i].area)).collect();
    for i in 0..n {
        if !is_chosen[i] {
            cell_area[near[i] as usize] += cards[i].area;
            cell_moment[near[i] as usize] = add(cell_moment[near[i] as usize], scale(cards[i].centre, cards[i].area));
        }
    }
    // Scale survivors about their centres.
    let mut out = Vec::with_capacity(k);
    let mut scales = Vec::with_capacity(k);
    for (s, &ci) in chosen.iter().enumerate() {
        let c = &cards[ci];
        if blades {
            let cell_c = if cell_area[s] > 0.0 { scale(cell_moment[s], 1.0 / cell_area[s]) } else { c.centre };
            let nc = blade_survivor(m, c, cell_area[s], if recentre { Some(cell_c) } else { None });
            scales.push(if c.radius > 0.0 { nc.radius / c.radius } else { 1.0 });
            out.push(nc);
            continue;
        }
        let f = if c.area > 0.0 { (cell_area[s] / c.area).sqrt() } else { 1.0 };
        scales.push(f);
        // Optionally move the grown card to its cell's area centroid (outline survivors would
        // otherwise grow outwards and inflate the silhouette).
        let centre = if recentre && cell_area[s] > 0.0 { scale(cell_moment[s], 1.0 / cell_area[s]) } else { c.centre };
        let mut remap: HashMap<u32, u32> = HashMap::new();
        let tris: Vec<u32> = c
            .tris
            .iter()
            .map(|&v| {
                *remap.entry(v).or_insert_with(|| {
                    let p = add(centre, scale(sub(m.positions[v as usize], c.centre), f));
                    m.positions.push(p);
                    m.normals.push(m.normals[v as usize]);
                    if !m.uvs.is_empty() {
                        m.uvs.push(m.uvs[v as usize]);
                    }
                    m.push_attrs_like(Some(v));
                    (m.positions.len() - 1) as u32
                })
            })
            .collect();
        out.push(Card { tris, centre, area: c.area * f * f, radius: c.radius * f });
    }
    // Per-card surface displacement: survivors grow by r (f − 1); a removed card is displaced by how
    // far its extent sticks out of its survivor's grown extent.
    let mut errs: Vec<f32> = Vec::with_capacity(n);
    for i in 0..n {
        let s = near[i] as usize;
        if is_chosen[i] {
            errs.push(cards[i].radius * (scales[s] - 1.0) + length(sub(out[s].centre, cards[i].centre)));
        } else {
            let sv = &out[s];
            errs.push((length(sub(cards[i].centre, sv.centre)) + cards[i].radius - sv.radius).max(0.0));
        }
    }
    errs.sort_by(f32::total_cmp);
    let p90 = errs[((errs.len() - 1) as f32 * 0.9).round() as usize];
    (out, p90)
}

/// Base corners and tip of a grass blade card.
struct BladeShape {
    a: u32,
    b: u32,
    tip: u32,
    width: f32,
    height: f32,
}

/// The blade's lowest edge (two base vertices farthest apart) and highest vertex. None for a flat card.
fn blade_shape(m: &SourceMesh, c: &Card) -> Option<BladeShape> {
    let mut vs: Vec<u32> = c.tris.clone();
    vs.sort_unstable();
    vs.dedup();
    let y = |v: u32| m.positions[v as usize][1];
    let (lo, hi) = vs.iter().fold((f32::MAX, f32::MIN), |(l, h), &v| (l.min(y(v)), h.max(y(v))));
    let height = hi - lo;
    if !(height > 0.0) {
        return None;
    }
    let tip = *vs.iter().max_by(|&&p, &&q| y(p).total_cmp(&y(q)).then(q.cmp(&p)))?;
    let base: Vec<u32> = vs.iter().copied().filter(|&v| y(v) <= lo + 0.15 * height).collect();
    let (mut a, mut b, mut best) = (base[0], base[0], -1.0f32);
    for (i, &p) in base.iter().enumerate() {
        for &q in &base[i + 1..] {
            let d = length(sub(m.positions[p as usize], m.positions[q as usize]));
            if d > best {
                (a, b, best) = (p, q, d);
            }
        }
    }
    Some(BladeShape { a, b, tip, width: best.max(0.0), height })
}

/// One triangle (base corners widened about their midpoint, same tip) carrying `area`, optionally moved
/// horizontally to `centre` (the cell's area centroid). Falls back to the card unchanged if it is not a blade.
fn blade_survivor(m: &mut SourceMesh, c: &Card, area: f32, centre: Option<[f32; 3]>) -> Card {
    let Some(bs) = blade_shape(m, c) else { return c.clone() };
    let (pa, pb, pt) = (m.positions[bs.a as usize], m.positions[bs.b as usize], m.positions[bs.tip as usize]);
    let mid = scale(add(pa, pb), 0.5);
    // a needle-thin base: give it a sideways direction (perpendicular to the lean, horizontal)
    let half = if bs.width > 1e-5 {
        scale(sub(pb, pa), 0.5)
    } else {
        let lean = sub(pt, mid);
        let side = [-lean[2], 0.0, lean[0]];
        let l = length(side);
        if l > 1e-6 { scale(side, 0.05 * bs.height / l) } else { [0.05 * bs.height, 0.0, 0.0] }
    };
    let tri_area = |h: [f32; 3]| length(cross(scale(h, 2.0), sub(pt, sub(mid, h)))) * 0.5;
    let a0 = tri_area(half);
    let k = if a0 > 0.0 { area / a0 } else { 1.0 };
    let half = scale(half, k);
    let shift = match centre {
        Some(cc) => {
            let d = sub(cc, c.centre);
            [d[0], 0.0, d[2]]
        }
        None => [0.0; 3],
    };
    let mut push = |p: [f32; 3], src: u32| {
        m.positions.push(add(p, shift));
        m.normals.push(m.normals[src as usize]);
        if !m.uvs.is_empty() {
            m.uvs.push(m.uvs[src as usize]);
        }
        m.push_attrs_like(Some(src));
        (m.positions.len() - 1) as u32
    };
    let ia = push(sub(mid, half), bs.a);
    let ib = push(add(mid, half), bs.b);
    let it = push(pt, bs.tip);
    make_card(m, vec![ia, ib, it])
}

/// Pushes one cluster made of `cards` into the DAG.
fn push_cluster(dag: &mut ClusterDag, m: &SourceMesh, cards: &[Card], level: u32, refined: i32, lod: Option<LodBounds>, flags: u8) -> u32 {
    let index_offset = dag.indices.len() as u32;
    for c in cards {
        dag.indices.extend_from_slice(&c.tris);
    }
    let idx = &dag.indices[index_offset as usize..];
    let cull = sphere_of(idx.iter().map(|&v| m.positions[v as usize]));
    let vertex_count = unique_vertices(idx) as u32;
    let index_count = idx.len() as u32;
    let lod = lod.unwrap_or(LodBounds { center: [cull[0], cull[1], cull[2]], radius: cull[3], error: 0.0 });
    dag.clusters.push(DagCluster {
        group: u32::MAX,
        refined,
        level,
        lod,
        parent: lod,
        cull,
        cone: [0, 0, 0, 127], // double-sided cards: never cone-culled
        index_offset,
        index_count,
        vertex_count,
        flags,
    });
    (dag.clusters.len() - 1) as u32
}

/// Statistics of the foliage branch (for reports / tests).
#[derive(Clone, Debug, Default)]
pub struct FoliageStats {
    pub cards: usize,
    pub triangles: usize,
    /// Per foliage level: (cards, total card area, group error median).
    pub levels: Vec<(usize, f64, f32)>,
    pub impostor_error: f32,
}

/// Builds the foliage branch of `dag` from `cards` (triangle ids). Appends scaled card vertices
/// (and impostor quad vertices) to `m`. Group/cluster ids continue after the existing ones.
pub fn build_foliage(
    m: &mut SourceMesh,
    cards: &[Vec<u32>],
    dag: &mut ClusterDag,
    max_tris: usize,
    partition_size: usize,
    opts: &FoliageOptions,
) -> FoliageStats {
    let max_verts = opts.max_cluster_vertices.min(255);
    let mut stats = FoliageStats { cards: cards.len(), triangles: cards.iter().map(Vec::len).sum(), ..Default::default() };
    let src_cards: Vec<Card> = cards
        .iter()
        .map(|tris| make_card(m, tris.iter().flat_map(|&t| m.indices[t as usize * 3..t as usize * 3 + 3].iter().copied()).collect()))
        .collect();
    let canopy = cards_sphere(m, &src_cards);
    let source_tri_list: Vec<u32> = src_cards.iter().flat_map(|c| c.tris.iter().copied()).collect();

    // Level 0.
    let mut cur: Vec<(u32, Vec<Card>)> = pack(src_cards, max_tris, max_verts)
        .into_iter()
        .map(|cl| (push_cluster(dag, m, &cl, 0, -1, None, FLAG_FOLIAGE), cl))
        .collect();
    let mut level = 0u32;
    let group_cards = |cl: &[(u32, Vec<Card>)]| cl.iter().map(|c| c.1.len()).sum::<usize>();
    let area = |cl: &[(u32, Vec<Card>)]| cl.iter().flat_map(|c| c.1.iter()).map(|c| c.area as f64).sum::<f64>();

    loop {
        let mut radii: Vec<f32> = cur.iter().flat_map(|c| c.1.iter().map(|k| k.radius)).collect();
        radii.sort_by(f32::total_cmp);
        let med_r = radii[radii.len() / 2];
        let grow = (1.0 / opts.keep_ratio.clamp(0.05, 0.95)).sqrt();
        let n_cards = group_cards(&cur);
        let level_area = area(&cur);
        let stop = if opts.blades {
            // a blade doubles its width per level (keep 0.5): stop before it turns into a wide tuft
            let mut wh: Vec<f32> = cur.iter().flat_map(|c| c.1.iter().map(|k| blade_shape(m, k).map_or(f32::MAX, |b| b.width / b.height.max(1e-6)))).collect();
            wh.sort_by(f32::total_cmp);
            wh[wh.len() / 2] * (1.0 / opts.keep_ratio.clamp(0.05, 0.95)) > opts.max_blade_aspect
        } else {
            med_r * grow > opts.max_card_radius * canopy[3]
        };
        if cur.len() <= 1 || stop || level >= 250 {
            stats.levels.push((n_cards, level_area, f32::NAN));
            break;
        }
        // Groups: kd order of cluster centres, chunks of `partition_size`.
        let centres: Vec<[f32; 3]> = cur.iter().map(|c| {
            let s = dag.clusters[c.0 as usize].cull;
            [s[0], s[1], s[2]]
        }).collect();
        let order = kd_order(&centres);
        let mut slots: Vec<Option<(u32, Vec<Card>)>> = cur.into_iter().map(Some).collect();
        let mut next: Vec<(u32, Vec<Card>)> = Vec::new();
        let mut group_errs = Vec::new();
        for chunk in order.chunks(partition_size.max(2)) {
            let members: Vec<(u32, Vec<Card>)> = chunk.iter().map(|&i| slots[i as usize].take().unwrap()).collect();
            let gid = dag.groups.len() as u32;
            let all: Vec<Card> = members.iter().flat_map(|c| c.1.iter().cloned()).collect();
            let (kept, raw) = thin(m, &all, opts.keep_ratio, opts.stratified, opts.recentre, opts.blades);
            let mut spheres: Vec<[f32; 4]> = members
                .iter()
                .map(|c| {
                    let l = dag.clusters[c.0 as usize].lod;
                    [l.center[0], l.center[1], l.center[2], l.radius]
                })
                .collect();
            spheres.push(cards_sphere(m, &kept));
            let s = merge_spheres(&spheres);
            let member_err = members.iter().map(|c| dag.clusters[c.0 as usize].lod.error).fold(0.0f32, f32::max);
            let error = (raw * opts.error_scale).max(member_err);
            group_errs.push(error);
            let simplified = LodBounds { center: [s[0], s[1], s[2]], radius: s[3], error };
            dag.groups.push(DagGroup { depth: level, simplified, first_cluster: u32::MAX, cluster_count: 0 });
            for (ci, _) in &members {
                set_member(dag, *ci, gid);
            }
            for cl in pack(kept, max_tris, max_verts) {
                let id = push_cluster(dag, m, &cl, level + 1, gid as i32, Some(simplified), FLAG_FOLIAGE);
                next.push((id, cl));
            }
        }
        group_errs.sort_by(f32::total_cmp);
        stats.levels.push((n_cards, level_area, group_errs[group_errs.len() / 2]));
        cur = next;
        level += 1;
    }

    // Root of the foliage branch: impostor or a terminal group.
    let member_spheres: Vec<[f32; 4]> = cur
        .iter()
        .map(|c| {
            let l = dag.clusters[c.0 as usize].lod;
            [l.center[0], l.center[1], l.center[2], l.radius]
        })
        .collect();
    let top_err = cur.iter().map(|c| dag.clusters[c.0 as usize].lod.error).fold(0.0f32, f32::max);
    if opts.impostor {
        let layout = impostor::plan(m, &source_tri_list, opts.impostor_grid, opts.impostor_tile);
        let proxy = impostor::parallax_proxy(&layout, cur.iter().flat_map(|c| c.1.iter().map(|k| k.centre)));
        // Parallax proxy, at most 2× texture magnification (half a texel ≤ threshold), and strictly
        // above the top card level so that level is drawn in between.
        let texel = 2.0 * layout.radius / layout.tile as f32;
        let error = (opts.impostor_error_scale * proxy).max(0.5 * texel).max(top_err * 1.5).max(f32::MIN_POSITIVE);
        stats.impostor_error = error;
        let mut sp = member_spheres.clone();
        sp.push(canopy);
        let s = merge_spheres(&sp);
        let simplified = LodBounds { center: [s[0], s[1], s[2]], radius: s[3], error };
        let gid = dag.groups.len() as u32;
        dag.groups.push(DagGroup { depth: level, simplified, first_cluster: u32::MAX, cluster_count: 0 });
        for (ci, _) in &cur {
            set_member(dag, *ci, gid);
        }
        let quad_tris = impostor::append_quad(m, &layout);
        let card = make_card(m, quad_tris);
        let id = push_cluster(dag, m, std::slice::from_ref(&card), level + 1, gid as i32, Some(simplified), FLAG_FOLIAGE | FLAG_IMPOSTOR);
        let term = LodBounds { error: ERROR_INFINITE, ..simplified };
        let tid = dag.groups.len() as u32;
        dag.groups.push(DagGroup { depth: level + 1, simplified: term, first_cluster: u32::MAX, cluster_count: 0 });
        set_member(dag, id, tid);
        dag.impostor = Some(impostor::bake(m, &source_tri_list, layout, &opts.atlas_stem));
    } else {
        let s = merge_spheres(&member_spheres);
        let term = LodBounds { center: [s[0], s[1], s[2]], radius: s[3], error: ERROR_INFINITE };
        let gid = dag.groups.len() as u32;
        dag.groups.push(DagGroup { depth: level, simplified: term, first_cluster: u32::MAX, cluster_count: 0 });
        for (ci, _) in &cur {
            set_member(dag, *ci, gid);
        }
    }
    stats
}

fn set_member(dag: &mut ClusterDag, cluster: u32, group: u32) {
    let g = dag.groups[group as usize].simplified;
    let c = &mut dag.clusters[cluster as usize];
    c.group = group;
    c.parent = g;
}

/// The builder emits clusters in creation order, not grouped; this reorders `dag.clusters` (from
/// `first`) so every group's members are contiguous (`first_cluster`, `cluster_count`), fixing ids.
pub(crate) fn make_groups_contiguous(dag: &mut ClusterDag, first_cluster: usize, first_group: usize) {
    let tail: Vec<DagCluster> = dag.clusters.drain(first_cluster..).collect();
    let mut by_group: Vec<Vec<DagCluster>> = vec![Vec::new(); dag.groups.len() - first_group];
    for c in tail {
        by_group[c.group as usize - first_group].push(c);
    }
    for (k, list) in by_group.into_iter().enumerate() {
        let g = &mut dag.groups[first_group + k];
        g.first_cluster = dag.clusters.len() as u32;
        g.cluster_count = list.len() as u32;
        dag.clusters.extend(list);
    }
}
