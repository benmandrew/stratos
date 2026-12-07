//! Commanders, defeat and strategic weapons on flat maps: the commander
//! brings the base economy and builds T1 structures fast; its death
//! defeats its player, whose base goes down over a deterministic window,
//! whose commands are ignored, and whose fall can end the match. Shields
//! absorb enemy shots, bombs and beams, drop at zero, recharge after their
//! delay, let shots out and friendly shots through, spare what is inside
//! from blasts outside, and go dark without energy. Long-range artillery
//! reaches 12 km and fires on radar blips.

use std::sync::Arc;

use sim::{
    Command, CommandKind, DEFEAT_DELAY_TICKS, DEFEAT_WINDOW_TICKS, EntityId, Heightmap, MapInfo,
    Sim, StructureHandle, StructureTypeId as S, TICK_RATE_HZ, Target, UnitHandle, UnitTypeId as U,
    Vec2, destruction_tick,
};

const SEED: u64 = 11;

struct Scene {
    sim: Sim,
    seq: u32,
}

impl Scene {
    /// A flat map `w` by `h` km.
    fn new(w: u32, h: u32) -> Self {
        let map = Arc::new(Heightmap::flat(w * 100 + 1, h * 100 + 1));
        Self {
            sim: Sim::with_map(SEED, map, Arc::new(MapInfo::default())),
            seq: 0,
        }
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
        let s = self.sim.structures();
        (0..s.len())
            .filter(|&j| s.types()[j] == structure_type)
            .find(|&j| s.footprints()[j].distance(pos) < 30.0)
            .map(|j| s.handle_at(j))
            .expect("structure placed")
    }

    fn kill(&mut self, player: u8, units: Vec<UnitHandle>) {
        self.command(player, CommandKind::DebugKill { units });
    }

    fn unit_health(&self, h: UnitHandle) -> f32 {
        let u = self.sim.units();
        u.dense_index(h).map_or(0.0, |i| u.health()[i])
    }

    fn structure_health(&self, h: StructureHandle) -> f32 {
        let s = self.sim.structures();
        s.dense_index(h).map_or(0.0, |j| s.health()[j])
    }

    fn shield(&self, h: StructureHandle) -> sim::ShieldState {
        let s = self.sim.structures();
        s.shields()[s.dense_index(h).expect("shield generator alive")]
    }

    fn eco(&self, p: u8) -> sim::PlayerEconomy {
        *self.sim.economy().player(p).unwrap()
    }

    /// Runs until the shield is up, at most its recharge delay and two
    /// seconds: the store first fills with enough energy to restart the
    /// upkeep.
    fn until_up(&mut self, h: StructureHandle) {
        let limit = u32::from(shield_stats().recharge_ticks()) + 2 * TICK_RATE_HZ;
        for _ in 0..limit {
            if self.shield(h).is_up() {
                return;
            }
            self.tick();
        }
        panic!("shield never came up: {:?}", self.shield(h));
    }
}

fn p(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y)
}

fn shield_stats() -> sim::ShieldStats {
    S::SHIELD_GENERATOR.def().shield.unwrap()
}

/// A powered shield for player 1 at `c`: the generator, a T3 power plant
/// beside it, and player 1's commander well away. Returns the generator
/// once its bubble is up.
fn powered_shield(s: &mut Scene, c: Vec2, commander_at: Vec2) -> StructureHandle {
    s.spawn(1, U::COMMANDER, commander_at);
    let g = s.place(1, S::SHIELD_GENERATOR, c);
    s.place(1, S::ENERGY_GENERATOR_T3, c + p(0.0, 70.0));
    s.until_up(g);
    g
}

// ---- Commander and economy ----

