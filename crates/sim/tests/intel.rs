//! Intel on a flat 1 km map: radar blips and identification in vision,
//! the targeting rules for direct fire and for artillery, remembered
//! structures, radar upkeep, and the player view, which must never show
//! an enemy the player has no intel on.

use std::sync::Arc;

use proptest::prelude::*;
use sim::intel::flags;
use sim::{
    BlipKey, Command, CommandKind, Heightmap, INTEL_CELL_M, INTEL_PERIOD, MapInfo, OrderInfo, Sim,
    StructureHandle, StructureTypeId as S, TICK_RATE_HZ, Target, UnitHandle, UnitTypeId as U, Vec2,
    WaypointKind,
};

/// 2 km square, 10 m between samples. The scenes use the south-west
/// kilometre; the commanders, which bring the base income, wait in the
/// east, out of sight of it.
const SAMPLES: u32 = 201;

struct Scene {
    sim: Sim,
    seq: u32,
}

impl Scene {
    fn new() -> Self {
        let map = Arc::new(Heightmap::flat(SAMPLES, SAMPLES));
        let info = MapInfo {
            starts: vec![Vec2::new(100.0, 100.0), Vec2::new(900.0, 900.0)],
            deposits: Vec::new(),
        };
        let mut s = Self {
            sim: Sim::with_map(3, map, Arc::new(info)),
            seq: 0,
        };
        for (p, at) in [
            (0, Vec2::new(1_900.0, 100.0)),
            (1, Vec2::new(1_900.0, 1_900.0)),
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

    /// Runs until the intel has been rebuilt from the state as it is now.
    fn refresh(&mut self) {
        self.tick();
        while !(self.sim.current_tick() - 1).is_multiple_of(INTEL_PERIOD) {
            self.tick();
        }
    }

    fn spawn(&mut self, player: u8, unit_type: U, pos: Vec2) -> UnitHandle {
        self.command(player, CommandKind::DebugSpawn { pos, unit_type });
        self.tick();
        let u = self.sim.units();
        let i = (0..u.len()).max_by_key(|&i| u.ids()[i]).unwrap();
        u.handle_at(i)
    }

    fn kill(&mut self, player: u8, unit: UnitHandle) {
        self.command(player, CommandKind::DebugKill { units: vec![unit] });
        self.tick();
    }

    fn place(&mut self, player: u8, structure_type: S, pos: Vec2) -> StructureHandle {
        self.command(
            player,
            CommandKind::DebugStructure {
                structure_type,
                pos,
            },
        );
        self.tick();
        let s = self.sim.structures();
        let j = (0..s.len()).max_by_key(|&j| s.ids()[j]).unwrap();
        assert_eq!(s.types()[j], structure_type);
        s.handle_at(j)
    }

    fn weapon_target(&self, unit: UnitHandle) -> Option<Target> {
        let u = self.sim.units();
        u.combat()[u.dense_index(unit).unwrap()].weapons[0].target
    }
}

fn p(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y)
}

/// An enemy on radar is a blip with a position and nothing more; in
/// vision it is identified, and the blip goes.
#[test]
fn radar_gives_blips_and_vision_identifies() {
    let mut s = Scene::new();
    let enemy = s.spawn(1, U::ENGINEER_T1, p(800.0, 800.0));
    s.refresh();
    let v = s.sim.view_for(0);
    assert_eq!(v.enemy_units().count(), 0);
    assert!(v.blips().is_empty(), "no radar yet");

    s.place(0, S::RADAR_T1, p(100.0, 100.0));
    s.refresh();
    let v = s.sim.view_for(0);
    assert_eq!(v.enemy_units().count(), 0);
    assert!(v.radar_covers(p(800.0, 800.0)) && !v.sees(p(800.0, 800.0)));
    let blips = v.blips();
    assert_eq!(blips.len(), 1);
    assert_eq!(blips[0].pos, p(800.0, 800.0));

    s.spawn(0, U::ENGINEER_T1, p(700.0, 760.0));
    s.refresh();
    let v = s.sim.view_for(0);
    assert!(v.blips().is_empty());
    let seen: Vec<_> = v.enemy_units().collect();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].handle, enemy);
    assert_eq!(seen[0].unit_type, U::ENGINEER_T1);
    // Player 1 sees the engineer, but knows nothing of the radar.
    let v1 = s.sim.view_for(1);
    assert_eq!(v1.enemy_units().count(), 1);
    assert_eq!(v1.enemy_structures().count(), 0);
    assert!(v1.blips().is_empty() && v1.ghosts().count() == 0);
}

