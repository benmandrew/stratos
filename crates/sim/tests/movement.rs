//! Movement: straight moves, paths round obstacles, group moves, aircraft,
//! unreachable goals and structures.

use std::sync::Arc;

use sim::nav::cell_flags;
use sim::{
    Command, CommandKind, Heightmap, Layer, Overlap, STALL_SHARE, Sim, StructureHandle,
    TICK_SECONDS, Target, UnitHandle, UnitTypeId, Vec2,
};

/// Runs a log of (tick, player, kind) entries, numbering each player's
/// commands per tick.
struct Driver {
    sim: Sim,
    seq: u32,
}

impl Driver {
    fn new(map: Heightmap) -> Self {
        Self {
            sim: Sim::new(3, Arc::new(map)),
            seq: 0,
        }
    }

    fn cmd(&mut self, player: u8, kind: CommandKind) {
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

    fn spawn(&mut self, player: u8, unit_type: UnitTypeId, pos: Vec2) {
        self.cmd(player, CommandKind::DebugSpawn { pos, unit_type });
    }

    fn structure(&mut self, player: u8, pos: Vec2, size: Vec2) {
        self.cmd(player, CommandKind::DebugPlaceStructure { pos, size });
    }

    fn move_units(&mut self, player: u8, units: Vec<UnitHandle>, target: Vec2) {
        self.cmd(player, CommandKind::Move { units, target });
    }

    fn tick(&mut self) {
        self.sim.tick();
        self.seq = 0;
        if let Err(e) = self.sim.check_invariants() {
            panic!("tick {}: {e}", self.sim.current_tick() - 1);
        }
    }

    fn handles(&self) -> Vec<UnitHandle> {
        (0..self.sim.units().len())
            .map(|i| self.sim.units().handle_at(i))
            .collect()
    }

    /// Ticks until every unit is idle, up to `limit` ticks. Returns the
    /// ticks taken.
    fn run_until_idle(&mut self, limit: u32) -> u32 {
        for n in 1..=limit {
            self.tick();
            if self.sim.units().targets().iter().all(Option::is_none) {
                return n;
            }
        }
        panic!("units still moving after {limit} ticks");
    }
}

fn flat_km() -> Heightmap {
    Heightmap::flat(101, 101)
}

#[test]
fn moves_straight_to_target_on_open_ground() {
    let mut d = Driver::new(flat_km());
    let start = Vec2::new(100.0, 100.0);
    d.spawn(2, UnitTypeId::LIGHT_TANK, start);
    d.tick();
    let h = d.sim.units().handle_at(0);
    let speed = UnitTypeId::LIGHT_TANK.def().max_speed;
    let target = Vec2::new(400.0, 500.0);
    d.move_units(2, vec![h], target);

    let distance = (target - start).length();
    let ticks = (distance / (speed * TICK_SECONDS)) as u32 + 1;
    for _ in 0..ticks - 1 {
        d.tick();
        let u = d.sim.units();
        let p = u.positions()[0];
        assert_eq!(p.z, d.sim.heightmap().sample(p.xy()));
        let step = (p.xy() - u.prev_positions()[0].xy()).length();
        assert!((step - speed * TICK_SECONDS).abs() < 1e-3, "step {step}");
        assert!(u.targets()[0].is_some());
    }
    d.tick();
    let u = d.sim.units();
    assert_eq!(u.positions()[0].xy(), target);
    assert_eq!(u.targets()[0], None, "target clears on arrival");
    let heading = u.headings()[0];
    assert!((heading - libm::atan2f(400.0, 300.0)).abs() < 1e-4);
    assert!(d.sim.groups().as_slice().is_empty(), "the group is dropped");
}

#[test]
fn moves_to_target_on_terrain() {
    let mut d = Driver::new(Heightmap::generate_test_map(3, 101, 101));
    d.spawn(2, UnitTypeId::LIGHT_TANK, Vec2::new(100.0, 100.0));
    d.tick();
    let h = d.sim.units().handle_at(0);
    let speed = UnitTypeId::LIGHT_TANK.def().max_speed;
    let target = Vec2::new(800.0, 900.0);
    d.move_units(2, vec![h], target);
    let ticks = d.run_until_idle(2_000);
    let u = d.sim.units();
    assert_eq!(u.positions()[0].xy(), target);
    let straight = (target - Vec2::new(100.0, 100.0)).length() / (speed * TICK_SECONDS);
    assert!(
        f64::from(ticks) <= f64::from(straight) * 1.5,
        "{ticks} ticks"
    );
}

#[test]
fn paths_around_a_wall_through_the_gap() {
    // A wall of structures across a flat 1 km map at x = 500 m, open only
    // between y = 800 m and y = 900 m.
    let mut d = Driver::new(flat_km());
    for (y, len) in [(150.0, 300.0), (450.0, 300.0), (700.0, 200.0)] {
        d.structure(0, Vec2::new(500.0, y), Vec2::new(20.0, len));
    }
    d.structure(0, Vec2::new(500.0, 950.0), Vec2::new(20.0, 100.0));
    d.spawn(1, UnitTypeId::LIGHT_TANK, Vec2::new(200.0, 200.0));
    d.spawn(1, UnitTypeId::MAIN_BATTLE_TANK, Vec2::new(220.0, 200.0));
    d.spawn(1, UnitTypeId::ASSAULT_WALKER, Vec2::new(200.0, 230.0));
    d.tick();
    assert_eq!(d.sim.structures().len(), 4);
    let nav = d.sim.nav();
    assert!(nav.flags(nav.cell_at(Vec2::new(505.0, 400.0))) & cell_flags::STRUCTURE != 0);

    let target = Vec2::new(800.0, 200.0);
    d.move_units(1, d.handles(), target);
    let mut max_y = [0.0f32; 3];
    for _ in 0..3_000 {
        d.tick();
        if d.sim.units().targets().iter().all(Option::is_none) {
            break;
        }
        for (m, p) in max_y.iter_mut().zip(d.sim.units().positions()) {
            *m = m.max(p.y);
        }
    }
    let u = d.sim.units();
    assert!(u.targets().iter().all(Option::is_none), "still moving");
    for (i, p) in u.positions().iter().enumerate() {
        assert!(p.x > 600.0, "unit {i} did not cross: {p:?}");
        assert!((p.xy() - target).length() < 60.0, "unit {i} ended at {p:?}");
        assert!(max_y[i] > 790.0, "unit {i} never reached the gap");
    }
}

#[test]
fn group_moves_in_formation_at_the_slowest_speed() {
    let mut d = Driver::new(flat_km());
    let types = [
        UnitTypeId::LIGHT_TANK,
        UnitTypeId::MAIN_BATTLE_TANK,
        UnitTypeId::ASSAULT_WALKER,
    ];
    for k in 0..12u32 {
        let pos = Vec2::new(100.0 + (k % 4) as f32 * 30.0, 100.0 + (k / 4) as f32 * 30.0);
        d.spawn(0, types[k as usize % 3], pos);
    }
    d.tick();
    let slowest = UnitTypeId::ASSAULT_WALKER.def().max_speed;
    let start: Vec2 = centroid(&d.sim);
    let target = Vec2::new(700.0, 600.0);
    d.move_units(0, d.handles(), target);
    d.tick();
    let groups = d.sim.groups().as_slice();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].speed, slowest);
    for _ in 0..30 {
        d.tick();
    }
    // The group's centre advances no faster than its slowest member.
    let moved = (centroid(&d.sim) - start).length();
    assert!(
        moved <= slowest * 31.0 * TICK_SECONDS + 1.0,
        "moved {moved}"
    );
    assert!(moved >= slowest * 25.0 * TICK_SECONDS, "moved {moved}");

    d.run_until_idle(3_000);
    let u = d.sim.units();
    let n = u.len();
    for i in 0..n {
        let pi = u.positions()[i].xy();
        assert!((pi - target).length() < 80.0, "unit {i} at {pi:?}");
        for j in i + 1..n {
            let pj = u.positions()[j].xy();
            let ri = u.types()[i].def().radius;
            let rj = u.types()[j].def().radius;
            assert!(
                (pi - pj).length() > (ri + rj) * 0.8,
                "units {i} and {j} overlap"
            );
        }
    }
}