/// The commander alone brings the base income and storage, and both stop
/// when it dies. A real match starts with one commander per player and
/// full stores.
#[test]
fn commander_brings_the_base_economy() {
    let mut s = Scene::new(1, 1);
    s.tick();
    assert_eq!(s.eco(0).mass_income, 0.0);
    assert_eq!(s.eco(0).mass_capacity, 0.0);
    let c = s.spawn(0, U::COMMANDER, p(500.0, 500.0));
    s.tick();
    let e = s.eco(0);
    assert_eq!((e.mass_income, e.energy_income), (1.0, 20.0));
    assert_eq!((e.mass_capacity, e.energy_capacity), (500.0, 5_000.0));
    s.kill(0, vec![c]);
    s.tick();
    s.tick();
    let e = s.eco(0);
    assert_eq!((e.mass_income, e.energy_income), (0.0, 0.0));
    assert_eq!((e.mass, e.energy), (0.0, 0.0));

    let map = Arc::new(Heightmap::flat(201, 201));
    let info = MapInfo {
        starts: vec![p(300.0, 300.0), p(1_700.0, 1_700.0), p(300.0, 1_700.0)],
        deposits: Vec::new(),
    };
    let mut sim = Sim::new_match(SEED, map, Arc::new(info), 3);
    sim.tick();
    sim.check_invariants().unwrap();
    let u = sim.units();
    assert_eq!(u.len(), 3);
    assert!(u.types().iter().all(|t| *t == U::COMMANDER));
    for p in 0..3 {
        let e = sim.economy().player(p).unwrap();
        assert_eq!((e.mass, e.energy), (500.0, 5_000.0));
        assert!(sim.match_state().player(p).unwrap().in_match);
    }
    assert_eq!(sim.match_state().standing().count(), 3);
}

/// The commander raises a T1 factory alone in seconds, cannot build T2
/// structures, and no factory builds a commander.
#[test]
fn commander_builds_t1_fast_and_is_not_buildable() {
    let mut s = Scene::new(1, 1);
    // Spawned in the first tick, so the stores start full.
    let c = s.spawn(0, U::COMMANDER, p(500.0, 470.0));
    // Enough energy for the T2 attempt to fail on tier, not cost.
    s.place(0, S::ENERGY_GENERATOR_T3, p(600.0, 600.0));
    s.command(
        0,
        CommandKind::Build {
            units: vec![c],
            structure_type: S::LAND_FACTORY_T1,
            pos: p(500.0, 520.0),
            queue: false,
        },
    );
    s.tick();
    let mut secs = 0.0;
    let factory = loop {
        s.run_secs(0.5);
        secs += 0.5;
        let st = s.sim.structures();
        if let Some(j) =
            (0..st.len()).find(|&j| st.types()[j] == S::LAND_FACTORY_T1 && st.is_complete(j))
        {
            break st.handle_at(j);
        }
        assert!(secs < 30.0, "the factory took too long");
    };
    let t = S::LAND_FACTORY_T1.def();
    let expected = t.work / U::COMMANDER.def().build_rate;
    assert!(secs <= expected + 3.0, "{secs} s against {expected} s");

    s.command(
        0,
        CommandKind::Build {
            units: vec![c],
            structure_type: S::POINT_DEFENCE_T2,
            pos: p(440.0, 440.0),
            queue: false,
        },
    );
    s.run_secs(2.0);
    let st = s.sim.structures();
    assert!(!(0..st.len()).any(|j| st.types()[j] == S::POINT_DEFENCE_T2));

    s.command(
        0,
        CommandKind::QueueUnits {
            factories: vec![factory],
            unit_type: U::COMMANDER,
            count: 1,
        },
    );
    s.run_secs(60.0);
    let commanders = s.sim.units().types().iter().filter(|t| **t == U::COMMANDER);
    assert_eq!(commanders.count(), 1);
}

// ---- Defeat and victory ----

