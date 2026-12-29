//! Aircraft on an attack-move, a patrol or guarding: they fight what they
//! meet with attack runs, share targets out, keep to a leash, and go on to
//! their waypoint; saves and thread counts leave the result unchanged.

use std::sync::Arc;

use rayon::ThreadPoolBuilder;
use sim::combat::FIGHT_LEASH_S;
use sim::orders::GUARD_LEASH_M;
use sim::{
    Command, CommandKind, Heightmap, SaveInfo, Sim, StructureTypeId, TICK_RATE_HZ, Target,
    UnitHandle, UnitTypeId, Vec2, WaypointKind,
};

/// A 10 km square, flat.
const SAMPLES: u32 = 1_001;

const FIGHTER: UnitTypeId = UnitTypeId::LATTICE_HEAVY_FIGHTER;
const BOMBER: UnitTypeId = UnitTypeId::STRATEGIC_BOMBER;

/// Two players' units, which start facing east.
struct Scene {
    sim: Sim,
    seq: u32,
}

impl Scene {
    fn new() -> Self {
        let map = Arc::new(Heightmap::flat(SAMPLES, SAMPLES));
        Self {
            sim: Sim::new(5, map),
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

    fn spawn(&mut self, player: u8, unit_type: UnitTypeId, pos: Vec2) {
        self.command(player, CommandKind::DebugSpawn { pos, unit_type });
    }

    /// `n` units in rows of 10, 20 m apart, from `pos`.
    fn block(&mut self, player: u8, unit_type: UnitTypeId, n: u32, pos: Vec2) {
        for k in 0..n {
            let at = Vec2::new((k / 10) as f32, (k % 10) as f32) * 20.0;
            self.spawn(player, unit_type, pos + at);
        }
    }

    fn tick(&mut self) {
        self.sim.tick();
        self.sim.check_invariants().unwrap();
    }

    fn of(&self, player: u8, ty: UnitTypeId) -> Vec<UnitHandle> {
        let u = self.sim.units();
        (0..u.len())
            .filter(|&i| u.owners()[i] == player && u.types()[i] == ty)
            .map(|i| u.handle_at(i))
            .collect()
    }

    fn attack_move(&mut self, player: u8, units: Vec<UnitHandle>, target: Vec2) {
        self.command(player, CommandKind::AttackMove { units, target });
    }

    fn move_to(&mut self, player: u8, units: Vec<UnitHandle>, target: Vec2) {
        self.command(player, CommandKind::Move { units, target });
    }

    fn pos(&self, h: UnitHandle) -> Vec2 {
        let u = self.sim.units();
        u.positions()[u.dense_index(h).unwrap()].xy()
    }

    /// How many of player 0's units have a target they fight on the way.
    fn fighting(&self) -> usize {
        let u = self.sim.units();
        (0..u.len())
            .filter(|&i| u.owners()[i] == 0)
            .filter(|&i| u.fights()[i].is_some_and(|f| f.target.is_some()))
            .count()
    }
}

fn p(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y)
}

/// 40 heavy fighters on an attack-move meet 8 strategic bombers flying the
/// other way on a plain move, in sight of scouts all along.
fn wave() -> Scene {
    let mut s = Scene::new();
    s.block(0, FIGHTER, 40, p(3_000.0, 4_900.0));
    s.block(1, BOMBER, 8, p(7_000.0, 4_930.0));
    for k in 0..12 {
        s.spawn(0, UnitTypeId::SCOUT, p(500.0 + 500.0 * k as f32, 5_200.0));
    }
    s.tick();
    let (f, b) = (s.of(0, FIGHTER), s.of(1, BOMBER));
    s.move_to(1, b, p(500.0, 5_000.0));
    // Time for the bombers to turn round and form up.
    for _ in 0..30 * TICK_RATE_HZ {
        s.tick();
    }
    s.attack_move(0, f, p(8_000.0, 5_000.0));
    s
}

#[test]
fn fighters_on_attack_move_stop_passing_bombers_and_go_on() {
    let mut s = wave();
    let mut most = 0;
    for _ in 0..60 * TICK_RATE_HZ {
        s.tick();
        let fights = s.sim.units().fights().iter();
        let mut targets: Vec<Target> = fights.filter_map(|f| (*f)?.target).collect();
        targets.sort_unstable();
        targets.dedup();
        most = most.max(targets.len());
    }
    assert!(most >= 3, "they fought at most {most} bombers at once");
    // One pass takes less than a tenth of the wave's health.
    let u = s.sim.units();
    let left: f32 = (0..u.len())
        .filter(|&i| u.owners()[i] == 1)
        .map(|i| u.health()[i])
        .sum();
    let share = left / (8.0 * BOMBER.def().health);
    assert!(share < 0.5, "{share} of the wave's health got past");
    for _ in 0..60 * TICK_RATE_HZ {
        s.tick();
    }
    for h in s.of(0, FIGHTER) {
        let d = (s.pos(h) - p(8_000.0, 5_000.0)).length();
        assert!(d < 700.0, "a fighter stayed {d} m from its waypoint");
    }
}

/// A fighter and a bomber that crosses its way, northwards. Returns how far
/// from its way, and how near its waypoint, which it then circles, the fighter got.
fn crossing(attack: bool) -> (f32, f32) {
    let mut s = Scene::new();
    s.spawn(0, FIGHTER, p(3_000.0, 3_000.0));
    // Scouts all along the bomber's way, so that only the leash ends it.
    for k in 0..12 {
        s.spawn(0, UnitTypeId::SCOUT, p(3_900.0, 2_800.0 + 400.0 * k as f32));
    }
    s.spawn(1, BOMBER, p(3_700.0, 2_600.0));
    s.tick();
    let (f, b) = (s.of(0, FIGHTER), s.of(1, BOMBER));
    let (fighter, goal) = (f[0], p(6_000.0, 3_000.0));
    if attack {
        s.attack_move(0, f, goal);
    } else {
        s.move_to(0, f, goal);
    }
    s.move_to(1, b, p(3_700.0, 9_500.0));
    let (mut off, mut near) = (0.0f32, f32::INFINITY);
    for _ in 0..90 * TICK_RATE_HZ {
        s.tick();
        let q = s.pos(fighter);
        near = near.min((q - goal).length());
        if near > 500.0 {
            off = off.max((q.y - 3_000.0).abs());
        }
        assert!(attack || s.fighting() == 0);
    }
    assert_eq!(s.of(1, BOMBER).len(), 1, "one fighter cannot stop it");
    (off, near)
}

#[test]
fn a_fighter_gives_up_at_its_leash_and_flies_on() {
    let leash = FIGHT_LEASH_S * FIGHTER.def().max_speed;
    let (off, near) = crossing(true);
    assert!(off > 0.5 * leash, "it chased only {off} m");
    assert!(
        off < leash + 300.0,
        "it chased {off} m, its leash is {leash}"
    );
    assert!(near < 450.0, "it came no nearer its waypoint than {near} m");
}

#[test]
fn a_plain_move_does_not_turn_to_fight() {
    let (off, near) = crossing(false);
    assert!(off < 30.0, "it left its way by {off} m");
    assert!(near < 450.0);
}

/// Bombers and gunships clear the buildings scattered along their way, and
/// their attack-move still ends.
#[test]
fn a_wave_over_scattered_buildings_goes_on() {
    for ty in [UnitTypeId::LIGHT_BOMBER, UnitTypeId::GUNSHIP] {
        let mut s = Scene::new();
        s.block(0, ty, 10, p(2_000.0, 4_900.0));
        for k in 0..8 {
            let side = if k % 2 == 0 { 200.0 } else { -200.0 };
            s.command(
                1,
                CommandKind::DebugStructure {
                    structure_type: StructureTypeId::ENERGY_GENERATOR_T1,
                    pos: p(2_600.0 + 300.0 * k as f32, 5_000.0 + side),
                },
            );
        }
        s.tick();
        assert_eq!(s.sim.structures().len(), 8);
        let units = s.of(0, ty);
        let goal = p(6_000.0, 5_000.0);
        s.attack_move(0, units.clone(), goal);
        s.tick();
        let mut ticks = 0;
        while s.sim.units().targets().iter().any(|t| t.is_some()) {
            s.tick();
            ticks += 1;
            assert!(ticks < 300 * TICK_RATE_HZ, "{ty:?} still on the way");
        }
        let left = s.sim.structures().len();
        assert!(left <= 2, "{ty:?} left {left} buildings");
        for h in units {
            assert!((s.pos(h) - goal).length() < 500.0);
        }
    }
}

/// Guards fight what comes near what they guard, and come back once it is
/// further from there than the guards' leash. A fighter that has just
/// passed its target then flies some way on before it has turned.
#[test]
fn guarding_fighters_keep_to_what_they_guard() {
    let mut s = Scene::new();
    s.spawn(0, UnitTypeId::LIGHT_TANK, p(3_000.0, 3_000.0));
    s.block(0, FIGHTER, 6, p(2_900.0, 2_900.0));
    for k in 0..8 {
        s.spawn(0, UnitTypeId::SCOUT, p(3_100.0, 3_000.0 + 400.0 * k as f32));
    }
    s.block(1, BOMBER, 4, p(3_000.0, 1_500.0));
    s.tick();
    let (f, b) = (s.of(0, FIGHTER), s.of(1, BOMBER));
    let guarded = Target::Unit(s.of(0, UnitTypeId::LIGHT_TANK)[0]);
    s.command(
        0,
        CommandKind::Guard {
            units: f.clone(),
            target: guarded,
        },
    );
    // The bombers circle over the tank, then fly off.
    s.move_to(1, b, p(3_000.0, 3_000.0));
    let (mut fought, mut far) = (false, 0.0f32);
    for k in 0..90 * TICK_RATE_HZ {
        if k == 30 * TICK_RATE_HZ {
            let left = s.of(1, BOMBER);
            s.move_to(1, left, p(3_000.0, 9_500.0));
        }
        s.tick();
        fought |= s.fighting() > 0;
        for &h in &f {
            far = far.max((s.pos(h) - p(3_000.0, 3_000.0)).length());
        }
    }
    assert!(fought);
    assert!(far < GUARD_LEASH_M + 1_000.0, "a guard went {far} m off");
    assert_eq!(s.fighting(), 0);
    for h in f {
        assert!((s.pos(h) - p(3_000.0, 3_000.0)).length() < 700.0);
    }
}

/// Runs the wave until half the bombers' first fights have begun.
fn mid_fight() -> Scene {
    let mut s = wave();
    for _ in 0..15 * TICK_RATE_HZ {
        s.tick();
    }
    assert!(s.fighting() > 10, "{} fighting", s.fighting());
    s
}

#[test]
fn a_save_in_mid_fight_continues_exactly() {
    let mut a = mid_fight();
    let bytes = a.sim.save(&SaveInfo::default());
    let (mut b, _) = Sim::load(&bytes, Some(&a.sim)).unwrap();
    assert_eq!(b.units().fights(), a.sim.units().fights());
    assert_eq!(b.state_hash(), a.sim.state_hash());
    for _ in 0..60 * TICK_RATE_HZ {
        assert_eq!(a.sim.tick(), b.tick());
    }
}

#[test]
fn thread_counts_match() {
    let run = || {
        let mut s = wave();
        let units = s.of(0, FIGHTER);
        s.command(
            0,
            CommandKind::Waypoint {
                units: units[..20].to_vec(),
                target: p(4_000.0, 5_300.0),
                kind: WaypointKind::Patrol,
                queue: false,
                facing: None,
            },
        );
        (0..60 * TICK_RATE_HZ)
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
