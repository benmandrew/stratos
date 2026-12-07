//! The same seed and command log must give the same per-tick hashes, on
//! repeated runs and on any `rayon` thread count, with pathfinding,
//! structures, aircraft, full combat and the economy in play: engineers
//! build, repair and reclaim, factories produce, repeat and upgrade,
//! radar and scouts feed every player's intel, shields and long-range
//! artillery stand in every base, and one player loses its commander and
//! its base goes down.

use std::sync::Arc;

use rayon::ThreadPoolBuilder;
use sim::rng::rand_u64;
use sim::{
    Command, CommandKind, Heightmap, LoadError, MapInfo, MapSpec, Playback, Recorder, Replay,
    SaveInfo, Sim, StructureHandle, StructureTypeId, Target, UnitHandle, UnitTypeId, Vec2,
};

const PLAYERS: u8 = 8;
const UNITS_PER_PLAYER: u32 = 500;
/// Tick-0 unit slots per player: the commander, then the army.
const SLOTS_PER_PLAYER: u32 = UNITS_PER_PLAYER + 1;
const TICKS: u32 = 300;
const MAP_SAMPLES: u32 = 201;
/// The player whose commander dies, and when.
const LOSER: u8 = 7;
const DEFEAT_TICK: u32 = 150;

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

/// A fixed log: a commander, spawns and two structures per player at
/// tick 0, periodic
/// group moves, attack-moves and attacks, kills at tick 50 and respawns
/// into the freed slots at tick 60. Each player removes a structure at tick 100, and walls drop across
/// the map at tick 120 while groups are on the move, forcing replans.
/// Handles are worked out from the allocation order, so some later ones
/// are stale on purpose.
fn base(seed: u64, p: u8) -> Vec2 {
    let extent = (MAP_SAMPLES - 1) as f32 * 10.0;
    let rf = |stream| sim::rng::unit_f32(rand_u64(seed, 0, p.into(), stream));
    Vec2::new(rf(1) * extent, rf(2) * extent)
}

/// Snaps a point to the 10 m grid, inside the map.
fn snap(p: Vec2) -> Vec2 {
    let extent = (MAP_SAMPLES - 1) as f32 * 10.0;
    let p = p.clamp(
        Vec2::new(30.0, 30.0),
        Vec2::new(extent - 30.0, extent - 30.0),
    );
    Vec2::new((p.x / 10.0).round() * 10.0, (p.y / 10.0).round() * 10.0)
}

/// Two deposits beside each player's base.
fn map_info(seed: u64) -> Arc<MapInfo> {
    let mut deposits = Vec::new();
    for p in 0..PLAYERS {
        let b = base(seed, p);
        deposits.push(snap(b + Vec2::new(-150.0, -150.0)));
        deposits.push(snap(b + Vec2::new(-150.0, -250.0)));
    }
    Arc::new(MapInfo {
        starts: (0..PLAYERS).map(|p| base(seed, p)).collect(),
        deposits,
    })
}

/// Player `p`'s commander, the first unit it spawns at tick 0.
fn commander(p: u8) -> UnitHandle {
    UnitHandle {
        index: u32::from(p) * SLOTS_PER_PLAYER,
        generation: 0,
    }
}

