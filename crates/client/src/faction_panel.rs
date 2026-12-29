//! Each faction's own controls: a row at the end of the engineers' build
//! menu and of the factory panel, filled when either is rebuilt.
//!
//! A faction with controls adds them in its function here, with a button
//! action of its own in `ui.rs`.
//!
//! Bastion's power grid matters whatever is selected, so its control is a
//! button in the player's row of the top bar instead: the focus and the
//! share of the bonus reached. A click or B steps the focus.
//!
//! Lattice's rail shows on the map: a line for each link, bright where it
//! is joined to a hub and red where it is cut off, a dot for each unit on
//! the rails, and the junctions an extractor or hub being placed would
//! add. The factory panel gives each assembly line's speed.

use std::fmt::Write;

use bevy::prelude::*;
use sim::{
    CommandKind, Faction, GridFocus, PowerGrid, Sim, StructureHandle, StructureKind,
    StructureTypeId, UnitTypeId,
};

use crate::intel::Viewpoint;
use crate::link::HeldGizmos;
use crate::select::{Selection, send};
use crate::ui::Control;
use crate::{Game, to_world};

/// Adds the controls of `faction` to the command panel.
pub fn spawn(panel: &mut ChildSpawnerCommands, faction: Faction) {
    match faction {
        Faction::Bastion => bastion(panel),
        Faction::Brood => brood(panel),
        Faction::Lattice => lattice(panel),
    }
}

fn bastion(_panel: &mut ChildSpawnerCommands) {}

/// The tooltip of the power grid button, kept up to date with it.
#[derive(Resource, Default)]
pub struct GridTip(pub String);

/// The focus player `p` last chose: one still waiting for its tick, else
/// the one in force. `None` without a power grid.
fn chosen_focus(sim: &Sim, p: u8) -> Option<GridFocus> {
    let now = sim.power_grid(p)?.focus;
    let waiting = sim.view_for(p).pending_commands().fold(None, |last, c| {
        if let CommandKind::SetGridFocus { focus } = c.kind {
            Some(focus)
        } else {
            last
        }
    });
    Some(waiting.unwrap_or(now))
}

/// Steps the power grid of `player` to its next focus.
pub fn step_grid(game: &mut Game, selection: &mut Selection, player: u8) {
    if let Some(now) = chosen_focus(&game.sim, player) {
        let focus = now.next();
        send(game, selection, player, CommandKind::SetGridFocus { focus });
    }
}

/// B steps the player's power grid.
pub fn grid_key(
    keys: Res<ButtonInput<KeyCode>>,
    control: Res<Control>,
    mut game: ResMut<Game>,
    mut selection: ResMut<Selection>,
) {
    if keys.just_pressed(KeyCode::KeyB)
        && let Some(player) = control.player
    {
        step_grid(&mut game, &mut selection, player);
    }
}

/// The power grid button's label and tooltip for player `p`, or `None`
/// without a power grid.
pub fn grid_texts(sim: &Sim, p: u8) -> Option<(String, String)> {
    let grid = sim.power_grid(p)?;
    let focus = chosen_focus(sim, p)?;
    Some((grid_label(focus, grid), grid_tip(focus, grid)))
}

/// The focus and the share of its bonus reached; balanced, the shares of
/// factories, shields and guns.
fn grid_label(focus: GridFocus, grid: &PowerGrid) -> String {
    let [f, s, g] = grid.shares.map(|x| x * 100.0);
    let reached = match focus {
        GridFocus::Balanced => format!("{f:.0}/{s:.0}/{g:.0}%"),
        GridFocus::Factories => format!("{f:.0}%"),
        GridFocus::Shields => format!("{s:.0}%"),
        GridFocus::Guns => format!("{g:.0}%"),
    };
    format!("Grid: {} {reached}", focus.name())
}

