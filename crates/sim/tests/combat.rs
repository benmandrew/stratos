//! Combat scenarios on small maps: each weapon kind hits what it should,
//! direct fire and instant hits need a line of fire clear of terrain while
//! shells arc over it, area damage and shots spare friendly units,
//! anti-air ignores ground units, orders engage, and deaths leave wrecks.

use std::sync::Arc;

use sim::heightmap::METRES_PER_UNIT;
use sim::{
    Command, CommandKind, Heightmap, INTEL_PERIOD, Order, Sim, StructureTypeId, TICK_RATE_HZ,
    Target, UnitHandle, UnitTypeId, Vec2, WreckSource,
};

/// 1 km square, 10 m between samples.
const SAMPLES: u32 = 101;

struct Scene {
    sim: Sim,
    handles: Vec<UnitHandle>,
    types: Vec<UnitTypeId>,
}

impl Scene {
    /// Spawns `units`, as (player, type, position), at tick 0 and runs that
    /// tick. Handles are in the order given; commands, and so entity IDs,
    /// go by player and then sequence number.
    fn new(map: Heightmap, units: &[(u8, UnitTypeId, Vec2)]) -> Self {
        let mut sim = Sim::new(7, Arc::new(map));
        for (seq, &(player, unit_type, pos)) in units.iter().enumerate() {
            sim.insert_command(Command {
                tick: 0,
                player,
                seq: seq as u32,
                kind: CommandKind::DebugSpawn { pos, unit_type },
            })
            .unwrap();
        }
        sim.tick();
        let u = sim.units();
        assert_eq!(u.len(), units.len());
        let mut rows: Vec<usize> = (0..u.len()).collect();
        rows.sort_by_key(|&i| u.ids()[i]);
        let mut order: Vec<usize> = (0..units.len()).collect();
        order.sort_by_key(|&k| (units[k].0, k));
        let mut handles = vec![
            UnitHandle {
                index: 0,
                generation: 0
            };
            units.len()
        ];
        for (&k, &i) in order.iter().zip(&rows) {
            handles[k] = u.handle_at(i);
        }
        let types = units.iter().map(|u| u.1).collect();
        Self {
            sim,
            handles,
            types,
        }
    }

    fn flat(units: &[(u8, UnitTypeId, Vec2)]) -> Self {
        Self::new(Heightmap::flat(SAMPLES, SAMPLES), units)
    }

    fn command(&mut self, player: u8, kind: CommandKind) {
        let tick = self.sim.current_tick();
        self.sim
            .insert_command(Command {
                tick,
                player,
                seq: 0,
                kind,
            })
            .unwrap();
    }

    fn run_ticks(&mut self, ticks: u32) {
        for _ in 0..ticks {
            self.sim.tick();
            self.sim.check_invariants().unwrap();
        }
    }

    fn run_secs(&mut self, secs: u32) {
        for _ in 0..secs * TICK_RATE_HZ {
            self.sim.tick();
            self.sim.check_invariants().unwrap();
        }
    }

    fn row(&self, k: usize) -> Option<usize> {
        self.sim.units().dense_index(self.handles[k])
    }

    /// Health of unit `k`, or 0 once it is dead.
    fn health(&self, k: usize) -> f32 {
        self.row(k).map_or(0.0, |i| self.sim.units().health()[i])
    }

    fn max_health(&self, k: usize) -> f32 {
        self.types[k].def().health
    }
}

fn p(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y)
}

/// Shells from a light artillery piece land on a stationary target 300 m
/// away, which an engineer spots for it.
#[test]
fn ballistic_arc_hits_a_stationary_target() {
    let mut s = Scene::flat(&[
        (0, UnitTypeId::LIGHT_ARTILLERY, p(200.0, 500.0)),
        (1, UnitTypeId::ENGINEER_T3, p(500.0, 500.0)),
        (0, UnitTypeId::ENGINEER_T1, p(500.0, 380.0)),
    ]);
    s.run_secs(40);
    let stats = s.sim.stats();
    let lost = s.max_health(1) - s.health(1);
    let damage = UnitTypeId::LIGHT_ARTILLERY.def().weapons[0].damage;
    assert!(stats.shots >= 8, "{stats:?}");
    // Spread scatters some shells, but most land within the blast.
    let hits = lost / damage;
    assert!(
        hits >= 0.7 * stats.shots_done as f32,
        "{hits} hits of {stats:?}"
    );
}

