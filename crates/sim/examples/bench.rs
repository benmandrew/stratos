//! Tick-time benchmark at the target scale: 16,000 roster units on a 40 km
//! test map with ridges and structures, in two forces of 8,000 that meet
//! and fight. Each force is a mix of T1, T2 and T3 land units with one in
//! eight an aircraft, spread over a 3 km front. The forces start 500 m
//! apart and attack-move through each other towards the far side; every
//! 5 seconds, groups that have stopped attack-move again at the enemy's
//! centre.
//!
//! With `--economy`, the map is a skirmish map with 8 starts and the
//! economy runs on top of the fight: each of players 0 to 7 has a base of
//! about 150 finished structures (extractors on its deposits, generators,
//! storage, land and air factories with repeating queues, and turrets)
//! and 20 engineers that keep building, assisting and reclaiming. Every
//! 10 seconds each player destroys some of its idle produced units near
//! its base, so there are wrecks to reclaim. Players 0 and 1 also field
//! the two forces.
//!
//! With `--replay`, the run is recorded, then played back with the
//! snapshots kept for seeking back; the bench reports their memory per
//! game-minute and the time of the slowest seeks back.
//!
//! With `--fuse`, the run is another one: Brood players with at most 2,000
//! raiders each, 9,600 in all unless a number says otherwise, eat the
//! wrecks they stand among, then get one order each to fuse everything in
//! the same tick. The bench reports the slowest ticks of both.
//!
//! Run with `cargo run --release -p sim --example bench`. Pass a number to
//! change the tick count, and `--economy` for the economy scenario.

#![forbid(unsafe_code)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use sim::rng::{rand_f32, rand_u64, unit_f32};
use sim::{
    Command, CommandKind, Heightmap, MapInfo, PhaseTimings, Sim, StructureTypeId as S, UnitHandle,
    UnitTypeId, Vec2, generate_skirmish_map,
};

const SEED: u64 = 0x5EED;
const PLAYERS: u8 = 2;
const UNITS_PER_PLAYER: u32 = 8_000;
/// 40 km at 10 m spacing.
const MAP_SAMPLES: u32 = 4_001;
const TICKS: u32 = 1_200;
/// Idle groups are sent on again every this many ticks.
const REISSUE_PERIOD: u32 = 50;
const GROUP_SIZE: usize = 25;
/// Land overlap is sampled every this many ticks, from the tick after
/// the spawned forces have spread out.
const OVERLAP_PERIOD: u32 = 50;
const OVERLAP_FROM: u32 = 100;
/// Width of each force's front, and the gap between the forces, in metres.
const FRONT_M: f32 = 3_000.0;
const DEPTH_M: f32 = 600.0;
const GAP_M: f32 = 500.0;
/// Structures per player, in a line behind its force.
const STRUCTURES_PER_PLAYER: u32 = 48;

/// The mix of each force, by spawn group: mostly line units, with
/// artillery, missiles, anti-air, snipers and aircraft.
const MIX: [UnitTypeId; 16] = [
    UnitTypeId::LIGHT_TANK,
    UnitTypeId::LIGHT_TANK,
    UnitTypeId::LIGHT_TANK,
    UnitTypeId::MAIN_BATTLE_TANK,
    UnitTypeId::MAIN_BATTLE_TANK,
    UnitTypeId::SCOUT,
    UnitTypeId::LIGHT_ARTILLERY,
    UnitTypeId::MOBILE_AA,
    UnitTypeId::MISSILE_LAUNCHER,
    UnitTypeId::MOBILE_FLAK,
    UnitTypeId::ASSAULT_WALKER,
    UnitTypeId::HEAVY_ARTILLERY,
    UnitTypeId::SNIPER,
    UnitTypeId::INTERCEPTOR,
    UnitTypeId::GUNSHIP,
    UnitTypeId::LIGHT_BOMBER,
];