/// When the commander dies, every unit and structure of its owner goes at
/// its own tick inside the window, as `destruction_tick` gives it, and
/// leaves a wreck. Blocks stay.
#[test]
fn defeat_destroys_the_base_over_the_window() {
    let mut s = Scene::new(2, 2);
    s.spawn(1, U::COMMANDER, p(1_800.0, 1_800.0));
    let c = s.spawn(0, U::COMMANDER, p(300.0, 300.0));
    for k in 0..12 {
        let t = [U::LIGHT_TANK, U::ENGINEER_T1, U::GUNSHIP][k % 3];
        s.spawn(0, t, p(200.0 + 30.0 * k as f32, 500.0));
    }
    for k in 0..6 {
        s.place(0, S::MASS_STORAGE, p(150.0 + 60.0 * k as f32, 150.0));
    }
    s.command(
        2,
        CommandKind::DebugPlaceStructure {
            pos: p(1_000.0, 1_000.0),
            size: p(20.0, 20.0),
        },
    );
    s.tick();
    let ids = |s: &Scene| -> Vec<EntityId> {
        let u = s.sim.units();
        let st = s.sim.structures();
        let mut v: Vec<_> = (0..u.len())
            .filter(|&i| u.owners()[i] == 0)
            .map(|i| u.ids()[i])
            .chain(
                (0..st.len())
                    .filter(|&j| st.owners()[j] == 0)
                    .map(|j| st.ids()[j]),
            )
            .collect();
        v.sort();
        v
    };
    let before = ids(&s);
    assert_eq!(before.len(), 19);
    let wrecks = s.sim.stats().wrecks_created;
    let blocks = s.sim.structures().len() - 6;

    let defeat = s.sim.current_tick();
    s.kill(0, vec![c]);
    s.tick();
    let m = s.sim.match_state();
    assert_eq!(m.defeated_at(0), Some(defeat));
    assert!(m.result().is_some(), "player 1 stands alone");
    assert_eq!(m.result().unwrap().winner, Some(1));

    let mut ticks = std::collections::BTreeSet::new();
    let mut alive = ids(&s);
    assert_eq!(alive.len(), 18);
    while s.sim.current_tick() <= defeat + DEFEAT_DELAY_TICKS + DEFEAT_WINDOW_TICKS {
        let tick = s.sim.current_tick();
        s.tick();
        let now = ids(&s);
        for id in &alive {
            let due = destruction_tick(SEED, defeat, *id);
            assert!(due >= defeat + DEFEAT_DELAY_TICKS);
            assert!(due < defeat + DEFEAT_DELAY_TICKS + DEFEAT_WINDOW_TICKS);
            assert_eq!(
                now.contains(id),
                due > tick,
                "entity {id:?}, due {due}, tick {tick}"
            );
            if due == tick {
                ticks.insert(tick);
            }
        }
        alive = now;
    }
    assert!(alive.is_empty());
    assert!(ticks.len() > 5, "destruction is spread: {ticks:?}");
    // Each entity left a wreck, the commander included, once the last
    // aircraft landed; blocks stay.
    for _ in 0..sim::falls::MAX_FALL_TICKS {
        if s.sim.falls().is_empty() {
            break;
        }
        s.tick();
    }
    assert!(s.sim.falls().is_empty());
    assert_eq!(s.sim.stats().wrecks_created, wrecks + 19);
    assert_eq!(s.sim.structures().len(), blocks);
    let e = s.eco(0);
    assert_eq!((e.units, e.structures), (0, 0));
}

/// The destruction order depends on the seed and the defeat tick, and on
/// nothing else: two runs agree, and another seed differs.
#[test]
fn destruction_ticks_are_deterministic() {
    let ticks = |seed: u64| -> Vec<u32> {
        (1..200u64)
            .map(|id| destruction_tick(seed, 500, EntityId(id)))
            .collect()
    };
    let a = ticks(1);
    assert_eq!(a, ticks(1));
    assert_ne!(a, ticks(2));
    let lo = 500 + DEFEAT_DELAY_TICKS;
    assert!(
        a.iter()
            .all(|&t| (lo..lo + DEFEAT_WINDOW_TICKS).contains(&t))
    );
    // Spread over most of the window.
    let span = a.iter().max().unwrap() - a.iter().min().unwrap();
    assert!(span > DEFEAT_WINDOW_TICKS * 8 / 10, "{span}");
}

/// A defeated player's commands are ignored: no spawns, no moves, no
/// builds.
#[test]
fn defeated_players_commands_are_ignored() {
    let mut s = Scene::new(1, 1);
    s.spawn(1, U::COMMANDER, p(900.0, 900.0));
    s.spawn(2, U::COMMANDER, p(900.0, 100.0));
    let c = s.spawn(0, U::COMMANDER, p(100.0, 100.0));
    let tank = s.spawn(0, U::LIGHT_TANK, p(150.0, 150.0));
    s.kill(0, vec![c]);
    s.tick();
    assert!(s.sim.match_state().is_defeated(0));
    assert!(s.sim.match_state().result().is_none());
    let spawned = s.sim.stats().spawned;
    let before = s.sim.units().positions()[s.sim.units().dense_index(tank).unwrap()];
    s.command(
        0,
        CommandKind::DebugSpawn {
            pos: p(300.0, 300.0),
            unit_type: U::LIGHT_TANK,
        },
    );
    s.command(
        0,
        CommandKind::Move {
            units: vec![tank],
            target: p(600.0, 150.0),
        },
    );
    s.command(
        0,
        CommandKind::DebugStructure {
            structure_type: S::MASS_STORAGE,
            pos: p(400.0, 400.0),
        },
    );
    s.run_secs(2.0);
    assert_eq!(s.sim.stats().spawned, spawned);
    let u = s.sim.units();
    assert_eq!(u.positions()[u.dense_index(tank).unwrap()], before);
    assert!(s.sim.structures().is_empty());
    // Other players' commands still apply.
    s.spawn(1, U::LIGHT_TANK, p(800.0, 800.0));
    assert_eq!(s.sim.stats().spawned, spawned + 1);
}

