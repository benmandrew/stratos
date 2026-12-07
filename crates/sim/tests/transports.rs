//! Transports: loading, unloading, capacity, ferry routes, losing a
//! loaded transport, saves mid-flight, thread counts, and what other
//! players see.

use std::sync::Arc;

use rayon::ThreadPoolBuilder;
use sim::{
    CarryJob, Command, CommandKind, Heightmap, SaveInfo, Sim, TICK_RATE_HZ, UnitHandle, UnitTypeId,
    Vec2,
};

/// 2 km square, 10 m between samples.
const SAMPLES: u32 = 201;

struct Scene {
    sim: Sim,
    handles: Vec<UnitHandle>,
    seq: u32,
}

impl Scene {
    /// Spawns `units`, as (player, type, position), at tick 0 and runs that
    /// tick. Handles are in the order given.
    fn new(units: &[(u8, UnitTypeId, Vec2)]) -> Self {
        let map = Arc::new(Heightmap::flat(SAMPLES, SAMPLES));
        let mut s = Self {
            sim: Sim::new(5, map),
            handles: Vec::new(),
            seq: 0,
        };
        s.spawn(units);
        s
    }

    /// Spawns more units this tick, runs it, and appends their handles.
    fn spawn(&mut self, units: &[(u8, UnitTypeId, Vec2)]) {
        let before: Vec<_> = self.sim.units().ids().to_vec();
        for &(player, unit_type, pos) in units {
            self.command(player, CommandKind::DebugSpawn { pos, unit_type });
        }
        self.tick();
        let u = self.sim.units();
        let mut new: Vec<usize> = (0..u.len())
            .filter(|&i| !before.contains(&u.ids()[i]))
            .collect();
        new.sort_by_key(|&i| u.ids()[i]);
        // Spawns run in (player, sequence) order.
        let mut order: Vec<usize> = (0..units.len()).collect();
        order.sort_by_key(|&k| (units[k].0, k));
        let mut handles = vec![u.handle_at(new[0]); units.len()];
        for (&k, &i) in order.iter().zip(&new) {
            handles[k] = u.handle_at(i);
        }
        self.handles.extend(handles);
    }

    fn command(&mut self, player: u8, kind: CommandKind) {
        self.seq += 1;
        let tick = self.sim.current_tick();
        self.sim
            .insert_command(Command {
                tick,
                player,
                seq: self.seq,
                kind,
            })
            .unwrap();
    }

    fn units(&self, ks: &[usize]) -> Vec<UnitHandle> {
        ks.iter().map(|&k| self.handles[k]).collect()
    }

    fn load(&mut self, units: &[usize], transport: usize, queue: bool) {
        let units = self.units(units);
        let transport = self.handles[transport];
        self.command(
            0,
            CommandKind::Load {
                units,
                transport,
                queue,
            },
        );
    }

    fn unload(&mut self, transport: usize, pos: Vec2, queue: bool) {
        let transports = vec![self.handles[transport]];
        self.command(
            0,
            CommandKind::Unload {
                transports,
                pos,
                queue,
            },
        );
    }

    fn tick(&mut self) {
        self.sim.tick();
        self.sim.check_invariants().unwrap();
    }

    /// Runs until `done` holds, at most `secs` seconds; panics after.
    fn run_until(&mut self, secs: u32, what: &str, done: impl Fn(&Self) -> bool) {
        for _ in 0..secs * TICK_RATE_HZ {
            if done(self) {
                return;
            }
            self.tick();
        }
        assert!(done(self), "{what}: not done after {secs} s");
    }

    fn row(&self, k: usize) -> Option<usize> {
        self.sim.units().dense_index(self.handles[k])
    }

    fn alive(&self, k: usize) -> bool {
        self.row(k).is_some()
    }

    fn pos(&self, k: usize) -> Vec2 {
        self.sim.units().positions()[self.row(k).unwrap()].xy()
    }

    fn carried(&self, k: usize) -> bool {
        self.sim.units().is_parked(self.handles[k])
    }

