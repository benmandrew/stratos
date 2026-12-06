//! Economy and building scenarios on a flat 1 km map: the stall rule,
//! co-building, upgrades, factory groups, reclaim, repair, build
//! validation, and replanning only the routes a structure change affects.

use std::sync::Arc;

use sim::{
    Command, CommandKind, Heightmap, MapInfo, STRUCTURE_CAP, Sim, StructureHandle,
    StructureTypeId as S, TICK_RATE_HZ, Target, UnitHandle, UnitTypeId as U, Vec2,
};

/// 1 km north to south and 2 km east to west, 10 m between samples. The
/// scenes use the western kilometre; the commanders, which bring the base
/// income and storage, wait in the east, out of range of it.
const SAMPLES: u32 = 101;
const SAMPLES_X: u32 = 201;

struct Scene {
    sim: Sim,
    seq: u32,
}

impl Scene {
    fn new(deposits: &[Vec2]) -> Self {
        let map = Arc::new(Heightmap::flat(SAMPLES_X, SAMPLES));
        let info = MapInfo {
            starts: vec![Vec2::new(200.0, 200.0), Vec2::new(800.0, 800.0)],
            deposits: deposits.to_vec(),
        };
        let mut s = Self {
            sim: Sim::with_map(5, map, Arc::new(info)),
            seq: 0,
        };
        for (p, at) in [
            (0, Vec2::new(1_900.0, 100.0)),
            (1, Vec2::new(1_900.0, 900.0)),
        ] {
            s.command(
                p,
                CommandKind::DebugSpawn {
                    pos: at,
                    unit_type: U::COMMANDER,
                },
            );
        }
        s.tick();
        s
    }

    fn command(&mut self, player: u8, kind: CommandKind) {
        let tick = self.sim.current_tick();
        self.sim
            .insert_command(Command {
                tick,
                player,
                seq: self.seq,
                kind,
            })
            .unwrap();
        self.seq += 1;
    }

    fn tick(&mut self) {
        self.sim.tick();
        self.seq = 0;
        self.sim.check_invariants().unwrap();
    }

    fn run_secs(&mut self, secs: f32) {
        for _ in 0..(secs * TICK_RATE_HZ as f32) as u32 {
            self.tick();
        }
    }

    /// Spawns one unit and returns its handle.
    fn spawn(&mut self, player: u8, unit_type: U, pos: Vec2) -> UnitHandle {
        self.command(player, CommandKind::DebugSpawn { pos, unit_type });
        self.tick();
        let u = self.sim.units();
        let i = (0..u.len()).max_by_key(|&i| u.ids()[i]).unwrap();
        u.handle_at(i)
    }

    /// Places a finished structure and returns its handle.
    fn place(&mut self, player: u8, structure_type: S, pos: Vec2) -> StructureHandle {
        self.command(
            player,
            CommandKind::DebugStructure {
                structure_type,
                pos,
            },
        );
        self.tick();
        self.structure_near(structure_type, pos)
            .expect("structure placed")
    }

    fn structure_near(&self, t: S, pos: Vec2) -> Option<StructureHandle> {
        let s = self.sim.structures();
        (0..s.len())
            .filter(|&j| t == s.types()[j] || t.def().upgrade_to == Some(s.types()[j]))
            .find(|&j| s.footprints()[j].distance(pos) < 30.0)
            .map(|j| s.handle_at(j))
    }

    fn srow(&self, h: StructureHandle) -> usize {
        self.sim
            .structures()
            .dense_index(h)
            .expect("structure alive")
    }

    fn mass(&self, p: u8) -> f32 {
        self.sim.economy().player(p).unwrap().mass
    }

    fn energy(&self, p: u8) -> f32 {
        self.sim.economy().player(p).unwrap().energy
    }

    fn count(&self, p: u8, t: U) -> usize {
        let u = self.sim.units();
        (0..u.len())
            .filter(|&i| u.owners()[i] == p && u.types()[i] == t)
            .count()
    }
}