fn grid_tip(focus: GridFocus, grid: &PowerGrid) -> String {
    let mut s = format!(
        "Power grid: {} (B or a click for {})\n\
         spends energy that the full store cannot hold: {:.0}/s now, {:.0}/s used\n\
         share of the full bonus:",
        focus.name(),
        focus.next().name(),
        grid.surplus,
        grid.spent,
    );
    let faster = sim::FACTORY_BONUS * 100.0;
    let regen = 1.0 + sim::SHIELD_BONUS;
    let shorter = 100.0 - 100.0 / (1.0 + sim::GUN_BONUS);
    for (what, share) in [
        (
            format!("factories, {faster:.0}% faster, while the mass store is full"),
            grid.shares[0],
        ),
        (
            format!("damaged shields, {regen:.0}x regeneration"),
            grid.shares[1],
        ),
        (
            format!("turrets and long-range guns, {shorter:.0}% shorter reload"),
            grid.shares[2],
        ),
    ] {
        let _ = write!(s, "\n  {:.0}%  {what}", share * 100.0);
    }
    s
}

fn brood(_panel: &mut ChildSpawnerCommands) {}

fn lattice(panel: &mut ChildSpawnerCommands) {
    panel.spawn((
        Text::new("Alt+right-click: march, without the rail"),
        TextFont {
            font_size: FontSize::Px(12.0),
            ..default()
        },
        TextColor(Color::srgb(0.6, 0.65, 0.7)),
    ));
}

/// Track that joins a hub, track cut off from every hub, and track to be.
const LINKED: Color = Color::srgb(0.85, 0.85, 0.75);
const CUT_OFF: Color = Color::srgb(1.0, 0.3, 0.2);
const PLANNED: Color = Color::srgba(0.4, 1.0, 0.5, 0.8);
/// Height of track above the ground, and the spacing of the points along
/// it, in metres.
const RAIL_LIFT_M: f32 = 2.0;
const RAIL_STEP_M: f32 = 20.0;

/// A line on the ground between two points.
fn track(
    gizmos: &mut Gizmos<HeldGizmos>,
    map: &sim::Heightmap,
    a: sim::Vec2,
    b: sim::Vec2,
    colour: Color,
) {
    let n = ((b - a).length() / RAIL_STEP_M).ceil().max(1.0) as u32;
    let at = |k: u32| on_ground(map, a + (b - a) * (k as f32 / n as f32));
    gizmos.linestrip((0..=n).map(at), colour);
}

fn on_ground(map: &sim::Heightmap, p: sim::Vec2) -> Vec3 {
    to_world(p.extend(map.sample(p))) + Vec3::Y * RAIL_LIFT_M
}

fn dot(gizmos: &mut Gizmos<HeldGizmos>, at: Vec3, radius: f32, colour: Color) {
    let flat = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    gizmos
        .circle(Isometry3d::new(at, flat), radius, colour)
        .resolution(8);
}

/// Draws the rail network, and the units on it, of the viewpoint's player
/// alone, or of every player to a spectator who sees all.
pub fn draw_rail(game: Res<Game>, viewpoint: Res<Viewpoint>, mut gizmos: Gizmos<HeldGizmos>) {
    let map = game.sim.heightmap();
    let players = match viewpoint.0 {
        Some(me) => me..=me,
        None => 0..=sim::MAX_PLAYERS as u8 - 1,
    };
    for p in players.filter(|&p| game.sim.faction(p) == Faction::Lattice) {
        let view = game.sim.view_for(p);
        let rail = view.rail();
        for &(a, b) in &rail.links {
            let (a, b) = (&rail.nodes[a as usize], &rail.nodes[b as usize]);
            let colour = if a.linked { LINKED } else { CUT_OFF };
            track(&mut gizmos, map, a.pos, b.pos, colour);
        }
        // A lone node has no line to show its state.
        for n in rail.nodes.iter().filter(|n| !n.linked) {
            dot(&mut gizmos, on_ground(map, n.pos), 14.0, CUT_OFF);
        }
        for r in view.riders() {
            let radius = r.unit.unit_type.def().radius;
            dot(&mut gizmos, on_ground(map, r.pos), radius, Color::WHITE);
        }
    }
}

