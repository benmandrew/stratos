//! Selection and orders. Any player's units can be selected, for
//! inspection. A right-click orders the selected units, through the command
//! log, as their owners; the order takes effect on the next tick. On the
//! ground it is a move; on a unit, an attack on it by the selected units of
//! other players. Pressing Q first, or holding Ctrl, makes it an
//! attack-move.

use std::collections::{BTreeMap, HashSet};

use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use sim::{Command, CommandKind};

use crate::camera::{RtsCamera, ground_at};
use crate::view::{ICON_PX, PLAYER_COLOURS, drawn_position};
use crate::{Game, Options, to_world};

/// A press that moves less than this is a click, not a box, in pixels.
const DRAG_PX: f32 = 5.0;
/// A click selects the nearest unit within this distance, in pixels.
const CLICK_PX: f32 = 14.0;
/// Command sequence numbers for the viewer's own orders start here, so
/// they sort after the scripted players' orders in the same tick and win.
const USER_SEQ_BASE: u32 = 1 << 31;

pub struct SelectPlugin;

impl Plugin for SelectPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Selection>()
            .add_systems(Startup, (spawn_box, configure_gizmos))
            .add_systems(PostStartup, preselect)
            .add_systems(
                Update,
                (select_units, arm_attack_move, order_units, draw_selection),
            );
    }
}

/// Selected units, by simulation entity ID.
#[derive(Resource, Default)]
pub struct Selection {
    pub ids: HashSet<u64>,
    drag_start: Option<Vec2>,
    /// Orders issued so far, for sequence numbers and the HUD.
    pub orders: u32,
    /// Q was pressed: the next right-click is an attack-move.
    pub attack_move: bool,
}

#[derive(Component)]
struct SelectBox;

fn spawn_box(mut commands: Commands) {
    commands.spawn((
        SelectBox,
        Node {
            position_type: PositionType::Absolute,
            border: UiRect::all(px(1)),
            ..default()
        },
        BorderColor::all(Color::srgb(0.4, 1.0, 0.4)),
        BackgroundColor(Color::srgba(0.4, 1.0, 0.4, 0.08)),
        Visibility::Hidden,
    ));
}

fn configure_gizmos(mut store: ResMut<GizmoConfigStore>) {
    let (config, _) = store.config_mut::<DefaultGizmoConfigGroup>();
    // Draw selection rings over the terrain and units.
    config.depth_bias = -1.0;
    config.line.width = 1.5;
}