/// Seconds for engineers to finish a build, measured from the order.
fn build_time(engineers: usize) -> f32 {
    let mut s = Scene::new(&[]);
    let at = Vec2::new(500.0, 500.0);
    let units: Vec<_> = (0..engineers)
        .map(|k| s.spawn(0, U::ENGINEER_T1, at + Vec2::new(k as f32 * 8.0, -25.0)))
        .collect();
    s.command(
        0,
        CommandKind::Build {
            units,
            structure_type: S::MASS_STORAGE,
            pos: at,
            queue: false,
        },
    );
    let start = s.sim.current_tick();
    for _ in 0..600 {
        s.tick();
        if let Some(h) = s.structure_near(S::MASS_STORAGE, at)
            && s.sim.structures().build_progress()[s.srow(h)] >= 1.0
        {
            return (s.sim.current_tick() - start) as f32 / TICK_RATE_HZ as f32;
        }
    }
    panic!("{engineers} engineers did not finish");
}

#[test]
fn co_building_rates_add() {
    let work = S::MASS_STORAGE.def().work;
    let one = build_time(1);
    let three = build_time(3);
    // Placement and walking take a few ticks on top of the work.
    assert!(one >= work && one < work + 2.0, "one engineer: {one} s");
    assert!(
        three >= work / 3.0 && three < work / 3.0 + 2.0,
        "three engineers: {three} s"
    );
}

#[test]
fn sites_cost_their_price_and_grow_health() {
    let mut s = Scene::new(&[]);
    let at = Vec2::new(500.0, 500.0);
    let e = s.spawn(0, U::ENGINEER_T1, at + Vec2::new(0.0, -25.0));
    let (m0, e0) = (s.mass(0), s.energy(0));
    s.command(
        0,
        CommandKind::Build {
            units: vec![e],
            structure_type: S::MASS_STORAGE,
            pos: at,
            queue: false,
        },
    );
    s.run_secs(20.0);
    let h = s.structure_near(S::MASS_STORAGE, at).unwrap();
    let j = s.srow(h);
    let st = s.sim.structures();
    assert_eq!(st.build_progress()[j], 1.0);
    assert!((st.health()[j] - S::MASS_STORAGE.def().health).abs() < 1.0);
    // Spent: the price, less 20 s of base income. The stores were full,
    // so the cap holds income back at first; the mass store had room once
    // building began.
    let t = S::MASS_STORAGE.def();
    let econ = s.sim.economy().player(0).unwrap();
    assert_eq!(econ.mass_capacity, 500.0 + t.mass_storage);
    let spent_m = m0 + 20.0 * 1.0 - s.mass(0);
    assert!((spent_m - t.mass).abs() < 2.0, "spent {spent_m} mass");
    assert!(s.energy(0) <= e0);
    // The engineer is idle again.
    let i = s.sim.units().dense_index(e).unwrap();
    assert!(s.sim.units().work()[i].is_idle());
}

#[test]
fn stall_slows_every_consumer_alike() {
    let mut s = Scene::new(&[]);
    // Two sites at once, with too little mass: a T2 generator and a T1
    // land factory.
    let a = Vec2::new(300.0, 500.0);
    let b = Vec2::new(700.0, 500.0);
    let ea = s.spawn(0, U::ENGINEER_T3, a + Vec2::new(0.0, -40.0));
    let eb = s.spawn(0, U::ENGINEER_T3, b + Vec2::new(0.0, -40.0));
    for (e, t, p) in [(ea, S::ENERGY_GENERATOR_T2, a), (eb, S::LAND_FACTORY_T1, b)] {
        s.command(
            0,
            CommandKind::Build {
                units: vec![e],
                structure_type: t,
                pos: p,
                queue: false,
            },
        );
    }
    // Run until both sites exist and the mass store is drained.
    s.run_secs(15.0);
    let econ = *s.sim.economy().player(0).unwrap();
    assert!(econ.stalled(), "{econ:?}");
    // Mass is the bottleneck: what is spent is the income, and both
    // resources are drawn at the same fraction of demand.
    assert!(econ.mass < 1.0, "{econ:?}");
    let e = econ.efficiency;
    assert!((econ.mass_expense - e * econ.mass_demand).abs() < 1e-2);
    assert!((econ.energy_expense - e * econ.energy_demand).abs() < 1e-1);
    assert!(
        (econ.mass_expense - econ.mass_income).abs() < 0.5,
        "{econ:?}"
    );
    // Both sites progress at the same efficiency: their progress per tick
    // is in the ratio of their full-speed rates.
    let ga = s.structure_near(S::ENERGY_GENERATOR_T2, a).unwrap();
    let gb = s.structure_near(S::LAND_FACTORY_T1, b).unwrap();
    let before = [
        s.sim.structures().build_progress()[s.srow(ga)],
        s.sim.structures().build_progress()[s.srow(gb)],
    ];
    s.tick();
    let after = [
        s.sim.structures().build_progress()[s.srow(ga)],
        s.sim.structures().build_progress()[s.srow(gb)],
    ];
    let e = s.sim.economy().player(0).unwrap().efficiency;
    let rate = 6.0 / TICK_RATE_HZ as f32;
    let want = [
        rate / S::ENERGY_GENERATOR_T2.def().work,
        rate / S::LAND_FACTORY_T1.def().work,
    ];
    for k in 0..2 {
        let got = after[k] - before[k];
        assert!(
            (got - want[k] * e).abs() < 1e-5,
            "site {k}: {got} vs {}",
            want[k] * e
        );
    }
}

