//! Hand-made scenes for unit tests of the army layer.

use std::sync::Arc;

use sim::{
    Command, CommandKind, Faction, Heightmap, MapInfo, Sim, StructureTypeId as S, UnitTypeId as U,
    Vec2,
};

use crate::snapshot::{MapData, Snapshot};

pub(super) const HOME: Vec2 = Vec2::new(1_000.0, 1_000.0);
/// The one mass deposit.
pub(super) const DEPOSIT: Vec2 = Vec2::new(1_200.0, 1_000.0);
pub(super) const ENEMY: Vec2 = Vec2::new(9_000.0, 1_000.0);

pub(super) type Order = (u8, CommandKind);

pub(super) fn unit(player: u8, unit_type: U, pos: Vec2) -> Order {
    (player, CommandKind::DebugSpawn { pos, unit_type })
}

pub(super) fn structure(player: u8, structure_type: S, pos: Vec2) -> Order {
    let kind = CommandKind::DebugStructure {
        structure_type,
        pos,
    };
    (player, kind)
}

/// Units 20 m apart, in rows of 10.
pub(super) fn block(player: u8, unit_type: U, n: usize, pos: Vec2) -> Vec<Order> {
    (0..n)
        .map(|k| Vec2::new(20.0 * (k % 10) as f32, 20.0 * (k / 10) as f32))
        .map(|d| unit(player, unit_type, pos + d))
        .collect()
}

/// Player 0's view, at `tick`, of a flat map with both commanders and
/// `extra`, just over a second after they appear: long enough for
/// units to see each other and take targets. Both players are Bastion.
pub(super) fn view(tick: u32, extra: Vec<Order>) -> Snapshot {
    view_as(Faction::Bastion, tick, extra)
}

/// The same with player 0 playing `faction`.
pub(super) fn view_as(faction: Faction, tick: u32, extra: Vec<Order>) -> Snapshot {
    let info = MapInfo {
        starts: vec![HOME, ENEMY],
        deposits: vec![DEPOSIT],
    };
    let map = Arc::new(Heightmap::flat(1_001, 1_001));
    let mut sim = Sim::with_map(1, map, Arc::new(info));
    sim.set_faction(0, faction);
    let commanders = [unit(0, U::COMMANDER, HOME), unit(1, U::COMMANDER, ENEMY)];
    for (seq, (player, kind)) in commanders.into_iter().chain(extra).enumerate() {
        sim.insert_command(Command {
            tick: 0,
            player,
            seq: seq as u32,
            kind,
        })
        .unwrap();
    }
    for _ in 0..12 {
        sim.tick();
    }
    let view = sim.view_for(0);
    let mut s = Snapshot::capture(&view, Arc::new(MapData::from_view(&view)));
    s.tick = tick;
    s
}
