//! Brood's mechanics: nests, fusing, wreck eating and the colossus.

use std::sync::Arc;

use sim::brood::{COLOSSUS_COUNT, COLOSSUS_SECS, EAT_SHARE, FUSE_SECS, NEST_INCOME, SPLIT_COUNT};
use sim::{
    Command, CommandKind, Faction, Heightmap, MapInfo, SaveInfo, Sim, StructureHandle,
    StructureTypeId as S, TICK_RATE_HZ, Target, UNIT_CAP, UnitHandle, UnitTypeId as U, Vec2,
    WaypointKind,
};

const START: Vec2 = Vec2::new(1_000.0, 1_000.0);
/// Far from the start, where the tests' units stand.
const FIELD: Vec2 = Vec2::new(2_000.0, 2_000.0);

/// Player 0 plays Brood and player 1 Bastion, on a flat map.
fn flat() -> Sim {
    let info = MapInfo {
        starts: vec![START, Vec2::new(4_000.0, 4_000.0)],
        deposits: vec![],
    };
    let map = Arc::new(Heightmap::flat(501, 501));
    let mut sim = Sim::new_match(1, map, Arc::new(info), 2);
    sim.set_faction(0, Faction::Brood);
    // The first tick spawns the commanders.
    sim.tick();
    sim
}

fn order(sim: &mut Sim, player: u8, kinds: impl IntoIterator<Item = CommandKind>) {
    let tick = sim.current_tick();
    let from = sim
        .log()
        .as_slice()
        .iter()
        .filter(|c| c.tick == tick && c.player == player)
        .count();
    for (k, kind) in kinds.into_iter().enumerate() {
        let seq = (from + k) as u32;
        sim.insert_command(Command {
            tick,
            player,
            seq,
            kind,
        })
        .unwrap();
    }
}

fn run(sim: &mut Sim, ticks: u32) {
    for _ in 0..ticks {
        sim.tick();
        sim.check_invariants().unwrap();
    }
}

fn secs(s: f32) -> u32 {
    (s * TICK_RATE_HZ as f32) as u32
}

/// `n` units of a type in a row from `at`, in place after one tick.
fn spawn(sim: &mut Sim, player: u8, unit_type: U, n: usize, at: Vec2) -> Vec<UnitHandle> {
    let gap = 2.0 * unit_type.def().radius + 4.0;
    let before: Vec<UnitHandle> = units(sim, |_| true);
    let pos = |k| at + Vec2::new(k as f32 * gap, 0.0);
    let kinds = (0..n).map(|k| CommandKind::DebugSpawn {
        pos: pos(k),
        unit_type,
    });
    order(sim, player, kinds);
    run(sim, 1);
    let new: Vec<_> = units(sim, |_| true)
        .into_iter()
        .filter(|h| !before.contains(h))
        .collect();
    assert_eq!(new.len(), n);
    new
}

fn units(sim: &Sim, of: impl Fn(U) -> bool) -> Vec<UnitHandle> {
    let u = sim.units();
    (0..u.len())
        .filter(|&i| of(u.types()[i]))
        .map(|i| u.handle_at(i))
        .collect()
}

fn count(sim: &Sim, t: U) -> usize {
    units(sim, |x| x == t).len()
}

fn nest(sim: &mut Sim, pos: Vec2) -> StructureHandle {
    let kind = CommandKind::DebugStructure {
        structure_type: S::NEST,
        pos,
    };
    order(sim, 0, [kind]);
    run(sim, 1);
    let s = sim.structures();
    assert_eq!(s.types()[s.len() - 1], S::NEST);
    s.handle_at(s.len() - 1)
}

fn fusing(sim: &Sim) -> Vec<f32> {
    let view = sim.view_for(0);
    view.own_unit_details().filter_map(|u| u.fusing).collect()
}