/// Each player's economy: at tick 1 three engineers (unit slots after the
/// tick-0 spawns, unless a death frees one sooner), a land factory and a
/// generator (structure slots after the blocks); then builds, a factory
/// queue on repeat with a rally point, a shield and a long-range gun, an
/// upgrade, repairs and an area reclaim. The commander of [`LOSER`] dies
/// at [`DEFEAT_TICK`], unless combat killed it first.
fn economy_log(seed: u64, push: &mut impl FnMut(u32, u8, CommandKind)) {
    let extent = (MAP_SAMPLES - 1) as f32 * 10.0;
    let engineers = |p: u8| -> Vec<UnitHandle> {
        (0..3)
            .map(|k| UnitHandle {
                index: u32::from(PLAYERS) * SLOTS_PER_PLAYER + u32::from(p) * 3 + k,
                generation: 0,
            })
            .collect()
    };
    let factory = |p: u8| StructureHandle {
        index: 2 * u32::from(PLAYERS) + 2 * u32::from(p),
        generation: 0,
    };
    for p in 0..PLAYERS {
        let b = base(seed, p);
        for t in [
            UnitTypeId::ENGINEER_T1,
            UnitTypeId::ENGINEER_T2,
            UnitTypeId::ENGINEER_T3,
        ] {
            let pos = b + Vec2::new(0.0, -150.0);
            push(1, p, CommandKind::DebugSpawn { pos, unit_type: t });
        }
        for (t, off) in [
            (StructureTypeId::LAND_FACTORY_T1, Vec2::new(0.0, -260.0)),
            (
                StructureTypeId::ENERGY_GENERATOR_T3,
                Vec2::new(150.0, -260.0),
            ),
        ] {
            let pos = snap(b + off);
            push(
                1,
                p,
                CommandKind::DebugStructure {
                    structure_type: t,
                    pos,
                },
            );
        }
        let builds = [
            (
                StructureTypeId::MASS_EXTRACTOR_T1,
                snap(b + Vec2::new(-150.0, -150.0)),
            ),
            (
                StructureTypeId::MASS_EXTRACTOR_T1,
                snap(b + Vec2::new(-150.0, -250.0)),
            ),
            (
                StructureTypeId::ENERGY_GENERATOR_T1,
                snap(b + Vec2::new(100.0, -150.0)),
            ),
            (
                StructureTypeId::POINT_DEFENCE_T2,
                snap(b + Vec2::new(-60.0, -340.0)),
            ),
            (
                StructureTypeId::MASS_STORAGE,
                snap(b + Vec2::new(60.0, -340.0)),
            ),
        ];
        for (k, (t, pos)) in builds.into_iter().enumerate() {
            push(
                2,
                p,
                CommandKind::Build {
                    units: engineers(p),
                    structure_type: t,
                    pos,
                    queue: k > 0,
                },
            );
        }
        let f = vec![factory(p)];
        for (t, count) in [(UnitTypeId::LIGHT_TANK, 3), (UnitTypeId::ENGINEER_T1, 1)] {
            push(
                2,
                p,
                CommandKind::QueueUnits {
                    factories: f.clone(),
                    unit_type: t,
                    count,
                },
            );
        }
        push(
            2,
            p,
            CommandKind::SetRepeat {
                factories: f.clone(),
                repeat: true,
            },
        );
        push(
            2,
            p,
            CommandKind::SetRally {
                structures: f.clone(),
                pos: b,
            },
        );
        // Intel: a radar, a scout and an air scout.
        push(
            3,
            p,
            CommandKind::DebugStructure {
                structure_type: StructureTypeId::RADAR_T2,
                pos: snap(b + Vec2::new(-150.0, -360.0)),
            },
        );
        for unit_type in [UnitTypeId::SCOUT, UnitTypeId::AIR_SCOUT] {
            let pos = b + Vec2::new(0.0, -200.0);
            push(3, p, CommandKind::DebugSpawn { pos, unit_type });
        }
        // Strategic weapons: a shield over the base and a long-range gun.
        for (t, off) in [
            (StructureTypeId::SHIELD_GENERATOR, Vec2::new(0.0, -40.0)),
            (StructureTypeId::ARTILLERY_T3, Vec2::new(-260.0, -60.0)),
        ] {
            push(
                3,
                p,
                CommandKind::DebugStructure {
                    structure_type: t,
                    pos: snap(b + off),
                },
            );
        }
        if p == LOSER {
            push(
                DEFEAT_TICK,
                p,
                CommandKind::DebugKill {
                    units: vec![commander(p)],
                },
            );
        }
        push(
            150,
            p,
            CommandKind::Upgrade {
                structures: f.clone(),
            },
        );
        push(
            160,
            p,
            CommandKind::Repair {
                units: engineers(p),
                target: Target::Structure(factory(p)),
                queue: true,
            },
        );
        push(
            200,
            p,
            CommandKind::AreaReclaim {
                units: engineers(p),
                centre: Vec2::new(extent * 0.5, extent * 0.5),
                radius: 500.0,
                queue: true,
            },
        );
    }
}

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
        let base = base(seed, p);
        push(
            0,
            p,
            CommandKind::DebugSpawn {
                pos: base + Vec2::new(0.0, -100.0),
                unit_type: UnitTypeId::COMMANDER,
            },
        );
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
        index: u32::from(p) * SLOTS_PER_PLAYER + 1 + i,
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
                        CommandKind::Attack {
                            units,
                            target: sim::Target::Unit(target),
                        }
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
    economy_log(seed, &mut push);
    log
}