/// A light tank leads a target crossing its line of fire, so its shots
/// meet it.
#[test]
fn lead_hits_a_moving_target() {
    let mut s = Scene::flat(&[
        (0, UnitTypeId::LIGHT_TANK, p(200.0, 500.0)),
        (1, UnitTypeId::ENGINEER_T3, p(320.0, 400.0)),
    ]);
    s.command(
        1,
        CommandKind::Move {
            units: vec![s.handles[1]],
            target: p(320.0, 620.0),
        },
    );
    s.run_secs(20);
    let stats = s.sim.stats();
    let damage = UnitTypeId::LIGHT_TANK.def().weapons[0].damage;
    let hits = (s.max_health(1) - s.health(1)) / damage;
    // The target crosses at 6 m/s, 120 m away: shots aimed at where it
    // was would trail it by more than its radius.
    assert!(stats.shots >= 8, "{stats:?}");
    assert!(
        hits >= 0.8 * stats.shots_done as f32,
        "{hits} hits of {stats:?}"
    );
    let target = s.sim.units().positions()[s.row(1).unwrap()];
    assert!(target.y > 500.0, "the target kept moving: {target:?}");
}

/// Surface-to-air missiles turn to follow an air scout flying past.
#[test]
fn homing_missiles_follow_their_target() {
    let mut s = Scene::flat(&[
        (0, UnitTypeId::HEAVY_AA, p(500.0, 500.0)),
        (1, UnitTypeId::AIR_SCOUT, p(250.0, 150.0)),
    ]);
    s.command(
        1,
        CommandKind::Move {
            units: vec![s.handles[1]],
            target: p(250.0, 950.0),
        },
    );
    s.run_secs(20);
    assert_eq!(s.health(1), 0.0, "the scout was shot down");
    assert_eq!(s.sim.stats().died, 1);
}

/// A heightmap that is flat but for a ridge one sample wide along column
/// `col`, over sample rows `rows`, `height_m` tall at its crest.
fn ridge(col: u32, rows: std::ops::RangeInclusive<u32>, height_m: f32) -> Heightmap {
    let mut h = vec![0u16; (SAMPLES * SAMPLES) as usize];
    for row in rows {
        h[(row * SAMPLES + col) as usize] = (height_m / METRES_PER_UNIT) as u16;
    }
    Heightmap::from_raw(SAMPLES, SAMPLES, h)
}

/// A short ridge at x = 280 m, from y = 480 m to 520 m, that hides a
/// unit at (300, 500) from one at (200, 500).
fn short_ridge() -> Heightmap {
    ridge(28, 48..=52, 20.0)
}

impl Scene {
    fn target(&self, k: usize, slot: usize) -> Option<Target> {
        self.row(k)
            .and_then(|i| self.sim.units().combat()[i].weapons[slot].target)
    }

    fn pos(&self, k: usize) -> Vec2 {
        self.sim.units().positions()[self.row(k).unwrap()].xy()
    }
}

/// A ridge between an assault walker and its target stops both its beam
/// and its cannon: the walker takes no target and fires nothing. Without
/// the ridge the same target takes damage.
#[test]
fn instant_and_direct_fire_need_a_line() {
    let units = [
        (0, UnitTypeId::ASSAULT_WALKER, p(240.0, 500.0)),
        (1, UnitTypeId::ENGINEER_T3, p(360.0, 500.0)),
    ];
    let mut blocked = Scene::new(ridge(30, 0..=SAMPLES - 1, 20.0), &units);
    for _ in 0..20 * TICK_RATE_HZ {
        blocked.sim.tick();
        blocked.sim.check_invariants().unwrap();
        assert!(blocked.sim.beams().is_empty(), "the walker fired its beam");
        assert_eq!(blocked.target(0, 0), None);
        assert_eq!(blocked.target(0, 1), None);
    }
    assert_eq!(blocked.sim.stats().shots, 0);
    assert_eq!(blocked.health(1), blocked.max_health(1));

    let mut open = Scene::new(ridge(30, 0..=SAMPLES - 1, 0.0), &units);
    let mut beams = 0;
    for _ in 0..20 * TICK_RATE_HZ {
        open.sim.tick();
        beams += open.sim.beams().len();
    }
    assert!(beams > 0 && open.sim.stats().shots > 0);
    assert!(open.health(1) < open.max_health(1));
}

/// A light tank does not take an enemy behind a ridge as its target, and
/// does once the enemy walks into the open.
#[test]
fn ridge_hides_a_target_until_it_comes_out() {
    let mut s = Scene::new(
        short_ridge(),
        &[
            (0, UnitTypeId::LIGHT_TANK, p(200.0, 500.0)),
            (1, UnitTypeId::ENGINEER_T3, p(300.0, 500.0)),
        ],
    );
    s.run_secs(5);
    assert_eq!(s.target(0, 0), None);
    assert_eq!(s.sim.stats().shots, 0);
    assert_eq!(s.health(1), s.max_health(1));

    s.command(
        1,
        CommandKind::Move {
            units: vec![s.handles[1]],
            target: p(300.0, 560.0),
        },
    );
    s.run_secs(15);
    assert_eq!(s.target(0, 0), Some(Target::Unit(s.handles[1])));
    assert!(s.sim.stats().shots > 0);
    assert!(s.health(1) < s.max_health(1));
}

