//! Tick-time benchmark at the target scale: 8 players × 2,000 units on a
//! 40 km test map, with move orders reissued every 5 seconds.
//!
//! Run with `cargo run --release -p sim --example bench`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use sim::rng::{rand_f32, rand_u64};
use sim::{Command, CommandKind, Heightmap, Sim, UnitHandle, Vec2};

const SEED: u64 = 0x5EED;
const PLAYERS: u8 = 8;
const UNITS_PER_PLAYER: u32 = 2_000;
/// 40 km at 10 m spacing.
const MAP_SAMPLES: u32 = 4_001;
const TICKS: u32 = 600;
/// Each player reissues orders every this many ticks, staggered by player.
const REISSUE_PERIOD: u32 = 50;
const GROUP_SIZE: usize = 25;

fn main() {
    let t = Instant::now();
    let map = Arc::new(Heightmap::generate_test_map(SEED, MAP_SAMPLES, MAP_SAMPLES));
    let map_time = t.elapsed();
    let extent = map.extent();
    let centre = extent * 0.5;
    let mut sim = Sim::new(SEED, map);

    // Bases on a 15 km circle around the centre.
    let bases: Vec<Vec2> = (0..PLAYERS)
        .map(|p| {
            let a = f32::from(p) * (2.0 * std::f32::consts::PI / f32::from(PLAYERS));
            centre + Vec2::new(libm::cosf(a), libm::sinf(a)) * 15_000.0
        })
        .collect();

    for (p, &base) in (0..PLAYERS).zip(&bases) {
        for i in 0..UNITS_PER_PLAYER {
            let e = u64::from(p) << 32 | u64::from(i);
            let off = Vec2::new(rand_f32(SEED, 0, e, 1), rand_f32(SEED, 0, e, 2)) * 1_000.0;
            sim.insert_command(Command {
                tick: 0,
                player: p,
                seq: i,
                kind: CommandKind::DebugSpawn {
                    pos: base + off - Vec2::new(500.0, 500.0),
                },
            })
            .unwrap();
        }
    }

    let mut times = Vec::with_capacity(TICKS as usize);
    let mut hash = 0;
    let mut handles: Vec<Vec<UnitHandle>> = Vec::new();
    for tick in 0..TICKS {
        if tick == 1 {
            handles = vec![Vec::new(); PLAYERS as usize];
            let u = sim.units();
            for i in 0..u.len() {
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
                let off = Vec2::new(sim::rng::unit_f32(r), sim::rng::unit_f32(r << 24));
                sim.insert_command(Command {
                    tick,
                    player: p,
                    seq: g as u32,
                    kind: CommandKind::Move {
                        units: group.to_vec(),
                        target: base + off * 2_000.0 - Vec2::new(1_000.0, 1_000.0),
                    },
                })
                .unwrap();
            }
        }

        let t = Instant::now();
        hash = sim.tick();
        times.push(t.elapsed());
    }
    sim.check_invariants().unwrap();

    let steady = &times[1..];
    let mean = steady.iter().sum::<Duration>() / steady.len() as u32;
    let worst = steady.iter().max().unwrap();
    let mut sorted = steady.to_vec();
    sorted.sort();
    let p99 = sorted[sorted.len() * 99 / 100];
    let moving = sim.units().targets().iter().filter(|t| t.is_some()).count();

    println!("map            {MAP_SAMPLES} × {MAP_SAMPLES} samples, generated in {map_time:.2?}");
    println!(
        "units          {} ({moving} moving at end)",
        sim.units().len()
    );
    println!("rayon threads  {}", rayon::current_num_threads());
    println!("ticks          {TICKS}");
    println!("tick 0 (spawn) {:.3?}", times[0]);
    println!("mean tick      {mean:.3?}");
    println!("p99 tick       {p99:.3?}");
    println!("worst tick     {worst:.3?}");
    println!("final hash     {hash:016x}");
}
