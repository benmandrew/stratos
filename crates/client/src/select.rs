//! Selection and orders. In the spectator demo any player's units and
//! structures can be selected, and orders go through the command log as
//! their owners. In play only blue's can be selected. Orders take
//! effect on the next tick.
//!
//! A left-click selects the unit nearest the cursor, or else the
//! structure under it; a drag selects the units in the box, or else the
//! structures. Shift adds to the selection. Only what the viewpoint
//! shows can be picked.
//!
//! A right-click with units selected gives the order that fits what is
//! under the cursor: a wreck is reclaimed by the engineers; an unfinished
//! or damaged own structure is built or repaired by them; an enemy unit or
//! structure is attacked, and so is a remembered enemy structure (a
//! ghost) and, by the viewpoint's own units, a radar blip; an own unit or
//! structure is guarded; the ground is a move. Q (or Ctrl held) makes the
//! next order an attack-move, P a patrol, G a guard, R an area reclaim
//! round the point and T a patrol that reclaims on the way. Shift queues
//! engineer jobs, and waypoints for the other units.
//!
//! Transports: a right-click on an own transport with land units
//! selected loads them into it, or sends them to its ferry if it has a
//! ferry route. A right-click on the ground with loaded transports
//! selected unloads them there, and U arms an unload at the next point
//! for transports not loaded yet; a right-drag moves them instead. E arms a ferry route: the next
//! right-click sets the pick-up point and the one after the drop-off. Dragging with the
//! right button held sets the facing of the formation at the goal, and
//! shows it. Orders go on release. With only structures selected, a
//! right-click sets the factories' rally point.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use sim::{Command, CommandKind, Layer, Target, WaypointKind};

use crate::camera::{RtsCamera, ground_at};
use crate::feedback::OrderEvent;
use crate::frame::Frame;
use crate::intel::Viewpoint;
use crate::ui::{Control, Placing, UiInput, UiPointer};
use crate::view::{ICON_PX, player_colour};
use crate::{Game, Options, Select, to_world};

/// A press that moves less than this is a click, not a box, in pixels.
const DRAG_PX: f32 = 5.0;
/// A click selects the nearest unit within this distance, in pixels.
const CLICK_PX: f32 = 14.0;
/// A second click within this many seconds, and [`DRAG_PX`], is a
/// double-click.
const DOUBLE_CLICK_SECS: f64 = 0.35;
/// Command sequence numbers for the viewer's own orders start here, so
/// they sort after the scripted players' orders in the same tick and win.
const USER_SEQ_BASE: u32 = 1 << 31;
/// Radius of an area reclaim, in metres.
pub const AREA_RECLAIM_M: f32 = 120.0;

pub struct SelectPlugin;

impl Plugin for SelectPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Selection>()
            .add_systems(Startup, (spawn_box, configure_gizmos))
            .add_systems(PostStartup, preselect)
            .add_systems(
                Update,
                (
                    (
                        drop_hidden,
                        select_units,
                        arm_modes,
                        order_units,
                        draw_order_drag,
                        draw_selected_structures,
                    )
                        .after(UiInput)
                        .in_set(crate::link::UsesGame),
                    draw_selected_units,
                ),
            );
    }
}

/// What the next right-click does, armed by a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    AttackMove,
    Patrol,
    Guard,
    AreaReclaim,
    PatrolReclaim,
    /// Transports set their passengers down at the point.
    Unload,
    /// Transports ferry from one point to the next.
    Ferry,
}

/// Selected units and structures, by simulation entity ID.
#[derive(Resource, Default)]
pub struct Selection {
    pub ids: HashSet<u64>,
    pub structures: BTreeSet<u64>,
    drag_start: Option<Vec2>,
    /// Orders issued so far, for sequence numbers and the HUD.
    pub orders: u32,
    /// The armed order for the next right-click.
    pub mode: Option<Mode>,
    /// The pick-up point of a ferry route given so far, while E is armed.
    pub ferry_pickup: Option<sim::Vec2>,
    /// The last click that was not a drag: when, in seconds, and where.
    last_click: Option<(f64, Vec2)>,
    /// Where the right button went down for the order it will give on
    /// release, in window pixels.
    right_press: Option<Vec2>,
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty() && self.structures.is_empty()
    }

    pub fn clear(&mut self) {
        self.ids.clear();
        self.structures.clear();
    }

    /// Dense rows of the selected units, in row order.
    pub fn unit_rows(&self, game: &Game) -> Vec<usize> {
        let units = game.sim.units();
        (0..units.len())
            .filter(|&i| self.ids.contains(&units.ids()[i].0))
            .collect()
    }

    /// Dense rows of the selected structures, in row order.
    pub fn structure_rows(&self, game: &Game) -> Vec<usize> {
        let s = game.sim.structures();
        (0..s.len())
            .filter(|&j| self.structures.contains(&s.ids()[j].0))
            .collect()
    }
}

