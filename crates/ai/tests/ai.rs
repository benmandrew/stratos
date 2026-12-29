//! AI players: determinism, what they see, and how they play.
//!
//! The short tests run in every build. The match tests are slow without
//! optimisation and run in release builds only: `cargo test --release -p
//! ai`. The longest are ignored even there; run them with `cargo test
//! --release -p ai -- --ignored`. A match test that this test binary has
//! passed before is skipped; see the `test-cache` crate. Balance targets,
//! such as how long matches last, are measured over many seeds by
//! `examples/balance.rs`, not asserted here.

use std::collections::BTreeSet;
use std::sync::Arc;

use ai::{AiDriver, AiPlayer, Difficulty, MapData, Snapshot, Threads};
use proptest::prelude::*;
use sim::{
    Command, CommandKind, Controller, Faction, MapSpec, Playback, Recorder, Replay, SaveInfo, Sim,
    StructureHandle, StructureKind, StructureTypeId, Target, UnitHandle, UnitTypeId, Vec2,
    WreckHandle, generate_skirmish_map,
};

/// Ticks per game minute.
const MINUTE: u32 = 600;

/// A new match on a generated map of `km` kilometres, with AI players set
/// up for the given players. The others issue only the commands a test
/// gives them.
fn new_match(
    seed: u64,
    km: u32,
    players: usize,
    ais: &[(u8, Difficulty)],
    threads: Threads,
) -> (Sim, AiDriver) {
    let (map, info) = generate_skirmish_map(seed, km * 100 + 1, players);
    let mut sim = Sim::new_match(seed, Arc::new(map), Arc::new(info), players);
    sim.set_map_spec(MapSpec::Skirmish {
        seed,
        samples: km * 100 + 1,
        players: players as u8,
    });
    let ais: Vec<AiPlayer> = ais
        .iter()
        .map(|&(player, difficulty)| AiPlayer { player, difficulty })
        .collect();
    let driver = AiDriver::new(&mut sim, &ais, threads);
    (sim, driver)
}

/// Every faction can open a match with the others, and builds only its
/// own types.
#[test]
fn every_faction_opens_a_match() {
    let ais = [0, 1, 2].map(|p| (p, Difficulty::Hard));
    let (mut sim, mut driver) = new_match(4, 10, 3, &ais, Threads::Inline);
    sim.set_factions(3, &Faction::ALL);
    play(&mut sim, &mut driver, 4 * MINUTE, |_| {});
    for p in 0..3 {
        let f = sim.faction(p);
        assert_eq!(f, Faction::ALL[usize::from(p)]);
        let s = sim.structures();
        let own: Vec<_> = (0..s.len()).filter(|&j| s.owners()[j] == p).collect();
        assert!(own.len() >= 5, "{f:?} built {} structures", own.len());
        assert!(own.iter().all(|&j| f.has_structure(s.types()[j])), "{f:?}");
        let u = sim.units();
        let own: Vec<_> = (0..u.len()).filter(|&i| u.owners()[i] == p).collect();
        assert!(own.len() >= 5, "{f:?} has {} units", own.len());
        assert!(own.iter().all(|&i| f.has_unit(u.types()[i])), "{f:?}");
    }
}

/// Runs the match until it has a result or reaches `end`. `each` runs
/// before every tick, after the AI players have issued their commands.
/// Ticks skip the state hash; callers that compare states call
/// [`Sim::state_hash`].
fn play(sim: &mut Sim, driver: &mut AiDriver, end: u32, mut each: impl FnMut(&mut Sim)) {
    while sim.current_tick() < end && sim.match_state().result().is_none() {
        driver.before_tick(sim);
        each(sim);
        sim.tick_unhashed();
    }
}

fn start(sim: &Sim, p: u8) -> Vec2 {
    sim.map_info().starts[usize::from(p)]
}

fn command(sim: &mut Sim, player: u8, seq: u32, kind: CommandKind) {
    let tick = sim.current_tick();
    sim.insert_command(Command {
        tick,
        player,
        seq,
        kind,
    })
    .expect("commands for the next tick are accepted");
}