#[test]
fn units_fuse_into_a_higher_tier() {
    let mut sim = flat();
    let raiders = spawn(&mut sim, 0, U::RAIDER, 9, FIELD);
    let before = sim.stats();
    let owned = sim.economy().player(0).unwrap().units;
    order(&mut sim, 0, [CommandKind::Fuse { units: raiders }]);
    run(&mut sim, 5);
    assert_eq!(fusing(&sim).len(), 8, "two sets, and one left over");
    run(&mut sim, secs(FUSE_SECS) + 150);
    assert_eq!((count(&sim, U::RAIDER), count(&sim, U::MAULER)), (1, 2));
    assert_eq!(sim.mechanic_uses(0), 2);
    // Neither lost nor dead: no wrecks, and eight cap slots become two.
    let after = sim.stats();
    assert_eq!((after.died, after.lost[0]), (before.died, before.lost[0]));
    assert_eq!(sim.wrecks().len(), 0);
    assert_eq!(sim.economy().player(0).unwrap().units, owned - 6);

    // Two more tiers up the line, mixing T3 types for the last.
    spawn(
        &mut sim,
        0,
        U::MAULER,
        4 * 20 - 2,
        FIELD + Vec2::new(0.0, 60.0),
    );
    let all = units(&sim, |t| t == U::MAULER);
    order(&mut sim, 0, [CommandKind::Fuse { units: all }]);
    run(&mut sim, secs(FUSE_SECS) + 400);
    assert_eq!((count(&sim, U::MAULER), count(&sim, U::RAVAGER)), (0, 20));
    spawn(&mut sim, 0, U::BOMBARD, 20, FIELD + Vec2::new(0.0, -80.0));
    let all = units(&sim, |t| t.def().tier == 3);
    assert_eq!(all.len(), COLOSSUS_COUNT);
    order(&mut sim, 0, [CommandKind::Fuse { units: all }]);
    run(&mut sim, secs(COLOSSUS_SECS) + 1_300);
    assert_eq!(count(&sim, U::COLOSSUS), 1);
    assert_eq!(count(&sim, U::RAVAGER) + count(&sim, U::BOMBARD), 0);
}

/// Steps until the set has gathered and begun to fuse.
fn begin(sim: &mut Sim) {
    for _ in 0..300 {
        run(sim, 1);
        if fusing(sim).iter().any(|&f| f > 0.0) {
            return;
        }
    }
    panic!("the set never gathered");
}

#[test]
fn a_new_order_or_a_death_cancels_a_fusion() {
    type Cancel = fn(UnitHandle) -> CommandKind;
    let ways: [(Cancel, usize); 5] = [
        (
            |h| CommandKind::Move {
                units: vec![h],
                target: Vec2::new(2_000.0, 2_300.0),
            },
            4,
        ),
        (|h| CommandKind::Stop { units: vec![h] }, 4),
        (
            |h| CommandKind::Waypoint {
                units: vec![h],
                target: Vec2::new(2_000.0, 2_300.0),
                kind: sim::WaypointKind::Move,
                queue: true,
                facing: None,
            },
            4,
        ),
        (
            |h| CommandKind::Guard {
                units: vec![h],
                target: Target::Unit(UnitHandle {
                    index: 0,
                    generation: 0,
                }),
            },
            4,
        ),
        (|h| CommandKind::DebugKill { units: vec![h] }, 3),
    ];
    for (k, (cancel, left)) in ways.into_iter().enumerate() {
        for gathering in [true, false] {
            let mut sim = flat();
            let set = spawn(&mut sim, 0, U::RAIDER, 4, FIELD);
            let one = set[2];
            order(&mut sim, 0, [CommandKind::Fuse { units: set }]);
            if gathering {
                run(&mut sim, 2);
            } else {
                begin(&mut sim);
            }
            assert_eq!(fusing(&sim).len(), 4);
            order(&mut sim, 0, [cancel(one)]);
            run(&mut sim, 1);
            assert!(fusing(&sim).is_empty(), "way {k}, gathering: {gathering}");
            run(&mut sim, secs(FUSE_SECS) + 100);
            assert_eq!(count(&sim, U::RAIDER), left);
            assert_eq!((count(&sim, U::MAULER), sim.mechanic_uses(0)), (0, 0));
        }
    }
}