/// The structure being placed and the route of its track, worked out again
/// only when either moves.
#[derive(Default)]
pub struct Route {
    key: Option<(u8, StructureTypeId, [u32; 2], u32)>,
    points: Vec<sim::Vec2>,
}

/// Draws the junctions that would link a structure placed at `pos`.
pub fn draw_route(
    route: &mut Route,
    sim: &Sim,
    player: u8,
    stype: StructureTypeId,
    pos: sim::Vec2,
    gizmos: &mut Gizmos<HeldGizmos>,
) {
    if !sim::is_rail(stype.def()) {
        return;
    }
    // Track built or lost meanwhile shows within a second.
    let key = Some((
        player,
        stype,
        [pos.x, pos.y].map(f32::to_bits),
        sim.current_tick() / 10,
    ));
    if route.key != key {
        route.key = key;
        route.points = sim.rail_route(player, stype, pos);
        route.points.push(pos);
        // The first junction links to the network: show to which node.
        let first = route.points[0];
        let near = sim
            .rail(player)
            .nodes
            .into_iter()
            .filter(|n| sim::track_fits(sim.nav(), n.pos, first))
            .min_by(|a, b| {
                let d = |n: &sim::RailNode| (n.pos - first).length();
                d(a).total_cmp(&d(b))
            });
        if let Some(n) = near {
            route.points.insert(0, n.pos);
        }
    }
    let map = sim.heightmap();
    for w in route.points.windows(2) {
        track(gizmos, map, w[0], w[1], PLANNED);
    }
    for &p in &route.points {
        dot(gizmos, on_ground(map, p), 5.0, PLANNED);
    }
}

/// What a factory's run of one type multiplies its speed by, if it has
/// one, for the factory panel.
pub fn line_label(sim: &Sim, owner: u8, factory: StructureHandle) -> String {
    sim.view_for(owner)
        .assembly_line(factory)
        .map_or_else(String::new, |l| {
            format!(" ({}: {:.2}x speed)", l.unit_type.def().name, l.rate)
        })
}

/// Whether one of a player's own rail structures is linked to a hub, for
/// the selection panel; `None` for other structures and unfinished ones.
pub fn link_label(sim: &Sim, owner: u8, structure: StructureHandle) -> Option<&'static str> {
    let rail = sim.view_for(owner).rail();
    let node = rail.nodes.iter().find(|n| n.structure == structure)?;
    Some(match (node.linked, node.hub) {
        (true, true) => "rail hub: 8 units a second board here",
        (true, false) => "linked to a rail hub",
        (false, _) => "CUT OFF: no track to a finished rail hub",
    })
}

/// How far a railway gun is deployed, for the selection panel.
pub fn gun_label(sim: &Sim, owner: u8, unit: sim::UnitHandle) -> Option<String> {
    let d = sim.view_for(owner).deployed(unit)?;
    Some(if d >= 1.0 {
        "deployed: ready to fire".to_owned()
    } else {
        format!("deployed {:.0}%: fires at 100%, moves at 0%", d * 100.0)
    })
}

/// The faction rules a structure's tooltip adds.
pub fn structure_note(t: StructureTypeId) -> Option<&'static str> {
    let d = t.def();
    if let Some(unit) = d.assembles {
        return unit
            .def()
            .rail_bound
            .then_some("\nmust stand within 60 m of your own finished track");
    }
    let lattice = d.faction == Some(Faction::Lattice);
    Some(match d.kind {
        StructureKind::RailHub => {
            "\nland units board and leave trains here, 8 a second\nextractors pay only while \
             track joins them to a hub\nplacing it adds the junctions that link it"
        }
        StructureKind::RailJunction => {
            "\nlinks to every rail structure within 200 m over open ground"
        }
        StructureKind::MassExtractor if lattice => {
            "\npays only while track joins it to a hub\nplacing it adds the junctions that link it"
        }
        k if lattice && k.is_factory() => {
            "\neach unit of one type in a row is built 5% faster, up to 2x"
        }
        _ => return None,
    })
}