/// `--select`: selects every unit near the starting camera focus.
fn preselect(
    mut selection: ResMut<Selection>,
    options: Res<Options>,
    rts: Res<RtsCamera>,
    game: Res<Game>,
) {
    let Some(radius) = options.select_radius else {
        return;
    };
    let units = game.sim.units();
    for i in 0..units.len() {
        if (units.positions()[i].xy() - rts.focus).length() <= radius {
            selection.ids.insert(units.ids()[i].0);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn select_units(
    mut selection: ResMut<Selection>,
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    window: Single<&Window, With<PrimaryWindow>>,
    camera: Single<(&Camera, &GlobalTransform)>,
    game: Res<Game>,
    fixed: Res<Time<Fixed>>,
    mut select_box: Single<(&mut Node, &mut Visibility), With<SelectBox>>,
) {
    let cursor = window.cursor_position();
    if mouse.just_pressed(MouseButton::Left) {
        selection.drag_start = cursor;
    }
    let (Some(start), Some(end)) = (selection.drag_start, cursor) else {
        *select_box.1 = Visibility::Hidden;
        if !mouse.pressed(MouseButton::Left) {
            selection.drag_start = None;
        }
        return;
    };
    let lo = start.min(end);
    let hi = start.max(end);
    let dragging = start.distance(end) >= DRAG_PX;
    if mouse.pressed(MouseButton::Left) {
        let (node, vis) = &mut *select_box;
        node.left = px(lo.x);
        node.top = px(lo.y);
        node.width = px(hi.x - lo.x);
        node.height = px(hi.y - lo.y);
        **vis = if dragging {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
    }
    if !mouse.just_released(MouseButton::Left) {
        return;
    }
    selection.drag_start = None;
    *select_box.1 = Visibility::Hidden;

    let (cam, cam_transform) = *camera;
    let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    if !shift {
        selection.ids.clear();
    }
    let units = game.sim.units();
    let screen = |i: usize| {
        cam.world_to_viewport(cam_transform, drawn_position(&game, &fixed, i))
            .ok()
    };
    if dragging {
        for i in 0..units.len() {
            if screen(i).is_some_and(|s| s.cmpge(lo).all() && s.cmple(hi).all()) {
                selection.ids.insert(units.ids()[i].0);
            }
        }
    } else {
        let nearest = (0..units.len())
            .filter_map(|i| Some((i, screen(i)?.distance(end))))
            .filter(|&(_, d)| d <= CLICK_PX)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((i, _)) = nearest {
            selection.ids.insert(units.ids()[i].0);
        }
    }
}

/// Q arms an attack-move for the next right-click; Escape disarms it.
fn arm_attack_move(mut selection: ResMut<Selection>, keys: Res<ButtonInput<KeyCode>>) {
    if keys.just_pressed(KeyCode::KeyQ) && !selection.ids.is_empty() {
        selection.attack_move = true;
    }
    if keys.just_pressed(KeyCode::Escape) || selection.ids.is_empty() {
        selection.attack_move = false;
    }
}

/// Right-click: each owner of selected units gets one command for the next
/// tick. On a unit, the selected units of other players attack it; on the
/// ground, they all move there, or attack-move if armed with Q or with
/// Ctrl held.
#[allow(clippy::too_many_arguments)]
fn order_units(
    mut selection: ResMut<Selection>,
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    window: Single<&Window, With<PrimaryWindow>>,
    camera: Single<(&Camera, &Transform)>,
    global: Single<&GlobalTransform, With<Camera>>,
    fixed: Res<Time<Fixed>>,
    mut game: ResMut<Game>,
) {
    if !mouse.just_pressed(MouseButton::Right) || selection.ids.is_empty() {
        return;
    }
    let Some(cursor) = window.cursor_position() else {
        return;
    };
    let (cam, transform) = *camera;
    let units = game.sim.units();
    let on_unit = (0..units.len())
        .filter_map(|i| {
            let s = cam
                .world_to_viewport(*global, drawn_position(&game, &fixed, i))
                .ok()?;
            Some((i, s.distance(cursor)))
        })
        .filter(|&(_, d)| d <= CLICK_PX)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i);
    let ctrl = keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
    let attack_move = selection.attack_move || ctrl;
    let ground = ground_at(cam, transform, cursor, game.sim.heightmap());
    let mut by_owner: BTreeMap<u8, Vec<_>> = BTreeMap::new();
    for i in 0..units.len() {
        if selection.ids.contains(&units.ids()[i].0) {
            by_owner
                .entry(units.owners()[i])
                .or_default()
                .push(units.handle_at(i));
        }
    }
    let mut cmds = Vec::new();
    for (player, list) in by_owner {
        let kind = match (on_unit, ground) {
            (Some(j), _) if units.owners()[j] != player && !attack_move => CommandKind::Attack {
                units: list,
                target: units.handle_at(j),
            },
            (Some(j), _) if attack_move => CommandKind::AttackMove {
                units: list,
                target: units.positions()[j].xy(),
            },
            (_, Some(target)) if attack_move => CommandKind::AttackMove {
                units: list,
                target,
            },
            (_, Some(target)) => CommandKind::Move {
                units: list,
                target,
            },
            (Some(j), None) => CommandKind::Move {
                units: list,
                target: units.positions()[j].xy(),
            },
            (None, None) => continue,
        };
        cmds.push((player, kind));
    }
    selection.attack_move = false;
    let tick = game.sim.current_tick();
    for (player, kind) in cmds {
        let cmd = Command {
            tick,
            player,
            seq: USER_SEQ_BASE + selection.orders,
            kind,
        };
        selection.orders += 1;
        game.sim
            .insert_command(cmd)
            .expect("orders are for the next tick");
    }
}

/// A ring round each selected unit: on the ground when close, facing the
/// camera around the icon when zoomed out.
fn draw_selection(
    selection: Res<Selection>,
    game: Res<Game>,
    fixed: Res<Time<Fixed>>,
    rts: Res<RtsCamera>,
    camera: Single<(&Camera, &Transform)>,
    mut gizmos: Gizmos,
) {
    if selection.ids.is_empty() {
        return;
    }
    let units = game.sim.units();
    let strategic = rts.is_strategic();
    let (cam, camera) = *camera;
    let px_per_m = crate::camera::metres_per_px(cam);
    let ground = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    for i in 0..units.len() {
        if !selection.ids.contains(&units.ids()[i].0) {
            continue;
        }
        let p = drawn_position(&game, &fixed, i);
        let colour = PLAYER_COLOURS[usize::from(units.owners()[i])].mix(&Color::WHITE, 0.6);
        if strategic {
            let r = ICON_PX * 1.1 * px_per_m * camera.translation.distance(p);
            gizmos
                .circle(Isometry3d::new(p, camera.rotation), r, colour)
                .resolution(12);
        } else {
            gizmos
                .circle(Isometry3d::new(p + Vec3::Y, ground), 11.0, colour)
                .resolution(16);
            if let Some(t) = units.targets()[i] {
                let goal = to_world(t.extend(game.sim.heightmap().sample(t)));
                gizmos.line(p + Vec3::Y, goal + Vec3::Y, colour.with_alpha(0.3));
            }
        }
    }
}
