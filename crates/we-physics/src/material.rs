//! [`PhysMaterial`]: what a body is made of. One component, seven presets, every field in plain units.

use crate::error::PhysError;
use bevy::prelude::*;

/// What a body is made of. Put it next to [`crate::Body`] on a mesh entity:
///
/// ```ignore
/// commands.spawn((Mesh3d(ball), MeshMaterial3d(red), Transform::from_xyz(0.0, 3.0, 0.0),
///                 Body::dynamic(), PhysMaterial::RUBBER));
/// // custom: start from the closest preset
/// PhysMaterial { stiffness: 0.4, ..PhysMaterial::JELLY }
/// ```
///
/// `stiffness == 1` and `plasticity == 0` make a **rigid** body (Rapier); anything softer makes a
/// **deformable** (own XPBD solver on a lattice around the mesh) unless the body is [`crate::Body::rigid`].
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct PhysMaterial {
    /// kg/m³. Mass = density × volume of the shape (water = 1000, wood ≈ 600, steel ≈ 7800).
    pub density: f32,
    /// Coulomb friction coefficient, ≥ 0 (0 = ice, 0.5 = wood on wood, 1+ = rubber).
    pub friction: f32,
    /// Bounciness 0..=1 (0 = no bounce, 0.8 = rubber ball).
    pub restitution: f32,
    /// 0..=1: 1 = rigid, 0.9 = sheet metal, 0.3 = jelly, 0.05 = very soft. Maps to XPBD compliance.
    pub stiffness: f32,
    /// 0..=1: how much of a deformation beyond the yield strain stays (dents). 0 = elastic, 1 = clay.
    pub plasticity: f32,
    /// Internal damping per second, ≥ 0, of deformables: jelly wobble dies out faster with more. It never slows the
    /// body as a whole (falling, flying, spinning): that is `drag`. Rigid bodies ignore it.
    pub damping: f32,
    /// Air drag per second, ≥ 0, on the motion of the whole body. Everything falls at `Gravity`; the terminal speed
    /// is g / drag: 0.05 (default) ≈ 200 m/s, 0.3 (cloth) ≈ 33 m/s, 3 (a feather, a parachute) ≈ 3 m/s.
    pub drag: f32,
}

impl Default for PhysMaterial {
    fn default() -> Self {
        PhysMaterial::WOOD
    }
}

impl PhysMaterial {
    /// Wood crate: rigid, medium friction, little bounce.
    pub const WOOD: PhysMaterial = PhysMaterial { density: 600.0, friction: 0.55, restitution: 0.15, stiffness: 1.0, plasticity: 0.0, damping: 0.05, drag: 0.05 };
    /// Sheet metal (a can, a barrel): stiff but dents on hard hits. Deformable — use `Body::rigid()` for solid steel.
    pub const METAL: PhysMaterial = PhysMaterial { density: 2700.0, friction: 0.35, restitution: 0.2, stiffness: 0.9, plasticity: 0.85, damping: 1.0, drag: 0.05 };
    /// Rubber ball: rigid shape, high friction, bouncy.
    pub const RUBBER: PhysMaterial = PhysMaterial { density: 1100.0, friction: 0.9, restitution: 0.82, stiffness: 1.0, plasticity: 0.0, damping: 0.05, drag: 0.05 };
    /// Glass: rigid, slippery, heavy-ish (does not shatter yet).
    pub const GLASS: PhysMaterial = PhysMaterial { density: 2500.0, friction: 0.2, restitution: 0.25, stiffness: 1.0, plasticity: 0.0, damping: 0.02, drag: 0.02 };
    /// Stone: rigid, heavy, rough, dead.
    pub const STONE: PhysMaterial = PhysMaterial { density: 2600.0, friction: 0.8, restitution: 0.05, stiffness: 1.0, plasticity: 0.0, damping: 0.05, drag: 0.05 };
    /// Cloth (flags, curtains): light, soft, no stretch memory. Use with `Body::cloth()`.
    pub const CLOTH: PhysMaterial = PhysMaterial { density: 300.0, friction: 0.6, restitution: 0.0, stiffness: 0.8, plasticity: 0.0, damping: 0.3, drag: 0.3 };
    /// Jelly: soft, wobbly, keeps its volume, comes back to shape.
    pub const JELLY: PhysMaterial = PhysMaterial { density: 1050.0, friction: 0.7, restitution: 0.1, stiffness: 0.35, plasticity: 0.0, damping: 0.6, drag: 0.05 };

