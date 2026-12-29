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

/// Whether a player's track runs over any structure but a junction.
fn track_over_buildings(sim: &Sim, player: u8) -> bool {
    let (net, s) = (sim.rail(player), sim.structures());
    net.links.iter().any(|&(a, b)| {
        let ends = (net.nodes[a as usize].pos, net.nodes[b as usize].pos);
        (0..s.len()).any(|j| {
            s.types()[j] != StructureTypeId::LATTICE_JUNCTION
                && sim::track_crosses(&s.footprints()[j], ends.0, ends.1)
        })
    })
}

/// New track goes round the buildings in its way, and still links.
#[test]
fn new_track_goes_round_buildings() {
    let mut s = Scene::new();
    let block = StructureTypeId::LATTICE_ENERGY_GENERATOR_T3;
    s.build(&[
        (StructureTypeId::LATTICE_HUB, HUB),
        (block, at(1_250.0, 950.0)),
        (block, at(1_250.0, 1_050.0)),
    ]);
    let extractor = StructureTypeId::LATTICE_MASS_EXTRACTOR_T1;
    let route = s.sim.rail_route(0, extractor, DEPOSIT);
    assert!(!route.is_empty());
    let mut list = vec![(extractor, DEPOSIT)];
    list.extend(
        route
            .iter()
            .map(|&p| (StructureTypeId::LATTICE_JUNCTION, p)),
    );
    s.build(&list);
    s.tick();
    assert!(s.sim.rail(0).nodes.iter().all(|n| n.linked), "{route:?}");
    assert!(!track_over_buildings(&s.sim, 0));
}

/// A player cannot build on its own track, but for the junctions and
/// extractors that track then links to.
#[test]
fn nothing_is_built_on_track() {
    let mut s = Scene::new();
    s.railway();
    let site = |s: &Scene, player, t, p| s.sim.check_site(player, t, p).is_some();
    let depot = StructureTypeId::LATTICE_ENERGY_STORAGE;
    let on = at(2_000.0, 1_000.0);
    assert!(!site(&s, 0, depot, on));
    assert!(!site(&s, 0, StructureTypeId::LATTICE_HUB, on));
    assert!(site(&s, 0, depot, at(2_000.0, 1_060.0)));
    let links = s.sim.rail(0).links.len();
    assert!(site(&s, 0, StructureTypeId::LATTICE_JUNCTION, on));
    // Another player's building is not refused, and cuts the track.
    let other = StructureTypeId::ENERGY_STORAGE;
    assert!(site(&s, 1, other, on));
    s.command(
        1,
        CommandKind::DebugStructure {
            structure_type: other,
            pos: on,
        },
    );
    s.tick();
    s.tick();
    let net = s.sim.rail(0);
    assert_eq!(net.links.len(), links - 1);
    assert!(!track_over_buildings(&s.sim, 0));
    // It links again once the building is gone.
    let j = s.sim.structures().len() - 1;
    let h = s.sim.structures().handle_at(j);
    s.command(
        1,
        CommandKind::DebugRemoveStructure {
            structures: vec![h],
        },
    );
    s.tick();
    s.tick();
    assert_eq!(s.sim.rail(0).links.len(), links);
}

/// Ordered track keeps its ground too, and a building ordered first is
/// given up if track gets there before it.
#[test]
fn ordered_track_and_buildings_do_not_meet() {
    let mut s = Scene::new();
    s.build(&[(StructureTypeId::LATTICE_HUB, HUB)]);
    let e = s.spawn(
        0,
        &[
            (UnitTypeId::LATTICE_ENGINEER_T1, at(1_100.0, 1_050.0)),
            (UnitTypeId::LATTICE_ENGINEER_T1, at(700.0, 1_600.0)),
        ],
    );
    let depot = StructureTypeId::LATTICE_ENERGY_STORAGE;
    let order = |s: &mut Scene, unit, structure_type, pos| {
        s.command(
            0,
            CommandKind::Build {
                units: vec![unit],
                structure_type,
                pos,
                queue: false,
            },
        );
        s.tick();
    };
    let jobs = |s: &Scene, h| {
        let u = s.sim.units();
        u.work()[u.dense_index(h).unwrap()].jobs.len()
    };
    let between = at(1_000.0, 1_600.0);
    order(&mut s, e[1], depot, between);
    assert_eq!(jobs(&s, e[1]), 1);
    // Junctions either side of it, there before the engineer is.
    let j = StructureTypeId::LATTICE_JUNCTION;
    s.build(&[(j, cell(920.0, 1_600.0)), (j, cell(1_080.0, 1_600.0))]);
    s.run_until(60, "the job is given up", |s| jobs(s, e[1]) == 0);
    assert!(s.sim.structures().types().iter().all(|&t| t != depot));
    // Track that is only ordered.
    order(
        &mut s,
        e[0],
        StructureTypeId::LATTICE_MASS_EXTRACTOR_T1,
        DEPOSIT,
    );
    let i = s.sim.units().dense_index(e[0]).unwrap();
    let sites: Vec<Vec2> = (s.sim.units().work()[i].jobs.iter())
        .filter_map(|j| match j {
            sim::Job::Build { footprint, .. } => Some(footprint.centre()),
            _ => None,
        })
        .collect();
    assert!(sites.len() >= 2);
    let mid = (sites[0] + sites[1]) * 0.5;
    assert!(s.sim.check_site(0, depot, mid).is_none());
    assert!(
        s.sim
            .check_site(1, StructureTypeId::ENERGY_STORAGE, mid)
            .is_some()
    );
}