/// The faction rules a unit's tooltip adds.
pub fn unit_note(t: UnitTypeId) -> Option<&'static str> {
    t.def().rail_bound.then_some(
        "\nmoves on finished track only; deploys and packs in 5 s each\nits slug goes through \
         every enemy on its line, until ground or a shield stops it",
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use sim::{Command, Heightmap};

    use super::*;

    #[test]
    fn the_grid_label_shows_focus_and_bonus() {
        let mut grid = PowerGrid::default();
        grid.surplus = 320.0;
        grid.spent = 120.0;
        grid.shares = [0.4, 1.0, 0.0];
        assert_eq!(
            grid_label(GridFocus::Balanced, &grid),
            "Grid: balanced 40/100/0%"
        );
        assert_eq!(
            grid_label(GridFocus::Factories, &grid),
            "Grid: factories 40%"
        );
        assert_eq!(grid_label(GridFocus::Shields, &grid), "Grid: shields 100%");
        assert_eq!(grid_label(GridFocus::Guns, &grid), "Grid: guns 0%");
        let tip = grid_tip(GridFocus::Balanced, &grid);
        for part in [
            "a click for factories",
            "320/s now, 120/s used",
            "40%  factories, 50% faster",
            "100%  damaged shields, 3x",
            "33% shorter",
        ] {
            assert!(tip.contains(part), "{part:?} missing from {tip:?}");
        }
    }

    #[test]
    fn lattice_labels_tell_the_state() {
        let mut sim = Sim::new(1, Arc::new(Heightmap::flat(129, 129)));
        sim.set_faction(0, Faction::Lattice);
        let place = |seq, t, x| Command {
            tick: 0,
            player: 0,
            seq,
            kind: CommandKind::DebugStructure {
                structure_type: t,
                pos: sim::Vec2::new(x, 505.0),
            },
        };
        let t = StructureTypeId::LATTICE_HUB;
        sim.insert_command(place(0, t, 505.0)).unwrap();
        let t = StructureTypeId::LATTICE_JUNCTION;
        sim.insert_command(place(1, t, 655.0)).unwrap();
        sim.insert_command(place(2, t, 1_005.0)).unwrap();
        sim.tick();
        let s = sim.structures();
        let labels: Vec<_> = (0..s.len())
            .map(|j| link_label(&sim, 0, s.handle_at(j)).unwrap())
            .collect();
        assert!(labels[0].contains("board here"));
        assert!(labels[1].contains("linked"));
        assert!(labels[2].contains("CUT OFF"));
        assert_eq!(line_label(&sim, 0, s.handle_at(0)), "");
        assert!(link_label(&sim, 1, s.handle_at(0)).is_none());
        let note = |t| structure_note(t).unwrap();
        assert!(note(StructureTypeId::LATTICE_RAILWAY_GUN_SITE).contains("60 m"));
        assert!(note(StructureTypeId::LATTICE_LAND_FACTORY_T1).contains("5%"));
        assert!(structure_note(StructureTypeId::LAND_FACTORY_T1).is_none());
        assert!(unit_note(UnitTypeId::LATTICE_RAILWAY_GUN).is_some());
        assert!(unit_note(UnitTypeId::LIGHT_TANK).is_none());
    }

    #[test]
    fn a_waiting_change_counts_as_chosen() {
        let mut sim = Sim::new(1, Arc::new(Heightmap::flat(33, 33)));
        sim.set_faction(1, Faction::Lattice);
        assert_eq!(chosen_focus(&sim, 0), Some(GridFocus::Balanced));
        assert_eq!(chosen_focus(&sim, 1), None);
        assert!(grid_texts(&sim, 1).is_none());
        for (seq, focus) in [GridFocus::Factories, GridFocus::Shields]
            .into_iter()
            .enumerate()
        {
            sim.insert_command(Command {
                tick: 0,
                player: 0,
                seq: seq as u32,
                kind: CommandKind::SetGridFocus { focus },
            })
            .unwrap();
            assert_eq!(chosen_focus(&sim, 0), Some(focus));
        }
        sim.tick();
        assert_eq!(chosen_focus(&sim, 0), Some(GridFocus::Shields));
    }
}