/// A scripted human player 1: it spreads units over the map at the start,
/// then sends raiders at player 2's base and moves its commander about.
fn human(sim: &mut Sim) {
    let tick = sim.current_tick();
    let home = start(sim, 0);
    let enemy = start(sim, 1);
    let mut seq = 0;
    let mut issue = |sim: &mut Sim, kind| {
        command(sim, 0, seq, kind);
        seq += 1;
    };
    if tick == 1 {
        for k in 0..12 {
            let f = k as f32 / 12.0;
            let pos = home + (enemy - home) * f + Vec2::new(200.0 * (k % 3) as f32, 0.0);
            let unit_type = [
                UnitTypeId::LIGHT_TANK,
                UnitTypeId::MOBILE_AA,
                UnitTypeId::INTERCEPTOR,
            ][k % 3];
            issue(sim, CommandKind::DebugSpawn { pos, unit_type });
        }
    }
    if tick % 600 == 300 {
        let units: Vec<UnitHandle> = sim
            .view_for(0)
            .own_units()
            .filter(|u| !u.unit_type.is_commander())
            .map(|u| u.handle)
            .collect();
        issue(
            sim,
            CommandKind::AttackMove {
                units,
                target: enemy,
            },
        );
        let commander: Vec<UnitHandle> = sim
            .view_for(0)
            .own_units()
            .filter(|u| u.unit_type.is_commander())
            .map(|u| u.handle)
            .collect();
        let side = Vec2::new(150.0 * ((tick / 600) % 2) as f32, 150.0);
        issue(
            sim,
            CommandKind::Move {
                units: commander,
                target: home + side,
            },
        );
    }
}

/// State hashes every 50 ticks of a three-player match: a scripted human
/// and two AI players.
fn hashes(seed: u64, ticks: u32, threads: Threads) -> Vec<u64> {
    let ais = [(1, Difficulty::Normal), (2, Difficulty::Hard)];
    let (mut sim, mut driver) = new_match(seed, 10, 3, &ais, threads);
    let mut out = Vec::new();
    play(&mut sim, &mut driver, ticks, |sim| {
        human(sim);
        if sim.current_tick().is_multiple_of(50) {
            out.push(sim.state_hash());
        }
    });
    out.push(sim.state_hash());
    out
}

/// Runs `f` on a `rayon` pool of its own. The match tests run on one
/// thread unless they check thread counts: a two-player match is small,
/// nextest runs several tests at once, and on a busy machine each
/// parallel phase of a wider pool waits for its slowest worker.
fn in_pool<T: Send>(threads: usize, f: impl FnOnce() -> T + Send) -> T {
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .expect("thread pool")
        .install(f)
}

#[test]
fn difficulty_levels() {
    let values: Vec<_> = Difficulty::ALL
        .iter()
        .map(|d| (d.name(), d.income_multiplier(), d.reaction_ticks()))
        .collect();
    assert_eq!(
        values,
        [("easy", 0.8, 20), ("normal", 1.0, 10), ("hard", 1.5, 5)]
    );
    for d in Difficulty::ALL {
        assert_eq!(Difficulty::parse(d.name()), Some(d));
        assert_eq!(Difficulty::from_level(d.level()), Some(d));
    }
    assert_eq!(Difficulty::from_level(3), None);
    assert_eq!(Difficulty::parse("impossible"), None);
}

/// The income multiplier is set at setup, applies to income and is part
/// of the state hash.
#[test]
fn income_multiplier_is_set_and_hashed() {
    let (sim, _) = new_match(3, 10, 2, &[(1, Difficulty::Hard)], Threads::Inline);
    assert_eq!(sim.economy().income_multiplier(0), 1.0);
    assert_eq!(sim.economy().income_multiplier(1), 1.5);
    let (easy, _) = new_match(3, 10, 2, &[(1, Difficulty::Easy)], Threads::Inline);
    assert_ne!(sim.state_hash(), easy.state_hash());
}

/// Two minutes of play: the same seed and human commands give the same
/// hashes on repeated runs, inline or on worker threads, and with one or
/// many simulation threads.
#[test]
fn short_matches_are_deterministic() {
    let ticks = 2 * MINUTE;
    let a = hashes(11, ticks, Threads::Inline);
    assert_eq!(a, hashes(11, ticks, Threads::Inline));
    assert_eq!(a, hashes(11, ticks, Threads::Workers(3)));
    assert_eq!(a, in_pool(1, || hashes(11, ticks, Threads::Workers(1))));
    assert_ne!(a, hashes(12, ticks, Threads::Inline));
}

/// Twelve minutes, through the first fights: repeated runs, worker
/// threads and simulation thread counts all agree.
#[test]
#[cfg_attr(debug_assertions, ignore = "needs a release build")]
fn matches_are_deterministic() {
    test_cache::once("matches_are_deterministic", || {
        let ticks = 12 * MINUTE;
        let a = hashes(21, ticks, Threads::Workers(2));
        assert_eq!(a, hashes(21, ticks, Threads::Workers(2)));
        assert_eq!(a, hashes(21, ticks, Threads::Inline));
        assert_eq!(a, in_pool(1, || hashes(21, ticks, Threads::Workers(4))));
        assert_eq!(a, in_pool(8, || hashes(21, ticks, Threads::Inline)));
        String::new()
    });
}

