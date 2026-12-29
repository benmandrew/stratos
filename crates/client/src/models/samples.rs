//! Sample models for the look of the three factions, for
//! the `gallery-factions` scene, and every type's model written out for viewers
//! outside the game, for `dev export-samples`.

use std::fmt::Write as _;
use std::path::Path;

use bevy::mesh::{Indices, VertexAttributeValues};
use bevy::prelude::*;
use sim::{
    EXPERIMENTAL_TIER, Faction, Layer, STRUCTURE_TYPES, StructureKind, StructureTypeId, UNIT_TYPES,
    UnitTypeId,
};

use super::lattice::track::{self, TrackLook};
use super::mesh::{ATTRIBUTE_RIG, MeshBuilder};
use super::{Model, far_parts, structures, texture, units};

/// A model, and how it moves in the gallery.
pub struct Sample {
    #[cfg(test)]
    pub name: &'static str,
    /// Footprint radius in metres.
    pub radius: f32,
    /// Metres per second.
    pub speed: f32,
    pub model: Model,
}

/// Every sample, in the order the gallery shows them.
pub fn samples() -> Vec<Sample> {
    let unit = |t: UnitTypeId| {
        let def = t.def();
        Sample {
            #[cfg(test)]
            name: def.name,
            radius: def.radius,
            speed: def.max_speed,
            model: units::unit_model(t),
        }
    };
    let structure = |t: StructureTypeId| {
        let def = t.def();
        Sample {
            #[cfg(test)]
            name: def.name,
            radius: def.size_m() * 0.5,
            speed: 0.0,
            model: structures::structure_model(t),
        }
    };
    vec![
        unit(UnitTypeId::LIGHT_TANK),
        unit(UnitTypeId::RAIDER),
        unit(UnitTypeId::LATTICE_LINE_TANK),
        unit(UnitTypeId::SIEGE_WALKER),
        unit(UnitTypeId::COLOSSUS),
        unit(UnitTypeId::LATTICE_RAILWAY_GUN),
        structure(StructureTypeId::NEST),
        structure(StructureTypeId::LATTICE_LAND_FACTORY_T1),
    ]
}

fn floats<const N: usize>(out: &mut String, key: &str, rows: &[[f32; N]]) {
    let _ = write!(out, "\"{key}\":[");
    for (k, v) in rows.iter().flatten().enumerate() {
        // Three decimals: a millimetre.
        let v = (v * 1e3).round() / 1e3;
        let _ = write!(out, "{}{v}", if k > 0 { "," } else { "" });
    }
    out.push_str("],");
}

fn mesh_json(b: MeshBuilder) -> String {
    let mesh = b.build();
    let mut out = String::from("{");
    for (key, attribute) in [
        ("position", Mesh::ATTRIBUTE_POSITION),
        ("normal", Mesh::ATTRIBUTE_NORMAL),
        ("uv", Mesh::ATTRIBUTE_UV_0),
        ("layerGlow", Mesh::ATTRIBUTE_UV_1),
        ("tangent", Mesh::ATTRIBUTE_TANGENT),
        ("colour", Mesh::ATTRIBUTE_COLOR),
        ("rig", ATTRIBUTE_RIG),
    ] {
        match mesh.attribute(attribute) {
            Some(VertexAttributeValues::Float32x2(v)) => floats(&mut out, key, v),
            Some(VertexAttributeValues::Float32x3(v)) => floats(&mut out, key, v),
            Some(VertexAttributeValues::Float32x4(v)) => floats(&mut out, key, v),
            _ => unreachable!("the builder writes {key}"),
        }
    }
    let Some(Indices::U32(index)) = mesh.indices() else {
        unreachable!("the builder writes 32-bit indices")
    };
    let index: Vec<String> = index.iter().map(u32::to_string).collect();
    let _ = write!(out, "\"index\":[{}]}}", index.join(","));
    out
}

/// A type's model as a row of its faction's file. `set` groups the types
/// that a viewer shows together.
fn row(set: &str, name: &str, tier: u8, radius: f32, speed: f32, model: Model) -> String {
    let rig = model.body.rig.clone();
    let gait = rig.gait.map_or("null".to_string(), |g| {
        format!(
            "{{\"stride\":{},\"duty\":{},\"lift\":{},\"bob\":{},\"dips\":{}}}",
            g.stride, g.duty, g.lift, g.bob, g.dips
        )
    });
    let joints: Vec<String> = rig
        .joints
        .iter()
        .flat_map(|j| [j.a, j.b, j.c])
        .flat_map(|v| v.to_array())
        .map(|v| v.to_string())
        .collect();
    let pivot = model.turret.as_ref().map(|t| t.pivot);
    let whole = model.merged();
    let far = mesh_json(whole.low_detail(far_parts(whole.vertex_count())));
    let turret = model.turret.map(|t| mesh_json(t.mesh));
    format!(
        "{{\"set\":\"{set}\",\"name\":\"{name}\",\"tier\":{tier},\"radius\":{radius},\"speed\":{speed},\"half\":{},\"gait\":{gait},\"joints\":[{}],\"pivot\":{},\"body\":{},\"turret\":{},\"far\":{far}}}",
        rig.half,
        joints.join(","),
        pivot.map_or("null".into(), |p| format!("[{},{},{}]", p.x, p.y, p.z)),
        mesh_json(model.body),
        turret.unwrap_or("null".into()),
    )
}

