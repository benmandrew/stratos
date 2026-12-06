//! Tick-time benchmark at the target scale: 8 players × 2,000 mixed units
//! (one in ten an aircraft) on a 40 km test map with ridges and
//! structures. Every player reissues group moves every 5 seconds, to
//! targets that vary from nearby to across the map.
//!
//! Run with `cargo run --release -p sim --example bench`. Pass a number to
//! change the tick count.

use std::sync::Arc;
use std::time::{Duration, Instant};

use sim::rng::{rand_f32, rand_u64, unit_f32};
use sim::{Command, CommandKind, Heightmap, PhaseTimings, Sim, UnitHandle, UnitTypeId, Vec2};

const SEED: u64 = 0x5EED;
const PLAYERS: u8 = 8;
const UNITS_PER_PLAYER: u32 = 2_000;
/// 40 km at 10 m spacing.
const MAP_SAMPLES: u32 = 4_001;
const TICKS: u32 = 600;
/// Each player reissues orders every this many ticks, staggered by player.
const REISSUE_PERIOD: u32 = 50;
const GROUP_SIZE: usize = 25;
/// Structures per player, in a ring round the base.
const STRUCTURES_PER_PLAYER: u32 = 12;

/// Unit type by spawn index: 40% small, 30% medium, 20% large, 10%
/// aircraft.
fn unit_type(i: u32) -> UnitTypeId {
    match i % 10 {
        0..=3 => UnitTypeId::SMALL,
        4..=6 => UnitTypeId::MEDIUM,
        7 | 8 => UnitTypeId::LARGE,
        _ => UnitTypeId::AIRCRAFT,
    }
}

fn main() {
    let ticks: u32 = std::env::args()
        .nth(1)
        .map_or(TICKS, |s| s.parse().expect("tick count"));
    let t = Instant::now();
    let map = Arc::new(Heightmap::generate_test_map(SEED, MAP_SAMPLES, MAP_SAMPLES));
    let map_time = t.elapsed();
    let extent = map.extent();
    let centre = extent * 0.5;
    let t = Instant::now();
    let mut sim = Sim::new(SEED, map);
    let nav_time = t.elapsed();

    // Bases on a 15 km circle around the centre.
    let bases: Vec<Vec2> = (0..PLAYERS)
        .map(|p| {
            let a = f32::from(p) * (2.0 * std::f32::consts::PI / f32::from(PLAYERS));
            centre + Vec2::new(libm::cosf(a), libm::sinf(a)) * 15_000.0
        })
        .collect();

    for (p, &base) in (0..PLAYERS).zip(&bases) {
        // Spawn units in groups of the same type, so each move order has
        // members of one size; the mix over the player is as above.
        for i in 0..UNITS_PER_PLAYER {
            let e = u64::from(p) << 32 | u64::from(i);
            let off = Vec2::new(rand_f32(SEED, 0, e, 1), rand_f32(SEED, 0, e, 2)) * 1_000.0;
            sim.insert_command(Command {
                tick: 0,
                player: p,
                seq: i,
                kind: CommandKind::DebugSpawn {
                    pos: base + off - Vec2::new(500.0, 500.0),
                    unit_type: unit_type(i / GROUP_SIZE as u32),
                },
            })
            .unwrap();
        }
        for k in 0..STRUCTURES_PER_PLAYER {
            let a = k as f32 * (2.0 * std::f32::consts::PI / STRUCTURES_PER_PLAYER as f32);
            let pos = base + Vec2::new(libm::cosf(a), libm::sinf(a)) * 800.0;
            sim.insert_command(Command {
                tick: 0,
                player: p,
                seq: UNITS_PER_PLAYER + k,
                kind: CommandKind::DebugPlaceStructure {
                    pos,
                    size: Vec2::new(60.0, 40.0),
                },
            })
            .unwrap();
        }
    }

    let mut times = Vec::with_capacity(ticks as usize);
    let mut phases: Vec<PhaseTimings> = Vec::with_capacity(ticks as usize);
    let mut hash = 0;
    let mut handles: Vec<Vec<UnitHandle>> = Vec::new();
    let mut orders = 0u32;
    for tick in 0..ticks {
        if tick == 1 {
            // Group each player's units by type, so a group shares a size.
            handles = vec![Vec::new(); PLAYERS as usize];
            let u = sim.units();
            let mut rows: Vec<usize> = (0..u.len()).collect();
            rows.sort_by_key(|&i| (u.owners()[i], u.types()[i].0, u.ids()[i]));
            for i in rows {
                handles[u.owners()[i] as usize].push(u.handle_at(i));
            }
        }
        for p in 0..PLAYERS {
            if tick == 0 || tick % REISSUE_PERIOD != 1 + u32::from(p) * 5 {
                continue;
            }
            let base = bases[p as usize];
            for (g, group) in handles[p as usize].chunks(GROUP_SIZE).enumerate() {
                let e = u64::from(p) << 32 | g as u64;
                let r = rand_u64(SEED, tick, e, 3);
                let off = Vec2::new(unit_f32(r), unit_f32(r << 24)) - Vec2::new(0.5, 0.5);
                // One group in eight heads for a point up to 12 km away,
                // across ridges; the rest stay within 4 km of base.
                let reach = if r >> 61 == 0 { 24_000.0 } else { 8_000.0 };
                let target = (base + off * reach).clamp(Vec2::ZERO, extent);
                sim.insert_command(Command {
                    tick,
                    player: p,
                    seq: g as u32,
                    kind: CommandKind::Move {
                        units: group.to_vec(),
                        target,
                    },
                })
                .unwrap();
                orders += 1;
            }
        }

        let t = Instant::now();
        hash = sim.tick();
        times.push(t.elapsed());
        phases.push(sim.timings());
    }
    sim.check_invariants().unwrap();

    let steady = &times[1..];
    let mean = steady.iter().sum::<Duration>() / steady.len() as u32;
    let worst = steady.iter().max().unwrap();
    let mut sorted = steady.to_vec();
    sorted.sort();
    let p99 = sorted[sorted.len() * 99 / 100];
    let moving = sim.units().targets().iter().filter(|t| t.is_some()).count();
    let aircraft = sim
        .units()
        .types()
        .iter()
        .filter(|t| **t == UnitTypeId::AIRCRAFT)
        .count();

    println!("map            {MAP_SAMPLES} × {MAP_SAMPLES} samples, generated in {map_time:.2?}");
    println!("nav grid       built in {nav_time:.2?}");
    println!(
        "units          {} ({aircraft} aircraft, {moving} moving at end)",
        sim.units().len()
    );
    println!("structures     {}", sim.structures().len());
    println!("move orders    {orders}");
    println!("flow fields    {} cached at end", sim.cached_flow_fields());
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
    println!("final hash     {hash:016x}");
}