/// Before the first rebuild, and on an enemy it cannot detect, a player
/// cannot give an attack order.
#[test]
fn attack_orders_need_intel() {
    let mut s = Scene::new();
    let tank = s.spawn(0, U::LIGHT_TANK, p(200.0, 500.0));
    let enemy = s.spawn(1, U::ENGINEER_T1, p(700.0, 500.0));
    s.refresh();
    let attack = Target::Unit(enemy);
    s.command(
        0,
        CommandKind::Attack {
            units: vec![tank],
            target: attack,
        },
    );
    s.tick();
    let u = s.sim.units();
    assert_eq!(u.orders()[u.dense_index(tank).unwrap()], sim::Order::Move);
    s.place(0, S::RADAR_T1, p(100.0, 100.0));
    s.refresh();
    s.command(
        0,
        CommandKind::Attack {
            units: vec![tank],
            target: attack,
        },
    );
    s.tick();
    let u = s.sim.units();
    assert_eq!(
        u.orders()[u.dense_index(tank).unwrap()],
        sim::Order::Attack(attack)
    );
}

/// The key of the only blip `player` has.
fn only_blip(sim: &Sim, player: u8) -> BlipKey {
    let blips = sim.view_for(player).blips();
    assert_eq!(blips.len(), 1, "player {player} blips");
    blips[0].key
}

/// The key of `player`'s blip at `at`.
fn blip_at(sim: &Sim, player: u8, at: Vec2) -> BlipKey {
    let blips = sim.view_for(player).blips();
    blips
        .iter()
        .find(|b| b.pos == at)
        .expect("a blip there")
        .key
}

/// The order of one of `player`'s units, as its view shows it.
fn order_info(sim: &Sim, player: u8, unit: UnitHandle) -> OrderInfo {
    let v = sim.view_for(player);
    let u = v.own_unit_details().find(|u| u.info.handle == unit);
    u.unwrap().order
}

/// Two viewers know one enemy by different keys, and a key names only
/// what its own viewer detects.
#[test]
fn blip_keys_differ_between_viewers() {
    let mut s = Scene::new();
    let enemy = s.spawn(2, U::ENGINEER_T1, p(800.0, 500.0));
    s.place(0, S::RADAR_T1, p(100.0, 100.0));
    s.place(1, S::RADAR_T1, p(900.0, 100.0));
    let tank0 = s.spawn(0, U::LIGHT_TANK, p(150.0, 300.0));
    let tank1 = s.spawn(1, U::LIGHT_TANK, p(950.0, 150.0));
    s.refresh();
    let at = p(800.0, 500.0);
    let (k0, k1) = (blip_at(&s.sim, 0, at), blip_at(&s.sim, 1, at));
    assert_ne!(k0, k1);
    let id = s.sim.units().ids()[s.sim.units().dense_index(enemy).unwrap()];
    for k in [k0, k1] {
        assert_ne!(k.0, id.0);
        assert_ne!(k.0, u64::from(enemy.index));
    }
    // Player 1 cannot use player 0's key.
    s.command(
        1,
        CommandKind::AttackBlip {
            units: vec![tank1],
            blip: k0,
        },
    );
    s.command(
        0,
        CommandKind::AttackBlip {
            units: vec![tank0],
            blip: k0,
        },
    );
    s.tick();
    let u = s.sim.units();
    assert_eq!(u.orders()[u.dense_index(tank1).unwrap()], sim::Order::Move);
    assert_eq!(
        u.orders()[u.dense_index(tank0).unwrap()],
        sim::Order::Attack(Target::Unit(enemy))
    );
    // The owner's view shows the key, not the handle.
    assert_eq!(order_info(&s.sim, 0, tank0), OrderInfo::AttackBlip(k0));
}