/// A light tank with a nearer enemy behind a ridge and a further one in
/// the open shoots at the open one.
#[test]
fn blocked_nearer_target_is_passed_over() {
    let mut s = Scene::new(
        short_ridge(),
        &[
            (0, UnitTypeId::LIGHT_TANK, p(200.0, 500.0)),
            (1, UnitTypeId::ENGINEER_T3, p(300.0, 500.0)),
            (1, UnitTypeId::ENGINEER_T3, p(300.0, 580.0)),
        ],
    );
    s.run_secs(10);
    assert_eq!(s.target(0, 0), Some(Target::Unit(s.handles[2])));
    assert_eq!(s.health(1), s.max_health(1));
    assert!(s.health(2) < s.max_health(2));
}

/// A held target that walks behind a ridge is dropped, and the tank
/// stops firing.
#[test]
fn held_target_behind_a_ridge_is_dropped() {
    let mut s = Scene::new(
        short_ridge(),
        &[
            (0, UnitTypeId::LIGHT_TANK, p(200.0, 500.0)),
            (1, UnitTypeId::ENGINEER_T3, p(300.0, 580.0)),
        ],
    );
    s.run_secs(5);
    assert_eq!(s.target(0, 0), Some(Target::Unit(s.handles[1])));
    s.command(
        1,
        CommandKind::Move {
            units: vec![s.handles[1]],
            target: p(300.0, 500.0),
        },
    );
    s.run_secs(20);
    assert!((s.pos(1) - p(300.0, 500.0)).length() < 5.0);
    assert_eq!(s.target(0, 0), None);
    let shots = s.sim.stats().shots;
    let health = s.health(1);
    s.run_secs(10);
    assert_eq!(s.sim.stats().shots, shots);
    assert_eq!(s.health(1), health);
}

/// A tank ordered to attack a target in range but behind a ridge moves
/// round the ridge until it has a line of fire, then stops and fires.
#[test]
fn attack_order_moves_until_it_has_a_line() {
    let mut s = Scene::new(
        short_ridge(),
        &[
            (0, UnitTypeId::LIGHT_TANK, p(200.0, 500.0)),
            (1, UnitTypeId::ENGINEER_T3, p(300.0, 500.0)),
        ],
    );
    let (tank, target) = (s.handles[0], s.handles[1]);
    s.run_ticks(INTEL_PERIOD);
    s.command(
        0,
        CommandKind::Attack {
            units: vec![tank],
            target: Target::Unit(target),
        },
    );
    let start = s.pos(0);
    while s.sim.stats().shots == 0 && s.sim.current_tick() < 60 * TICK_RATE_HZ {
        s.run_ticks(1);
    }
    assert!(s.sim.stats().shots > 0, "the tank fired");
    let at = s.pos(0);
    assert!((at - start).length() > 10.0, "the tank moved, to {at:?}");
    let range = UnitTypeId::LIGHT_TANK.def().weapons[0].range;
    assert!((at - s.pos(1)).length() <= range);
    s.run_secs(5);
    let held = s.pos(0);
    assert!((held - at).length() < 3.0, "the tank stopped, at {held:?}");
    assert!(s.health(1) < s.max_health(1));
}

/// A tank on attack-move passes an enemy that a ridge hides, without
/// stopping or firing.
#[test]
fn attack_move_passes_blocked_targets() {
    let mut s = Scene::new(
        ridge(25, 0..=SAMPLES - 1, 20.0),
        &[
            (0, UnitTypeId::LIGHT_TANK, p(200.0, 100.0)),
            (1, UnitTypeId::ENGINEER_T3, p(300.0, 500.0)),
        ],
    );
    s.command(
        0,
        CommandKind::AttackMove {
            units: vec![s.handles[0]],
            target: p(200.0, 900.0),
        },
    );
    let range = UnitTypeId::LIGHT_TANK.def().weapons[0].range;
    let mut passed_in_range = false;
    for _ in 0..90 {
        s.run_secs(1);
        assert_eq!(s.target(0, 0), None);
        passed_in_range |= (s.pos(0) - s.pos(1)).length() < range;
    }
    assert!(passed_in_range, "the tank came within range");
    assert!(
        s.pos(0).y > 850.0,
        "the tank reached its goal, at {:?}",
        s.pos(0)
    );
    assert_eq!(s.sim.stats().shots, 0);
    assert_eq!(s.health(1), s.max_health(1));
}

