//! Each faction's own controls: a row at the end of the engineers' build
//! menu and of the factory panel, filled when either is rebuilt.
//!
//! A faction with controls adds them in its function here, with a button
//! action of its own in `ui.rs`.

use bevy::prelude::*;
use sim::Faction;

/// Adds the controls of `faction` to the command panel.
pub fn spawn(panel: &mut ChildSpawnerCommands, faction: Faction) {
    match faction {
        Faction::Bastion => bastion(panel),
        Faction::Brood => brood(panel),
        Faction::Lattice => lattice(panel),
    }
}

fn bastion(_panel: &mut ChildSpawnerCommands) {}

fn brood(_panel: &mut ChildSpawnerCommands) {}

fn lattice(_panel: &mut ChildSpawnerCommands) {}