/// Inserts an order from the viewer for the next tick. A replay takes
/// none: its commands all come from the recording.
pub fn send(game: &mut Game, selection: &mut Selection, player: u8, kind: CommandKind) {
    if game.is_replay() {
        return;
    }
    let cmd = Command {
        tick: game.sim.current_tick(),
        player,
        seq: USER_SEQ_BASE + selection.orders,
        kind,
    };
    selection.orders += 1;
    game.sim
        .insert_command(cmd)
        .expect("orders are for the next tick");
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
    let (config, _) = store.config_mut::<crate::link::HeldGizmos>();
    config.depth_bias = -1.0;
    config.line.width = 1.5;
}

/// `--select`: selects every unit near the starting camera focus, blue's
/// engineers, blue's land factories, or blue's radar.
fn preselect(
    mut selection: ResMut<Selection>,
    options: Res<Options>,
    rts: Res<RtsCamera>,
    game: Res<Game>,
) {
    let units = game.sim.units();
    if let Some(Select::Within(radius)) = options.select {
        for i in 0..units.len() {
            if (units.positions()[i].xy() - rts.focus).length() <= radius {
                selection.ids.insert(units.ids()[i].0);
            }
        }
    }
    if options.select == Some(Select::Engineers) {
        for i in 0..units.len() {
            if units.owners()[i] == 0 && units.types()[i].def().is_engineer() {
                selection.ids.insert(units.ids()[i].0);
            }
        }
    }
    let s = game.sim.structures();
    for j in 0..s.len() {
        let kind = s.types()[j].def().kind;
        let pick = match options.select {
            Some(Select::Factories) => kind.makes(sim::Layer::Land),
            Some(Select::Radar) => kind == sim::StructureKind::Radar,
            _ => false,
        };
        if s.owners()[j] == 0 && pick {
            selection.structures.insert(s.ids()[j].0);
        }
    }
}

/// The structure under a viewport point: the one whose footprint holds the
/// ground point there, or else the one whose top is nearest on screen.
/// `allowed` filters structure rows.
fn structure_at(
    game: &Game,
    cam: &Camera,
    transform: &Transform,
    cursor: Vec2,
    allowed: impl Fn(usize) -> bool,
) -> Option<usize> {
    let s = game.sim.structures();
    let ground = ground_at(cam, transform, cursor, game.sim.heightmap());
    let global = GlobalTransform::from(*transform);
    let mut best: Option<(f32, usize)> = None;
    for j in 0..s.len() {
        if !allowed(j) || s.types()[j].def().kind == sim::StructureKind::Block {
            continue;
        }
        let d = if ground.is_some_and(|g| s.footprints()[j].distance(g) <= 0.0) {
            0.0
        } else {
            let Ok(at) = cam.world_to_viewport(&global, to_world(s.aim_point(j))) else {
                continue;
            };
            let d = at.distance(cursor);
            if d > CLICK_PX * 1.5 {
                continue;
            }
            d
        };
        if best.is_none_or(|b| d < b.0) {
            best = Some((d, j));
        }
    }
    best.map(|b| b.1)
}

