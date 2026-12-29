//! Random command streams, with the invariants checked after every tick.
//! The streams include stale and invented handles, other players' units,
//! unknown unit types, points outside the map and non-finite numbers.
//! Structures come and go under moving units, and some move targets lie
//! inside a closed box of structures, so they cannot be reached. Units of
//! every roster type fight each other; attack orders name stale, invented,
//! own and other players' units and structures. Engineers build, repair
//! and reclaim; factories queue, group, rally, upgrade and cancel, all
//! with the same kinds of bad input. The economy's invariants (stores in
//! their caps, progress in range, counts within the caps) are checked
//! with the rest, as are intel's (grids unchanged since their rebuild,
//! ghosts only of enemy structures) and the views' (only enemies in
//! vision, blips only on radar). Each player starts with a commander that
//! random kills often name, so players fall, their bases go down and
//! matches end; the match state (commander counts, defeats, the window,
//! the result) and every shield's state are checked too. The second run
//! of each stream is saved and loaded at a random tick, and must keep
//! step with the first.

use std::sync::Arc;

use proptest::prelude::*;
use sim::{
    Command, CommandKind, Faction, GridFocus, Heightmap, MapInfo, STRUCTURE_TYPES, SaveInfo, Sim,
    StructureHandle, StructureTypeId, Target, UNIT_TYPES, UnitHandle, UnitTypeId, Vec2,
    WaypointKind, WreckHandle,
};

const TICKS: u32 = 160;
const MAP_SAMPLES: u32 = 33;
/// Players 0 to 3: the last is Brood, whose raiders are the last units of
/// the opening.
const FACTIONS: [Faction; 4] = [
    Faction::Bastion,
    Faction::Bastion,
    Faction::Lattice,
    Faction::Brood,
];
/// The opening's raiders, in unit slots 16 to 23.
const RAIDERS: u32 = 8;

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
    (0u32..24, 0u32..3).prop_map(|(index, generation)| StructureHandle { index, generation })
}

fn structures() -> impl Strategy<Value = Vec<StructureHandle>> {
    prop::collection::vec(structure_handle(), 0..4)
}

fn units() -> impl Strategy<Value = Vec<UnitHandle>> {
    prop::collection::vec(handle(), 0..12)
}

fn any_target() -> impl Strategy<Value = Target> {
    prop_oneof![
        handle().prop_map(Target::Unit),
        structure_handle().prop_map(Target::Structure),
    ]
}

fn wreck() -> impl Strategy<Value = WreckHandle> {
    (0u32..20, 0u32..3).prop_map(|(index, generation)| WreckHandle { index, generation })
}

/// Mostly real structure types, some unknown.
fn structure_type() -> impl Strategy<Value = StructureTypeId> {
    prop_oneof![8 => 0u8..STRUCTURE_TYPES.len() as u8, 1 => any::<u8>()].prop_map(StructureTypeId)
}

