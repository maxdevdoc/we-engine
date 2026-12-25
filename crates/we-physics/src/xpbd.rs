//! Deformable bodies: an own XPBD solver (pure, no Bevy ECS) for lattice-embedded volumes and cloth.
//!
//! * Constraints are solved with **XPBD** (Macklin, Müller, Chentanez 2016, "XPBD: Position-Based Simulation
//!   of Compliant Constrained Dynamics"): compliance α = 1/k per constraint, α̃ = α/h².
//! * Time integration uses **substeps with one iteration each** (Macklin, Storey, Lu, Terdiman, Chentanez,
//!   Jeschke, Müller 2019, "Small Steps in Physics Simulation"); the substep count is a governor knob.
//! * Volumes: a coarse hexahedral lattice around the mesh bounds, 5 tetrahedra per cell, edge distance
//!   constraints + tetrahedral volume constraints (Müller et al. 2007 "Position Based Dynamics"; the volume
//!   gradient form follows Müller's "Ten Minute Physics" soft-body notes). The render mesh is embedded with
//!   trilinear weights (free-form deformation) and follows the lattice.
//! * Cloth: particles = welded mesh vertices, stretch = edge distance constraints, bending = distance across
//!   each interior edge (PBD 2007 §4.2 simplified), quadratic aerodynamic drag per triangle for wind.
//! * Contacts: particle vs. any surface given by [`Contacts`] (Rapier colliders, ground), with position-based
//!   static/dynamic friction (Macklin et al. 2014, "Unified Particle Physics for Real-Time Applications", eq.
//!   24) and a restitution velocity pass (Müller et al. 2020, "Detailed Rigid Body Simulation with Extended
//!   Position Based Dynamics", §3.6). Two-way: every contact with a movable body returns an [`Impulse`].
//! * Plasticity: after each step, constraints strained beyond the material's yield move their rest length
//!   (rest volume) toward the current one by `plasticity` (classic PBD plastic rest-state update, cf. Müller
//!   & Gross 2004 "Interactive Virtual Materials" plastic strain with yield and creep), capped at ±50 %.
//!
//! Determinism: fixed step, index-ordered Gauss–Seidel, no hash-map iteration, no threads.

use crate::material::PhysMaterial;
use bevy::math::{Mat3, Quat, Vec3};

/// Surface hit for one particle.
#[derive(Clone, Copy, Debug)]
pub struct Hit {
    /// Outward surface normal (pushes the particle out).
    pub normal: Vec3,
    /// Penetration depth (> 0), including the particle radius.
    pub depth: f32,
    /// Movable body to push back (index understood by the caller); `None` for static ground.
    pub body: Option<u32>,
    /// Inverse mass of that body (0 = static/kinematic).
    pub inv_mass: f32,
    /// Velocity of the surface at the contact point.
    pub vel: Vec3,
    pub friction: f32,
    pub restitution: f32,
}

/// Where particles collide. Implemented by the plugin over Rapier colliders and the ground.
pub trait Contacts {
    fn hit(&self, p: Vec3, radius: f32) -> Option<Hit>;
}

/// No contacts (tests / free fall).
impl Contacts for () {
    fn hit(&self, _: Vec3, _: f32) -> Option<Hit> {
        None
    }
}

/// Flat ground plane at `y` (tests).
pub struct Plane(pub f32);
impl Contacts for Plane {
    fn hit(&self, p: Vec3, r: f32) -> Option<Hit> {
        let d = self.0 + r - p.y;
        (d > 0.0).then_some(Hit { normal: Vec3::Y, depth: d, body: None, inv_mass: 0.0, vel: Vec3::ZERO, friction: 0.6, restitution: 0.0 })
    }
}

/// Momentum handed to a movable body (apply before the next rigid step).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Impulse {
    pub body: u32,
    pub impulse: Vec3,
    pub at: Vec3,
}

