//! Orders beyond a single move: queued waypoints, patrols, guarding,
//! return fire, formation facing and stop, with saves and thread counts
//! that leave the result unchanged.

use std::sync::Arc;

use rayon::ThreadPoolBuilder;
use sim::units::NO_GROUP;
use sim::{
    Command, CommandKind, Heightmap, Order, OrderInfo, SaveInfo, Sim, TICK_RATE_HZ, Target,
    UnitHandle, UnitTypeId, Vec2, WaypointKind,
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
        let mut sim = Sim::new(11, map);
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
        let mut rows: Vec<usize> = (0..u.len()).collect();
        rows.sort_by_key(|&i| u.ids()[i]);
        let mut order: Vec<usize> = (0..units.len()).collect();
        order.sort_by_key(|&k| (units[k].0, k));
        let mut handles = vec![u.handle_at(0); units.len()];
        for (&k, &i) in order.iter().zip(&rows) {
            handles[k] = u.handle_at(i);
        }
        Self {
            sim,
            handles,
            seq: 0,
        }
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

    fn waypoint(&mut self, units: &[usize], target: Vec2, kind: WaypointKind, queue: bool) {
        let units = self.units(units);
        self.command(
            0,
            CommandKind::Waypoint {
                units,
                target,
                kind,
                queue,
                facing: None,
            },
        );
    }

    fn units(&self, ks: &[usize]) -> Vec<UnitHandle> {
        ks.iter().map(|&k| self.handles[k]).collect()
    }

    fn tick(&mut self) {
        self.sim.tick();
        self.sim.check_invariants().unwrap();
    }

    fn run_secs(&mut self, secs: u32) {
        for _ in 0..secs * TICK_RATE_HZ {
            self.tick();
        }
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

    fn centre(&self, ks: &[usize]) -> Vec2 {
        let sum = ks.iter().fold(Vec2::ZERO, |s, &k| s + self.pos(k));
        sum / ks.len() as f32
    }

    fn order(&self, k: usize) -> Order {
        self.sim.units().orders()[self.row(k).unwrap()]
    }

    fn group(&self, k: usize) -> u32 {
        self.sim.units().move_states()[self.row(k).unwrap()].group
    }

    fn idle(&self, k: usize) -> bool {
        let i = self.row(k).unwrap();
        let u = self.sim.units();
        u.targets()[i].is_none()
            && u.move_states()[i].group == NO_GROUP
            && u.orders()[i] == Order::Move
    }

    fn health(&self, k: usize) -> f32 {
        self.row(k).map_or(0.0, |i| self.sim.units().health()[i])
    }
}

fn p(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y)
}

const TANK: UnitTypeId = UnitTypeId::LIGHT_TANK;
const MBT: UnitTypeId = UnitTypeId::MAIN_BATTLE_TANK;

/// Units visit queued waypoints in the order given, together, and stop
/// at the last.
#[test]
fn queued_waypoints_are_visited_in_order() {
    let mut s = Scene::new(&[
        (0, TANK, p(300.0, 300.0)),
        (0, TANK, p(315.0, 300.0)),
        (0, UnitTypeId::LIGHT_ARTILLERY, p(300.0, 315.0)),
        (0, UnitTypeId::SCOUT, p(315.0, 315.0)),
    ]);
    let all = [0, 1, 2, 3];
    let stops = [p(700.0, 300.0), p(700.0, 700.0), p(300.0, 700.0)];
    s.waypoint(&all, stops[0], WaypointKind::Move, false);
    s.waypoint(&all, stops[1], WaypointKind::Move, true);
    s.waypoint(&all, stops[2], WaypointKind::AttackMove, true);
    let mut reached = [None; 3];
    let mut spread: f32 = 0.0;
    for t in 0..240 * TICK_RATE_HZ {
        s.tick();
        let c = s.centre(&all);
        for (k, stop) in stops.iter().enumerate() {
            if reached[k].is_none() && (c - *stop).length() < 30.0 {
                reached[k] = Some(t);
            }
        }
        if t > 10 * TICK_RATE_HZ {
            spread = all
                .iter()
                .fold(spread, |m, &k| m.max((s.pos(k) - c).length()));
        }
    }
    let [a, b, c] = reached.map(|r| r.expect("every waypoint is reached"));
    assert!(a < b && b < c, "{reached:?}");
    // The scout keeps to the artillery's pace and waits at each stop.
    assert!(spread < 60.0, "spread {spread}");
    for k in all {
        assert!(s.idle(k));
        assert!((s.pos(k) - stops[2]).length() < 40.0);
    }
    assert!(s.sim.groups().as_slice().is_empty());
}