/// Economy and building commands.
fn economy_kind() -> impl Strategy<Value = CommandKind> {
    prop_oneof![
        4 => (units(), structure_type(), target(), any::<bool>()).prop_map(
            |(units, structure_type, pos, queue)| CommandKind::Build {
                units,
                structure_type,
                pos,
                queue,
            }
        ),
        1 => (units(), any_target(), any::<bool>())
            .prop_map(|(units, target, queue)| CommandKind::Repair { units, target, queue }),
        1 => (units(), wreck(), any::<bool>())
            .prop_map(|(units, wreck, queue)| CommandKind::Reclaim { units, wreck, queue }),
        1 => (units(), point(), coord(), any::<bool>()).prop_map(
            |(units, centre, radius, queue)| CommandKind::AreaReclaim {
                units,
                centre,
                radius,
                queue,
            }
        ),
        1 => (units(), point(), any::<bool>())
            .prop_map(|(units, to, queue)| CommandKind::PatrolReclaim { units, to, queue }),
        1 => units().prop_map(|units| CommandKind::Stop { units }),
        3 => (structures(), 0u8..UNIT_TYPES.len() as u8, 0u32..30).prop_map(|(factories, t, count)| {
            CommandKind::QueueUnits {
                factories,
                unit_type: UnitTypeId(t),
                count,
            }
        }),
        1 => (structures(), 0u8..UNIT_TYPES.len() as u8, 0u32..30).prop_map(|(factories, t, count)| {
            CommandKind::DequeueUnits {
                factories,
                unit_type: UnitTypeId(t),
                count,
            }
        }),
        1 => (structures(), any::<bool>())
            .prop_map(|(factories, repeat)| CommandKind::SetRepeat { factories, repeat }),
        1 => structures().prop_map(|factories| CommandKind::GroupFactories { factories }),
        1 => (structures(), structure_handle())
            .prop_map(|(factories, group_of)| CommandKind::JoinGroup { factories, group_of }),
        1 => structures().prop_map(|factories| CommandKind::LeaveGroup { factories }),
        1 => (structures(), point())
            .prop_map(|(structures, pos)| CommandKind::SetRally { structures, pos }),
        2 => structures().prop_map(|structures| CommandKind::Upgrade { structures }),
        1 => (0usize..4).prop_map(|k| CommandKind::SetGridFocus { focus: GridFocus::ALL[k] }),
        1 => structures().prop_map(|structures| CommandKind::Cancel { structures }),
        3 => (structure_type(), point()).prop_map(|(structure_type, pos)| {
            CommandKind::DebugStructure {
                structure_type,
                pos,
            }
        }),
        1 => (units(), structure_handle()).prop_map(|(units, h)| CommandKind::Attack {
            units,
            target: Target::Structure(h),
        }),
    ]
}

/// Mostly the opening's units, each player's transport among them.
fn transport() -> impl Strategy<Value = UnitHandle> {
    prop_oneof![
        3 => (0u32..16).prop_map(|index| UnitHandle { index, generation: 0 }),
        1 => handle(),
    ]
}

/// Loading, unloading and ferry orders.
fn carry_kind() -> impl Strategy<Value = CommandKind> {
    prop_oneof![
        3 => (units(), transport(), any::<bool>()).prop_map(|(units, transport, queue)| {
            CommandKind::Load { units, transport, queue }
        }),
        2 => (prop::collection::vec(transport(), 0..3), target(), any::<bool>())
            .prop_map(|(transports, pos, queue)| CommandKind::Unload { transports, pos, queue }),
        1 => (prop::collection::vec(transport(), 0..3), target(), target()).prop_map(
            |(transports, pickup, dropoff)| CommandKind::Ferry { transports, pickup, dropoff }
        ),
        2 => (units(), transport())
            .prop_map(|(units, transport)| CommandKind::SendToFerry { units, transport }),
    ]
}

/// The factions' own orders; fusing often names the opening's raiders.
fn faction_kind() -> impl Strategy<Value = CommandKind> {
    let raiders = prop::collection::vec(16..16 + RAIDERS, 0..12).prop_map(|slots| {
        let handle = |index| UnitHandle {
            index,
            generation: 0,
        };
        slots.into_iter().map(handle).collect::<Vec<_>>()
    });
    prop_oneof![
        3 => prop_oneof![raiders, units()].prop_map(|units| CommandKind::Fuse { units }),
        1 => (structures(), any::<u8>())
            .prop_map(|(factories, t)| CommandKind::SetAutoFuse { factories, tier: t % 6 }),
        1 => (units(), target(), any::<bool>()).prop_map(|(units, target, queue)| {
            CommandKind::March {
                units,
                target,
                kind: WaypointKind::AttackMove,
                queue,
                facing: None,
            }
        }),
    ]
}