#[derive(Clone, Copy, Debug)]
pub struct Edge {
    pub a: u32,
    pub b: u32,
    pub rest: f32,
    pub rest0: f32,
    pub compliance: f32,
    /// Plastic flow allowed (bending edges of cloth: no).
    pub plastic: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Tet {
    pub v: [u32; 4],
    pub rest: f32,
    pub rest0: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoftKind {
    /// Lattice volume (jelly, sheet-metal can).
    Volume,
    /// Cloth sheet (flag).
    Cloth,
}

/// How render vertices follow the particles.
#[derive(Clone, Debug)]
pub enum Embedding {
    /// Trilinear weights of the 8 lattice corners of the cell containing the vertex.
    Lattice { idx: Vec<[u32; 8]>, w: Vec<[f32; 8]> },
    /// Vertex i = particle `map[i]` (cloth).
    Direct { map: Vec<u32> },
}

impl Embedding {
    pub fn vertex_count(&self) -> usize {
        match self {
            Embedding::Lattice { idx, .. } => idx.len(),
            Embedding::Direct { map } => map.len(),
        }
    }
}

/// Solver statistics of one step.
#[derive(Clone, Copy, Debug, Default)]
pub struct StepStats {
    pub contacts: u32,
    pub max_speed: f32,
}

/// A deformable body: particles, constraints, material response.
#[derive(Clone, Debug)]
pub struct SoftBody {
    pub kind: SoftKind,
    pub x: Vec<Vec3>,
    pub v: Vec<Vec3>,
    prev: Vec<Vec3>,
    /// Positions predicted for this substep, before constraints and contacts.
    pred: Vec<Vec3>,
    /// Positions at the end of the previous step (render interpolation).
    pub x_last: Vec<Vec3>,
    /// Inverse mass per particle (0 = pinned).
    pub w: Vec<f32>,
    pub m: Vec<f32>,
    /// Rest positions in the body's spawn frame (reset, pins).
    pub rest_local: Vec<Vec3>,
    pub edges: Vec<Edge>,
    pub tets: Vec<Tet>,
    /// Cloth triangles (wind).
    pub tris: Vec<[u32; 3]>,
    /// Pinned particles: index → position in the owner's local frame.
    pub pins: Vec<(u32, Vec3)>,
    pub radius: f32,
    pub mass: f32,
    pub stiffness: f32,
    pub vol_compliance: f32,
    pub yield_strain: f32,
    pub plasticity: f32,
    pub damping: f32,
    /// Air drag per second on the rigid part of the motion ([`PhysMaterial::drag`]).
    pub drag: f32,
    pub friction: f32,
    pub restitution: f32,
    pub asleep: bool,
    still_s: f32,
    /// Lattice dims (cells) for volumes.
    pub cells: [u32; 3],
    /// Deepest contact per movable body found in the last substep *before* projection: how far the
    /// lattice (held by its other contacts, e.g. the ground) pushed back into that body. The plugin turns it
    /// into a stopping impulse on the body (support through the deformable).
    pub support: Vec<Support>,
}

/// See [`SoftBody::support`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Support {
    pub body: u32,
    pub normal: Vec3,
    pub depth: f32,
}

const MAX_PLASTIC: f32 = 0.5;
const MAX_SPEED: f32 = 100.0;
const VOL_ORDER: [[usize; 3]; 4] = [[1, 3, 2], [0, 2, 3], [0, 3, 1], [0, 1, 2]];

fn tet_volume(x: &[Vec3], t: &[u32; 4]) -> f32 {
    let (a, b, c, d) = (x[t[0] as usize], x[t[1] as usize], x[t[2] as usize], x[t[3] as usize]);
    (b - a).cross(c - a).dot(d - a) / 6.0
}

/// Young's modulus (Pa) the stiffness 0..1 maps to: 10^(1.5 + 10 s) — 0.35 ≈ 1e5 Pa (jelly), 0.9 ≈ 3e10 (metal).
pub fn youngs_modulus(stiffness: f32) -> f32 {
    10f32.powf(1.5 + 10.0 * stiffness.clamp(0.0, 1.0))
}

impl SoftBody {
    fn empty(kind: SoftKind, mat: &PhysMaterial) -> SoftBody {
        SoftBody {
            kind,
            x: vec![],
            v: vec![],
            prev: vec![],
            pred: vec![],
            x_last: vec![],
            w: vec![],
            m: vec![],
            rest_local: vec![],
            edges: vec![],
            tets: vec![],
            tris: vec![],
            pins: vec![],
            radius: 0.01,
            mass: 0.0,
            stiffness: mat.stiffness,
            vol_compliance: 0.0,
            yield_strain: if mat.plasticity > 0.0 { mat.yield_strain() } else { f32::INFINITY },
            plasticity: mat.plasticity,
            damping: mat.damping,
            drag: mat.drag,
            friction: mat.friction,
            restitution: mat.restitution,
            asleep: false,
            still_s: 0.0,
            cells: [0; 3],
            support: vec![],
        }
    }