#[test]
fn aircraft_fly_at_altitude_turn_and_circle() {
    let mut d = Driver::new(Heightmap::generate_test_map(5, 201, 201));
    d.spawn(0, UnitTypeId::LIGHT_BOMBER, Vec2::new(200.0, 200.0));
    d.spawn(0, UnitTypeId::LIGHT_TANK, Vec2::new(220.0, 200.0));
    d.tick();
    let air = UnitTypeId::LIGHT_BOMBER.def();
    let target = Vec2::new(1_600.0, 1_500.0);
    d.move_units(0, d.handles(), target);
    // Land and air units of one order form separate groups.
    d.tick();
    assert_eq!(d.sim.groups().as_slice().len(), 2);
    let a = (0..2)
        .find(|&i| d.sim.units().types()[i] == UnitTypeId::LIGHT_BOMBER)
        .unwrap();
    let (lateral, accel, roll) = air.wing().unwrap();
    let mut arrived_at = None;
    let mut rate = d.sim.units().yaw_rates()[a];
    let mut speed = d.sim.units().velocities()[a].xy().length();
    for t in 0..900 {
        d.tick();
        let u = d.sim.units();
        let p = u.positions()[a];
        let ground = d.sim.heightmap().sample(p.xy());
        assert!(p.z >= ground + 19.9, "too low at {p:?}");
        // The turn rate stays within what the sideways force allows at the
        // speed it started the tick at, and changes no faster than the
        // roll allows, beyond what a rise in speed takes off it.
        let step = (p.xy() - u.prev_positions()[a].xy()).length() / TICK_SECONDS;
        let w = u.yaw_rates()[a];
        let w_max = lateral / speed;
        assert!(w.abs() <= w_max + 1e-3, "turning at {w} at {speed} m/s");
        let was = rate.clamp(-w_max, w_max);
        assert!(
            (w - was).abs() <= w_max / roll * TICK_SECONDS + 1e-3,
            "tick {t}: {rate} to {w} at {speed} m/s"
        );
        rate = w;
        // Speed between stall and top speed, changing at most by the
        // acceleration.
        assert!(step >= air.max_speed * STALL_SHARE - 1e-2 && step <= air.max_speed + 1e-2);
        assert!(
            (step - speed).abs() <= accel * TICK_SECONDS + 1e-2,
            "{speed} to {step}"
        );
        speed = step;
        if arrived_at.is_none() && u.targets()[a].is_none() {
            arrived_at = Some(t);
        }
        if let Some(t0) = arrived_at
            && t > t0 + 200
        {
            // Circling round the destination, a few hundred metres out.
            let dist = (p.xy() - u.destinations()[a]).length();
            assert!(dist < 450.0, "drifted {dist} m away");
        }
    }
    assert!(arrived_at.is_some(), "never arrived");
    let p = d.sim.units().positions()[a];
    let ground = d.sim.heightmap().sample(p.xy());
    assert!(p.z - ground >= air.altitude - 30.0, "{} m up", p.z - ground);
}