/// Fusing units hold their fire and take damage; the same units fire when
/// they are not fusing.
#[test]
fn fusing_units_hold_their_fire() {
    let shots = |fuse: bool| {
        let mut sim = flat();
        let mut set = Vec::new();
        for row in 0..COLOSSUS_COUNT / 8 {
            let at = FIELD + Vec2::new(0.0, row as f32 * 20.0);
            set.extend(spawn(&mut sim, 0, U::RAVAGER, 8, at));
        }
        if fuse {
            order(&mut sim, 0, [CommandKind::Fuse { units: set }]);
            begin(&mut sim);
        }
        let shots = sim.stats().shots;
        let at = sim.units().positions()[2].xy();
        // Unarmed and within reach.
        spawn(&mut sim, 1, U::ENGINEER_T3, 1, at + Vec2::new(60.0, 60.0));
        run(&mut sim, 60);
        assert_eq!(fuse, !fusing(&sim).is_empty());
        sim.stats().shots - shots
    };
    assert_eq!(shots(true), 0);
    assert!(shots(false) > 0);
}

/// Everything that names a unit lets go of it when it fuses: guards,
/// attackers and return fire.
#[test]
fn references_to_fused_units_are_dropped() {
    let mut sim = flat();
    let set = spawn(&mut sim, 0, U::MAULER, 4, FIELD);
    let guard = spawn(&mut sim, 0, U::NEEDLER, 1, FIELD + Vec2::new(0.0, 60.0));
    let target = Target::Unit(set[0]);
    let set0 = set.clone();
    order(&mut sim, 0, [CommandKind::Fuse { units: set }]);
    begin(&mut sim);
    let enemy = spawn(&mut sim, 1, U::LIGHT_TANK, 1, FIELD + Vec2::new(0.0, 100.0));
    // Until the tank sees them.
    run(&mut sim, 5);
    let guard_order = CommandKind::Guard {
        units: guard.clone(),
        target,
    };
    order(&mut sim, 0, [guard_order]);
    let attack = CommandKind::Attack {
        units: enemy.clone(),
        target,
    };
    order(&mut sim, 1, [attack]);
    run(&mut sim, 3);
    let order_of =
        |sim: &Sim, h: UnitHandle| sim.units().orders()[sim.units().dense_index(h).unwrap()];
    assert_eq!(order_of(&sim, guard[0]), sim::Order::Guard(target));
    assert_eq!(order_of(&sim, enemy[0]), sim::Order::Attack(target));
    // One tick past the fusion, before the new unit fires.
    for _ in 0..secs(FUSE_SECS) + 5 {
        if count(&sim, U::RAVAGER) == 0 {
            run(&mut sim, 1);
        }
    }
    assert_eq!(count(&sim, U::RAVAGER), 1);
    assert!(set0.iter().all(|&h| sim.units().dense_index(h).is_none()));
    assert_eq!(order_of(&sim, guard[0]), sim::Order::Move);
    assert_eq!(order_of(&sim, enemy[0]), sim::Order::Move);
}

/// Fused units board transports as others of their size do.
#[test]
fn fused_units_have_cargo_slots() {
    assert_eq!(U::MAULER.def().cargo_slots(), 1);
    assert_eq!(U::RAVAGER.def().cargo_slots(), 2);
    assert_eq!(U::COLOSSUS.def().cargo_slots(), 0);
    assert_eq!(U::COMMANDER.def().cargo_slots(), 0);
}