/// A match saved mid-game, with the AI driver flushed first, and loaded
/// with a new driver goes on exactly as the match that was never saved;
/// so does the flushed original. The driver keeps nothing else between
/// ticks: the decision function is stateless.
#[test]
#[cfg_attr(debug_assertions, ignore = "needs a release build")]
fn saved_ai_matches_continue_identically() {
    test_cache::once("saved_ai_matches_continue_identically", || {
        let ais = [(1, Difficulty::Normal), (2, Difficulty::Hard)];
        let players: Vec<AiPlayer> = ais
            .iter()
            .map(|&(player, difficulty)| AiPlayer { player, difficulty })
            .collect();
        let save_at = 3 * MINUTE + 7;
        let end = 5 * MINUTE;
        let step = |sim: &mut Sim, driver: &mut AiDriver| {
            driver.before_tick(sim);
            human(sim);
            sim.tick()
        };
        let (mut a, mut da) = new_match(31, 10, 3, &ais, Threads::Workers(2));
        let mut hashes = Vec::new();
        while a.current_tick() < end {
            hashes.push(step(&mut a, &mut da));
        }
        let (mut b, mut db) = new_match(31, 10, 3, &ais, Threads::Workers(2));
        while b.current_tick() < save_at {
            step(&mut b, &mut db);
        }
        assert!(db.has_pending(), "a think is under way at the save");
        db.flush(&mut b);
        assert!(!db.has_pending());
        let info = SaveInfo {
            label: "test".into(),
            controllers: vec![
                Controller::Human,
                Controller::Ai { level: 1 },
                Controller::Ai { level: 2 },
            ],
            client: Vec::new(),
        };
        let bytes = b.save(&info);
        let (mut c, back) = Sim::load(&bytes, None).unwrap();
        assert_eq!(back, info);
        let mut dc = AiDriver::new(&mut c, &players, Threads::Inline);
        for t in save_at..end {
            assert_eq!(
                step(&mut b, &mut db),
                hashes[t as usize],
                "flushed, tick {t}"
            );
            assert_eq!(
                step(&mut c, &mut dc),
                hashes[t as usize],
                "loaded, tick {t}"
            );
        }
        String::new()
    });
}

/// A recorded AI match plays back from its replay alone, with no AI
/// running, and matches its hash trail; so does a replay recorded from a
/// loaded save.
#[test]
#[cfg_attr(debug_assertions, ignore = "needs a release build")]
fn ai_match_replays_reproduce_the_trail() {
    test_cache::once("ai_match_replays_reproduce_the_trail", || {
        let ais = [(1, Difficulty::Normal), (2, Difficulty::Easy)];
        let (mut sim, mut driver) = new_match(41, 10, 3, &ais, Threads::Workers(2));
        let mut rec = Recorder::new(&sim, &SaveInfo::default());
        while sim.current_tick() < 3 * MINUTE {
            driver.before_tick(&mut sim);
            human(&mut sim);
            let h = sim.tick();
            rec.record(&sim, h);
        }
        let replay = Replay::from_bytes(&rec.replay(&sim).to_bytes()).unwrap();
        assert!(replay.commands.iter().any(|c| c.player == 2));
        let check = Playback::new(replay).unwrap().run_to_end();
        assert!(check.ok(), "{check:?}");
        assert_eq!(check.final_hash, sim.state_hash());

        // Save, load, and record on from there.
        driver.flush(&mut sim);
        let (mut sim, _) = Sim::load(&sim.save(&SaveInfo::default()), None).unwrap();
        let players: Vec<AiPlayer> = ais
            .iter()
            .map(|&(player, difficulty)| AiPlayer { player, difficulty })
            .collect();
        let mut driver = AiDriver::new(&mut sim, &players, Threads::Inline);
        let mut rec = Recorder::new(&sim, &SaveInfo::default());
        while sim.current_tick() < 4 * MINUTE {
            driver.before_tick(&mut sim);
            human(&mut sim);
            let h = sim.tick();
            rec.record(&sim, h);
        }
        let check = Playback::new(rec.replay(&sim)).unwrap().run_to_end();
        assert!(check.ok(), "{check:?}");
        String::new()
    });
}