    /// The number of units transport `k` carries.
    fn cargo(&self, k: usize) -> usize {
        let id = self.sim.units().ids()[self.row(k).unwrap()];
        self.sim.transports().get(id).map_or(0, |e| e.cargo.len())
    }
}

fn at(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y)
}

/// A transport (0) at the west edge and `n` units of a type in a row
/// further east, all player 0's.
fn scene(n: usize, unit_type: UnitTypeId) -> Scene {
    let mut units = vec![(0, UnitTypeId::TRANSPORT, at(200.0, 1000.0))];
    for k in 0..n {
        units.push((0, unit_type, at(500.0 + 30.0 * k as f32, 1000.0)));
    }
    Scene::new(&units)
}

#[test]
fn cargo_slots_follow_size() {
    let slots = |t: UnitTypeId| t.def().cargo_slots();
    for t in [
        UnitTypeId::ENGINEER_T1,
        UnitTypeId::SCOUT,
        UnitTypeId::LIGHT_TANK,
        UnitTypeId::LIGHT_ARTILLERY,
        UnitTypeId::MOBILE_AA,
    ] {
        assert_eq!(slots(t), 1, "{}", t.def().name);
    }
    assert_eq!(slots(UnitTypeId::MAIN_BATTLE_TANK), 2);
    assert_eq!(slots(UnitTypeId::HEAVY_ARTILLERY), 4);
    for t in [
        UnitTypeId::ASSAULT_WALKER,
        UnitTypeId::COMMANDER,
        UnitTypeId::GUNSHIP,
        UnitTypeId::TRANSPORT,
    ] {
        assert_eq!(slots(t), 0, "{}", t.def().name);
    }
    assert_eq!(UnitTypeId::TRANSPORT.def().capacity, 8);
    let carriers = sim::UNIT_TYPES.iter().filter(|t| t.is_transport()).count();
    assert_eq!(carriers, 1);
}

#[test]
fn load_and_unload_round_trip() {
    let mut s = scene(4, UnitTypeId::LIGHT_TANK);
    let health: Vec<f32> = (1..5)
        .map(|k| s.sim.units().health()[s.row(k).unwrap()])
        .collect();
    s.load(&[1, 2, 3, 4], 0, false);
    s.run_until(60, "load", |s| s.cargo(0) == 4);
    for k in 1..5 {
        assert!(!s.alive(k) && s.carried(k), "unit {k} is not carried");
    }
    // Carried units are in no grid and no view.
    let view = s.sim.view_for(0);
    let seen: Vec<UnitHandle> = view.units().map(|u| u.handle).collect();
    assert!(s.units(&[1, 2, 3, 4]).iter().all(|h| !seen.contains(h)));
    let details = view
        .own_unit_details()
        .find(|u| u.info.handle == s.handles[0]);
    assert_eq!(details.unwrap().cargo.len(), 4);

    let drop = at(1500.0, 1200.0);
    s.unload(0, drop, false);
    s.run_until(90, "unload", |s| s.sim.transports().as_slice().is_empty());
    for k in 1..5 {
        assert!(s.alive(k), "unit {k} was not set down");
        let d = (s.pos(k) - drop).length();
        assert!(d < 60.0, "unit {k} is {d} m from the drop point");
        assert_eq!(s.sim.units().health()[s.row(k).unwrap()], health[k - 1]);
    }
    // The set-down units obey orders again, and the transport takes off.
    let units = s.units(&[1, 2, 3, 4]);
    s.command(
        0,
        CommandKind::Move {
            units,
            target: at(1500.0, 900.0),
        },
    );
    for _ in 0..40 * TICK_RATE_HZ {
        s.tick();
    }
    assert!((s.pos(1) - at(1500.0, 900.0)).length() < 60.0);
    let z = s.sim.units().positions()[s.row(0).unwrap()].z;
    assert!(z > 20.0, "the transport stays at {z} m");
}