#[test]
fn unreachable_target_stops_at_the_nearest_point() {
    // A closed box of structures round (700, 700).
    let mut d = Driver::new(flat_km());
    d.structure(0, Vec2::new(700.0, 600.0), Vec2::new(220.0, 20.0));
    d.structure(0, Vec2::new(700.0, 800.0), Vec2::new(220.0, 20.0));
    d.structure(0, Vec2::new(600.0, 700.0), Vec2::new(20.0, 180.0));
    d.structure(0, Vec2::new(800.0, 700.0), Vec2::new(20.0, 180.0));
    d.spawn(0, UnitTypeId::LIGHT_TANK, Vec2::new(150.0, 150.0));
    d.spawn(0, UnitTypeId::ASSAULT_WALKER, Vec2::new(150.0, 200.0));
    d.tick();
    assert_eq!(d.sim.structures().len(), 4);
    let inside = Vec2::new(700.0, 700.0);
    d.move_units(0, d.handles(), inside);
    d.run_until_idle(3_000);
    for p in d.sim.units().positions() {
        let gap = (p.xy() - inside).length();
        assert!(
            gap > 100.0 && gap < 180.0,
            "ended {gap} m from the goal: {p:?}"
        );
    }
}

#[test]
fn structures_push_units_aside_and_force_replans() {
    let mut d = Driver::new(flat_km());
    d.spawn(0, UnitTypeId::MAIN_BATTLE_TANK, Vec2::new(300.0, 500.0));
    d.spawn(0, UnitTypeId::LIGHT_TANK, Vec2::new(100.0, 500.0));
    d.tick();
    // A structure lands on the first unit: it moves off.
    d.structure(1, Vec2::new(300.0, 500.0), Vec2::new(60.0, 60.0));
    d.tick();
    let p = d.sim.units().positions()[0].xy();
    assert!((p - Vec2::new(300.0, 500.0)).length() > 30.0);

    // The second unit heads east; a wall drops across its way.
    let h = d.sim.units().handle_at(1);
    d.move_units(0, vec![h], Vec2::new(900.0, 500.0));
    for _ in 0..30 {
        d.tick();
    }
    d.structure(1, Vec2::new(600.0, 450.0), Vec2::new(20.0, 300.0));
    d.tick();
    assert_eq!(d.sim.structures().len(), 2);
    d.run_until_idle(3_000);
    let p = d.sim.units().positions()[1].xy();
    assert!(
        (p - Vec2::new(900.0, 500.0)).length() < 1.0,
        "ended at {p:?}"
    );

    // Removing a structure frees its cells.
    d.cmd(
        1,
        CommandKind::DebugRemoveStructure {
            structures: vec![StructureHandle {
                index: 0,
                generation: 0,
            }],
        },
    );
    d.tick();
    assert_eq!(d.sim.structures().len(), 1);
    let nav = d.sim.nav();
    assert!(!nav.is_blocked(nav.cell_at(Vec2::new(300.0, 500.0))));
}