/// An extractor on a deposit that track already crosses joins that track.
#[test]
fn an_extractor_joins_the_track_over_its_deposit() {
    let mut s = Scene::new();
    let j = StructureTypeId::LATTICE_JUNCTION;
    let ends = [DEPOSIT.x - 80.0, DEPOSIT.x + 80.0].map(|x| (j, cell(x, DEPOSIT.y)));
    s.build(&ends);
    s.tick();
    assert_eq!(s.sim.rail(0).links, [(0, 1)]);
    s.build(&[(StructureTypeId::LATTICE_MASS_EXTRACTOR_T1, DEPOSIT)]);
    s.tick();
    assert_eq!(s.sim.rail(0).links, [(0, 2), (1, 2)]);
    assert!(!track_over_buildings(&s.sim, 0));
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

/// Walls the first hub in 75 m out on every side, with one gap a cell wide
/// to the west: small units get through, larger ones do not. Where track
/// runs through the wall, junctions fill it.
fn wall_in(s: &mut Scene) {
    use StructureTypeId as S;
    // Yards 30 m square stand wall to wall.
    let mut list = Vec::new();
    for k in 0..6 {
        let along = -70.0 + 30.0 * k as f32;
        for out in [-70.0, 80.0] {
            let mut pieces = vec![at(along, out)];
            if (1..5).contains(&k) && (out > 0.0 || k != 2) {
                pieces.push(at(out, along));
            }
            for p in pieces {
                let yard = S::LATTICE_ENERGY_STORAGE;
                if s.sim.check_site(0, yard, HUB + p).is_some() {
                    list.push((yard, HUB + p));
                    continue;
                }
                for c in 0..9 {
                    let c = at((c % 3) as f32 - 1.0, (c / 3) as f32 - 1.0) * 10.0;
                    list.push((S::LATTICE_JUNCTION, HUB + p + c));
                }
            }
        }
    }
    // A post 20 m square fills all but 10 m of the gap.
    list.push((S::LATTICE_POINT_DEFENCE_T1, HUB + at(-70.0, -15.0)));
    s.build(&list);
}

/// A line tank and a heavy one west of the first hub, outside its walls.
fn small_and_heavy(s: &mut Scene) -> (UnitHandle, UnitHandle) {
    let u = s.spawn(
        0,
        &[
            (UnitTypeId::LATTICE_LINE_TANK, at(800.0, 980.0)),
            (UnitTypeId::LATTICE_HEAVY_TANK, at(800.0, 1_020.0)),
        ],
    );
    (u[0], u[1])
}

/// Units board only at hubs they can walk to: a small unit goes through a
/// gap that is too narrow for a heavy one, which walks instead.
#[test]
fn units_too_big_for_the_way_to_a_hub_walk() {
    let mut s = Scene::new();
    s.railway();
    wall_in(&mut s);
    let (small, heavy) = small_and_heavy(&mut s);
    let goal = at(3_400.0, 1_000.0);
    s.attack_move(&[small], goal);
    s.attack_move(&[heavy], goal);
    s.run_until(60, "the small unit boards", |s| s.riding() == 1);
    assert!(s.sim.units().dense_index(small).is_none());
    s.run_until(400, "the heavy unit walks there", |s| {
        s.sim.units().dense_index(heavy).is_some() && (s.pos(heavy) - goal).length() < 60.0
    });
    assert_eq!(s.sim.mechanic_uses(0), 1);
}

/// With another hub in reach, a unit shut out of the nearest one boards
/// there.
#[test]
fn units_shut_out_of_a_hub_use_another() {
    let mut s = Scene::new();
    s.railway();
    s.build(&[(StructureTypeId::LATTICE_HUB, at(1_000.0, 1_180.0))]);
    s.tick();
    assert!(s.sim.rail(0).nodes.iter().all(|n| n.linked));
    wall_in(&mut s);
    let (_, heavy) = small_and_heavy(&mut s);
    s.attack_move(&[heavy], at(3_400.0, 1_000.0));
    s.run_until(60, "boarding", |s| s.riding() == 1);
}

/// Buildings that shut waiting units out of their hub send them on by
/// foot, with their orders. Saves and thread counts give the same match.
#[test]
fn units_shut_out_while_they_wait_walk() {
    let run = |reload: bool| {
        let mut s = Scene::new();
        s.railway();
        let (small, heavy) = small_and_heavy(&mut s);
        let goal = at(3_400.0, 1_000.0);
        s.attack_move(&[small, heavy], goal);
        s.run(1);
        wall_in(&mut s);
        if reload {
            let bytes = s.sim.save(&SaveInfo::default());
            s.sim = Sim::load(&bytes, Some(&s.sim)).unwrap().0;
        }
        s.run_until(60, "the small unit boards", |s| s.riding() == 1);
        s.run_until(400, "both get there", |s| {
            [small, heavy].iter().all(|&h| {
                s.sim.units().dense_index(h).is_some() && (s.pos(h) - goal).length() < 60.0
            })
        });
        assert_eq!(s.sim.mechanic_uses(0), 1);
        (s.sim.current_tick(), s.sim.state_hash())
    };
    let in_pool = |threads, reload| {
        ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| run(reload))
    };
    let one = in_pool(1, false);
    assert_eq!(one, in_pool(6, false));
    assert_eq!(one, in_pool(1, true));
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

/// Metres from a point to the player's nearest track.
fn off_track(s: &Scene, p: Vec2) -> f32 {
    let net = s.sim.rail(0);
    let ends = net
        .links
        .iter()
        .map(|&(a, b)| (net.nodes[a as usize].pos, net.nodes[b as usize].pos));
    ends.map(|(a, b)| {
        let along = b - a;
        let t = ((p - a).dot(along) / along.length_squared()).clamp(0.0, 1.0);
        (a + along * t - p).length()
    })
    .fold(f32::INFINITY, f32::min)
}

fn gun(s: &mut Scene, pos: Vec2) -> UnitHandle {
    s.spawn(0, &[(UnitTypeId::LATTICE_RAILWAY_GUN, pos)])[0]
}

fn health(s: &Scene, h: UnitHandle) -> Option<f32> {
    let u = s.sim.units();
    u.dense_index(h).map(|i| u.health()[i])
}

/// A railway gun deploys, fires one slug through everything on its line,
/// packs, and drives without ever leaving its track.
#[test]
fn railway_gun_pierces_and_stays_on_track() {
    let mut s = Scene::new();
    let (_, junctions) = s.railway();
    // A branch north from the fifth junction.
    let fifth = 1_000.0 + 181.0 * 5.0;
    let branch: Vec<_> = (1..=4)
        .map(|k| {
            let y = 1_000.0 + 180.0 * k as f32;
            (StructureTypeId::LATTICE_JUNCTION, cell(fifth, y))
        })
        .collect();
    s.build(&branch);
    // It appears on the track, though the point is beside it.
    let g = gun(&mut s, at(1_200.0, 1_030.0));
    assert!(off_track(&s, s.pos(g)) < 0.1);
    // Along the branch and back: never off the track, never fast.
    for goal in [at(fifth, 1_720.0), at(2_600.0, 1_000.0)] {
        s.attack_move(&[g], goal);
        let (mut last, mut most) = (s.pos(g), 0.0f32);
        for _ in 0..150 * TICK_RATE_HZ {
            s.tick();
            let p = s.pos(g);
            assert!(off_track(&s, p) < 0.1, "at {p:?}");
            most = most.max((p - last).length());
            last = p;
        }
        assert!((last - goal).length() < 10.0, "at {last:?}, not {goal:?}");
        assert!((1.3..1.6).contains(&most), "{most} m in a tick");
    }

    // Four walkers in a line, one behind the other, and one beside it.
    let walkers: Vec<_> = [700.0, 900.0, 1_100.0, 1_300.0]
        .map(|d| (UnitTypeId::ASSAULT_WALKER, at(2_600.0, 1_000.0 + d)))
        .into_iter()
        .chain([(UnitTypeId::ASSAULT_WALKER, at(2_680.0, 1_900.0))])
        .collect();
    let foes = s.spawn(1, &walkers);
    s.spawn(0, &[(UnitTypeId::LATTICE_SPOTTER, at(2_600.0, 1_800.0))]);
    let full = UnitTypeId::ASSAULT_WALKER.def().health;
    s.run_until(30, "a shot", |s| s.sim.beams().iter().any(|b| b.owner == 0));
    s.tick();
    let hurt = |h| health(&s, h).is_none_or(|x| x < full);
    assert!(foes[..4].iter().all(|&h| hurt(h)), "the slug pierces");
    assert!(!hurt(foes[4]), "it has no blast");
    assert_eq!(s.sim.view_for(0).deployed(g), Some(1.0));

    // Told to drive off, it packs first.
    let stood = s.pos(g);
    let units = vec![g];
    let target = at(1_000.0, 1_000.0);
    s.command(0, CommandKind::Move { units, target });
    s.run(4);
    assert_eq!(s.pos(g), stood);
    s.run(3);
    assert!((s.pos(g) - stood).length() > 5.0);
    // Cut off, it stops at the end of its track.
    s.remove(vec![junctions[2]]);
    s.run(120);
    let end = 1_000.0 + 181.0 * 4.0;
    assert!((s.pos(g).x - end).abs() < 10.0, "at {:?}", s.pos(g));
}

/// The slug stops at an enemy shield, which takes its damage, and at a
/// ridge; behind either, nobody is hurt.
#[test]
fn railway_gun_is_stopped_by_shields() {
    let mut s = Scene::new();
    s.railway();
    s.spawn(1, &[(UnitTypeId::COMMANDER, at(3_800.0, 200.0))]);
    // One walker short of the shield, one under it.
    let shield = at(2_000.0, 2_400.0);
    s.command(
        1,
        CommandKind::DebugStructure {
            structure_type: StructureTypeId::SHIELD_GENERATOR,
            pos: shield,
        },
    );
    s.command(
        1,
        CommandKind::DebugStructure {
            structure_type: StructureTypeId::ENERGY_GENERATOR_T3,
            pos: at(3_400.0, 3_400.0),
        },
    );
    s.tick();
    let row = |s: &Scene| {
        let types = s.sim.structures().types();
        let is = |&t: &StructureTypeId| t == StructureTypeId::SHIELD_GENERATOR;
        types.iter().position(is).unwrap()
    };
    s.run_until(40, "the shield", |s| {
        s.sim.structures().shields()[row(s)].is_up()
    });
    s.run(10);
    let g = gun(&mut s, at(2_000.0, 1_000.0));
    let walker = UnitTypeId::ASSAULT_WALKER;
    let foes = s.spawn(
        1,
        &[
            (walker, at(2_000.0, 2_000.0)),
            (walker, at(2_000.0, 2_350.0)),
        ],
    );
    s.spawn(0, &[(UnitTypeId::LATTICE_SPOTTER, at(2_000.0, 1_900.0))]);
    s.run_until(30, "a shot", |s| s.sim.beams().iter().any(|b| b.owner == 0));
    let hit = *s.sim.impacts().iter().find(|i| i.shield.is_some()).unwrap();
    assert!((hit.pos.y - 2_200.0).abs() < 10.0, "{hit:?}");
    s.tick();
    let full = walker.def().health;
    assert!(health(&s, foes[0]).is_none_or(|h| h < full));
    assert_eq!(health(&s, foes[1]), Some(full));
    let pool = s.sim.structures().shields()[row(&s)].hp;
    assert_eq!(pool, 0.0, "the shield took it");
    assert!(s.sim.view_for(1).deployed(g).is_none());
}

/// No line of fire, no shot: a ridge between the gun and its target.
#[test]
fn railway_gun_needs_a_line_of_fire() {
    let mut h = vec![0u16; (SAMPLES * SAMPLES) as usize];
    for y in 150..155 {
        for x in 0..SAMPLES {
            h[(y * SAMPLES + x) as usize] = 60 * 64;
        }
    }
    let mut s = Scene::on(Heightmap::from_raw(SAMPLES, SAMPLES, h));
    s.railway();
    gun(&mut s, at(2_000.0, 1_000.0));
    s.spawn(1, &[(UnitTypeId::ASSAULT_WALKER, at(2_000.0, 1_900.0))]);
    s.spawn(0, &[(UnitTypeId::LATTICE_SPOTTER, at(2_000.0, 1_800.0))]);
    for _ in 0..200 {
        s.tick();
        assert!(s.sim.beams().iter().all(|b| b.owner != 0));
    }
}

/// A gun told to attack a structure out of range drives until it can
/// shoot, and goes on alike after a save.
#[test]
fn railway_gun_attacks_and_survives_a_save() {
    let mut s = Scene::new();
    s.railway();
    let g = gun(&mut s, HUB);
    let kind = CommandKind::DebugStructure {
        structure_type: StructureTypeId::MASS_STORAGE,
        pos: at(3_900.0, 2_000.0),
    };
    s.command(1, kind);
    s.tick();
    let last = s.sim.structures().len() - 1;
    let target = s.sim.structures().handle_at(last);
    s.spawn(0, &[(UnitTypeId::LATTICE_SPOTTER, at(3_800.0, 1_900.0))]);
    s.run(1);
    let units = vec![g];
    let target = sim::Target::Structure(target);
    s.command(0, CommandKind::Attack { units, target });
    s.run(8);
    assert!(s.pos(g).x > 1_010.0, "it closes in");
    let bytes = s.sim.save(&SaveInfo::default());
    let (mut b, _) = Sim::load(&bytes, Some(&s.sim)).unwrap();
    assert!(b.save(&SaveInfo::default()) == bytes);
    let mut fired = false;
    for _ in 0..60 * TICK_RATE_HZ {
        assert_eq!(s.sim.tick(), b.tick());
        fired |= s.sim.beams().iter().any(|b| b.owner == 0);
    }
    assert!(fired);
    assert!(s.pos(g).x < 1_400.0, "it stopped as soon as it could fire");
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

/// Random orders for tanks, guns and engineers while junctions come and
/// go, with the invariants checked every tick and a save half way.
#[test]
fn random_orders_keep_the_rules() {
    serial(random_orders);
}

fn random_orders() {
    let mut rides = 0;
    for seed in 0..12u64 {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut roll = move |n: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 20) % n
        };
        let mut s = Scene::new();
        s.railway();
        s.spawn(1, &[(UnitTypeId::COMMANDER, at(3_800.0, 3_800.0))]);
        let mut list = vec![(UnitTypeId::COMMANDER, at(700.0, 700.0))];
        for k in 0..32 {
            let unit_type = match k % 8 {
                0 => UnitTypeId::LATTICE_ENGINEER_T1,
                1 => UnitTypeId::LATTICE_RAILWAY_GUN,
                2 => UnitTypeId::LATTICE_LINE_TANK,
                _ => UnitTypeId::LATTICE_HEAVY_TANK,
            };
            list.push((unit_type, at(900.0 + 14.0 * k as f32, 900.0)));
        }
        let units = s.spawn(0, &list);
        let foes: Vec<_> = (0..6)
            .map(|k| {
                let pos = at(1_500.0 + 300.0 * k as f32, 1_500.0);
                (UnitTypeId::ASSAULT_WALKER, pos)
            })
            .collect();
        let foes = s.spawn(1, &foes);
        let mut twin: Option<Sim> = None;
        for t in 0..2_000 {
            if t % 100 == 0 {
                let some: Vec<_> = units.iter().copied().filter(|_| roll(3) == 0).collect();
                let x = [300.0, 700.0, 3_000.0, 3_300.0][roll(4) as usize];
                let target = at(x + roll(400) as f32, 600.0 + roll(900) as f32);
                let queue = roll(3) == 0;
                let kind = match roll(4) {
                    0 => WaypointKind::Move,
                    1 => WaypointKind::Patrol,
                    _ => WaypointKind::AttackMove,
                };
                let foe = sim::Target::Unit(foes[roll(6) as usize]);
                let mate = sim::Target::Unit(units[roll(33) as usize]);
                let rows = s.sim.structures().len() as u64;
                let place = [
                    StructureTypeId::LATTICE_JUNCTION,
                    StructureTypeId::LATTICE_HUB,
                    StructureTypeId::LATTICE_MASS_EXTRACTOR_T1,
                ][roll(3) as usize];
                let order = match roll(14) {
                    0 => CommandKind::Attack {
                        units: some,
                        target: foe,
                    },
                    1 => CommandKind::Guard {
                        units: some,
                        target: mate,
                    },
                    2 => CommandKind::Stop { units: some },
                    3 if rows > 0 => CommandKind::DebugRemoveStructure {
                        structures: vec![s.sim.structures().handle_at(roll(rows) as usize)],
                    },
                    4 => CommandKind::Build {
                        units: some,
                        structure_type: place,
                        pos: target,
                        queue,
                    },
                    // Track that was cut may come back.
                    5 | 6 => CommandKind::DebugStructure {
                        structure_type: StructureTypeId::LATTICE_JUNCTION,
                        pos: cell(1_000.0 + 181.0 * (1 + roll(10)) as f32, 1_000.0),
                    },
                    7 => CommandKind::March {
                        units: some,
                        target,
                        kind,
                        queue,
                        facing: None,
                    },
                    _ => CommandKind::Waypoint {
                        units: some,
                        target,
                        kind,
                        queue,
                        facing: None,
                    },
                };
                s.command(0, order);
                if let Some(b) = &mut twin {
                    let last = s.sim.log().as_slice().last().unwrap().clone();
                    b.insert_command(last).unwrap();
                }
            }
            let hash = s.sim.tick();
            if let Err(e) = s.sim.check_invariants() {
                panic!("seed {seed}, tick {t}: {e}");
            }
            if let Some(b) = &mut twin {
                assert_eq!(b.tick(), hash, "seed {seed}, tick {t}");
            }
            if t == 1_000 {
                let bytes = s.sim.save(&SaveInfo::default());
                twin = Some(Sim::load(&bytes, Some(&s.sim)).unwrap().0);
            }
        }
        rides += s.sim.mechanic_uses(0);
    }
    assert!(rides > 20, "{rides} rides");
}