/// Artillery ordered on a blip fires on it, with radar spread.
#[test]
fn artillery_attacks_a_blip() {
    let mut s = Scene::new();
    s.place(0, S::RADAR_T1, p(100.0, 100.0));
    let enemy = s.spawn(1, U::ENGINEER_T3, p(700.0, 500.0));
    let arty = s.spawn(0, U::LIGHT_ARTILLERY, p(200.0, 500.0));
    s.refresh();
    let key = only_blip(&s.sim, 0);
    s.command(
        0,
        CommandKind::AttackBlip {
            units: vec![arty],
            blip: key,
        },
    );
    let mut hits = 0;
    for _ in 0..30 * TICK_RATE_HZ {
        s.tick();
        hits += s.sim.impacts().len();
    }
    assert_eq!(s.weapon_target(arty), Some(Target::Unit(enemy)));
    assert!(hits > 0, "no shell landed");
    assert!(!s.sim.view_for(0).sees(p(700.0, 500.0)));
    assert_eq!(order_info(&s.sim, 0, arty), OrderInfo::AttackBlip(key));
}

/// A tank ordered on a blip holds fire and closes in; once it sees the
/// target the order goes on, now on the identified unit, and it fires.
#[test]
fn direct_fire_closes_in_on_a_blip() {
    let mut s = Scene::new();
    s.place(0, S::RADAR_T1, p(100.0, 100.0));
    let enemy = s.spawn(1, U::ENGINEER_T1, p(800.0, 500.0));
    let tank = s.spawn(0, U::LIGHT_TANK, p(200.0, 500.0));
    s.refresh();
    let key = only_blip(&s.sim, 0);
    s.command(
        0,
        CommandKind::AttackBlip {
            units: vec![tank],
            blip: key,
        },
    );
    s.run_secs(2.0);
    assert_eq!(s.weapon_target(tank), None, "direct fire needs vision");
    assert_eq!(order_info(&s.sim, 0, tank), OrderInfo::AttackBlip(key));
    let mut fired = false;
    for _ in 0..60 * TICK_RATE_HZ {
        s.tick();
        if s.sim.units().dense_index(enemy).is_none() {
            break;
        }
        if s.weapon_target(tank) == Some(Target::Unit(enemy)) {
            fired = true;
            let u = s.sim.units();
            let at = u.positions()[u.dense_index(enemy).unwrap()].xy();
            assert!(s.sim.view_for(0).sees(at));
            assert_eq!(
                order_info(&s.sim, 0, tank),
                OrderInfo::Attack(Target::Unit(enemy))
            );
        }
    }
    assert!(fired, "the tank never engaged");
    assert!(
        s.sim.units().dense_index(enemy).is_none(),
        "the target lives"
    );
    assert_eq!(order_info(&s.sim, 0, tank), OrderInfo::Move);
}

/// An attack on a blip ends when the blip leaves radar, as if the target
/// had died.
#[test]
fn attack_on_a_blip_ends_when_radar_loses_it() {
    let mut s = Scene::new();
    let radar = s.place(0, S::RADAR_T1, p(100.0, 100.0));
    s.spawn(1, U::ENGINEER_T1, p(800.0, 500.0));
    let tank = s.spawn(0, U::LIGHT_TANK, p(200.0, 500.0));
    s.refresh();
    let key = only_blip(&s.sim, 0);
    s.command(
        0,
        CommandKind::AttackBlip {
            units: vec![tank],
            blip: key,
        },
    );
    s.tick();
    let row = |s: &Scene| s.sim.units().dense_index(tank).unwrap();
    assert!(matches!(
        s.sim.units().orders()[row(&s)],
        sim::Order::Attack(_)
    ));
    s.command(
        0,
        CommandKind::DebugRemoveStructure {
            structures: vec![radar],
        },
    );
    s.refresh();
    let u = s.sim.units();
    assert_eq!(u.orders()[row(&s)], sim::Order::Move);
    assert_eq!(u.targets()[row(&s)], None);
    // A stale key does nothing.
    s.command(
        0,
        CommandKind::AttackBlip {
            units: vec![tank],
            blip: key,
        },
    );
    s.tick();
    assert_eq!(s.sim.units().orders()[row(&s)], sim::Order::Move);
}