/// The scenario's simulation before its first tick, with the whole log
/// in place.
fn scenario(seed: u64) -> Sim {
    let map = Arc::new(Heightmap::generate_test_map(seed, MAP_SAMPLES, MAP_SAMPLES));
    let mut sim = Sim::with_map(seed, map, map_info(seed));
    sim.set_map_spec(MapSpec::TestMap {
        seed,
        cols: MAP_SAMPLES,
        rows: MAP_SAMPLES,
    });
    for cmd in scenario_log(seed) {
        sim.insert_command(cmd).unwrap();
    }
    sim
}

fn run(seed: u64) -> Vec<u64> {
    let mut sim = scenario(seed);
    let hashes = (0..TICKS).map(|_| sim.tick()).collect();
    sim.check_invariants().unwrap();
    let stats = sim.stats();
    assert!(stats.structures_placed >= u64::from(PLAYERS) + 4);
    assert!(stats.structures_removed > 0);
    assert!(sim.groups().as_slice().iter().any(|g| !g.routes.is_empty()));
    // The debug kills, and more in combat.
    assert!(stats.died > u64::from(PLAYERS) * 50 + 100, "{stats:?}");
    // Debug spawns by tick. Combat may kill a commander, and a defeated
    // player's later commands are ignored.
    let m = sim.match_state();
    let spawns = [(0, SLOTS_PER_PLAYER), (1, 3), (3, 2), (60, 50)];
    let expected: u64 = (0..PLAYERS)
        .flat_map(|p| spawns.map(|(t, n)| (p, t, n)))
        .filter(|&(p, t, _)| m.defeated_at(p).is_none_or(|d| d >= t))
        .map(|(_, _, n)| u64::from(n))
        .sum();
    assert_eq!(stats.spawned, expected + stats.produced);
    assert!(stats.produced > 0, "{stats:?}");
    assert!(stats.shots > 1_000, "{stats:?}");
    assert_eq!(
        sim.wrecks().len() as u64,
        stats.wrecks_created - stats.wrecks_removed
    );
    // Aircraft still falling leave their wrecks when they land.
    assert_eq!(
        stats.wrecks_created + sim.falls().len() as u64,
        stats.died + stats.structures_destroyed
    );
    // Engineers built extractors for some players.
    let earning = (0..PLAYERS)
        .filter(|&p| sim.economy().player(p).unwrap().mass_income > 1.0)
        .count();
    assert!(earning > 0, "no extractor was built");
    // Radar runs, and players remember structures they have seen.
    let intel = sim.intel();
    assert!((0..PLAYERS).any(|p| sim.economy().player(p).unwrap().energy_upkeep > 0.0));
    assert!((0..PLAYERS).any(|p| !intel.ghosts(p).is_empty()));
    assert!((0..PLAYERS).any(|p| !sim.view_for(p).blips().is_empty()));
    // The loser's base went down; the rest stand.
    assert!(m.defeated_at(LOSER).is_some_and(|d| d <= DEFEAT_TICK));
    let e = sim.economy().player(LOSER).unwrap();
    assert_eq!((e.units, e.structures), (0, 0));
    assert!(m.standing().count() >= 2);
    assert!(m.result().is_none());
    // Shields and long-range guns stood in the bases, and the guns, which
    // shell structures first, wore shields down.
    let st = sim.structures();
    let pool = StructureTypeId::SHIELD_GENERATOR
        .def()
        .shield
        .unwrap()
        .health;
    let shields: Vec<_> = (0..st.len())
        .filter(|&j| st.types()[j] == StructureTypeId::SHIELD_GENERATOR)
        .map(|j| st.shields()[j])
        .collect();
    assert!(!shields.is_empty(), "no shield generator");
    assert!(shields.iter().any(|s| s.hp < pool), "{shields:?}");
    assert!(
        (0..st.len()).any(|j| st.types()[j] == StructureTypeId::ARTILLERY_T3),
        "no long-range gun"
    );
    hashes
}