/// Checks that a snapshot holds exactly what the player's view shows and
/// nothing about enemies out of its intel.
fn check_snapshot(sim: &Sim, me: u8, snap: &Snapshot) -> Result<(), String> {
    let view = sim.view_for(me);
    let ids = |v: &mut dyn Iterator<Item = u64>| -> Vec<u64> {
        let mut v: Vec<u64> = v.collect();
        v.sort_unstable();
        v
    };
    if snap.player != me || snap.tick != sim.current_tick() {
        return Err("wrong player or tick".into());
    }
    // Own state is the player's own.
    if snap.units.iter().any(|u| u.info.owner != me)
        || snap.structures.iter().any(|s| s.info.owner != me)
        || snap.groups.iter().any(|g| g.owner != me)
        || snap
            .pending
            .iter()
            .any(|c| c.player != me || c.tick < snap.tick)
    {
        return Err("another player's units, structures, groups or commands".into());
    }
    if ids(&mut snap.units.iter().map(|u| u.info.id.0))
        != ids(&mut view.own_units().map(|u| u.id.0))
    {
        return Err("own units differ from the view".into());
    }
    // Enemies: exactly those in vision.
    let truth = sim.units();
    let visible: BTreeSet<u64> = (0..truth.len())
        .filter(|&i| truth.owners()[i] != me && view.sees(truth.positions()[i].xy()))
        .map(|i| truth.ids()[i].0)
        .collect();
    let seen: BTreeSet<u64> = snap.enemy_units.iter().map(|u| u.id.0).collect();
    if seen != visible {
        return Err(format!(
            "enemy units {} seen, {} in vision",
            seen.len(),
            visible.len()
        ));
    }
    if snap.enemy_units != {
        let mut v: Vec<_> = view.enemy_units().collect();
        v.sort_unstable_by_key(|u| u.id);
        v
    } {
        return Err("enemy units differ from the view".into());
    }
    let hidden = (0..truth.len())
        .filter(|&i| {
            let at = truth.positions()[i].xy();
            truth.owners()[i] != me && !view.sees(at) && view.radar_covers(at)
        })
        .count();
    if snap.blips.len() != hidden
        || snap
            .blips
            .iter()
            .any(|b| view.sees(b.pos) || !view.radar_covers(b.pos))
    {
        return Err(format!(
            "{} blips for {hidden} enemies on radar",
            snap.blips.len()
        ));
    }
    if snap
        .enemy_structures
        .iter()
        .any(|s| s.owner == me || !view.sees(s.footprint.centre()))
    {
        return Err("an enemy structure out of vision".into());
    }
    if snap.ghosts.iter().any(|g| g.owner == me)
        || snap.wrecks.iter().any(|w| !view.sees(w.pos.xy()))
    {
        return Err("an own ghost or a wreck out of vision".into());
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4))]

    /// Enemy units spread at random over the map, some moving: every
    /// snapshot an AI player is given holds the enemies in its vision and
    /// on its radar, and no others. The AI's decision function takes only
    /// a snapshot, never the simulation, so it can read nothing else.
    #[test]
    fn snapshots_hold_only_what_intel_shows(
        seed in 0u64..1_000,
        spawns in prop::collection::vec((0.05f32..0.95, 0.05f32..0.95, 0u8..23), 4..20),
    ) {
        let (mut sim, mut driver) = new_match(seed, 10, 2, &[(1, Difficulty::Normal)], Threads::Inline);
        let map = Arc::new(MapData::from_view(&sim.view_for(1)));
        let extent = sim.heightmap().extent();
        let end = if cfg!(debug_assertions) { 300 } else { 1_500 };
        let mut failure = None;
        let (mut seen, mut hidden) = (0, 0);
        play(&mut sim, &mut driver, end, |sim| {
            let tick = sim.current_tick();
            if tick == 1 {
                // One enemy in sight of the AI's base and one far out of it,
                // then the random ones.
                let near = start(sim, 1) + Vec2::new(150.0, 0.0);
                let far = start(sim, 0);
                let fixed = [(near, UnitTypeId::LIGHT_TANK), (far, UnitTypeId::LIGHT_TANK)];
                let random = spawns
                    .iter()
                    .map(|&(x, y, t)| (Vec2::new(x * extent.x, y * extent.y), UnitTypeId(t)));
                for (k, (pos, unit_type)) in fixed.into_iter().chain(random).enumerate() {
                    command(sim, 0, k as u32, CommandKind::DebugSpawn { pos, unit_type });
                }
            }
            if tick % 100 == 50 {
                let units: Vec<UnitHandle> = sim.view_for(0).own_units().map(|u| u.handle).collect();
                let target = start(sim, 1);
                command(sim, 0, 0, CommandKind::Move { units, target });
            }
            if tick.is_multiple_of(25) && failure.is_none() {
                let snap = Snapshot::capture(&sim.view_for(1), Arc::clone(&map));
                failure = check_snapshot(sim, 1, &snap).err().map(|e| format!("tick {tick}: {e}"));
                seen += snap.enemy_units.len();
                hidden += sim.units().owners().iter().filter(|&&o| o == 0).count()
                    - snap.enemy_units.len();
            }
        });
        prop_assert!(failure.is_none(), "{}", failure.unwrap_or_default());
        prop_assert!(seen > 0 && hidden > 0, "{seen} enemies seen, {hidden} hidden");
    }
}