/// An order on a blip survives a save and load, pending or under way, and
/// the match goes on as it would have.
#[test]
fn blip_orders_save_and_replay() {
    let run = |save_at: Option<u32>| {
        let mut s = Scene::new();
        s.place(0, S::RADAR_T1, p(100.0, 100.0));
        s.spawn(1, U::ENGINEER_T1, p(800.0, 500.0));
        let tank = s.spawn(0, U::LIGHT_TANK, p(200.0, 500.0));
        let arty = s.spawn(0, U::LIGHT_ARTILLERY, p(200.0, 450.0));
        s.refresh();
        let key = only_blip(&s.sim, 0);
        let tick = s.sim.current_tick() + 3;
        s.sim
            .insert_command(Command {
                tick,
                player: 0,
                seq: 0,
                kind: CommandKind::AttackBlip {
                    units: vec![tank, arty],
                    blip: key,
                },
            })
            .unwrap();
        let mut hashes = Vec::new();
        for k in 0..400 {
            if save_at == Some(k) {
                let info = sim::SaveInfo::default();
                let bytes = s.sim.save(&info);
                let (b, _) = Sim::load(&bytes, None).unwrap();
                assert_eq!(b.save(&info), bytes);
                s.sim = b;
            }
            hashes.push(s.sim.tick());
        }
        hashes
    };
    let straight = run(None);
    assert_eq!(run(None), straight);
    assert_eq!(run(Some(1)), straight, "saved with the order pending");
    assert_eq!(run(Some(50)), straight, "saved under way");
}

/// The mean distance from the target of the artillery's impacts over 60
/// seconds, with the light tank's weapon target at 2 s; the target is on
/// radar and, if `spotted`, also in an engineer's vision.
fn artillery_scatter(spotted: bool) -> (f32, usize, Option<Target>) {
    let mut s = Scene::new();
    s.place(0, S::RADAR_T1, p(100.0, 100.0));
    let target = p(600.0, 500.0);
    let enemy = s.spawn(1, U::ENGINEER_T3, target);
    let arty = s.spawn(0, U::LIGHT_ARTILLERY, p(200.0, 500.0));
    let tank = s.spawn(0, U::LIGHT_TANK, p(200.0, 480.0));
    if spotted {
        s.spawn(0, U::ENGINEER_T1, p(600.0, 380.0));
    }
    s.refresh();
    // Both are ordered on it: the tank must close in, the artillery is in
    // range already.
    s.command(
        0,
        CommandKind::Attack {
            units: vec![arty, tank],
            target: Target::Unit(enemy),
        },
    );
    s.run_secs(2.0);
    assert_eq!(s.weapon_target(arty), Some(Target::Unit(enemy)));
    let tank_target = s.weapon_target(tank);
    // Only the artillery is to fire.
    s.command(0, CommandKind::DebugKill { units: vec![tank] });
    let (mut sum, mut n) = (0.0, 0);
    for _ in 0..60 * TICK_RATE_HZ {
        s.tick();
        for i in s.sim.impacts() {
            sum += (i.pos.xy() - target).length();
            n += 1;
        }
        // Keep the target alive.
        if s.sim.units().dense_index(enemy).is_none() {
            break;
        }
    }
    (sum / n.max(1) as f32, n, tank_target)
}

/// Direct fire holds off a target seen only on radar; artillery fires on
/// it, with a wider spread than on a target in vision.
#[test]
fn artillery_fires_on_radar_with_wider_spread() {
    let (radar, n_radar, tank_radar) = artillery_scatter(false);
    let (vision, n_vision, _) = artillery_scatter(true);
    println!("radar {radar} m over {n_radar}, vision {vision} m over {n_vision}");
    assert!(
        n_radar >= 8 && n_vision >= 8,
        "{n_radar} and {n_vision} impacts"
    );
    assert_eq!(tank_radar, None, "direct fire needs vision");
    assert!(
        radar > 2.0 * vision,
        "radar-only scatter {radar} m against {vision} m in vision"
    );
}

