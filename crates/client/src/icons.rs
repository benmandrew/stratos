//! Strategic icons, in the style of Supreme Commander. The outer shape
//! gives the general type: a diamond for land units, a triangle for
//! aircraft (an arrowhead for fighters, a broad wedge for bombers, a
//! pentagon for gunships), a square for structures, a wide rectangle for
//! factories and a large hexagon for the commander. A black marking
//! inside gives the role, and 1 to 4 bars below give the tier. Every
//! shape and bar has a black outline, so icons stand out from the
//! terrain and from each other.
//!
//! Each icon is a flat mesh in the XY plane, 1 unit tall for the shape
//! of a land unit, centred on the shape. Vertex colours are white where
//! the team colour shows and black for outlines and markings; the
//! material or shader multiplies them by the team colour. Layers are
//! stacked along +Z, towards the camera once the icon faces it: outline,
//! then fill, then markings.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, FRAC_PI_8, PI, TAU};

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use sim::{StructureKind, StructureTypeId, UnitTypeId};

/// The outer shape of an icon: the general type of what it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shape {
    Land,
    /// Aircraft that are not fighters, bombers or gunships.
    Air,
    Fighter,
    Bomber,
    Gunship,
    Commander,
    Structure,
    Factory,
}

/// The black marking inside an icon: the role of what it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mark {
    None,
    /// A dot.
    DirectFire,
    /// A dot on a long bar.
    Sniper,
    /// A cross.
    Artillery,
    /// An arrow pointing up.
    Missile,
    /// A chevron pointing up.
    AntiAir,
    /// A hollow square.
    Engineer,
    /// A ring with a dot.
    Intel,
    /// A triangle pointing down.
    Bomb,
    /// Two bars.
    Transport,
    /// A diamond.
    Mass,
    /// A lightning bolt.
    Energy,
    /// A diamond on a bar.
    MassStorage,
    /// A bolt on a bar.
    EnergyStorage,
    /// A hollow diamond.
    LandFactory,
    /// A hollow triangle.
    AirFactory,
    /// A dome.
    Shield,
    /// A star.
    Commander,
}

/// What an icon shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Icon {
    pub shape: Shape,
    pub mark: Mark,
    /// Bars below the shape: the tech tier, or 0 for none.
    pub tier: u8,
}

/// The type of Bastion's whose model and icon a type of Brood or Lattice
/// borrows, as a placeholder until it has its own. Every other type stands
/// for itself.
pub fn stand_in(t: UnitTypeId) -> UnitTypeId {
    use UnitTypeId as U;
    match t {
        U::DRONE => U::ENGINEER_T1,
        U::GNAT => U::AIR_SCOUT,
        U::RAIDER => U::LIGHT_TANK,
        U::SPITTER => U::LIGHT_ARTILLERY,
        U::NEEDLER => U::MOBILE_AA,
        U::WASP => U::INTERCEPTOR,
        U::MAULER => U::MAIN_BATTLE_TANK,
        U::LOBBER => U::LIGHT_ARTILLERY,
        U::THORN => U::MOBILE_FLAK,
        U::STINGER => U::GUNSHIP,
        U::RAVAGER => U::ASSAULT_WALKER,
        U::BOMBARD => U::HEAVY_ARTILLERY,
        U::HORNET => U::AIR_SUPERIORITY,
        U::LOCUST => U::HEAVY_GUNSHIP,
        U::COLOSSUS => U::SIEGE_WALKER,
        U::LATTICE_ENGINEER_T1 => U::ENGINEER_T1,
        U::LATTICE_OUTRIDER => U::SCOUT,
        U::LATTICE_LINE_TANK => U::LIGHT_TANK,
        U::LATTICE_FIELD_GUN => U::LIGHT_ARTILLERY,
        U::LATTICE_AA_CARRIER => U::MOBILE_AA,
        U::LATTICE_SPOTTER => U::AIR_SCOUT,
        U::LATTICE_FIGHTER => U::INTERCEPTOR,
        U::LATTICE_ENGINEER_T2 => U::ENGINEER_T2,
        U::LATTICE_MEDIUM_TANK => U::MAIN_BATTLE_TANK,
        U::LATTICE_LEVEL_BOMBER => U::LIGHT_BOMBER,
        U::LATTICE_ENGINEER_T3 => U::ENGINEER_T3,
        U::LATTICE_HEAVY_TANK => U::ASSAULT_WALKER,
        U::LATTICE_HEAVY_GUN => U::HEAVY_ARTILLERY,
        U::LATTICE_HEAVY_AA_CARRIER => U::HEAVY_AA,
        U::LATTICE_HEAVY_FIGHTER => U::AIR_SUPERIORITY,
        U::LATTICE_RAILWAY_GUN => U::HEAVY_ARTILLERY,
        _ => t,
    }
}