#[test]
fn capacity_limits_what_boards() {
    // Ten one-slot units: eight board, two stay.
    let mut s = scene(10, UnitTypeId::LIGHT_TANK);
    s.load(&(1..11).collect::<Vec<_>>(), 0, false);
    s.run_until(60, "load", |s| s.cargo(0) == 8);
    for _ in 0..40 * TICK_RATE_HZ {
        s.tick();
    }
    assert_eq!(s.cargo(0), 8);
    assert_eq!((1..11).filter(|&k| s.alive(k)).count(), 2);

    // Three four-slot units: two board.
    let mut s = scene(3, UnitTypeId::HEAVY_ARTILLERY);
    s.load(&[1, 2, 3], 0, false);
    s.run_until(60, "load", |s| s.cargo(0) == 2);
    let e = s.sim.transports().as_slice()[0].clone();
    assert_eq!(e.used_slots(), 8);

    // A main battle tank and seven light tanks: the tank takes two
    // slots, so one light tank is left out.
    let mut units = vec![
        (0, UnitTypeId::TRANSPORT, at(200.0, 1000.0)),
        (0, UnitTypeId::MAIN_BATTLE_TANK, at(500.0, 1000.0)),
    ];
    for k in 0..7 {
        units.push((
            0,
            UnitTypeId::LIGHT_TANK,
            at(530.0 + 25.0 * k as f32, 1000.0),
        ));
    }
    let mut s = Scene::new(&units);
    s.load(&(1..9).collect::<Vec<_>>(), 0, false);
    s.run_until(60, "load", |s| s.cargo(0) == 7);
    assert!(s.alive(8), "the last light tank boarded past capacity");

    // Walkers, commanders and aircraft do not board, and nothing
    // happens.
    let mut s = Scene::new(&[
        (0, UnitTypeId::TRANSPORT, at(200.0, 1000.0)),
        (0, UnitTypeId::ASSAULT_WALKER, at(500.0, 1000.0)),
        (0, UnitTypeId::COMMANDER, at(560.0, 1000.0)),
        (0, UnitTypeId::GUNSHIP, at(600.0, 1000.0)),
        (1, UnitTypeId::LIGHT_TANK, at(650.0, 1000.0)),
    ]);
    s.load(&[1, 2, 3, 4], 0, false);
    s.tick();
    assert!(s.sim.transports().as_slice().is_empty());
}

#[test]
fn ferry_repeats_without_further_orders() {
    let pickup = at(500.0, 500.0);
    let dropoff = at(1500.0, 1500.0);
    let mut s = Scene::new(&[(0, UnitTypeId::TRANSPORT, at(200.0, 200.0))]);
    let transports = vec![s.handles[0]];
    s.command(
        0,
        CommandKind::Ferry {
            transports,
            pickup,
            dropoff,
        },
    );
    // Three waves of three units, each sent to the ferry once the last
    // has gone; the transport gets no other order.
    for wave in 0..3 {
        let base = s.handles.len();
        let units: Vec<_> = (0..3)
            .map(|k| {
                (
                    0,
                    UnitTypeId::LIGHT_TANK,
                    at(400.0 + 40.0 * k as f32, 700.0),
                )
            })
            .collect();
        s.spawn(&units);
        let ks: Vec<usize> = (base..base + 3).collect();
        let units = s.units(&ks);
        let transport = s.handles[0];
        s.command(0, CommandKind::SendToFerry { units, transport });
        s.run_until(240, "deliver a wave", |s| {
            ks.iter()
                .all(|&k| s.alive(k) && (s.pos(k) - dropoff).length() < 80.0)
        });
        let e = &s.sim.transports().as_slice()[0];
        assert!(
            matches!(e.jobs[..], [CarryJob::Ferry { .. }]),
            "wave {wave}: the ferry ended: {e:?}"
        );
    }
}