#[test]
fn ignores_foreign_and_stale_handles() {
    let mut d = Driver::new(Heightmap::generate_test_map(3, 101, 101));
    d.spawn(2, UnitTypeId::LIGHT_TANK, Vec2::new(50.0, 50.0));
    d.tick();
    let h = d.sim.units().handle_at(0);
    let stale = UnitHandle {
        generation: h.generation + 1,
        ..h
    };
    let cmds = [
        // Another player's order.
        (
            3,
            CommandKind::Move {
                units: vec![h],
                target: Vec2::new(0.0, 0.0),
            },
        ),
        (3, CommandKind::DebugKill { units: vec![h] }),
        // Stale and unknown handles, and a non-finite target.
        (
            2,
            CommandKind::Move {
                units: vec![
                    stale,
                    UnitHandle {
                        index: 99,
                        generation: 0,
                    },
                ],
                target: Vec2::new(0.0, 0.0),
            },
        ),
        (
            2,
            CommandKind::Move {
                units: vec![h],
                target: Vec2::new(f32::NAN, 0.0),
            },
        ),
        (2, CommandKind::DebugKill { units: vec![stale] }),
        (
            2,
            CommandKind::DebugSpawn {
                pos: Vec2::new(f32::INFINITY, 0.0),
                unit_type: UnitTypeId::LIGHT_TANK,
            },
        ),
        // An unknown unit type.
        (
            2,
            CommandKind::DebugSpawn {
                pos: Vec2::new(10.0, 10.0),
                unit_type: UnitTypeId(77),
            },
        ),
        // Another player's structure removal, and a non-finite structure.
        (
            3,
            CommandKind::DebugPlaceStructure {
                pos: Vec2::new(f32::NAN, 5.0),
                size: Vec2::new(10.0, 10.0),
            },
        ),
    ];
    for (player, kind) in cmds {
        d.cmd(player, kind);
    }
    d.tick();
    assert_eq!(d.sim.units().len(), 1);
    assert_eq!(d.sim.units().targets()[0], None);
    assert!(d.sim.structures().is_empty());
}

#[test]
fn clamps_targets_and_refuses_late_commands() {
    let mut d = Driver::new(Heightmap::generate_test_map(3, 101, 101));
    d.spawn(2, UnitTypeId::LIGHT_TANK, Vec2::new(-500.0, 1e9));
    d.tick();
    let extent = d.sim.heightmap().extent();
    assert_eq!(d.sim.units().positions()[0].xy(), Vec2::new(0.0, extent.y));
    let h = d.sim.units().handle_at(0);
    d.move_units(2, vec![h], Vec2::new(1e6, -1e6));
    d.tick();
    assert_eq!(d.sim.units().targets()[0], Some(Vec2::new(extent.x, 0.0)));
    let late = Command {
        tick: 0,
        player: 2,
        seq: 1,
        kind: CommandKind::DebugSpawn {
            pos: Vec2::ZERO,
            unit_type: UnitTypeId::LIGHT_TANK,
        },
    };
    assert!(d.sim.insert_command(late).is_err());
}

fn centroid(sim: &Sim) -> Vec2 {
    let u = sim.units();
    let mut c = Vec2::ZERO;
    for p in u.positions() {
        c += p.xy();
    }
    c / u.len() as f32
}

/// Spawns a `cols` × `rows` block of `unit_type` for player 0, centred on
/// `centre` and `spacing` metres apart, and returns their handles after a
/// tick.
fn block(
    d: &mut Driver,
    unit_type: UnitTypeId,
    centre: Vec2,
    (cols, rows): (u32, u32),
    spacing: f32,
) -> Vec<UnitHandle> {
    let before = d.sim.units().len();
    let half = Vec2::new((cols - 1) as f32, (rows - 1) as f32) * (spacing * 0.5);
    for r in 0..rows {
        for c in 0..cols {
            let pos = centre - half + Vec2::new(c as f32, r as f32) * spacing;
            d.spawn(0, unit_type, pos);
        }
    }
    d.tick();
    (before..d.sim.units().len())
        .map(|i| d.sim.units().handle_at(i))
        .collect()
}

/// Land overlap over a run: the time-averaged mean and per-tick worst
/// penetration, and the worst of all, each as a fraction of a radius.
#[derive(Debug, Default)]
struct Crowding {
    ticks: u32,
    mean: f32,
    typical_worst: f32,
    worst: f32,
}