/// The icon of a unit type.
pub fn unit_icon(t: UnitTypeId) -> Icon {
    use Mark as M;
    use Shape as S;
    use UnitTypeId as U;
    let def = t.def();
    let (shape, mark) = match stand_in(t) {
        U::COMMANDER => (S::Commander, M::Commander),
        U::ENGINEER_T1 | U::ENGINEER_T2 | U::ENGINEER_T3 => (S::Land, M::Engineer),
        U::SCOUT => (S::Land, M::Intel),
        U::LIGHT_TANK | U::MAIN_BATTLE_TANK | U::ASSAULT_WALKER | U::SIEGE_WALKER => {
            (S::Land, M::DirectFire)
        }
        U::SNIPER => (S::Land, M::Sniper),
        U::LIGHT_ARTILLERY | U::HEAVY_ARTILLERY => (S::Land, M::Artillery),
        U::MISSILE_LAUNCHER => (S::Land, M::Missile),
        U::MOBILE_AA | U::MOBILE_FLAK | U::HEAVY_AA => (S::Land, M::AntiAir),
        U::AIR_SCOUT => (S::Air, M::Intel),
        U::TRANSPORT => (S::Air, M::Transport),
        U::INTERCEPTOR | U::AIR_SUPERIORITY => (S::Fighter, M::AntiAir),
        U::LIGHT_BOMBER | U::STRATEGIC_BOMBER => (S::Bomber, M::Bomb),
        U::GUNSHIP | U::HEAVY_GUNSHIP => (S::Gunship, M::DirectFire),
        _ if def.layer == sim::Layer::Air => (S::Air, M::None),
        _ => (S::Land, M::None),
    };
    Icon {
        shape,
        mark,
        tier: if t.is_commander() { 0 } else { def.tier },
    }
}

/// The icon of a structure type.
pub fn structure_icon(t: StructureTypeId) -> Icon {
    use Mark as M;
    use Shape as S;
    use StructureTypeId as T;
    let def = t.def();
    let (shape, mark) = match def.kind {
        StructureKind::Block => (S::Structure, M::None),
        StructureKind::MassExtractor => (S::Structure, M::Mass),
        StructureKind::EnergyGenerator => (S::Structure, M::Energy),
        StructureKind::MassStorage => (S::Structure, M::MassStorage),
        StructureKind::EnergyStorage => (S::Structure, M::EnergyStorage),
        StructureKind::LandFactory | StructureKind::Nest => (S::Factory, M::LandFactory),
        StructureKind::AirFactory => (S::Factory, M::AirFactory),
        StructureKind::Turret
            if matches!(
                t,
                T::ANTI_AIR_T1
                    | T::ANTI_AIR_T2
                    | T::LATTICE_ANTI_AIR_T1
                    | T::LATTICE_ANTI_AIR_T2
                    | T::NEEDLE_TURRET
            ) =>
        {
            (S::Structure, M::AntiAir)
        }
        StructureKind::Turret => (S::Structure, M::DirectFire),
        StructureKind::Radar => (S::Structure, M::Intel),
        StructureKind::Shield => (S::Structure, M::Shield),
        StructureKind::Artillery => (S::Structure, M::Artillery),
        // The marking and bars of the unit it becomes.
        StructureKind::Assembly => (
            S::Structure,
            def.assembles.map_or(M::None, |u| unit_icon(u).mark),
        ),
        // Placeholders, until Lattice has marks of its own.
        StructureKind::RailHub => (S::Structure, M::Transport),
        StructureKind::RailJunction => (S::Structure, M::Sniper),
    };
    Icon {
        shape,
        mark,
        tier: def.assembles.map_or(def.tier, |u| u.def().tier),
    }
}

/// Width of the black outline, as a fraction of a land unit's icon.
const OUTLINE: f32 = 0.09;

/// Depth of each layer along +Z, as a fraction of the icon's size.
const OUTLINE_Z: f32 = 0.0;
const FILL_Z: f32 = 0.001;
const INK_Z: f32 = 0.002;

const WHITE: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