/// A point defence turret ignores an enemy behind a ridge and fires once
/// the enemy is in the open.
#[test]
fn turret_waits_for_a_clear_target() {
    let mut s = Scene::new(
        short_ridge(),
        &[(1, UnitTypeId::ENGINEER_T3, p(300.0, 500.0))],
    );
    s.command(
        0,
        CommandKind::DebugStructure {
            structure_type: StructureTypeId::POINT_DEFENCE_T1,
            pos: p(200.0, 500.0),
        },
    );
    s.run_secs(5);
    let st = s.sim.structures();
    assert_eq!(st.len(), 1);
    let range = StructureTypeId::POINT_DEFENCE_T1.def().weapons[0].range;
    assert!((s.pos(0) - p(200.0, 500.0)).length() < range);
    assert_eq!(st.combat()[0].weapons[0].target, None);
    assert_eq!(s.sim.stats().shots, 0);
    assert_eq!(s.health(0), s.max_health(0));

    s.command(
        1,
        CommandKind::Move {
            units: vec![s.handles[0]],
            target: p(300.0, 580.0),
        },
    );
    s.run_secs(15);
    let st = s.sim.structures();
    assert_eq!(
        st.combat()[0].weapons[0].target,
        Some(Target::Unit(s.handles[0]))
    );
    assert!(s.sim.stats().shots > 0);
    assert!(s.health(0) < s.max_health(0));
}

/// Shells arc over a ridge that blocks every straight line to their
/// target.
#[test]
fn artillery_fires_over_a_ridge() {
    let mut s = Scene::new(
        ridge(25, 0..=SAMPLES - 1, 20.0),
        &[
            (0, UnitTypeId::LIGHT_ARTILLERY, p(100.0, 500.0)),
            (1, UnitTypeId::ENGINEER_T3, p(400.0, 500.0)),
            // A spotter, in the open.
            (0, UnitTypeId::ENGINEER_T1, p(400.0, 380.0)),
        ],
    );
    s.run_secs(40);
    assert!(s.sim.stats().shots >= 8);
    assert!(s.health(1) < s.max_health(1));
}

/// Shells hurt every enemy in their blast, but not the shooter's own units
/// beside the target; direct shots pass through friendly units in their
/// way.
#[test]
fn area_damage_and_shots_spare_friendlies() {
    let mut s = Scene::flat(&[
        (0, UnitTypeId::LIGHT_ARTILLERY, p(100.0, 500.0)),
        (1, UnitTypeId::ENGINEER_T3, p(400.0, 500.0)),
        (1, UnitTypeId::ENGINEER_T3, p(400.0, 514.0)),
        (0, UnitTypeId::ENGINEER_T3, p(400.0, 486.0)),
        (0, UnitTypeId::ENGINEER_T3, p(414.0, 500.0)),
    ]);
    s.run_secs(40);
    assert!(s.health(1) < s.max_health(1));
    assert!(
        s.health(2) < s.max_health(2),
        "the blast reached the second enemy"
    );
    assert_eq!(s.health(3), s.max_health(3));
    assert_eq!(s.health(4), s.max_health(4));

    let mut s = Scene::flat(&[
        (0, UnitTypeId::LIGHT_TANK, p(200.0, 500.0)),
        (0, UnitTypeId::ENGINEER_T3, p(260.0, 500.0)),
        (1, UnitTypeId::ENGINEER_T3, p(320.0, 500.0)),
    ]);
    s.run_secs(20);
    assert_eq!(s.health(1), s.max_health(1));
    assert!(s.health(2) < s.max_health(2));
}

/// One light artillery shell damages several tanks of a block packed at
/// formation spacing, so area damage matters against massed units.
#[test]
fn artillery_shell_hurts_several_massed_tanks() {
    let tank = UnitTypeId::LIGHT_TANK;
    // Formation spacing: twice the largest radius plus 4 m.
    let spacing = 2.0 * tank.def().radius + 4.0;
    let mut units = vec![
        (0, UnitTypeId::LIGHT_ARTILLERY, p(250.0, 500.0)),
        // A spotter beyond the tanks' range.
        (0, UnitTypeId::SCOUT, p(400.0, 500.0)),
    ];
    for i in 0..5 {
        for j in 0..5 {
            let at = p(
                600.0 + (i as f32 - 2.0) * spacing,
                500.0 + (j as f32 - 2.0) * spacing,
            );
            units.push((1, tank, at));
        }
    }
    let mut s = Scene::flat(&units);
    let tanks = 2..units.len();
    let block: Vec<UnitHandle> = tanks.clone().map(|k| s.handles[k]).collect();
    let mut shells = 0;
    let mut hurt_total = 0;
    for _ in 0..40 * TICK_RATE_HZ {
        let before: Vec<f32> = tanks.clone().map(|k| s.health(k)).collect();
        // The block holds its place instead of returning fire.
        s.command(
            1,
            CommandKind::Stop {
                units: block.clone(),
            },
        );
        s.run_ticks(1);
        if s.sim.impacts().iter().any(|i| i.radius > 0.0) {
            shells += 1;
            let hurt = tanks
                .clone()
                .zip(&before)
                .filter(|&(k, &h)| s.health(k) < h)
                .count();
            hurt_total += hurt;
        }
    }
    assert!(shells >= 5, "{shells} shells");
    let mean = hurt_total as f32 / shells as f32;
    assert!(
        mean >= 3.0,
        "{mean} tanks hurt per shell, over {shells} shells"
    );
}