/// A patrol goes back and forth without end, and fights what it meets on
/// the way, then goes on.
#[test]
fn patrol_loops_and_engages() {
    let mut s = Scene::new(&[
        (0, TANK, p(300.0, 500.0)),
        (0, TANK, p(300.0, 515.0)),
        (0, TANK, p(300.0, 485.0)),
    ]);
    let all = [0, 1, 2];
    let (home, far) = (p(300.0, 500.0), p(550.0, 500.0));
    s.waypoint(&all, far, WaypointKind::Patrol, false);
    let mut ends = Vec::new();
    for _ in 0..120 * TICK_RATE_HZ {
        s.tick();
        let c = s.centre(&all);
        for (k, end) in [home, far].iter().enumerate() {
            if (c - *end).length() < 30.0 && ends.last() != Some(&k) {
                ends.push(k);
            }
        }
    }
    assert!(ends.len() >= 4, "patrol ends visited: {ends:?}");
    assert!(all.iter().all(|&k| s.order(k) == Order::AttackMove));

    // An enemy beside the route is fought and the patrol goes on.
    let enemy = p(430.0, 560.0);
    s.command(
        1,
        CommandKind::DebugSpawn {
            pos: enemy,
            unit_type: TANK,
        },
    );
    s.tick();
    let row = s.sim.units().owners().iter().position(|&o| o == 1).unwrap();
    let foe = s.sim.units().handle_at(row);
    let mut killed = false;
    for _ in 0..60 * TICK_RATE_HZ {
        s.tick();
        if s.sim.units().dense_index(foe).is_none() {
            killed = true;
            break;
        }
    }
    assert!(killed, "the patrol kills the enemy");
    let before = ends.len();
    for _ in 0..60 * TICK_RATE_HZ {
        s.tick();
        let live: Vec<usize> = all.iter().copied().filter(|&k| s.alive(k)).collect();
        let c = s.centre(&live);
        for (k, end) in [home, far].iter().enumerate() {
            if (c - *end).length() < 40.0 && ends.last() != Some(&k) {
                ends.push(k);
            }
        }
    }
    assert!(ends.len() > before + 1, "the patrol goes on: {ends:?}");
}

/// Guards follow what they guard, fight an enemy that comes near it, then
/// go back to it.
#[test]
fn guard_follows_and_defends() {
    let mut s = Scene::new(&[
        (0, UnitTypeId::SCOUT, p(300.0, 300.0)),
        (0, TANK, p(260.0, 260.0)),
        (0, TANK, p(275.0, 260.0)),
        (0, TANK, p(290.0, 260.0)),
    ]);
    let guards = [1, 2, 3];
    let vip = Target::Unit(s.handles[0]);
    let units = s.units(&guards);
    s.command(0, CommandKind::Guard { units, target: vip });
    s.tick();
    let units = s.units(&[0]);
    s.command(
        0,
        CommandKind::Move {
            units,
            target: p(900.0, 900.0),
        },
    );
    s.run_secs(90);
    for k in guards {
        assert_eq!(s.order(k), Order::Guard(vip));
        let d = (s.pos(k) - s.pos(0)).length();
        assert!(d < 100.0 && d > 5.0, "guard {k} at {d} m");
    }
    let view = s.sim.view_for(0);
    let info = view
        .own_unit_details()
        .find(|x| x.info.handle == s.handles[1])
        .unwrap();
    assert_eq!(info.order, OrderInfo::Guard(vip));

    // An enemy tank within the guard radius, out of its own range.
    s.command(
        1,
        CommandKind::DebugSpawn {
            pos: s.pos(0) + p(0.0, 250.0),
            unit_type: TANK,
        },
    );
    s.tick();
    let row = s.sim.units().owners().iter().position(|&o| o == 1).unwrap();
    let foe = s.sim.units().handle_at(row);
    let mut killed = false;
    for _ in 0..40 * TICK_RATE_HZ {
        s.tick();
        if s.sim.units().dense_index(foe).is_none() {
            killed = true;
            break;
        }
    }
    assert!(killed, "the guards kill the enemy");
    assert!(s.alive(0));
    s.run_secs(40);
    for k in guards.into_iter().filter(|&k| s.alive(k)) {
        assert!((s.pos(k) - s.pos(0)).length() < 100.0, "guard {k} returns");
    }
}