impl Crowding {
    fn sample(&mut self, sim: &Sim) {
        let o = sim.overlap(Layer::Land);
        let n = self.ticks as f32;
        self.mean = (self.mean * n + o.mean) / (n + 1.0);
        self.typical_worst = (self.typical_worst * n + o.max) / (n + 1.0);
        self.worst = self.worst.max(o.max);
        self.ticks += 1;
    }
}

/// Ticks until every unit is idle, up to `limit`, sampling the overlap.
fn run_crowd(d: &mut Driver, limit: u32) -> Crowding {
    let mut c = Crowding::default();
    while c.ticks < limit {
        d.tick();
        c.sample(&d.sim);
        if d.sim.units().targets().iter().all(Option::is_none) {
            break;
        }
    }
    c
}

/// Four groups of 49 tanks ordered one after another onto the same point,
/// so their formation slots coincide and only separation keeps them apart.
fn converging() -> (Crowding, Overlap) {
    let mut d = Driver::new(Heightmap::flat(201, 201));
    let centre = Vec2::new(1000.0, 1000.0);
    let mut groups = Vec::new();
    for (k, from) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)]
        .into_iter()
        .enumerate()
    {
        let t = [UnitTypeId::LIGHT_TANK, UnitTypeId::MAIN_BATTLE_TANK][k % 2];
        let at = centre + Vec2::new(from.0, from.1) * 500.0;
        groups.push(block(&mut d, t, at, (7, 7), 16.0));
    }
    for g in groups {
        d.move_units(0, g, centre);
    }
    let c = run_crowd(&mut d, 3_000);
    (c, d.sim.overlap(Layer::Land))
}

/// Two groups of 49 tanks swap places head on.
fn head_on() -> Crowding {
    let mut d = Driver::new(Heightmap::flat(201, 201));
    let (west, east) = (Vec2::new(700.0, 1000.0), Vec2::new(1300.0, 1000.0));
    let a = block(&mut d, UnitTypeId::LIGHT_TANK, west, (7, 7), 16.0);
    let b = block(&mut d, UnitTypeId::MAIN_BATTLE_TANK, east, (7, 7), 16.0);
    d.move_units(0, a, east);
    d.move_units(0, b, west);
    run_crowd(&mut d, 3_000)
}

/// A wall across the map at x = 1000 with a gap `gap` metres wide.
fn wall(d: &mut Driver, gap: f32) {
    let len = 1000.0 - gap * 0.5;
    for y in [len * 0.5, 2000.0 - len * 0.5] {
        d.structure(1, Vec2::new(1000.0, y), Vec2::new(20.0, len));
    }
}

/// 100 light tanks squeeze through a 30 m gap. Returns the overlap and
/// how many got through.
fn squeeze() -> (Crowding, usize) {
    let mut d = Driver::new(Heightmap::flat(201, 201));
    wall(&mut d, 30.0);
    let at = Vec2::new(700.0, 1000.0);
    let movers = block(&mut d, UnitTypeId::LIGHT_TANK, at, (10, 10), 14.0);
    d.move_units(0, movers, Vec2::new(1400.0, 1000.0));
    let c = run_crowd(&mut d, 3_000);
    let u = d.sim.units();
    (c, u.positions().iter().filter(|p| p.x > 1010.0).count())
}

/// Overlap is measured as each unit's deepest penetration by a
/// neighbour's footprint, as a fraction of its radius. Before stronger
/// separation, converging groups overlapped by 0.14 on average, 0.61 at
/// the worst unit of a typical tick and 1.8 at the worst, and 126 of 196
/// units still overlapped, by up to 0.74, once at rest.
#[test]
fn crowds_overlap_little() {
    let (converge, rest) = converging();
    let head_on = head_on();
    let (squeeze, through) = squeeze();
    println!("converging {converge:?}\n  at rest {rest:?}");
    println!("head on {head_on:?}");
    println!("squeeze {squeeze:?}, {through} through");
    for c in [&converge, &head_on, &squeeze] {
        assert!(c.ticks < 2_000, "still moving: {c:?}");
        assert!(c.mean < 0.06, "{c:?}");
        assert!(c.typical_worst < 0.35, "{c:?}");
        assert!(c.worst < 1.0, "{c:?}");
    }
    assert!(rest.mean < 0.005 && rest.max < 0.25, "{rest:?}");
    assert_eq!(through, 100);
}