/// The match ends when one player stands; if the last players fall in
/// the same tick, nobody wins. A player with two commanders falls only
/// with the second.
#[test]
fn victory_goes_to_the_last_player_standing() {
    let mut s = Scene::new(2, 2);
    let a = s.spawn(0, U::COMMANDER, p(200.0, 200.0));
    let b1 = s.spawn(1, U::COMMANDER, p(1_800.0, 200.0));
    let b2 = s.spawn(1, U::COMMANDER, p(1_800.0, 400.0));
    let c = s.spawn(2, U::COMMANDER, p(200.0, 1_800.0));
    let m = |s: &Scene| s.sim.match_state().clone();
    assert_eq!(m(&s).standing().collect::<Vec<_>>(), [0, 1, 2]);

    s.kill(1, vec![b1]);
    s.tick();
    assert!(!m(&s).is_defeated(1));
    s.kill(2, vec![c]);
    s.tick();
    assert!(m(&s).is_defeated(2));
    assert!(m(&s).result().is_none());
    let end = s.sim.current_tick();
    s.kill(1, vec![b2]);
    s.tick();
    let r = m(&s).result().unwrap();
    assert_eq!((r.tick, r.winner), (end, Some(0)));
    // The result is final.
    s.kill(0, vec![a]);
    s.tick();
    assert_eq!(m(&s).result(), Some(r));

    let mut s = Scene::new(1, 1);
    let a = s.spawn(0, U::COMMANDER, p(100.0, 100.0));
    let b = s.spawn(1, U::COMMANDER, p(900.0, 900.0));
    let end = s.sim.current_tick();
    s.kill(0, vec![a, b]);
    s.kill(1, vec![b]);
    s.tick();
    let r = m(&s).result().unwrap();
    assert_eq!((r.tick, r.winner), (end, None));
}

// ---- Shields ----

/// Enemy shots hit the bubble, not what is under it. At zero the bubble
/// drops and the generator takes damage; after the delay it returns at
/// part of its pool and regenerates.
#[test]
fn shield_absorbs_drops_and_recharges() {
    let mut s = Scene::new(1, 1);
    let c = p(500.0, 500.0);
    s.spawn(0, U::COMMANDER, p(100.0, 100.0));
    let g = powered_shield(&mut s, c, p(900.0, 900.0));
    let stats = shield_stats();
    assert_eq!(s.shield(g).hp, stats.restore * stats.health);

    let walkers: Vec<_> = (0..8)
        .map(|k| s.spawn(0, U::ASSAULT_WALKER, c + p(-230.0, 20.0 * k as f32 - 70.0)))
        .collect();
    s.command(
        0,
        CommandKind::Attack {
            units: walkers.clone(),
            target: Target::Structure(g),
        },
    );
    let full = S::SHIELD_GENERATOR.def().health;
    let mut last = s.shield(g).hp;
    let mut hit = false;
    for _ in 0..60 * TICK_RATE_HZ {
        s.tick();
        let sh = s.shield(g);
        if !sh.is_up() {
            break;
        }
        hit |= sh.hp < last;
        last = sh.hp;
        assert_eq!(s.structure_health(g), full, "a shot got through");
    }
    assert!(hit);
    let sh = s.shield(g);
    assert!(!sh.is_up(), "the walkers never broke the shield");
    // Phase 7 of the same tick has already counted one tick down.
    assert_eq!(sh.down, stats.recharge_ticks() - 1);
    // With the bubble down, the walkers' shots reach the generator.
    for _ in 0..3 * TICK_RATE_HZ {
        s.tick();
        if s.structure_health(g) < full {
            break;
        }
    }
    assert!(s.structure_health(g) < full, "the generator took no damage");
    s.kill(0, walkers);
    s.run_secs(3.0);
    assert!(s.structure_health(g) > 0.0 && !s.shield(g).is_up());

    // Back after the delay, at part of its pool.
    s.until_up(g);
    let back = s.shield(g).hp;
    assert!(back > 0.0 && back <= stats.restore * stats.health + stats.regen);
    s.run_secs(5.0);
    assert!(s.shield(g).hp > back + 4.0 * stats.regen);
}