#[test]
fn factories_build_units_at_their_tier_speed() {
    let mut s = Scene::new(&[]);
    let f1 = s.place(0, S::LAND_FACTORY_T1, Vec2::new(300.0, 500.0));
    s.command(
        0,
        CommandKind::QueueUnits {
            factories: vec![f1],
            unit_type: U::LIGHT_TANK,
            count: 2,
        },
    );
    let secs = U::LIGHT_TANK.def().build_time;
    s.run_secs(secs + 0.5);
    assert_eq!(s.count(0, U::LIGHT_TANK), 1);
    s.run_secs(secs);
    assert_eq!(s.count(0, U::LIGHT_TANK), 2);
    // New units walk to the rally point.
    s.command(
        0,
        CommandKind::SetRally {
            structures: vec![f1],
            pos: Vec2::new(300.0, 300.0),
        },
    );
    s.command(
        0,
        CommandKind::QueueUnits {
            factories: vec![f1],
            unit_type: U::SCOUT,
            count: 1,
        },
    );
    s.run_secs(U::SCOUT.def().build_time + 20.0);
    let u = s.sim.units();
    let i = (0..u.len()).find(|&i| u.types()[i] == U::SCOUT).unwrap();
    assert!(
        (u.positions()[i].xy() - Vec2::new(300.0, 300.0)).length() < 30.0,
        "{:?} {:?}",
        u.positions()[i],
        u.targets()[i]
    );
}

#[test]
fn upgrade_blocks_production_and_raises_tier() {
    let deposits = [Vec2::new(100.0, 100.0), Vec2::new(200.0, 100.0)];
    let mut s = Scene::new(&deposits);
    // Plenty of income, so nothing stalls.
    for d in deposits {
        s.place(0, S::MASS_EXTRACTOR_T3, d);
    }
    s.place(0, S::ENERGY_GENERATOR_T3, Vec2::new(800.0, 150.0));
    let f = s.place(0, S::LAND_FACTORY_T1, Vec2::new(500.0, 500.0));
    s.command(
        0,
        CommandKind::QueueUnits {
            factories: vec![f],
            unit_type: U::LIGHT_TANK,
            count: 3,
        },
    );
    s.run_secs(1.0);
    // Busy: the upgrade waits for the current unit.
    s.command(
        0,
        CommandKind::Upgrade {
            structures: vec![f],
        },
    );
    s.tick();
    let j = s.srow(f);
    assert!(s.sim.structures().factories()[j].upgrade_pending);
    assert_eq!(s.sim.structures().upgrades()[j], None);
    s.run_secs(U::LIGHT_TANK.def().build_time);
    assert_eq!(s.count(0, U::LIGHT_TANK), 1);
    let j = s.srow(f);
    assert!(s.sim.structures().upgrades()[j].is_some());
    // While it upgrades it builds nothing, though units are queued.
    let up = S::LAND_FACTORY_T2.def().upgrade_secs;
    s.run_secs(up - 5.0);
    assert_eq!(s.count(0, U::LIGHT_TANK), 1);
    let j = s.srow(f);
    assert_eq!(s.sim.structures().factories()[j].current, None);
    s.run_secs(5.5);
    let j = s.srow(f);
    assert_eq!(s.sim.structures().types()[j], S::LAND_FACTORY_T2);
    assert_eq!(
        s.sim.structures().health()[j],
        S::LAND_FACTORY_T2.def().health
    );
    // Production resumes, now 1.5 times as fast for T1 units.
    s.run_secs(2.0 * U::LIGHT_TANK.def().build_time / 1.5 + 1.0);
    assert_eq!(s.count(0, U::LIGHT_TANK), 3);
}