/// Random human commands, many of them bad, against an AI player on a
/// small map: the invariants hold after every tick.
fn human_kind(extent: Vec2) -> impl Strategy<Value = CommandKind> {
    let point =
        (-0.1f32..1.1, -0.1f32..1.1).prop_map(move |(x, y)| Vec2::new(x * extent.x, y * extent.y));
    let units = prop::collection::vec(
        (0u32..60, 0u32..3).prop_map(|(index, generation)| UnitHandle { index, generation }),
        0..8,
    );
    let structure =
        (0u32..60, 0u32..3).prop_map(|(index, generation)| StructureHandle { index, generation });
    prop_oneof![
        3 => (point.clone(), 0u8..25).prop_map(|(pos, t)| CommandKind::DebugSpawn { pos, unit_type: UnitTypeId(t) }),
        2 => (units.clone(), point.clone()).prop_map(|(units, target)| CommandKind::Move { units, target }),
        2 => (units.clone(), point.clone()).prop_map(|(units, target)| CommandKind::AttackMove { units, target }),
        1 => (units.clone(), (0u32..60, 0u32..3)).prop_map(|(units, (index, generation))| CommandKind::Attack {
            units,
            target: Target::Unit(UnitHandle { index, generation }),
        }),
        1 => (units.clone(), structure.clone()).prop_map(|(units, s)| CommandKind::Attack {
            units,
            target: Target::Structure(s),
        }),
        1 => (units.clone(), point.clone(), 0u8..26).prop_map(|(units, pos, t)| CommandKind::Build {
            units,
            structure_type: StructureTypeId(t),
            pos,
            queue: false,
        }),
        1 => (units.clone(), (0u32..40, 0u32..3)).prop_map(|(units, (index, generation))| CommandKind::Reclaim {
            units,
            wreck: WreckHandle { index, generation },
            queue: false,
        }),
        1 => units.clone().prop_map(|units| CommandKind::DebugKill { units }),
        1 => (point, 10.0f32..40.0).prop_map(|(pos, s)| CommandKind::DebugPlaceStructure { pos, size: Vec2::new(s, s) }),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(if cfg!(debug_assertions) { 2 } else { 12 }))]

    #[test]
    fn invariants_hold_with_ai_players(
        seed in 0u64..1_000,
        cmds in prop::collection::vec((0u32..400, human_kind(Vec2::new(4_000.0, 4_000.0))), 0..120),
    ) {
        let ais = [(1, Difficulty::Hard), (2, Difficulty::Easy)];
        let (mut sim, mut driver) = new_match(seed, 4, 3, &ais, Threads::Workers(2));
        let mut cmds = cmds;
        cmds.sort_by_key(|c| c.0);
        let mut next = 0;
        let mut failure = None;
        play(&mut sim, &mut driver, 400, |sim| {
            let tick = sim.current_tick();
            let mut seq = 0;
            while next < cmds.len() && cmds[next].0 <= tick {
                command(sim, 0, seq, cmds[next].1.clone());
                seq += 1;
                next += 1;
            }
        });
        // `play` checks nothing itself; replay with checks every tick.
        let (mut again, mut driver) = new_match(seed, 4, 3, &ais, Threads::Inline);
        next = 0;
        while again.current_tick() < 400 && again.match_state().result().is_none() {
            driver.before_tick(&mut again);
            let tick = again.current_tick();
            let mut seq = 0;
            while next < cmds.len() && cmds[next].0 <= tick {
                command(&mut again, 0, seq, cmds[next].1.clone());
                seq += 1;
                next += 1;
            }
            again.tick();
            if let Err(e) = again.check_invariants() {
                failure = Some(format!("tick {tick}: {e}"));
                break;
            }
        }
        prop_assert!(failure.is_none(), "{}", failure.unwrap_or_default());
        prop_assert_eq!(sim.state_hash(), again.state_hash());
    }
}