    /// Lattice volume around `points` (world-space rest vertices of the render mesh), `cells` along the
    /// longest axis (others proportional, ≥ 1). Mass `mass` kg spread by tet volume. Returns the body and
    /// the trilinear embedding of `points`.
    pub fn lattice(points: &[Vec3], cells: u32, mat: &PhysMaterial, mass: f32) -> (SoftBody, Embedding) {
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::splat(f32::MIN);
        for p in points {
            lo = lo.min(*p);
            hi = hi.max(*p);
        }
        if points.is_empty() {
            lo = Vec3::splat(-0.5);
            hi = Vec3::splat(0.5);
        }
        // never flat: a lattice needs thickness
        let ext = (hi - lo).max(Vec3::splat(0.02));
        let c = (lo + hi) * 0.5;
        lo = c - ext * 0.5;
        let longest = ext.max_element();
        let cells = cells.clamp(1, 12);
        let n = [0, 1, 2].map(|a| ((cells as f32 * ext[a] / longest).round() as u32).max(1));
        let cell = Vec3::new(ext.x / n[0] as f32, ext.y / n[1] as f32, ext.z / n[2] as f32);
        let (nx, ny, nz) = (n[0] as usize + 1, n[1] as usize + 1, n[2] as usize + 1);
        let id = |i: usize, j: usize, k: usize| (k * ny + j) * nx + i;
        let mut sb = SoftBody::empty(SoftKind::Volume, mat);
        sb.cells = n;
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    sb.x.push(lo + cell * Vec3::new(i as f32, j as f32, k as f32));
                }
            }
        }
        // 5 tets per cell, mirrored on odd cells so faces match between neighbours
        const T5: [[usize; 4]; 5] = [[0, 1, 2, 4], [1, 3, 2, 7], [1, 4, 5, 7], [2, 4, 6, 7], [1, 2, 4, 7]];
        let mut edges: Vec<(u32, u32)> = vec![];
        for k in 0..n[2] as usize {
            for j in 0..n[1] as usize {
                for i in 0..n[0] as usize {
                    let corner = |b: usize| id(i + (b & 1), j + ((b >> 1) & 1), k + ((b >> 2) & 1)) as u32;
                    let odd = (i + j + k) % 2 == 1;
                    for t in T5 {
                        let mut v = t.map(|b| corner(if odd { b ^ 1 } else { b }));
                        if tet_volume(&sb.x, &v) < 0.0 {
                            v.swap(2, 3);
                        }
                        let vol = tet_volume(&sb.x, &v);
                        sb.tets.push(Tet { v, rest: vol, rest0: vol });
                        for (a, b) in [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)] {
                            let (p, q) = (v[a].min(v[b]), v[a].max(v[b]));
                            edges.push((p, q));
                        }
                    }
                }
            }
        }
        edges.sort_unstable();
        edges.dedup();
        let e = youngs_modulus(mat.stiffness);
        let rigid = mat.stiffness >= 1.0;
        for (a, b) in edges {
            let l = sb.x[a as usize].distance(sb.x[b as usize]);
            sb.edges.push(Edge { a, b, rest: l, rest0: l, compliance: if rigid { 0.0 } else { 1.0 / (e * l) }, plastic: true });
        }
        // mass by tet volume
        let mut m = vec![0.0f32; sb.x.len()];
        let total_vol: f32 = sb.tets.iter().map(|t| t.rest).sum();
        for t in &sb.tets {
            for v in t.v {
                m[v as usize] += mass * t.rest / total_vol / 4.0;
            }
        }
        // volume compliance: α = 36 V0 / K, K ≈ 3E (nearly incompressible); use mean tet volume
        let mean_v = total_vol / sb.tets.len() as f32;
        sb.vol_compliance = if rigid { 0.0 } else { 36.0 * mean_v / (3.0 * e) };
        sb.finish(m, mass);
        // contact at the lattice surface itself (a radius would pop bodies spawned resting on the ground)
        sb.radius = 0.001;
        // embedding
        let mut idx = Vec::with_capacity(points.len());
        let mut wts = Vec::with_capacity(points.len());
        for p in points {
            let f = (*p - lo) / cell;
            let ci = [0, 1, 2].map(|a| (f[a].floor() as i64).clamp(0, n[a] as i64 - 1) as usize);
            let t = Vec3::new(f.x - ci[0] as f32, f.y - ci[1] as f32, f.z - ci[2] as f32);
            let mut ix = [0u32; 8];
            let mut w = [0f32; 8];
            for b in 0..8 {
                let (bx, by, bz) = (b & 1, (b >> 1) & 1, (b >> 2) & 1);
                ix[b] = id(ci[0] + bx, ci[1] + by, ci[2] + bz) as u32;
                w[b] = (if bx == 1 { t.x } else { 1.0 - t.x }) * (if by == 1 { t.y } else { 1.0 - t.y }) * (if bz == 1 { t.z } else { 1.0 - t.z });
            }
            idx.push(ix);
            wts.push(w);
        }
        (sb, Embedding::Lattice { idx, w: wts })
    }

    /// Cloth from a triangle mesh (world-space vertices + triangle indices). Vertices at the same position
    /// are welded into one particle. Mass `mass` kg spread by triangle area.
    pub fn cloth(points: &[Vec3], tris: &[[u32; 3]], mat: &PhysMaterial, mass: f32) -> (SoftBody, Embedding) {
        let mut sb = SoftBody::empty(SoftKind::Cloth, mat);
        // weld (sorted keys: deterministic)
        let key = |p: Vec3| ((p.x * 1e4).round() as i64, (p.y * 1e4).round() as i64, (p.z * 1e4).round() as i64);
        let mut order: Vec<(_, u32)> = points.iter().enumerate().map(|(i, p)| (key(*p), i as u32)).collect();
        order.sort();
        let mut map = vec![0u32; points.len()];
        let mut last = None;
        for (k, i) in order {
            if last != Some(k) {
                sb.x.push(points[i as usize]);
                last = Some(k);
            }
            map[i as usize] = sb.x.len() as u32 - 1;
        }
        let mut m = vec![0.0f32; sb.x.len()];
        let mut area_total = 0.0;
        let mut edges: Vec<(u32, u32, u32)> = vec![]; // (a, b, opposite)
        for t in tris {
            let v = t.map(|i| map[i as usize]);
            if v[0] == v[1] || v[1] == v[2] || v[0] == v[2] {
                continue;
            }
            let area = 0.5 * (sb.x[v[1] as usize] - sb.x[v[0] as usize]).cross(sb.x[v[2] as usize] - sb.x[v[0] as usize]).length();
            area_total += area;
            for i in v {
                m[i as usize] += area / 3.0;
            }
            sb.tris.push(v);
            for (a, b, o) in [(v[0], v[1], v[2]), (v[1], v[2], v[0]), (v[2], v[0], v[1])] {
                edges.push((a.min(b), a.max(b), o));
            }
        }
        edges.sort_unstable();
        let rigid = mat.stiffness >= 1.0;
        let m_scale = if area_total > 0.0 { mass / area_total } else { 0.0 };
        // fabric is light: compliance relative to the particle mass (target in-plane frequency ω_s), so a
        // flag can shear and droop instead of acting like a plate; s = 0.8 → ω_s = 280 rad/s
        let mp = if sb.x.is_empty() { 1.0 } else { mass / sb.x.len() as f32 };
        let omega_s = 40.0 + 300.0 * mat.stiffness;
        let stretch_c = if rigid { 0.0 } else { 1.0 / (mp.max(1e-6) * omega_s * omega_s) };
        let mut i = 0;
        let mut bends = vec![];
        while i < edges.len() {
            let (a, b, o) = edges[i];
            let l = sb.x[a as usize].distance(sb.x[b as usize]);
            sb.edges.push(Edge { a, b, rest: l, rest0: l, compliance: stretch_c, plastic: true });
            let mut j = i + 1;
            while j < edges.len() && edges[j].0 == a && edges[j].1 == b {
                bends.push((o.min(edges[j].2), o.max(edges[j].2)));
                j += 1;
            }
            i = j;
        }
        // bending: soft — target bending frequency ω = 5 + 25 s rad/s per particle mass
        let omega = 5.0 + 25.0 * mat.stiffness;
        let bend_c = 1.0 / (mp.max(1e-6) * omega * omega);
        bends.sort_unstable();
        bends.dedup();
        for (a, b) in bends {
            let l = sb.x[a as usize].distance(sb.x[b as usize]);
            sb.edges.push(Edge { a, b, rest: l, rest0: l, compliance: bend_c, plastic: false });
        }
        let m: Vec<f32> = m.iter().map(|a| a * m_scale).collect();
        sb.finish(m, mass);
        sb.radius = 0.02;
        sb.yield_strain = f32::INFINITY; // cloth: no plastic stretch
        (sb, Embedding::Direct { map })
    }

    fn finish(&mut self, m: Vec<f32>, mass: f32) {
        let n = self.x.len();
        self.w = m.iter().map(|m| if *m > 0.0 { 1.0 / m } else { 0.0 }).collect();
        self.m = m;
        self.v = vec![Vec3::ZERO; n];
        self.prev = self.x.clone();
        self.pred = self.x.clone();
        self.x_last = self.x.clone();
        self.rest_local = self.x.clone();
        self.mass = mass;
    }

    /// Re-expresses rest positions in the frame of the owner (call once at spawn with the owner's world
    /// transform) — pins and [`SoftBody::reset`] use it.
    pub fn set_frame(&mut self, rot: Quat, pos: Vec3, scale: Vec3) {
        let inv = rot.inverse();
        self.rest_local = self.x.iter().map(|p| inv * (*p - pos) / scale).collect();
    }

    /// Pins every particle whose local rest position satisfies `pred` (it then follows the owner's transform).
    pub fn pin_where(&mut self, pred: impl Fn(Vec3) -> bool) -> usize {
        self.pins.clear();
        for (i, p) in self.rest_local.iter().enumerate() {
            if pred(*p) {
                self.pins.push((i as u32, *p));
                self.w[i] = 0.0;
            }
        }
        self.pins.len()
    }

    /// Back to the rest shape at the owner's transform, at rest.
    pub fn reset(&mut self, rot: Quat, pos: Vec3, scale: Vec3) {
        for i in 0..self.x.len() {
            self.x[i] = rot * (self.rest_local[i] * scale) + pos;
            self.v[i] = Vec3::ZERO;
        }
        self.prev.clone_from(&self.x);
        self.x_last.clone_from(&self.x);
        for e in &mut self.edges {
            e.rest = e.rest0;
        }
        for t in &mut self.tets {
            t.rest = t.rest0;
        }
    }

    pub fn centroid(&self) -> Vec3 {
        let mut c = Vec3::ZERO;
        let mut m = 0.0;
        for (x, mi) in self.x.iter().zip(&self.m) {
            c += *x * *mi;
            m += mi;
        }
        if m > 0.0 { c / m } else { self.x.first().copied().unwrap_or_default() }
    }

    pub fn aabb(&self) -> (Vec3, Vec3) {
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::splat(f32::MIN);
        for p in &self.x {
            lo = lo.min(*p);
            hi = hi.max(*p);
        }
        (lo - Vec3::splat(self.radius), hi + Vec3::splat(self.radius))
    }

    /// Mean relative change of rest lengths (0 = as built; a dent shows up here).
    pub fn plastic_strain(&self) -> f32 {
        let (mut d, mut s) = (0.0, 0.0);
        for e in self.edges.iter().filter(|e| e.plastic) {
            d += (e.rest - e.rest0).abs();
            s += e.rest0;
        }
        if s > 0.0 { d / s } else { 0.0 }
    }

    pub fn kinetic_energy(&self) -> f32 {
        self.v.iter().zip(&self.m).map(|(v, m)| 0.5 * m * v.length_squared()).sum()
    }

    /// Advances `dt` in `substeps` substeps. `frame` = owner's world transform (rot, pos, scale) for pins.
    /// Contact impulses for movable bodies are appended to `impulses`. Returns `Err(())` if the body
    /// became unstable (caller resets it).
    #[allow(clippy::too_many_arguments, clippy::result_unit_err)]
    pub fn step(
        &mut self,
        dt: f32,
        substeps: u32,
        gravity: Vec3,
        wind: Vec3,
        frame: (Quat, Vec3, Vec3),
        contacts: &dyn Contacts,
        impulses: &mut Vec<Impulse>,
    ) -> Result<StepStats, ()> {
        let n = substeps.max(1);
        let h = dt / n as f32;
        let mut stats = StepStats::default();
        self.x_last.clone_from(&self.x);
        let mut forces = vec![Vec3::ZERO; if self.kind == SoftKind::Cloth && wind != Vec3::ZERO { self.x.len() } else { 0 }];
        let mut hits: Vec<(u32, Hit, f32)> = vec![];
        let (damp, drag) = (1.0 / (1.0 + self.damping * h), 1.0 / (1.0 + self.drag * h));
        let g_h = gravity.length() * h;
        let stiff = self.stiffness.clamp(0.0, 1.0);
        self.support.clear();
        for sub in 0..n {
            if !forces.is_empty() {
                self.wind_forces(wind, &mut forces);
            }
            // predict
            for i in 0..self.x.len() {
                self.prev[i] = self.x[i];
                if self.w[i] == 0.0 {
                    continue;
                }
                let f = forces.get(i).copied().unwrap_or(Vec3::ZERO);
                self.v[i] += (gravity + f * self.w[i]) * h;
            }
            self.damp(drag, damp);
            for i in 0..self.x.len() {
                if self.w[i] != 0.0 {
                    self.x[i] += self.v[i] * h;
                }
                self.pred[i] = self.x[i];
            }
            // pins follow the owner
            for &(i, local) in &self.pins {
                self.x[i as usize] = frame.0 * (local * frame.2) + frame.1;
            }
            // constraints (one Gauss–Seidel pass per substep)
            let h2 = h * h;
            for e in &self.edges {
                let (a, b) = (e.a as usize, e.b as usize);
                let (wa, wb) = (self.w[a], self.w[b]);
                let wsum = wa + wb + e.compliance / h2;
                if wsum == 0.0 {
                    continue;
                }
                let d = self.x[a] - self.x[b];
                let l = d.length();
                if l < 1e-9 {
                    continue;
                }
                let s = -(l - e.rest) / wsum;
                let nrm = d / l;
                self.x[a] += nrm * (s * wa);
                self.x[b] -= nrm * (s * wb);
            }
            if !self.tets.is_empty() {
                let alpha = self.vol_compliance / h2;
                for t in &self.tets {
                    let mut grads = [Vec3::ZERO; 4];
                    let mut wsum = 0.0;
                    for j in 0..4 {
                        let o = VOL_ORDER[j];
                        let (p0, p1, p2) = (self.x[t.v[o[0]] as usize], self.x[t.v[o[1]] as usize], self.x[t.v[o[2]] as usize]);
                        grads[j] = (p1 - p0).cross(p2 - p0) / 6.0;
                        wsum += self.w[t.v[j] as usize] * grads[j].length_squared();
                    }
                    if wsum + alpha == 0.0 {
                        continue;
                    }
                    let c = tet_volume(&self.x, &t.v) - t.rest;
                    let s = -c / (wsum + alpha);
                    for j in 0..4 {
                        let i = t.v[j] as usize;
                        self.x[i] += grads[j] * (s * self.w[i]);
                    }
                }
            }
            // contacts
            hits.clear();
            for i in 0..self.x.len() {
                if self.w[i] == 0.0 {
                    continue;
                }
                if let Some(hit) = contacts.hit(self.x[i], self.radius) {
                    hits.push((i as u32, hit, 0.0));
                }
            }
            // effective mass for pushing movable bodies: between the particle (soft) and the whole body
            // shared by its contacts with that body (stiff) — a stiff can pushes back like a 2 kg unit,
            // jelly lets a ball sink in
            for k in 0..hits.len() {
                let (i, hit, _) = hits[k];
                let i = i as usize;
                let wp = self.w[i];
                let w_eff = if hit.inv_mass > 0.0 {
                    let same = hits.iter().filter(|(_, o, _)| o.body == hit.body).count() as f32;
                    wp * (1.0 - stiff) + (same / self.mass.max(1e-6)) * stiff
                } else {
                    wp
                };
                let vn_pre = (self.v[i] - hit.vel).dot(hit.normal);
                // the particle itself always leaves the surface (its own correction uses its mass ratio)
                let share = if hit.inv_mass > 0.0 { wp / (wp + hit.inv_mass) } else { 1.0 };
                // penetration that was there before this substep's motion (spawned touching, a rigid body that
                // moved a whole step into us, constraints pushing back in) is removed without turning into
                // velocity: shift `prev` along (no pop-up), and hand it to the body over the full step, not h
                let approach = (-(self.x[i] - self.prev[i] - hit.vel * h).dot(hit.normal)).max(0.0);
                let stale_raw = (hit.depth - approach).max(0.0);
                let fresh = hit.depth - stale_raw;
                self.prev[i] += hit.normal * stale_raw * share;
                self.pred[i] += hit.normal * stale_raw * share;
                self.x[i] += hit.normal * hit.depth * share;
                if let (Some(b), true) = (hit.body, hit.inv_mass > 0.0) {
                    let j = (fresh / h + stale_raw / dt) / (w_eff + hit.inv_mass);
                    impulses.push(Impulse { body: b, impulse: -hit.normal * j, at: self.x[i] });
                }
                // friction: cancel tangential slip relative to the surface (static), or limit it (dynamic)
                let mu = (self.friction * hit.friction).sqrt();
                let slip = (self.x[i] - self.prev[i]) - hit.vel * h;
                let tang = slip - hit.normal * slip.dot(hit.normal);
                let lt = tang.length();
                let pen = fresh * share;
                if lt > 1e-9 {
                    let k = if lt < mu * pen { 1.0 } else { (mu * pen / lt).min(1.0) };
                    self.x[i] -= tang * k;
                }
                hits[k].2 = vn_pre;
                stats.contacts += 1;
                if sub == n - 1
                    && let Some(b) = hit.body
                    && hit.inv_mass > 0.0
                {
                    match self.support.iter_mut().find(|s| s.body == b) {
                        Some(s) if s.depth >= hit.depth => {}
                        Some(s) => *s = Support { body: b, normal: hit.normal, depth: hit.depth },
                        None => self.support.push(Support { body: b, normal: hit.normal, depth: hit.depth }),
                    }
                }
            }
            // velocities
            let inv_h = 1.0 / h;
            for i in 0..self.x.len() {
                // a free particle adds what the constraints changed: (x - prev) / h loses the few micrometres gravity
                // adds per substep to f32 rounding 100 m from the origin (the body fell 7 % slow)
                self.v[i] = if self.w[i] > 0.0 { self.v[i] + (self.x[i] - self.pred[i]) * inv_h } else { (self.x[i] - self.prev[i]) * inv_h };
            }
            // restitution
            for (i, hit, vn_pre) in &hits {
                let i = *i as usize;
                let vrel = self.v[i] - hit.vel;
                let vn = vrel.dot(hit.normal);
                let e = if vn_pre.abs() > 2.0 * g_h { (self.restitution * hit.restitution).sqrt() } else { 0.0 };
                let target = (-e * vn_pre).max(0.0);
                self.v[i] += hit.normal * (target - vn);
            }
        }
        // plasticity: rest state follows strain beyond yield
        if self.plasticity > 0.0 && self.yield_strain.is_finite() {
            let (p, y) = (self.plasticity, self.yield_strain);
            for e in self.edges.iter_mut().filter(|e| e.plastic) {
                let l = self.x[e.a as usize].distance(self.x[e.b as usize]);
                let strain = (l - e.rest) / e.rest;
                if strain.abs() > y {
                    let target = l - strain.signum() * y * e.rest;
                    e.rest = (e.rest + p * (target - e.rest)).clamp(e.rest0 * (1.0 - MAX_PLASTIC), e.rest0 * (1.0 + MAX_PLASTIC));
                }
            }
            for t in &mut self.tets {
                let v = tet_volume(&self.x, &t.v);
                let strain = (v - t.rest) / t.rest;
                if strain.abs() > y * 3.0 {
                    let target = v - strain.signum() * y * 3.0 * t.rest;
                    t.rest = (t.rest + p * (target - t.rest)).clamp(t.rest0 * 0.3, t.rest0 * 1.5);
                }
            }
        }
        // stability + sleep
        let mut vmax = 0.0f32;
        let mut v2 = 0.0f32;
        for (x, v) in self.x.iter().zip(&self.v) {
            if !x.is_finite() || !v.is_finite() {
                return Err(());
            }
            vmax = vmax.max(v.length());
            v2 += v.length_squared();
        }
        // sleep on RMS speed: a resting lattice keeps a few mm/s of solver jitter in single particles
        let rms = (v2 / self.v.len().max(1) as f32).sqrt();
        stats.max_speed = vmax;
        if vmax > MAX_SPEED {
            return Err(());
        }
        if rms < 0.04 && vmax < 0.25 && self.pins.is_empty() && wind == Vec3::ZERO {
            self.still_s += dt;
            if self.still_s > 0.6 {
                self.asleep = true;
                self.v.iter_mut().for_each(|v| *v = Vec3::ZERO);
            }
        } else {
            self.still_s = 0.0;
        }
        Ok(stats)
    }

    /// Scales the rigid part of the motion (mean velocity + spin of the free particles) by `drag` and the rest, the
    /// wobble, by `damp`, so internal damping does not brake a fall (Müller et al. 2007, "Position Based Dynamics", 3.5).
    fn damp(&mut self, drag: f32, damp: f32) {
        if drag == damp {
            self.v.iter_mut().zip(&self.w).filter(|(_, w)| **w > 0.0).for_each(|(v, _)| *v *= damp);
            return;
        }
        let free = |i: &usize| self.w[*i] > 0.0;
        let (mut m, mut c, mut vc) = (0.0f32, Vec3::ZERO, Vec3::ZERO);
        for i in (0..self.x.len()).filter(free) {
            m += self.m[i];
            c += self.x[i] * self.m[i];
            vc += self.v[i] * self.m[i];
        }
        if m <= 0.0 {
            return;
        }
        c /= m;
        vc /= m;
        let (mut ang, mut inertia) = (Vec3::ZERO, Mat3::ZERO);
        for i in (0..self.x.len()).filter(free) {
            let r = self.x[i] - c;
            ang += r.cross(self.v[i] - vc) * self.m[i];
            inertia += (Mat3::IDENTITY * r.length_squared() - Mat3::from_cols(r * r.x, r * r.y, r * r.z)) * self.m[i];
        }
        // a line or a point of particles has no inverse inertia: no spin to keep
        let size = (inertia.x_axis.x + inertia.y_axis.y + inertia.z_axis.z) / 3.0;
        let spin = if inertia.determinant() > 1e-4 * size.powi(3) { inertia.inverse() * ang } else { Vec3::ZERO };
        for i in 0..self.x.len() {
            if self.w[i] > 0.0 {
                let rigid = vc + spin.cross(self.x[i] - c);
                self.v[i] = rigid * drag + (self.v[i] - rigid) * damp;
            }
        }
    }

    /// Cheap stand-in while the body waits for a simulation slot: the whole lattice translates with its mean
    /// velocity under gravity and stops on the ground (shape frozen, no constraints, no rigid contacts).
    pub fn fall_rigid(&mut self, dt: f32, gravity: Vec3, ground: impl Fn(f32, f32) -> f32) {
        self.x_last.clone_from(&self.x);
        let mut v = self.v.iter().zip(&self.m).map(|(v, m)| *v * *m).sum::<Vec3>() / self.mass.max(1e-6);
        v = (v + gravity * dt) / (1.0 + self.drag * dt);
        let mut d = v * dt;
        let mut lift = 0.0f32;
        for p in &self.x {
            let q = *p + d;
            lift = lift.max(ground(q.x, q.z) - q.y);
        }
        if lift > 0.0 {
            d.y += lift;
            v = Vec3::new(v.x * 0.8, 0.0, v.z * 0.8);
        }
        for (p, pv) in self.x.iter_mut().zip(self.v.iter_mut()) {
            *p += d;
            *pv = v;
        }
        self.prev.clone_from(&self.x);
    }

    pub fn wake(&mut self) {
        self.asleep = false;
        self.still_s = 0.0;
    }

    /// Quadratic drag of every cloth triangle against the relative wind: f = ½ ρ C_d A (u·n)|u·n| n,
    /// ρ_air = 1.2, C_d = 1.2.
    fn wind_forces(&self, wind: Vec3, f: &mut [Vec3]) {
        f.iter_mut().for_each(|v| *v = Vec3::ZERO);
        for t in &self.tris {
            let (a, b, c) = (t[0] as usize, t[1] as usize, t[2] as usize);
            let cr = (self.x[b] - self.x[a]).cross(self.x[c] - self.x[a]);
            let l = cr.length();
            if l < 1e-9 {
                continue;
            }
            let n = cr / l;
            let area = 0.5 * l;
            let u = wind - (self.v[a] + self.v[b] + self.v[c]) / 3.0;
            let un = u.dot(n);
            let force = n * (0.5 * 1.2 * 1.2 * area * un * un.abs()) / 3.0;
            f[a] += force;
            f[b] += force;
            f[c] += force;
        }
    }

    /// World positions of the render vertices, interpolated between the last two steps by `alpha`.
    pub fn embed(&self, emb: &Embedding, alpha: f32, out: &mut Vec<Vec3>) {
        out.clear();
        let pos = |i: u32| {
            let i = i as usize;
            self.x_last[i].lerp(self.x[i], alpha)
        };
        match emb {
            Embedding::Lattice { idx, w } => {
                for (ix, ws) in idx.iter().zip(w) {
                    let mut p = Vec3::ZERO;
                    for k in 0..8 {
                        p += pos(ix[k]) * ws[k];
                    }
                    out.push(p);
                }
            }
            Embedding::Direct { map } => out.extend(map.iter().map(|&i| pos(i))),
        }
    }
}