#[allow(clippy::too_many_arguments)]
fn select_units(
    mut selection: ResMut<Selection>,
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    window: Single<&Window, With<PrimaryWindow>>,
    camera: Single<(&Camera, &Transform)>,
    global: Single<&GlobalTransform, With<Camera>>,
    game: Res<Game>,
    frame: Res<Frame>,
    fixed: Res<Time<Fixed>>,
    control: Res<Control>,
    viewpoint: Res<Viewpoint>,
    pointer: Res<UiPointer>,
    placing: Res<Placing>,
    time: Res<Time<Real>>,
    mut select_box: Single<(&mut Node, &mut Visibility), With<SelectBox>>,
) {
    let cursor = window.cursor_position();
    if mouse.just_pressed(MouseButton::Left) {
        let blocked = pointer.over || pointer.consumed || placing.stype.is_some();
        selection.drag_start = if blocked { None } else { cursor };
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

    let (cam, transform) = *camera;
    let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    if !shift {
        selection.clear();
    }
    let s = game.sim.structures();
    let mine = |owner: u8| control.player.is_none_or(|p| p == owner);
    // Units are picked where they are drawn, from the frame: between ticks
    // the game may already hold the next tick.
    let fu = &frame.units;
    let f = fixed.overstep_fraction().clamp(0.0, 1.0);
    let unit_ok = |i: usize| mine(fu.owners[i]) && fu.shown[i];
    let structure_ok = |j: usize| mine(s.owners()[j]) && viewpoint.shows_structure(&game.sim, j);
    let screen = |i: usize| cam.world_to_viewport(*global, fu.drawn(i, f)).ok();
    if dragging {
        let before = selection.ids.len();
        for (i, &id) in fu.ids.iter().enumerate() {
            if unit_ok(i) && screen(i).is_some_and(|p| p.cmpge(lo).all() && p.cmple(hi).all()) {
                selection.ids.insert(id);
            }
        }
        if selection.ids.len() == before {
            for j in 0..s.len() {
                let at = cam.world_to_viewport(*global, to_world(s.aim_point(j)));
                if structure_ok(j)
                    && s.types()[j].def().kind != sim::StructureKind::Block
                    && at.is_ok_and(|p| p.cmpge(lo).all() && p.cmple(hi).all())
                {
                    selection.structures.insert(s.ids()[j].0);
                }
            }
        }
    } else {
        let now = time.elapsed_secs_f64();
        let double = selection
            .last_click
            .is_some_and(|(t, at)| now - t <= DOUBLE_CLICK_SECS && at.distance(end) < DRAG_PX);
        // A third click starts over.
        selection.last_click = if double { None } else { Some((now, end)) };
        let every = double || crate::controls::ctrl_held(&keys);
        if let Some(i) = fu.nearest_on_screen(unit_ok, screen, end, CLICK_PX) {
            if every {
                let size = window.size();
                let on_screen = |p: Vec2| p.cmpge(Vec2::ZERO).all() && p.cmple(size).all();
                for k in 0..fu.len() {
                    if fu.types[k] == fu.types[i]
                        && fu.owners[k] == fu.owners[i]
                        && unit_ok(k)
                        && screen(k).is_some_and(on_screen)
                    {
                        selection.ids.insert(fu.ids[k]);
                    }
                }
            }
            selection.ids.insert(fu.ids[i]);
        } else if let Some(j) = structure_at(&game, cam, transform, end, structure_ok) {
            selection.structures.insert(s.ids()[j].0);
        }
    }
}

/// Q arms an attack-move for the next right-click, P a patrol, G a
/// guard, R an area reclaim, T a reclaiming patrol, U an unload and E a
/// ferry route; Escape disarms.
fn arm_modes(mut selection: ResMut<Selection>, keys: Res<ButtonInput<KeyCode>>) {
    if selection.ids.is_empty() || keys.just_pressed(KeyCode::Escape) {
        selection.mode = None;
        selection.ferry_pickup = None;
        return;
    }
    for (key, mode) in [
        (KeyCode::KeyQ, Mode::AttackMove),
        (KeyCode::KeyP, Mode::Patrol),
        (KeyCode::KeyG, Mode::Guard),
        (KeyCode::KeyR, Mode::AreaReclaim),
        (KeyCode::KeyT, Mode::PatrolReclaim),
        (KeyCode::KeyU, Mode::Unload),
        (KeyCode::KeyE, Mode::Ferry),
    ] {
        if keys.just_pressed(key) {
            selection.mode = Some(mode);
            selection.ferry_pickup = None;
        }
    }
}

/// What a right-click landed on.
#[derive(Clone, Copy)]
enum Under {
    Unit(usize),
    Structure(usize),
    /// A remembered enemy structure out of vision.
    Ghost(sim::StructureHandle, u8),
    /// A radar blip of the viewpoint player, at its drawn position.
    Blip(sim::BlipKey, u8, sim::Vec2),
    Wreck(usize),
    Ground,
}

/// Right-click: each owner of selected units gets the order that fits
/// what was under the cursor when the button went down, for the next
/// tick, once it comes up. A drag sets the formation's facing at the
/// goal. With only structures selected, it sets their rally point.
#[allow(clippy::too_many_arguments)]
fn order_units(
    mut selection: ResMut<Selection>,
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    window: Single<&Window, With<PrimaryWindow>>,
    camera: Single<(&Camera, &Transform)>,
    global: Single<&GlobalTransform, With<Camera>>,
    frame: Res<Frame>,
    fixed: Res<Time<Fixed>>,
    rts: Res<RtsCamera>,
    pointer: Res<UiPointer>,
    viewpoint: Res<Viewpoint>,
    mut game: ResMut<Game>,
    mut events: MessageWriter<OrderEvent>,
) {
    if mouse.just_pressed(MouseButton::Right) {
        let free = !selection.is_empty() && !pointer.over && !pointer.consumed;
        selection.right_press = window.cursor_position().filter(|_| free);
    }
    if !mouse.just_released(MouseButton::Right) {
        return;
    }
    let Some(cursor) = selection.right_press.take() else {
        return;
    };
    if selection.is_empty() {
        return;
    }
    let (cam, transform) = *camera;
    let ground = ground_at(cam, transform, cursor, game.sim.heightmap());
    let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    let facing = window
        .cursor_position()
        .and_then(|end| drag_facing(cam, transform, &game, cursor, end));

    // Only structures: set the rally point of the factories among them.
    if selection.ids.is_empty() {
        let Some(pos) = ground else {
            return;
        };
        let s = game.sim.structures();
        let mut by_owner: BTreeMap<u8, Vec<_>> = BTreeMap::new();
        for j in selection.structure_rows(&game) {
            if s.types()[j].def().kind.is_factory() {
                by_owner
                    .entry(s.owners()[j])
                    .or_default()
                    .push(s.handle_at(j));
            }
        }
        for (player, structures) in by_owner {
            let kind = CommandKind::SetRally { structures, pos };
            events.write_batch(OrderEvent::for_command(player, &kind, pos));
            send(&mut game, &mut selection, player, kind);
        }
        return;
    }

    let units = game.sim.units();
    let on_screen = |p: sim::Vec3| {
        cam.world_to_viewport(*global, to_world(p))
            .ok()
            .map(|s| s.distance(cursor))
            .filter(|&d| d <= CLICK_PX)
    };
    // Picked where it is drawn, from the frame, then found in the game,
    // which may hold the next tick.
    let fu = &frame.units;
    let f = fixed.overstep_fraction().clamp(0.0, 1.0);
    let nearest_unit = fu
        .nearest_on_screen(
            |i| fu.shown[i],
            |i| cam.world_to_viewport(*global, fu.drawn(i, f)).ok(),
            cursor,
            CLICK_PX,
        )
        .and_then(|i| units.ids().iter().position(|e| e.0 == fu.ids[i]));
    let w = game.sim.wrecks();
    let nearest_wreck = if rts.is_strategic() {
        None
    } else {
        (0..w.len())
            .filter(|&k| viewpoint.sees(&game.sim, w.positions()[k].xy()))
            .filter_map(|k| Some((k, on_screen(w.positions()[k])?)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(k, _)| k)
    };
    let ghost = viewpoint.0.zip(ground).and_then(|(me, g)| {
        game.sim
            .view_for(me)
            .ghosts()
            .find(|gh| gh.footprint.distance(g) <= 0.0)
            .map(|gh| Under::Ghost(gh.structure, gh.owner))
    });
    let map = game.sim.heightmap();
    let blip = viewpoint.0.and_then(|me| {
        game.sim
            .view_for(me)
            .blips()
            .into_iter()
            .filter_map(|b| {
                let at = b.prev_pos + (b.pos - b.prev_pos) * f;
                let d = on_screen(at.extend(map.sample(at) + 4.0))?;
                Some((Under::Blip(b.key, me, at), d))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(u, _)| u)
    });
    let under = if facing.is_some() {
        Under::Ground
    } else if let Some(i) = nearest_unit {
        Under::Unit(i)
    } else if let Some(b) = blip {
        b
    } else if let Some(j) = structure_at(&game, cam, transform, cursor, |j| {
        viewpoint.shows_structure(&game.sim, j)
    }) {
        Under::Structure(j)
    } else if let Some(gh) = ghost {
        gh
    } else if let Some(k) = nearest_wreck {
        Under::Wreck(k)
    } else {
        Under::Ground
    };
    let ctrl = keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
    let march = keys.any_pressed([KeyCode::AltLeft, KeyCode::AltRight]);
    let mode = if ctrl {
        Some(Mode::AttackMove)
    } else {
        selection.mode
    };
    let point = match under {
        Under::Unit(i) => Some(units.positions()[i].xy()),
        Under::Wreck(k) => Some(w.positions()[k].xy()),
        Under::Blip(_, _, at) => Some(at),
        Under::Structure(_) | Under::Ghost(..) | Under::Ground => ground,
    };
    let Some(point) = point else {
        return;
    };
    // A ferry route takes two points: the first right-click sets the
    // pick-up, the second the drop-off.
    if mode == Some(Mode::Ferry) && selection.ferry_pickup.is_none() {
        selection.ferry_pickup = Some(point);
        return;
    }
    let carried = game.sim.transports();
    let is_transport = |i: usize| units.types()[i].def().is_transport();
    let loaded = |i: usize| {
        is_transport(i)
            && carried
                .get(units.ids()[i])
                .is_some_and(|e| !e.cargo.is_empty())
    };

    // Engineers and the rest, by owner, in row order, and transport
    // orders apart.
    let mut by_owner: BTreeMap<u8, (Vec<_>, Vec<_>)> = BTreeMap::new();
    let mut carry: BTreeMap<u8, (Vec<_>, Vec<_>)> = BTreeMap::new();
    // A right-drag moves loaded transports instead.
    let ground_click = matches!(under, Under::Ground) && mode.is_none() && facing.is_none();
    for i in selection.unit_rows(&game) {
        let h = units.handle_at(i);
        let owner = units.owners()[i];
        let boards = units.types()[i].def().cargo_slots() > 0;
        let load_here = match under {
            Under::Unit(t) => {
                mode.is_none() && boards && is_transport(t) && units.owners()[t] == owner
            }
            _ => false,
        };
        let carries = is_transport(i)
            && (matches!(mode, Some(Mode::Unload | Mode::Ferry)) || (ground_click && loaded(i)));
        if load_here {
            carry.entry(owner).or_default().0.push(h);
        } else if carries {
            carry.entry(owner).or_default().1.push(h);
        } else if mode == Some(Mode::Ferry) {
            // Only transports take a ferry route.
        } else {
            let entry = by_owner.entry(owner).or_default();
            if units.types()[i].def().is_engineer() {
                entry.0.push(h);
            } else {
                entry.1.push(h);
            }
        }
    }
    let s = game.sim.structures();
    let mut cmds = Vec::new();
    for (player, (boarders, transports)) in carry {
        if !boarders.is_empty()
            && let Under::Unit(t) = under
        {
            let transport = units.handle_at(t);
            let ferry = carried
                .get(units.ids()[t])
                .is_some_and(|e| e.ferry().is_some());
            cmds.push((
                player,
                if ferry {
                    CommandKind::SendToFerry {
                        units: boarders,
                        transport,
                    }
                } else {
                    CommandKind::Load {
                        units: boarders,
                        transport,
                        queue: shift,
                    }
                },
            ));
        }
        if transports.is_empty() {
            continue;
        }
        cmds.push((
            player,
            match (mode, selection.ferry_pickup) {
                (Some(Mode::Ferry), Some(pickup)) => CommandKind::Ferry {
                    transports,
                    pickup,
                    dropoff: point,
                },
                _ => CommandKind::Unload {
                    transports,
                    pos: point,
                    queue: shift,
                },
            },
        ));
    }
    for (player, (engineers, others)) in by_owner {
        let all: Vec<_> = engineers.iter().chain(&others).copied().collect();
        let engineer_job = match (mode, under) {
            (Some(Mode::AreaReclaim), _) => Some(CommandKind::AreaReclaim {
                units: engineers.clone(),
                centre: point,
                radius: AREA_RECLAIM_M,
                queue: shift,
            }),
            (Some(Mode::PatrolReclaim), _) => Some(CommandKind::PatrolReclaim {
                units: engineers.clone(),
                to: point,
                queue: shift,
            }),
            (None, Under::Wreck(k)) => Some(CommandKind::Reclaim {
                units: engineers.clone(),
                wreck: w.handle_at(k),
                queue: shift,
            }),
            (None, Under::Structure(j))
                if s.owners()[j] == player
                    && (!s.is_complete(j) || s.health()[j] < s.types()[j].def().health) =>
            {
                Some(CommandKind::Repair {
                    units: engineers.clone(),
                    target: Target::Structure(s.handle_at(j)),
                    queue: shift,
                })
            }
            (None, Under::Unit(i))
                if units.owners()[i] == player
                    && units.health()[i] < units.types()[i].def().health =>
            {
                Some(CommandKind::Repair {
                    units: engineers.clone(),
                    target: Target::Unit(units.handle_at(i)),
                    queue: shift,
                })
            }
            _ => None,
        };
        // Engineers with a job take it; everything else moves or fights.
        let movers = match &engineer_job {
            Some(_) if !engineers.is_empty() => others,
            _ => all,
        };
        if let Some(job) = engineer_job.filter(|_| !engineers.is_empty()) {
            cmds.push((player, job));
        }
        if movers.is_empty() {
            continue;
        }
        let ground_order = |units| ground_order(units, point, mode, shift, facing, march);
        let kind = match (mode, under) {
            (Some(Mode::AttackMove | Mode::Patrol), _) => ground_order(movers),
            // An own unit or structure is guarded, though not by itself
            // alone.
            (_, Under::Unit(i))
                if units.owners()[i] == player
                    && movers.iter().any(|&h| h != units.handle_at(i)) =>
            {
                CommandKind::Guard {
                    units: movers,
                    target: Target::Unit(units.handle_at(i)),
                }
            }
            (_, Under::Structure(j)) if s.owners()[j] == player => CommandKind::Guard {
                units: movers,
                target: Target::Structure(s.handle_at(j)),
            },
            (_, Under::Unit(i)) if units.owners()[i] != player => CommandKind::Attack {
                units: movers,
                target: Target::Unit(units.handle_at(i)),
            },
            (_, Under::Structure(j)) if s.owners()[j] != player => CommandKind::Attack {
                units: movers,
                target: Target::Structure(s.handle_at(j)),
            },
            (_, Under::Ghost(h, owner)) if owner != player => CommandKind::Attack {
                units: movers,
                target: Target::Structure(h),
            },
            // A blip's key is the viewpoint player's alone.
            (_, Under::Blip(blip, me, _)) if me == player => CommandKind::AttackBlip {
                units: movers,
                blip,
            },
            _ => ground_order(movers),
        };
        cmds.push((player, kind));
    }
    selection.mode = None;
    selection.ferry_pickup = None;
    // One message per player and kind of order.
    let mut told = Vec::new();
    for (player, kind) in cmds {
        if let Some(e) = OrderEvent::for_command(player, &kind, point)
            && !told.contains(&(e.player, e.kind))
        {
            told.push((e.player, e.kind));
            events.write(e);
        }
        send(&mut game, &mut selection, player, kind);
    }
}

/// A ground order: a plain move or attack-move, or a waypoint when it
/// patrols, is queued or has a facing. With `march`, units walk all the
/// way, where Lattice's would else ride its rail.
fn ground_order(
    units: Vec<sim::UnitHandle>,
    target: sim::Vec2,
    mode: Option<Mode>,
    queue: bool,
    facing: Option<f32>,
    march: bool,
) -> CommandKind {
    let kind = match mode {
        Some(Mode::AttackMove) => WaypointKind::AttackMove,
        Some(Mode::Patrol) => WaypointKind::Patrol,
        _ => WaypointKind::Move,
    };
    match kind {
        _ if march => CommandKind::March {
            units,
            target,
            kind,
            queue,
            facing,
        },
        WaypointKind::Move if !queue && facing.is_none() => CommandKind::Move { units, target },
        WaypointKind::AttackMove if !queue && facing.is_none() => {
            CommandKind::AttackMove { units, target }
        }
        _ => CommandKind::Waypoint {
            units,
            target,
            kind,
            queue,
            facing,
        },
    }
}

/// The facing a right-drag from `start` to `end`, in window pixels, gives
/// the formation: from the press point towards the cursor, on the ground.
/// `None` for a click.
fn drag_facing(
    cam: &Camera,
    transform: &Transform,
    game: &Game,
    start: Vec2,
    end: Vec2,
) -> Option<f32> {
    if start.distance(end) <= DRAG_PX {
        return None;
    }
    let map = game.sim.heightmap();
    let a = ground_at(cam, transform, start, map)?;
    let b = ground_at(cam, transform, end, map)?;
    let d = b - a;
    (d.length_squared() > 0.0).then(|| d.y.atan2(d.x))
}

/// Units of one formation, by position and entity ID, and their largest
/// footprint radius.
type Members = (Vec<(sim::Vec2, u64)>, f32);

/// While the right button drags, the slots the selected units will take
/// at the goal, one formation per owner and layer as the simulation
/// forms them, and an arrow for the facing.
fn draw_order_drag(
    selection: Res<Selection>,
    mouse: Res<ButtonInput<MouseButton>>,
    window: Single<&Window, With<PrimaryWindow>>,
    camera: Single<(&Camera, &Transform)>,
    game: Res<Game>,
    mut gizmos: Gizmos<crate::link::HeldGizmos>,
) {
    let Some(start) = selection.right_press else {
        return;
    };
    if !mouse.pressed(MouseButton::Right) || selection.ids.is_empty() {
        return;
    }
    let Some(end) = window.cursor_position() else {
        return;
    };
    let (cam, transform) = *camera;
    let Some(facing) = drag_facing(cam, transform, &game, start, end) else {
        return;
    };
    let map = game.sim.heightmap();
    let Some(goal) = ground_at(cam, transform, start, map) else {
        return;
    };
    let goal = map.clamp(goal);
    let units = game.sim.units();
    // Members and largest radius, by owner and whether they fly.
    let mut forms: BTreeMap<(u8, bool), Members> = BTreeMap::new();
    for i in selection.unit_rows(&game) {
        let def = units.types()[i].def();
        let air = def.layer == Layer::Air;
        let e = forms.entry((units.owners()[i], air)).or_default();
        e.0.push((units.positions()[i].xy(), units.ids()[i].0));
        e.1 = e.1.max(def.radius);
    }
    let at = |p: sim::Vec2| to_world(p.extend(map.sample(p))) + Vec3::Y * 2.0;
    let flat = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    let colour = Color::srgba(0.35, 1.0, 0.45, 0.8);
    for ((_, air), (members, radius)) in forms {
        let gap = if air { sim::AIR_GAP_M } else { sim::LAND_GAP_M };
        let slots = sim::groups::formation(goal, facing, 2.0 * radius + gap, &members);
        for s in slots {
            gizmos
                .circle(Isometry3d::new(at(s), flat), radius.max(3.0), colour)
                .resolution(10);
        }
    }
    let ahead = goal + sim::Vec2::new(facing.cos(), facing.sin()) * 40.0;
    gizmos.arrow(at(goal), at(ahead), colour);
}

/// Drops selected units and structures that the viewpoint no longer
/// shows, such as enemies that have left vision, so their rings and
/// details go with them. Own units and structures always show.
fn drop_hidden(
    mut selection: ResMut<Selection>,
    frame: Res<Frame>,
    game: Res<Game>,
    viewpoint: Res<Viewpoint>,
) {
    if viewpoint.0.is_none() || selection.is_empty() {
        return;
    }
    let units = &frame.units;
    let hidden: Vec<u64> = (0..units.len())
        .filter(|&i| !units.shown[i] && selection.ids.contains(&units.ids[i]))
        .map(|i| units.ids[i])
        .collect();
    let s = game.sim.structures();
    let hidden_structures: Vec<u64> = (0..s.len())
        .filter(|&j| {
            selection.structures.contains(&s.ids()[j].0) && !viewpoint.shows_structure(&game.sim, j)
        })
        .map(|j| s.ids()[j].0)
        .collect();
    if hidden.is_empty() && hidden_structures.is_empty() {
        return;
    }
    for id in hidden {
        selection.ids.remove(&id);
    }
    for id in hidden_structures {
        selection.structures.remove(&id);
    }
}

/// Rings round the selected units, and lines to where they are going.
fn draw_selected_units(
    selection: Res<Selection>,
    frame: Res<Frame>,
    fixed: Res<Time<Fixed>>,
    rts: Res<RtsCamera>,
    camera: Single<(&Camera, &Transform)>,
    mut gizmos: Gizmos,
) {
    if selection.ids.is_empty() {
        return;
    }
    let f = fixed.overstep_fraction().clamp(0.0, 1.0);
    let units = &frame.units;
    let strategic = rts.is_strategic();
    let (cam, camera) = *camera;
    let px_per_m = crate::camera::metres_per_px(cam);
    let ground = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    for i in 0..units.len() {
        if !units.shown[i] || !selection.ids.contains(&units.ids[i]) {
            continue;
        }
        let p = units.drawn(i, f);
        let colour = player_colour(units.owners[i]).mix(&Color::WHITE, 0.6);
        if strategic {
            let r = ICON_PX * 0.7 * px_per_m * camera.translation.distance(p);
            gizmos
                .circle(Isometry3d::new(p, camera.rotation), r, colour)
                .resolution(12);
        } else {
            gizmos
                .circle(Isometry3d::new(p + Vec3::Y, ground), 11.0, colour)
                .resolution(16);
            if let Some(goal) = units.goals[i] {
                gizmos.line(p + Vec3::Y, goal + Vec3::Y, colour.with_alpha(0.3));
            }
        }
    }
}

/// Outlines round the selected structures, and their rally points.
fn draw_selected_structures(
    selection: Res<Selection>,
    game: Res<Game>,
    mut gizmos: Gizmos<crate::link::HeldGizmos>,
) {
    let ground = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    let map = game.sim.heightmap();
    let s = game.sim.structures();
    for j in selection.structure_rows(&game) {
        let colour = player_colour(s.owners()[j]).mix(&Color::WHITE, 0.6);
        let (lo, hi) = s.footprints()[j].bounds();
        let centre = (lo + hi) * 0.5;
        let z = s.heights()[j] + 1.0;
        let at = Vec3::new(centre.x, z, -centre.y);
        let size = hi - lo + sim::Vec2::new(6.0, 6.0);
        gizmos.rect(
            Isometry3d::new(at, ground),
            Vec2::new(size.x, size.y),
            colour,
        );
        if let Some(rally) = s.factories()[j].rally {
            let goal = to_world(rally.extend(map.sample(rally))) + Vec3::Y;
            gizmos.line(at, goal, colour.with_alpha(0.5));
            gizmos
                .circle(Isometry3d::new(goal, ground), 8.0, colour)
                .resolution(12);
        }
    }
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;

    use super::*;

    fn world(viewpoint: Option<u8>) -> World {
        let mut world = World::new();
        world.insert_resource(Game::demo());
        world.insert_resource(Viewpoint(viewpoint));
        let mut frame = Frame::default();
        frame.units.ids = vec![1, 2, 3];
        frame.units.shown = vec![true, false, true];
        world.insert_resource(frame);
        let mut selection = Selection::default();
        selection.ids.extend([1, 2, 3, 99]);
        world.insert_resource(selection);
        world
    }

    #[test]
    fn units_out_of_view_leave_the_selection() {
        let mut w = world(Some(0));
        w.run_system_once(drop_hidden).unwrap();
        let ids = &w.resource::<Selection>().ids;
        assert_eq!(ids.len(), 3);
        assert!(!ids.contains(&2), "the hidden unit is dropped");
        assert!(ids.contains(&99), "units not in the frame stay");
    }

    #[test]
    fn the_all_seeing_view_keeps_the_selection() {
        let mut w = world(None);
        w.run_system_once(drop_hidden).unwrap();
        assert_eq!(w.resource::<Selection>().ids.len(), 4);
    }
}