/// A group of 20 light tanks crosses 1.2 km eastwards to `target`, through
/// a block of idle friendly tanks of `idle` columns and rows at (1000,
/// 1000), and through a 60 m gap in a wall if `gap`. Returns the overlap
/// and the furthest any mover ends from the target.
fn cross(idle: (u32, u32), gap: bool, target: Vec2) -> (Crowding, f32) {
    let mut d = Driver::new(Heightmap::flat(201, 201));
    if gap {
        wall(&mut d, 60.0);
    }
    if idle.0 > 0 {
        let centre = Vec2::new(1000.0, 1000.0);
        block(&mut d, UnitTypeId::MAIN_BATTLE_TANK, centre, idle, 12.0);
    }
    let at = Vec2::new(400.0, 1000.0);
    let movers = block(&mut d, UnitTypeId::LIGHT_TANK, at, (5, 4), 16.0);
    let n = d.sim.units().len();
    d.move_units(0, movers, target);
    let c = run_crowd(&mut d, 5_000);
    // Rows shift only on removal, and nothing dies here.
    let far = (n - 20..n)
        .map(|i| (d.sim.units().positions()[i].xy() - target).length())
        .fold(0.0, f32::max);
    (c, far)
}

/// Idle units used to block moving ones: a group ordered into a block of
/// idle friends never settled in 5,000 ticks.
#[test]
fn groups_pass_through_idle_friendly_units() {
    let (east, centre) = (Vec2::new(1600.0, 1000.0), Vec2::new(1000.0, 1000.0));
    let (open, _) = cross((0, 0), false, east);
    for (name, idle, gap, target, bound) in [
        ("through a block", (12, 12), false, east, 1.15),
        ("through a gap", (6, 5), true, east, 1.15),
        ("into a block", (12, 12), false, centre, 0.7),
        ("into a gap", (6, 5), true, centre, 0.7),
    ] {
        let (c, far) = cross(idle, gap, target);
        println!(
            "{name}: {c:?}, furthest {far:.0} m; open ground {} ticks",
            open.ticks
        );
        assert!(
            (c.ticks as f32) < open.ticks as f32 * bound,
            "{name}: {} ticks against {} on open ground",
            c.ticks,
            open.ticks
        );
        assert!(far < 70.0, "{name}: a unit ended {far} m from the target");
        assert!(
            c.mean < 0.02 && c.typical_worst < 0.2 && c.worst < 1.0,
            "{name}: {c:?}"
        );
    }
}

/// The dense row of the only unit of type `ty`.
fn row_of(d: &Driver, ty: UnitTypeId) -> usize {
    let types = d.sim.units().types();
    let mut rows = (0..types.len()).filter(|&i| types[i] == ty);
    let i = rows.next().expect("a unit of the type");
    assert!(rows.next().is_none(), "one unit of the type");
    i
}

/// The angle between two headings, in radians, from 0 to π.
fn angle_between(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(std::f32::consts::TAU);
    d.min(std::f32::consts::TAU - d)
}

/// A fighter flying at a plateau 100 m above the plain climbs before it
/// reaches the edge, by looking ahead over the terrain, so it never jumps
/// upwards and never drops below its least clearance.
#[test]
fn aircraft_climb_before_high_ground() {
    let n = 201;
    let top = 100.0 / sim::heightmap::METRES_PER_UNIT;
    let heights = (0..n * n)
        .map(|k| {
            if (100..=130).contains(&(k % n)) {
                top as u16
            } else {
                0
            }
        })
        .collect();
    let mut d = Driver::new(Heightmap::from_raw(n, n, heights));
    d.spawn(0, UnitTypeId::INTERCEPTOR, Vec2::new(200.0, 1_000.0));
    d.tick();
    d.move_units(0, d.handles(), Vec2::new(1_800.0, 1_000.0));
    let mut over = false;
    for t in 0..300 {
        d.tick();
        let u = d.sim.units();
        let p = u.positions()[0];
        let was = u.prev_positions()[0];
        let ground = d.sim.heightmap().sample(p.xy());
        assert!(
            p.z >= ground + 20.0 - 1e-3,
            "tick {t}: {} m up",
            p.z - ground
        );
        assert!(
            p.z - was.z <= 2.5 + 1e-3,
            "tick {t}: jumped {} m",
            p.z - was.z
        );
        over |= ground > 99.0;
    }
    assert!(over, "never crossed the plateau");
}