/// Economy scenario: players with bases, engineers per player, and the
/// grid of base structures.
const ECONOMY_PLAYERS: u8 = 8;
const ENGINEERS_PER_PLAYER: u32 = 20;
const BASE_GRID: i32 = 13;
const BASE_SPACING_M: f32 = 70.0;
/// Seed of the per-player command sequence, past the force's commands.
const ECONOMY_SEQ: u32 = 100_000;

/// Base structure types, cycled over the grid.
const BASE_MIX: [S; 16] = [
    S::ENERGY_GENERATOR_T1,
    S::ENERGY_GENERATOR_T2,
    S::POINT_DEFENCE_T1,
    S::ANTI_AIR_T1,
    S::LAND_FACTORY_T1,
    S::MASS_STORAGE,
    S::ENERGY_STORAGE,
    S::POINT_DEFENCE_T2,
    S::RADAR_T1,
    S::ANTI_AIR_T2,
    S::LAND_FACTORY_T2,
    S::ENERGY_GENERATOR_T3,
    S::POINT_DEFENCE_T1,
    S::AIR_FACTORY_T1,
    S::RADAR_T2,
    S::LAND_FACTORY_T3,
];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let economy = args.iter().any(|a| a == "--economy");
    let record = args.iter().any(|a| a == "--replay");
    let ticks: u32 = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .map_or(TICKS, |s| s.parse().expect("tick count"));
    if args.iter().any(|a| a == "--fuse") {
        let given = args.iter().any(|a| !a.starts_with("--"));
        return fuse(if given { ticks } else { 9_600 });
    }
    let t = Instant::now();
    let (map, info) = if economy {
        let (m, i) = generate_skirmish_map(SEED, MAP_SAMPLES, usize::from(ECONOMY_PLAYERS));
        (m, i)
    } else {
        let m = Heightmap::generate_test_map(SEED, MAP_SAMPLES, MAP_SAMPLES);
        (m, MapInfo::default())
    };
    let map = Arc::new(map);
    let info = Arc::new(info);
    let map_time = t.elapsed();
    let extent = map.extent();
    let centre = extent * 0.5;
    let t = Instant::now();
    let mut sim = Sim::with_map(SEED, map, info.clone());
    let nav_time = t.elapsed();
    sim.set_map_spec(if economy {
        sim::MapSpec::Skirmish {
            seed: SEED,
            samples: MAP_SAMPLES,
            players: ECONOMY_PLAYERS,
        }
    } else {
        sim::MapSpec::TestMap {
            seed: SEED,
            cols: MAP_SAMPLES,
            rows: MAP_SAMPLES,
        }
    });
    if economy {
        place_bases(&mut sim, &info);
    }

    // Force centres either side of the map centre, facing each other
    // along x.
    let sides = [
        centre - Vec2::new(GAP_M * 0.5 + DEPTH_M * 0.5, 0.0),
        centre + Vec2::new(GAP_M * 0.5 + DEPTH_M * 0.5, 0.0),
    ];
    for (p, &side) in (0..PLAYERS).zip(&sides) {
        for i in 0..UNITS_PER_PLAYER {
            let e = u64::from(p) << 32 | u64::from(i);
            let off = Vec2::new(
                (rand_f32(SEED, 0, e, 1) - 0.5) * DEPTH_M,
                (rand_f32(SEED, 0, e, 2) - 0.5) * FRONT_M,
            );
            let unit_type = MIX[(i as usize / GROUP_SIZE) % MIX.len()];
            sim.insert_command(Command {
                tick: 0,
                player: p,
                seq: i,
                kind: CommandKind::DebugSpawn {
                    pos: side + off,
                    unit_type,
                },
            })
            .unwrap();
        }
        let back = if p == 0 { -1.0 } else { 1.0 };
        for k in 0..STRUCTURES_PER_PLAYER {
            let y = (k as f32 / STRUCTURES_PER_PLAYER as f32 - 0.5) * FRONT_M;
            let pos = side + Vec2::new(back * (DEPTH_M * 0.5 + 200.0), y);
            sim.insert_command(Command {
                tick: 0,
                player: p,
                seq: UNITS_PER_PLAYER + k,
                kind: CommandKind::DebugPlaceStructure {
                    pos,
                    size: Vec2::new(40.0, 30.0),
                },
            })
            .unwrap();
        }
    }

    let mut recorder = record.then(|| sim::Recorder::new(&sim, &sim::SaveInfo::default()));
    let mut times = Vec::with_capacity(ticks as usize);
    let mut phases: Vec<PhaseTimings> = Vec::with_capacity(ticks as usize);
    let mut hash = 0;
    let mut orders = 0u32;
    let mut peak_projectiles = 0;
    let mut peak_at = 0;
    // Land overlap, sampled outside the timed ticks.
    let (mut overlap_mean, mut overlap_max, mut samples) = (0.0f32, 0.0f32, 0u32);
    for tick in 0..ticks {
        for p in 0..PLAYERS {
            if tick == 0 || tick % REISSUE_PERIOD != 1 + u32::from(p) * 5 {
                continue;
            }
            orders += issue(&mut sim, tick, p, &sides, extent);
        }
        if economy && tick > 0 {
            run_bases(&mut sim, tick, &info);
        }
        let t = Instant::now();
        hash = sim.tick();
        times.push(t.elapsed());
        if let Some(r) = &mut recorder {
            r.record(&sim, hash);
        }
        phases.push(sim.timings());
        if sim.projectiles().len() > peak_projectiles {
            peak_projectiles = sim.projectiles().len();
            peak_at = tick;
        }
        if tick >= OVERLAP_FROM && tick % OVERLAP_PERIOD == 0 {
            let o = sim.overlap(sim::Layer::Land);
            overlap_mean += o.mean;
            overlap_max = overlap_max.max(o.max);
            samples += 1;
        }
    }
    sim.check_invariants().unwrap();

    let steady = &times[1..];
    let mean = steady.iter().sum::<Duration>() / steady.len() as u32;
    let worst = steady.iter().max().unwrap();
    let mut sorted = steady.to_vec();
    sorted.sort();
    let p99 = sorted[sorted.len() * 99 / 100];
    let u = sim.units();
    let aircraft = u
        .types()
        .iter()
        .filter(|t| t.def().layer == sim::Layer::Air)
        .count();
    let mut alive = [0; PLAYERS as usize];
    for &o in u.owners() {
        if let Some(a) = alive.get_mut(usize::from(o)) {
            *a += 1;
        }
    }
    let stats = sim.stats();

    println!("map            {MAP_SAMPLES} × {MAP_SAMPLES} samples, generated in {map_time:.2?}");
    println!("nav grid       built in {nav_time:.2?}");
    println!(
        "units          {} alive of {} ({aircraft} aircraft), per side {alive:?}",
        u.len(),
        stats.spawned
    );
    println!("wrecks         {}", sim.wrecks().len());
    println!(
        "projectiles    {} shots, peak {peak_projectiles} in flight at tick {peak_at}",
        stats.shots
    );
    println!("structures     {}", sim.structures().len());
    if economy {
        let built = sim.structures().len();
        let st = sim.structures();
        let sites = (0..built).filter(|&j| !st.is_complete(j)).count();
        println!("  under construction {sites}");
        let shields = (0..built).filter(|&j| st.types()[j] == S::SHIELD_GENERATOR);
        let up = shields.clone().filter(|&j| st.shields()[j].is_up()).count();
        println!("  shields up    {up} of {}", shields.count());
        let m = sim.match_state();
        println!(
            "  standing      {} of {} players",
            m.standing().count(),
            ECONOMY_PLAYERS
        );
        println!(
            "  produced units {}, wrecks reclaimed {}",
            stats.produced, stats.wrecks_removed
        );
        for p in 0..ECONOMY_PLAYERS {
            let e = sim.economy().player(p).unwrap();
            println!(
                "  player {p}: {} structures, {} units, mass {:.0}/{:.0} +{:.1}/s -{:.1}/s, energy {:.0}/{:.0} +{:.0}/s -{:.0}/s, efficiency {:.2}",
                e.structures,
                e.units,
                e.mass,
                e.mass_capacity,
                e.mass_income,
                e.mass_expense,
                e.energy,
                e.energy_capacity,
                e.energy_income,
                e.energy_expense,
                e.efficiency
            );
        }
    }
    println!("orders         {orders}");
    println!("flow fields    {} cached at end", sim.cached_flow_fields());
    println!(
        "land overlap   mean {:.4}, worst {overlap_max:.3} of a radius (every {OVERLAP_PERIOD} ticks from {OVERLAP_FROM})",
        overlap_mean / samples.max(1) as f32
    );
    println!("rayon threads  {}", rayon::current_num_threads());
    println!("ticks          {ticks}");
    println!(
        "tick 0 (spawn) {:.3?} (events {:.3?})",
        times[0], phases[0].events
    );
    println!("mean tick      {mean:.3?}");
    println!("p99 tick       {p99:.3?}");
    println!("worst tick     {worst:.3?}");
    println!();
    println!("phase          mean       worst");
    let steady = &phases[1..];
    for (k, name) in PhaseTimings::NAMES.iter().enumerate() {
        let all = steady.iter().map(|t| t.as_array()[k]);
        let mean = all.clone().sum::<Duration>() / steady.len() as u32;
        let worst = all.max().unwrap();
        println!("{name:<14} {mean:<10.3?} {worst:.3?}");
    }
    // The intel phase works only on rebuild ticks.
    let rebuilds: Vec<Duration> = (1..phases.len())
        .filter(|&k| (k as u32).is_multiple_of(sim::INTEL_PERIOD))
        .map(|k| phases[k].intel)
        .collect();
    if let Some(&worst) = rebuilds.iter().max() {
        let mean = rebuilds.iter().sum::<Duration>() / rebuilds.len() as u32;
        println!(
            "intel rebuilds {mean:<10.3?} {worst:.3?} (every {} ticks)",
            sim::INTEL_PERIOD
        );
    }
    println!("final hash     {hash:016x}");

    // A save of the final state, and loading it back.
    let t = Instant::now();
    let bytes = sim.save(&sim::SaveInfo::default());
    let save_time = t.elapsed();
    if let Ok(path) = std::env::var("BENCH_DUMP_SAVE") {
        std::fs::write(path, &bytes).unwrap();
    }
    let t = Instant::now();
    let (loaded, _) = Sim::load(&bytes, Some(&sim)).expect("the save loads");
    let load_time = t.elapsed();
    assert_eq!(loaded.state_hash(), sim.state_hash());
    println!(
        "save           {} units, {} structures, {} projectiles: {} KB, saved in {save_time:.2?}, \
         loaded in {load_time:.2?}",
        sim.units().len(),
        sim.structures().len(),
        sim.projectiles().len(),
        bytes.len() / 1024
    );
    if let Some(r) = recorder {
        replay_seeks(&r.replay(&sim));
    }
}

