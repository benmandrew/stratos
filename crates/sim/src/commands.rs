//! Player commands and the command log.
//!
//! The log holds every player's commands, the AI's included, ordered by
//! (tick, player, sequence). Replaying the same log from the same seed
//! gives the same match. Commands are untrusted input: a command that names
//! a dead unit, another player's unit or a non-finite point is ignored, in
//! whole or in part, and never panics.

use crate::math::Vec2;
use crate::structures::StructureHandle;
use crate::unit_types::UnitTypeId;
use crate::units::UnitHandle;

#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    /// The tick in which phase 1 applies the command.
    pub tick: u32,
    pub player: u8,
    /// Orders one player's commands within a tick. The issuer assigns it.
    pub seq: u32,
    pub kind: CommandKind,
}

impl Command {
    pub fn sort_key(&self) -> (u32, u8, u32) {
        (self.tick, self.player, self.seq)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum CommandKind {
    /// Send units to a point. The land units form one group and the air
    /// units another; each group keeps a formation around the point and
    /// moves at its slowest member's speed. Land units path round
    /// obstacles; if the point cannot be reached they go as near as they
    /// can. Units the player does not own, and handles that do not
    /// resolve, are skipped. A point outside the map is clamped to its
    /// edge.
    Move {
        units: Vec<UnitHandle>,
        target: Vec2,
    },
    /// As [`Move`](Self::Move), but land units stop to fight enemies they
    /// meet within weapon range, and go on once none are left in range.
    /// Armed aircraft turn to engage what their weapons find.
    AttackMove {
        units: Vec<UnitHandle>,
        target: Vec2,
    },
    /// Close in on one enemy unit and fire at it. The units move towards
    /// it until it is in range of a weapon that can hit it, and follow it
    /// if it moves. Weapons that cannot hit it fire at will. Ignored if
    /// the target is dead, stale or the player's own; the units stop when
    /// it dies.
    Attack {
        units: Vec<UnitHandle>,
        target: UnitHandle,
    },
    /// Debug: spawn one unit of a type for the player at a point, clamped
    /// to the map. A land unit on a cell it cannot stand in moves to the
    /// nearest one it can. An unknown type is ignored.
    DebugSpawn { pos: Vec2, unit_type: UnitTypeId },
    /// Debug: destroy units the player owns. Each leaves a wreck.
    DebugKill { units: Vec<UnitHandle> },
    /// Debug: place a structure for the player, centred on `pos`, of
    /// `size` metres rounded to whole navigation cells (1 to 32 cells a
    /// side). Refused if it would overlap another structure. Land units
    /// under it move to the nearest open cell.
    DebugPlaceStructure { pos: Vec2, size: Vec2 },
    /// Debug: remove structures the player owns.
    DebugRemoveStructure { structures: Vec<StructureHandle> },
}

/// A command arrived for a tick the simulation has already run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LateCommand {
    pub command_tick: u32,
    pub current_tick: u32,
}

impl std::fmt::Display for LateCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "command for tick {} arrived at tick {}",
            self.command_tick, self.current_tick
        )
    }
}

impl std::error::Error for LateCommand {}

/// Commands sorted by (tick, player, sequence). Commands with equal keys
/// keep the order they were inserted in.
#[derive(Clone, Debug, Default)]
pub struct CommandLog {
    commands: Vec<Command>,
}

impl CommandLog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.commands.len()
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    pub fn as_slice(&self) -> &[Command] {
        &self.commands
    }

    /// Inserts a command at its sorted position. Appending in order is
    /// cheap; inserting into the past shifts later entries.
    pub fn insert(&mut self, cmd: Command) {
        let key = cmd.sort_key();
        let at = self.commands.partition_point(|c| c.sort_key() <= key);
        self.commands.insert(at, cmd);
    }

    /// The commands for one tick, in order.
    pub fn for_tick(&self, tick: u32) -> &[Command] {
        let start = self.commands.partition_point(|c| c.tick < tick);
        let end = start + self.commands[start..].partition_point(|c| c.tick == tick);
        &self.commands[start..end]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spawn(tick: u32, player: u8, seq: u32) -> Command {
        Command {
            tick,
            player,
            seq,
            kind: CommandKind::DebugSpawn {
                pos: Vec2::new(seq as f32, 0.0),
                unit_type: UnitTypeId::LIGHT_TANK,
            },
        }
    }

    #[test]
    fn sorted_insert_and_lookup() {
        let mut log = CommandLog::new();
        for c in [
            spawn(2, 1, 0),
            spawn(1, 0, 1),
            spawn(2, 0, 0),
            spawn(1, 0, 0),
            spawn(5, 0, 0),
        ] {
            log.insert(c);
        }
        let keys: Vec<_> = log.as_slice().iter().map(Command::sort_key).collect();
        assert_eq!(
            keys,
            [(1, 0, 0), (1, 0, 1), (2, 0, 0), (2, 1, 0), (5, 0, 0)]
        );
        assert_eq!(log.for_tick(1).len(), 2);
        assert_eq!(log.for_tick(2).len(), 2);
        assert!(log.for_tick(3).is_empty());
        assert_eq!(log.for_tick(5).len(), 1);
        assert!(log.for_tick(9).is_empty());
    }
}