#[test]
fn nests_fuse_at_the_rally_point_up_to_their_tier() {
    for (tier, t3) in [(0, 0), (2, 0), (3, 1)] {
        let mut sim = flat();
        let nest = nest(&mut sim, FIELD);
        let rally = FIELD + Vec2::new(0.0, -200.0);
        order(
            &mut sim,
            0,
            [
                CommandKind::SetRally {
                    structures: vec![nest],
                    pos: rally,
                },
                CommandKind::SetAutoFuse {
                    factories: vec![nest],
                    tier,
                },
            ],
        );
        spawn(&mut sim, 0, U::RAIDER, 6, rally + Vec2::new(-40.0, 0.0));
        spawn(&mut sim, 0, U::MAULER, 3, rally + Vec2::new(-40.0, 20.0));
        // Too far from the rally point.
        spawn(&mut sim, 0, U::SPITTER, 4, rally + Vec2::new(0.0, -300.0));
        run(&mut sim, 2 * secs(FUSE_SECS) + 400);
        let expected = if tier == 0 { 6 } else { 2 };
        assert_eq!(count(&sim, U::RAIDER), expected, "tier {tier}");
        assert_eq!(count(&sim, U::RAVAGER), t3, "tier {tier}");
        assert_eq!(count(&sim, U::SPITTER), 4);
        let group = &sim.factory_groups().as_slice()[0];
        assert_eq!(group.auto_fuse, tier);
    }
}

/// A nest set to colossi sees enough of the crowd at its rally point, and
/// the set gathers although its formation is wide.
#[test]
fn nests_fuse_a_colossus_from_the_crowd_at_the_rally_point() {
    let mut sim = flat();
    let nest = nest(&mut sim, FIELD);
    let rally = FIELD + Vec2::new(0.0, -300.0);
    let structures = vec![nest];
    let factories = vec![nest];
    let kinds = [
        CommandKind::SetRally {
            structures,
            pos: rally,
        },
        CommandKind::SetAutoFuse { factories, tier: 4 },
    ];
    // In formation spacing round the rally point, as units arrive there.
    let side = 7;
    for row in 0..6 {
        let y = (row as f32 - 2.5) * 20.0;
        let at = rally + Vec2::new(-60.0, y);
        spawn(&mut sim, 0, U::RAVAGER, side, at);
    }
    order(&mut sim, 0, kinds);
    run(&mut sim, secs(COLOSSUS_SECS) + 600);
    assert_eq!((count(&sim, U::COLOSSUS), count(&sim, U::RAVAGER)), (1, 2));
}

/// A set round a cliff's corner still finds its way: only units with a
/// clear line go without a route.
#[test]
fn a_set_parted_by_a_wall_gathers() {
    let mut sim = flat();
    let wall = CommandKind::DebugPlaceStructure {
        pos: FIELD + Vec2::new(0.0, 0.0),
        size: Vec2::new(40.0, 300.0),
    };
    order(&mut sim, 1, [wall]);
    let mut set = spawn(&mut sim, 0, U::RAIDER, 2, FIELD + Vec2::new(-70.0, 0.0));
    set.extend(spawn(
        &mut sim,
        0,
        U::RAIDER,
        2,
        FIELD + Vec2::new(60.0, 0.0),
    ));
    order(&mut sim, 0, [CommandKind::Fuse { units: set }]);
    run(&mut sim, secs(FUSE_SECS) + 500);
    assert_eq!((count(&sim, U::RAIDER), count(&sim, U::MAULER)), (0, 1));
}

/// Only Brood fuses, whatever the units.
#[test]
fn other_factions_do_not_fuse() {
    let mut sim = flat();
    let raiders = spawn(&mut sim, 1, U::RAIDER, 4, FIELD);
    order(&mut sim, 1, [CommandKind::Fuse { units: raiders }]);
    run(&mut sim, secs(FUSE_SECS) + 100);
    assert_eq!((count(&sim, U::RAIDER), count(&sim, U::MAULER)), (4, 0));
}

