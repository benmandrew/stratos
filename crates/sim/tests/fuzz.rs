//! Random command streams, with the invariants checked after every tick.
//! The streams include stale and invented handles, other players' units,
//! unknown unit types, points outside the map and non-finite numbers.
//! Structures come and go under moving units, and some move targets lie
//! inside a closed box of structures, so they cannot be reached. Units of
//! every roster type fight each other; attack orders name stale, invented,
//! own and other players' units.

use std::sync::Arc;

use proptest::prelude::*;
use sim::{Command, CommandKind, Heightmap, Sim, StructureHandle, UnitHandle, UnitTypeId, Vec2};

const TICKS: u32 = 80;
const MAP_SAMPLES: u32 = 33;

fn coord() -> impl Strategy<Value = f32> {
    prop_oneof![
        8 => -100.0f32..420.0,
        1 => Just(f32::NAN),
        1 => Just(f32::INFINITY),
        1 => Just(f32::NEG_INFINITY),
        1 => any::<f32>(),
    ]
}

fn point() -> impl Strategy<Value = Vec2> {
    (coord(), coord()).prop_map(|(x, y)| Vec2::new(x, y))
}

fn handle() -> impl Strategy<Value = UnitHandle> {
    (0u32..40, 0u32..4).prop_map(|(index, generation)| UnitHandle { index, generation })
}

/// Mostly near the closed box, so many targets cannot be reached.
fn target() -> impl Strategy<Value = Vec2> {
    prop_oneof![
        3 => point(),
        1 => (225.0f32..275.0, 225.0f32..275.0).prop_map(|(x, y)| Vec2::new(x, y)),
    ]
}

fn structure_handle() -> impl Strategy<Value = StructureHandle> {
    (0u32..12, 0u32..3).prop_map(|(index, generation)| StructureHandle { index, generation })
}

fn kind() -> impl Strategy<Value = CommandKind> {
    prop_oneof![
        3 => (point(), 0u8..24).prop_map(|(pos, t)| CommandKind::DebugSpawn {
            pos,
            unit_type: UnitTypeId(t),
        }),
        4 => (prop::collection::vec(handle(), 0..12), target())
            .prop_map(|(units, target)| CommandKind::Move { units, target }),
        2 => (prop::collection::vec(handle(), 0..12), target())
            .prop_map(|(units, target)| CommandKind::AttackMove { units, target }),
        2 => (prop::collection::vec(handle(), 0..12), handle())
            .prop_map(|(units, target)| CommandKind::Attack { units, target }),
        1 => prop::collection::vec(handle(), 0..4)
            .prop_map(|units| CommandKind::DebugKill { units }),
        1 => (point(), (coord(), coord())).prop_map(|(pos, (w, h))| {
            CommandKind::DebugPlaceStructure { pos, size: Vec2::new(w * 0.2, h * 0.2) }
        }),
        1 => prop::collection::vec(structure_handle(), 0..3)
            .prop_map(|structures| CommandKind::DebugRemoveStructure { structures }),
    ]
}

/// A closed box of structures round (250, 250), placed by player 4 so the
/// random removals never name it.
fn walls() -> Vec<Command> {
    [
        (Vec2::new(250.0, 210.0), Vec2::new(100.0, 10.0)),
        (Vec2::new(250.0, 290.0), Vec2::new(100.0, 10.0)),
        (Vec2::new(205.0, 250.0), Vec2::new(10.0, 70.0)),
        (Vec2::new(295.0, 250.0), Vec2::new(10.0, 70.0)),
    ]
    .into_iter()
    .enumerate()
    .map(|(seq, (pos, size))| Command {
        tick: 0,
        player: 4,
        seq: seq as u32,
        kind: CommandKind::DebugPlaceStructure { pos, size },
    })
    .collect()
}

fn commands() -> impl Strategy<Value = Vec<Command>> {
    // Random commands start at tick 1, after the box is in place.
    prop::collection::vec((1..TICKS, 0u8..4, kind()), 0..200).prop_map(|cmds| {
        let mut out = walls();
        out.extend(
            cmds.into_iter()
                .enumerate()
                .map(|(seq, (tick, player, kind))| Command {
                    tick,
                    player,
                    seq: seq as u32,
                    kind,
                }),
        );
        out
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn invariants_hold_every_tick(seed in any::<u64>(), cmds in commands()) {
        let map = Arc::new(Heightmap::generate_test_map(seed, MAP_SAMPLES, MAP_SAMPLES));
        let mut a = Sim::new(seed, map.clone());
        let mut b = Sim::new(seed, map);
        for c in &cmds {
            a.insert_command(c.clone()).unwrap();
            b.insert_command(c.clone()).unwrap();
        }

        for _ in 0..TICKS {
            let hash = a.tick();
            if let Err(e) = a.check_invariants() {
                return Err(TestCaseError::fail(format!("tick {}: {e}", a.current_tick() - 1)));
            }
            // A second run of the same log keeps step.
            prop_assert_eq!(hash, b.tick());
        }

        // Every finite spawn of a known type applies, and every death
        // leaves a wreck.
        let spawns = cmds
            .iter()
            .filter(|c| matches!(
                &c.kind,
                CommandKind::DebugSpawn { pos, unit_type }
                    if pos.is_finite() && unit_type.get().is_some()
            ))
            .count() as u64;
        let stats = a.stats();
        prop_assert_eq!(stats.spawned, spawns);
        prop_assert_eq!(a.wrecks().len() as u64, stats.died);
        prop_assert_eq!(a.units().len() as u64, stats.spawned - stats.died);
        prop_assert!(stats.structures_placed >= 4, "the box was placed");
    }
}