fn kind() -> impl Strategy<Value = CommandKind> {
    prop_oneof![
        // A colossus dies into raiders, which would upset the count of
        // spawned units below; `tests/brood.rs` covers it.
        3 => (point(), 0u8..UNIT_TYPES.len() as u8).prop_map(|(pos, t)| CommandKind::DebugSpawn {
            pos,
            unit_type: match UnitTypeId(t) {
                UnitTypeId::COLOSSUS => UnitTypeId::RAVAGER,
                t => t,
            },
        }),
        4 => (prop::collection::vec(handle(), 0..12), target())
            .prop_map(|(units, target)| CommandKind::Move { units, target }),
        2 => (prop::collection::vec(handle(), 0..12), target())
            .prop_map(|(units, target)| CommandKind::AttackMove { units, target }),
        4 => (
            prop::collection::vec(handle(), 0..12),
            target(),
            prop_oneof![
                Just(WaypointKind::Move),
                Just(WaypointKind::AttackMove),
                Just(WaypointKind::Patrol),
            ],
            any::<bool>(),
            prop::option::of(coord()),
        )
            .prop_map(|(units, target, kind, queue, facing)| CommandKind::Waypoint {
                units,
                target,
                kind,
                queue,
                facing,
            }),
        2 => (prop::collection::vec(handle(), 0..12), any_target())
            .prop_map(|(units, target)| CommandKind::Guard { units, target }),
        2 => (prop::collection::vec(handle(), 0..12), handle())
            .prop_map(|(units, target)| CommandKind::Attack {
                units,
                target: Target::Unit(target),
            }),
        1 => prop::collection::vec(handle(), 0..4)
            .prop_map(|units| CommandKind::DebugKill { units }),
        1 => (point(), (coord(), coord())).prop_map(|(pos, (w, h))| {
            CommandKind::DebugPlaceStructure { pos, size: Vec2::new(w * 0.2, h * 0.2) }
        }),
        1 => prop::collection::vec(structure_handle(), 0..3)
            .prop_map(|structures| CommandKind::DebugRemoveStructure { structures }),
        8 => economy_kind(),
        5 => carry_kind(),
        3 => faction_kind(),
    ]
}