#[test]
fn brood_units_eat_wrecks() {
    let mass = |sim: &Sim| -> f32 { sim.wrecks().mass().iter().sum() };
    let eaten = |t: U, order_kind: Option<CommandKind>, gap: f32| {
        let mut sim = flat();
        let dead = spawn(&mut sim, 1, U::ASSAULT_WALKER, 1, FIELD);
        order(&mut sim, 1, [CommandKind::DebugKill { units: dead }]);
        run(&mut sim, 1);
        let before = mass(&sim);
        let eater = spawn(&mut sim, 0, t, 1, FIELD + Vec2::new(gap, 0.0));
        let pos = sim.units().positions()[sim.units().dense_index(eater[0]).unwrap()];
        let still = order_kind.is_none();
        order(&mut sim, 0, order_kind);
        run(&mut sim, 100);
        let now = sim.units().positions()[sim.units().dense_index(eater[0]).unwrap()];
        assert_eq!(pos == now, still, "eating does not move it");
        before - mass(&sim)
    };
    // 10 s at 2 mass/s.
    assert!((eaten(U::RAIDER, None, 10.0) - 20.0).abs() <= 2.0);
    assert_eq!(eaten(U::RAIDER, None, 40.0), 0.0, "out of reach");
    assert_eq!(eaten(U::DRONE, None, 10.0), 0.0, "drones reclaim instead");
    assert_eq!(eaten(U::LIGHT_TANK, None, 10.0), 0.0, "Brood's units only");
    // On an attack-move it bites in passing; on a move it does not.
    let target = FIELD + Vec2::new(-400.0, 0.0);
    let id = |sim: &Sim| units(sim, |t| t == U::RAIDER);
    for attack in [true, false] {
        let mut sim = flat();
        let dead = spawn(&mut sim, 1, U::ASSAULT_WALKER, 1, FIELD);
        order(&mut sim, 1, [CommandKind::DebugKill { units: dead }]);
        spawn(&mut sim, 0, U::RAIDER, 1, FIELD + Vec2::new(100.0, 0.0));
        let before = mass(&sim);
        let units = id(&sim);
        order(
            &mut sim,
            0,
            [if attack {
                CommandKind::AttackMove { units, target }
            } else {
                CommandKind::Move { units, target }
            }],
        );
        run(&mut sim, 250);
        assert_eq!(mass(&sim) < before, attack);
    }

    // The mass goes to the owner, and an empty wreck goes away.
    let mut sim = flat();
    let dead = spawn(&mut sim, 1, U::SCOUT, 1, FIELD);
    order(&mut sim, 1, [CommandKind::DebugKill { units: dead }]);
    spawn(&mut sim, 0, U::RAIDER, 6, FIELD);
    assert_eq!(sim.wrecks().len(), 1);
    let mut income = 0.0;
    for _ in 0..50 {
        run(&mut sim, 1);
        let pe = sim.economy().player(0).unwrap();
        income += (pe.mass_income - 1.0) / TICK_RATE_HZ as f32;
    }
    assert_eq!(sim.wrecks().len(), 0);
    assert!((income - 16.0 * EAT_SHARE).abs() < 0.1, "ate {income}");
}

