//! Debug overlays for navigation, toggled with F1 to F3 or `--overlay`:
//!
//! - F1, blocked cells: a texture over the terrain with one texel per
//!   10 m cell. Red for cells too steep to cross, purple for structures,
//!   and yellow, fading out, for open cells within one or two cells of a
//!   blocked one (the clearance that keeps larger units out).
//! - F2, sectors and portals: sector boundaries in white; portals for small
//!   units in cyan and for large units in orange.
//! - F3, flow fields: for the selected land units, the flow field of each
//!   sector their routes still have to cross, as arrows, and the route
//!   through the portals in green.
//!
//! The overlays only read the simulation. Flow fields are recomputed here
//! from the navigation grid, which gives the same result as the
//! simulation's cache because a field is a pure function of its key.

use std::collections::{BTreeMap, BTreeSet};

use bevy::asset::RenderAssetUsages;
use bevy::image::ImageSampler;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use sim::nav::{self, CELL_M, DIR_VECTORS, FlowField, FlowKey, FlowTarget};
use sim::units::{NO_GROUP, NO_ROUTE};
use sim::{Layer, NavGrid};

use crate::Game;
use crate::camera::RtsCamera;
use crate::select::Selection;
use crate::terrain::{STRIDE, terrain_mesh};

/// Height of overlay lines above the ground, in metres.
const LINE_LIFT_M: f32 = 3.0;
/// Spacing of points along lines that follow the ground, in metres.
const LINE_STEP_M: f32 = 20.0;

pub struct OverlayPlugin;

impl Plugin for OverlayPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<NavCache>()
            .add_systems(Startup, spawn_blocked_layer)
            .add_systems(
                Update,
                (
                    toggle_overlays,
                    refresh_nav_cache,
                    update_blocked_layer,
                    draw_sectors,
                    draw_flow,
                )
                    .chain()
                    .in_set(crate::link::UsesGame),
            );
    }
}

/// Which overlays are on.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Overlays {
    pub blocked: bool,
    pub sectors: bool,
    pub flow: bool,
}

impl Overlays {
    /// The names `--overlay` accepts, with their keys, for help and HUD.
    pub const KEYS: [(&'static str, &'static str, &'static str); 3] = [
        ("F1", "blocked", "blocked cells"),
        ("F2", "sectors", "sectors and portals"),
        ("F3", "flow", "flow field of selection"),
    ];

    /// Parses a comma-separated list such as `blocked,flow`, or `all`.
    pub fn parse(list: &str) -> Result<Self, String> {
        let mut o = Self::default();
        for name in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            match name {
                "blocked" => o.blocked = true,
                "sectors" => o.sectors = true,
                "flow" => o.flow = true,
                "all" => {
                    o = Self {
                        blocked: true,
                        sectors: true,
                        flow: true,
                    }
                }
                _ => return Err(format!("unknown overlay: {name}")),
            }
        }
        Ok(o)
    }

    pub fn as_array(&self) -> [bool; 3] {
        [self.blocked, self.sectors, self.flow]
    }
}

/// Derived navigation data the overlays draw, rebuilt when structures
/// change.
#[derive(Resource, Default)]
struct NavCache {
    /// Structures placed and removed when this was built.
    version: Option<(u64, u64)>,
    /// Portal segments for the smallest and the largest class.
    portals: [Vec<(sim::Vec2, sim::Vec2)>; 2],
    /// Flow fields drawn recently.
    fields: BTreeMap<FlowKey, FlowField>,
}

#[derive(Component)]
struct BlockedLayer {
    image: Handle<Image>,
    version: Option<(u64, u64)>,
}

fn toggle_overlays(keys: Res<ButtonInput<KeyCode>>, mut overlays: ResMut<Overlays>) {
    if keys.just_pressed(KeyCode::F1) {
        overlays.blocked ^= true;
    }
    if keys.just_pressed(KeyCode::F2) {
        overlays.sectors ^= true;
    }
    if keys.just_pressed(KeyCode::F3) {
        overlays.flow ^= true;
    }
}

fn nav_version(game: &Game) -> (u64, u64) {
    let s = game.sim.stats();
    (s.structures_placed, s.structures_removed)
}

