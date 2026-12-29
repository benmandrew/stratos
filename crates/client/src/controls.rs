//! Keyboard controls beyond clicking: stop and cancel, control groups,
//! idle engineers, camera jumps and bookmarks, and the key help.
//! `docs/controls.md` lists every binding.
//!
//! - H stops the selected units; with structures selected it halts their
//!   upgrades and the units their factories are building. Delete or
//!   Backspace cancels selected sites that are not finished, or that wait
//!   for a unit slot.
//! - Ctrl (or Cmd) with a digit sets a control group from the selection,
//!   Shift with a digit adds to it, and the digit alone selects it; a
//!   second press within [`DOUBLE_TAP_SECS`] also centres the camera on
//!   it. Dead units and structures drop out.
//! - Comma selects the next idle engineer and centres the camera on it;
//!   Shift and comma selects every idle engineer. An engineer is idle
//!   with no jobs and not moving.
//! - C centres the camera on the commander, F on the selection, and J on
//!   the last alert. Alt with a digit goes to a camera bookmark, and Ctrl
//!   and Alt with a digit sets one.
//! - X fuses the selected units of a Brood player, and B steps the power
//!   grid of a Bastion player; see `faction_panel.rs`.
//! - Alt with a right-click orders a march, without Lattice's rail; see
//!   `select.rs`.
//! - `?` shows or hides the key help.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::Instant;

use bevy::prelude::*;
use sim::{CommandKind, UnitTypeId};

use crate::camera::RtsCamera;
use crate::feedback::{LastAlert, OrderEvent, OrderKind};
use crate::intel::Viewpoint;
use crate::select::{Selection, send};
use crate::ui::{Control, UiInput};
use crate::{Game, Options};

/// A second press of a group's digit within this many seconds centres
/// the camera on the group.
pub const DOUBLE_TAP_SECS: f64 = 0.4;
/// An engineer that moved less than this in the last tick, in metres, is
/// standing still.
const IDLE_STEP_M: f32 = 0.05;

/// The digit keys, by the digit they carry.
const DIGITS: [KeyCode; 10] = [
    KeyCode::Digit0,
    KeyCode::Digit1,
    KeyCode::Digit2,
    KeyCode::Digit3,
    KeyCode::Digit4,
    KeyCode::Digit5,
    KeyCode::Digit6,
    KeyCode::Digit7,
    KeyCode::Digit8,
    KeyCode::Digit9,
];

/// Every binding, for the help overlay. `docs/controls.md` says the same.
pub const KEY_HELP: &str = "\
Camera     WASD, arrows or screen edges pan; the wheel zooms
           C commander   F selection   J last alert
           Alt+0-9 go to a bookmark   Ctrl+Alt+0-9 set a bookmark
Selection  click or drag; Shift adds
           double-click or Ctrl+click: every unit of that type on screen
           Ctrl+0-9 set a group   Shift+0-9 add to it   0-9 select it, twice to look
           , next idle engineer   Shift+, every idle engineer
Orders     right-click: move, attack, guard your own, reclaim, repair, or a rally point
           right-drag: move with the formation facing the drag
           Q or Ctrl+right-click attack-move   P patrol   G guard
           R area reclaim   T reclaim patrol
           right-click a transport of yours: land units board it, or join its ferry
           right-click the ground with loaded transports: unload there
           U unload at the point   E ferry route: right-click pick-up, then drop-off
           Shift queues waypoints, engineer jobs and structures to build
           H stop units, or halt structures' upgrades and units in production
           Delete or Backspace cancel unfinished sites
           X fuse the selected units (Brood)
           B power grid: balanced, factories, shields, guns (Bastion)
           Alt+right-click march: go on foot, not by rail (Lattice)
Game       Space pause   +/- speed   . one tick while paused   F6 save   F9 load
           F1-F3 debug overlays   F4 debug HUD: off, summary, detail   F5 coverage
           V viewpoint (spectator)
           M sound on and off   PageUp/PageDown volume   ? this help";

pub struct ControlsPlugin;