#[test]
fn colossus_splits_when_it_dies() {
    let mut sim = flat();
    let c = spawn(&mut sim, 0, U::COLOSSUS, 1, FIELD);
    order(&mut sim, 0, [CommandKind::DebugKill { units: c }]);
    run(&mut sim, 1);
    assert_eq!(count(&sim, U::RAIDER), SPLIT_COUNT as usize);
    assert_eq!(sim.stats().lost[0], 1);
    let u = sim.units();
    for h in units(&sim, |t| t == U::RAIDER) {
        let i = u.dense_index(h).unwrap();
        assert_eq!(u.owners()[i], 0);
        assert!((u.positions()[i].xy() - FIELD).length() < 50.0);
    }
    // The wreck has the rest of the usual share of its mass, less the first
    // bites that the raiders take.
    let rest = 0.8 * U::COLOSSUS.def().mass - SPLIT_COUNT as f32 * U::RAIDER.def().mass;
    let eaten = rest - sim.wrecks().mass()[0];
    assert!((0.0..=2.0 * SPLIT_COUNT as f32).contains(&eaten), "{eaten}");

    // A defeated player's colossus does not come back as raiders.
    let mut sim = flat();
    spawn(&mut sim, 0, U::COLOSSUS, 1, FIELD);
    let commander = units(&sim, U::is_commander)
        .into_iter()
        .find(|&h| sim.units().owners()[sim.units().dense_index(h).unwrap()] == 0)
        .unwrap();
    let units = vec![commander];
    order(&mut sim, 0, [CommandKind::DebugKill { units }]);
    run(&mut sim, 200);
    assert_eq!((count(&sim, U::COLOSSUS), count(&sim, U::RAIDER)), (0, 0));
}

/// Units that nests finish in the tick before a colossus dies have their
/// places under the unit cap, so it splits into fewer raiders.
#[test]
fn a_split_leaves_room_for_units_due_from_nests() {
    let mut sim = flat();
    let factories = vec![nest(&mut sim, FIELD + Vec2::new(0.0, 800.0))];
    let c = spawn(&mut sim, 0, U::COLOSSUS, 1, FIELD);
    let owned = sim.economy().player(0).unwrap().units;
    // One place is left, for the nest's gnat.
    for k in 0..UNIT_CAP - owned - 1 {
        let pos = Vec2::new(
            500.0 + 9.0 * (k % 50) as f32,
            3_000.0 + 9.0 * (k / 50) as f32,
        );
        let unit_type = U::GNAT;
        order(&mut sim, 0, [CommandKind::DebugSpawn { pos, unit_type }]);
    }
    let queue = CommandKind::QueueUnits {
        factories,
        unit_type: U::GNAT,
        count: 1,
    };
    order(&mut sim, 0, [queue]);
    // Find the tick in which the gnat comes, on a copy, and kill the
    // colossus in that same tick.
    let mut ahead = sim.clone();
    while ahead.economy().player(0).unwrap().units < UNIT_CAP {
        assert!(ahead.current_tick() < 1_000);
        ahead.tick();
    }
    let due = ahead.current_tick() - 1;
    while sim.current_tick() < due {
        sim.tick();
    }
    order(&mut sim, 0, [CommandKind::DebugKill { units: c }]);
    sim.tick();
    assert_eq!(count(&sim, U::COLOSSUS), 0);
    assert_eq!(count(&sim, U::RAIDER), 1, "in the colossus's own place");
    assert_eq!(sim.economy().player(0).unwrap().units, UNIT_CAP);
    sim.check_invariants().unwrap();
}

#[test]
fn close_nests_pay_once() {
    let mut sim = flat();
    let income = |sim: &mut Sim| {
        run(sim, 1);
        sim.economy().player(0).unwrap().mass_income
    };
    let base = income(&mut sim);
    let first = nest(&mut sim, FIELD);
    assert_eq!(income(&mut sim), base + NEST_INCOME);
    nest(&mut sim, FIELD + Vec2::new(100.0, 0.0));
    assert_eq!(income(&mut sim), base + NEST_INCOME, "too close");
    nest(&mut sim, FIELD + Vec2::new(-200.0, 0.0));
    assert_eq!(income(&mut sim), base + 2.0 * NEST_INCOME);
    // With the older nest gone, the one beside it pays.
    let structures = vec![first];
    order(
        &mut sim,
        0,
        [CommandKind::DebugRemoveStructure { structures }],
    );
    assert_eq!(income(&mut sim), base + 2.0 * NEST_INCOME);
}

