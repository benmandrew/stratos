//! Intel in the viewer: whose eyes the view uses, fog of war, radar blips
//! and radar range rings.
//!
//! The [`Viewpoint`] is a player, or no one for an all-seeing spectator.
//! With `--play` it is blue, fixed. In the spectator demo V cycles it:
//! all-seeing, blue, red. Through a player's eyes the view shows enemies
//! only in vision, enemy structures out of vision as faded ghosts, and
//! enemies on radar only as amber blips that carry no type or owner.
//!
//! The fog is a layer over the terrain, clear in vision, a light tint
//! where only radar reaches, and dark elsewhere. Its mask has one texel
//! per visibility cell, blurred on the CPU, and its shader smooths it
//! further, so the 40 m steps between cells show as round, soft edges
//! (see `intel/fog.wesl`). F5 switches it to a coverage map, which
//! colours vision green and radar blue. Selected radar structures show
//! their radar range as a ring, and their vision range as a fainter one.

use std::f32::consts::FRAC_PI_2;

use bevy::asset::{RenderAssetUsages, embedded_asset};
use bevy::image::ImageSampler;
use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, Extent3d, ShaderType, TextureDimension, TextureFormat,
};
use bevy::shader::ShaderRef;
use sim::IntelMap;
use sim::intel::flags;
use sim::{INTEL_CELL_M, INTEL_PERIOD, Sim, StructureKind};

use crate::Game;
use crate::camera::{RtsCamera, metres_per_px};
use crate::lighting::{EnvMaps, EnvParams};
use crate::select::Selection;
use crate::terrain::{STRIDE, terrain_mesh};
use crate::ui::Control;
use crate::view::{ICON_PX, PLAYER_COLOURS};

/// Colour of radar blips.
pub const BLIP_COLOUR: Color = Color::srgb(1.0, 0.75, 0.2);

pub struct IntelPlugin;