#[test]
fn factory_groups_assign_by_tier() {
    let mut s = Scene::new(&[]);
    let t1 = s.place(0, S::LAND_FACTORY_T1, Vec2::new(300.0, 500.0));
    let t2 = s.place(0, S::LAND_FACTORY_T2, Vec2::new(500.0, 500.0));
    let t1b = s.place(0, S::LAND_FACTORY_T1, Vec2::new(700.0, 500.0));
    let air = s.place(0, S::AIR_FACTORY_T1, Vec2::new(500.0, 750.0));
    s.command(
        0,
        CommandKind::GroupFactories {
            factories: vec![t1, t2, t1b, air],
        },
    );
    s.tick();
    let groups: Vec<u32> = [t1, t2, t1b, air]
        .iter()
        .map(|&h| s.sim.structures().factories()[s.srow(h)].group)
        .collect();
    assert!(groups.iter().all(|&g| g == groups[0]), "{groups:?}");
    // A T2 tank, two T1 tanks and an interceptor: the T2 unit goes to the
    // T2 factory, the T1 units to the T1 factories, lowest ID first, and
    // the aircraft to the air factory.
    for (t, n) in [
        (U::MAIN_BATTLE_TANK, 1),
        (U::LIGHT_TANK, 2),
        (U::INTERCEPTOR, 1),
    ] {
        s.command(
            0,
            CommandKind::QueueUnits {
                factories: vec![t1],
                unit_type: t,
                count: n,
            },
        );
    }
    s.tick();
    s.tick();
    let current = |s: &Scene, h| s.sim.structures().factories()[s.srow(h)].current;
    assert_eq!(current(&s, t2), Some(U::MAIN_BATTLE_TANK));
    assert_eq!(current(&s, t1), Some(U::LIGHT_TANK));
    assert_eq!(current(&s, t1b), Some(U::LIGHT_TANK));
    assert_eq!(current(&s, air), Some(U::INTERCEPTOR));
    let g = s.sim.factory_groups().get(groups[0]).unwrap();
    assert!(g.queue.is_empty());
    // With repeat on, taken items go back on the queue.
    s.command(
        0,
        CommandKind::SetRepeat {
            factories: vec![t1],
            repeat: true,
        },
    );
    s.command(
        0,
        CommandKind::QueueUnits {
            factories: vec![t1],
            unit_type: U::SCOUT,
            count: 1,
        },
    );
    s.run_secs(30.0);
    assert!(s.count(0, U::SCOUT) >= 2);
    let g = s.sim.factory_groups().get(groups[0]).unwrap();
    assert!(g.repeat);
    // Leaving gives a factory its own empty group.
    s.command(
        0,
        CommandKind::LeaveGroup {
            factories: vec![t2],
        },
    );
    s.tick();
    let g2 = s.sim.structures().factories()[s.srow(t2)].group;
    assert_ne!(g2, groups[0]);
    assert!(s.sim.factory_groups().get(g2).unwrap().queue.is_empty());
}

