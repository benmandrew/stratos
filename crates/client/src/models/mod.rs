//! Unit and structure models, built in code from parametric parts and
//! textured from a generated atlas. See `docs/architecture.md`,
//! "Graphics".
//!
//! Models are in metres, in Bevy's frame: +Y up, the nose along +X. Land
//! units and structures stand on the origin; aircraft are centred on it.

pub mod bastion;
pub mod brood;
pub mod lattice;
pub mod material;
pub mod mesh;
pub mod rig;
pub mod samples;
pub mod structures;
pub mod texture;
pub mod units;

use std::sync::Arc;

use bevy::prelude::*;

use mesh::{MeshBuilder, Paint, z_to_y};
use rig::Rig;

use crate::lighting::occlusion;

/// A model: a body, and optionally a turret that turns about its pivot.
pub struct Model {
    pub body: MeshBuilder,
    pub turret: Option<Turret>,
}

/// A turret, built round its pivot with its guns along +X.
pub struct Turret {
    pub mesh: MeshBuilder,
    /// Where the pivot sits on the body.
    pub pivot: Vec3,
}

impl Model {
    pub fn body(body: MeshBuilder) -> Self {
        Self { body, turret: None }
    }

    pub fn with_turret(body: MeshBuilder, mesh: MeshBuilder, pivot: Vec3) -> Self {
        Self {
            body,
            turret: Some(Turret { mesh, pivot }),
        }
    }

    /// Vertices in the body and turret.
    #[cfg(test)]
    pub fn vertex_count(&self) -> usize {
        self.body.vertex_count() + self.turret.as_ref().map_or(0, |t| t.mesh.vertex_count())
    }

    /// Bounds of the whole model, turret at rest.
    #[cfg(test)]
    pub fn bounds(&self) -> (Vec3, Vec3) {
        let (mut lo, mut hi) = self.body.bounds();
        if let Some(t) = &self.turret {
            let (tl, th) = t.mesh.bounds();
            lo = lo.min(tl + t.pivot);
            hi = hi.max(th + t.pivot);
        }
        (lo, hi)
    }

    /// The model as one mesh, turret at rest, for wrecks and ghosts.
    pub fn merged(&self) -> MeshBuilder {
        let mut b = MeshBuilder::new();
        b.merge(&self.body, Transform::default());
        if let Some(t) = &self.turret {
            b.merge(&t.mesh, Transform::from_translation(t.pivot));
        }
        b
    }
}

/// Shorthand for a point.
pub fn v3(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}

/// Shorthand for a profile point.
pub fn v2(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y)
}

/// A flat plate whose outline `xz` (convex, in X and Z) lies at height
/// `y`, `thick` thick: wings, fins seen from above, decks.
pub fn plate(b: &mut MeshBuilder, xz: &[Vec2], y: f32, thick: f32, paint: Paint) {
    // `z_to_y` takes local Y to -Z.
    let profile: Vec<Vec2> = xz.iter().map(|p| v2(p.x, -p.y)).collect();
    b.prism(
        Transform::from_xyz(0.0, y, 0.0).with_rotation(z_to_y()),
        &mesh::Prism {
            profile: &profile,
            z0: -thick * 0.5,
            z1: thick * 0.5,
            taper: 1.0,
        },
        paint,
    );
}

/// A vertical plate whose outline `xy` (convex, in X and Y) is centred on
/// `z`, `thick` thick: fins, side armour, legs seen side-on.
pub fn fin(b: &mut MeshBuilder, xy: &[Vec2], z: f32, thick: f32, paint: Paint) {
    b.wedge(Transform::from_xyz(0.0, 0.0, z), xy, thick, paint);
}

/// A vertical cylinder of `radius` from `y0` to `y1` at (x, z).
#[allow(clippy::too_many_arguments)]
pub fn post(
    b: &mut MeshBuilder,
    x: f32,
    z: f32,
    y0: f32,
    y1: f32,
    radius: f32,
    taper: f32,
    sides: u32,
    paint: Paint,
) {
    b.cylinder(
        Transform::from_xyz(x, 0.0, z).with_rotation(z_to_y()),
        radius,
        y0,
        y1,
        taper,
        sides,
        paint,
    );
}

/// One model's meshes.
pub struct ModelMeshes {
    pub body: Handle<Mesh>,
    /// The turret mesh and its pivot on the body.
    pub turret: Option<(Handle<Mesh>, Vec3)>,
    /// Body and turret at rest, as one mesh, for wrecks and ghosts.
    pub whole: Handle<Mesh>,
    /// A low-detail `whole`, for distant units.
    pub far: Handle<Mesh>,
    /// How the body's tracks, wheels or legs move, if it has any.
    pub rig: Option<Arc<Rig>>,
}