/// Shots fired from inside a shield pass out through it, friendly shots
/// pass a friendly shield both ways, and a blast outside the bubble does
/// not reach what is inside.
#[test]
fn shield_lets_out_and_friendly_shots_through_and_blocks_blasts() {
    let mut s = Scene::new(2, 1);
    let c = p(500.0, 500.0);
    s.spawn(0, U::COMMANDER, p(1_900.0, 900.0));
    let g = powered_shield(&mut s, c, p(100.0, 900.0));
    // An enemy tank inside player 1's bubble, which player 1's tanks
    // outside shoot at through their own shield, and which shoots back
    // out.
    let enemy = s.spawn(0, U::MAIN_BATTLE_TANK, c + p(10.0, -20.0));
    let friends: Vec<_> = (0..3)
        .map(|k| s.spawn(1, U::MAIN_BATTLE_TANK, c + p(-150.0, 20.0 * k as f32)))
        .collect();
    s.run_secs(6.0);
    assert!(s.unit_health(enemy) < U::MAIN_BATTLE_TANK.def().health);
    let hurt = friends
        .iter()
        .filter(|&&f| s.unit_health(f) < U::MAIN_BATTLE_TANK.def().health)
        .count();
    assert!(hurt > 0, "the shots from inside did not get out");
    assert!(s.shield(g).hp > 0.0);

    // Artillery shells landing just outside the bubble's east edge hurt
    // the engineer there, but not the one just inside.
    let mut s = Scene::new(2, 1);
    s.spawn(0, U::COMMANDER, p(1_900.0, 900.0));
    let g = powered_shield(&mut s, c, p(100.0, 900.0));
    let r = shield_stats().radius;
    let outside = s.spawn(1, U::ENGINEER_T3, c + p(r + 6.0, 0.0));
    let inside = s.spawn(1, U::ENGINEER_T3, c + p(r - 10.0, 0.0));
    s.spawn(0, U::SCOUT, c + p(120.0, 60.0));
    let gun = s.spawn(0, U::HEAVY_ARTILLERY, c + p(700.0, 0.0));
    s.command(
        0,
        CommandKind::Attack {
            units: vec![gun],
            target: Target::Unit(outside),
        },
    );
    let full = U::ENGINEER_T3.def().health;
    for _ in 0..90 * TICK_RATE_HZ {
        s.tick();
        if s.unit_health(outside) < full {
            break;
        }
    }
    assert!(s.unit_health(outside) < full, "no shell landed");
    assert_eq!(s.unit_health(inside), full);
    assert!(s.shield(g).is_up());
}

/// Bombs and beams stop at the bubble as shells do, and each stopped shot
/// leaves an impact on the bubble that names it, with no blast.
#[test]
fn shield_stops_bombs_and_beams() {
    for (attacker, n) in [(U::LIGHT_BOMBER, 4), (U::GUNSHIP, 6)] {
        let mut s = Scene::new(1, 1);
        let c = p(500.0, 500.0);
        s.spawn(0, U::COMMANDER, p(100.0, 100.0));
        let g = powered_shield(&mut s, c, p(900.0, 900.0));
        let planes: Vec<_> = (0..n)
            .map(|k| s.spawn(0, attacker, p(340.0 + 15.0 * k as f32, 380.0)))
            .collect();
        s.command(
            0,
            CommandKind::Attack {
                units: planes,
                target: Target::Structure(g),
            },
        );
        let full = S::SHIELD_GENERATOR.def().health;
        let centre = {
            let st = s.sim.structures();
            st.shield_centre(st.dense_index(g).unwrap())
        };
        let radius = shield_stats().radius;
        let mut beams = 0;
        let mut hits = 0;
        let mut on_bubble = 0;
        let mut last = s.shield(g).hp;
        for _ in 0..40 * TICK_RATE_HZ {
            s.tick();
            beams += s.sim.beams().len();
            for i in s.sim.impacts().iter().filter(|i| i.shield.is_some()) {
                assert_eq!(i.shield, Some(centre));
                let d = (i.pos - centre).length();
                assert!((d - radius).abs() < 1.0, "{attacker:?} hit {d} m out");
                on_bubble += 1;
            }
            assert_eq!(s.structure_health(g), full, "{attacker:?} got through");
            let hp = s.shield(g).hp;
            hits += usize::from(hp < last);
            last = hp;
            if hits >= 4 {
                break;
            }
        }
        assert!(hits >= 4, "{attacker:?}: {hits} hits");
        assert!(
            on_bubble >= 4,
            "{attacker:?}: {on_bubble} impacts on the bubble"
        );
        if attacker == U::GUNSHIP {
            assert!(beams > 0);
        }
    }
}