/// `count` raiders of as many Brood players as the unit cap needs, each
/// player's in a block of its own on the ridged map, among the wrecks of
/// half as many more. They stand and eat for a while, then are all ordered
/// to fuse in one tick.
fn fuse(count: u32) {
    const ORDER_TICK: u32 = 110;
    const RUN: u32 = 500;
    let cap = sim::UNIT_CAP;
    let players = count.div_ceil(cap) as u8;
    let map = Arc::new(Heightmap::generate_test_map(SEED, MAP_SAMPLES, MAP_SAMPLES));
    let centre = map.extent() * 0.5;
    let mut sim = Sim::with_map(SEED, map, Arc::new(MapInfo::default()));
    sim.set_factions(usize::from(players), &[sim::Faction::Brood]);
    let order = |sim: &mut Sim, player: u8, seq: u32, kind: CommandKind| {
        let tick = sim.current_tick();
        sim.insert_command(Command {
            tick,
            player,
            seq,
            kind,
        })
        .unwrap();
    };
    let spawn = |i: u32| {
        let (p, k) = ((i / cap) as u8, i % cap);
        let block = Vec2::new((f32::from(p) - 2.0) * 800.0, 0.0);
        CommandKind::DebugSpawn {
            pos: centre + block + Vec2::new((k % 45) as f32, (k / 45) as f32) * 10.0,
            unit_type: UnitTypeId::RAIDER,
        }
    };
    let own = |sim: &Sim, p: u8, of: fn(usize) -> bool| -> Vec<UnitHandle> {
        let u = sim.units();
        let rows = (0..u.len()).filter(|&i| u.owners()[i] == p);
        rows.enumerate()
            .filter(|&(k, _)| of(k))
            .map(|(_, i)| u.handle_at(i))
            .collect()
    };
    // Every second unit dies in the second tick, and is replaced.
    for i in 0..count {
        order(&mut sim, (i / cap) as u8, i, spawn(i));
    }
    sim.tick();
    for p in 0..players {
        let units = own(&sim, p, |k| k % 2 == 1);
        order(&mut sim, p, 0, CommandKind::DebugKill { units });
    }
    sim.tick();
    for i in (0..count).filter(|i| i % 2 == 1) {
        order(&mut sim, (i / cap) as u8, i, spawn(i));
    }
    sim.tick();
    println!(
        "{} raiders of {players} players, {} wrecks",
        sim.units().len(),
        sim.wrecks().len()
    );
    let mut ticks: Vec<(Duration, u32, PhaseTimings)> = Vec::new();
    while sim.current_tick() < RUN {
        let tick = sim.current_tick();
        if tick == ORDER_TICK {
            slowest("eating", &mut ticks);
            for p in 0..players {
                let units = own(&sim, p, |_| true);
                order(&mut sim, p, 0, CommandKind::Fuse { units });
            }
        }
        let t = Instant::now();
        sim.tick();
        if tick >= 10 {
            ticks.push((t.elapsed(), tick, sim.timings()));
        }
    }
    sim.check_invariants().unwrap();
    slowest("fusing, ordered at tick 110", &mut ticks);
    let fused: u64 = (0..players).map(|p| sim.mechanic_uses(p)).sum();
    println!("fused into {fused}, final hash {:016x}", sim.state_hash());
}