fn refresh_nav_cache(game: Res<Game>, overlays: Res<Overlays>, mut cache: ResMut<NavCache>) {
    let version = Some(nav_version(&game));
    if cache.version == version || !(overlays.sectors || overlays.flow) {
        return;
    }
    let nav = game.sim.nav();
    cache.version = version;
    cache.portals = [
        nav.portal_segments(1),
        nav.portal_segments(nav::MAX_CLEARANCE),
    ];
    cache.fields.clear();
}

/// A copy of the terrain mesh, lifted slightly, textured with the blocked
/// cells.
fn spawn_blocked_layer(
    mut commands: Commands,
    game: Res<Game>,
    overlays: Res<Overlays>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
) {
    let nav = game.sim.nav();
    let mut image = Image::new_fill(
        Extent3d {
            width: nav.cols(),
            height: nav.rows(),
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        &[0, 0, 0, 0],
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    );
    image.sampler = ImageSampler::nearest();
    let image = images.add(image);
    let mesh = terrain_mesh(game.sim.heightmap(), STRIDE).translated_by(Vec3::Y * 1.5);
    commands.spawn((
        Mesh3d(meshes.add(mesh)),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::WHITE,
            base_color_texture: Some(image.clone()),
            alpha_mode: AlphaMode::Blend,
            unlit: true,
            depth_bias: 10.0,
            ..default()
        })),
        BlockedLayer {
            image,
            version: None,
        },
        if overlays.blocked {
            Visibility::Visible
        } else {
            Visibility::Hidden
        },
    ));
}

fn update_blocked_layer(
    game: Res<Game>,
    overlays: Res<Overlays>,
    mut images: ResMut<Assets<Image>>,
    mut layer: Single<(&mut BlockedLayer, &mut Visibility)>,
) {
    let (layer, visibility) = &mut *layer;
    **visibility = if overlays.blocked {
        Visibility::Visible
    } else {
        Visibility::Hidden
    };
    let version = Some(nav_version(&game));
    if !overlays.blocked || layer.version == version {
        return;
    }
    layer.version = version;
    let nav = game.sim.nav();
    let Some(mut image) = images.get_mut(&layer.image) else {
        return;
    };
    let Some(data) = image.data.as_mut() else {
        return;
    };
    for (cell, px) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        *px = blocked_colour(nav, cell as u32);
    }
}

/// The overlay colour of one cell, as sRGB with alpha.
fn blocked_colour(nav: &NavGrid, cell: u32) -> [u8; 4] {
    let flags = nav.flags(cell);
    if flags & nav::cell_flags::STRUCTURE != 0 {
        [190, 60, 255, 170]
    } else if flags & nav::cell_flags::TERRAIN != 0 {
        [235, 30, 30, 150]
    } else {
        match nav.clearance(cell) {
            1 => [255, 220, 40, 90],
            2 => [255, 220, 40, 40],
            _ => [0, 0, 0, 0],
        }
    }
}

/// A ground point in Bevy's frame, lifted by `lift`.
fn ground(game: &Game, p: sim::Vec2, lift: f32) -> Vec3 {
    Vec3::new(p.x, game.sim.heightmap().sample(p) + lift, -p.y)
}

/// Points every [`LINE_STEP_M`] from `a` to `b`, on the ground.
fn ground_line(game: &Game, a: sim::Vec2, b: sim::Vec2, lift: f32) -> impl Iterator<Item = Vec3> {
    let n = ((b - a).length() / LINE_STEP_M).ceil().max(1.0) as u32;
    (0..=n).map(move |k| ground(game, a + (b - a) * (k as f32 / n as f32), lift))
}

fn draw_sectors(
    game: Res<Game>,
    overlays: Res<Overlays>,
    cache: Res<NavCache>,
    mut gizmos: Gizmos<crate::link::HeldGizmos>,
) {
    if !overlays.sectors {
        return;
    }
    let nav = game.sim.nav();
    let extent = game.sim.heightmap().extent();
    let side = nav::SECTOR as f32 * CELL_M;
    let white = Color::srgba(1.0, 1.0, 1.0, 0.55);
    for k in 1..nav.sector_cols() {
        let x = k as f32 * side;
        let (a, b) = (sim::Vec2::new(x, 0.0), sim::Vec2::new(x, extent.y));
        gizmos.linestrip(ground_line(&game, a, b, LINE_LIFT_M), white);
    }
    for k in 1..nav.sector_rows() {
        let y = k as f32 * side;
        let (a, b) = (sim::Vec2::new(0.0, y), sim::Vec2::new(extent.x, y));
        gizmos.linestrip(ground_line(&game, a, b, LINE_LIFT_M), white);
    }
    let colours = [Color::srgb(0.2, 1.0, 1.0), Color::srgb(1.0, 0.6, 0.1)];
    for (segments, (colour, lift)) in cache
        .portals
        .iter()
        .zip(colours.into_iter().zip([4.0, 8.0]))
    {
        for &(a, b) in segments {
            gizmos.linestrip(ground_line(&game, a, b, LINE_LIFT_M + lift), colour);
            // Ticks at the ends, so neighbouring portals read apart.
            for p in [a, b] {
                let g = ground(&game, p, 0.0);
                gizmos.line(g, g + Vec3::Y * (LINE_LIFT_M + lift + 10.0), colour);
            }
        }
    }
}