/// Mobile anti-air never aims at a ground unit, even the nearest, and
/// fires at an aircraft further away.
#[test]
fn anti_air_ignores_ground_units() {
    let mut s = Scene::flat(&[
        (0, UnitTypeId::MOBILE_AA, p(500.0, 500.0)),
        (1, UnitTypeId::ENGINEER_T3, p(540.0, 500.0)),
    ]);
    s.run_secs(10);
    assert_eq!(s.sim.stats().shots, 0);
    assert_eq!(s.health(1), s.max_health(1));
    let aa = s.row(0).unwrap();
    assert_eq!(s.sim.units().combat()[aa].weapons[0].target, None);

    let mut s = Scene::flat(&[
        (0, UnitTypeId::MOBILE_AA, p(500.0, 500.0)),
        (1, UnitTypeId::ENGINEER_T3, p(540.0, 500.0)),
        (1, UnitTypeId::AIR_SCOUT, p(500.0, 800.0)),
    ]);
    // The scout circles its post 300 m out, over the anti-air.
    s.run_secs(30);
    assert_eq!(s.health(1), s.max_health(1));
    assert_eq!(s.health(2), 0.0, "the aircraft was shot down");
}

/// An attack order sends a unit into range of its target, which a scout
/// spots, and the unit kills it; the unit then goes idle.
#[test]
fn attack_order_closes_and_kills() {
    let mut s = Scene::flat(&[
        (0, UnitTypeId::LIGHT_TANK, p(200.0, 500.0)),
        (1, UnitTypeId::ENGINEER_T1, p(600.0, 500.0)),
        // In sight of the tank and, on its way, in range.
        (1, UnitTypeId::ENGINEER_T1, p(330.0, 420.0)),
        (0, UnitTypeId::SCOUT, p(200.0, 600.0)),
    ]);
    // Until the first intel rebuild, the target is unknown.
    let (tank, target) = (s.handles[0], s.handles[1]);
    s.run_ticks(INTEL_PERIOD);
    s.command(
        0,
        CommandKind::Attack {
            units: vec![tank],
            target: Target::Unit(target),
        },
    );
    s.run_secs(2);
    let i = s.row(0).unwrap();
    assert_eq!(
        s.sim.units().orders()[i],
        Order::Attack(Target::Unit(target))
    );
    // The nearer engineer is ignored while the order stands.
    assert_eq!(s.health(2), s.max_health(2));
    s.run_secs(60);
    assert_eq!(s.health(1), 0.0);
    let i = s.row(0).unwrap();
    assert_eq!(s.sim.units().orders()[i], Order::Move);
}

/// Attack-moving units stop at weapon range to fight, then go on to their
/// goal once the enemy is dead.
#[test]
fn attack_move_stops_to_engage_then_continues() {
    let mut s = Scene::flat(&[
        (0, UnitTypeId::LIGHT_TANK, p(100.0, 500.0)),
        (1, UnitTypeId::ENGINEER_T1, p(500.0, 500.0)),
    ]);
    let tank = s.handles[0];
    s.command(
        0,
        CommandKind::AttackMove {
            units: vec![tank],
            target: p(900.0, 500.0),
        },
    );
    let range = UnitTypeId::LIGHT_TANK.def().weapons[0].range;
    let mut closest = f32::INFINITY;
    while s.health(1) > 0.0 && s.sim.current_tick() < 100 * TICK_RATE_HZ {
        s.run_secs(1);
        let i = s.row(0).unwrap();
        let x = s.sim.units().positions()[i].x;
        closest = closest.min(500.0 - x);
    }
    assert_eq!(s.health(1), 0.0);
    assert!(closest > range * 0.5, "the tank held at range, {closest} m");
    s.run_secs(60);
    let i = s.row(0).unwrap();
    let x = s.sim.units().positions()[i].x;
    assert!(x > 850.0, "the tank went on to its goal, at {x}");
}

