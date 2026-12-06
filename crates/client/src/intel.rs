//! Intel in the viewer: whose eyes the view uses, fog of war, radar blips
//! and radar range rings.
//!
//! The [`Viewpoint`] is a player, or no one for an all-seeing spectator.
//! With `--play` it is blue, fixed. In the spectator demo V cycles it:
//! all-seeing, blue, red. Through a player's eyes the view shows enemies
//! only in vision, enemy structures out of vision as faded ghosts, and
//! enemies on radar only as amber blips that carry no type or owner.
//!
//! The fog is a texture over the terrain with one texel per visibility
//! cell: clear in vision, a light tint where only radar reaches, dark
//! elsewhere. F5 switches it to a coverage map, which colours vision
//! green and radar blue. Selected radar structures show their radar range
//! as a ring, and their vision range as a fainter one.

use std::f32::consts::FRAC_PI_2;

use bevy::asset::RenderAssetUsages;
use bevy::image::ImageSampler;
use bevy::math::Affine2;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use sim::intel::flags;
use sim::{INTEL_CELL_M, INTEL_PERIOD, Sim, StructureKind};

use crate::Game;
use crate::camera::{RtsCamera, metres_per_px};
use crate::select::Selection;
use crate::terrain::{STRIDE, terrain_mesh};
use crate::ui::Control;
use crate::view::{ICON_PX, PLAYER_COLOURS};

/// Colour of radar blips.
pub const BLIP_COLOUR: Color = Color::srgb(1.0, 0.75, 0.2);

pub struct IntelPlugin;

impl Plugin for IntelPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn_fog_layer).add_systems(
            Update,
            (
                (cycle_viewpoint, toggle_coverage, update_fog_layer).chain(),
                draw_blips,
                draw_radar_rings,
            )
                .in_set(crate::link::UsesGame),
        );
    }
}

/// Whose intel the view shows: a player, or `None` for all-seeing.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Viewpoint(pub Option<u8>);

impl Viewpoint {
    pub fn label(self) -> String {
        match self.0 {
            None => "all-seeing".to_owned(),
            Some(p) => format!("player {} ({})", p + 1, crate::view::player_name(p)),
        }
    }

    /// Whether the viewpoint sees a point.
    pub fn sees(self, sim: &Sim, p: sim::Vec2) -> bool {
        self.0
            .is_none_or(|me| sim.intel().flags(me, p) & flags::VISION != 0)
    }

    /// Whether unit row `i` is drawn: always for its owner, and for
    /// others in vision.
    pub fn shows_unit(self, sim: &Sim, i: usize) -> bool {
        let u = sim.units();
        self.0
            .is_none_or(|me| u.owners()[i] == me || self.sees(sim, u.positions()[i].xy()))
    }

    /// Whether structure row `j` is drawn as it is now: its owner's, a
    /// debug block, or one any part of which is in vision.
    pub fn shows_structure(self, sim: &Sim, j: usize) -> bool {
        let s = sim.structures();
        self.0.is_none_or(|me| {
            s.owners()[j] == me
                || s.types()[j].def().kind == StructureKind::Block
                || sim.intel().footprint_flags(me, s.footprints()[j]) & flags::VISION != 0
        })
    }
}

/// Whether F5's coverage map replaces the fog.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Coverage(pub bool);

/// V cycles the viewpoint in the spectator demo.
fn cycle_viewpoint(
    keys: Res<ButtonInput<KeyCode>>,
    control: Res<Control>,
    mut viewpoint: ResMut<Viewpoint>,
) {
    if control.player.is_some() || !keys.just_pressed(KeyCode::KeyV) {
        return;
    }
    viewpoint.0 = match viewpoint.0 {
        None => Some(0),
        Some(p) if usize::from(p) + 1 < control.players => Some(p + 1),
        Some(_) => None,
    };
}

fn toggle_coverage(keys: Res<ButtonInput<KeyCode>>, mut coverage: ResMut<Coverage>) {
    if keys.just_pressed(KeyCode::F5) {
        coverage.0 ^= true;
    }
}

#[derive(Component)]
struct FogLayer {
    image: Handle<Image>,
    /// What the texture shows: viewpoint, coverage, and the rebuild.
    drawn: Option<(Option<u8>, bool, u32)>,
}

/// A copy of the terrain mesh, lifted slightly, textured with the
/// viewpoint's grid.
fn spawn_fog_layer(
    mut commands: Commands,
    game: Res<Game>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
) {
    let intel = game.sim.intel();
    let mut image = Image::new_fill(
        Extent3d {
            width: intel.cols(),
            height: intel.rows(),
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        &[0, 0, 0, 0],
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    );
    // Soft edges between cells.
    image.sampler = ImageSampler::linear();
    let image = images.add(image);
    // The grid may reach past the map's far edges.
    let extent = game.sim.heightmap().extent();
    let scale = Vec2::new(
        extent.x / (intel.cols() as f32 * INTEL_CELL_M),
        extent.y / (intel.rows() as f32 * INTEL_CELL_M),
    );
    let mesh = terrain_mesh(game.sim.heightmap(), STRIDE).translated_by(Vec3::Y * 1.0);
    commands.spawn((
        Mesh3d(meshes.add(mesh)),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::WHITE,
            base_color_texture: Some(image.clone()),
            alpha_mode: AlphaMode::Blend,
            unlit: true,
            depth_bias: 5.0,
            uv_transform: Affine2::from_scale(scale),
            ..default()
        })),
        FogLayer { image, drawn: None },
        Visibility::Hidden,
    ));
}