/// T3 engineers build a railway gun from a site, which must stand by
/// their own finished track. The gun then stands on that track.
#[test]
fn railway_guns_are_built_beside_track() {
    let mut s = Scene::new();
    s.railway();
    let site = StructureTypeId::LATTICE_RAILWAY_GUN_SITE;
    assert!(s.sim.check_site(0, site, at(2_000.0, 1_050.0)).is_some());
    assert!(s.sim.check_site(0, site, at(2_000.0, 1_200.0)).is_none());
    assert!(s.sim.check_site(1, site, at(2_000.0, 1_050.0)).is_none());
    s.build(&[(site, at(2_000.0, 1_050.0))]);
    s.run(1);
    let u = s.sim.units();
    assert_eq!(u.types(), [UnitTypeId::LATTICE_RAILWAY_GUN]);
    let g = u.handle_at(0);
    assert!(off_track(&s, s.pos(g)) < 0.1);
    s.attack_move(&[g], at(1_000.0, 1_000.0));
    s.run(20);
    assert!(s.pos(g).x < 1_900.0);
}

/// One slug down the files of a formation of 25 tanks kills three files
/// of five: the 15 hits that the unit table's tier 4 measure counts.
#[test]
fn a_slug_takes_three_files_of_a_formation() {
    let tank = UnitTypeId::MAIN_BATTLE_TANK;
    let gap = 2.0 * tank.def().radius + 4.0;
    let mut s = Scene::new();
    s.railway();
    gun(&mut s, at(2_000.0, 1_000.0));
    let block: Vec<_> = (0..25)
        .map(|k| {
            let (file, rank) = ((k % 5) as f32 - 2.0, (k / 5) as f32);
            (tank, at(2_000.0 + file * gap, 2_000.0 + rank * gap))
        })
        .collect();
    let foes = s.spawn(1, &block);
    s.spawn(0, &[(UnitTypeId::LATTICE_SPOTTER, at(2_000.0, 1_900.0))]);
    s.run_until(30, "a shot", |s| s.sim.beams().iter().any(|b| b.owner == 0));
    s.tick();
    let dead = foes.iter().filter(|&&h| health(&s, h).is_none()).count();
    assert_eq!(dead, 15);
}
