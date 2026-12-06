//! The same seed and command log must give the same per-tick hashes, on
//! repeated runs and on any `rayon` thread count, with pathfinding,
//! structures, aircraft and full combat in play.

use std::sync::Arc;

use rayon::ThreadPoolBuilder;
use sim::rng::rand_u64;
use sim::{Command, CommandKind, Heightmap, Sim, StructureHandle, UnitHandle, UnitTypeId, Vec2};

const PLAYERS: u8 = 8;
const UNITS_PER_PLAYER: u32 = 500;
const TICKS: u32 = 300;
const MAP_SAMPLES: u32 = 201;

/// Unit types by spawn index: a mix of the roster, every weapon kind
/// included, one in five an aircraft.
const TYPES: [UnitTypeId; 10] = [
    UnitTypeId::LIGHT_TANK,
    UnitTypeId::MAIN_BATTLE_TANK,
    UnitTypeId::LIGHT_ARTILLERY,
    UnitTypeId::MOBILE_AA,
    UnitTypeId::MISSILE_LAUNCHER,
    UnitTypeId::ASSAULT_WALKER,
    UnitTypeId::SNIPER,
    UnitTypeId::GUNSHIP,
    UnitTypeId::LIGHT_BOMBER,
    UnitTypeId::MOBILE_FLAK,
];

/// A fixed log: spawns and two structures per player at tick 0, periodic
/// group moves, attack-moves and attacks, kills at tick 50 and respawns
/// into the freed slots at tick 60. Each player removes a structure at tick 100, and walls drop across
/// the map at tick 120 while groups are on the move, forcing replans.
/// Handles are worked out from the allocation order, so some later ones
/// are stale on purpose.
fn scenario_log(seed: u64) -> Vec<Command> {
    let extent = (MAP_SAMPLES - 1) as f32 * 10.0;
    let r = |tick: u32, entity: u64, stream: u64| rand_u64(seed, tick, entity, stream);
    let rf = |tick, entity, stream| sim::rng::unit_f32(r(tick, entity, stream));
    let mut log = Vec::new();
    let mut seqs = [0u32; PLAYERS as usize];
    let mut push = |tick: u32, player: u8, kind: CommandKind| {
        let seq = &mut seqs[player as usize];
        log.push(Command {
            tick,
            player,
            seq: *seq,
            kind,
        });
        *seq += 1;
    };

    for p in 0..PLAYERS {
        let base = Vec2::new(rf(0, p.into(), 1) * extent, rf(0, p.into(), 2) * extent);
        for i in 0..UNITS_PER_PLAYER {
            let e = u64::from(p) << 32 | u64::from(i);
            let off = Vec2::new(rf(0, e, 3) * 200.0 - 100.0, rf(0, e, 4) * 200.0 - 100.0);
            let unit_type = TYPES[i as usize % TYPES.len()];
            push(
                0,
                p,
                CommandKind::DebugSpawn {
                    pos: base + off,
                    unit_type,
                },
            );
        }
        for k in 0..2 {
            let pos = base + Vec2::new(150.0 * k as f32 - 75.0, 130.0);
            let size = Vec2::new(40.0, 30.0);
            push(0, p, CommandKind::DebugPlaceStructure { pos, size });
        }
    }

    let handle = |p: u8, i: u32, generation: u32| UnitHandle {
        index: u32::from(p) * UNITS_PER_PLAYER + i,
        generation,
    };
    for tick in (5..TICKS).step_by(25) {
        for p in 0..PLAYERS {
            for group in 0..10u32 {
                let e = u64::from(p) << 32 | u64::from(group);
                let target = Vec2::new(rf(tick, e, 5) * extent, rf(tick, e, 6) * extent);
                // Generation 1 handles only resolve after the respawn.
                let generation = (r(tick, e, 7) % 2) as u32;
                let units = (0..UNITS_PER_PLAYER / 10)
                    .map(|k| handle(p, group * (UNITS_PER_PLAYER / 10) + k, generation))
                    .collect();
                let kind = match r(tick, e, 8) % 3 {
                    0 => CommandKind::Move { units, target },
                    1 => CommandKind::AttackMove { units, target },
                    _ => {
                        // Another player's unit, which may be dead.
                        let q = (p + 1 + (r(tick, e, 9) % 7) as u8) % PLAYERS;
                        let target = handle(q, (r(tick, e, 10) % 50) as u32, 0);
                        CommandKind::Attack { units, target }
                    }
                };
                push(tick, p, kind);
            }
        }
    }

    for p in 0..PLAYERS {
        // Each player kills its first 50 units, one of them twice, and
        // tries to kill another player's unit.
        let mut units: Vec<_> = (0..50).map(|i| handle(p, i, 0)).collect();
        units.push(handle(p, 0, 0));
        units.push(handle((p + 1) % PLAYERS, 0, 0));
        push(50, p, CommandKind::DebugKill { units });
        for _ in 0..50 {
            push(
                60,
                p,
                CommandKind::DebugSpawn {
                    pos: Vec2::new(extent * 0.5, extent * 0.5),
                    unit_type: UnitTypeId::MAIN_BATTLE_TANK,
                },
            );
        }
        // Structures take slots in placement order: two per player. Some
        // may have been refused for overlapping, which makes these stale.
        let structures = vec![StructureHandle {
            index: u32::from(p) * 2 + 1,
            generation: 0,
        }];
        push(100, p, CommandKind::DebugRemoveStructure { structures });
    }
    for k in 0..4 {
        let x = extent * (0.2 + 0.2 * k as f32);
        let pos = Vec2::new(x, extent * 0.5);
        let size = Vec2::new(20.0, 300.0);
        push(120, k as u8, CommandKind::DebugPlaceStructure { pos, size });
    }
    log
}

fn run(seed: u64) -> Vec<u64> {
    let map = Arc::new(Heightmap::generate_test_map(seed, MAP_SAMPLES, MAP_SAMPLES));
    let mut sim = Sim::new(seed, map);
    for cmd in scenario_log(seed) {
        sim.insert_command(cmd).unwrap();
    }
    let hashes = (0..TICKS).map(|_| sim.tick()).collect();
    sim.check_invariants().unwrap();
    let stats = sim.stats();
    assert!(stats.structures_placed >= u64::from(PLAYERS) + 4);
    assert!(stats.structures_removed > 0);
    assert!(sim.groups().as_slice().iter().any(|g| !g.routes.is_empty()));
    // The debug kills, and more in combat.
    assert!(stats.died > u64::from(PLAYERS) * 50 + 100, "{stats:?}");
    assert_eq!(
        stats.spawned,
        u64::from(PLAYERS) * (u64::from(UNITS_PER_PLAYER) + 50)
    );
    assert!(stats.shots > 1_000, "{stats:?}");
    assert_eq!(sim.wrecks().len() as u64, stats.died);
    hashes
}

#[test]
fn repeated_runs_match() {
    let a = run(12345);
    let b = run(12345);
    assert_eq!(a, b);
    // The hash tracks the state: it changes from tick to tick, and with
    // the seed.
    assert!(a.windows(2).all(|w| w[0] != w[1]));
    assert_ne!(a, run(54321));
}

#[test]
fn thread_counts_match() {
    let in_pool = |threads| {
        ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| run(777))
    };
    let one = in_pool(1);
    let eight = in_pool(8);
    assert_eq!(one, eight);
}