impl Plugin for ControlsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ControlGroups>()
            .init_resource::<Bookmarks>()
            .init_resource::<IdleEngineers>()
            .add_systems(Startup, spawn_help)
            .add_systems(
                FixedUpdate,
                track_idle
                    .in_set(crate::link::TickWindow::Read)
                    .after(crate::frame::Snapshot),
            )
            .add_systems(
                Update,
                (
                    order_keys,
                    group_keys,
                    idle_keys,
                    camera_keys,
                    crate::faction_panel::grid_key,
                    crate::faction_panel::fuse_key,
                    toggle_help,
                )
                    .chain()
                    .after(UiInput)
                    .in_set(crate::link::UsesGame),
            );
    }
}

/// Whether Ctrl, or Cmd on a Mac, is held.
pub fn ctrl_held(keys: &ButtonInput<KeyCode>) -> bool {
    keys.any_pressed([
        KeyCode::ControlLeft,
        KeyCode::ControlRight,
        KeyCode::SuperLeft,
        KeyCode::SuperRight,
    ])
}

fn shift_held(keys: &ButtonInput<KeyCode>) -> bool {
    keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight])
}

fn alt_held(keys: &ButtonInput<KeyCode>) -> bool {
    keys.any_pressed([KeyCode::AltLeft, KeyCode::AltRight])
}

/// A control group: units and structures by entity ID.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Group {
    pub units: BTreeSet<u64>,
    pub structures: BTreeSet<u64>,
}

impl Group {
    pub fn is_empty(&self) -> bool {
        self.units.is_empty() && self.structures.is_empty()
    }
}

/// Ten control groups, one per digit.
#[derive(Resource, Default)]
pub struct ControlGroups {
    groups: [Group; 10],
    /// The digit last recalled, and when, in seconds.
    last_recall: Option<(usize, f64)>,
}

impl ControlGroups {
    /// Makes group `k` hold exactly these.
    pub fn set(&mut self, k: usize, members: Group) {
        self.groups[k] = members;
        self.last_recall = None;
    }

    /// Adds these to group `k`.
    pub fn add(&mut self, k: usize, members: Group) {
        let g = &mut self.groups[k];
        g.units.extend(members.units);
        g.structures.extend(members.structures);
        self.last_recall = None;
    }

    #[cfg(test)]
    pub fn get(&self, k: usize) -> &Group {
        &self.groups[k]
    }

    /// Group `k`'s members still alive, at `now` seconds; the dead drop
    /// out for good. Also returns whether this is the second recall of
    /// the group within [`DOUBLE_TAP_SECS`].
    pub fn recall(
        &mut self,
        k: usize,
        now: f64,
        unit_alive: impl Fn(u64) -> bool,
        structure_alive: impl Fn(u64) -> bool,
    ) -> (Group, bool) {
        let g = &mut self.groups[k];
        g.units.retain(|&id| unit_alive(id));
        g.structures.retain(|&id| structure_alive(id));
        let again = self
            .last_recall
            .is_some_and(|(last, at)| last == k && now - at <= DOUBLE_TAP_SECS);
        // A third press starts over, so every other press looks.
        self.last_recall = if again { None } else { Some((k, now)) };
        (g.clone(), again)
    }
}

/// Camera bookmarks, one per digit: focus and distance.
#[derive(Resource, Default)]
pub struct Bookmarks(pub [Option<(sim::Vec2, f32)>; 10]);

/// The idle engineers of the player the viewer controls, or else of the
/// viewpoint, by ID, refreshed after each tick.
#[derive(Resource, Default)]
pub struct IdleEngineers {
    pub ids: Vec<u64>,
    /// The engineer comma last selected.
    last: Option<u64>,
}

impl IdleEngineers {
    /// The next idle engineer after the one last picked, in ID order,
    /// going round.
    pub fn next(&mut self) -> Option<u64> {
        let next = self
            .ids
            .iter()
            .copied()
            .find(|&id| self.last.is_none_or(|l| id > l))
            .or_else(|| self.ids.first().copied());
        self.last = next;
        next
    }
}

