//! Tick-time benchmark at the target scale: 16,000 roster units on a 40 km
//! test map with ridges and structures, in two forces of 8,000 that meet
//! and fight. Each force is a mix of T1, T2 and T3 land units with one in
//! eight an aircraft, spread over a 3 km front. The forces start 500 m
//! apart and attack-move through each other towards the far side; every
//! 5 seconds, groups that have stopped attack-move again at the enemy's
//! centre.
//!
//! Run with `cargo run --release -p sim --example bench`. Pass a number to
//! change the tick count.

use std::sync::Arc;
use std::time::{Duration, Instant};

use sim::rng::{rand_f32, rand_u64, unit_f32};
use sim::{Command, CommandKind, Heightmap, PhaseTimings, Sim, UnitHandle, UnitTypeId, Vec2};

const SEED: u64 = 0x5EED;
const PLAYERS: u8 = 2;
const UNITS_PER_PLAYER: u32 = 8_000;
/// 40 km at 10 m spacing.
const MAP_SAMPLES: u32 = 4_001;
const TICKS: u32 = 1_200;
/// Idle groups are sent on again every this many ticks.
const REISSUE_PERIOD: u32 = 50;
const GROUP_SIZE: usize = 25;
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

    let mut times = Vec::with_capacity(ticks as usize);
    let mut phases: Vec<PhaseTimings> = Vec::with_capacity(ticks as usize);
    let mut hash = 0;
    let mut orders = 0u32;
    let mut peak_projectiles = 0;
    let mut peak_at = 0;
    for tick in 0..ticks {
        for p in 0..PLAYERS {
            if tick == 0 || tick % REISSUE_PERIOD != 1 + u32::from(p) * 5 {
                continue;
            }
            orders += issue(&mut sim, tick, p, &sides, extent);
        }
        let t = Instant::now();
        hash = sim.tick();
        times.push(t.elapsed());
        phases.push(sim.timings());
        if sim.projectiles().len() > peak_projectiles {
            peak_projectiles = sim.projectiles().len();
            peak_at = tick;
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
        alive[usize::from(o)] += 1;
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
    println!("orders         {orders}");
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

/// Sends player `p`'s idle units on: at tick 1 the whole force
/// attack-moves across to the far side of the enemy; later, idle groups
/// attack-move at the enemy's centre, with some spread. Returns the
/// orders issued.
fn issue(sim: &mut Sim, tick: u32, p: u8, sides: &[Vec2; 2], extent: Vec2) -> u32 {
    let u = sim.units();
    // Group idle units by type, so a group shares a speed.
    let mut rows: Vec<usize> = (0..u.len())
        .filter(|&i| u.owners()[i] == p && (tick == 1 || u.targets()[i].is_none()))
        .collect();
    rows.sort_by_key(|&i| (u.types()[i].0, u.ids()[i]));
    let handles: Vec<UnitHandle> = rows.iter().map(|&i| u.handle_at(i)).collect();
    let mut enemy = Vec2::ZERO;
    let mut n = 0.0;
    for i in 0..u.len() {
        if u.owners()[i] != p {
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