/// Tier bars: half their width, the height of each, and the black gap
/// between them.
const BAR_HALF_W: f32 = 0.26;
const BAR_H: f32 = 0.09;
const BAR_GAP: f32 = 0.06;

/// Four bars are thinner and closer, so that they stay in the icon's box.
const BAR_H_T4: f32 = 0.08;
const BAR_GAP_T4: f32 = 0.05;

/// An outer shape: its outline counter-clockwise, a point inside it from
/// which every corner is visible, and the circle the marking fills.
struct Outline {
    corners: Vec<Vec2>,
    kernel: Vec2,
    mark_centre: Vec2,
    mark_radius: f32,
}

fn outline(shape: Shape) -> Outline {
    let v = Vec2::new;
    let (corners, kernel, mark_centre, mark_radius) = match shape {
        Shape::Land => (
            vec![v(0.0, -0.5), v(0.5, 0.0), v(0.0, 0.5), v(-0.5, 0.0)],
            Vec2::ZERO,
            Vec2::ZERO,
            0.27,
        ),
        Shape::Air => (
            vec![v(0.0, 0.5), v(-0.52, -0.42), v(0.52, -0.42)],
            v(0.0, -0.1),
            v(0.0, -0.11),
            0.22,
        ),
        Shape::Fighter => (
            vec![v(0.0, 0.55), v(-0.5, -0.45), v(0.0, -0.3), v(0.5, -0.45)],
            v(0.0, -0.03),
            v(0.0, -0.03),
            0.2,
        ),
        Shape::Bomber => (
            vec![v(-0.62, -0.4), v(0.62, -0.4), v(0.2, 0.4), v(-0.2, 0.4)],
            Vec2::ZERO,
            v(0.0, -0.02),
            0.27,
        ),
        Shape::Gunship => (
            vec![
                v(0.0, 0.5),
                v(-0.5, 0.05),
                v(-0.38, -0.45),
                v(0.38, -0.45),
                v(0.5, 0.05),
            ],
            Vec2::ZERO,
            v(0.0, -0.02),
            0.28,
        ),
        Shape::Commander => (
            (0..6)
                .map(|k| Vec2::from_angle(FRAC_PI_2 + k as f32 * TAU / 6.0) * 0.72)
                .collect(),
            Vec2::ZERO,
            Vec2::ZERO,
            0.5,
        ),
        Shape::Structure => (
            vec![
                v(-0.42, -0.42),
                v(0.42, -0.42),
                v(0.42, 0.42),
                v(-0.42, 0.42),
            ],
            Vec2::ZERO,
            Vec2::ZERO,
            0.31,
        ),
        Shape::Factory => (
            vec![
                v(-0.62, -0.38),
                v(0.62, -0.38),
                v(0.62, 0.38),
                v(-0.62, 0.38),
            ],
            Vec2::ZERO,
            Vec2::ZERO,
            0.29,
        ),
    };
    Outline {
        corners,
        kernel,
        mark_centre,
        mark_radius,
    }
}

/// The polygon `corners` (counter-clockwise) grown outwards by `w`, with
/// sharp corners cut to at most 2.5 `w` from the original corner.
fn grow(corners: &[Vec2], w: f32) -> Vec<Vec2> {
    let n = corners.len();
    (0..n)
        .map(|i| {
            let prev = corners[(i + n - 1) % n];
            let cur = corners[i];
            let next = corners[(i + 1) % n];
            let out = |d: Vec2| Vec2::new(d.y, -d.x).normalize();
            let (a, b) = (out(cur - prev), out(next - cur));
            let miter = (a + b).normalize();
            let reach = (w / miter.dot(a)).min(2.5 * w);
            cur + miter * reach
        })
        .collect()
}

/// Triangles with a colour per layer, built up into a mesh.
#[derive(Default)]
struct Builder {
    positions: Vec<[f32; 3]>,
    colours: Vec<[f32; 4]>,
}

impl Builder {
    /// A triangle facing +Z, whatever the order of its corners.
    fn tri(&mut self, a: Vec2, b: Vec2, c: Vec2, z: f32, colour: [f32; 4]) {
        let (b, c) = if (b - a).perp_dot(c - a) < 0.0 {
            (c, b)
        } else {
            (b, c)
        };
        for p in [a, b, c] {
            self.positions.push([p.x, p.y, z]);
            self.colours.push(colour);
        }
    }