/// Prints the slowest of `ticks`, with each phase over 1 ms, and clears
/// them.
fn slowest(what: &str, ticks: &mut Vec<(Duration, u32, PhaseTimings)>) {
    let mean = ticks.iter().map(|t| t.0).sum::<Duration>() / ticks.len() as u32;
    println!("{what}: mean tick {mean:.2?}, by phase:");
    for (k, name) in PhaseTimings::NAMES.iter().enumerate() {
        let all = ticks.iter().map(|t| t.2.as_array()[k]);
        print!(" {name} {:.2?}", all.sum::<Duration>() / ticks.len() as u32);
    }
    println!();
    ticks.sort_by_key(|t| std::cmp::Reverse(t.0));
    for (time, tick, phases) in &ticks[..3] {
        print!("  tick {tick:>3}: {time:.2?}");
        for (name, d) in PhaseTimings::NAMES.iter().zip(phases.as_array()) {
            if d >= Duration::from_millis(1) {
                print!(", {name} {d:.2?}");
            }
        }
        println!();
    }
    ticks.clear();
}

/// Plays `replay` back, keeping snapshots for seeking, and reports their
/// memory and the slowest seeks back: to the tick before each snapshot,
/// the furthest point from the snapshot that serves it.
fn replay_seeks(replay: &sim::Replay) {
    let t = Instant::now();
    let mut p = sim::Playback::new(replay.clone()).expect("the replay loads");
    let check = p.run_to_end();
    assert!(check.ok(), "{check:?}");
    let play = t.elapsed();
    let minutes = f64::from(replay.ticks()) / f64::from(sim::TICK_RATE_HZ * 60);
    let (count, bytes) = p.snapshot_memory();
    println!(
        "replay         {:.1} game-minutes played back in {play:.2?}; {count} snapshots, {:.1} MB, \
         {:.2} MB per game-minute",
        minutes,
        bytes as f64 / 1e6,
        bytes as f64 / 1e6 / minutes
    );
    let period = sim::SNAPSHOT_PERIOD;
    let mut worst = Duration::ZERO;
    let mut total = Duration::ZERO;
    let mut seeks = 0;
    let targets: Vec<u32> = (1..)
        .map(|k| replay.start_tick + k * period - 1)
        .take_while(|&t| t < replay.end_tick)
        .collect();
    // Latest first, so each seek goes back from a later tick.
    for &target in targets.iter().rev() {
        let t = Instant::now();
        p.seek(target).unwrap();
        let d = t.elapsed();
        worst = worst.max(d);
        total += d;
        seeks += 1;
        println!("  seek back to tick {target:>6}: {d:.2?}");
    }
    if seeks > 0 {
        println!(
            "seeks back     mean {:.2?}, worst {worst:.2?} over {seeks}",
            total / seeks
        );
    }
}

