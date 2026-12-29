//! Each faction's own controls: a row at the end of the engineers' build
//! menu and of the factory panel, filled when either is rebuilt.
//!
//! A faction with controls adds them in its function here, with a button
//! action of its own in `ui.rs`.
//!
//! Bastion's power grid matters whatever is selected, so its control is a
//! button in the player's row of the top bar instead: the focus and the
//! share of the bonus reached. A click or B steps the focus.

use std::fmt::Write;

use bevy::prelude::*;
use sim::{CommandKind, Faction, GridFocus, PowerGrid, Sim};

use crate::Game;
use crate::select::{Selection, send};
use crate::ui::Control;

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

fn lattice(_panel: &mut ChildSpawnerCommands) {}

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