/// Nests build both layers, at T1 only.
#[test]
fn nests_build_land_and_air() {
    let mut sim = flat();
    let factories = vec![nest(&mut sim, FIELD)];
    let queue = |unit_type| CommandKind::QueueUnits {
        factories: factories.clone(),
        unit_type,
        count: 1,
    };
    order(
        &mut sim,
        0,
        [U::RAIDER, U::WASP, U::MAULER, U::LIGHT_TANK].map(queue),
    );
    run(&mut sim, 300);
    let made = [U::RAIDER, U::WASP, U::MAULER, U::LIGHT_TANK].map(|t| count(&sim, t));
    assert_eq!(made, [1, 1, 0, 0]);
}

/// A match in which sets gather, fuse and fight, with nests at work.
fn busy(ticks: u32) -> Sim {
    let mut sim = flat();
    let n = nest(&mut sim, FIELD + Vec2::new(0.0, 250.0));
    let factories = vec![n];
    order(
        &mut sim,
        0,
        [
            CommandKind::SetAutoFuse {
                factories: factories.clone(),
                tier: 3,
            },
            CommandKind::QueueUnits {
                factories,
                unit_type: U::RAIDER,
                count: 20,
            },
        ],
    );
    let mut set = spawn(&mut sim, 0, U::RAIDER, 30, FIELD);
    set.extend(spawn(
        &mut sim,
        0,
        U::NEEDLER,
        10,
        FIELD + Vec2::new(0.0, 20.0),
    ));
    set.extend(spawn(
        &mut sim,
        0,
        U::STINGER,
        8,
        FIELD + Vec2::new(0.0, 60.0),
    ));
    let foes = spawn(
        &mut sim,
        1,
        U::LIGHT_TANK,
        10,
        FIELD + Vec2::new(0.0, -300.0),
    );
    order(&mut sim, 0, [CommandKind::Fuse { units: set }]);
    let target = FIELD;
    order(
        &mut sim,
        1,
        [CommandKind::AttackMove {
            units: foes,
            target,
        }],
    );
    run(&mut sim, ticks);
    sim
}

#[test]
fn a_save_mid_fuse_continues_exactly() {
    for ticks in [5, 60, 80] {
        let mut sim = busy(ticks);
        assert!(!fusing(&sim).is_empty(), "after {ticks} ticks");
        let bytes = sim.save(&SaveInfo::default());
        let (mut back, _) = Sim::load(&bytes, Some(&sim)).unwrap();
        assert_eq!(fusing(&back), fusing(&sim));
        for _ in 0..400 {
            assert_eq!(back.tick(), sim.tick());
        }
        assert!(sim.mechanic_uses(0) > 0);
        assert_eq!(back.mechanic_uses(0), sim.mechanic_uses(0));
    }
}

#[test]
fn fusing_matches_across_thread_counts() {
    let run = |threads| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| {
                let mut sim = busy(1);
                let hashes: Vec<u64> = (0..500).map(|_| sim.tick()).collect();
                assert!(sim.mechanic_uses(0) > 0 && sim.stats().died > 0);
                hashes
            })
    };
    let one = run(1);
    assert_eq!(one, run(4));
    assert_eq!(one, run(8));
}

/// An enemy sees a fusing unit as any other: nothing out of vision, and
/// no sign of the fusion in vision.
#[test]
fn views_do_not_show_enemy_fusions() {
    let mut sim = flat();
    let set = spawn(&mut sim, 0, U::RAIDER, 4, FIELD);
    order(&mut sim, 0, [CommandKind::Fuse { units: set }]);
    let mut seen = 0;
    for tick in 0..200 {
        if tick == 100 {
            spawn(&mut sim, 1, U::AIR_SCOUT, 1, FIELD + Vec2::new(0.0, 500.0));
        }
        run(&mut sim, 1);
        let view = sim.view_for(1);
        assert!(view.own_unit_details().all(|u| u.fusing.is_none()));
        let foes: Vec<_> = view.enemy_units().map(|u| u.unit_type).collect();
        if tick < 100 {
            assert!(foes.is_empty() && view.blips().is_empty());
        }
        seen += foes.len();
    }
    assert_eq!(count(&sim, U::MAULER), 1);
    assert!(seen > 0, "the scout sees the fused unit");
}