/// Ground too steep to climb in time lifts an aircraft to its clearance
/// at once, but it keeps no more than the climb rate, so it comes back
/// down to its cruise height instead of flying on upwards.
#[test]
fn aircraft_settle_after_a_cliff() {
    let n = 201;
    let top = 600.0 / sim::heightmap::METRES_PER_UNIT;
    let heights = (0..n * n)
        .map(|k| {
            if (100..=130).contains(&(k % n)) {
                top as u16
            } else {
                0
            }
        })
        .collect();
    let mut d = Driver::new(Heightmap::from_raw(n, n, heights));
    d.spawn(0, UnitTypeId::INTERCEPTOR, Vec2::new(200.0, 1_000.0));
    d.tick();
    d.move_units(0, d.handles(), Vec2::new(1_800.0, 1_000.0));
    let cruise = UnitTypeId::INTERCEPTOR.def().altitude;
    let mut highest = 0.0f32;
    for t in 0..600 {
        d.tick();
        let u = d.sim.units();
        let vz = u.velocities()[0].z;
        assert!(vz.abs() <= 25.0 + 1e-3, "tick {t}: climbing at {vz} m/s");
        highest = highest.max(u.positions()[0].z);
    }
    assert!(highest < 600.0 + cruise + 30.0, "rose to {highest} m");
    let p = d.sim.units().positions()[0];
    let above = p.z - d.sim.heightmap().sample(p.xy());
    assert!((above - cruise).abs() < 10.0, "{above} m up at the end");
}

/// A gunship stops on its goal, and on an attack order holds a ring round
/// its target inside its weapon's range, facing it.
#[test]
fn gunships_stop_and_hold_round_their_target() {
    let mut d = Driver::new(Heightmap::flat(201, 201));
    d.spawn(0, UnitTypeId::GUNSHIP, Vec2::new(400.0, 1_000.0));
    d.spawn(1, UnitTypeId::ASSAULT_WALKER, Vec2::new(1_400.0, 1_000.0));
    d.tick();
    let walker_def = UnitTypeId::ASSAULT_WALKER.def();
    assert!(
        walker_def
            .weapons
            .iter()
            .all(|w| !w.targets.hits(Layer::Air)),
        "the target cannot shoot back"
    );
    let gunship = d.sim.units().handle_at(row_of(&d, UnitTypeId::GUNSHIP));
    let walker = d
        .sim
        .units()
        .handle_at(row_of(&d, UnitTypeId::ASSAULT_WALKER));
    let goal = Vec2::new(1_220.0, 1_000.0);
    d.move_units(0, vec![gunship], goal);
    for _ in 0..600 {
        d.tick();
        if d.sim.units().targets()[row_of(&d, UnitTypeId::GUNSHIP)].is_none() {
            break;
        }
    }
    let g = row_of(&d, UnitTypeId::GUNSHIP);
    let at = d.sim.units().positions()[g].xy();
    assert!((at - goal).length() < 3.0, "stopped at {at:?}");
    // It settles on its slot within a few seconds, and stays there.
    for t in 0..80 {
        d.tick();
        let g = row_of(&d, UnitTypeId::GUNSHIP);
        let v = d.sim.units().velocities()[g].xy().length();
        assert!(t < 30 || v < 0.1, "tick {t}: drifting at {v} m/s");
    }
    d.cmd(
        0,
        CommandKind::Attack {
            units: vec![gunship],
            target: Target::Unit(walker),
        },
    );
    let range = UnitTypeId::GUNSHIP.def().weapons[0].range;
    for t in 0..450 {
        d.tick();
        if t < 150 {
            continue;
        }
        let u = d.sim.units();
        let g = row_of(&d, UnitTypeId::GUNSHIP);
        let w = row_of(&d, UnitTypeId::ASSAULT_WALKER);
        let to = u.positions()[w].xy() - u.positions()[g].xy();
        let dist = to.length();
        assert!(
            dist > 0.4 * range && dist < 0.8 * range,
            "tick {t}: {dist} m out, range {range}"
        );
        let off = angle_between(to.y.atan2(to.x), u.headings()[g]);
        assert!(off < 0.35, "tick {t}: {off} rad off its target");
        assert!(u.velocities()[g].xy().length() < 10.0);
    }
}

/// A light bomber on an attack order makes run after run: it overflies its
/// target, runs out, turns and lines up again, and its bombs hit each time.
#[test]
fn bombers_make_repeated_runs() {
    let mut d = Driver::new(Heightmap::flat(201, 201));
    d.spawn(0, UnitTypeId::LIGHT_BOMBER, Vec2::new(700.0, 1_000.0));
    d.spawn(1, UnitTypeId::ASSAULT_WALKER, Vec2::new(1_000.0, 1_000.0));
    for _ in 0..6 {
        d.tick();
    }
    let bomber = d
        .sim
        .units()
        .handle_at(row_of(&d, UnitTypeId::LIGHT_BOMBER));
    let walker = d
        .sim
        .units()
        .handle_at(row_of(&d, UnitTypeId::ASSAULT_WALKER));
    d.cmd(
        0,
        CommandKind::Attack {
            units: vec![bomber],
            target: Target::Unit(walker),
        },
    );
    let health = |d: &Driver| d.sim.units().health()[row_of(d, UnitTypeId::ASSAULT_WALKER)];
    let mut last = health(&d);
    let mut hits = 0;
    let mut far = 0.0f32;
    for t in 0..1_200 {
        d.tick();
        let h = health(&d);
        hits += usize::from(h < last);
        last = h;
        let u = d.sim.units();
        let b = row_of(&d, UnitTypeId::LIGHT_BOMBER);
        let w = row_of(&d, UnitTypeId::ASSAULT_WALKER);
        let gap = (u.positions()[b].xy() - u.positions()[w].xy()).length();
        far = far.max(gap);
        assert_eq!(
            u.orders()[b],
            sim::Order::Attack(Target::Unit(walker)),
            "tick {t}"
        );
    }
    assert!(hits >= 3, "{hits} hits");
    // It ran out to turn, but kept its target in sight.
    let vision = UnitTypeId::LIGHT_BOMBER.def().vision;
    assert!(far > 150.0 && far < vision, "ran {far} m out");
}