fn draw_flow(
    game: Res<Game>,
    overlays: Res<Overlays>,
    selection: Res<Selection>,
    rts: Res<RtsCamera>,
    mut cache: ResMut<NavCache>,
    mut gizmos: Gizmos<crate::link::HeldGizmos>,
) {
    if !overlays.flow || selection.ids.is_empty() {
        return;
    }
    let sim = &game.sim;
    let nav = sim.nav();
    let units = sim.units();
    // The first step each selected route is still on: (group, route) to
    // the lowest step of any selected member.
    let mut routes: BTreeMap<(u32, u16), u16> = BTreeMap::new();
    for i in 0..units.len() {
        let m = units.move_states()[i];
        if m.group == NO_GROUP
            || m.route == NO_ROUTE
            || units.types()[i].def().layer != Layer::Land
            || !selection.ids.contains(&units.ids()[i].0)
        {
            continue;
        }
        let step = routes.entry((m.group, m.route)).or_insert(m.step);
        *step = (*step).min(m.step);
    }
    let mut keys = BTreeSet::new();
    let path_colour = Color::srgb(0.3, 1.0, 0.3);
    for (&(group, route), &step) in &routes {
        let Some(route) = sim
            .groups()
            .get(group)
            .and_then(|g| g.routes.get(usize::from(route)))
        else {
            continue;
        };
        let Some(path) = &route.path else {
            continue;
        };
        let steps = &path.steps[usize::from(step).min(path.steps.len())..];
        let mut points: Vec<sim::Vec2> = steps
            .iter()
            .map(|s| nav.target_point(s.sector, s.target))
            .collect();
        points.push(path.goal);
        for w in points.windows(2) {
            gizmos.linestrip(ground_line(&game, w[0], w[1], 12.0), path_colour);
        }
        for k in usize::from(step).min(path.steps.len())..path.steps.len() {
            keys.insert(nav.step_key(&path.steps, k, route.class));
        }
    }
    // Thin out the arrows when zoomed out, so they stay readable.
    let stride: u32 = match rts.dist {
        d if d < 2_500.0 => 1,
        d if d < 6_000.0 => 2,
        _ => 4,
    };
    let half = 0.4 * CELL_M * stride as f32;
    let arrow = Color::srgb(1.0, 1.0, 1.0);
    let arrived = Color::srgb(1.0, 0.9, 0.2);
    for key in keys {
        let field = cache
            .fields
            .entry(key)
            .or_insert_with(|| nav.flow_field(key));
        let span = |x0: u32, w: u32| (x0..x0 + w).filter(move |x| x % stride == 0);
        for y in span(field.y0, field.h) {
            for x in span(field.x0, field.w) {
                let d = field.dir_at(x, y);
                let c = sim::Vec2::new(x as f32 + 0.5, y as f32 + 0.5) * CELL_M;
                if usize::from(d) < DIR_VECTORS.len() {
                    let v = DIR_VECTORS[usize::from(d)] * half;
                    let (a, b) = (ground(&game, c - v, 2.0), ground(&game, c + v, 2.0));
                    gizmos.arrow(a, b, arrow).with_tip_length(half * 0.7);
                } else if d == nav::dir::ARRIVED {
                    let g = ground(&game, c, 2.0);
                    gizmos.line(g, g + Vec3::Y * 15.0, arrived);
                }
            }
        }
        if let FlowTarget::Span { .. } = key.target {
            let g = ground(&game, nav.target_point(key.sector, key.target), 2.0);
            gizmos.line(g, g + Vec3::Y * 25.0, arrived);
        }
    }
    // Keep the cache to what was drawn recently.
    if cache.fields.len() > 512 {
        cache.fields.clear();
    }
}