/// The roster's weapons: direct fire, beams and bombs need vision;
/// artillery and missiles also fire on radar.
#[test]
fn which_weapons_fire_on_radar() {
    use sim::WeaponKind as K;
    use sim::combat::engages;
    for t in &sim::UNIT_TYPES {
        for w in t.weapons {
            assert!(engages(w, flags::VISION));
            assert!(engages(w, flags::VISION | flags::RADAR));
            assert!(!engages(w, 0));
            let radar = matches!(w.kind, K::Ballistic | K::Homing { .. });
            assert_eq!(engages(w, flags::RADAR), radar, "{}", t.name);
        }
    }
}

/// An enemy structure once seen stays as a ghost with its last-seen
/// health while out of vision, updates when seen again, and goes when its
/// place is seen empty.
#[test]
fn ghosts_persist_and_update() {
    let mut s = Scene::new();
    let at = p(700.0, 500.0);
    let generator = s.place(1, S::ENERGY_GENERATOR_T1, at);
    let spotter = s.spawn(0, U::ENGINEER_T1, p(700.0, 380.0));
    s.refresh();
    let full = S::ENERGY_GENERATOR_T1.def().health;
    {
        let v = s.sim.view_for(0);
        let seen: Vec<_> = v.enemy_structures().collect();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].handle, generator);
        assert_eq!(v.ghosts().count(), 0, "in vision, so not a ghost");
        assert_eq!(s.sim.intel().ghosts(0).len(), 1);
    }

    // Out of vision: a ghost, kept while artillery on radar wears the
    // structure down.
    s.kill(0, spotter);
    s.place(0, S::RADAR_T1, p(100.0, 100.0));
    let arty = s.spawn(0, U::LIGHT_ARTILLERY, p(300.0, 500.0));
    s.refresh();
    {
        let v = s.sim.view_for(0);
        assert_eq!(v.enemy_structures().count(), 0);
        assert!(v.blips().is_empty(), "the ghost stands for it");
        let ghosts: Vec<_> = v.ghosts().collect();
        assert_eq!(ghosts.len(), 1);
        assert_eq!(ghosts[0].structure, generator);
        assert_eq!(ghosts[0].stype, S::ENERGY_GENERATOR_T1);
        assert_eq!(ghosts[0].health, full);
    }
    s.command(
        0,
        CommandKind::Attack {
            units: vec![arty],
            target: Target::Structure(generator),
        },
    );
    let health = |s: &Scene| {
        let st = s.sim.structures();
        st.dense_index(generator).map(|j| st.health()[j])
    };
    for _ in 0..120 * TICK_RATE_HZ {
        s.tick();
        if health(&s).is_some_and(|h| h < 0.7 * full) {
            break;
        }
    }
    let now = health(&s).expect("still standing");
    assert!(now < full);
    s.command(0, CommandKind::DebugKill { units: vec![arty] });
    s.refresh();
    assert_eq!(s.sim.view_for(0).ghosts().next().unwrap().health, full);

    // Seen again: updated.
    let spotter = s.spawn(0, U::ENGINEER_T1, p(700.0, 380.0));
    s.refresh();
    let now = health(&s).unwrap();
    assert_eq!(s.sim.intel().ghosts(0)[0].health, now);
    assert_eq!(
        s.sim.view_for(0).enemy_structures().next().unwrap().health,
        now
    );

    // Gone while unseen: the ghost stays until its place is seen.
    s.kill(0, spotter);
    s.refresh();
    s.command(
        1,
        CommandKind::DebugRemoveStructure {
            structures: vec![generator],
        },
    );
    s.refresh();
    assert_eq!(s.sim.view_for(0).ghosts().count(), 1);
    s.spawn(0, U::ENGINEER_T1, p(700.0, 380.0));
    s.refresh();
    assert_eq!(s.sim.view_for(0).ghosts().count(), 0);
    assert!(s.sim.intel().ghosts(0).is_empty());
}