/// The player's engineers with no jobs that are not moving, by ID, from
/// the player's own view. The commander is left out.
pub fn idle_engineers(view: &sim::PlayerView) -> Vec<u64> {
    view.own_unit_details()
        .filter(|u| {
            let t = u.info.unit_type;
            t.def().is_engineer()
                && !t.is_commander()
                && u.jobs.is_empty()
                && (u.info.pos - u.info.prev_pos).length() < IDLE_STEP_M
        })
        .map(|u| u.info.id.0)
        .collect()
}

fn track_idle(
    game: Res<Game>,
    control: Res<Control>,
    viewpoint: Res<Viewpoint>,
    mut idle: ResMut<IdleEngineers>,
) {
    let ids = match control.player.or(viewpoint.0) {
        Some(me) => idle_engineers(&game.sim.view_for(me)),
        None => Vec::new(),
    };
    if idle.ids != ids {
        idle.ids = ids;
    }
}

/// The selection as a group.
fn selected(selection: &Selection) -> Group {
    Group {
        units: selection.ids.iter().copied().collect(),
        structures: selection.structures.clone(),
    }
}

/// The mean ground position of a group's units and structures.
fn centre_of(game: &Game, units: &HashSet<u64>, structures: &BTreeSet<u64>) -> Option<sim::Vec2> {
    let u = game.sim.units();
    let s = game.sim.structures();
    let mut sum = sim::Vec2::new(0.0, 0.0);
    let mut n = 0.0;
    for i in 0..u.len() {
        if units.contains(&u.ids()[i].0) {
            sum += u.positions()[i].xy();
            n += 1.0;
        }
    }
    for j in 0..s.len() {
        if structures.contains(&s.ids()[j].0) {
            sum += s.footprints()[j].centre();
            n += 1.0;
        }
    }
    (n > 0.0).then(|| sum / n)
}

/// Points the camera at a ground point, keeping its distance.
fn look_at(rts: &mut RtsCamera, game: &Game, p: sim::Vec2) {
    rts.focus = game.sim.heightmap().clamp(p);
}

/// H stops the selected units, by owner, and halts the selected finished
/// structures' upgrades and factory units. Delete or Backspace cancels
/// the selected unfinished sites, and tier 4 sites that wait for a unit
/// slot.
fn order_keys(
    keys: Res<ButtonInput<KeyCode>>,
    mut selection: ResMut<Selection>,
    mut game: ResMut<Game>,
    mut events: MessageWriter<OrderEvent>,
) {
    let halt = keys.just_pressed(KeyCode::KeyH);
    let cancel = keys.any_just_pressed([KeyCode::Delete, KeyCode::Backspace]);
    if !(halt || cancel) || selection.is_empty() {
        return;
    }
    let mut cmds = Vec::new();
    if halt {
        let units = game.sim.units();
        let mut by_owner: BTreeMap<u8, Vec<_>> = Default::default();
        for i in selection.unit_rows(&game) {
            by_owner
                .entry(units.owners()[i])
                .or_default()
                .push((units.handle_at(i), units.positions()[i].xy()));
        }
        for (player, rows) in by_owner {
            cmds.push((player, OrderKind::Stop, rows));
        }
    }
    let s = game.sim.structures();
    let mut by_owner: BTreeMap<u8, Vec<_>> = Default::default();
    for j in selection.structure_rows(&game) {
        let busy = s.upgrades()[j].is_some() || s.factories()[j].current.is_some();
        // A finished tier 4 site is waiting for a unit slot, and can still
        // be cancelled.
        let waits = s.types()[j].def().assembles.is_some();
        let pick = if s.is_complete(j) && !waits {
            halt && busy
        } else {
            cancel
        };
        if pick {
            by_owner
                .entry(s.owners()[j])
                .or_default()
                .push((j, s.footprints()[j].centre()));
        }
    }
    let structure_cmds: Vec<_> = by_owner
        .into_iter()
        .map(|(player, rows)| {
            let handles: Vec<_> = rows.iter().map(|&(j, _)| s.handle_at(j)).collect();
            let at: Vec<_> = rows.iter().map(|r| r.1).collect();
            (player, handles, at)
        })
        .collect();
    let mean = |ps: &[sim::Vec2]| {
        ps.iter().fold(sim::Vec2::new(0.0, 0.0), |a, &p| a + p) / ps.len().max(1) as f32
    };
    for (player, kind, rows) in cmds {
        let at: Vec<_> = rows.iter().map(|r| r.1).collect();
        let units: Vec<_> = rows.into_iter().map(|r| r.0).collect();
        events.write(OrderEvent {
            player,
            kind,
            at: mean(&at),
            count: units.len(),
        });
        send(
            &mut game,
            &mut selection,
            player,
            CommandKind::Stop { units },
        );
    }
    for (player, structures, at) in structure_cmds {
        events.write(OrderEvent {
            player,
            kind: OrderKind::Cancel,
            at: mean(&at),
            count: structures.len(),
        });
        send(
            &mut game,
            &mut selection,
            player,
            CommandKind::Cancel { structures },
        );
    }
}