    /// A polygon that is star-shaped about `centre`, as a fan.
    fn fan(&mut self, centre: Vec2, ring: &[Vec2], z: f32, colour: [f32; 4]) {
        for (i, &a) in ring.iter().enumerate() {
            self.tri(centre, a, ring[(i + 1) % ring.len()], z, colour);
        }
    }

    /// A convex quadrilateral.
    fn quad(&mut self, q: [Vec2; 4], z: f32, colour: [f32; 4]) {
        self.tri(q[0], q[1], q[2], z, colour);
        self.tri(q[0], q[2], q[3], z, colour);
    }

    /// An axis-aligned rectangle.
    fn rect(&mut self, centre: Vec2, half: Vec2, z: f32, colour: [f32; 4]) {
        let (lo, hi) = (centre - half, centre + half);
        self.quad(
            [lo, Vec2::new(hi.x, lo.y), hi, Vec2::new(lo.x, hi.y)],
            z,
            colour,
        );
    }

    /// A regular polygon of `sides` with circumradius `r`, its first
    /// corner `turn` radians from +X.
    fn ngon(&mut self, centre: Vec2, r: f32, sides: u32, turn: f32, z: f32, colour: [f32; 4]) {
        let ring: Vec<_> = (0..sides)
            .map(|k| centre + Vec2::from_angle(turn + k as f32 * TAU / sides as f32) * r)
            .collect();
        self.fan(centre, &ring, z, colour);
    }

    /// The band between two regular polygons, from angle `from` through
    /// `span` radians in `sides` steps; a full ring when `span` is TAU.
    #[allow(clippy::too_many_arguments)]
    fn band(
        &mut self,
        centre: Vec2,
        outer: f32,
        inner: f32,
        sides: u32,
        from: f32,
        span: f32,
        z: f32,
        colour: [f32; 4],
    ) {
        for k in 0..sides {
            let a = Vec2::from_angle(from + k as f32 * span / sides as f32);
            let b = Vec2::from_angle(from + (k + 1) as f32 * span / sides as f32);
            self.quad(
                [
                    centre + a * inner,
                    centre + a * outer,
                    centre + b * outer,
                    centre + b * inner,
                ],
                z,
                colour,
            );
        }
    }

    fn into_mesh(self) -> Mesh {
        let n = self.positions.len();
        Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, self.positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0, 0.0, 1.0]; n])
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0.0, 0.0]; n])
        .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, self.colours)
        .with_inserted_indices(Indices::U32((0..n as u32).collect()))
    }
}