/// A dead unit leaves a wreck where it stood, holding part of its mass.
#[test]
fn death_leaves_a_wreck() {
    let mut s = Scene::flat(&[
        (0, UnitTypeId::MAIN_BATTLE_TANK, p(300.0, 300.0)),
        (0, UnitTypeId::LIGHT_TANK, p(600.0, 600.0)),
    ]);
    let at = s.sim.units().positions()[s.row(0).unwrap()];
    s.command(
        0,
        CommandKind::DebugKill {
            units: vec![s.handles[0]],
        },
    );
    s.run_secs(1);
    let w = s.sim.wrecks();
    assert_eq!(w.len(), 1);
    assert_eq!(
        w.sources()[0],
        WreckSource::Unit(UnitTypeId::MAIN_BATTLE_TANK)
    );
    assert_eq!(w.positions()[0], at);
    let mass = UnitTypeId::MAIN_BATTLE_TANK.def().mass;
    assert_eq!(w.mass()[0], mass * sim::wrecks::WRECK_MASS_FRACTION);
    assert_eq!(s.sim.units().len(), 1);
    assert_eq!(s.sim.stats().died, 1);
}

/// A dead aircraft falls on from where it was flying, and leaves its
/// wreck where its arc meets the ground, holding the same mass as any
/// other wreck; a land unit's wreck stays where it died.
#[test]
fn dead_aircraft_fall_and_leave_their_wreck_where_they_land() {
    let mut s = Scene::flat(&[
        (0, UnitTypeId::INTERCEPTOR, p(200.0, 500.0)),
        (0, UnitTypeId::LIGHT_BOMBER, p(500.0, 200.0)),
    ]);
    s.command(
        0,
        CommandKind::Move {
            units: vec![s.handles[0]],
            target: p(900.0, 500.0),
        },
    );
    s.command(
        0,
        CommandKind::Move {
            units: vec![s.handles[1]],
            target: p(500.0, 900.0),
        },
    );
    s.run_secs(3);
    let rows = [s.row(0).unwrap(), s.row(1).unwrap()];
    let u = s.sim.units();
    let before: Vec<_> = rows
        .iter()
        .map(|&i| (u.prev_positions()[i], u.positions()[i]))
        .collect();
    s.command(
        0,
        CommandKind::DebugKill {
            units: s.handles.clone(),
        },
    );
    s.run_ticks(1);
    assert!(s.sim.units().is_empty());
    assert!(s.sim.wrecks().is_empty(), "no wreck before the landing");
    let falls = s.sim.falls().to_vec();
    assert_eq!(falls.len(), 2);
    let map = s.sim.heightmap();
    for (f, &(prev, at)) in falls.iter().zip(&before) {
        // The kill came in the tick after `before`; the hull went on
        // from there, and a tick back along its arc is near where it was.
        assert!((f.start - at).length() < 15.0, "{f:?} from {at:?}");
        let back = f.pos_at(-sim::TICK_SECONDS, map);
        assert!(
            (back - at).length() < 3.0,
            "{back:?} against {at:?}, {prev:?}"
        );
        assert!(f.land.z == 0.0 && f.land_time > 1.0, "{f:?}");
    }
    // The interceptor flew east and the bomber north; each falls on that
    // way.
    assert!(falls[0].land.x > falls[0].start.x + 20.0, "{:?}", falls[0]);
    assert!(falls[1].land.y > falls[1].start.y + 20.0, "{:?}", falls[1]);
    let last = falls.iter().map(|f| f.land_tick).max().unwrap();
    while s.sim.current_tick() <= last {
        let landing: Vec<_> = falls
            .iter()
            .filter(|f| f.land_tick == s.sim.current_tick())
            .collect();
        let wrecks = s.sim.wrecks().len();
        s.run_ticks(1);
        assert_eq!(s.sim.wrecks().len(), wrecks + landing.len());
    }
    assert!(s.sim.falls().is_empty());
    let w = s.sim.wrecks();
    for f in &falls {
        let source = WreckSource::Unit(f.unit_type);
        let k = w.sources().iter().position(|&x| x == source).unwrap();
        assert_eq!(w.positions()[k], f.land);
        let mass = f.unit_type.def().mass * sim::wrecks::WRECK_MASS_FRACTION;
        assert_eq!(w.mass()[k], mass);
    }
    assert_eq!(s.sim.stats().wrecks_created, 2);
}