/// Meshes for every unit and structure type, by type ID.
#[derive(Resource)]
pub struct ModelAssets {
    pub units: Vec<ModelMeshes>,
    pub structures: Vec<ModelMeshes>,
    /// The sample models of the three factions, as
    /// [`samples::samples`] lists them.
    pub samples: Vec<ModelMeshes>,
    pub rail: RailMeshes,
    /// A unit block hanging below the origin, from y = -1 to 0, for
    /// foundations under structures on slopes.
    pub foundation: Handle<Mesh>,
}

/// Lattice's track, one piece of each look, and its trains.
pub struct RailMeshes {
    pub linked: Handle<Mesh>,
    pub linked_far: Handle<Mesh>,
    pub linked_short: Handle<Mesh>,
    pub cut: Handle<Mesh>,
    pub cut_far: Handle<Mesh>,
    pub cut_short: Handle<Mesh>,
    pub engine: Handle<Mesh>,
    pub wagon: Handle<Mesh>,
}

impl RailMeshes {
    fn new(meshes: &mut Assets<Mesh>) -> Self {
        use lattice::track::{FAR_PARTS, PIECE_M, SHORT_M, TrackLook, engine, track, wagon};
        let mut add = |b: MeshBuilder| {
            let mut mesh = b.build();
            let baked = occlusion::occlusion(&mesh, true);
            occlusion::write(&mut mesh, &baked);
            meshes.add(mesh)
        };
        let far = |look| track(look, PIECE_M).low_detail(FAR_PARTS);
        Self {
            linked: add(track(TrackLook::Linked, PIECE_M)),
            linked_far: add(far(TrackLook::Linked)),
            linked_short: add(track(TrackLook::Linked, SHORT_M)),
            cut: add(track(TrackLook::CutOff, PIECE_M)),
            cut_far: add(far(TrackLook::CutOff)),
            cut_short: add(track(TrackLook::CutOff, SHORT_M)),
            engine: add(engine()),
            wagon: add(wagon()),
        }
    }
}

/// Parts kept in the low-detail mesh of a model of `vertices`: more for
/// the few large models that have the larger budget.
pub fn far_parts(vertices: usize) -> usize {
    if vertices > 2_000 { 18 } else { 12 }
}

/// Builds a model's meshes and bakes their occlusion. A `grounded` model
/// stands on the ground at y = 0.
fn add_model(meshes: &mut Assets<Mesh>, m: Model, grounded: bool) -> ModelMeshes {
    let rig = (!m.body.rig.joints.is_empty()).then(|| Arc::new(m.body.rig.clone()));
    let merged = m.merged();
    let mut far = merged.low_detail(far_parts(merged.vertex_count())).build();
    let baked = occlusion::occlusion(&far, grounded);
    occlusion::write(&mut far, &baked);
    let mut whole = merged.build();
    let baked = occlusion::occlusion(&whole, grounded);
    occlusion::write(&mut whole, &baked);
    // The whole is the body's vertices, then the turret's.
    let (on_body, on_turret) = baked.split_at(m.body.vertex_count().min(baked.len()));
    let mut body = m.body.build();
    occlusion::write(&mut body, on_body);
    let turret = m.turret.map(|t| {
        let mut mesh = t.mesh.build();
        occlusion::write(&mut mesh, on_turret);
        (meshes.add(mesh), t.pivot)
    });
    let (far, whole) = (meshes.add(far), meshes.add(whole));
    ModelMeshes {
        body: meshes.add(body),
        turret,
        whole,
        far,
        rig,
    }
}

/// Builds every model and the team materials at start-up.
pub struct ModelsPlugin;

impl Plugin for ModelsPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(material::TeamMaterialPlugin);
        let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
        let units = (0..sim::UNIT_TYPES.len())
            .map(|k| {
                let t = sim::UnitTypeId(k as u8);
                let grounded = t.def().layer == sim::Layer::Land;
                add_model(&mut meshes, units::unit_model(t), grounded)
            })
            .collect();
        let structures = (0..sim::STRUCTURE_TYPES.len())
            .map(|k| {
                add_model(
                    &mut meshes,
                    structures::structure_model(sim::StructureTypeId(k as u8)),
                    true,
                )
            })
            .collect();
        let samples = samples::samples()
            .into_iter()
            .map(|s| add_model(&mut meshes, s.model, true))
            .collect();
        let rail = RailMeshes::new(&mut meshes);
        let mut foundation = MeshBuilder::new();
        foundation.block(
            v3(-0.5, -1.0, -0.5),
            v3(0.5, 0.0, 0.5),
            Paint::DARK.scaled(0.1),
        );
        let foundation = meshes.add(foundation.build());
        app.insert_resource(ModelAssets {
            units,
            structures,
            samples,
            rail,
            foundation,
        });
    }
}