/// Draws a marking in black, filling the circle at `c` of radius `r`.
fn draw_mark(b: &mut Builder, mark: Mark, c: Vec2, r: f32) {
    let p = |x: f32, y: f32| c + Vec2::new(x, y) * r;
    let z = INK_Z;
    let ink = BLACK;
    // A lightning bolt: two overlapping wedges, scaled by `s` about `at`.
    let bolt = |b: &mut Builder, at: Vec2, s: f32| {
        let q = |x: f32, y: f32| at + Vec2::new(x, y) * r * s;
        b.tri(q(0.32, 1.0), q(-0.58, -0.14), q(0.2, -0.14), z, ink);
        b.tri(q(-0.32, -1.0), q(0.58, 0.14), q(-0.2, 0.14), z, ink);
    };
    match mark {
        Mark::None => {}
        Mark::DirectFire => b.ngon(c, 0.58 * r, 8, FRAC_PI_8, z, ink),
        Mark::Sniper => {
            b.ngon(c, 0.42 * r, 8, FRAC_PI_8, z, ink);
            b.rect(c, Vec2::new(0.98, 0.13) * r, z, ink);
        }
        Mark::Artillery => {
            b.rect(c, Vec2::new(0.92, 0.2) * r, z, ink);
            b.rect(c, Vec2::new(0.2, 0.92) * r, z, ink);
        }
        Mark::Missile => {
            b.tri(p(0.0, 1.0), p(-0.6, 0.12), p(0.6, 0.12), z, ink);
            b.rect(p(0.0, -0.4), Vec2::new(0.2, 0.55) * r, z, ink);
        }
        Mark::AntiAir => {
            b.quad(
                [p(0.0, 0.75), p(-0.98, -0.2), p(-0.68, -0.52), p(0.0, 0.14)],
                z,
                ink,
            );
            b.quad(
                [p(0.0, 0.75), p(0.0, 0.14), p(0.68, -0.52), p(0.98, -0.2)],
                z,
                ink,
            );
        }
        Mark::Engineer => b.band(c, 0.92 * r, 0.48 * r, 4, FRAC_PI_4, TAU, z, ink),
        Mark::Intel => {
            b.band(c, 0.92 * r, 0.6 * r, 12, 0.0, TAU, z, ink);
            b.ngon(c, 0.26 * r, 8, FRAC_PI_8, z, ink);
        }
        Mark::Bomb => b.tri(p(0.0, -0.9), p(0.85, 0.55), p(-0.85, 0.55), z, ink),
        Mark::Transport => {
            b.rect(p(0.0, 0.36), Vec2::new(0.88, 0.18) * r, z, ink);
            b.rect(p(0.0, -0.36), Vec2::new(0.88, 0.18) * r, z, ink);
        }
        Mark::Mass => b.ngon(c, 0.8 * r, 4, 0.0, z, ink),
        Mark::Energy => bolt(b, c, 0.95),
        Mark::MassStorage => {
            b.ngon(p(0.0, 0.22), 0.6 * r, 4, 0.0, z, ink);
            b.rect(p(0.0, -0.7), Vec2::new(0.8, 0.15) * r, z, ink);
        }
        Mark::EnergyStorage => {
            bolt(b, p(0.0, 0.2), 0.68);
            b.rect(p(0.0, -0.72), Vec2::new(0.8, 0.15) * r, z, ink);
        }
        Mark::LandFactory => b.band(c, 0.98 * r, 0.5 * r, 4, 0.0, TAU, z, ink),
        Mark::AirFactory => b.band(p(0.0, -0.12), 1.05 * r, 0.5 * r, 3, FRAC_PI_2, TAU, z, ink),
        Mark::Shield => b.band(p(0.0, -0.4), 1.0 * r, 0.62 * r, 8, 0.0, PI, z, ink),
        Mark::Commander => {
            let star: Vec<_> = (0..10)
                .map(|k| {
                    let reach = if k % 2 == 0 { 1.0 } else { 0.42 };
                    c + Vec2::from_angle(FRAC_PI_2 + k as f32 * TAU / 10.0) * reach * r
                })
                .collect();
            b.fan(c, &star, z, ink);
        }
    }
}