#[test]
fn reclaim_takes_wreck_mass() {
    let mut s = Scene::new(&[]);
    let at = Vec2::new(500.0, 500.0);
    let tank = s.spawn(1, U::MAIN_BATTLE_TANK, at);
    s.command(1, CommandKind::DebugKill { units: vec![tank] });
    s.tick();
    let wreck = s.sim.wrecks().handle_at(0);
    let held = s.sim.wrecks().mass()[0];
    let e = s.spawn(0, U::ENGINEER_T1, at + Vec2::new(100.0, 0.0));
    // Empty the store, so reclaim shows.
    s.command(
        0,
        CommandKind::Build {
            units: vec![],
            structure_type: S::MASS_STORAGE,
            pos: at,
            queue: false,
        },
    );
    let m0 = s.mass(0);
    s.command(
        0,
        CommandKind::Reclaim {
            units: vec![e],
            wreck,
            queue: false,
        },
    );
    let secs = held / 5.0;
    s.run_secs(secs + 15.0);
    assert!(s.sim.wrecks().is_empty(), "{:?}", s.sim.wrecks().mass());
    assert_eq!(s.sim.stats().wrecks_removed, 1);
    // The store was full, so the reclaimed mass beyond the cap is lost;
    // the income shows it while it lasts.
    assert!(s.mass(0) >= m0.min(500.0) - 1.0);

    // Area reclaim clears several wrecks.
    let mut s = Scene::new(&[]);
    let mut units = Vec::new();
    for k in 0..4 {
        units.push(s.spawn(1, U::LIGHT_TANK, at + Vec2::new(k as f32 * 30.0, 0.0)));
    }
    s.command(1, CommandKind::DebugKill { units });
    s.tick();
    assert_eq!(s.sim.wrecks().len(), 4);
    let e = s.spawn(0, U::ENGINEER_T2, at + Vec2::new(0.0, -60.0));
    s.command(
        0,
        CommandKind::AreaReclaim {
            units: vec![e],
            centre: at,
            radius: 150.0,
            queue: false,
        },
    );
    s.run_secs(60.0);
    assert!(s.sim.wrecks().is_empty());
    let i = s.sim.units().dense_index(e).unwrap();
    assert!(s.sim.units().work()[i].is_idle());
}

#[test]
fn patrol_reclaims_what_it_passes() {
    let mut s = Scene::new(&[]);
    let mut units = Vec::new();
    for k in 0..3 {
        units.push(s.spawn(1, U::LIGHT_TANK, Vec2::new(300.0 + k as f32 * 150.0, 520.0)));
    }
    s.command(1, CommandKind::DebugKill { units });
    s.tick();
    let e = s.spawn(0, U::ENGINEER_T1, Vec2::new(200.0, 500.0));
    s.command(
        0,
        CommandKind::PatrolReclaim {
            units: vec![e],
            to: Vec2::new(800.0, 500.0),
            queue: false,
        },
    );
    s.run_secs(150.0);
    assert!(s.sim.wrecks().is_empty(), "{:?}", s.sim.wrecks().mass());
    let i = s.sim.units().dense_index(e).unwrap();
    // Patrol never ends on its own.
    assert!(!s.sim.units().work()[i].is_idle());
}

#[test]
fn repair_restores_health_for_resources() {
    let mut s = Scene::new(&[]);
    let at = Vec2::new(500.0, 500.0);
    let pd = s.place(0, S::POINT_DEFENCE_T1, at);
    // An enemy tank hits it a few times, then dies.
    let tank = s.spawn(1, U::LIGHT_TANK, at + Vec2::new(120.0, 0.0));
    s.run_secs(3.0);
    s.command(1, CommandKind::DebugKill { units: vec![tank] });
    s.run_secs(1.0);
    let j = s.srow(pd);
    let max = S::POINT_DEFENCE_T1.def().health;
    let hp = s.sim.structures().health()[j];
    assert!(hp < max, "the tank did no damage");
    let e = s.spawn(0, U::ENGINEER_T1, at + Vec2::new(0.0, -30.0));
    // Spend down the mass store so the cost of repair shows.
    let m0 = s.mass(0);
    s.command(
        0,
        CommandKind::Repair {
            units: vec![e],
            target: Target::Structure(pd),
            queue: false,
        },
    );
    let secs = (max - hp) / 50.0;
    s.run_secs(secs + 3.0);
    let j = s.srow(pd);
    assert_eq!(s.sim.structures().health()[j], max);
    let i = s.sim.units().dense_index(e).unwrap();
    assert!(s.sim.units().work()[i].is_idle());
    let cost = 0.5 * (max - hp) / max * S::POINT_DEFENCE_T1.total_mass();
    let income = (secs + 3.0) * 1.0;
    let spent = (m0 + income).min(500.0) - s.mass(0);
    assert!((spent - cost).abs() < 3.0, "spent {spent}, cost {cost}");
}

