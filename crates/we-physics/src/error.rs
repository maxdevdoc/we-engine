//! Physics errors and warnings with stable `WE-09xx` codes (same registry as the CLI: `we errors WE-0900`,
//! docs/errors.md). Fatal ones end `we run`; warnings land in the report's `errors[]` without failing the run.

use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub enum PhysError {
    /// A [`crate::PhysMaterial`] field is out of range.
    Material { field: &'static str, value: f32, range: &'static str },
    /// [`crate::Body`] on an entity without `Mesh3d` and without a [`crate::Shape`].
    NoShape { entity: String },
    /// Deformable / cloth needs a `Mesh3d` with positions (and triangles for cloth).
    NeedsMesh { entity: String, detail: String },
    /// Mesh too large to simulate as a deformable / cloth.
    MeshTooBig { entity: String, vertices: usize, max: usize },
    /// More deformables than the current `max_deformables` knob: the farthest wait (frozen shape).
    DeformableBudget { active: usize, total: usize },
    /// Physics step over its CPU budget at the deepest governor rung.
    OverBudget { p95_ms: f32, budget_ms: f32 },
    /// A body fell below the kill plane and was removed from the simulation.
    FellOut { entity: String, y: f32 },
    /// A deformable produced NaN / runaway velocities; it was reset to its rest shape.
    Unstable { entity: String },
    /// The mesh of a body did not load in time.
    MeshNotLoaded { entity: String, seconds: f32 },
}

impl PhysError {
    pub fn code(&self) -> &'static str {
        match self {
            PhysError::Material { .. } => "WE-0900",
            PhysError::NoShape { .. } => "WE-0901",
            PhysError::NeedsMesh { .. } => "WE-0902",
            PhysError::MeshTooBig { .. } => "WE-0903",
            PhysError::DeformableBudget { .. } => "WE-0904",
            PhysError::OverBudget { .. } => "WE-0905",
            PhysError::FellOut { .. } => "WE-0906",
            PhysError::Unstable { .. } => "WE-0907",
            PhysError::MeshNotLoaded { .. } => "WE-0908",
        }
    }

    /// Fatal errors end the run; the rest are warnings (the scene keeps going).
    pub fn is_fatal(&self) -> bool {
        matches!(self, PhysError::Material { .. } | PhysError::NoShape { .. } | PhysError::NeedsMesh { .. } | PhysError::MeshTooBig { .. })
    }

    pub fn hint(&self) -> &'static str {
        match self {
            PhysError::Material { .. } => "Start from a preset and change one field: `PhysMaterial { stiffness: 0.5, ..PhysMaterial::JELLY }`. Ranges: density > 0 kg/m³, friction >= 0, restitution 0..=1, stiffness 0..=1 (1 = rigid), plasticity 0..=1, damping >= 0, drag >= 0.",
            PhysError::NoShape { .. } => "Body needs a shape: put it on an entity with `Mesh3d` (shape from the mesh) or add `Shape::Box(half)` / `Shape::Ball(r)` / `Shape::Capsule{..}` (ClusterMesh entities have no CPU mesh).",
            PhysError::NeedsMesh { .. } => "Deformables and cloth deform a CPU mesh: spawn them with `Mesh3d(meshes.add(...))` (Cuboid, Sphere, Cylinder, Plane3d::default().mesh().subdivisions(16) for cloth). Use `Body::rigid()` for ClusterMesh/Shape-only bodies.",
            PhysError::MeshTooBig { .. } => "Cloth simulates every vertex: keep it <= 4096 vertices (Plane3d subdivisions <= 63). Deformable volumes embed any mesh but cap at 65536 vertices; use a lower-poly mesh or `Body::rigid()`.",
            PhysError::DeformableBudget { .. } => "The device profile allows fewer simultaneous deformables (`physics.max_deformables`, governor-lowered under load): the farthest ones keep their shape until a slot frees. Use `Body::rigid()` for bodies that need not bend, or raise the profile value.",
            PhysError::OverBudget { .. } => "Physics exceeds its CPU budget even at the cheapest rung: fewer dynamic bodies, coarser deformables (`Body::soft().cells(2)`), smaller cloth, or freeze far bodies sooner (profile `physics.freeze_distance`).",
            PhysError::FellOut { .. } => "The body fell through the world: spawn it above the ground (`ground.height(x, z) + half height`), give the ground a collider (`Terrain` cluster mesh, a fixed `Body` or `Collider`), or raise its CCD (`Body::dynamic().fast()`).",
            PhysError::Unstable { .. } => "The deformable blew up (NaN or > 100 m/s) and was reset. Increase substeps (profile `physics.start.substeps`), lower stiffness slightly, avoid spawning it inside other colliders.",
            PhysError::MeshNotLoaded { .. } => "The mesh asset of this Body never loaded: check the asset path (web/assets/) or create the mesh in code with `meshes.add(...)`.",
        }
    }
}

impl fmt::Display for PhysError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let c = self.code();
        match self {
            PhysError::Material { field, value, range } => write!(f, "{c} PhysMaterial.{field} = {value} is out of range ({range})"),
            PhysError::NoShape { entity } => write!(f, "{c} Body on {entity} has no Mesh3d and no Shape"),
            PhysError::NeedsMesh { entity, detail } => write!(f, "{c} deformable/cloth {entity} needs a CPU mesh: {detail}"),
            PhysError::MeshTooBig { entity, vertices, max } => write!(f, "{c} mesh of {entity} has {vertices} vertices > {max}"),
            PhysError::DeformableBudget { active, total } => write!(f, "{c} {total} deformables, only {active} simulated (max_deformables)"),
            PhysError::OverBudget { p95_ms, budget_ms } => write!(f, "{c} physics p95 {p95_ms:.2} ms > budget {budget_ms:.2} ms at the deepest rung"),
            PhysError::FellOut { entity, y } => write!(f, "{c} body {entity} fell out of the world (y = {y:.1}) and was removed"),
            PhysError::Unstable { entity } => write!(f, "{c} deformable {entity} became unstable and was reset to rest shape"),
            PhysError::MeshNotLoaded { entity, seconds } => write!(f, "{c} mesh of body {entity} not loaded after {seconds:.0} s"),
        }
    }
}

impl std::error::Error for PhysError {}

#[cfg(test)]
mod tests {
    use super::*;

    /// The CLI registry (`we errors`) and docs/errors.md carry the same hints.
    #[test]
    fn registry_in_sync() {
        let reg = include_str!("../../we-cli/src/errors.rs");
        let doc = include_str!("../../../docs/errors.md");
        let all = [
            PhysError::Material { field: "x", value: 0.0, range: "" },
            PhysError::NoShape { entity: "e".into() },
            PhysError::NeedsMesh { entity: "e".into(), detail: "".into() },
            PhysError::MeshTooBig { entity: "e".into(), vertices: 0, max: 0 },
            PhysError::DeformableBudget { active: 0, total: 0 },
            PhysError::OverBudget { p95_ms: 0.0, budget_ms: 0.0 },
            PhysError::FellOut { entity: "e".into(), y: 0.0 },
            PhysError::Unstable { entity: "e".into() },
            PhysError::MeshNotLoaded { entity: "e".into(), seconds: 0.0 },
        ];
        for e in all {
            assert!(reg.contains(e.code()) && reg.contains(e.hint()), "{} missing in we-cli errors.rs", e.code());
            assert!(doc.contains(e.code()) && doc.contains(e.hint()), "{} missing in docs/errors.md", e.code());
            assert!(e.to_string().starts_with(e.code()));
        }
    }
}