/// Sends player `p`'s idle units on: at tick 1 the whole force
/// attack-moves across to the far side of the enemy; later, idle groups
/// attack-move at the enemy's centre, with some spread. Returns the
/// orders issued.
fn issue(sim: &mut Sim, tick: u32, p: u8, sides: &[Vec2; 2], extent: Vec2) -> u32 {
    let u = sim.units();
    // Group idle units by type, so a group shares a speed.
    let mut rows: Vec<usize> = (0..u.len())
        .filter(|&i| {
            u.owners()[i] == p
                && !u.types()[i].def().is_engineer()
                && (tick == 1 || u.targets()[i].is_none())
        })
        .collect();
    rows.sort_by_key(|&i| (u.types()[i].0, u.ids()[i]));
    let handles: Vec<UnitHandle> = rows.iter().map(|&i| u.handle_at(i)).collect();
    let mut enemy = Vec2::ZERO;
    let mut n = 0.0;
    for i in 0..u.len() {
        if u.owners()[i] == 1 - p {
            enemy += u.positions()[i].xy();
            n += 1.0;
        }
    }
    let enemy = if n > 0.0 {
        enemy / n
    } else {
        sides[1 - usize::from(p)]
    };
    let mut orders = 0;
    for (g, group) in handles.chunks(GROUP_SIZE).enumerate() {
        let e = u64::from(p) << 32 | g as u64;
        let r = rand_u64(SEED, tick, e, 3);
        let off = Vec2::new(unit_f32(r), unit_f32(r << 24)) - Vec2::new(0.5, 0.5);
        let target = if tick == 1 {
            // Straight across, through the enemy, to 1 km past its line.
            let me = sides[usize::from(p)];
            let across = sides[1 - usize::from(p)] - me;
            me + across * 1.6 + Vec2::new(0.0, off.y * FRONT_M)
        } else {
            enemy + off * 800.0
        };
        sim.insert_command(Command {
            tick,
            player: p,
            seq: g as u32,
            kind: CommandKind::AttackMove {
                units: group.to_vec(),
                target: target.clamp(Vec2::ZERO, extent),
            },
        })
        .unwrap();
        orders += 1;
    }
    orders
}