/// Interceptors sent against interceptors circling their posts hit with
/// nearly every shot, both sides: guns lead each aircraft along its turn
/// and by whole ticks of flight. Leading in a straight line, as before,
/// 89% of shots hit circling aircraft.
#[test]
fn interceptors_hit_circling_aircraft() {
    let post = |k: usize, y: [f32; 2]| p(450.0 + 700.0 * (k % 4) as f32, y[k / 4]);
    let posts: Vec<Vec2> = (0..8).map(|k| post(k, [450.0, 1_150.0])).collect();
    let n = posts.len();
    let mut units: Vec<(u8, UnitTypeId, Vec2)> = posts
        .iter()
        .map(|&at| (1, UnitTypeId::INTERCEPTOR, at))
        .collect();
    // Out of sight at first, while both sides settle into their circles.
    for k in 0..n {
        units.push((0, UnitTypeId::INTERCEPTOR, post(k, [2_350.0, 3_050.0])));
    }
    let mut s = Scene::new(Heightmap::flat(351, 351), &units);
    s.run_secs(30);
    assert_eq!(s.sim.stats().shots, 0);
    for (k, &at) in posts.iter().enumerate() {
        s.command(
            0,
            CommandKind::AttackMove {
                units: vec![s.handles[n + k]],
                target: at,
            },
        );
    }
    s.run_secs(60);
    let damage = UnitTypeId::INTERCEPTOR.def().weapons[0].damage;
    // Every hit does the same damage; a kill may waste part of one.
    let hits: f32 = (0..2 * n)
        .map(|k| ((s.max_health(k) - s.health(k)) / damage).ceil())
        .sum();
    let stats = s.sim.stats();
    let rate = hits / stats.shots_done as f32;
    println!("{hits} hits of {} shots: {rate:.2}", stats.shots_done);
    assert!(stats.shots_done >= 100, "{stats:?}");
    assert!(rate >= 0.95, "hit rate {rate:.2}, {hits} hits of {stats:?}");
}

/// A strategic bomber of player 0, flying east over the middle of the map,
/// killed after 3 s. Returns the scene, one tick after the kill, and the
/// bomber's fall.
fn crashing_bomber() -> (Scene, sim::Fall) {
    let mut s = Scene::flat(&[(0, UnitTypeId::STRATEGIC_BOMBER, p(300.0, 500.0))]);
    let units = vec![s.handles[0]];
    s.command(
        0,
        CommandKind::Move {
            units,
            target: p(900.0, 500.0),
        },
    );
    s.run_secs(3);
    let units = vec![s.handles[0]];
    s.command(0, CommandKind::DebugKill { units });
    s.run_ticks(1);
    assert_eq!(s.sim.falls().len(), 1);
    let f = s.sim.falls()[0];
    assert!(f.land_tick > s.sim.current_tick() + 5, "{f:?}");
    (s, f)
}

/// Spawns units this tick, as (player, type, position), runs the tick,
/// and returns their handles in the order given.
fn spawn_more(s: &mut Scene, units: &[(u8, UnitTypeId, Vec2)]) -> Vec<UnitHandle> {
    let tick = s.sim.current_tick();
    let before = s.sim.units().ids().to_vec();
    for (seq, &(player, unit_type, pos)) in units.iter().enumerate() {
        s.sim
            .insert_command(Command {
                tick,
                player,
                seq: 100 + seq as u32,
                kind: CommandKind::DebugSpawn { pos, unit_type },
            })
            .unwrap();
    }
    s.run_ticks(1);
    let u = s.sim.units();
    let mut new: Vec<usize> = (0..u.len())
        .filter(|&i| !before.contains(&u.ids()[i]))
        .collect();
    new.sort_by_key(|&i| u.ids()[i]);
    let mut order: Vec<usize> = (0..units.len()).collect();
    order.sort_by_key(|&k| (units[k].0, k));
    let mut handles = vec![u.handle_at(new[0]); units.len()];
    for (&k, &i) in order.iter().zip(&new) {
        handles[k] = u.handle_at(i);
    }
    handles
}

/// A crashing aircraft hurts units of every side, its own included, whose
/// footprint meets its blast, each by the same amount, and no unit
/// further away. The client gets an impact with the blast's radius.
#[test]
fn crashes_hurt_units_of_every_side_in_the_blast() {
    let (mut s, f) = crashing_bomber();
    let (radius, damage) = f.crash_blast().unwrap();
    let bomber = UnitTypeId::STRATEGIC_BOMBER.def();
    assert_eq!(radius, sim::falls::CRASH_RADIUS * bomber.radius);
    assert_eq!(damage, sim::falls::CRASH_DAMAGE * bomber.health);
    let at = f.land.xy();
    let eng = UnitTypeId::ENGINEER_T3;
    let far = radius + eng.def().radius + 20.0;
    let units = [
        (0, eng, at),
        (1, eng, at + p(16.0, 0.0)),
        (1, eng, at + p(-16.0, 0.0)),
        (0, eng, at + p(0.0, far)),
        (1, eng, at + p(0.0, -far)),
        (1, eng, at + p(far, far)),
    ];
    let handles = spawn_more(&mut s, &units);
    while s.sim.current_tick() < f.land_tick {
        s.run_ticks(1);
    }
    let u = s.sim.units();
    let near: Vec<bool> = handles
        .iter()
        .map(|&h| {
            let i = u.dense_index(h).unwrap();
            let c = u.positions()[i] + sim::Vec3::new(0.0, 0.0, eng.def().centre_height());
            let r = radius + eng.def().radius;
            (c - f.land).length_squared() <= r * r
        })
        .collect();
    assert_eq!(near, [true, true, true, false, false, false]);
    s.run_ticks(1);
    let full = eng.def().health;
    for (k, &h) in handles.iter().enumerate() {
        let i = s.sim.units().dense_index(h).unwrap();
        let want = if near[k] { full - damage } else { full };
        assert_eq!(s.sim.units().health()[i], want, "unit {k}");
    }
    let blasts: Vec<_> = s
        .sim
        .impacts()
        .iter()
        .filter(|i| i.source == f.id)
        .collect();
    assert_eq!(blasts.len(), 1);
    assert_eq!((blasts[0].pos, blasts[0].radius), (f.land, radius));
    assert!(blasts[0].shield.is_none());
    assert_eq!(s.sim.stats().wrecks_created, 1);
}