/// Guards go after artillery that shells what they guard from beyond the
/// guard radius.
#[test]
fn guard_answers_fire_on_what_it_guards() {
    let mut s = Scene::new(&[
        (0, MBT, p(500.0, 500.0)),
        (0, MBT, p(470.0, 480.0)),
        (0, MBT, p(485.0, 480.0)),
        (0, MBT, p(500.0, 480.0)),
        (1, UnitTypeId::LIGHT_ARTILLERY, p(500.0, 930.0)),
        // A spotter for the artillery that the tanks cannot hit.
        (1, UnitTypeId::AIR_SCOUT, p(500.0, 500.0)),
    ]);
    let guards = [1, 2, 3];
    let units = s.units(&guards);
    let vip = Target::Unit(s.handles[0]);
    s.command(0, CommandKind::Guard { units, target: vip });
    // The guarded tank holds still instead of answering itself.
    let mut dead = false;
    for _ in 0..90 * TICK_RATE_HZ {
        let units = s.units(&[0]);
        s.command(0, CommandKind::Stop { units });
        s.tick();
        if !s.alive(4) {
            dead = true;
            break;
        }
    }
    assert!(dead, "the guards kill the artillery");
}

/// An idle unit hit by fire from beyond its sight moves towards where the
/// shot came from, and attacks the shooter once it sees it. Until then,
/// its owner's view shows where it goes but not the shooter.
#[test]
fn return_fire_finds_an_unseen_attacker() {
    let mut s = Scene::new(&[
        (0, MBT, p(500.0, 500.0)),
        (1, UnitTypeId::LIGHT_ARTILLERY, p(500.0, 930.0)),
        (1, UnitTypeId::AIR_SCOUT, p(500.0, 500.0)),
    ]);
    let art = Target::Unit(s.handles[1]);
    let mut answered = None;
    let mut attacked = false;
    for t in 0..120 * TICK_RATE_HZ {
        s.tick();
        if !s.alive(0) || !s.alive(1) {
            break;
        }
        let view = s.sim.view_for(0);
        let me = view
            .own_unit_details()
            .find(|x| x.info.handle == s.handles[0])
            .unwrap();
        let seen = view.enemy_units().any(|x| x.handle == s.handles[1]);
        if !seen {
            assert_ne!(me.order, OrderInfo::Attack(art), "tick {t}");
        }
        if answered.is_none()
            && let Some(from) = me.return_fire
        {
            assert!((from - s.pos(1)).length() < 20.0, "from {from:?}");
            assert!(!seen);
            answered = Some(t);
        }
        attacked |= s.order(0) == Order::Attack(art);
    }
    assert!(answered.is_some(), "the tank answers");
    assert!(attacked, "the tank attacks once it sees the artillery");
    assert!(!s.alive(1) || s.health(1) < UnitTypeId::LIGHT_ARTILLERY.def().health);
}

/// Return fire gives up at the point the shot came from when the shooter
/// is gone, and a unit on a move order does not turn back.
#[test]
fn return_fire_gives_up_and_spares_moving_units() {
    let mut s = Scene::new(&[
        (0, TANK, p(500.0, 500.0)),
        (1, UnitTypeId::LIGHT_ARTILLERY, p(500.0, 930.0)),
        (1, UnitTypeId::AIR_SCOUT, p(500.0, 500.0)),
        (0, TANK, p(1500.0, 500.0)),
        (1, UnitTypeId::LIGHT_ARTILLERY, p(1500.0, 930.0)),
        (1, UnitTypeId::AIR_SCOUT, p(1500.0, 500.0)),
    ]);
    // The second tank drives west, away from its attacker.
    let units = s.units(&[3]);
    s.command(
        0,
        CommandKind::Move {
            units,
            target: p(1100.0, 300.0),
        },
    );
    let mut from = None;
    for _ in 0..60 * TICK_RATE_HZ {
        s.tick();
        assert!(s.alive(3) && s.order(3) == Order::Move);
        if s.group(0) != NO_GROUP {
            from = Some(s.pos(1));
            break;
        }
    }
    let from = from.expect("the first tank answers");
    let units = s.units(&[1]);
    s.command(1, CommandKind::DebugKill { units });
    let mut gave_up = false;
    for _ in 0..60 * TICK_RATE_HZ {
        s.tick();
        if s.idle(0) {
            gave_up = true;
            break;
        }
    }
    assert!(gave_up);
    let d = (s.pos(0) - from).length();
    assert!(
        d < 60.0,
        "stops {d} m from where the shot came from, {:?}",
        s.pos(0)
    );
}