/// Digits: control groups, and with Alt, camera bookmarks.
#[allow(clippy::too_many_arguments)]
fn group_keys(
    keys: Res<ButtonInput<KeyCode>>,
    time: Res<Time<Real>>,
    mut game: ResMut<Game>,
    mut selection: ResMut<Selection>,
    mut groups: ResMut<ControlGroups>,
    mut bookmarks: ResMut<Bookmarks>,
    mut rts: ResMut<RtsCamera>,
) {
    let Some(k) = DIGITS.iter().position(|&d| keys.just_pressed(d)) else {
        return;
    };
    let (ctrl, shift, alt) = (ctrl_held(&keys), shift_held(&keys), alt_held(&keys));
    if alt {
        if ctrl {
            bookmarks.0[k] = Some((rts.focus, rts.dist));
            game.notice = Some((format!("Camera bookmark {k} set"), Instant::now()));
        } else if let Some((focus, dist)) = bookmarks.0[k] {
            rts.focus = focus;
            rts.dist = dist;
        }
        return;
    }
    if ctrl {
        groups.set(k, selected(&selection));
        return;
    }
    if shift {
        groups.add(k, selected(&selection));
        return;
    }
    let units: HashSet<u64> = game.sim.units().ids().iter().map(|e| e.0).collect();
    let structures: HashSet<u64> = game.sim.structures().ids().iter().map(|e| e.0).collect();
    let (g, again) = groups.recall(
        k,
        time.elapsed_secs_f64(),
        |id| units.contains(&id),
        |id| structures.contains(&id),
    );
    if g.is_empty() {
        return;
    }
    selection.clear();
    selection.ids.extend(g.units.iter().copied());
    selection.structures.extend(g.structures.iter().copied());
    if again && let Some(c) = centre_of(&game, &selection.ids, &selection.structures) {
        look_at(&mut rts, &game, c);
    }
}

/// Comma selects the next idle engineer and looks at it; Shift and comma
/// selects every idle engineer.
fn idle_keys(
    keys: Res<ButtonInput<KeyCode>>,
    game: Res<Game>,
    mut idle: ResMut<IdleEngineers>,
    mut selection: ResMut<Selection>,
    mut rts: ResMut<RtsCamera>,
) {
    if !keys.just_pressed(KeyCode::Comma) || idle.ids.is_empty() {
        return;
    }
    selection.clear();
    if shift_held(&keys) {
        selection.ids.extend(idle.ids.iter().copied());
        return;
    }
    let Some(id) = idle.next() else {
        return;
    };
    selection.ids.insert(id);
    if let Some(c) = centre_of(&game, &selection.ids, &BTreeSet::new()) {
        look_at(&mut rts, &game, c);
    }
}