    /// Preset by name (`wood`, `metal`, `rubber`, `glass`, `stone`, `cloth`, `jelly`).
    pub fn preset(name: &str) -> Option<PhysMaterial> {
        Some(match name.to_ascii_lowercase().as_str() {
            "wood" => Self::WOOD,
            "metal" => Self::METAL,
            "rubber" => Self::RUBBER,
            "glass" => Self::GLASS,
            "stone" => Self::STONE,
            "cloth" => Self::CLOTH,
            "jelly" => Self::JELLY,
            _ => return None,
        })
    }

    /// True if this material makes a deformable body (not rigid).
    pub fn is_deformable(&self) -> bool {
        self.stiffness < 1.0 || self.plasticity > 0.0
    }

    /// Checks ranges; the error carries a `WE-0900` code and a fix hint.
    pub fn validate(&self) -> Result<(), PhysError> {
        let bad = |field: &'static str, value: f32, range: &'static str| Err(PhysError::Material { field, value, range });
        if !(self.density.is_finite() && self.density > 0.0) {
            return bad("density", self.density, "> 0 kg/m³ (water 1000)");
        }
        if !(self.friction.is_finite() && self.friction >= 0.0) {
            return bad("friction", self.friction, ">= 0");
        }
        if !(0.0..=1.0).contains(&self.restitution) {
            return bad("restitution", self.restitution, "0..=1");
        }
        if !(0.0..=1.0).contains(&self.stiffness) {
            return bad("stiffness", self.stiffness, "0..=1 (1 = rigid)");
        }
        if !(0.0..=1.0).contains(&self.plasticity) {
            return bad("plasticity", self.plasticity, "0..=1 (0 = elastic)");
        }
        if !(self.damping.is_finite() && self.damping >= 0.0) {
            return bad("damping", self.damping, ">= 0 per second");
        }
        if !(self.drag.is_finite() && self.drag >= 0.0) {
            return bad("drag", self.drag, ">= 0 per second");
        }
        Ok(())
    }

    /// XPBD compliance (m/N, inverse stiffness) of a distance constraint of rest length `len` for this
    /// stiffness. Log-scale so that 0.35 (jelly) wobbles and 0.9 (metal) barely flexes; 1 → 0 (hard).
    pub fn edge_compliance(&self, len: f32) -> f32 {
        if self.stiffness >= 1.0 {
            return 0.0;
        }
        // 0 → 1e-3, 1 → 1e-8; divided by length so that finer lattices are not softer overall
        let e = -3.0 - 5.0 * self.stiffness;
        10f32.powf(e) / len.max(1e-3)
    }

    /// Volume constraint compliance (keeps jelly from collapsing).
    pub fn volume_compliance(&self) -> f32 {
        if self.stiffness >= 1.0 {
            return 0.0;
        }
        10f32.powf(-6.0 - 4.0 * self.stiffness)
    }

    /// Strain at which a constraint starts to deform permanently (plasticity > 0): metal yields early.
    pub fn yield_strain(&self) -> f32 {
        0.12 - 0.1 * self.plasticity
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_valid_and_kinds() {
        for n in ["wood", "metal", "rubber", "glass", "stone", "cloth", "jelly"] {
            let m = PhysMaterial::preset(n).unwrap();
            m.validate().unwrap();
        }
        assert!(!PhysMaterial::WOOD.is_deformable());
        assert!(!PhysMaterial::RUBBER.is_deformable());
        assert!(PhysMaterial::METAL.is_deformable());
        assert!(PhysMaterial::JELLY.is_deformable());
        assert!(PhysMaterial::preset("cheese").is_none());
    }

    #[test]
    fn validation_codes() {
        let e = PhysMaterial { stiffness: 1.5, ..PhysMaterial::JELLY }.validate().unwrap_err();
        assert_eq!(e.code(), "WE-0900");
        assert!(e.to_string().contains("stiffness"), "{e}");
        assert!(PhysMaterial { density: 0.0, ..PhysMaterial::WOOD }.validate().is_err());
        assert!(PhysMaterial { restitution: -0.1, ..PhysMaterial::WOOD }.validate().is_err());
    }

    #[test]
    fn compliance_monotonic() {
        let soft = PhysMaterial { stiffness: 0.2, ..PhysMaterial::JELLY }.edge_compliance(0.3);
        let hard = PhysMaterial { stiffness: 0.9, ..PhysMaterial::JELLY }.edge_compliance(0.3);
        assert!(soft > hard && hard > 0.0);
        assert_eq!(PhysMaterial::WOOD.edge_compliance(0.3), 0.0);
    }
}