/// The facing given with a move sets the formation's rows across it.
#[test]
fn formation_facing_sets_the_rows() {
    let spread = |facing: f32| {
        let units: Vec<_> = (0..8)
            .map(|k| {
                (
                    0,
                    TANK,
                    p(300.0 + 15.0 * (k % 4) as f32, 500.0 + 15.0 * (k / 4) as f32),
                )
            })
            .collect();
        let mut s = Scene::new(&units);
        let all: Vec<usize> = (0..8).collect();
        let handles = s.units(&all);
        s.command(
            0,
            CommandKind::Waypoint {
                units: handles,
                target: p(700.0, 500.0),
                kind: WaypointKind::Move,
                queue: false,
                facing: Some(facing),
            },
        );
        s.run_secs(60);
        let (mut lo, mut hi) = (p(f32::MAX, f32::MAX), p(f32::MIN, f32::MIN));
        for k in all {
            assert!(s.idle(k));
            let q = s.pos(k);
            lo = p(lo.x.min(q.x), lo.y.min(q.y));
            hi = p(hi.x.max(q.x), hi.y.max(q.y));
        }
        hi - lo
    };
    // Facing north: four abreast along x, two deep along y.
    let north = spread(std::f32::consts::FRAC_PI_2);
    assert!(north.x > 1.5 * north.y, "{north:?}");
    // Facing east, the way the group moves: the other way round.
    let east = spread(0.0);
    assert!(east.y > 1.5 * east.x, "{east:?}");
}

/// Stop ends queued waypoints, patrols, guarding and return fire.
#[test]
fn stop_clears_everything() {
    let mut s = Scene::new(&[
        (0, TANK, p(300.0, 300.0)),
        (0, TANK, p(320.0, 300.0)),
        (0, TANK, p(340.0, 300.0)),
        (0, TANK, p(500.0, 500.0)),
        (1, UnitTypeId::LIGHT_ARTILLERY, p(500.0, 930.0)),
        (1, UnitTypeId::AIR_SCOUT, p(500.0, 500.0)),
    ]);
    s.waypoint(&[0], p(800.0, 300.0), WaypointKind::Move, false);
    s.waypoint(&[0], p(800.0, 800.0), WaypointKind::Move, true);
    s.waypoint(&[1], p(320.0, 700.0), WaypointKind::Patrol, false);
    let units = s.units(&[2]);
    s.command(
        0,
        CommandKind::Guard {
            units,
            target: Target::Unit(s.handles[0]),
        },
    );
    for _ in 0..60 * TICK_RATE_HZ {
        s.tick();
        if s.group(3) != NO_GROUP {
            break;
        }
    }
    assert!((0..4).all(|k| s.group(k) != NO_GROUP));
    let units = s.units(&[0, 1, 2, 3]);
    s.command(0, CommandKind::Stop { units });
    s.tick();
    for k in 0..4 {
        assert!(s.idle(k), "unit {k}");
    }
    let held: Vec<Vec2> = (0..4).map(|k| s.pos(k)).collect();
    s.tick();
    assert!(s.sim.groups().as_slice().iter().all(|g| g.owner != 0));
    for (k, q) in held.iter().enumerate() {
        assert!((s.pos(k) - *q).length() < 2.0);
    }
}

/// A run with queued waypoints, a patrol, a guard and return fire.
fn busy_scene() -> Scene {
    let mut s = Scene::new(&[
        (0, TANK, p(300.0, 300.0)),
        (0, TANK, p(320.0, 300.0)),
        (0, UnitTypeId::LIGHT_ARTILLERY, p(340.0, 300.0)),
        (0, TANK, p(500.0, 500.0)),
        (0, UnitTypeId::INTERCEPTOR, p(300.0, 320.0)),
        (1, UnitTypeId::LIGHT_ARTILLERY, p(500.0, 930.0)),
        (1, UnitTypeId::AIR_SCOUT, p(500.0, 500.0)),
        (1, TANK, p(1200.0, 1200.0)),
    ]);
    s.waypoint(&[0, 1, 2], p(800.0, 300.0), WaypointKind::Move, false);
    s.waypoint(&[0, 1, 2], p(800.0, 800.0), WaypointKind::AttackMove, true);
    s.waypoint(&[0, 1], p(1100.0, 1100.0), WaypointKind::Patrol, true);
    let units = s.units(&[4]);
    s.command(
        0,
        CommandKind::Guard {
            units,
            target: Target::Unit(s.handles[0]),
        },
    );
    s
}

/// A save in the middle of a queue continues exactly like the original.
#[test]
fn saves_mid_queue_continue_exactly() {
    let mut a = busy_scene();
    a.run_secs(45);
    assert!(a.sim.groups().as_slice().iter().any(|g| g.plan.len() > 1));
    let bytes = a.sim.save(&SaveInfo::default());
    let (mut b, _) = Sim::load(&bytes, Some(&a.sim)).unwrap();
    assert_eq!(b.state_hash(), a.sim.state_hash());
    assert!(b.save(&SaveInfo::default()) == bytes);
    for _ in 0..60 * TICK_RATE_HZ {
        assert_eq!(a.sim.tick(), b.tick());
    }
}

#[test]
fn thread_counts_match() {
    let run = || {
        let mut s = busy_scene();
        (0..90 * TICK_RATE_HZ)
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