impl Plugin for IntelPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "intel/fog.wesl");
        app.add_plugins(MaterialPlugin::<FogMaterial>::default())
            .add_systems(Startup, spawn_fog_layer)
            .add_systems(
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

pub type FogMaterial = ExtendedMaterial<StandardMaterial, FogExt>;

/// The fog shader's parameters; `intel/fog.wesl` documents each field.
#[derive(Clone, Copy, Debug, Default, ShaderType)]
pub struct FogParams {
    pub vision: Vec4,
    pub radar: Vec4,
    pub dark: Vec4,
    pub grid: Vec4,
    pub edge: Vec4,
}

#[derive(Asset, AsBindGroup, TypePath, Debug, Clone)]
pub struct FogExt {
    #[uniform(100)]
    pub params: FogParams,
    #[texture(101)]
    #[sampler(102)]
    pub mask: Handle<Image>,
    /// The light every lit shader shares: see [`crate::lighting`].
    #[uniform(105)]
    pub env: EnvParams,
    #[texture(106)]
    #[sampler(107)]
    pub bake: Handle<Image>,
    #[texture(108)]
    #[sampler(109)]
    pub noise: Handle<Image>,
    #[texture(110, dimension = "cube")]
    #[sampler(111)]
    pub sky: Handle<Image>,
}

impl MaterialExtension for FogExt {
    fn fragment_shader() -> ShaderRef {
        "embedded://client/intel/fog.wesl".into()
    }
}

/// The smoothed mask turns from fog to clear between these values. The
/// middle, 0.5, keeps a straight edge on the cell boundary.
const FOG_EDGE: (f32, f32) = (0.3, 0.7);

#[derive(Component)]
struct FogLayer {
    image: Handle<Image>,
    material: Handle<FogMaterial>,
    /// What the mask shows: viewpoint and rebuild.
    drawn: Option<(u8, u32)>,
    /// Whether the material's colours are the coverage map's.
    coverage: Option<bool>,
    /// Buffers for [`fill_mask`].
    scratch: Vec<u32>,
}

/// A copy of the terrain mesh, lifted slightly, textured with the
/// viewpoint's grid.
fn spawn_fog_layer(
    mut commands: Commands,
    game: Res<Game>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<FogMaterial>>,
    mut images: ResMut<Assets<Image>>,
    mut warm: ResMut<crate::warm_up::WarmUp>,
    env: Res<EnvMaps>,
) {
    let intel = game.sim.intel();
    let mut image = Image::new_fill(
        Extent3d {
            width: intel.cols(),
            height: intel.rows(),
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        &[0, 0],
        TextureFormat::Rg8Unorm,
        RenderAssetUsages::default(),
    );
    // The shader's B-spline is built from bilinear taps.
    image.sampler = ImageSampler::linear();
    let image = images.add(image);
    // The grid may reach past the map's far edges.
    let extent = game.sim.heightmap().extent();
    let cols = intel.cols() as f32;
    let rows = intel.rows() as f32;
    let (vision, radar, dark) = fog_colours(false);
    let material = materials.add(FogMaterial {
        base: StandardMaterial {
            base_color: Color::WHITE,
            alpha_mode: AlphaMode::Blend,
            unlit: true,
            depth_bias: 5.0,
            ..default()
        },
        extension: FogExt {
            params: FogParams {
                vision,
                radar,
                dark,
                grid: Vec4::new(
                    extent.x / (cols * INTEL_CELL_M),
                    extent.y / (rows * INTEL_CELL_M),
                    cols,
                    rows,
                ),
                edge: Vec4::new(FOG_EDGE.0, FOG_EDGE.1, 0.0, 0.0),
            },
            mask: image.clone(),
            env: env.params,
            bake: env.bake.clone(),
            noise: env.noise.clone(),
            sky: env.sky.clone(),
        },
    });
    let mesh = meshes.add(terrain_mesh(game.sim.heightmap(), STRIDE).translated_by(Vec3::Y * 1.0));
    warm.add(&mesh, material.clone());
    commands.spawn((
        Mesh3d(mesh),
        MeshMaterial3d(material.clone()),
        FogLayer {
            image,
            material,
            drawn: None,
            coverage: Some(false),
            scratch: Vec::new(),
        },
        Visibility::Hidden,
    ));
}

/// Premultiplied linear colours in vision, on radar only, and with
/// neither, for the fog or the coverage map.
fn fog_colours(coverage: bool) -> (Vec4, Vec4, Vec4) {
    let c = |r: u8, g: u8, b: u8, a: u8| {
        let l = Color::srgba_u8(r, g, b, a).to_linear();
        Vec4::new(
            l.red * l.alpha,
            l.green * l.alpha,
            l.blue * l.alpha,
            l.alpha,
        )
    };
    if coverage {
        (c(70, 255, 120, 60), c(70, 140, 255, 110), c(4, 5, 9, 190))
    } else {
        (c(0, 0, 0, 0), c(25, 75, 200, 125), c(0, 0, 0, 215))
    }
}

/// Binomial weights of the mask's blur along each axis, summing to 16.
const BLUR: [u32; 5] = [1, 4, 6, 4, 1];

/// Fills `out`, two bytes per cell, with the grid's vision and radar
/// masks, each blurred by a 5 × 5 binomial kernel. Both masks are summed
/// at once, vision in the low 16 bits of a word and radar in the high,
/// since neither sum exceeds 256. `scratch` keeps its buffers between
/// calls.
fn fill_mask(grid: IntelMap, out: &mut [u8], scratch: &mut Vec<u32>) {
    let (cols, rows) = (grid.cols(), grid.rows());
    fill_mask_from(cols, rows, |x, y| grid.at(x, y), out, scratch);
}

/// [`fill_mask`] for a `cols` × `rows` grid whose flags `at` gives.
fn fill_mask_from(
    cols: u32,
    rows: u32,
    at: impl Fn(u32, u32) -> u8,
    out: &mut [u8],
    scratch: &mut Vec<u32>,
) {
    let (cols, rows) = (cols as usize, rows as usize);
    let n = cols * rows;
    if n == 0 || cols < BLUR.len() {
        out.fill(0);
        return;
    }
    scratch.clear();
    scratch.resize(2 * n, 0);
    let (cells, across) = scratch.split_at_mut(n);
    for (y, row) in cells.chunks_exact_mut(cols).enumerate() {
        for (x, c) in row.iter_mut().enumerate() {
            let f = at(x as u32, y as u32);
            *c = u32::from(f & flags::VISION != 0) | u32::from(f & flags::RADAR != 0) << 16;
        }
    }
    // Along each row; cells past the ends repeat the end cell.
    let r = BLUR.len() / 2;
    let edge = |row: &[u32], x: usize| -> u32 {
        (0..BLUR.len())
            .map(|k| BLUR[k] * row[(x + k).saturating_sub(r).min(cols - 1)])
            .sum()
    };
    for (src, dst) in cells.chunks_exact(cols).zip(across.chunks_exact_mut(cols)) {
        for x in (0..r).chain(cols - r..cols) {
            dst[x] = edge(src, x);
        }
        for (d, w) in dst[r..cols - r].iter_mut().zip(src.windows(BLUR.len())) {
            *d = w[0] + 4 * w[1] + 6 * w[2] + 4 * w[3] + w[4];
        }
    }
    // Down each column, likewise, and scaled from 0..=256 to 0..=255.
    let scale = |s: u32| ((s * 255 + 128) >> 8) as u8;
    for (y, texels) in out.chunks_exact_mut(2 * cols).enumerate() {
        let row = |k: usize| {
            let yy = (y + k).saturating_sub(r).min(rows - 1);
            &across[yy * cols..(yy + 1) * cols]
        };
        let (a, b, c, d, e) = (row(0), row(1), row(2), row(3), row(4));
        for (x, t) in texels.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let s = a[x] + 4 * b[x] + 6 * c[x] + 4 * d[x] + e[x];
            t[0] = scale(s & 0xffff);
            t[1] = scale(s >> 16);
        }
    }
}

/// Redraws the fog's mask after each rebuild of the viewpoint's grid, or
/// when the viewpoint changes, and its colours when the mode changes.
/// Hidden for the all-seeing view.
fn update_fog_layer(
    game: Res<Game>,
    viewpoint: Res<Viewpoint>,
    coverage: Res<Coverage>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<FogMaterial>>,
    mut layer: Single<(&mut FogLayer, &mut Visibility)>,
) {
    let (layer, visibility) = &mut *layer;
    let Some(me) = viewpoint.0 else {
        **visibility = Visibility::Hidden;
        return;
    };
    **visibility = Visibility::Visible;
    if layer.coverage != Some(coverage.0)
        && let Some(mut m) = materials.get_mut(&layer.material)
    {
        layer.coverage = Some(coverage.0);
        let (vision, radar, dark) = fog_colours(coverage.0);
        let p = &mut m.extension.params;
        (p.vision, p.radar, p.dark) = (vision, radar, dark);
    }
    // The grid in use was rebuilt on the last tick that is a multiple of
    // the period.
    let rebuild = game.sim.current_tick().saturating_sub(1) / INTEL_PERIOD;
    let key = Some((me, rebuild));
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
    fill_mask(game.sim.view_for(me).intel(), data, &mut layer.scratch);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Vision west of column 10, radar everywhere.
    fn half(x: u32, _: u32) -> u8 {
        flags::RADAR | if x < 10 { flags::VISION } else { 0 }
    }

    #[test]
    fn the_mask_blurs_across_an_edge() {
        let (cols, rows) = (20, 12);
        let mut out = vec![0u8; 2 * cols * rows];
        fill_mask_from(cols as u32, rows as u32, half, &mut out, &mut Vec::new());
        for y in 0..rows {
            let vision: Vec<u8> = (0..cols).map(|x| out[2 * (y * cols + x)]).collect();
            assert_eq!(vision[..8], [255; 8], "full well inside vision");
            assert_eq!(vision[12..], [0; 8], "none well outside");
            assert!(vision.windows(2).all(|w| w[0] >= w[1]), "{vision:?}");
            // Symmetric about the edge, which stays on the cell boundary.
            assert_eq!(u32::from(vision[9]) + u32::from(vision[10]), 255);
            assert!((0..cols).all(|x| out[2 * (y * cols + x) + 1] == 255));
        }
    }

    #[test]
    fn a_tiny_grid_is_empty() {
        let mut out = vec![9u8; 2 * 3 * 3];
        fill_mask_from(3, 3, half, &mut out, &mut Vec::new());
        assert!(out.iter().all(|&b| b == 0));
    }
}
