//! Tier 4 units: built from a site in the open by T3 engineers, held at
//! the unit cap, cancelled, saved half-built, and shielded.

use std::sync::Arc;

use rayon::ThreadPoolBuilder;
use sim::{
    Command, CommandKind, Heightmap, MapInfo, SaveInfo, Sim, StructureHandle, StructureTypeId as S,
    TICK_RATE_HZ, Target, UNIT_CAP, UnitHandle, UnitTypeId as U, Vec2,
};

const SITE: S = S::SIEGE_WALKER_SITE;
const WALKER: U = U::SIEGE_WALKER;

fn p(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y)
}

/// A flat 2 km map, with both commanders in the far corners.
struct Scene {
    sim: Sim,
    seq: u32,
}

impl Scene {
    fn new() -> Self {
        let map = Arc::new(Heightmap::flat(201, 201));
        let info = MapInfo {
            starts: vec![p(200.0, 200.0), p(1_800.0, 1_800.0)],
            deposits: Vec::new(),
        };
        let mut s = Self {
            sim: Sim::with_map(9, map, Arc::new(info)),
            seq: 0,
        };
        s.queue_spawn(0, U::COMMANDER, p(50.0, 1_950.0));
        s.queue_spawn(1, U::COMMANDER, p(1_950.0, 50.0));
        s.tick();
        s
    }