#[test]
fn repeated_runs_match() {
    test_cache::once("repeated_runs_match", || {
        let a = run(12345);
        let b = run(12345);
        assert_eq!(a, b);
        // The hash tracks the state: it changes from tick to tick, and with
        // the seed.
        assert!(a.windows(2).all(|w| w[0] != w[1]));
        assert_ne!(a, run(54321));
        String::new()
    });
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

/// Ticks run without the state hash leave the same state as hashed ones:
/// a run that hashes only every 37th tick matches the full hash trail
/// there.
#[test]
fn unhashed_ticks_reach_the_same_state() {
    let seed = 2468;
    let mut hashed = scenario(seed);
    let hashes: Vec<u64> = (0..TICKS).map(|_| hashed.tick()).collect();
    let mut sim = scenario(seed);
    for (t, &h) in hashes.iter().enumerate() {
        if t % 37 == 36 {
            assert_eq!(sim.tick(), h, "tick {t}");
        } else {
            sim.tick_unhashed();
        }
    }
    assert_eq!(sim.state_hash(), hashed.state_hash());
}

/// Saves taken at several ticks load, save the same bytes again, and run
/// on with the same per-tick hashes as the uninterrupted run: in the
/// opening, in full combat with shots in flight, with shields down and
/// recharging, while the loser's base is going down, and with aircraft
/// falling.
#[test]
fn saves_continue_like_the_original() {
    test_cache::once("saves_continue_like_the_original", || {
        let seed = 2_024;
        let info = SaveInfo::default();
        let mut sim = scenario(seed);
        let at = [0, 1, 75, 155, 205, 270];
        let mut saves = Vec::new();
        let mut hashes = Vec::new();
        let (mut in_flight, mut recharging, mut mid_defeat) = (false, false, false);
        let mut mid_fall = false;
        while sim.current_tick() < TICKS {
            let t = sim.current_tick();
            if at.contains(&t) {
                in_flight |= sim.projectiles().len() > 100;
                mid_fall |= !sim.falls().is_empty();
                let st = sim.structures();
                // Shields first come up at about tick 200; one is knocked
                // down before 270.
                let shields = (0..st.len())
                    .filter(|&j| st.types()[j] == StructureTypeId::SHIELD_GENERATOR)
                    .map(|j| st.shields()[j])
                    .collect::<Vec<_>>();
                recharging |= t > 200
                    && shields.iter().any(|s| s.is_up())
                    && shields.iter().any(|s| !s.is_up() && s.down > 0);
                let e = sim.economy().player(LOSER).unwrap();
                mid_defeat |= sim.match_state().is_defeated(LOSER) && e.units + e.structures > 0;
                saves.push((t, sim.save(&info)));
            }
            hashes.push(sim.tick());
        }
        assert!(in_flight && mid_defeat, "{in_flight} {mid_defeat}");
        assert!(mid_fall, "no save caught an aircraft falling");
        assert!(recharging, "no save caught a shield down");
        for (t, bytes) in saves {
            let (mut b, _) = Sim::load(&bytes, None).unwrap();
            assert_eq!(b.current_tick(), t);
            assert_eq!(b.save(&info), bytes, "re-saving tick {t}");
            for k in t..TICKS {
                assert_eq!(b.tick(), hashes[k as usize], "saved at {t}, tick {k}");
            }
            b.check_invariants().unwrap();
        }
        String::new()
    });
}

/// Records the scenario, and returns the replay and its per-tick hashes.
fn recorded(seed: u64) -> (Replay, Vec<u64>) {
    let mut sim = scenario(seed);
    let mut rec = Recorder::new(&sim, &SaveInfo::default());
    let hashes = (0..TICKS)
        .map(|_| {
            let h = sim.tick();
            rec.record(&sim, h);
            h
        })
        .collect();
    (rec.replay(&sim), hashes)
}

#[test]
fn replays_reproduce_the_hash_trail_and_seek() {
    test_cache::once("replays_reproduce_the_hash_trail_and_seek", || {
        let (replay, hashes) = recorded(99);
        let bytes = replay.to_bytes();
        let back = Replay::from_bytes(&bytes).unwrap();
        assert_eq!(back.to_bytes(), bytes);
        assert_eq!((back.start_tick, back.end_tick), (0, TICKS));
        let check = Playback::new(back.clone()).unwrap().run_to_end();
        assert!(check.ok(), "{check:?}");
        // Seeking back loads the nearest save on the way and runs on.
        let mut p = Playback::with_snapshots(back, 100).unwrap();
        p.seek(250).unwrap();
        assert_eq!(p.step(), Some(hashes[250]));
        p.seek(120).unwrap();
        assert_eq!(p.sim().current_tick(), 120);
        assert_eq!(p.step(), Some(hashes[120]));
        p.seek(30).unwrap();
        assert_eq!(p.step(), Some(hashes[30]));
        p.seek(299).unwrap();
        assert_eq!(p.step(), Some(hashes[299]));
        assert!(p.at_end() && p.step().is_none());
        // A deflated save kept at ticks 0, 100 and 200.
        let (count, bytes) = p.snapshot_memory();
        assert!(count == 3 && bytes > 0, "{count} {bytes}");
        p.seek(0).unwrap();
        let check = p.run_to_end();
        assert!(check.ok(), "{check:?}");

        // A replay can start from a save: record from tick 150 of a loaded
        // game.
        let mut sim = scenario(99);
        while sim.current_tick() < 150 {
            sim.tick();
        }
        let (mut sim, _) = Sim::load(&sim.save(&SaveInfo::default()), None).unwrap();
        let mut rec = Recorder::new(&sim, &SaveInfo::default());
        while sim.current_tick() < TICKS {
            let h = sim.tick();
            rec.record(&sim, h);
        }
        let part = rec.replay(&sim);
        assert_eq!(part.start_tick, 150);
        let check = Playback::new(part).unwrap().run_to_end();
        assert!(check.ok(), "{check:?}");
        String::new()
    });
}

#[test]
fn tampering_is_caught_at_the_first_divergent_tick() {
    test_cache::once("tampering_is_caught_at_the_first_divergent_tick", || {
        let (replay, _) = recorded(99);
        // Move one of player 0's tick-60 spawns.
        let mut moved = replay.clone();
        let k = moved
            .commands
            .iter()
            .position(|c| c.tick == 60 && c.player == 0)
            .unwrap();
        let CommandKind::DebugSpawn { pos, .. } = &mut moved.commands[k].kind else {
            panic!("tick 60 holds spawns");
        };
        *pos += Vec2::new(150.0, 0.0);
        let check = Playback::new(moved).unwrap().run_to_end();
        assert_eq!(check.divergence.map(|d| d.tick), Some(60), "{check:?}");
        assert!(!check.ok());

        // Drop a command.
        let mut dropped = replay.clone();
        dropped.commands.remove(k);
        let check = Playback::new(dropped).unwrap().run_to_end();
        assert_eq!(check.divergence.map(|d| d.tick), Some(60));

        // A wrong hash in the trail.
        let mut trail = replay.clone();
        trail.trail[200] ^= 1;
        let check = Playback::new(trail).unwrap().run_to_end();
        assert_eq!(check.divergence.map(|d| d.tick), Some(200));
        // A wrong final hash.
        let mut last = replay;
        last.final_hash ^= 1 << 40;
        let check = Playback::new(last).unwrap().run_to_end();
        assert!(!check.ok());
        String::new()
    });
}

/// A replay written with other balance data is refused, not played into
/// a divergence: both its own header and its starting save carry the
/// fingerprint.
#[test]
fn replays_of_other_balance_data_are_refused() {
    let (replay, _) = recorded(5);
    let fingerprint = |b: &[u8]| u64::from_le_bytes(b[12..20].try_into().unwrap());
    let mut bytes = replay.to_bytes();
    assert_eq!(fingerprint(&bytes), sim::balance_fingerprint());
    assert_eq!(fingerprint(&replay.start), sim::balance_fingerprint());
    bytes[15] ^= 0x10;
    let e = Replay::from_bytes(&bytes).unwrap_err();
    assert!(matches!(e, LoadError::Fingerprint { .. }), "{e}");
    let mut old = replay;
    old.start[19] ^= 0x01;
    let e = Playback::new(old).err().unwrap();
    assert!(matches!(e, LoadError::Fingerprint { .. }), "{e}");
}