/// A fighter ordered to move with a slower transport circles round it on
/// the way instead of flying ahead, then both arrive.
#[test]
fn fast_aircraft_escort_slow_ones() {
    let mut d = Driver::new(Heightmap::flat(401, 401));
    d.spawn(0, UnitTypeId::INTERCEPTOR, Vec2::new(300.0, 300.0));
    d.spawn(0, UnitTypeId::TRANSPORT, Vec2::new(330.0, 300.0));
    d.tick();
    let goal = Vec2::new(3_300.0, 3_300.0);
    d.move_units(0, d.handles(), goal);
    let mut turned = 0.0f32;
    for t in 0..400 {
        d.tick();
        if t < 50 {
            continue;
        }
        let u = d.sim.units();
        let f = row_of(&d, UnitTypeId::INTERCEPTOR);
        let tr = row_of(&d, UnitTypeId::TRANSPORT);
        let gap = (u.positions()[f].xy() - u.positions()[tr].xy()).length();
        assert!(gap < 700.0, "tick {t}: {gap} m from the transport");
        turned += (u.yaw_rates()[f] * TICK_SECONDS).abs();
    }
    // Circling, at least half a turn, not flying straight alongside.
    assert!(turned > std::f32::consts::PI, "turned {turned} rad");
    d.run_until_idle(2_000);
    for p in d.sim.units().positions() {
        assert!((p.xy() - goal).length() < 400.0, "{p:?}");
    }
}

/// Hovering aircraft sent one by one to the same point all arrive: those
/// held off the point by a neighbour on it count as there.
#[test]
fn hovering_aircraft_share_a_point() {
    let mut d = Driver::new(Heightmap::flat(201, 201));
    for k in 0..3 {
        d.spawn(
            0,
            UnitTypeId::GUNSHIP,
            Vec2::new(400.0, 800.0 + 200.0 * k as f32),
        );
    }
    d.tick();
    let goal = Vec2::new(1_200.0, 1_000.0);
    for h in d.handles() {
        d.move_units(0, vec![h], goal);
    }
    let mut arrived = false;
    for _ in 0..900 {
        d.tick();
        if d.sim.units().targets().iter().all(Option::is_none) {
            arrived = true;
            break;
        }
    }
    assert!(arrived, "goals left: {:?}", d.sim.units().targets());
    for p in d.sim.units().positions() {
        assert!((p.xy() - goal).length() < 40.0, "held at {p:?}");
    }
}

/// An unarmed transport given an attack order flies to the target's
/// position and its order ends, instead of hovering over the target.
#[test]
fn unarmed_aircraft_do_not_chase_an_attack_order() {
    let mut d = Driver::new(Heightmap::flat(201, 201));
    d.spawn(0, UnitTypeId::TRANSPORT, Vec2::new(1_000.0, 1_000.0));
    d.spawn(1, UnitTypeId::ASSAULT_WALKER, Vec2::new(1_150.0, 1_000.0));
    // Until intel is first built, the walker is unknown.
    for _ in 0..10 {
        d.tick();
    }
    let transport = d.sim.units().handle_at(row_of(&d, UnitTypeId::TRANSPORT));
    let walker = d
        .sim
        .units()
        .handle_at(row_of(&d, UnitTypeId::ASSAULT_WALKER));
    assert!(UnitTypeId::TRANSPORT.def().weapons.is_empty());
    d.cmd(
        0,
        CommandKind::Attack {
            units: vec![transport],
            target: Target::Unit(walker),
        },
    );
    d.tick();
    assert!(d.sim.units().targets()[row_of(&d, UnitTypeId::TRANSPORT)].is_some());
    let mut done = false;
    for _ in 0..600 {
        d.tick();
        if d.sim.units().targets()[row_of(&d, UnitTypeId::TRANSPORT)].is_none() {
            done = true;
            break;
        }
    }
    assert!(done, "still on its attack order");
}