/// Aircraft inside an enemy bubble cannot fire through it: their shots
/// stop on its surface. Land units under the same bubble fire freely.
#[test]
fn shield_stops_aircraft_inside_but_not_land_units() {
    let c = p(500.0, 500.0);
    let radius = shield_stats().radius;
    for (attacker, at, blocked) in [
        (U::GUNSHIP, c + p(-40.0, 0.0), true),
        (U::LIGHT_TANK, c + p(-60.0, 0.0), false),
    ] {
        let mut s = Scene::new(1, 1);
        s.spawn(0, U::COMMANDER, p(100.0, 100.0));
        let g = powered_shield(&mut s, c, p(900.0, 900.0));
        let victim = s.spawn(1, U::ENGINEER_T1, c + p(40.0, 40.0));
        let shooters: Vec<_> = (0..4)
            .map(|k| s.spawn(0, attacker, at + p(0.0, 12.0 * k as f32)))
            .collect();
        s.command(
            0,
            CommandKind::Attack {
                units: shooters,
                target: Target::Unit(victim),
            },
        );
        let full = U::ENGINEER_T1.def().health;
        let pool = s.shield(g).hp;
        let centre = {
            let st = s.sim.structures();
            st.shield_centre(st.dense_index(g).unwrap())
        };
        let mut on_bubble = 0;
        for _ in 0..20 * TICK_RATE_HZ {
            s.tick();
            for i in s.sim.impacts().iter().filter(|i| i.shield.is_some()) {
                let d = (i.pos - centre).length();
                assert!((d - radius).abs() < 1.0, "{attacker:?} hit {d} m out");
                on_bubble += 1;
            }
            if s.unit_health(victim) < full || on_bubble >= 4 {
                break;
            }
        }
        if blocked {
            assert_eq!(s.unit_health(victim), full, "{attacker:?} got through");
            assert!(on_bubble >= 4 && s.shield(g).hp < pool);
        } else {
            assert!(s.unit_health(victim) < full, "{attacker:?} never hit");
            assert_eq!(on_bubble, 0);
        }
    }
}

/// A shield costs its upkeep while built, and goes dark when the energy
/// runs out.
#[test]
fn shield_costs_upkeep_and_goes_dark_without_energy() {
    let mut s = Scene::new(1, 1);
    s.spawn(1, U::COMMANDER, p(900.0, 900.0));
    let g = s.place(1, S::SHIELD_GENERATOR, p(500.0, 500.0));
    s.tick();
    let upkeep = S::SHIELD_GENERATOR.def().energy_upkeep;
    assert!(upkeep > U::COMMANDER.def().energy_income);
    assert_eq!(s.eco(1).energy_upkeep, upkeep);
    // The commander's 20 energy/s cannot hold it: 5,000 stored lasts
    // about 38 s, and the bubble comes up after 20 s.
    s.until_up(g);
    let mut dark = None;
    for t in 0..60 * TICK_RATE_HZ {
        s.tick();
        if !s.eco(1).upkeep_paid {
            dark = Some(t);
            break;
        }
    }
    assert!(dark.is_some(), "energy never ran out: {:?}", s.eco(1));
    s.tick();
    let sh = s.shield(g);
    assert!(!sh.is_up());
    assert_eq!(sh.hp, 0.0);
    s.run_secs(30.0);
    assert!(!s.shield(g).is_up());
}

// ---- Long-range artillery ----