/// The rows of one faction, by set and then tier. A type that all factions
/// share is in Bastion's file alone.
fn rows(f: Faction) -> Vec<String> {
    let ours = |owner: Option<Faction>| owner.unwrap_or(Faction::Bastion) == f;
    let mut rows = Vec::new();
    for (k, def) in UNIT_TYPES.iter().enumerate() {
        if ours(def.faction) {
            let set = match (def.tier, def.layer) {
                (EXPERIMENTAL_TIER, _) => "tier4",
                (_, Layer::Air) => "air",
                (_, Layer::Land) => "land",
            };
            let model = units::unit_model(UnitTypeId(k as u8));
            let row = row(set, def.name, def.tier, def.radius, def.max_speed, model);
            rows.push((set, def.tier, row));
        }
    }
    for (k, def) in STRUCTURE_TYPES.iter().enumerate() {
        use StructureKind as K;
        if ours(def.faction) && def.kind != K::Block {
            let set = match def.kind {
                K::MassExtractor
                | K::EnergyGenerator
                | K::MassStorage
                | K::EnergyStorage
                | K::LandFactory
                | K::AirFactory
                | K::Nest => "base",
                _ => "works",
            };
            let model = structures::structure_model(StructureTypeId(k as u8));
            let site = def.kind == K::Assembly;
            let name = format!("{}{}", def.name, if site { " site" } else { "" });
            let row = row(set, &name, def.tier, def.size_m() * 0.5, 0.0, model);
            rows.push((set, def.tier, row));
        }
    }
    if f == Faction::Lattice {
        for (name, mesh) in [
            ("track", track::track(TrackLook::Linked, track::PIECE_M)),
            (
                "cut-off track",
                track::track(TrackLook::CutOff, track::PIECE_M),
            ),
            ("train engine", track::engine()),
            ("train wagon", track::wagon()),
        ] {
            let row = row("rail", name, 1, 5.0, 0.0, Model::body(mesh));
            rows.push(("rail", 1, row));
        }
    }
    // Stable, so types of one tier keep their table order.
    rows.sort_by_key(|&(set, tier, _)| (set, tier));
    rows.into_iter().map(|(_, _, row)| row).collect()
}

/// Writes a file for each faction, such as `brood.json`, with the meshes
/// and rig of its every type, Lattice's track and trains included, and the
/// atlas's base levels as raw RGBA, `albedo.rgba` and `normal.rgba`, to
/// `dir`, for viewers outside the client.
pub fn export(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    for f in Faction::ALL {
        std::fs::write(
            dir.join(f.name()).with_extension("json"),
            format!("[\n{}\n]\n", rows(f).join(",\n")),
        )?;
    }
    let (albedo, normal) = texture::base_levels();
    std::fs::write(dir.join("albedo.rgba"), albedo)?;
    std::fs::write(dir.join("normal.rgba"), normal)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::rig::{JOINTS, Motion, Part};

    #[test]
    fn samples_fit_their_footprints_and_budget() {
        for s in samples() {
            let (lo, hi) = s.model.bounds();
            let n = s.model.vertex_count();
            // Few experimentals and factories are on screen at once.
            let budget = if s.radius < 15.0 { 2_000 } else { 6_000 };
            assert!(n <= budget, "{}: {n} vertices", s.name);
            assert!(hi.x - lo.x <= 3.6 * s.radius, "{} is too long", s.name);
            assert!(hi.z - lo.z <= 2.6 * s.radius, "{} is too wide", s.name);
            assert!(lo.y > -0.3 * s.radius, "{} sinks to {}", s.name, lo.y);
            assert!(s.model.body.rig.joints.len() <= JOINTS, "{}", s.name);
        }
    }

    /// A leg too short for its stride would leave its foot behind.
    #[test]
    fn every_leg_reaches_its_foot() {
        let units = (0..sim::UNIT_TYPES.len()).map(|k| {
            let t = UnitTypeId(k as u8);
            (t.def().name, units::unit_model(t))
        });
        let mut legs = 0;
        for (name, model) in units.chain(samples().into_iter().map(|s| (s.name, s.model))) {
            let rig = model.body.rig;
            assert!(rig.joints.len() <= JOINTS, "{name}");
            if rig.gait.is_none() {
                continue;
            }
            // Walking on, walking back, and turning on the spot.
            for (left, right) in [(1.0, 1.0), (-1.0, -1.0), (-1.0, 1.0)] {
                for k in 0..40 {
                    let phase = k as f32 / 40.0;
                    let m = Motion { left, right, phase };
                    for (j, joint) in rig.joints.iter().enumerate() {
                        let foot = joint.c.truncate();
                        let shin = rig.pose(foot, j, Part::Shin, m);
                        let gap = shin.distance(rig.pose(foot, j, Part::Foot, m));
                        assert!(gap < 0.02, "{name}: leg {j} at {phase} misses by {gap} m");
                        legs += 1;
                    }
                }
            }
        }
        assert!(legs > 0);
    }
}