/// Radar runs on energy: a T3 radar with no generators drains the store,
/// goes dark, and comes back only with energy to spare.
#[test]
fn radar_goes_dark_without_energy() {
    let mut s = Scene::new();
    s.place(0, S::RADAR_T3, p(100.0, 100.0));
    s.refresh();
    let far = p(900.0, 900.0);
    assert!(s.sim.view_for(0).radar_covers(far));
    let upkeep = S::RADAR_T3.def().energy_upkeep;
    let e = s.sim.economy().player(0).unwrap();
    assert_eq!(e.energy_upkeep, upkeep);
    assert!(e.upkeep_paid);
    s.run_secs(60.0);
    let e = s.sim.economy().player(0).unwrap();
    assert!(!e.upkeep_paid);
    s.refresh();
    assert!(!s.sim.view_for(0).radar_covers(far));
    // Generators pay for it again.
    for k in 0..12 {
        s.place(
            0,
            S::ENERGY_GENERATOR_T2,
            p(300.0 + 60.0 * (k % 6) as f32, 300.0 + 60.0 * (k / 6) as f32),
        );
    }
    s.run_secs(10.0);
    assert!(s.sim.economy().player(0).unwrap().upkeep_paid);
    s.refresh();
    assert!(s.sim.view_for(0).radar_covers(far));
}

/// What player `me` has at each cell, from the state at the start of a
/// rebuild tick, tested cell by cell from each source's cell centre.
fn naive_grid(sim: &Sim, me: u8) -> Vec<u8> {
    let intel = sim.intel();
    let (cols, rows) = (intel.cols(), intel.rows());
    let mut circles = Vec::new();
    let u = sim.units();
    for i in 0..u.len() {
        if u.owners()[i] == me {
            let t = u.types()[i].def();
            circles.push((u.positions()[i].xy(), t.vision, flags::VISION));
            circles.push((u.positions()[i].xy(), t.radar, flags::RADAR));
        }
    }
    let st = sim.structures();
    let paid = sim.economy().player(me).unwrap().upkeep_paid;
    for j in 0..st.len() {
        if st.owners()[j] == me {
            let t = st.types()[j].def();
            let c = st.footprints()[j].centre();
            circles.push((c, t.vision, flags::VISION));
            if st.is_complete(j) && paid {
                circles.push((c, t.radar, flags::RADAR));
            }
        }
    }
    // Each circle is centred on the centre of its source's cell.
    let centre = |x: u32, y: u32| {
        p(
            (x as f32 + 0.5) * INTEL_CELL_M,
            (y as f32 + 0.5) * INTEL_CELL_M,
        )
    };
    for c in &mut circles {
        let k = intel.cell_of(c.0) as u32;
        c.0 = centre(k % cols, k / cols);
    }
    let mut cells = vec![0u8; (cols * rows) as usize];
    for y in 0..rows {
        for x in 0..cols {
            let centre = centre(x, y);
            for &(c, r, f) in &circles {
                if r > 0.0 && (centre - c).length_squared() <= r * r {
                    cells[(y * cols + x) as usize] |= f;
                }
            }
        }
    }
    cells
}