#[test]
fn factory_rally_at_a_ferry_sends_units_to_it() {
    let (map, info) = sim::MapSpec::Skirmish {
        seed: 3,
        samples: 201,
        players: 2,
    }
    .build();
    let mut sim = Sim::new_match(3, Arc::new(map), Arc::new(info), 2);
    let start = sim.map_info().starts[0];
    let mut seq = 0;
    let mut push = |sim: &mut Sim, kind: CommandKind| {
        seq += 1;
        let tick = sim.current_tick();
        sim.insert_command(Command {
            tick,
            player: 0,
            seq,
            kind,
        })
        .unwrap();
    };
    let factory_at = start + at(120.0, 0.0);
    push(
        &mut sim,
        CommandKind::DebugStructure {
            structure_type: sim::StructureTypeId::LAND_FACTORY_T1,
            pos: factory_at,
        },
    );
    push(
        &mut sim,
        CommandKind::DebugSpawn {
            pos: start + at(0.0, 150.0),
            unit_type: UnitTypeId::TRANSPORT,
        },
    );
    sim.tick();
    let u = sim.units();
    let t = (0..u.len())
        .find(|&i| u.types()[i] == UnitTypeId::TRANSPORT)
        .unwrap();
    let transport = u.handle_at(t);
    let factory = sim.structures().handle_at(0);
    let pickup = start + at(120.0, 150.0);
    let dropoff = sim.heightmap().extent() * 0.5;
    push(
        &mut sim,
        CommandKind::Ferry {
            transports: vec![transport],
            pickup,
            dropoff,
        },
    );
    push(
        &mut sim,
        CommandKind::SetRally {
            structures: vec![factory],
            pos: pickup + at(20.0, 0.0),
        },
    );
    push(
        &mut sim,
        CommandKind::QueueUnits {
            factories: vec![factory],
            unit_type: UnitTypeId::SCOUT,
            count: 2,
        },
    );
    let mut boarded = false;
    for _ in 0..240 * TICK_RATE_HZ {
        sim.tick();
        sim.check_invariants().unwrap();
        if sim.transports().passengers() > 0 {
            boarded = true;
            break;
        }
    }
    assert!(boarded, "no new unit boarded the ferry");
}

/// A transport with four tanks aboard, flying east to unload.
fn loaded_in_flight() -> Scene {
    let mut s = scene(4, UnitTypeId::LIGHT_TANK);
    s.load(&[1, 2, 3, 4], 0, false);
    s.unload(0, at(1800.0, 1000.0), true);
    s.run_until(60, "load", |s| s.cargo(0) == 4);
    for _ in 0..4 * TICK_RATE_HZ {
        s.tick();
    }
    s
}

#[test]
fn passengers_die_with_their_transport() {
    let mut s = loaded_in_flight();
    let z = s.sim.units().positions()[s.row(0).unwrap()].z;
    assert!(z > 20.0, "the transport flies at {z} m");
    let before = s.sim.stats();
    let wrecks = s.sim.wrecks().len();
    let units = vec![s.handles[0]];
    s.command(0, CommandKind::DebugKill { units });
    s.tick();
    let after = s.sim.stats();
    assert_eq!(after.died - before.died, 5);
    assert_eq!(after.lost[0] - before.lost[0], 5);
    assert_eq!(s.sim.falls().len(), 5);
    assert!(s.sim.transports().as_slice().is_empty());
    for k in 1..5 {
        assert!(!s.alive(k) && !s.carried(k));
    }
    // Each lands on an arc of its own and leaves a wreck there. Only the
    // transport's hull deals a blast where it lands.
    let falls = s.sim.falls().to_vec();
    let mut crashes = Vec::new();
    for _ in 0..30 * TICK_RATE_HZ {
        if s.sim.falls().is_empty() {
            break;
        }
        s.tick();
        let impacts = s.sim.impacts().iter();
        crashes.extend(impacts.filter(|i| i.radius > 0.0).map(|i| i.source));
    }
    assert!(s.sim.falls().is_empty());
    assert_eq!(s.sim.wrecks().len(), wrecks + 5);
    let spots: Vec<Vec2> = s.sim.wrecks().positions().iter().map(|p| p.xy()).collect();
    for (k, a) in spots.iter().enumerate() {
        assert!(spots[k + 1..].iter().all(|b| a != b), "two wrecks at {a:?}");
    }
    assert_eq!(s.sim.economy().player(0).unwrap().units, 0);

    // Only the transport's own fall dealt a crash blast.
    let blasts: Vec<_> = falls.iter().filter(|f| f.crash_blast().is_some()).collect();
    assert_eq!(blasts.len(), 1);
    assert_eq!(blasts[0].unit_type, UnitTypeId::TRANSPORT);
    assert_eq!(crashes, [blasts[0].id]);

    // Killed on the ground, while loading, it leaves the wrecks there.
    let mut s = scene(4, UnitTypeId::LIGHT_TANK);
    s.load(&[1, 2, 3, 4], 0, false);
    s.run_until(60, "board", |s| s.cargo(0) >= 1);
    let units = vec![s.handles[0]];
    let wrecks = s.sim.wrecks().len();
    let n = s.cargo(0);
    s.command(0, CommandKind::DebugKill { units });
    s.tick();
    // It hovers, so it falls the last few metres.
    s.run_until(10, "land", |s| s.sim.falls().is_empty());
    assert_eq!(s.sim.wrecks().len(), wrecks + 1 + n);
    // Those still waiting to board are released.
    s.tick();
    for k in 1..5 {
        if let Some(i) = s.row(k) {
            assert_eq!(s.sim.units().move_states()[i].group, sim::units::NO_GROUP);
        }
    }
}