/// Deposits on a grid over the map, some under the box.
fn map_info() -> Arc<MapInfo> {
    let mut deposits = Vec::new();
    for y in 0..4 {
        for x in 0..4 {
            deposits.push(Vec2::new(40.0 + 80.0 * x as f32, 40.0 + 80.0 * y as f32));
        }
    }
    Arc::new(MapInfo {
        starts: vec![Vec2::new(60.0, 60.0), Vec2::new(260.0, 260.0)],
        deposits,
    })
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

/// Each of players 0 to 3 starts with two engineers, a commander and a
/// transport (unit slots 0 to 15) and a factory of its faction (structure
/// slots 0 to 3), so random handles often name them. Player 3 also has raiders.
fn opening() -> Vec<Command> {
    let mut out = Vec::new();
    for p in 0..4u8 {
        let base = Vec2::new(
            60.0 + 200.0 * f32::from(p % 2),
            60.0 + 200.0 * f32::from(p / 2),
        );
        let kinds = [
            CommandKind::DebugSpawn {
                pos: base,
                unit_type: UnitTypeId::ENGINEER_T1,
            },
            CommandKind::DebugSpawn {
                pos: base + Vec2::new(10.0, 0.0),
                unit_type: UnitTypeId::ENGINEER_T3,
            },
            CommandKind::DebugSpawn {
                pos: base + Vec2::new(0.0, -20.0),
                unit_type: UnitTypeId::COMMANDER,
            },
            CommandKind::DebugSpawn {
                pos: base + Vec2::new(20.0, 20.0),
                unit_type: UnitTypeId::TRANSPORT,
            },
            CommandKind::DebugStructure {
                structure_type: match FACTIONS[usize::from(p)] {
                    Faction::Bastion => StructureTypeId::LAND_FACTORY_T1,
                    Faction::Brood => StructureTypeId::NEST,
                    Faction::Lattice => StructureTypeId::LATTICE_LAND_FACTORY_T1,
                },
                pos: base + Vec2::new(0.0, 40.0),
            },
        ];
        let raiders = (0..if p == 3 { RAIDERS } else { 0 }).map(|k| CommandKind::DebugSpawn {
            pos: base + Vec2::new(-40.0 + 11.0 * k as f32, -40.0),
            unit_type: UnitTypeId::RAIDER,
        });
        for (seq, kind) in kinds.into_iter().chain(raiders).enumerate() {
            out.push(Command {
                tick: 0,
                player: p,
                seq: seq as u32,
                kind,
            });
        }
    }
    out
}

fn commands() -> impl Strategy<Value = Vec<Command>> {
    // Random commands start at tick 1, after the box is in place.
    prop::collection::vec((1..TICKS, 0u8..4, kind()), 0..200).prop_map(|cmds| {
        let mut out = opening();
        out.extend(walls());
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

/// Runs `f` on a pool of one thread. A tick or load started outside any
/// pool hands each parallel step to a worker and sleeps until it returns;
/// this test runs thousands of small ones, and the test runner already
/// fills every core.
fn serial<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .expect("thread pool")
        .install(f)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn invariants_hold_every_tick(
        seed in any::<u64>(),
        cmds in commands(),
        reload_at in 0..TICKS,
    ) {
        serial(|| -> Result<(), TestCaseError> {
            let map = Arc::new(Heightmap::generate_test_map(seed, MAP_SAMPLES, MAP_SAMPLES));
            let mut a = Sim::with_map(seed, map.clone(), map_info());
            let mut b = Sim::with_map(seed, map, map_info());
            a.set_factions(4, &FACTIONS);
            b.set_factions(4, &FACTIONS);
            for c in &cmds {
                a.insert_command(c.clone()).unwrap();
                b.insert_command(c.clone()).unwrap();
            }

            for t in 0..TICKS {
                if t == reload_at {
                    // The second run is saved and reloaded once; it keeps
                    // step all the same, and saves again byte for byte.
                    let bytes = b.save(&SaveInfo::default());
                    let (loaded, _) = Sim::load(&bytes, Some(&b))
                        .map_err(|e| TestCaseError::fail(format!("tick {t}: load: {e}")))?;
                    prop_assert_eq!(loaded.state_hash(), b.state_hash());
                    prop_assert!(loaded.save(&SaveInfo::default()) == bytes, "re-save differs");
                    b = loaded;
                }
                let hash = a.tick();
                if let Err(e) = a.check_invariants() {
                    return Err(TestCaseError::fail(format!("tick {}: {e}", a.current_tick() - 1)));
                }
                // A second run of the same log keeps step.
                prop_assert_eq!(hash, b.tick());
                // Views show only enemies in vision.
                for p in 0..4u8 {
                    let v = a.view_for(p);
                    for x in v.enemy_units() {
                        prop_assert!(v.sees(x.pos.xy()));
                    }
                    for b in v.blips() {
                        prop_assert!(v.radar_covers(b.pos) && !v.sees(b.pos));
                    }
                }
            }

            // Every finite spawn of a known type applies, unless its player
            // was defeated in an earlier tick, and every death leaves a wreck.
            // Factories add units of their own.
            let m = a.match_state();
            let spawns = cmds
                .iter()
                .filter(|c| matches!(
                    &c.kind,
                    CommandKind::DebugSpawn { pos, unit_type }
                        if pos.is_finite() && unit_type.get().is_some()
                ))
                .filter(|c| m.defeated_at(c.player).is_none_or(|d| d >= c.tick))
                .count() as u64;
            let stats = a.stats();
            // Four units of a set leave as one new unit, neither dead nor lost.
            let fused = a.mechanic_uses(3);
            prop_assert_eq!(stats.spawned, spawns + stats.produced + fused);
            prop_assert_eq!(a.wrecks().len() as u64, stats.wrecks_created - stats.wrecks_removed);
            prop_assert_eq!(
                stats.wrecks_created + a.falls().len() as u64,
                stats.died + stats.structures_destroyed
            );
            let carried = a.transports().passengers() as u64;
            prop_assert_eq!(
                a.units().len() as u64 + carried,
                stats.spawned - stats.died - 4 * fused
            );
            prop_assert!(stats.structures_placed >= 4, "the box was placed");
            // No player holds more than its stores allow, and nothing is
            // negative.
            for p in 0..4u8 {
                let e = a.economy().player(p).unwrap();
                prop_assert!(e.mass >= 0.0 && e.mass <= e.mass_capacity);
                prop_assert!(e.energy >= 0.0 && e.energy <= e.energy_capacity);
            }
            Ok(())
        })?;
    }
}