/// Checks a player's view against the full state: every enemy it shows is
/// in vision, every blip is an enemy on radar only, nothing else leaks.
fn check_view(sim: &Sim, me: u8) -> Result<(), TestCaseError> {
    let v = sim.view_for(me);
    let u = sim.units();
    let flags_at = |q: Vec2| sim.intel().flags(me, q);
    let mut expect_units = Vec::new();
    let mut expect_blips = Vec::new();
    for i in 0..u.len() {
        let q = u.positions()[i].xy();
        let f = flags_at(q);
        if u.owners()[i] == me || f & flags::VISION != 0 {
            expect_units.push(u.handle_at(i));
        } else if f & flags::RADAR != 0 {
            expect_blips.push(q);
        }
    }
    let got: Vec<_> = v.units().map(|x| x.handle).collect();
    prop_assert_eq!(got, expect_units);
    let all_blips = v.blips();
    let blips: Vec<_> = all_blips.iter().map(|b| b.pos).collect();
    // Keys tell blips apart and hide their handles.
    let mut keys: Vec<_> = all_blips.iter().map(|b| b.key).collect();
    keys.sort_unstable();
    keys.dedup();
    prop_assert_eq!(keys.len(), all_blips.len());
    prop_assert!(blips.len() >= expect_blips.len());
    prop_assert_eq!(&blips[..expect_blips.len()], &expect_blips[..]);
    let st = sim.structures();
    for x in v.structures() {
        let j = st.dense_index(x.handle).unwrap();
        prop_assert!(
            x.owner == me
                || sim.intel().footprint_flags(me, st.footprints()[j]) & flags::VISION != 0
        );
    }
    for b in &blips[expect_blips.len()..] {
        // A structure on radar, not in vision and never seen.
        let j = (0..st.len()).find(|&j| st.footprints()[j].centre() == *b);
        let j = j.expect("a blip stands for something");
        prop_assert!(st.owners()[j] != me);
        let f = sim.intel().footprint_flags(me, st.footprints()[j]);
        prop_assert!(f & flags::RADAR != 0 && f & flags::VISION == 0);
    }
    for g in v.ghosts() {
        prop_assert!(g.owner != me);
        prop_assert!(sim.intel().footprint_flags(me, g.footprint) & flags::VISION == 0);
    }
    for w in v.wrecks() {
        prop_assert!(flags_at(w.pos.xy()) & flags::VISION != 0);
    }
    // Falling hulls: the player's own, and others only where it sees
    // them now.
    let last = sim.current_tick() - 1;
    let expect_falls: Vec<_> = sim
        .falls()
        .iter()
        .filter(|f| {
            let at = f.pos_at(f.time_after(last), sim.heightmap());
            f.owner == me || flags_at(at.xy()) & flags::VISION != 0
        })
        .copied()
        .collect();
    let falls: Vec<_> = v.falls().collect();
    prop_assert_eq!(falls, expect_falls);
    // Orders, work, production and pending commands: the player's own
    // only.
    let own: Vec<_> = v.own_units().map(|x| x.handle).collect();
    let detailed: Vec<_> = v.own_unit_details().map(|x| x.info.handle).collect();
    prop_assert_eq!(own, detailed);
    for x in v.own_unit_details() {
        prop_assert_eq!(x.info.owner, me);
        // An attack order names by handle only what the player sees or
        // remembers.
        match x.order {
            OrderInfo::Attack(Target::Unit(h)) => {
                let i = u.dense_index(h).unwrap();
                prop_assert!(flags_at(u.positions()[i].xy()) & flags::VISION != 0);
            }
            OrderInfo::Attack(Target::Structure(h)) => {
                let j = st.dense_index(h).unwrap();
                let f = sim.intel().footprint_flags(me, st.footprints()[j]);
                prop_assert!(f & flags::VISION != 0 || sim.intel().remembers(me, st.ids()[j]));
            }
            // A guard order names only the player's own.
            OrderInfo::Guard(Target::Unit(h)) => {
                prop_assert_eq!(u.owners()[u.dense_index(h).unwrap()], me);
            }
            OrderInfo::Guard(Target::Structure(h)) => {
                prop_assert_eq!(st.owners()[st.dense_index(h).unwrap()], me);
            }
            _ => {}
        }
        prop_assert!(x.loop_back.is_none_or(|k| k < x.plan.len()));
        // Cargo: the player's own transports' only.
        let i = u.dense_index(x.info.handle).unwrap();
        let carried = sim.transports().get(u.ids()[i]);
        prop_assert_eq!(
            &x.cargo,
            &carried.map_or_else(Vec::new, |e| e.cargo.clone())
        );
        prop_assert!(carried.is_none_or(|e| e.owner == me));
    }
    // No carried unit shows, its owner's or another's.
    let shown: Vec<_> = v.units().map(|x| x.handle).collect();
    for e in sim.transports().as_slice() {
        for c in &e.cargo {
            prop_assert!(!shown.contains(&c.handle));
            prop_assert!(u.dense_index(c.handle).is_none());
        }
    }
    let own: Vec<_> = v.own_structures().map(|x| x.handle).collect();
    let detailed: Vec<_> = v.own_structure_details().map(|x| x.info.handle).collect();
    prop_assert_eq!(own, detailed);
    for g in v.own_factory_groups() {
        prop_assert_eq!(g.owner, me);
    }
    for c in v.pending_commands() {
        prop_assert_eq!(c.player, me);
        prop_assert!(c.tick >= sim.current_tick());
    }
    Ok(())
}