/// C looks at the commander (in turn, each player's for the all-seeing
/// spectator), F at the selection, J at the last alert.
#[allow(clippy::too_many_arguments)]
fn camera_keys(
    keys: Res<ButtonInput<KeyCode>>,
    game: Res<Game>,
    selection: Res<Selection>,
    control: Res<Control>,
    viewpoint: Res<Viewpoint>,
    alert: Res<LastAlert>,
    mut rts: ResMut<RtsCamera>,
    mut turn: Local<usize>,
) {
    if keys.any_pressed([KeyCode::AltLeft, KeyCode::AltRight]) || ctrl_held(&keys) {
        return;
    }
    let to = if keys.just_pressed(KeyCode::KeyC) {
        let me = control.player.or(viewpoint.0);
        let u = game.sim.units();
        let commanders: Vec<sim::Vec2> = (0..u.len())
            .filter(|&i| {
                u.types()[i] == UnitTypeId::COMMANDER && me.is_none_or(|p| u.owners()[i] == p)
            })
            .map(|i| u.positions()[i].xy())
            .collect();
        *turn = turn.wrapping_add(1);
        (!commanders.is_empty()).then(|| commanders[*turn % commanders.len()])
    } else if keys.just_pressed(KeyCode::KeyF) {
        centre_of(&game, &selection.ids, &selection.structures)
    } else if keys.just_pressed(KeyCode::KeyJ) {
        alert.0.map(|a| a.1)
    } else {
        None
    };
    if let Some(p) = to {
        look_at(&mut rts, &game, p);
    }
}

#[derive(Component)]
struct HelpRoot;

fn spawn_help(mut commands: Commands, options: Res<Options>) {
    commands.spawn((
        HelpRoot,
        if options.show_keys {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        },
        Node {
            position_type: PositionType::Absolute,
            top: percent(18),
            left: percent(50),
            margin: UiRect::left(px(-390)),
            width: px(780),
            padding: UiRect::all(px(14)),
            flex_direction: FlexDirection::Column,
            row_gap: px(8),
            ..default()
        },
        BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.88)),
        children![
            (
                Text::new("Keys"),
                TextFont {
                    font_size: FontSize::Px(18.0),
                    ..default()
                },
                TextColor(Color::WHITE),
            ),
            (
                Text::new(KEY_HELP),
                TextFont {
                    font_size: FontSize::Px(13.0),
                    ..default()
                },
                TextColor(Color::srgb(0.85, 0.85, 0.85)),
            )
        ],
    ));
}