/// The texel for a cell's flags, as sRGB with alpha.
fn fog_colour(f: u8, coverage: bool) -> [u8; 4] {
    let vision = f & flags::VISION != 0;
    let radar = f & flags::RADAR != 0;
    match (coverage, vision, radar) {
        (false, true, _) => [0, 0, 0, 0],
        (false, false, true) => [25, 75, 200, 125],
        (false, false, false) => [0, 0, 0, 215],
        (true, true, _) => [70, 255, 120, 60],
        (true, false, true) => [70, 140, 255, 110],
        (true, false, false) => [4, 5, 9, 190],
    }
}

/// Redraws the fog after each rebuild of the viewpoint's grid, or when
/// the viewpoint or mode changes. Hidden for the all-seeing view.
fn update_fog_layer(
    game: Res<Game>,
    viewpoint: Res<Viewpoint>,
    coverage: Res<Coverage>,
    mut images: ResMut<Assets<Image>>,
    mut layer: Single<(&mut FogLayer, &mut Visibility)>,
) {
    let (layer, visibility) = &mut *layer;
    let Some(me) = viewpoint.0 else {
        **visibility = Visibility::Hidden;
        return;
    };
    **visibility = Visibility::Visible;
    // The grid in use was rebuilt on the last tick that is a multiple of
    // the period.
    let rebuild = game.sim.current_tick().saturating_sub(1) / INTEL_PERIOD;
    let key = Some((viewpoint.0, coverage.0, rebuild));
    if layer.drawn == key {
        return;
    }
    layer.drawn = key;
    let Some(mut image) = images.get_mut(&layer.image) else {
        return;
    };
    let Some(data) = image.data.as_mut() else {
        return;
    };
    let grid = game.sim.view_for(me).intel();
    let cols = grid.cols();
    for (k, px) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let k = k as u32;
        *px = fog_colour(grid.at(k % cols, k / cols), coverage.0);
    }
}

/// Each blip of the viewpoint as an amber ring with a dot, of constant
/// screen size, between its last two positions.
fn draw_blips(
    game: Res<Game>,
    viewpoint: Res<Viewpoint>,
    fixed: Res<Time<Fixed>>,
    camera: Single<(&Camera, &Transform)>,
    mut gizmos: Gizmos<crate::link::HeldGizmos>,
) {
    let Some(me) = viewpoint.0 else {
        return;
    };
    let f = fixed.overstep_fraction().clamp(0.0, 1.0);
    let (cam, camera) = *camera;
    let px_per_m = metres_per_px(cam);
    let map = game.sim.heightmap();
    for b in game.sim.view_for(me).blips() {
        let at = b.prev_pos + (b.pos - b.prev_pos) * f;
        let p = Vec3::new(at.x, map.sample(at) + 4.0, -at.y);
        let size = ICON_PX * 0.45 * px_per_m * camera.translation.distance(p);
        let iso = Isometry3d::new(p, camera.rotation);
        gizmos.circle(iso, size, BLIP_COLOUR).resolution(10);
        gizmos.circle(iso, size * 0.25, BLIP_COLOUR).resolution(6);
    }
}

/// Radar and vision range of each selected radar structure.
fn draw_radar_rings(
    game: Res<Game>,
    selection: Res<Selection>,
    rts: Res<RtsCamera>,
    mut gizmos: Gizmos<crate::link::HeldGizmos>,
) {
    if selection.structures.is_empty() {
        return;
    }
    let s = game.sim.structures();
    let map = game.sim.heightmap();
    let ground = Quat::from_rotation_x(FRAC_PI_2);
    // Finer circles when close.
    let resolution = if rts.is_strategic() { 96 } else { 192 };
    for j in selection.structure_rows(&game) {
        let t = s.types()[j].def();
        if t.radar <= 0.0 {
            continue;
        }
        let c = s.footprints()[j].centre();
        let at = Vec3::new(c.x, map.sample(c) + 6.0, -c.y);
        let colour = PLAYER_COLOURS[usize::from(s.owners()[j]).min(PLAYER_COLOURS.len() - 1)]
            .mix(&Color::WHITE, 0.5);
        let live = s.is_complete(j)
            && game
                .sim
                .economy()
                .player(s.owners()[j])
                .is_some_and(|e| e.upkeep_paid);
        let alpha = if live { 0.9 } else { 0.35 };
        gizmos
            .circle(
                Isometry3d::new(at, ground),
                t.radar,
                colour.with_alpha(alpha),
            )
            .resolution(resolution);
        gizmos
            .circle(
                Isometry3d::new(at, ground),
                t.vision,
                colour.with_alpha(0.4),
            )
            .resolution(48);
    }
}