#[test]
fn build_orders_are_validated() {
    let deposit = Vec2::new(400.0, 400.0);
    let mut s = Scene::new(&[deposit]);
    let e = s.spawn(0, U::ENGINEER_T1, Vec2::new(500.0, 500.0));
    let build = |t, pos| CommandKind::Build {
        units: vec![e],
        structure_type: t,
        pos,
        queue: true,
    };
    let jobs = |s: &Scene| {
        let i = s.sim.units().dense_index(e).unwrap();
        s.sim.units().work()[i].jobs.len()
    };
    // An extractor away from any deposit is refused; near one it snaps.
    s.command(0, build(S::MASS_EXTRACTOR_T1, Vec2::new(600.0, 600.0)));
    s.tick();
    assert_eq!(jobs(&s), 0);
    s.command(
        0,
        build(S::MASS_EXTRACTOR_T1, deposit + Vec2::new(25.0, -10.0)),
    );
    s.tick();
    assert_eq!(jobs(&s), 1);
    // Nothing else may cover a deposit.
    s.command(0, build(S::MASS_STORAGE, deposit + Vec2::new(10.0, 0.0)));
    s.tick();
    assert_eq!(jobs(&s), 1);
    // A T1 engineer cannot build T2.
    s.command(0, build(S::POINT_DEFENCE_T2, Vec2::new(700.0, 700.0)));
    s.tick();
    assert_eq!(jobs(&s), 1);
    // Upgrade-only types are not buildable.
    s.command(0, build(S::LAND_FACTORY_T2, Vec2::new(700.0, 700.0)));
    s.tick();
    assert_eq!(jobs(&s), 1);
    // The footprint must be clear of structures.
    let blocker = s.place(0, S::ENERGY_STORAGE, Vec2::new(700.0, 300.0));
    s.command(0, build(S::ENERGY_GENERATOR_T1, Vec2::new(705.0, 305.0)));
    s.tick();
    assert_eq!(jobs(&s), 1);
    s.command(0, build(S::ENERGY_GENERATOR_T1, Vec2::new(760.0, 300.0)));
    s.tick();
    assert_eq!(jobs(&s), 2);
    let _ = blocker;
    // The engineer builds both, in order.
    s.run_secs(120.0);
    assert!(s.structure_near(S::MASS_EXTRACTOR_T1, deposit).is_some());
    assert!(
        s.structure_near(S::ENERGY_GENERATOR_T1, Vec2::new(760.0, 300.0))
            .is_some()
    );
    assert_eq!(jobs(&s), 0);
    let econ = s.sim.economy().player(0).unwrap();
    assert_eq!(
        econ.mass_income,
        1.0 + S::MASS_EXTRACTOR_T1.def().mass_income
    );
    assert_eq!(
        econ.energy_income,
        20.0 + S::ENERGY_GENERATOR_T1.def().energy_income
    );
}

#[test]
fn structure_cap_holds() {
    let mut s = Scene::new(&[]);
    // Fill player 0's cap with debug generators on a grid.
    let size = S::ENERGY_GENERATOR_T1.def().size_m();
    let mut placed = 0;
    'outer: for y in 0..45 {
        for x in 0..45 {
            if placed == STRUCTURE_CAP + 5 {
                break 'outer;
            }
            let pos = Vec2::new(20.0 + x as f32 * size, 20.0 + y as f32 * size);
            s.command(
                0,
                CommandKind::DebugStructure {
                    structure_type: S::ENERGY_GENERATOR_T1,
                    pos,
                },
            );
            placed += 1;
        }
    }
    s.tick();
    let econ = s.sim.economy().player(0).unwrap();
    assert_eq!(econ.structures as usize, STRUCTURE_CAP);
    assert_eq!(s.sim.structures().len(), STRUCTURE_CAP);
}