/// `?` (the slash key) shows or hides the key help; Escape hides it.
fn toggle_help(keys: Res<ButtonInput<KeyCode>>, mut help: Single<&mut Visibility, With<HelpRoot>>) {
    let shown = **help != Visibility::Hidden;
    let want = if keys.just_pressed(KeyCode::Slash) {
        !shown
    } else if keys.just_pressed(KeyCode::Escape) {
        false
    } else {
        return;
    };
    **help = if want {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn group(units: &[u64], structures: &[u64]) -> Group {
        Group {
            units: units.iter().copied().collect(),
            structures: structures.iter().copied().collect(),
        }
    }

    #[test]
    fn groups_set_add_and_recall() {
        let mut g = ControlGroups::default();
        g.set(1, group(&[1, 2], &[10]));
        g.add(1, group(&[3], &[]));
        g.set(2, group(&[4], &[]));
        let all = |_| true;
        let (got, again) = g.recall(1, 0.0, all, all);
        assert_eq!(got, group(&[1, 2, 3], &[10]));
        assert!(!again);
        // Setting replaces.
        g.set(2, group(&[5], &[]));
        assert_eq!(g.get(2), &group(&[5], &[]));
    }

    #[test]
    fn the_dead_drop_out_of_groups() {
        let mut g = ControlGroups::default();
        g.set(3, group(&[1, 2, 3], &[10, 11]));
        let (got, _) = g.recall(3, 0.0, |id| id != 2, |id| id == 11);
        assert_eq!(got, group(&[1, 3], &[11]));
        // Gone for good, even if the ID came back.
        let (got, _) = g.recall(3, 5.0, |_| true, |_| true);
        assert_eq!(got, group(&[1, 3], &[11]));
    }

    #[test]
    fn a_quick_second_press_looks_at_the_group() {
        let mut g = ControlGroups::default();
        g.set(1, group(&[1], &[]));
        g.set(2, group(&[2], &[]));
        let all = |_| true;
        assert!(!g.recall(1, 10.0, all, all).1);
        assert!(g.recall(1, 10.0 + DOUBLE_TAP_SECS * 0.5, all, all).1);
        // The third press starts over.
        assert!(!g.recall(1, 10.0 + DOUBLE_TAP_SECS * 0.8, all, all).1);
        // Too slow.
        assert!(!g.recall(1, 20.0, all, all).1);
        assert!(!g.recall(2, 20.1, all, all).1, "another group's press");
        assert!(!g.recall(1, 20.2, all, all).1);
        // Setting a group in between cancels the double press.
        g.set(3, group(&[3], &[]));
        assert!(!g.recall(1, 20.3, all, all).1);
    }

    #[test]
    fn comma_goes_round_the_idle_engineers() {
        let mut idle = IdleEngineers {
            ids: vec![4, 7, 9],
            last: None,
        };
        let picks: Vec<_> = (0..4).map(|_| idle.next().unwrap()).collect();
        assert_eq!(picks, [4, 7, 9, 4]);
        // The one last picked went to work: carry on after it.
        idle.ids = vec![4, 9];
        assert_eq!(idle.next(), Some(9));
        idle.ids.clear();
        assert_eq!(idle.next(), None);
    }

    #[test]
    #[cfg_attr(debug_assertions, ignore = "needs a release build")]
    fn idle_engineers_have_no_jobs_and_stand_still() {
        let (map, info) = sim::generate_skirmish_map(7, 401, 2);
        let mut sim = sim::Sim::new_match(7, Arc::new(map), Arc::new(info), 2);
        let base = sim.map_info().starts[0];
        let mut seq = 0;
        let mut cmd = |sim: &mut sim::Sim, player: u8, kind: CommandKind| {
            seq += 1;
            sim.insert_command(sim::Command {
                tick: sim.current_tick(),
                player,
                seq,
                kind,
            })
            .unwrap();
        };
        for k in 0..3 {
            let pos = base + sim::Vec2::new(40.0 + 15.0 * k as f32, 40.0);
            cmd(
                &mut sim,
                0,
                CommandKind::DebugSpawn {
                    pos,
                    unit_type: UnitTypeId::ENGINEER_T1,
                },
            );
        }
        // Another player's engineer is not ours to count.
        let theirs = sim.map_info().starts[1];
        cmd(
            &mut sim,
            1,
            CommandKind::DebugSpawn {
                pos: theirs,
                unit_type: UnitTypeId::ENGINEER_T1,
            },
        );
        for _ in 0..5 {
            sim.tick();
        }
        let mine: Vec<(u64, sim::UnitHandle)> = {
            let u = sim.units();
            (0..u.len())
                .filter(|&i| u.owners()[i] == 0 && u.types()[i] == UnitTypeId::ENGINEER_T1)
                .map(|i| (u.ids()[i].0, u.handle_at(i)))
                .collect()
        };
        assert_eq!(mine.len(), 3);
        let all: Vec<u64> = mine.iter().map(|m| m.0).collect();
        assert_eq!(
            idle_engineers(&sim.view_for(0)),
            all,
            "the commander is left out"
        );
        // One builds, one walks away; the third stays idle.
        let site = first_site(&sim, base);
        cmd(
            &mut sim,
            0,
            CommandKind::Build {
                units: vec![mine[0].1],
                structure_type: site.0,
                pos: site.1,
                queue: false,
            },
        );
        cmd(
            &mut sim,
            0,
            CommandKind::Move {
                units: vec![mine[1].1],
                target: base + sim::Vec2::new(-300.0, -300.0),
            },
        );
        for _ in 0..3 {
            sim.tick();
        }
        assert_eq!(idle_engineers(&sim.view_for(0)), [mine[2].0]);
    }

    /// A site for a T1 energy generator near `near`.
    fn first_site(sim: &sim::Sim, near: sim::Vec2) -> (sim::StructureTypeId, sim::Vec2) {
        let stype = sim::StructureTypeId::ENERGY_GENERATOR_T1;
        for r in 1..20 {
            for k in 0..16 {
                let a = k as f32 / 16.0 * std::f32::consts::TAU;
                let p = near + sim::Vec2::new(a.cos(), a.sin()) * (30.0 * r as f32);
                if sim.check_site(0, stype, p).is_some() {
                    return (stype, p);
                }
            }
        }
        panic!("no site near the base");
    }
}
