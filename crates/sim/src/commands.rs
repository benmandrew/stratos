//! Player commands and the command log.
//!
//! The log holds every player's commands, the AI's included, ordered by
//! (tick, player, sequence). Replaying the same log from the same seed
//! gives the same match. Commands are untrusted input: a command that names
//! a dead unit, another player's unit or a non-finite point is ignored, in
//! whole or in part, and never panics.

use crate::bastion::GridFocus;
use crate::groups::WaypointKind;
use crate::math::Vec2;
use crate::structure_types::StructureTypeId;
use crate::structures::StructureHandle;
use crate::unit_types::UnitTypeId;
use crate::units::{Target, UnitHandle};
use crate::view::BlipKey;
use crate::wrecks::WreckHandle;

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
    /// Close in on one enemy unit or structure and fire at it. The units
    /// move towards it until it is in range of a weapon that can hit it,
    /// and follow a unit if it moves. Weapons that cannot hit it fire at
    /// will. Ignored if the target is dead, stale, the player's own or
    /// unknown to the player; the units stop when it dies, or when the
    /// player loses it: a unit off radar and out of vision, or a structure
    /// undetected and not remembered. Move orders clear engineers' jobs.
    Attack {
        units: Vec<UnitHandle>,
        target: Target,
    },
    /// As [`Attack`](Self::Attack), on the enemy the player knows by a
    /// blip key ([`Blip::key`](crate::Blip::key)). Weapons that fire on
    /// radar fire on it; the others hold fire, and their units close in,
    /// until it is in vision. The order goes on once vision identifies
    /// it. Ignored if no enemy the player detects has the key.
    AttackBlip {
        units: Vec<UnitHandle>,
        blip: BlipKey,
    },
    /// Stop: clear move orders and engineers' jobs, and with them queued
    /// waypoints, patrols, guard orders and return fire.
    Stop { units: Vec<UnitHandle> },
    /// A move, attack-move or patrol waypoint. Without `queue` it replaces
    /// the units' orders, as [`Move`](Self::Move) and
    /// [`AttackMove`](Self::AttackMove) do. With `queue` it goes after the
    /// waypoints the units' groups already have, and the members of a
    /// group go through them together: a group moves on to its next
    /// waypoint once every member has reached its slot, or
    /// [`WAYPOINT_WAIT_TICKS`](crate::orders::WAYPOINT_WAIT_TICKS) after
    /// the first did. Units without waypoints start a plan with this one.
    /// Engineers with jobs ignore queued waypoints.
    ///
    /// A patrol goes round its points without end, fighting as
    /// attack-move does: from where the group stands, or from its last
    /// waypoint if queued after others, to each patrol point in turn and
    /// back. Further queued patrol points join the loop; queued moves
    /// after a patrol are ignored. `facing`, in radians, sets the
    /// formation's facing at the point; otherwise the formation faces the
    /// way it came. A non-finite facing counts as none.
    Waypoint {
        units: Vec<UnitHandle>,
        target: Vec2,
        kind: WaypointKind,
        queue: bool,
        facing: Option<f32>,
    },
    /// As [`Waypoint`](Self::Waypoint), but on foot: Lattice's units do
    /// not take rail, however long the way. The same as `Waypoint` for
    /// other factions.
    March {
        units: Vec<UnitHandle>,
        target: Vec2,
        kind: WaypointKind,
        queue: bool,
        facing: Option<f32>,
    },
    /// Guard one of the player's own units or structures: the units
    /// follow it, and fight enemies that come near it or attack it,
    /// returning to it afterwards. Aircraft circle it. Ignored if the
    /// target is dead, stale or not the player's; a unit does not guard
    /// itself. The order ends when the guarded unit or structure dies.
    Guard {
        units: Vec<UnitHandle>,
        target: Target,
    },
    /// Engineers build a structure of a type centred on `pos`, after the
    /// jobs they hold if `queue` is set, otherwise instead of them.
    /// Extractors snap to the nearest deposit within
    /// [`DEPOSIT_SNAP_M`](crate::sim::DEPOSIT_SNAP_M). Refused if the type
    /// is not buildable or is another faction's, the footprint is
    /// off the map, on blocked terrain, over another structure or (for
    /// anything but an extractor) over a deposit, or the player is at the structure cap. Engineers of a
    /// lower tier than the type are skipped. Engineers given the same
    /// build co-build it.
    Build {
        units: Vec<UnitHandle>,
        structure_type: StructureTypeId,
        pos: Vec2,
        queue: bool,
    },
    /// Engineers repair a unit or structure of the player's, or help build
    /// an unfinished one.
    Repair {
        units: Vec<UnitHandle>,
        target: Target,
        queue: bool,
    },
    /// Engineers reclaim a wreck's mass.
    Reclaim {
        units: Vec<UnitHandle>,
        wreck: WreckHandle,
        queue: bool,
    },
    /// Engineers reclaim every wreck within `radius` metres of `centre`
    /// (at most [`MAX_AREA_RADIUS_M`](crate::sim::MAX_AREA_RADIUS_M)).
    AreaReclaim {
        units: Vec<UnitHandle>,
        centre: Vec2,
        radius: f32,
        queue: bool,
    },
    /// Engineers patrol between where each stands and `to`, reclaiming
    /// wrecks they pass.
    PatrolReclaim {
        units: Vec<UnitHandle>,
        to: Vec2,
        queue: bool,
    },
    /// Add `count` units of a type to the queue of the factory group of
    /// each listed factory, spread over the groups: each item goes to the
    /// group with the fewest queued items whose factories can build the
    /// type's layer, ties to the lower group ID. Groups are capped at
    /// [`MAX_QUEUE`](crate::factories::MAX_QUEUE) items. A type that is not
    /// the player's faction's is ignored.
    QueueUnits {
        factories: Vec<StructureHandle>,
        unit_type: UnitTypeId,
        count: u32,
    },
    /// Remove up to `count` units of a type from the back of the listed
    /// factories' group queues.
    DequeueUnits {
        factories: Vec<StructureHandle>,
        unit_type: UnitTypeId,
        count: u32,
    },
    /// Turn repeat on or off for the listed factories' groups.
    SetRepeat {
        factories: Vec<StructureHandle>,
        repeat: bool,
    },
    /// Put the listed factories in one new group, whose queue joins their
    /// old groups' queues in group order.
    GroupFactories { factories: Vec<StructureHandle> },
    /// Move the listed factories into the group of `group_of`.
    JoinGroup {
        factories: Vec<StructureHandle>,
        group_of: StructureHandle,
    },
    /// Give each listed factory a group of its own, with an empty queue.
    LeaveGroup { factories: Vec<StructureHandle> },
    /// Set where the listed factories send new units.
    SetRally {
        structures: Vec<StructureHandle>,
        pos: Vec2,
    },
    /// Upgrade the listed factories and extractors to their next tier. A
    /// busy factory finishes its current unit first. An upgrade to a
    /// type that is not the player's faction's is ignored.
    Upgrade { structures: Vec<StructureHandle> },
    /// For each listed structure: remove it if unfinished, else stop its
    /// upgrade, else drop the unit its factory is building. The resources
    /// spent come back, up to the caps.
    Cancel { structures: Vec<StructureHandle> },
    /// Land units board one of the player's transports. Units that
    /// cannot board (aircraft, the commander, units too large) are
    /// skipped, and units beyond the transport's free slots are left out,
    /// in row order. The rest walk together to their centre and wait; the
    /// transport flies there, sets down and takes them on. With `queue`
    /// the load goes after the transport's other jobs, otherwise instead
    /// of them. See [`transports`](crate::transports).
    Load {
        units: Vec<UnitHandle>,
        transport: UnitHandle,
        queue: bool,
    },
    /// Transports set down near `pos` and put their passengers down round
    /// it, on ground each can reach from there. Without `queue`,
    /// transports with no passengers ignore it.
    Unload {
        transports: Vec<UnitHandle>,
        pos: Vec2,
        queue: bool,
    },
    /// Transports ferry units sent to them from `pickup` to `dropoff`
    /// without end, in place of their other jobs.
    Ferry {
        transports: Vec<UnitHandle>,
        pickup: Vec2,
        dropoff: Vec2,
    },
    /// Land units go to the pick-up point of a transport's ferry route
    /// and wait there to board it, or any of the player's transports
    /// ferrying from there. Ignored if the transport has no ferry route.
    SendToFerry {
        units: Vec<UnitHandle>,
        transport: UnitHandle,
    },
    /// Set where the player's power grid sends surplus energy, from this
    /// tick on. Ignored if the player is not Bastion.
    SetGridFocus { focus: GridFocus },
    /// Units fuse into the next type of their line: they part into sets of
    /// four of one type, or twelve T3 land units, and each set gathers and
    /// fuses. Units left over are left alone. See [`crate::brood`].
    Fuse { units: Vec<UnitHandle> },
    /// The groups of the listed nests fuse their units at the rally point
    /// up to `tier`; below 2 turns it off.
    SetAutoFuse {
        factories: Vec<StructureHandle>,
        tier: u8,
    },
    /// Debug: place a finished structure of a type for the player, centred
    /// on `pos`, with the same checks as [`Build`](Self::Build) but no
    /// engineer, cost or tier.
    DebugStructure {
        structure_type: StructureTypeId,
        pos: Vec2,
    },
    /// Debug: spawn one unit of a type for the player at a point, clamped
    /// to the map. A land unit on a cell it cannot stand in moves to the
    /// nearest one it can. An unknown type is ignored.
    DebugSpawn { pos: Vec2, unit_type: UnitTypeId },
    /// Debug: destroy units the player owns. Each leaves a wreck.
    DebugKill { units: Vec<UnitHandle> },
    /// Debug: place an obstacle for the player, centred on `pos`, of
    /// `size` metres rounded to whole navigation cells (1 to 32 cells a
    /// side). Refused if it would overlap another structure. Land units
    /// under it move to the nearest open cell. Obstacles cannot be hit.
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
    pub(crate) commands: Vec<Command>,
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