#[test]
fn save_and_load_mid_flight() {
    let mut a = loaded_in_flight();
    let bytes = a.sim.save(&SaveInfo::default());
    let (mut b, _) = Sim::load(&bytes, Some(&a.sim)).unwrap();
    assert_eq!(b.state_hash(), a.sim.state_hash());
    assert!(b.save(&SaveInfo::default()) == bytes);
    for _ in 0..60 * TICK_RATE_HZ {
        assert_eq!(a.sim.tick(), b.tick());
    }
    // The tanks were set down in both.
    for k in 1..5 {
        assert!(a.alive(k));
        assert_eq!(b.units().dense_index(a.handles[k]), a.row(k));
    }
}

/// A busy scene: a load, a queued unload, and a ferry.
fn busy() -> Scene {
    let mut s = scene(6, UnitTypeId::LIGHT_TANK);
    s.spawn(&[(0, UnitTypeId::TRANSPORT, at(200.0, 300.0))]);
    s.load(&[1, 2, 3], 0, false);
    s.unload(0, at(1600.0, 1600.0), true);
    let transports = vec![s.handles[7]];
    s.command(
        0,
        CommandKind::Ferry {
            transports,
            pickup: at(600.0, 800.0),
            dropoff: at(1400.0, 400.0),
        },
    );
    let units = s.units(&[4, 5, 6]);
    let transport = s.handles[7];
    s.command(0, CommandKind::SendToFerry { units, transport });
    s
}

#[test]
fn thread_counts_match() {
    let run = || {
        let mut s = busy();
        (0..120 * TICK_RATE_HZ)
            .map(|_| s.sim.tick())
            .collect::<Vec<u64>>()
    };
    let in_pool = |threads| {
        ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(run)
    };
    assert_eq!(in_pool(1), in_pool(6));
}

#[test]
fn enemies_never_see_cargo() {
    let mut s = loaded_in_flight();
    // An enemy scout under the flight path sees the transport.
    s.spawn(&[(1, UnitTypeId::SCOUT, at(900.0, 1000.0))]);
    let scout = s.handles.len() - 1;
    let carried = s.units(&[1, 2, 3, 4]);
    let mut saw_transport = false;
    for _ in 0..20 * TICK_RATE_HZ {
        s.tick();
        let v = s.sim.view_for(1);
        for u in v.units() {
            assert!(!carried.contains(&u.handle));
            saw_transport |= u.handle == s.handles[0];
        }
        assert!(
            v.own_unit_details()
                .all(|u| u.info.handle == s.handles[scout])
        );
        if !s.carried(1) {
            break;
        }
    }
    assert!(saw_transport, "the scout never saw the transport");
}