/// The structures of player `p`'s base, by grid cell, if any: the centre
/// stays clear for the engineers.
fn base_cell(start: Vec2, gx: i32, gy: i32) -> Option<(S, Vec2)> {
    let h = BASE_GRID / 2;
    if gx.abs() <= 1 && gy.abs() <= 1 {
        return None;
    }
    let k = ((gx + h) * BASE_GRID + gy + h) as usize;
    let pos = start + Vec2::new(gx as f32, gy as f32) * BASE_SPACING_M;
    // Strategic structures: a long-range gun in each corner, a T3 radar
    // to find them targets, and eight shields over the base.
    let (ax, ay) = (gx.abs(), gy.abs());
    let special = if ax == h && ay == h {
        Some(S::ARTILLERY_T3)
    } else if (gx, gy) == (h, 0) {
        Some(S::RADAR_T3)
    } else if (ax == 3 && ay == 3) || (ax.min(ay) == 0 && ax.max(ay) == 4) {
        Some(S::SHIELD_GENERATOR)
    } else {
        None
    };
    Some((special.unwrap_or(BASE_MIX[k % BASE_MIX.len()]), pos))
}

/// Tick 0 of the economy scenario: extractors on every base deposit, the
/// base grid with its shields and long-range guns, the commander, the
/// engineers, and factory queues.
fn place_bases(sim: &mut Sim, info: &MapInfo) {
    let h = BASE_GRID / 2;
    for p in 0..ECONOMY_PLAYERS {
        let start = info.starts[usize::from(p)];
        let mut seq = ECONOMY_SEQ;
        let mut push = |sim: &mut Sim, kind| {
            sim.insert_command(Command {
                tick: 0,
                player: p,
                seq,
                kind,
            })
            .unwrap();
            seq += 1;
        };
        for &d in &info.deposits {
            if (d - start).length() < 400.0 {
                let kind = CommandKind::DebugStructure {
                    structure_type: S::MASS_EXTRACTOR_T2,
                    pos: d,
                };
                push(sim, kind);
            }
        }
        for gx in -h..=h {
            for gy in -h..=h {
                if let Some((structure_type, pos)) = base_cell(start, gx, gy) {
                    push(
                        sim,
                        CommandKind::DebugStructure {
                            structure_type,
                            pos,
                        },
                    );
                }
            }
        }
        push(
            sim,
            CommandKind::DebugSpawn {
                pos: start + Vec2::new(0.0, 50.0),
                unit_type: UnitTypeId::COMMANDER,
            },
        );
        for k in 0..ENGINEERS_PER_PLAYER {
            let unit_type = if k % 2 == 0 {
                UnitTypeId::ENGINEER_T2
            } else {
                UnitTypeId::ENGINEER_T3
            };
            let pos = start + Vec2::new((k % 5) as f32 * 12.0 - 24.0, (k / 5) as f32 * 12.0 - 24.0);
            push(sim, CommandKind::DebugSpawn { pos, unit_type });
        }
        // A field of tanks by the rally point, destroyed at tick 5, for
        // the engineers to reclaim.
        for k in 0..WRECK_FIELD {
            let r = rand_u64(SEED, 0, u64::from(p) << 32 | u64::from(k), 11);
            let off = Vec2::new(unit_f32(r) - 0.5, unit_f32(r << 24) - 0.5) * 500.0;
            push(
                sim,
                CommandKind::DebugSpawn {
                    pos: rally(start) + off,
                    unit_type: UnitTypeId::MAIN_BATTLE_TANK,
                },
            );
        }
    }
}