/// Area-weighted smooth normals for `pos` with triangle list `idx` (flat-shaded meshes with split vertices
/// stay flat).
pub fn smooth_normals(pos: &[Vec3], idx: &[u32], out: &mut Vec<Vec3>) {
    out.clear();
    out.resize(pos.len(), Vec3::ZERO);
    for t in idx.chunks_exact(3) {
        let (a, b, c) = (t[0] as usize, t[1] as usize, t[2] as usize);
        let n = (pos[b] - pos[a]).cross(pos[c] - pos[a]);
        out[a] += n;
        out[b] += n;
        out[c] += n;
    }
    for n in out.iter_mut() {
        *n = n.normalize_or(Vec3::Y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(half: f32, y: f32) -> Vec<Vec3> {
        let mut v = vec![];
        for i in 0..8 {
            v.push(Vec3::new(if i & 1 == 1 { half } else { -half }, y + if i & 2 == 2 { half } else { -half }, if i & 4 == 4 { half } else { -half }));
        }
        v
    }
    const ID: (Quat, Vec3, Vec3) = (Quat::IDENTITY, Vec3::ZERO, Vec3::ONE);

    #[test]
    fn lattice_shape_and_embedding_is_exact_at_rest() {
        let pts = cube(0.5, 2.0);
        let (sb, emb) = SoftBody::lattice(&pts, 3, &PhysMaterial::JELLY, 10.0);
        assert_eq!(sb.cells, [3, 3, 3]);
        assert_eq!(sb.x.len(), 64);
        assert_eq!(sb.tets.len(), 27 * 5);
        assert!(sb.tets.iter().all(|t| t.rest > 0.0));
        let total: f32 = sb.tets.iter().map(|t| t.rest).sum();
        assert!((total - 1.0).abs() < 1e-4, "{total}");
        assert!((sb.m.iter().sum::<f32>() - 10.0).abs() < 1e-3);
        let mut out = vec![];
        sb.embed(&emb, 1.0, &mut out);
        for (a, b) in out.iter().zip(&pts) {
            assert!(a.distance(*b) < 1e-5);
        }
    }

    #[test]
    fn falls_lands_and_keeps_volume() {
        let (mut sb, _) = SoftBody::lattice(&cube(0.25, 1.0), 3, &PhysMaterial::JELLY, 20.0);
        let mut imp = vec![];
        for _ in 0..240 {
            sb.step(1.0 / 60.0, 10, Vec3::new(0.0, -9.81, 0.0), Vec3::ZERO, ID, &Plane(0.0), &mut imp).unwrap();
        }
        let (lo, hi) = sb.aabb();
        assert!(lo.y > -0.02 && lo.y < 0.05, "rests on the plane: {lo}");
        let vol: f32 = sb.tets.iter().map(|t| tet_volume(&sb.x, &t.v)).sum();
        assert!((vol - 0.125).abs() / 0.125 < 0.15, "volume kept: {vol}");
        assert!(hi.y - lo.y > 0.35, "not collapsed: {}", hi.y - lo.y);
    }

    #[test]
    fn deterministic() {
        let run = || {
            let (mut sb, _) = SoftBody::lattice(&cube(0.3, 1.5), 3, &PhysMaterial::JELLY, 20.0);
            let mut imp = vec![];
            for _ in 0..120 {
                sb.step(1.0 / 60.0, 8, Vec3::new(0.0, -9.81, 0.0), Vec3::ZERO, ID, &Plane(0.0), &mut imp).unwrap();
            }
            sb.x
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn metal_dents_permanently_jelly_does_not() {
        // squash the top layer down by 30 %, then let go
        let test = |mat: PhysMaterial| {
            let (mut sb, _) = SoftBody::lattice(&cube(0.25, 0.25), 3, &mat, 5.0);
            struct Press(f32);
            impl Contacts for Press {
                fn hit(&self, p: Vec3, r: f32) -> Option<Hit> {
                    if p.y < r {
                        return Some(Hit { normal: Vec3::Y, depth: r - p.y, body: None, inv_mass: 0.0, vel: Vec3::ZERO, friction: 0.5, restitution: 0.0 });
                    }
                    let d = p.y + r - self.0;
                    (d > 0.0).then_some(Hit { normal: Vec3::NEG_Y, depth: d, body: None, inv_mass: 0.0, vel: Vec3::ZERO, friction: 0.5, restitution: 0.0 })
                }
            }
            let mut imp = vec![];
            for k in 0..60 {
                let top = 0.5 - 0.15 * (k as f32 / 59.0);
                sb.step(1.0 / 60.0, 10, Vec3::new(0.0, -9.81, 0.0), Vec3::ZERO, ID, &Press(top), &mut imp).unwrap();
            }
            for _ in 0..180 {
                sb.step(1.0 / 60.0, 10, Vec3::new(0.0, -9.81, 0.0), Vec3::ZERO, ID, &Plane(0.0), &mut imp).unwrap();
            }
            let vol: f32 = sb.tets.iter().map(|t| tet_volume(&sb.x, &t.v)).sum();
            (vol / 0.125, sb.plastic_strain())
        };
        let (v_metal, p_metal) = test(PhysMaterial::METAL);
        let (v_jelly, p_jelly) = test(PhysMaterial::JELLY);
        assert!(p_metal > 0.01 && v_metal < 0.9, "metal keeps the dent: volume {v_metal} plastic {p_metal}");
        assert!(p_jelly == 0.0 && v_jelly > 0.9, "jelly springs back: volume {v_jelly}");
    }

    #[test]
    fn cloth_pinned_hangs_and_wind_lifts() {
        // 9x9 grid in XY plane, pinned along the top edge
        let n = 9;
        let mut pts = vec![];
        for j in 0..n {
            for i in 0..n {
                pts.push(Vec3::new(i as f32 / 8.0, 2.0 - j as f32 / 8.0, 0.0));
            }
        }
        let mut tris = vec![];
        for j in 0..n - 1 {
            for i in 0..n - 1 {
                let a = (j * n + i) as u32;
                tris.push([a, a + 1, a + n as u32]);
                tris.push([a + 1, a + n as u32 + 1, a + n as u32]);
            }
        }
        let (mut sb, emb) = SoftBody::cloth(&pts, &tris, &PhysMaterial::CLOTH, 0.3);
        assert_eq!(sb.x.len(), 81);
        assert_eq!(emb.vertex_count(), 81);
        sb.set_frame(Quat::IDENTITY, Vec3::ZERO, Vec3::ONE);
        assert_eq!(sb.pin_where(|p| p.y > 1.99), 9);
        let mut imp = vec![];
        for _ in 0..180 {
            sb.step(1.0 / 60.0, 10, Vec3::new(0.0, -9.81, 0.0), Vec3::ZERO, ID, &(), &mut imp).unwrap();
        }
        let low = sb.x.iter().map(|p| p.y).fold(f32::MAX, f32::min);
        assert!(low > 0.9 && low < 1.1, "hangs ~1 m below the pins, no stretch: {low}");
        for _ in 0..240 {
            sb.step(1.0 / 60.0, 10, Vec3::new(0.0, -9.81, 0.0), Vec3::new(0.0, 0.0, 8.0), ID, &(), &mut imp).unwrap();
        }
        let zmax = sb.x.iter().map(|p| p.z).fold(f32::MIN, f32::max);
        assert!(zmax > 0.3, "wind blows it out: {zmax}");
    }

    #[test]
    fn pushes_movable_bodies() {
        struct Box1;
        impl Contacts for Box1 {
            fn hit(&self, p: Vec3, r: f32) -> Option<Hit> {
                let d = r - p.y;
                (d > 0.0).then_some(Hit { normal: Vec3::Y, depth: d, body: Some(7), inv_mass: 0.1, vel: Vec3::ZERO, friction: 0.5, restitution: 0.0 })
            }
        }
        let (mut sb, _) = SoftBody::lattice(&cube(0.2, 0.25), 2, &PhysMaterial::JELLY, 8.0);
        let mut imp = vec![];
        sb.step(1.0 / 60.0, 10, Vec3::new(0.0, -9.81, 0.0), Vec3::ZERO, ID, &Box1, &mut imp).unwrap();
        assert!(imp.is_empty());
        for _ in 0..60 {
            imp.clear();
            sb.step(1.0 / 60.0, 10, Vec3::new(0.0, -9.81, 0.0), Vec3::ZERO, ID, &Box1, &mut imp).unwrap();
        }
        // resting: the body below carries roughly the jelly's weight per second
        let j: Vec3 = imp.iter().map(|i| i.impulse).sum();
        assert!(imp.iter().all(|i| i.body == 7));
        let per_s = -j.y * 60.0;
        assert!(per_s > 8.0 * 9.81 * 0.5 && per_s < 8.0 * 9.81 * 2.0, "weight carried {per_s} N");
    }
}

#[cfg(test)]
mod debug_tests {
    use super::*;
    #[test]
    fn metal_can_rests() {
        let mut pts = vec![];
        for k in 0..=8 {
            for a in 0..28 {
                let t = a as f32 / 28.0 * std::f32::consts::TAU;
                pts.push(Vec3::new(0.3 * t.cos(), k as f32 * 0.1, 0.3 * t.sin()));
            }
        }
        let (mut sb, _) = SoftBody::lattice(&pts, 3, &PhysMaterial::METAL, 2.0);
        let mut imp = vec![];
        for i in 0..12 {
            sb.step(1.0 / 60.0, 10, Vec3::new(0.0, -9.81, 0.0), Vec3::ZERO, (Quat::IDENTITY, Vec3::ZERO, Vec3::ONE), &Plane(0.0), &mut imp).unwrap();
            eprintln!("{i} c {:?} vmax {}", sb.centroid(), sb.v.iter().map(|v| v.length()).fold(0.0, f32::max));
        }
        assert!(sb.centroid().y < 0.45);
        for _ in 0..120 {
            sb.step(1.0 / 60.0, 10, Vec3::new(0.0, -9.81, 0.0), Vec3::ZERO, (Quat::IDENTITY, Vec3::ZERO, Vec3::ONE), &Plane(0.0), &mut imp).unwrap();
        }
        assert!(sb.asleep, "resting can falls asleep");
    }
}

#[cfg(test)]
mod flag_tests {
    use super::*;
    #[test]
    fn side_pinned_flag_droops() {
        let n = 12;
        let mut pts = vec![];
        for j in 0..n {
            for i in 0..n {
                pts.push(Vec3::new(i as f32 / 11.0 * 1.6, 3.2 - j as f32 / 11.0, 0.0));
            }
        }
        let mut tris = vec![];
        for j in 0..n - 1 {
            for i in 0..n - 1 {
                let a = (j * n + i) as u32;
                tris.push([a, a + n as u32, a + 1]);
                tris.push([a + 1, a + n as u32, a + n as u32 + 1]);
            }
        }
        let (mut sb, _) = SoftBody::cloth(&pts, &tris, &PhysMaterial::CLOTH, 0.24);
        sb.set_frame(Quat::IDENTITY, Vec3::ZERO, Vec3::ONE);
        sb.pin_where(|p| p.x < 0.01);
        let mut imp = vec![];
        for k in 0..180 {
            sb.step(1.0 / 60.0, 10, Vec3::new(0.0, -9.81, 0.0), Vec3::ZERO, (Quat::IDENTITY, Vec3::ZERO, Vec3::ONE), &(), &mut imp).unwrap();
            if k % 30 == 0 {
                let ymax = sb.x.iter().map(|p| p.y).fold(f32::MIN, f32::max);
                let ymin = sb.x.iter().map(|p| p.y).fold(f32::MAX, f32::min);
                let xmax = sb.x.iter().map(|p| p.x).fold(f32::MIN, f32::max);
                eprintln!("{k} y {ymin:.2}..{ymax:.2} xmax {xmax:.2}");
            }
        }
        let ymax = sb.x.iter().map(|p| p.y).fold(f32::MIN, f32::max);
        assert!(ymax < 3.25, "nothing rises above the pins: {ymax}");
    }
}