    fn command(&mut self, player: u8, kind: CommandKind) {
        self.sim
            .insert_command(Command {
                tick: self.sim.current_tick(),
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

    fn run_secs(&mut self, secs: u32) {
        for _ in 0..secs * TICK_RATE_HZ {
            self.tick();
        }
    }

    fn queue_spawn(&mut self, player: u8, unit_type: U, pos: Vec2) {
        self.command(player, CommandKind::DebugSpawn { pos, unit_type });
    }

    fn spawn(&mut self, player: u8, unit_type: U, pos: Vec2) -> UnitHandle {
        self.queue_spawn(player, unit_type, pos);
        self.tick();
        let u = self.sim.units();
        let i = (0..u.len()).max_by_key(|&i| u.ids()[i]).unwrap();
        u.handle_at(i)
    }

    /// Eight T3 engineers round `at`, with the income to feed them.
    fn crew(&mut self, at: Vec2) -> Vec<UnitHandle> {
        self.sim.set_income_multiplier(0, 1_000.0);
        (0..8)
            .map(|k| {
                self.spawn(
                    0,
                    U::ENGINEER_T3,
                    at + p(20.0 * (k % 4) as f32 - 30.0, -50.0 - 20.0 * (k / 4) as f32),
                )
            })
            .collect()
    }

    fn build(&mut self, units: Vec<UnitHandle>, pos: Vec2, queue: bool) {
        self.command(
            0,
            CommandKind::Build {
                units,
                structure_type: SITE,
                pos,
                queue,
            },
        );
    }

    fn site(&self) -> Option<usize> {
        let s = self.sim.structures();
        (0..s.len()).find(|&j| s.types()[j] == SITE)
    }

    fn site_handle(&self) -> StructureHandle {
        self.sim
            .structures()
            .handle_at(self.site().expect("a site"))
    }

    fn walkers(&self) -> Vec<usize> {
        let u = self.sim.units();
        (0..u.len()).filter(|&i| u.types()[i] == WALKER).collect()
    }

    fn row(&self, h: UnitHandle) -> usize {
        self.sim.units().dense_index(h).expect("alive")
    }

    /// Runs until the site stands at `progress`.
    fn until_built(&mut self, progress: f32) {
        for _ in 0..200 * TICK_RATE_HZ {
            self.tick();
            if let Some(j) = self.site()
                && self.sim.structures().build_progress()[j] >= progress
            {
                return;
            }
        }
        panic!("the site never reached {progress}");
    }
}

/// Engineers co-build the site, which blocks the ground while it stands;
/// then the walker stands in its place, whole, idle and able to leave.
/// The unit costs its price, and an engineer that had the same job queued
/// does not start another.
#[test]
fn a_site_becomes_its_unit() {
    let mut s = Scene::new();
    let at = p(1_000.0, 1_000.0);
    let crew = s.crew(at);
    // T2 engineers cannot build it.
    let low = s.spawn(0, U::ENGINEER_T2, at + p(0.0, 60.0));
    s.build(vec![low], at, false);
    s.run_secs(5);
    assert!(s.site().is_none());
    let late = s.spawn(0, U::ENGINEER_T3, at + p(0.0, 400.0));
    s.command(
        0,
        CommandKind::Build {
            units: vec![late],
            structure_type: S::ENERGY_GENERATOR_T3,
            pos: at + p(0.0, 450.0),
            queue: false,
        },
    );
    s.tick();
    s.build(crew, at, false);
    s.build(vec![late], at, true);
    s.until_built(0.5);
    let j = s.site().unwrap();
    let fp = s.sim.structures().footprints()[j];
    assert!(s.sim.nav().has_structure(fp));
    for _ in 0..60 * TICK_RATE_HZ {
        s.tick();
        if s.site().is_none() {
            break;
        }
    }
    let w = s.walkers();
    assert_eq!(w.len(), 1);
    assert!(s.site().is_none() && !s.sim.nav().has_structure(fp));
    let (u, i) = (s.sim.units(), w[0]);
    assert_eq!(u.owners()[i], 0);
    assert_eq!(u.health()[i], WALKER.def().health);
    assert_eq!(u.shields()[i].hp, WALKER.def().shield.unwrap().health);
    assert!((u.positions()[i].xy() - fp.centre()).length() < 1.0);
    let h = u.handle_at(i);

    s.command(
        0,
        CommandKind::Move {
            units: vec![h],
            target: at + p(200.0, 0.0),
        },
    );
    s.run_secs(90);
    assert!((s.sim.units().positions()[s.row(h)].xy() - at - p(200.0, 0.0)).length() < 5.0);
    // The late engineer finished its generator and found nothing to do.
    assert!(s.site().is_none());
    assert_eq!(s.walkers().len(), 1);
}

/// Factories cannot queue tier 4 units.
#[test]
fn factories_refuse_tier_4() {
    let mut s = Scene::new();
    s.command(
        0,
        CommandKind::DebugStructure {
            structure_type: S::LAND_FACTORY_T3,
            pos: p(500.0, 500.0),
        },
    );
    s.tick();
    let f = s.sim.structures().handle_at(0);
    for t in [WALKER, U::ENGINEER_T1] {
        s.command(
            0,
            CommandKind::QueueUnits {
                factories: vec![f],
                unit_type: t,
                count: 1,
            },
        );
    }
    s.tick();
    let g = s.sim.structures().factories()[0];
    assert_eq!(g.current, Some(U::ENGINEER_T1));
}

/// At the unit cap a finished site stands and keeps its mass; it takes
/// the first free place, ahead of a factory that also waits for one.
#[test]
fn a_finished_site_waits_at_the_cap() {
    let mut s = Scene::new();
    let at = p(1_000.0, 1_000.0);
    let have = s.sim.economy().player(0).unwrap().units;
    for k in 0..UNIT_CAP - have {
        let (c, r) = ((k % 50) as f32, (k / 50) as f32);
        s.queue_spawn(0, U::SCOUT, p(100.0 + 10.0 * c, 100.0 + 10.0 * r));
    }
    for (structure_type, pos) in [
        (S::LAND_FACTORY_T3, p(1_300.0, 1_300.0)),
        (S::ENERGY_STORAGE, p(1_500.0, 1_300.0)),
        (SITE, at),
    ] {
        s.command(
            0,
            CommandKind::DebugStructure {
                structure_type,
                pos,
            },
        );
    }
    s.sim.set_income_multiplier(0, 100.0);
    s.tick();
    let factory = s.sim.structures().handle_at(0);
    s.command(
        0,
        CommandKind::QueueUnits {
            factories: vec![factory],
            unit_type: U::LIGHT_TANK,
            count: 1,
        },
    );
    s.run_secs(30);
    assert!(s.walkers().is_empty());
    let j = s.site().expect("the finished site stands");
    assert!(s.sim.structures().is_complete(j));
    assert_eq!(s.sim.structures().factories()[0].progress, 1.0);

    let victim = s.spawned(U::SCOUT);
    s.command(
        0,
        CommandKind::DebugKill {
            units: vec![victim],
        },
    );
    s.tick();
    s.tick();
    assert_eq!(s.walkers().len(), 1);
    assert!(s.site().is_none());
    assert_eq!(s.sim.economy().player(0).unwrap().units, UNIT_CAP);
    assert_eq!(s.sim.structures().factories()[0].progress, 1.0);
}

impl Scene {
    /// One of player 0's units of a type.
    fn spawned(&self, t: U) -> UnitHandle {
        let u = self.sim.units();
        let i = (0..u.len()).find(|&i| u.types()[i] == t).expect("a unit");
        u.handle_at(i)
    }
}

/// Cancelling refunds what was spent: of a half-built site, and of a
/// finished one held at the cap.
#[test]
fn cancel_refunds_a_site() {
    let mut s = Scene::new();
    let at = p(1_000.0, 1_000.0);
    for k in 0..12 {
        s.command(
            0,
            CommandKind::DebugStructure {
                structure_type: S::MASS_STORAGE,
                pos: p(300.0 + 60.0 * k as f32, 300.0),
            },
        );
    }
    let crew = s.crew(at);
    s.build(crew.clone(), at, false);
    s.until_built(0.1);
    // Income off, so that the work drains the store and only the refund
    // adds mass.
    s.sim.set_income_multiplier(0, 0.0);
    s.run_secs(20);
    let b = s.sim.structures().build_progress()[s.site().unwrap()];
    let mass = |s: &Scene| s.sim.economy().player(0).unwrap().mass;
    let cap = |s: &Scene| s.sim.economy().player(0).unwrap().mass_capacity;
    s.command(0, CommandKind::Stop { units: crew });
    s.tick();
    let before = mass(&s);
    let h = s.site_handle();
    s.command(
        0,
        CommandKind::Cancel {
            structures: vec![h],
        },
    );
    s.tick();
    assert!(s.site().is_none() && s.walkers().is_empty());
    let want = (before + b * SITE.def().mass).min(cap(&s));
    assert!(want > before + 1_000.0);
    assert!((mass(&s) - want).abs() < 60.0, "{} not {want}", mass(&s));

    // Held at the cap: the same, for the whole price.
    let have = s.sim.economy().player(0).unwrap().units;
    for k in 0..UNIT_CAP - have {
        s.queue_spawn(
            0,
            U::SCOUT,
            p(
                100.0 + 10.0 * (k % 50) as f32,
                400.0 + 10.0 * (k / 50) as f32,
            ),
        );
    }
    s.command(
        0,
        CommandKind::DebugStructure {
            structure_type: SITE,
            pos: p(1_300.0, 1_000.0),
        },
    );
    s.run_secs(1);
    let h = s.site_handle();
    s.command(
        0,
        CommandKind::Cancel {
            structures: vec![h],
        },
    );
    s.tick();
    assert!(s.site().is_none() && s.walkers().is_empty());
    assert_eq!(mass(&s), cap(&s));
}

/// A site that dies as it finishes leaves a wreck and no walker, and one
/// damaged but alive gives a walker damaged by the same share.
#[test]
fn a_site_can_be_shot() {
    let mut s = Scene::new();
    // The unit cap holds the site while guns wear it down.
    let have = s.sim.economy().player(0).unwrap().units;
    for k in 0..UNIT_CAP - have {
        s.queue_spawn(
            0,
            U::SCOUT,
            p(50.0 + 10.0 * (k % 50) as f32, 50.0 + 10.0 * (k / 50) as f32),
        );
    }
    let at = p(1_500.0, 1_500.0);
    s.command(
        0,
        CommandKind::DebugStructure {
            structure_type: SITE,
            pos: at,
        },
    );
    s.tick();
    let h = s.site_handle();
    let gun = s.spawn(1, U::ASSAULT_WALKER, at + p(-100.0, 0.0));
    s.command(
        1,
        CommandKind::Attack {
            units: vec![gun],
            target: Target::Structure(h),
        },
    );
    let full = SITE.def().health;
    let health = |s: &Scene| s.sim.structures().health()[s.site().unwrap()];
    while health(&s) > 0.5 * full {
        s.tick();
    }
    s.command(1, CommandKind::DebugKill { units: vec![gun] });
    s.run_secs(2);
    let share = health(&s) / full;
    assert!(share > 0.2 && share < 0.6, "{share}");
    let victim = s.spawned(U::SCOUT);
    s.command(
        0,
        CommandKind::DebugKill {
            units: vec![victim],
        },
    );
    s.tick();
    s.tick();
    let w = s.walkers()[0];
    let got = s.sim.units().health()[w] / WALKER.def().health;
    assert!((got - share).abs() < 1e-3, "{got} not {share}");
}

/// A save taken half-way through a build, and one with the finished
/// site's event queued, load and run on with the same hashes; so does the
/// whole scene on any number of threads.
#[test]
fn half_built_sites_save_and_match_across_threads() {
    let run = |threads: usize| {
        ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| {
                let mut s = Scene::new();
                let at = p(1_000.0, 1_000.0);
                let crew = s.crew(at);
                s.build(crew, at, false);
                for k in 0..6 {
                    s.queue_spawn(1, U::MAIN_BATTLE_TANK, at + p(280.0, 20.0 * k as f32));
                }
                let mut hashes = Vec::new();
                let mut saves = Vec::new();
                let (mut half, mut done) = (false, false);
                while hashes.len() < 1_200 {
                    s.seq = 0;
                    hashes.push(s.sim.tick());
                    let build = s.site().map(|j| s.sim.structures().build_progress()[j]);
                    if !half && build.is_some_and(|b| b > 0.5) {
                        half = true;
                        saves.push((hashes.len(), s.sim.save(&SaveInfo::default())));
                    }
                    if !done && build == Some(1.0) {
                        done = true;
                        saves.push((hashes.len(), s.sim.save(&SaveInfo::default())));
                    }
                }
                assert!(half && done && s.walkers().len() == 1);
                (hashes, saves)
            })
    };
    let (hashes, saves) = run(1);
    assert_eq!(run(4).0, hashes);
    for (at, bytes) in saves {
        let (mut sim, _) = Sim::load(&bytes, None).unwrap();
        sim.check_invariants().unwrap();
        for (k, &h) in hashes.iter().enumerate().skip(at) {
            assert_eq!(sim.tick(), h, "saved after {at}, tick {k}");
        }
    }
}

/// Shots drain the personal shield before the hull, a shot that breaks it
/// does the hull no harm, and it comes back after its delay. The impacts
/// carry the shield's centre, for the client.
#[test]
fn personal_shield_takes_shots_then_recharges() {
    let mut s = Scene::new();
    let at = p(1_000.0, 1_000.0);
    let def = WALKER.def().shield.unwrap();
    let w = s.spawn(0, WALKER, at);
    let guns: Vec<_> = (0..24)
        .map(|k| {
            let a = k as f32 * std::f32::consts::TAU / 24.0;
            s.spawn(
                1,
                U::ASSAULT_WALKER,
                at + p(180.0 * a.cos(), 180.0 * a.sin()),
            )
        })
        .collect();
    let full = WALKER.def().health;
    let (mut hit, mut dropped, mut rippled) = (false, false, false);
    for _ in 0..200 * TICK_RATE_HZ {
        s.tick();
        let i = s.row(w);
        let sh = s.sim.units().shields()[i];
        hit |= sh.hp < def.health;
        rippled |= s.sim.impacts().iter().any(|m| m.shield.is_some());
        if !sh.is_up() {
            dropped = true;
            break;
        }
        assert_eq!(s.sim.units().health()[i], full);
    }
    assert!(hit && dropped && rippled, "{hit} {dropped} {rippled}");
    s.command(1, CommandKind::DebugKill { units: guns });
    s.run_secs(def.recharge_secs as u32 + 2);
    let sh = s.sim.units().shields()[s.row(w)];
    let back = def.restore * def.health;
    assert!(
        sh.hp > back - 1_500.0 && sh.hp <= back + 3.0 * def.regen,
        "{sh:?}"
    );
}

/// A walker among smaller units takes a place of its own in front of
/// them, and they keep their spacing.
#[test]
fn a_giant_does_not_spread_out_its_group() {
    let mut s = Scene::new();
    let tanks: Vec<_> = (0..24)
        .map(|k| {
            let at = p(500.0 + 12.0 * (k % 6) as f32, 500.0 + 12.0 * (k / 6) as f32);
            s.spawn(0, U::LIGHT_TANK, at)
        })
        .collect();
    let w = s.spawn(0, WALKER, p(620.0, 520.0));
    let goal = p(1_000.0, 500.0);
    let mut units = tanks.clone();
    units.push(w);
    s.command(
        0,
        CommandKind::Move {
            units,
            target: goal,
        },
    );
    s.run_secs(200);
    let u = s.sim.units();
    let at = |h: UnitHandle| u.positions()[u.dense_index(h).unwrap()].xy();
    let far = tanks
        .iter()
        .map(|&h| (at(h) - goal).length())
        .fold(0.0, f32::max);
    assert!(far < 80.0, "the tanks spread over {far} m");
    let front = tanks.iter().map(|&h| at(h).x).fold(0.0, f32::max);
    assert!(at(w).x > front + WALKER.def().radius, "{:?} {front}", at(w));
}