/// Runs `f` on a pool of one thread: many small ticks on the global pool
/// spend their time waiting for its workers.
fn serial<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap()
        .install(f)
}

/// Random fuse, guard, stop, attack and move orders, deaths and auto-fuse
/// settings among fusing and fighting units keep every invariant, and a
/// copy loaded half way keeps step.
#[test]
fn random_orders_keep_the_rules() {
    serial(random_orders);
}

fn random_orders() {
    let mut fused = 0;
    for seed in 0..12u64 {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut roll = move |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            ((state >> 20) % n as u64) as usize
        };
        let mut sim = busy(1);
        let nest = sim.structures().handle_at(0);
        for (k, t) in [U::RAVAGER, U::BOMBARD, U::MAULER, U::WASP, U::DRONE]
            .into_iter()
            .enumerate()
        {
            let at = FIELD + Vec2::new(0.0, 100.0 + 25.0 * k as f32);
            spawn(&mut sim, 0, t, [20, 20, 8, 8, 4][k], at);
        }
        let mut twin: Option<Sim> = None;
        for t in 0..1_200 {
            if t % 20 == 0 {
                let own = |sim: &Sim, p: u8| -> Vec<UnitHandle> {
                    let u = sim.units();
                    (units(sim, |t| t != U::COMMANDER).into_iter())
                        .filter(|&h| u.owners()[u.dense_index(h).unwrap()] == p)
                        .collect()
                };
                let mine = own(&sim, 0);
                let foes = own(&sim, 1);
                let some: Vec<_> = (mine.iter().copied()).filter(|_| roll(3) == 0).collect();
                let target = FIELD + Vec2::new(roll(600) as f32 - 300.0, roll(600) as f32 - 300.0);
                let kind = match roll(10) {
                    0..=2 => CommandKind::Fuse { units: some },
                    3 if !mine.is_empty() => CommandKind::Guard {
                        units: some,
                        target: Target::Unit(mine[roll(mine.len())]),
                    },
                    4 => CommandKind::Stop { units: some },
                    5 if !foes.is_empty() => CommandKind::Attack {
                        units: some,
                        target: Target::Unit(foes[roll(foes.len())]),
                    },
                    6 if !mine.is_empty() => CommandKind::DebugKill {
                        units: vec![mine[roll(mine.len())]],
                    },
                    7 => CommandKind::SetAutoFuse {
                        factories: vec![nest],
                        tier: roll(5) as u8,
                    },
                    8 => CommandKind::DebugSpawn {
                        pos: target,
                        unit_type: U::MAIN_BATTLE_TANK,
                    },
                    _ => CommandKind::Waypoint {
                        units: some,
                        target,
                        kind: WaypointKind::AttackMove,
                        queue: roll(2) == 0,
                        facing: None,
                    },
                };
                // The tank is the enemy's.
                let player = u8::from(matches!(kind, CommandKind::DebugSpawn { .. }));
                order(&mut sim, player, [kind]);
                if let Some(b) = &mut twin {
                    let last = sim.log().as_slice().last().unwrap().clone();
                    b.insert_command(last).unwrap();
                }
            }
            let hash = sim.tick();
            if let Err(e) = sim.check_invariants() {
                panic!("seed {seed}, tick {t}: {e}");
            }
            if let Some(b) = &mut twin {
                assert_eq!(b.tick(), hash, "seed {seed}, tick {t}");
            }
            if t == 600 {
                let bytes = sim.save(&SaveInfo::default());
                twin = Some(Sim::load(&bytes, Some(&sim)).unwrap().0);
            }
        }
        fused += sim.mechanic_uses(0);
    }
    assert!(fused > 60, "{fused} fusions");
}