/// Units killed by each player at tick 5 to leave wrecks.
const WRECK_FIELD: u32 = 150;

/// Where a base's factories send new units.
fn rally(start: Vec2) -> Vec2 {
    start + Vec2::new(0.0, -600.0)
}

/// Later ticks of the economy scenario: queues and upgrades, engineers'
/// builds and reclaim, and destroying idle units to make wrecks.
fn run_bases(sim: &mut Sim, tick: u32, info: &MapInfo) {
    for p in 0..ECONOMY_PLAYERS {
        // Stagger players over ticks.
        let phase = tick + u32::from(p) * 7;
        let start = info.starts[usize::from(p)];
        let mut cmds = Vec::new();
        let st = sim.structures();
        let factories: Vec<_> = (0..st.len())
            .filter(|&j| st.owners()[j] == p && st.types()[j].def().kind.is_factory())
            .map(|j| st.handle_at(j))
            .collect();
        if tick == 1 {
            cmds.push(CommandKind::GroupFactories {
                factories: factories.clone(),
            });
            cmds.push(CommandKind::SetRepeat {
                factories: factories.clone(),
                repeat: true,
            });
            cmds.push(CommandKind::SetRally {
                structures: factories.clone(),
                pos: rally(start),
            });
            for (t, n) in [
                (UnitTypeId::LIGHT_TANK, 6),
                (UnitTypeId::MAIN_BATTLE_TANK, 3),
                (UnitTypeId::ASSAULT_WALKER, 1),
                (UnitTypeId::INTERCEPTOR, 2),
                (UnitTypeId::GUNSHIP, 1),
            ] {
                cmds.push(CommandKind::QueueUnits {
                    factories: factories.clone(),
                    unit_type: t,
                    count: n,
                });
            }
        }
        if tick == 20 {
            // Upgrade the T1 factories.
            let t1: Vec<_> = factories
                .iter()
                .copied()
                .filter(|&h| {
                    let j = st.dense_index(h).unwrap();
                    st.types()[j].def().tier == 1
                })
                .collect();
            cmds.push(CommandKind::Upgrade { structures: t1 });
        }
        if phase.is_multiple_of(50) {
            // Idle engineers: half build round the edge of the base, half
            // reclaim near the rally point.
            let u = sim.units();
            let idle: Vec<_> = (0..u.len())
                .filter(|&i| {
                    u.owners()[i] == p && u.types()[i].def().is_engineer() && u.work()[i].is_idle()
                })
                .map(|i| u.handle_at(i))
                .collect();
            let (build, reclaim) = idle.split_at(idle.len() / 2);
            for (k, &e) in build.iter().enumerate() {
                let r = rand_u64(SEED, tick, u64::from(p) << 32 | k as u64, 9);
                let a = unit_f32(r) * std::f32::consts::TAU;
                let d = 500.0 + unit_f32(r << 20) * 300.0;
                let pos = start + Vec2::new(libm::cosf(a), libm::sinf(a)) * d;
                let structure_type = [S::ENERGY_GENERATOR_T1, S::POINT_DEFENCE_T1, S::MASS_STORAGE]
                    [(r % 3) as usize];
                // Pairs of engineers co-build.
                let mut units = vec![e];
                if let Some(&f) = build.get(k + 1) {
                    units.push(f);
                }
                cmds.push(CommandKind::Build {
                    units,
                    structure_type,
                    pos,
                    queue: false,
                });
            }
            if !reclaim.is_empty() {
                cmds.push(CommandKind::AreaReclaim {
                    units: reclaim.to_vec(),
                    centre: rally(start),
                    radius: 300.0,
                    queue: false,
                });
            }
        }
        if phase.is_multiple_of(100) || tick == 5 {
            // Destroy some idle produced units near the rally point.
            let u = sim.units();
            let rally = rally(start);
            let units: Vec<_> = (0..u.len())
                .filter(|&i| {
                    u.owners()[i] == p
                        && !u.types()[i].def().is_engineer()
                        && u.targets()[i].is_none()
                        && (u.positions()[i].xy() - rally).length() < 400.0
                })
                .take(if tick == 5 { WRECK_FIELD as usize } else { 10 })
                .map(|i| u.handle_at(i))
                .collect();
            cmds.push(CommandKind::DebugKill { units });
        }
        for (k, kind) in cmds.into_iter().enumerate() {
            sim.insert_command(Command {
                tick,
                player: p,
                seq: ECONOMY_SEQ + 1_000 + k as u32,
                kind,
            })
            .unwrap();
        }
    }
}