/// Counts a player's finished factories of the top tier, shields and
/// long-range guns.
fn strategic(sim: &Sim, p: u8) -> (u8, usize, usize) {
    let st = sim.structures();
    let (mut tier, mut shields, mut guns) = (0, 0, 0);
    for j in 0..st.len() {
        if st.owners()[j] != p || !st.is_complete(j) {
            continue;
        }
        let d = st.types()[j].def();
        match d.kind {
            kind if kind.is_factory() => tier = tier.max(d.tier),
            StructureKind::Shield => shields += 1,
            StructureKind::Artillery => guns += 1,
            _ => {}
        }
    }
    (tier, shields, guns)
}

/// A normal AI player beats a player who does nothing.
#[test]
#[cfg_attr(debug_assertions, ignore = "needs a release build")]
fn normal_ai_beats_a_passive_player() {
    test_cache::once("normal_ai_beats_a_passive_player", || {
        let (mut sim, mut driver) =
            new_match(1, 10, 2, &[(0, Difficulty::Normal)], Threads::Workers(1));
        in_pool(1, || play(&mut sim, &mut driver, 40 * MINUTE, |_| {}));
        let result = sim.match_state().result().expect("the match ends");
        assert_eq!(result.winner, Some(0));
        won_at(result.tick)
    });
}

fn won_at(tick: u32) -> String {
    let line = format!(
        "won at tick {tick} ({:.1} min)\n",
        tick as f32 / MINUTE as f32
    );
    print!("{line}");
    line
}

/// Hard against easy on a 10 km map: the hard player wins, and the match
/// ends in a bounded time.
#[test]
#[cfg_attr(debug_assertions, ignore = "needs a release build")]
fn hard_beats_easy() {
    test_cache::once("hard_beats_easy", || {
        let ais = [(0, Difficulty::Hard), (1, Difficulty::Easy)];
        let (mut sim, mut driver) = new_match(1, 10, 2, &ais, Threads::Workers(2));
        in_pool(1, || play(&mut sim, &mut driver, 60 * MINUTE, |_| {}));
        let result = sim.match_state().result().expect("the match ends");
        assert_eq!(result.winner, Some(0));
        won_at(result.tick)
    });
}

/// Hard against easy on four seeds, sides swapped on odd seeds: hard wins
/// at least three. Each match runs on one thread of its own, and stops
/// once it stalls.
#[test]
#[ignore = "slow: cargo test --release -p ai -- --ignored"]
fn hard_beats_easy_on_most_seeds() {
    use ai::balance::{MatchSpec, Stop, play_out};
    let wins: usize = std::thread::scope(|scope| {
        let runs: Vec<_> = (1..=4u64)
            .map(|seed| {
                scope.spawn(move || {
                    let hard = (seed % 2) as u8;
                    let mut ais = [
                        AiPlayer {
                            player: hard,
                            difficulty: Difficulty::Hard,
                        },
                        AiPlayer {
                            player: 1 - hard,
                            difficulty: Difficulty::Easy,
                        },
                    ];
                    ais.sort_by_key(|a| a.player);
                    let spec = MatchSpec {
                        seed,
                        km: 10,
                        ais: ais.to_vec(),
                        factions: Vec::new(),
                        minutes: 90,
                        stop_stalls: true,
                        forecast: false,
                    };
                    let stop = in_pool(1, || play_out(&spec)).stop;
                    println!("seed {seed}: hard is player {}, {stop:?}", hard + 1);
                    usize::from(matches!(stop, Stop::Result { winner: Some(w), .. } if w == hard))
                })
            })
            .collect();
        runs.into_iter().map(|r| r.join().expect("run")).sum()
    });
    assert!(wins >= 3, "hard won {wins} of 4");
}

/// One match of normal against normal on seed 1, checked several ways and
/// stopped once every check holds:
///
/// - Both players reach T3 and finish a shield and a long-range gun
///   within 40 minutes. Since the M12 balance change the first guns
///   finish at 30 to 38 minutes.
/// - Over the first twenty minutes, each player's engineers, the
///   commander left out, are without a job at most a tenth of the time.
/// - Both players build transports, carry combat units with them and set
///   them down again; an engineer is carried too.
/// - A save taken from 30 minutes while units are carried, loaded and run
///   on with the AI inline or on worker threads and with one or many
///   simulation threads, goes on exactly as the original.
#[test]
#[cfg_attr(debug_assertions, ignore = "needs a release build")]
fn normal_ai_builds_up_and_carries_units() {
    test_cache::once("normal_ai_builds_up_and_carries_units", || {
        in_pool(1, builds_up_and_carries_units)
    });
}