#[test]
fn cancel_refunds_a_site() {
    let mut s = Scene::new(&[]);
    let at = Vec2::new(500.0, 500.0);
    let e = s.spawn(0, U::ENGINEER_T1, at + Vec2::new(0.0, -40.0));
    s.command(
        0,
        CommandKind::Build {
            units: vec![e],
            structure_type: S::LAND_FACTORY_T1,
            pos: at,
            queue: false,
        },
    );
    s.run_secs(20.0);
    let h = s.structure_near(S::LAND_FACTORY_T1, at).unwrap();
    let b = s.sim.structures().build_progress()[s.srow(h)];
    assert!(b > 0.1 && b < 1.0);
    let m = s.mass(0);
    s.command(
        0,
        CommandKind::Cancel {
            structures: vec![h],
        },
    );
    s.tick();
    assert!(s.sim.structures().dense_index(h).is_none());
    // The refund fills the store up to its cap.
    let want = b * S::LAND_FACTORY_T1.def().mass;
    let cap = s.sim.economy().player(0).unwrap().mass_capacity;
    assert!(want > 50.0);
    assert!(
        s.mass(0) >= (m + want).min(cap) - 1.0,
        "{} from {m}",
        s.mass(0)
    );
    // Its group went with it.
    assert!(s.sim.factory_groups().is_empty());
}

#[test]
fn destroyed_structures_leave_wrecks() {
    let mut s = Scene::new(&[]);
    let at = Vec2::new(500.0, 500.0);
    let st = s.place(1, S::ENERGY_GENERATOR_T1, at);
    let tanks: Vec<_> = (0..6)
        .map(|k| {
            s.spawn(
                0,
                U::MAIN_BATTLE_TANK,
                at + Vec2::new(-120.0, k as f32 * 15.0 - 40.0),
            )
        })
        .collect();
    s.command(
        0,
        CommandKind::Attack {
            units: tanks,
            target: Target::Structure(st),
        },
    );
    s.run_secs(30.0);
    assert!(s.sim.structures().dense_index(st).is_none());
    assert_eq!(s.sim.stats().structures_destroyed, 1);
    assert_eq!(s.sim.wrecks().len(), 1);
    let m = s.sim.wrecks().mass()[0];
    assert!((m - 0.8 * S::ENERGY_GENERATOR_T1.def().mass).abs() < 1e-3);
    // The tanks stop once it is gone.
    let u = s.sim.units();
    assert!((0..u.len()).all(|i| u.orders()[i] == sim::Order::Move));
}

#[test]
fn structure_changes_replan_only_routes_through_them() {
    let mut s = Scene::new(&[]);
    // Two groups on long routes: one along the south edge, one along the
    // north edge.
    let south = s.spawn(0, U::LIGHT_TANK, Vec2::new(50.0, 60.0));
    let north = s.spawn(0, U::LIGHT_TANK, Vec2::new(50.0, 940.0));
    // Walls make both take routes through several sectors.
    s.command(
        0,
        CommandKind::DebugPlaceStructure {
            pos: Vec2::new(500.0, 500.0),
            size: Vec2::new(20.0, 300.0),
        },
    );
    s.tick();
    s.command(
        0,
        CommandKind::Move {
            units: vec![south],
            target: Vec2::new(950.0, 60.0),
        },
    );
    s.command(
        0,
        CommandKind::Move {
            units: vec![north],
            target: Vec2::new(950.0, 940.0),
        },
    );
    s.tick();
    s.tick();
    let routes = |s: &Scene| -> Vec<(u32, usize)> {
        s.sim
            .groups()
            .as_slice()
            .iter()
            .map(|g| (g.id, g.routes.len()))
            .collect()
    };
    let before = routes(&s);
    assert_eq!(before.len(), 2);
    assert!(before.iter().all(|&(_, n)| n == 1), "{before:?}");
    let north_group = s.sim.groups().as_slice()[1].clone();
    // A structure far from the north route, on the south one.
    s.command(
        0,
        CommandKind::DebugPlaceStructure {
            pos: Vec2::new(700.0, 60.0),
            size: Vec2::new(30.0, 30.0),
        },
    );
    s.tick();
    let after = s.sim.groups().as_slice();
    // The north group kept its route; the south group dropped and
    // replanned its own.
    assert_eq!(after[1].routes, north_group.routes);
    let i = s.sim.units().dense_index(north).unwrap();
    assert_eq!(s.sim.units().move_states()[i].route, 0);
    // Both still arrive.
    s.run_secs(150.0);
    let u = s.sim.units();
    let p = |h| u.positions()[u.dense_index(h).unwrap()].xy();
    assert!((p(south) - Vec2::new(950.0, 60.0)).length() < 20.0);
    assert!((p(north) - Vec2::new(950.0, 940.0)).length() < 20.0);
}
