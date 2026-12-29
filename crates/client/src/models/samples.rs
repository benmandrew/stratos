//! Sample models for the look of the three factions, for
//! `--gallery factions` and `--export-samples`. Bastion's and
//! Lattice's are types of the simulation; Brood's are not yet.

use std::fmt::Write as _;
use std::path::Path;

use bevy::mesh::{Indices, VertexAttributeValues};
use bevy::prelude::*;
use sim::{StructureTypeId, UnitTypeId};

use super::mesh::{ATTRIBUTE_RIG, MeshBuilder};
use super::{Model, brood, far_parts, structures, texture, units};

/// A model, and how it moves in the gallery.
pub struct Sample {
    pub faction: &'static str,
    pub name: &'static str,
    /// Footprint radius in metres.
    pub radius: f32,
    /// Metres per second.
    pub speed: f32,
    pub model: Model,
}

/// Every sample, in the order the gallery shows them.
pub fn samples() -> Vec<Sample> {
    let unit = |faction, t: UnitTypeId| {
        let def = t.def();
        Sample {
            faction,
            name: def.name,
            radius: def.radius,
            speed: def.max_speed,
            model: units::unit_model(t),
        }
    };
    let new = |faction, name, radius, speed, model: fn(f32) -> Model| Sample {
        faction,
        name,
        radius,
        speed,
        model: model(radius),
    };
    let works = StructureTypeId::LATTICE_LAND_FACTORY_T1;
    let lattice_factory = Sample {
        faction: "Lattice",
        name: works.def().name,
        radius: works.def().size_m() * 0.5,
        speed: 0.0,
        model: structures::structure_model(works),
    };
    vec![
        unit("Bastion", UnitTypeId::LIGHT_TANK),
        new("Brood", "Raider", 4.0, 16.0, brood::raider),
        unit("Lattice", UnitTypeId::LATTICE_LINE_TANK),
        unit("Bastion", UnitTypeId::SIEGE_WALKER),
        new("Brood", "Colossus", 18.0, 6.0, brood::colossus),
        unit("Lattice", UnitTypeId::LATTICE_RAILWAY_GUN),
        new("Brood", "Nest", 24.0, 0.0, brood::nest),
        lattice_factory,
    ]
}

fn floats<const N: usize>(out: &mut String, key: &str, rows: &[[f32; N]]) {
    let _ = write!(out, "\"{key}\":[");
    for (k, v) in rows.iter().flatten().enumerate() {
        // Four decimals: a tenth of a millimetre.
        let v = (v * 1e4).round() / 1e4;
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

/// Writes `samples.json`, with every sample's meshes and rig, and the
/// atlas's base levels as raw RGBA, `albedo.rgba` and `normal.rgba`, to
/// `dir`, for viewers outside the client.
pub fn export(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut rows = Vec::new();
    for s in samples() {
        let rig = s.model.body.rig.clone();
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
        let pivot = s.model.turret.as_ref().map(|t| t.pivot);
        let whole = s.model.merged();
        let far = mesh_json(whole.low_detail(far_parts(whole.vertex_count())));
        let turret = s.model.turret.map(|t| mesh_json(t.mesh));
        rows.push(format!(
            "{{\"faction\":\"{}\",\"name\":\"{}\",\"radius\":{},\"speed\":{},\"half\":{},\"gait\":{gait},\"joints\":[{}],\"pivot\":{},\"body\":{},\"turret\":{},\"far\":{far}}}",
            s.faction,
            s.name,
            s.radius,
            s.speed,
            rig.half,
            joints.join(","),
            pivot.map_or("null".into(), |p| format!("[{},{},{}]", p.x, p.y, p.z)),
            mesh_json(s.model.body),
            turret.unwrap_or("null".into()),
        ));
    }
    std::fs::write(
        dir.join("samples.json"),
        format!("[\n{}\n]\n", rows.join(",\n")),
    )?;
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
