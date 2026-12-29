//! Lattice: rail, riding, assembly lines and the railway gun, with saves,
//! thread counts, and what other players see.

use std::sync::Arc;

use rayon::ThreadPoolBuilder;
use sim::{
    Command, CommandKind, Faction, Heightmap, MapInfo, SaveInfo, Sim, StructureHandle,
    StructureTypeId, TICK_RATE_HZ, UnitHandle, UnitTypeId, Vec2, WaypointKind,
};

/// 4 km square, 10 m between samples.
const SAMPLES: u32 = 401;
/// The deposit of the scenes, 600 m from the hub.
const DEPOSIT: Vec2 = Vec2::new(1_600.0, 1_000.0);
const HUB: Vec2 = Vec2::new(1_000.0, 1_000.0);

struct Scene {
    sim: Sim,
    seq: u32,
}

fn at(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y)
}

/// The middle of the cell that holds a point.
fn cell(x: f32, y: f32) -> Vec2 {
    Vec2::new(
        (x / 10.0).floor() * 10.0 + 5.0,
        (y / 10.0).floor() * 10.0 + 5.0,
    )
}

impl Scene {
    /// Player 0 plays Lattice on a map with one deposit; nobody owns
    /// anything yet.
    fn on(map: Heightmap) -> Self {
        let info = MapInfo {
            starts: vec![HUB, at(3_000.0, 3_000.0)],
            deposits: vec![DEPOSIT],
        };
        let mut sim = Sim::with_map(7, Arc::new(map), Arc::new(info));
        sim.set_faction(0, Faction::Lattice);
        Self { sim, seq: 0 }
    }