fn spawn_kind() -> impl Strategy<Value = CommandKind> {
    let pos = (0.0f32..1000.0, 0.0f32..1000.0).prop_map(|(x, y)| p(x, y));
    prop_oneof![
        4 => (pos.clone(), 0u8..23).prop_map(|(pos, t)| CommandKind::DebugSpawn {
            pos,
            unit_type: U(t),
        }),
        1 => pos.clone().prop_map(|pos| CommandKind::DebugSpawn {
            pos,
            unit_type: U::TRANSPORT,
        }),
        1 => (pos.clone(), 0u8..24).prop_map(|(pos, t)| CommandKind::DebugStructure {
            structure_type: S(t),
            pos,
        }),
        1 => pos.prop_map(|pos| CommandKind::DebugStructure {
            structure_type: S::RADAR_T1,
            pos,
        }),
    ]
}

/// Runs `f` on a pool of one thread. A tick or load started outside any
/// pool hands each parallel step to a worker and sleeps until it returns;
/// this test runs thousands of small ones, and the test runner already
/// fills every core.
fn serial<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .expect("thread pool")
        .install(f)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    /// Random battles among three players: each grid equals the reference
    /// at every rebuild, and no view shows what its player cannot know.
    #[test]
    fn views_never_leak(
        seed in any::<u64>(),
        spawns in prop::collection::vec((0u8..3, spawn_kind()), 1..60),
        moves in prop::collection::vec(
            (1u32..60, 0u8..3, 0.0f32..1000.0, 0.0f32..1000.0, 0u8..6),
            0..20,
        ),
    ) {
        serial(|| -> Result<(), TestCaseError> {
            let map = Arc::new(Heightmap::flat(SAMPLES, SAMPLES));
            let mut sim = Sim::with_map(seed, map, Arc::new(MapInfo::default()));
            for (seq, (player, kind)) in spawns.into_iter().enumerate() {
                sim.insert_command(Command { tick: 0, player, seq: seq as u32, kind }).unwrap();
            }
            for (seq, (tick, player, x, y, how)) in moves.into_iter().enumerate() {
                // Every unit the player may have: handles of low slots.
                let units: Vec<_> = (0..40).map(|index| UnitHandle { index, generation: 0 }).collect();
                let kind = match how {
                    0 | 1 => CommandKind::AttackMove { units, target: p(x, y) },
                    // Patrols, and guards of whatever unit is in a slot.
                    2 => CommandKind::Waypoint {
                        units,
                        target: p(x, y),
                        kind: WaypointKind::Patrol,
                        queue: false,
                        facing: None,
                    },
                    // Board whatever unit is in a slot, if a transport, and
                    // set down later.
                    4 => {
                        let transport = units[x as usize % 40];
                        CommandKind::Load { units, transport, queue: false }
                    }
                    5 => CommandKind::Unload { transports: units, pos: p(x, y), queue: true },
                    _ => {
                        let target = Target::Unit(units[x as usize % 40]);
                        CommandKind::Guard { units, target }
                    }
                };
                sim.insert_command(Command { tick, player, seq: seq as u32, kind }).unwrap();
            }
            for _ in 0..80 {
                // Now and then each player sends its units at its first blip.
                let now = sim.current_tick();
                if now.is_multiple_of(10) {
                    for me in 0..3u8 {
                        if let Some(b) = sim.view_for(me).blips().first() {
                            let units = (0..40).map(|index| UnitHandle { index, generation: 0 }).collect();
                            let kind = CommandKind::AttackBlip { units, blip: b.key };
                            let seq = 1_000 + u32::from(me);
                            sim.insert_command(Command { tick: now, player: me, seq, kind }).unwrap();
                        }
                    }
                }
                let rebuild = sim.current_tick().is_multiple_of(INTEL_PERIOD);
                let expect: Vec<_> = if rebuild {
                    (0..3).map(|me| naive_grid(&sim, me)).collect()
                } else {
                    Vec::new()
                };
                sim.tick();
                prop_assert!(sim.check_invariants().is_ok());
                for me in 0..3u8 {
                    if rebuild && let Some(cells) = sim.intel().cells(me) {
                        prop_assert_eq!(cells, &expect[usize::from(me)][..], "player {}", me);
                    }
                    check_view(&sim, me)?;
                }
            }
            Ok(())
        })?;
    }
}