/// A crash has no shooter: idle armed units it hurts stay idle, and the
/// guards of a unit it hurts do not respond.
#[test]
fn crashes_set_off_no_return_fire_or_guards() {
    let (mut s, f) = crashing_bomber();
    let (radius, damage) = f.crash_blast().unwrap();
    assert!(radius > 16.0);
    let at = f.land.xy();
    let mbt = UnitTypeId::MAIN_BATTLE_TANK;
    let units = [
        (1, mbt, at + p(16.0, 0.0)),
        (1, mbt, at + p(-16.0, 0.0)),
        (1, UnitTypeId::ENGINEER_T3, at + p(0.0, 14.0)),
        (1, mbt, at + p(0.0, 150.0)),
        (1, mbt, at + p(20.0, 150.0)),
    ];
    let h = spawn_more(&mut s, &units);
    s.command(
        1,
        CommandKind::Guard {
            units: vec![h[3], h[4]],
            target: Target::Unit(h[2]),
        },
    );
    let pos = |s: &Scene, k: usize| {
        let u = s.sim.units();
        u.positions()[u.dense_index(h[k]).unwrap()].xy()
    };
    let idle_at = [pos(&s, 0), pos(&s, 1)];
    while s.sim.current_tick() <= f.land_tick {
        s.run_ticks(1);
    }
    let u = s.sim.units();
    let health = |k: usize| u.health()[u.dense_index(h[k]).unwrap()];
    assert_eq!(health(0), mbt.def().health - damage);
    assert_eq!(health(1), mbt.def().health - damage);
    assert!(health(2) < UnitTypeId::ENGINEER_T3.def().health);
    s.run_secs(10);
    let u = s.sim.units();
    for (k, &was) in idle_at.iter().enumerate() {
        let i = u.dense_index(h[k]).unwrap();
        assert_eq!(u.move_states()[i].group, sim::units::NO_GROUP, "unit {k}");
        assert!(u.targets()[i].is_none(), "unit {k}");
        assert!((pos(&s, k) - was).length() < 1.0, "unit {k}");
    }
    let groups = s.sim.groups().as_slice();
    assert!(groups.iter().any(|g| g.guard.is_some()), "the guards hold");
    for g in groups {
        assert!(g.hit.is_none() && g.reply.is_none(), "{g:?}");
    }
}

/// Aircraft of both sides crashing into a crowd give the same state hash
/// every tick on one thread and on six.
#[test]
fn crashes_match_across_thread_counts() {
    let run = || {
        let mut units = Vec::new();
        for k in 0..6 {
            let x = 380.0 + 40.0 * k as f32;
            units.push((0, UnitTypeId::GUNSHIP, p(x, 420.0)));
            units.push((1, UnitTypeId::HEAVY_GUNSHIP, p(x, 580.0)));
        }
        for row in 0..8 {
            for col in 0..12 {
                let at = p(330.0 + 30.0 * col as f32, 400.0 + 25.0 * row as f32);
                units.push(((row + col) as u8 % 2, UnitTypeId::ENGINEER_T3, at));
            }
        }
        let mut s = Scene::flat(&units);
        for player in [0u8, 1] {
            let units = (0..12)
                .filter(|&k| k % 2 == usize::from(player))
                .map(|k| s.handles[k])
                .collect();
            let target = p(500.0, if player == 0 { 600.0 } else { 400.0 });
            s.command(player, CommandKind::Move { units, target });
        }
        s.run_secs(2);
        let units = s.handles[..12].to_vec();
        s.command(0, CommandKind::DebugKill { units });
        let hashes: Vec<u64> = (0..10 * TICK_RATE_HZ).map(|_| s.sim.tick()).collect();
        assert!(s.sim.falls().is_empty());
        let full = UnitTypeId::ENGINEER_T3.def().health;
        let hurt = s.sim.units().health().iter().filter(|&&h| h < full).count();
        (hashes, hurt)
    };
    let in_pool = |threads| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(run)
    };
    let (one, hurt) = in_pool(1);
    assert!(hurt >= 6, "{hurt} engineers hurt");
    assert_eq!(one, in_pool(6).0);
}
