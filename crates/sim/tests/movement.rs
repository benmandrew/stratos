//! Movement: straight moves, paths round obstacles, group moves, aircraft,
//! unreachable goals and structures.

use std::sync::Arc;

use sim::nav::cell_flags;
use sim::{
    CRUISE_ALTITUDE_M, Command, CommandKind, Heightmap, Layer, Overlap, Sim, StructureHandle,
    TICK_SECONDS, UnitHandle, UnitTypeId, Vec2,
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
    let speed = d.sim.units().speeds()[0];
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
    let speed = d.sim.units().speeds()[0];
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
    let mut arrived_at = None;
    for t in 0..600 {
        let before = d.sim.units().headings()[a];
        d.tick();
        let u = d.sim.units();
        let p = u.positions()[a];
        let ground = d.sim.heightmap().sample(p.xy());
        assert!(p.z >= ground + 19.9, "too low at {p:?}");
        let turn = (u.headings()[a] - before).abs();
        let turn = turn.min(std::f32::consts::TAU - turn);
        assert!(turn <= air.turn_rate * TICK_SECONDS + 1e-4, "turned {turn}");
        let step = (p.xy() - u.prev_positions()[a].xy()).length();
        assert!(step <= air.max_speed * TICK_SECONDS + 1e-3);
        if arrived_at.is_none() && u.targets()[a].is_none() {
            arrived_at = Some(t);
        }
        if let Some(t0) = arrived_at
            && t > t0 + 20
        {
            // Circling round the destination.
            let dist = (p.xy() - u.destinations()[a]).length();
            assert!(dist < 150.0, "drifted {dist} m away");
        }
    }
    assert!(arrived_at.is_some(), "never arrived");
    let p = d.sim.units().positions()[a];
    let ground = d.sim.heightmap().sample(p.xy());
    assert!((p.z - ground - CRUISE_ALTITUDE_M).abs() < 30.0);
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