/// A long-range gun fires on an enemy 11.8 km away that only its radar
/// sees, and its shells land there.
#[test]
fn long_range_artillery_reaches_12_km_on_radar() {
    let range = S::ARTILLERY_T3.def().weapons[0].range;
    assert!(range >= 12_000.0);
    let mut s = Scene::new(13, 1);
    s.spawn(0, U::COMMANDER, p(300.0, 300.0));
    s.spawn(1, U::COMMANDER, p(12_800.0, 900.0));
    s.place(0, S::ENERGY_GENERATOR_T3, p(400.0, 700.0));
    let gun = s.place(0, S::ARTILLERY_T3, p(500.0, 500.0));
    s.place(0, S::RADAR_T3, p(7_000.0, 500.0));
    let target_at = p(12_300.0, 500.0);
    s.place(1, S::LAND_FACTORY_T1, target_at);
    // Out of every unit's vision, on radar only.
    s.run_secs(1.0);
    let v = s.sim.view_for(0);
    assert!(!v.sees(target_at));
    assert!(v.radar_covers(target_at));

    let mut fired = false;
    let mut landed = None;
    for _ in 0..90 * TICK_RATE_HZ {
        s.tick();
        let pr = s.sim.projectiles();
        fired |= (0..pr.len()).any(|k| pr.owners()[k] == 0);
        if let Some(i) = s.sim.impacts().iter().find(|i| i.pos.x > 11_000.0) {
            landed = Some(i.pos.xy());
            break;
        }
    }
    assert!(fired, "the gun never fired");
    let at = landed.expect("no shell landed near the target");
    assert!((at - target_at).length() < 800.0, "{at:?}");
    assert!(s.sim.structures().dense_index(gun).is_some());
}

/// Long-range artillery fires on a high arc, and picks structures before
/// units: with only the enemy commander in range it shells the commander,
/// and once an enemy structure appears it turns to the structure, though
/// the commander is nearer.
#[test]
fn long_range_artillery_lobs_shells_at_structures_first() {
    let lra = S::ARTILLERY_T3.def().weapons[0];
    let mut s = Scene::new(10, 1);
    s.spawn(0, U::COMMANDER, p(300.0, 300.0));
    let commander_at = p(3_000.0, 500.0);
    s.spawn(1, U::COMMANDER, commander_at);
    s.place(0, S::ENERGY_GENERATOR_T3, p(400.0, 700.0));
    s.place(0, S::RADAR_T3, p(4_000.0, 300.0));
    let gun_at = p(500.0, 500.0);
    s.place(0, S::ARTILLERY_T3, gun_at);

    // Runs until the gun's next shell lands, and returns where it landed
    // and the highest point of its flight. Places `then` once the shell is
    // in the air.
    let next_shell = |s: &mut Scene, mut then: Option<(S, Vec2)>| {
        let mut peak = 0.0f32;
        for _ in 0..90 * TICK_RATE_HZ {
            s.tick();
            if let Some(i) = s
                .sim
                .impacts()
                .iter()
                .find(|i| i.radius == lra.damage_radius)
            {
                return (i.pos.xy(), peak);
            }
            // The oldest shell; the next may be climbing before it lands.
            let pr = s.sim.projectiles();
            let shells = (0..pr.len()).filter(|&k| pr.owners()[k] == 0);
            let oldest = shells.max_by_key(|&k| pr.ages()[k]);
            if let Some(z) = oldest.map(|k| pr.positions()[k].z) {
                peak = peak.max(z);
                if let Some((t, at)) = then.take() {
                    s.place(1, t, at);
                }
            }
        }
        panic!("no shell landed");
    };

    let factory_at = p(8_000.0, 500.0);
    let (at, peak) = next_shell(&mut s, Some((S::LAND_FACTORY_T1, factory_at)));
    assert!((at - commander_at).length() < 150.0, "{at:?}");
    // A 45-degree shell climbs to a quarter of the distance.
    let d = (commander_at - gun_at).length();
    assert!(peak > 0.2 * d && peak < 0.3 * d, "peak {peak} over {d} m");

    // The shell fired after the factory appeared falls on the factory.
    let (at, peak) = next_shell(&mut s, None);
    assert!((at - factory_at).length() < 200.0, "{at:?}");
    let d = (factory_at - gun_at).length();
    assert!(peak > 0.2 * d && peak < 0.3 * d, "peak {peak} over {d} m");
}