    fn new() -> Self {
        Self::on(Heightmap::flat(SAMPLES, SAMPLES))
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

    fn tick(&mut self) {
        self.sim.tick();
        self.sim.check_invariants().unwrap();
    }

    fn run(&mut self, secs: u32) {
        for _ in 0..secs * TICK_RATE_HZ {
            self.tick();
        }
    }

    fn run_until(&mut self, secs: u32, what: &str, done: impl Fn(&Self) -> bool) {
        for _ in 0..secs * TICK_RATE_HZ {
            if done(self) {
                return;
            }
            self.tick();
        }
        assert!(done(self), "{what}: not done after {secs} s");
    }

    /// Places finished structures of player 0 and returns their handles.
    fn build(&mut self, list: &[(StructureTypeId, Vec2)]) -> Vec<StructureHandle> {
        let before = self.sim.structures().len();
        for &(structure_type, pos) in list {
            self.command(
                0,
                CommandKind::DebugStructure {
                    structure_type,
                    pos,
                },
            );
        }
        self.tick();
        let s = self.sim.structures();
        assert_eq!(s.len(), before + list.len(), "a site was refused");
        (before..s.len()).map(|j| s.handle_at(j)).collect()
    }

    fn spawn(&mut self, player: u8, list: &[(UnitTypeId, Vec2)]) -> Vec<UnitHandle> {
        let before = self.sim.units().len();
        for &(unit_type, pos) in list {
            self.command(player, CommandKind::DebugSpawn { pos, unit_type });
        }
        self.tick();
        let u = self.sim.units();
        assert_eq!(u.len(), before + list.len());
        (before..u.len()).map(|i| u.handle_at(i)).collect()
    }

    /// Hubs at 1 km and 3 km along y = 1 km, joined by junctions 190 m
    /// apart. Returns the hubs, then the junctions.
    fn railway(&mut self) -> (Vec<StructureHandle>, Vec<StructureHandle>) {
        let hubs = self.build(&[
            (StructureTypeId::LATTICE_HUB, HUB),
            (StructureTypeId::LATTICE_HUB, at(3_000.0, 1_000.0)),
        ]);
        let track: Vec<_> = (1..=10)
            .map(|k| {
                let x = 1_000.0 + 181.0 * k as f32;
                (StructureTypeId::LATTICE_JUNCTION, cell(x, 1_000.0))
            })
            .collect();
        let junctions = self.build(&track);
        self.tick();
        assert!(self.sim.rail(0).nodes.iter().all(|n| n.linked));
        (hubs, junctions)
    }

    fn remove(&mut self, structures: Vec<StructureHandle>) {
        self.command(0, CommandKind::DebugRemoveStructure { structures });
        self.tick();
    }

    fn attack_move(&mut self, units: &[UnitHandle], target: Vec2) {
        let units = units.to_vec();
        self.command(0, CommandKind::AttackMove { units, target });
    }

    fn pos(&self, h: UnitHandle) -> Vec2 {
        let u = self.sim.units();
        u.positions()[u.dense_index(h).unwrap()].xy()
    }

    fn riding(&self) -> usize {
        self.sim.riding().count()
    }

    fn mass_income(&self) -> f32 {
        self.sim.economy().player(0).unwrap().mass_income
    }
}

/// Eight tanks west of the first hub.
fn tanks(s: &mut Scene) -> Vec<UnitHandle> {
    let list: Vec<_> = (0..8)
        .map(|k| {
            (
                UnitTypeId::LATTICE_LINE_TANK,
                at(850.0, 900.0 + 25.0 * k as f32),
            )
        })
        .collect();
    s.spawn(0, &list)
}

#[test]
fn a_match_starts_with_a_hub() {
    let info = MapInfo {
        starts: vec![at(600.0, 600.0), at(1_400.0, 1_400.0)],
        deposits: Vec::new(),
    };
    let mut sim = Sim::new_match(1, Arc::new(Heightmap::flat(201, 201)), Arc::new(info), 2);
    sim.set_faction(1, Faction::Lattice);
    sim.tick();
    sim.check_invariants().unwrap();
    let s = sim.structures();
    assert_eq!(s.len(), 1);
    assert_eq!(s.types()[0], StructureTypeId::LATTICE_HUB);
    assert_eq!(s.owners()[0], 1);
    assert!(s.is_complete(0));
    sim.tick();
    assert_eq!(sim.rail(1).nodes.len(), 1);
    assert!(sim.rail(0).nodes.is_empty());
}

#[test]
fn unlinked_extractors_pay_nothing() {
    let mut s = Scene::new();
    s.build(&[
        (StructureTypeId::LATTICE_HUB, HUB),
        (StructureTypeId::LATTICE_MASS_EXTRACTOR_T1, DEPOSIT),
    ]);
    s.run(1);
    assert_eq!(s.mass_income(), 0.0);
    s.build(&[
        (StructureTypeId::LATTICE_JUNCTION, cell(1_150.0, 1_000.0)),
        (StructureTypeId::LATTICE_JUNCTION, cell(1_300.0, 1_000.0)),
    ]);
    s.run(1);
    assert_eq!(s.mass_income(), 0.0, "the track stops 300 m short");
    s.build(&[(StructureTypeId::LATTICE_JUNCTION, cell(1_450.0, 1_000.0))]);
    s.run(1);
    let pay = StructureTypeId::LATTICE_MASS_EXTRACTOR_T1.def().mass_income;
    assert!(pay > 0.0);
    assert_eq!(s.mass_income(), pay);
}

#[test]
fn cutting_a_rail_stops_income_beyond_it() {
    let mut s = Scene::new();
    let line = |y: f32| [1_150.0, 1_300.0, 1_450.0].map(|x| cell(x, y));
    let track = |y| line(y).map(|p| (StructureTypeId::LATTICE_JUNCTION, p));
    s.build(&[
        (StructureTypeId::LATTICE_HUB, HUB),
        (StructureTypeId::LATTICE_MASS_EXTRACTOR_T1, DEPOSIT),
    ]);
    let track_a = s.build(&track(1_000.0));
    s.run(1);
    let pay = s.mass_income();
    assert!(pay > 0.0);
    s.remove(vec![track_a[1]]);
    s.run(1);
    assert_eq!(s.mass_income(), 0.0);
    // With a loop, one cut costs nothing.
    s.build(&[track(1_000.0)[1]]);
    let north = s.build(&track(1_100.0));
    s.remove(vec![track_a[0]]);
    s.run(1);
    assert_eq!(s.mass_income(), pay, "the other way round still pays");
    s.remove(vec![north[0]]);
    s.run(1);
    assert_eq!(s.mass_income(), 0.0);
}

/// Links are at most 200 m and do not cross ground that is too steep.
#[test]
fn links_need_passable_ground() {
    // A wall 60 m high along x = 1,300.
    let mut h = vec![0u16; (SAMPLES * SAMPLES) as usize];
    for y in 0..SAMPLES {
        for x in 128..133 {
            h[(y * SAMPLES + x) as usize] = 60 * 64;
        }
    }
    let mut s = Scene::on(Heightmap::from_raw(SAMPLES, SAMPLES, h));
    s.build(&[
        (StructureTypeId::LATTICE_JUNCTION, cell(1_000.0, 500.0)),
        (StructureTypeId::LATTICE_JUNCTION, cell(1_190.0, 500.0)),
        (StructureTypeId::LATTICE_JUNCTION, cell(1_190.0, 710.0)),
        (StructureTypeId::LATTICE_JUNCTION, cell(1_380.0, 500.0)),
    ]);
    s.tick();
    let net = s.sim.rail(0);
    assert_eq!(net.nodes.len(), 4);
    assert_eq!(net.links, [(0, 1)]);
    assert!(net.nodes.iter().all(|n| !n.linked), "there is no hub");
}

/// An order for an extractor away from the network also orders the
/// junctions that link it.
#[test]
fn an_extractor_brings_its_track() {
    let mut s = Scene::new();
    s.build(&[
        (StructureTypeId::LATTICE_HUB, HUB),
        (StructureTypeId::LATTICE_ENERGY_STORAGE, at(700.0, 700.0)),
    ]);
    let e = s.spawn(
        0,
        &[(UnitTypeId::LATTICE_ENGINEER_T1, at(1_100.0, 1_050.0))],
    );
    let extractor = StructureTypeId::LATTICE_MASS_EXTRACTOR_T1;
    let route = s.sim.rail_route(0, extractor, DEPOSIT);
    assert!((2..=3).contains(&route.len()), "{route:?}");
    s.command(
        0,
        CommandKind::Build {
            units: e.clone(),
            structure_type: extractor,
            pos: DEPOSIT,
            queue: false,
        },
    );
    s.tick();
    let i = s.sim.units().dense_index(e[0]).unwrap();
    assert_eq!(s.sim.units().work()[i].jobs.len(), route.len() + 1);
    // A second order counts the track already ordered.
    let near = at(1_500.0, 1_060.0);
    assert!(
        s.sim
            .rail_route(0, StructureTypeId::LATTICE_HUB, near)
            .is_empty()
    );
}

/// One order's track search has a bounded cost: walled off, it gives up.
#[test]
fn no_way_gives_no_track() {
    let mut h = vec![0u16; (SAMPLES * SAMPLES) as usize];
    for y in 0..SAMPLES {
        for x in 128..133 {
            h[(y * SAMPLES + x) as usize] = 60 * 64;
        }
    }
    let mut s = Scene::on(Heightmap::from_raw(SAMPLES, SAMPLES, h));
    s.build(&[(StructureTypeId::LATTICE_HUB, HUB)]);
    let hub = StructureTypeId::LATTICE_HUB;
    assert!(s.sim.rail_route(0, hub, at(2_000.0, 1_000.0)).is_empty());
    assert!(!s.sim.rail_route(0, hub, at(1_000.0, 2_000.0)).is_empty());
}

#[test]
fn assembly_line_speeds_up_and_resets() {
    let mut s = Scene::new();
    // Income enough for a full rate throughout.
    s.sim.set_income_multiplier(0, 200.0);
    let link =
        [1_150.0, 1_300.0, 1_450.0].map(|x| (StructureTypeId::LATTICE_JUNCTION, cell(x, 1_000.0)));
    let mut list = vec![
        (StructureTypeId::LATTICE_HUB, HUB),
        (StructureTypeId::LATTICE_MASS_EXTRACTOR_T1, DEPOSIT),
        (
            StructureTypeId::LATTICE_ENERGY_GENERATOR_T3,
            at(2_500.0, 2_500.0),
        ),
        (StructureTypeId::LATTICE_MASS_STORAGE, at(2_700.0, 2_500.0)),
        (
            StructureTypeId::LATTICE_ENERGY_STORAGE,
            at(2_900.0, 2_500.0),
        ),
    ];
    list.extend(link);
    list.push((
        StructureTypeId::LATTICE_LAND_FACTORY_T1,
        at(2_000.0, 2_000.0),
    ));
    let built = s.build(&list);
    let factory = *built.last().unwrap();
    let tank = UnitTypeId::LATTICE_LINE_TANK;
    s.command(
        0,
        CommandKind::QueueUnits {
            factories: vec![factory],
            unit_type: tank,
            count: 30,
        },
    );
    let rate = |s: &Scene| {
        let v = s.sim.view_for(0);
        v.assembly_line(factory).map_or(1.0, |l| l.rate)
    };
    let mut rates = vec![rate(&s)];
    let mut made_at = Vec::new();
    let mut seen = 0;
    for _ in 0..4_000 {
        s.tick();
        let n = s.sim.stats().produced;
        if n > seen {
            seen = n;
            rates.push(rate(&s));
            made_at.push(s.sim.current_tick());
        }
        if n == 22 {
            break;
        }
    }
    assert!(rates.len() == 23, "{} built", rates.len() - 1);
    for (k, r) in rates.iter().enumerate() {
        let want = (1.0 + 0.05 * k as f32).min(2.0);
        assert!((r - want).abs() < 1e-5, "after {k}: {r}");
    }
    // The factory really is faster: twice, by the end.
    let took = |k: usize| (made_at[k] - made_at[k - 1]) as f32;
    let ratio = took(1) / took(21);
    assert!((1.7..2.1).contains(&ratio), "{ratio} times faster");
    // Nobody else sees it.
    assert!(s.sim.view_for(1).assembly_line(factory).is_none());
    // Idle for less than 30 s keeps the line; longer ends it.
    s.command(
        0,
        CommandKind::DequeueUnits {
            factories: vec![factory],
            unit_type: tank,
            count: 30,
        },
    );
    s.run_until(20, "the last tank", |s| {
        s.sim
            .view_for(0)
            .own_structure_details()
            .all(|f| f.factory.current.is_none())
    });
    s.run(25);
    assert_eq!(rate(&s), 2.0);
    s.run(6);
    assert_eq!(rate(&s), 1.0);
    // So does another type.
    for (unit_type, count) in [(tank, 2), (UnitTypeId::LATTICE_FIELD_GUN, 1)] {
        s.command(
            0,
            CommandKind::QueueUnits {
                factories: vec![factory],
                unit_type,
                count,
            },
        );
    }
    let done = s.sim.stats().produced;
    s.run_until(60, "a tank", |s| s.sim.stats().produced == done + 1);
    assert_eq!(rate(&s), 1.05);
    s.run_until(60, "the next", |s| s.sim.stats().produced == done + 2);
    assert_eq!(rate(&s), 1.0, "the field gun has started");
}

#[test]
fn units_ride_rail_between_hubs() {
    let mut s = Scene::new();
    s.railway();
    let units = tanks(&mut s);
    let goal = at(3_400.0, 1_000.0);
    s.attack_move(&units, goal);
    let start = s.sim.current_tick();
    s.run_until(40, "boarding", |s| s.riding() == 8);
    assert_eq!(s.sim.mechanic_uses(0), 8);
    // Riders are off the map, but count as units.
    assert_eq!(s.sim.units().len(), 0);
    assert_eq!(s.sim.economy().player(0).unwrap().units, 8);
    s.run_until(60, "the ride", |s| s.riding() == 0);
    // All of them get off together, at the far hub.
    for &h in &units {
        let d = (s.pos(h) - at(3_000.0, 1_000.0)).length();
        assert!(d < 80.0, "{d} m from the hub");
    }
    s.run_until(60, "the walk", |s| {
        units.iter().all(|&h| (s.pos(h) - goal).length() < 60.0)
    });
    let secs = (s.sim.current_tick() - start) / TICK_RATE_HZ;
    let walk = (goal.x - 850.0) / UnitTypeId::LATTICE_LINE_TANK.def().max_speed;
    assert!(
        (secs as f32) < 0.8 * walk,
        "{secs} s against {walk} s on foot"
    );
}

/// A march, a short order, a patrol, and another faction's units walk.
#[test]
fn some_orders_walk() {
    let far = at(3_400.0, 1_000.0);
    let order = |kind, target| {
        move |units: Vec<UnitHandle>| CommandKind::Waypoint {
            units,
            target,
            kind,
            queue: false,
            facing: None,
        }
    };
    let rides = |f: &dyn Fn(Vec<UnitHandle>) -> CommandKind| {
        let mut s = Scene::new();
        s.railway();
        let units = tanks(&mut s);
        let kind = f(units);
        s.command(0, kind);
        s.run(30);
        s.sim.mechanic_uses(0) > 0
    };
    assert!(rides(&order(WaypointKind::Move, far)));
    assert!(!rides(&order(WaypointKind::Move, at(1_200.0, 1_000.0))));
    assert!(!rides(&order(WaypointKind::Patrol, far)));
    assert!(!rides(&|units| CommandKind::March {
        units,
        target: far,
        kind: WaypointKind::Move,
        queue: false,
        facing: None,
    }));
}

/// Waypoints queued behind a ride are kept.
#[test]
fn queued_waypoints_follow_the_ride() {
    let mut s = Scene::new();
    s.railway();
    let units = tanks(&mut s);
    let end = at(3_400.0, 1_400.0);
    for (k, target) in [at(3_400.0, 1_000.0), end].into_iter().enumerate() {
        s.command(
            0,
            CommandKind::Waypoint {
                units: units.clone(),
                target,
                kind: WaypointKind::Move,
                queue: k > 0,
                facing: None,
            },
        );
    }
    s.run_until(40, "boarding", |s| s.riding() == 8);
    s.run_until(200, "the second point", |s| {
        s.riding() == 0 && units.iter().all(|&h| (s.pos(h) - end).length() < 60.0)
    });
}

/// A hub takes on at most 8 units a second.
#[test]
fn hubs_board_eight_a_second() {
    let mut s = Scene::new();
    s.railway();
    let list: Vec<_> = (0..40)
        .map(|k| {
            let pos = at(900.0 + 12.0 * (k % 8) as f32, 930.0 + 12.0 * (k / 8) as f32);
            (UnitTypeId::LATTICE_LINE_TANK, pos)
        })
        .collect();
    let units = s.spawn(0, &list);
    s.attack_move(&units, at(3_400.0, 1_000.0));
    let mut counts = Vec::new();
    for _ in 0..600 {
        s.tick();
        counts.push(s.sim.mechanic_uses(0));
        if counts.last() == Some(&40) {
            break;
        }
    }
    assert_eq!(counts.last(), Some(&40), "all aboard");
    let most = counts.windows(11).map(|w| w[10] - w[0]).max();
    assert_eq!(most, Some(8));
}

/// Track cut ahead: riders take another way, or else get off at the last
/// node and walk.
#[test]
fn cut_track_sends_riders_round_or_off() {
    let mut s = Scene::new();
    let (_, junctions) = s.railway();
    let units = tanks(&mut s);
    let goal = at(3_400.0, 1_000.0);
    s.attack_move(&units, goal);
    s.run_until(40, "boarding", |s| s.riding() == 8);
    s.remove(vec![junctions[7]]);
    s.run_until(60, "getting off", |s| s.riding() == 0);
    for &h in &units {
        let x = s.pos(h).x;
        assert!((2_100.0..2_500.0).contains(&x), "off at {x}");
    }
    s.run_until(150, "the walk", |s| {
        units.iter().all(|&h| (s.pos(h) - goal).length() < 60.0)
    });

    // The same with a way round.
    let mut s = Scene::new();
    let (_, junctions) = s.railway();
    let detour: Vec<_> = (6..=10)
        .map(|k| {
            let x = 1_000.0 + 181.0 * k as f32;
            (StructureTypeId::LATTICE_JUNCTION, cell(x, 1_080.0))
        })
        .collect();
    s.build(&detour);
    let units = tanks(&mut s);
    s.attack_move(&units, goal);
    s.run_until(40, "boarding", |s| s.riding() == 8);
    s.remove(vec![junctions[7]]);
    s.run_until(60, "the ride", |s| s.riding() == 0);
    assert!(units.iter().all(|&h| s.pos(h).x > 2_900.0));

    // All the track gone: they get off where they are, unharmed.
    let mut s = Scene::new();
    let (hubs, junctions) = s.railway();
    let units = tanks(&mut s);
    s.attack_move(&units, goal);
    s.run_until(40, "boarding", |s| s.riding() == 8);
    s.run(5);
    s.remove(hubs.into_iter().chain(junctions).collect());
    s.tick();
    assert_eq!(s.riding(), 0);
    assert!(units.iter().all(|&h| s.pos(h).x > 1_000.0));
    assert_eq!(s.sim.stats().died, 0);
}

/// Riders of a player who loses die with the rest.
#[test]
fn riders_of_a_defeated_player_die() {
    let mut s = Scene::new();
    s.railway();
    let com = s.spawn(0, &[(UnitTypeId::COMMANDER, at(600.0, 600.0))]);
    s.spawn(1, &[(UnitTypeId::COMMANDER, at(3_600.0, 3_600.0))]);
    let units = tanks(&mut s);
    s.attack_move(&units, at(3_400.0, 1_000.0));
    s.run_until(40, "boarding", |s| s.riding() == 8);
    s.command(0, CommandKind::DebugKill { units: com });
    s.run(20);
    assert_eq!(s.riding(), 0);
    assert_eq!(s.sim.economy().player(0).unwrap().units, 0);
    assert_eq!(s.sim.stats().lost[0], 9);
}

fn mid_ride() -> (Scene, Vec<UnitHandle>) {
    let mut s = Scene::new();
    s.railway();
    let units = tanks(&mut s);
    s.attack_move(&units, at(3_400.0, 1_000.0));
    s.run_until(40, "boarding", |s| s.riding() == 5);
    s.run(1);
    (s, units)
}

#[test]
fn save_and_load_mid_ride() {
    let (mut a, units) = mid_ride();
    let bytes = a.sim.save(&SaveInfo::default());
    let (mut b, _) = Sim::load(&bytes, Some(&a.sim)).unwrap();
    assert_eq!(b.state_hash(), a.sim.state_hash());
    assert!(b.save(&SaveInfo::default()) == bytes);
    assert_eq!(b.rail(0), a.sim.rail(0));
    for _ in 0..90 * TICK_RATE_HZ {
        assert_eq!(a.sim.tick(), b.tick());
    }
    assert_eq!(a.riding(), 0);
    for h in units {
        assert!(a.sim.units().dense_index(h).is_some());
        assert_eq!(b.units().dense_index(h), a.sim.units().dense_index(h));
    }
}

#[test]
fn thread_counts_match() {
    let run = || {
        let mut s = Scene::new();
        let (_, junctions) = s.railway();
        let units = tanks(&mut s);
        s.attack_move(&units, at(3_400.0, 1_000.0));
        let mut out = Vec::new();
        for t in 0..90 * TICK_RATE_HZ {
            if t == 25 * TICK_RATE_HZ {
                s.remove(vec![junctions[8]]);
            }
            out.push(s.sim.tick());
        }
        assert!(s.sim.mechanic_uses(0) > 0);
        out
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

/// Riders pass an enemy scout unseen, and the enemy's view holds nothing
/// of the network but the structures it sees.
#[test]
fn enemies_never_see_riders() {
    let (mut s, units) = mid_ride();
    s.spawn(1, &[(UnitTypeId::SCOUT, at(2_000.0, 1_050.0))]);
    let mut on_board = 0;
    while s.riding() > 0 {
        s.tick();
        let hidden: Vec<_> = s.sim.riding().map(|(_, r)| r.handle).collect();
        on_board = on_board.max(hidden.len());
        let v = s.sim.view_for(1);
        assert!(v.rail().nodes.is_empty());
        assert_eq!(v.riders().count(), 0);
        assert!(v.units().all(|u| !hidden.contains(&u.handle)));
        // Every blip is something on the map.
        let on_map = s.sim.units().len() + s.sim.structures().len();
        assert!(v.blips().len() <= on_map);
        assert_eq!(s.sim.view_for(0).riders().count(), hidden.len());
    }
    assert_eq!(on_board, units.len());
}
