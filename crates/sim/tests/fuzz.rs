//! Random command streams, with the invariants checked after every tick.
//! The streams include stale and invented handles, other players' units,
//! points outside the map and non-finite numbers.

use std::sync::Arc;

use proptest::prelude::*;
use sim::{Command, CommandKind, Heightmap, Sim, UnitHandle, Vec2};

const TICKS: u32 = 40;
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

fn kind() -> impl Strategy<Value = CommandKind> {
    prop_oneof![
        3 => point().prop_map(|pos| CommandKind::DebugSpawn { pos }),
        3 => (prop::collection::vec(handle(), 0..8), point())
            .prop_map(|(units, target)| CommandKind::Move { units, target }),
        1 => prop::collection::vec(handle(), 0..4)
            .prop_map(|units| CommandKind::DebugKill { units }),
    ]
}

fn commands() -> impl Strategy<Value = Vec<Command>> {
    prop::collection::vec((0..TICKS, 0u8..4, kind()), 0..200).prop_map(|cmds| {
        cmds.into_iter()
            .enumerate()
            .map(|(seq, (tick, player, kind))| Command {
                tick,
                player,
                seq: seq as u32,
                kind,
            })
            .collect()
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

        // Every finite spawn applies; deaths cannot exceed kill requests.
        let spawns = cmds
            .iter()
            .filter(|c| matches!(&c.kind, CommandKind::DebugSpawn { pos } if pos.is_finite()))
            .count() as u64;
        let kill_requests: usize = cmds
            .iter()
            .map(|c| match &c.kind {
                CommandKind::DebugKill { units } => units.len(),
                _ => 0,
            })
            .sum();
        let stats = a.stats();
        prop_assert_eq!(stats.spawned, spawns);
        prop_assert!(stats.died <= kill_requests as u64);
        prop_assert_eq!(a.units().len() as u64, stats.spawned - stats.died);
    }
}