fn builds_up_and_carries_units() -> String {
    use std::collections::BTreeMap;
    use std::fmt::Write as _;
    let ais = [(0, Difficulty::Normal), (1, Difficulty::Normal)];
    let players: Vec<AiPlayer> = ais
        .iter()
        .map(|&(player, difficulty)| AiPlayer { player, difficulty })
        .collect();
    let (mut sim, mut driver) = new_match(1, 10, 2, &ais, Threads::Workers(2));
    // The tick each player first held T3, a shield and a gun.
    let mut strategic_at: [Option<u32>; 2] = [None; 2];
    // Engineers and those without a job, summed every 10th tick.
    let mut engineers = [(0u64, 0u64); 2];
    // Per player: transports seen, units carried with their types, and
    // carried units seen on the map again.
    let mut transports = [BTreeSet::new(), BTreeSet::new()];
    let mut carried: [BTreeMap<sim::EntityId, UnitTypeId>; 2] = Default::default();
    let mut set_down = [BTreeSet::new(), BTreeSet::new()];
    let mut save: Option<(u32, Vec<u8>)> = None;
    let mut trail = Vec::new();
    let trail_len = 3 * MINUTE as usize;
    let carrying_done = |transports: &[BTreeSet<_>; 2],
                         carried: &[BTreeMap<_, UnitTypeId>; 2],
                         set_down: &[BTreeSet<_>; 2]| {
        (0..2).all(|p| {
            let engineers = carried[p]
                .values()
                .filter(|t| t.def().is_engineer())
                .count();
            transports[p].len() >= 2 && carried[p].len() - engineers >= 8 && set_down[p].len() >= 8
        }) && carried
            .iter()
            .any(|c| c.values().any(|t| t.def().is_engineer()))
    };
    let end = 45 * MINUTE;
    while sim.current_tick() < end && sim.match_state().result().is_none() {
        let tick = sim.current_tick();
        if tick >= 20 * MINUTE
            && strategic_at.iter().all(Option::is_some)
            && trail.len() >= trail_len
            && carrying_done(&transports, &carried, &set_down)
        {
            break;
        }
        // The first tick from 30 minutes with units in the air.
        if save.is_none() && tick >= 30 * MINUTE && sim.transports().passengers() > 0 {
            driver.flush(&mut sim);
            save = Some((tick, sim.save(&SaveInfo::default())));
        }
        driver.before_tick(&mut sim);
        if save.is_some() && trail.len() < trail_len {
            trail.push(sim.tick());
        } else {
            sim.tick_unhashed();
        }
        let tick = sim.current_tick();
        let u = sim.units();
        for i in 0..u.len() {
            let p = usize::from(u.owners()[i]);
            if u.types()[i] == UnitTypeId::TRANSPORT {
                transports[p].insert(u.ids()[i]);
            }
            if carried[p].contains_key(&u.ids()[i]) {
                set_down[p].insert(u.ids()[i]);
            }
        }
        for t in sim.transports().as_slice() {
            for c in &t.cargo {
                carried[usize::from(t.owner)].insert(c.id, c.unit_type);
            }
        }
        if tick <= 20 * MINUTE && tick.is_multiple_of(10) {
            for i in 0..u.len() {
                let t = u.types()[i];
                if t.def().is_engineer() && !t.is_commander() {
                    let c = &mut engineers[usize::from(u.owners()[i])];
                    c.0 += 1;
                    c.1 += u64::from(u.work()[i].is_idle());
                }
            }
        }
        if tick.is_multiple_of(50) {
            for (p, at) in strategic_at.iter_mut().enumerate() {
                let (tier, shields, guns) = strategic(&sim, p as u8);
                if at.is_none() && tier == 3 && shields >= 1 && guns >= 1 {
                    *at = Some(tick);
                }
            }
        }
    }
    let mut summary = format!(
        "stopped at {:.1} min\n",
        sim.current_tick() as f32 / MINUTE as f32
    );
    for p in 0..2 {
        let at = strategic_at[p].map_or("never".into(), |t| {
            format!("at {:.1} min", t as f32 / MINUTE as f32)
        });
        let (all, jobless) = engineers[p];
        let share = jobless as f64 / all as f64;
        let n_eng = carried[p]
            .values()
            .filter(|t| t.def().is_engineer())
            .count();
        let combat = carried[p].len() - n_eng;
        writeln!(
            summary,
            "player {p}: T3, shield and gun {at}; engineers without a job {:.1}% of the \
             first 20 min; {} transports carried {combat} combat units and {n_eng} \
             engineers, and set {} down",
            100.0 * share,
            transports[p].len(),
            set_down[p].len()
        )
        .unwrap();
    }
    print!("{summary}");
    for p in 0..2 {
        assert!(
            strategic_at[p].is_some_and(|t| t <= 40 * MINUTE),
            "player {p}: T3, shield and gun at tick {:?}",
            strategic_at[p]
        );
        let share = engineers[p].1 as f64 / engineers[p].0 as f64;
        assert!(
            share <= 0.1,
            "player {p}: engineers jobless {:.1}%",
            100.0 * share
        );
    }
    assert!(
        carrying_done(&transports, &carried, &set_down),
        "transports carried too little"
    );

    let (save_at, bytes) = save.expect("units are carried after 30 minutes");
    let ticks = trail.len();
    let run = |threads: Threads, sim_threads: usize| {
        in_pool(sim_threads, || {
            let (mut sim, _) = Sim::load(&bytes, None).unwrap();
            assert_eq!(sim.current_tick(), save_at);
            assert!(sim.transports().passengers() > 0);
            let mut driver = AiDriver::new(&mut sim, &players, threads);
            (0..ticks)
                .map(|_| {
                    driver.before_tick(&mut sim);
                    sim.tick()
                })
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(run(Threads::Inline, 1), trail);
    assert_eq!(run(Threads::Workers(3), 8), trail);
    summary
}

/// Units can walk out of a built-up Lattice base. In a match of Lattice
/// against itself, at 30, 35 and 40 minutes, every place where a finished
/// works puts new units down, and every side of a finished rail hub, where
/// trains set theirs down, is joined to the enemy's start for units of
/// clearance 2, the most that a works builds. Without lanes between the
/// structures, exits of both kinds are shut from 35 minutes on this seed.
#[test]
#[cfg_attr(debug_assertions, ignore = "needs a release build")]
fn lattice_units_can_leave_their_base() {
    units_can_leave(
        "lattice_units_can_leave_their_base",
        Faction::Lattice,
        2,
        100,
    );
}

/// The same for Bastion, whose land factories were shut at 30 minutes on
/// this seed without lanes.
#[test]
#[cfg_attr(debug_assertions, ignore = "needs a release build")]
fn bastion_units_can_leave_their_base() {
    units_can_leave(
        "bastion_units_can_leave_their_base",
        Faction::Bastion,
        1,
        20,
    );
}

fn units_can_leave(name: &str, faction: Faction, seed: u64, built_up: usize) {
    test_cache::once(name, || {
        in_pool(1, || {
            let ais = [(0, Difficulty::Normal), (1, Difficulty::Normal)];
            let (mut sim, mut driver) = new_match(seed, 10, 2, &ais, Threads::Inline);
            sim.set_factions(2, &[faction]);
            let mut most = 0;
            for minute in [30, 35, 40] {
                play(&mut sim, &mut driver, minute * MINUTE, |_| {});
                let (exits, shut) = shut_in(&sim);
                assert!(shut.is_empty(), "shut at {minute} minutes: {shut:?}");
                most = most.max(exits);
            }
            assert!(most >= built_up, "only {most} exits, not a built-up base");
            format!("{most} exits open")
        })
    });
}

/// How many exits of finished land factories and rail hubs there are, and
/// those that a unit of clearance 2 cannot leave for the other start.
fn shut_in(sim: &Sim) -> (usize, Vec<(u8, StructureKind, Vec2)>) {
    const CLASS: u8 = 2;
    let nav = sim.nav();
    let part = |p: Vec2| {
        let cell = nav.nearest_passable(nav.cell_at(p), CLASS, 3)?;
        nav.component(cell, CLASS)
    };
    let s = sim.structures();
    let (mut exits, mut shut) = (0, Vec::new());
    for j in 0..s.len() {
        let kind = s.types()[j].def().kind;
        if !matches!(kind, StructureKind::LandFactory | StructureKind::RailHub) || !s.is_complete(j)
        {
            continue;
        }
        let (lo, hi) = s.footprints()[j].bounds();
        let (mid, size) = ((lo + hi) * 0.5, hi - lo);
        let places: Vec<Vec2> = if kind == StructureKind::LandFactory {
            // Where the simulation puts new units down.
            (-2..=2)
                .map(|k| Vec2::new(mid.x + k as f32 * 0.2 * size.x, lo.y - 10.0))
                .collect()
        } else {
            [(0.0, -1.0), (0.0, 1.0), (1.0, 0.0), (-1.0, 0.0)]
                .map(|(x, y)| mid + Vec2::new(x, y) * (0.5 * size.x + 15.0))
                .to_vec()
        };
        let other = part(start(sim, 1 - s.owners()[j]));
        for p in places {
            exits += 1;
            if part(p).is_none() || part(p) != other {
                shut.push((s.owners()[j], kind, p));
            }
        }
    }
    (exits, shut)
}