/// The mesh of an icon.
pub fn icon_mesh(icon: Icon) -> Mesh {
    let mut b = Builder::default();
    let o = outline(icon.shape);
    b.fan(o.kernel, &grow(&o.corners, OUTLINE), OUTLINE_Z, BLACK);
    b.fan(o.kernel, &o.corners, FILL_Z, WHITE);
    draw_mark(&mut b, icon.mark, o.mark_centre, o.mark_radius);
    if icon.tier > 0 {
        let n = f32::from(icon.tier);
        let (bar, gap) = if icon.tier < 4 {
            (BAR_H, BAR_GAP)
        } else {
            (BAR_H_T4, BAR_GAP_T4)
        };
        let bottom = o.corners.iter().map(|c| c.y).fold(f32::INFINITY, f32::min);
        // The bars hang below the outline, on a black backing that
        // outlines them and fills the gaps between them.
        let top = bottom - OUTLINE * 0.5;
        let height = 2.0 * OUTLINE + n * bar + (n - 1.0) * gap;
        b.rect(
            Vec2::new(0.0, top - height * 0.5),
            Vec2::new(BAR_HALF_W + OUTLINE, height * 0.5),
            OUTLINE_Z,
            BLACK,
        );
        for k in 0..icon.tier {
            let y = top - OUTLINE - bar * 0.5 - f32::from(k) * (bar + gap);
            b.rect(
                Vec2::new(0.0, y),
                Vec2::new(BAR_HALF_W, bar * 0.5),
                FILL_Z,
                WHITE,
            );
        }
    }
    b.into_mesh()
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::mesh::VertexAttributeValues;
    use std::collections::HashMap;

    fn every_unit() -> impl Iterator<Item = UnitTypeId> {
        (0..).map(UnitTypeId).take_while(|t| t.get().is_some())
    }

    fn every_structure() -> impl Iterator<Item = StructureTypeId> {
        (0..).map(StructureTypeId).take_while(|t| t.get().is_some())
    }

    /// A faction may borrow another's icons for the same role, so icons
    /// must differ within each faction, the shared types included.
    #[test]
    fn every_unit_type_has_its_own_icon() {
        let mut seen = HashMap::new();
        for t in every_unit() {
            let icon = unit_icon(t);
            assert_ne!(icon.mark, Mark::None, "{} has no marking", t.def().name);
            if let Some(other) = seen.insert((t.def().faction, icon), t) {
                panic!("{} and {} share an icon", t.def().name, other.def().name);
            }
        }
    }

    /// Within a faction, as for units.
    #[test]
    fn every_structure_type_has_its_own_icon() {
        let mut seen = HashMap::new();
        for t in every_structure() {
            if t.def().kind == StructureKind::Block {
                continue;
            }
            let icon = structure_icon(t);
            assert_ne!(icon.mark, Mark::None, "{} has no marking", t.def().name);
            if let Some(other) = seen.insert((t.def().faction, icon), t) {
                panic!("{} and {} share an icon", t.def().name, other.def().name);
            }
        }
    }

    #[test]
    fn shapes_follow_the_general_type() {
        for t in every_unit() {
            let shape = unit_icon(t).shape;
            let air = matches!(
                shape,
                Shape::Air | Shape::Fighter | Shape::Bomber | Shape::Gunship
            );
            assert_eq!(air, t.def().layer == sim::Layer::Air, "{}", t.def().name);
            assert_eq!(shape == Shape::Commander, t.is_commander());
            assert_eq!(
                unit_icon(t).tier,
                if t.is_commander() { 0 } else { t.def().tier }
            );
        }
        for t in every_structure() {
            let shape = structure_icon(t).shape;
            assert_eq!(shape == Shape::Factory, t.def().kind.is_factory());
        }
    }

    /// Every icon's triangles face +Z and have area, and its layers lie
    /// in order: the outline under the fill under the markings.
    #[test]
    fn meshes_face_the_camera_in_layers() {
        let icons = every_unit()
            .map(unit_icon)
            .chain(every_structure().map(structure_icon));
        for icon in icons {
            let mesh = icon_mesh(icon);
            let Some(VertexAttributeValues::Float32x3(p)) =
                mesh.attribute(Mesh::ATTRIBUTE_POSITION)
            else {
                panic!("no positions");
            };
            let Some(VertexAttributeValues::Float32x4(c)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR)
            else {
                panic!("no colours");
            };
            assert_eq!(p.len() % 3, 0);
            for (tri, col) in p.chunks(3).zip(c.chunks(3)) {
                let [a, b, d] = [tri[0], tri[1], tri[2]].map(|v| Vec2::new(v[0], v[1]));
                assert!(
                    (b - a).perp_dot(d - a) > 1e-6,
                    "{icon:?}: flat or backwards"
                );
                let z = tri[0][2];
                assert!(tri.iter().all(|v| v[2] == z));
                let black = col[0][0] == 0.0;
                if z == FILL_Z {
                    assert!(!black, "{icon:?}: black fill");
                } else {
                    assert!(black, "{icon:?}: coloured outline or marking");
                }
                // Inside the icon's box, tier bars included.
                for v in tri {
                    assert!(
                        v[0].abs() <= 0.8 && (-1.2..=0.9).contains(&v[1]),
                        "{icon:?}: {v:?}"
                    );
                }
            }
        }
    }

    /// Each marking lies inside its shape's fill, clear of the outline.
    #[test]
    fn markings_stay_inside_the_shape() {
        let icons = every_unit()
            .map(unit_icon)
            .chain(every_structure().map(structure_icon));
        for icon in icons {
            let o = outline(icon.shape);
            let n = o.corners.len();
            let mut b = Builder::default();
            draw_mark(&mut b, icon.mark, o.mark_centre, o.mark_radius);
            for p in &b.positions {
                let p = Vec2::new(p[0], p[1]);
                for i in 0..n {
                    let (a, e) = (o.corners[i], o.corners[(i + 1) % n]);
                    let inward = (e - a).perp_dot(p - a) / (e - a).length();
                    assert!(inward >= 0.03, "{icon:?}: {p} too near the edge");
                }
            }
        }
    }

    #[test]
    fn growing_moves_each_edge_out_by_the_width() {
        let square = [
            Vec2::new(-1.0, -1.0),
            Vec2::new(1.0, -1.0),
            Vec2::new(1.0, 1.0),
            Vec2::new(-1.0, 1.0),
        ];
        let grown = grow(&square, 0.1);
        for (g, s) in grown.iter().zip(square) {
            assert!((*g - s * 1.1).length() < 1e-6);
        }
    }
}
