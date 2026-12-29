//! An AI-only match without a window, for tuning and benchmarking.
//!
//! `cargo run --release -p ai --example ai_match -- [--players N] [--km K]
//! [--minutes M] [--difficulty LIST] [--factions LIST] [--passive LIST]
//! [--seed S] [--report SECS] [--inline] [--record PATH]`
//!
//! - `--players N`: AI players, 2 to 8 (default 2).
//! - `--km K`: map size, 10, 20 or 40 km (default 10 for 2 players, else
//!   20).
//! - `--minutes M`: game minutes to run at most (default 60). The match
//!   stops early once it has a result.
//! - `--difficulty LIST`: comma-separated easy, normal or hard per player;
//!   the last repeats (default normal).
//! - `--factions LIST`: comma-separated bastion, brood or lattice per
//!   player; the last repeats (default bastion).
//! - `--passive LIST`: comma-separated player numbers (from 1) that get no
//!   AI and issue no commands.
//! - `--report SECS`: game seconds between reports (default 120).
//! - `--inline`: think on the main thread instead of worker threads.
//! - `--record PATH`: write a replay of the match to PATH. Check it with
//!   `cargo run --release -p sim --bin replay-check -- PATH`.
//!
//! At the end it prints the mean and worst simulation tick and each AI
//! player's mean and worst decision time, and for each player the share
//! of ticks in which mass or energy ran short (the store was empty and
//! held consumers back) or sat full, in the first 30 game minutes and in
//! the whole match, and the share of time its engineers stood idle.
//! The last lines, such as `mechanic p1 bastion: 0`, count how often each
//! player used its faction's own mechanic.
//!
//! For tuning, `AI_DEBUG=1` adds losses, each commander's health and
//! each player's transports, lost transports and units carried to the
//! reports, and land deaths by distance from the enemy base at the end;
//! carried units count as alive. `AI_HOME=P` and `AI_FIELD=P` list player P's land units at home
//! or in the field at the end, by tier, distance, order and state.

#![forbid(unsafe_code)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use ai::{AiDriver, AiPlayer, Difficulty, Threads};
use sim::{
    Controller, Faction, Layer, MapSpec, Recorder, SaveInfo, Sim, StructureKind, TICK_RATE_HZ,
    generate_skirmish_map,
};

struct Args {
    players: usize,
    km: u32,
    minutes: u32,
    difficulty: Vec<Difficulty>,
    factions: Vec<Faction>,
    passive: Vec<u8>,
    seed: u64,
    report: u32,
    inline: bool,
    record: Option<std::path::PathBuf>,
}

fn parse() -> Result<Args, String> {
    let mut a = Args {
        players: 2,
        km: 0,
        minutes: 60,
        difficulty: vec![Difficulty::Normal],
        factions: Vec::new(),
        passive: Vec::new(),
        seed: 0x5EED_0008,
        report: 120,
        inline: false,
        record: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let mut v = || it.next().ok_or_else(|| format!("{k} needs a value"));
        match k.as_str() {
            "--players" => a.players = v()?.parse().map_err(|e| format!("{e}"))?,
            "--km" => a.km = v()?.parse().map_err(|e| format!("{e}"))?,
            "--minutes" => a.minutes = v()?.parse().map_err(|e| format!("{e}"))?,
            "--seed" => a.seed = v()?.parse().map_err(|e| format!("{e}"))?,
            "--report" => a.report = v()?.parse().map_err(|e| format!("{e}"))?,
            "--difficulty" => {
                a.difficulty = v()?
                    .split(',')
                    .map(|d| Difficulty::parse(d).ok_or(format!("bad difficulty {d}")))
                    .collect::<Result<_, _>>()?;
            }
            "--factions" => {
                let list = v()?;
                a.factions =
                    Faction::parse_list(&list).ok_or_else(|| format!("bad factions {list}"))?;
            }
            "--passive" => {
                a.passive = v()?
                    .split(',')
                    .map(|p| p.parse::<u8>().map(|p| p - 1).map_err(|e| format!("{e}")))
                    .collect::<Result<_, _>>()?;
            }
            "--inline" => a.inline = true,
            "--record" => a.record = Some(v()?.into()),
            _ => return Err(format!("unknown argument {k}")),
        }
    }
    if a.factions.len() > a.players {
        return Err("more factions than players".into());
    }
    if a.km == 0 {
        a.km = if a.players > 2 { 20 } else { 10 };
    }
    Ok(a)
}

fn main() {
    let args = parse().unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    let samples = args.km * 100 + 1;
    let t = Instant::now();
    let (map, info) = generate_skirmish_map(args.seed, samples, args.players);
    let mut sim = Sim::new_match(args.seed, Arc::new(map), Arc::new(info), args.players);
    sim.set_map_spec(MapSpec::Skirmish {
        seed: args.seed,
        samples,
        players: args.players as u8,
    });
    sim.set_factions(args.players, &args.factions);
    let players: Vec<AiPlayer> = (0..args.players as u8)
        .filter(|p| !args.passive.contains(p))
        .map(|p| AiPlayer {
            player: p,
            difficulty: *args
                .difficulty
                .get(usize::from(p))
                .or(args.difficulty.last())
                .expect("a difficulty"),
        })
        .collect();
    let threads = if args.inline {
        Threads::Inline
    } else {
        Threads::Workers(args.players.min(4))
    };
    let mut driver = AiDriver::new(&mut sim, &players, threads);
    // The recorder starts after the driver, which sets each AI player's
    // income multiplier in the simulation.
    let mut recorder = args.record.as_ref().map(|_| {
        let controllers = (0..args.players as u8)
            .map(|p| {
                players
                    .iter()
                    .find(|a| a.player == p)
                    .map_or(Controller::None, |a| Controller::Ai {
                        level: a.difficulty.level(),
                    })
            })
            .collect();
        let label = format!(
            "AI match: {} players, {} km, seed {:#x}",
            args.players, args.km, args.seed
        );
        Recorder::new(
            &sim,
            &SaveInfo {
                label,
                controllers,
                client: Vec::new(),
            },
        )
    });
    println!(
        "{} players on a {} km map, seed {:#x}, set up in {:.2?}",
        args.players,
        args.km,
        args.seed,
        t.elapsed()
    );
    let end = args.minutes * 60 * TICK_RATE_HZ;
    let report = args.report * TICK_RATE_HZ;
    let (mut total, mut worst, mut worst_tick) = (Duration::ZERO, Duration::ZERO, 0);
    let mut wait = Duration::ZERO;
    let start = Instant::now();
    let debug = std::env::var_os("AI_DEBUG").is_some();
    let mut seen_units = std::collections::BTreeMap::new();
    let mut seen_types = std::collections::BTreeMap::new();
    let mut seen_structures = std::collections::BTreeMap::new();
    let mut last_pos = std::collections::BTreeMap::new();
    let mut deaths = vec![[0u32; 20]; args.players];
    let mut stalls = vec![Stalls::default(); args.players];
    let mut lifted = vec![std::collections::BTreeSet::new(); args.players];
    while sim.current_tick() < end && sim.match_state().result().is_none() {
        let t = Instant::now();
        driver.before_tick(&mut sim);
        wait += t.elapsed();
        let t = Instant::now();
        let hash = sim.tick();
        let d = t.elapsed();
        if let Some(r) = &mut recorder {
            r.record(&sim, hash);
        }
        total += d;
        for (p, st) in stalls.iter_mut().enumerate() {
            st.add(&sim, p as u8);
        }
        if sim.current_tick().is_multiple_of(10) {
            for st in &mut stalls {
                st.samples += 1;
            }
            let u = sim.units();
            for i in 0..u.len() {
                let t = u.types()[i];
                if t.def().is_engineer() && !t.is_commander() {
                    let st = &mut stalls[usize::from(u.owners()[i])];
                    st.engineers += 1;
                    let no_jobs = u.work()[i].is_idle();
                    st.jobless_engineers += u64::from(no_jobs);
                    st.idle_engineers +=
                        u64::from(no_jobs && u.velocities()[i].xy().length() < 0.5);
                }
            }
        }
        if d > worst {
            worst = d;
            worst_tick = sim.current_tick() - 1;
        }
        if debug {
            let u = sim.units();
            // Carried units are off the map but alive.
            let alive: std::collections::BTreeSet<_> = u
                .ids()
                .iter()
                .copied()
                .chain(carried(&sim).map(|(_, id)| id))
                .collect();
            for (id, (o, at)) in &last_pos {
                if !alive.contains(id) {
                    let starts = &sim.map_info().starts;
                    let d = (0..starts.len())
                        .filter(|&q| q != usize::from(*o))
                        .map(|q| (starts[q] - *at).length())
                        .fold(f32::MAX, f32::min);
                    let k = ((d / 500.0) as usize).min(19);
                    deaths[usize::from(*o)][k] += 1;
                }
            }
            last_pos.clear();
            for (i, &id) in u.ids().iter().enumerate() {
                seen_units.insert(id, u.owners()[i]);
                seen_types.insert(id, u.types()[i]);
                if u.types()[i].def().layer == Layer::Land && !u.types()[i].def().is_engineer() {
                    last_pos.insert(id, (u.owners()[i], u.positions()[i].xy()));
                }
            }
            for (j, &id) in sim.structures().ids().iter().enumerate() {
                seen_structures.insert(id, sim.structures().owners()[j]);
            }
            for (o, id) in carried(&sim) {
                lifted[usize::from(o)].insert(id);
            }
        }
        if sim.current_tick().is_multiple_of(report) {
            print_report(&sim, args.players);
            if debug {
                let alive_u: std::collections::BTreeSet<_> = sim
                    .units()
                    .ids()
                    .iter()
                    .copied()
                    .chain(carried(&sim).map(|(_, id)| id))
                    .collect();
                let alive_s: std::collections::BTreeSet<_> =
                    sim.structures().ids().iter().collect();
                for p in 0..args.players as u8 {
                    let lu = seen_units
                        .iter()
                        .filter(|(id, o)| **o == p && !alive_u.contains(id))
                        .count();
                    let ls = seen_structures
                        .iter()
                        .filter(|(id, o)| **o == p && !alive_s.contains(id))
                        .count();
                    let u = sim.units();
                    let cmd =
                        (0..u.len()).find(|&i| u.owners()[i] == p && u.types()[i].is_commander());
                    let (hp, seen) = cmd.map_or((0.0, String::new()), |i| {
                        let at = u.positions()[i].xy();
                        let seen: Vec<_> = (0..args.players as u8)
                            .filter(|&q| q != p && sim.view_for(q).sees(at))
                            .map(|q| q + 1)
                            .collect();
                        (u.health()[i], format!("{seen:?}"))
                    });
                    let count = |t: sim::UnitTypeId| {
                        (0..u.len())
                            .filter(|&i| u.owners()[i] == p && u.types()[i] == t)
                            .count()
                    };
                    let scouts = count(sim::UnitTypeId::AIR_SCOUT);
                    let transports = count(sim::UnitTypeId::TRANSPORT);
                    let lost_transports = seen_units
                        .iter()
                        .filter(|(id, o)| {
                            **o == p
                                && !alive_u.contains(id)
                                && seen_types.get(*id) == Some(&sim::UnitTypeId::TRANSPORT)
                        })
                        .count();
                    println!(
                        "    p{} lost {lu} units, {ls} structures; commander {hp:.0} hp, seen by {seen}; {scouts} air scouts; {transports} transports ({lost_transports} lost) have carried {} units",
                        p + 1,
                        lifted[usize::from(p)].len()
                    );
                }
            }
        }
    }
    let ticks = sim.current_tick();
    if let (Some(r), Some(path)) = (&recorder, &args.record) {
        let replay = r.replay(&sim);
        let bytes = replay.to_bytes();
        if let Err(e) = sim::replay::write_atomic(path, &bytes) {
            eprintln!("{}: {e}", path.display());
            std::process::exit(1);
        }
        println!(
            "replay: {} ticks, {} commands, {} bytes, written to {}",
            replay.ticks(),
            replay.commands.len(),
            bytes.len(),
            path.display()
        );
    }
    print_report(&sim, args.players);
    for (p, st) in stalls.iter().enumerate() {
        st.print(p);
    }
    if debug {
        for (p, d) in deaths.iter().enumerate() {
            println!(
                "  p{} land deaths by distance from the enemy base, per 500 m: {d:?}",
                p + 1
            );
        }
    }
    if let Some(p) = std::env::var("AI_HOME")
        .ok()
        .and_then(|p| p.parse::<u8>().ok())
    {
        debug_units(&sim, p.saturating_sub(1), false);
    }
    if let Some(p) = std::env::var("AI_FIELD")
        .ok()
        .and_then(|p| p.parse::<u8>().ok())
    {
        debug_units(&sim, p.saturating_sub(1), true);
    }
    println!(
        "{ticks} ticks ({:.1} game minutes) in {:.2?}: sim tick mean {:.2?}, worst {:.2?} at \
         tick {worst_tick}; driver (snapshots and waits) mean {:.2?}",
        ticks as f32 / 600.0,
        start.elapsed(),
        total / ticks.max(1),
        worst,
        wait / ticks.max(1),
    );
    for (ai, s) in driver.stats() {
        println!(
            "  AI p{} ({}): {} thinks, mean {:.2?}, worst {:.2?}, {} commands",
            ai.player + 1,
            ai.difficulty.name(),
            s.thinks,
            s.mean(),
            s.worst,
            s.commands
        );
    }
    match sim.match_state().result() {
        Some(r) => println!(
            "result: winner {:?} at tick {} ({:.1} min), state hash {:016x}",
            r.winner.map(|w| w + 1),
            r.tick,
            r.tick as f32 / 600.0,
            sim.state_hash()
        ),
        None => println!("result: none, state hash {:016x}", sim.state_hash()),
    }
    for p in 0..args.players as u8 {
        println!(
            "mechanic p{} {}: {}",
            p + 1,
            sim.faction(p).name(),
            sim.mechanic_uses(p)
        );
    }
}

/// The owner and ID of every unit carried by a transport.
fn carried(sim: &Sim) -> impl Iterator<Item = (u8, sim::EntityId)> + '_ {
    sim.transports()
        .as_slice()
        .iter()
        .flat_map(|t| t.cargo.iter().map(move |p| (t.owner, p.id)))
}

/// Ticks in which each store held back a player's consumers, or was
/// full, counted while the player stands, in the first 30 game minutes
/// and in all.
#[derive(Clone, Default)]
struct Stalls {
    ticks: [u32; 2],
    mass_short: [u32; 2],
    energy_short: [u32; 2],
    mass_full: [u32; 2],
    energy_full: [u32; 2],
    /// Mass and energy spent by consumers, upkeep left out.
    spent: [f64; 2],
    /// Engineers, the commander left out, and those idle (no jobs and
    /// standing), summed over every 10th tick.
    engineers: u64,
    idle_engineers: u64,
    jobless_engineers: u64,
    samples: u64,
}

impl Stalls {
    fn add(&mut self, sim: &Sim, p: u8) {
        if sim.match_state().is_defeated(p) {
            return;
        }
        let Some(e) = sim.economy().player(p) else {
            return;
        };
        self.spent[0] += f64::from(e.mass_expense);
        self.spent[1] += f64::from(e.energy_expense - e.energy_upkeep.min(e.energy_expense));
        let early = sim.current_tick() <= 30 * 60 * TICK_RATE_HZ;
        // A store that held consumers back ends the tick empty.
        let short = |stored: f32| e.efficiency < 1.0 && stored < 1.0;
        for k in [0, 1] {
            if k == 0 && !early {
                continue;
            }
            self.ticks[k] += 1;
            self.mass_short[k] += u32::from(short(e.mass));
            self.energy_short[k] += u32::from(short(e.energy));
            self.mass_full[k] += u32::from(e.mass >= 0.98 * e.mass_capacity);
            self.energy_full[k] += u32::from(e.energy >= 0.98 * e.energy_capacity);
        }
    }

    fn print(&self, p: usize) {
        let pc = |n: [u32; 2], k: usize| 100.0 * n[k] as f32 / self.ticks[k].max(1) as f32;
        for (k, label) in [(0, "first 30 min"), (1, "whole match")] {
            println!(
                "  p{} stalls, {label}: mass short {:.0}%, energy short {:.0}%, mass full {:.0}%, \
                 energy full {:.0}%",
                p + 1,
                pc(self.mass_short, k),
                pc(self.energy_short, k),
                pc(self.mass_full, k),
                pc(self.energy_full, k),
            );
        }
        println!(
            "  p{} spent {:.0} mass and {:.0} energy, {:.1} energy per mass",
            p + 1,
            self.spent[0] / 10.0,
            self.spent[1] / 10.0,
            self.spent[1] / self.spent[0].max(1.0)
        );
        let n = self.engineers.max(1) as f64;
        println!(
            "  p{} engineers: {:.1} on average, idle {:.1}% of the time, without jobs {:.1}%",
            p + 1,
            self.engineers as f64 / self.samples.max(1) as f64,
            100.0 * self.idle_engineers as f64 / n,
            100.0 * self.jobless_engineers as f64 / n,
        );
    }
}

fn print_report(sim: &Sim, players: usize) {
    let tick = sim.current_tick();
    let units = sim.units();
    let st = sim.structures();
    println!(
        "tick {tick} ({:.1} min): {} units, {} structures, {} projectiles, {} wrecks",
        tick as f32 / 600.0,
        units.len(),
        st.len(),
        sim.projectiles().len(),
        sim.wrecks().len()
    );
    for p in 0..players as u8 {
        let e = sim.economy().player(p).expect("player");
        let mut tier = 0;
        let (mut factories, mut shields, mut guns) = (0, 0, 0);
        for j in 0..st.len() {
            if st.owners()[j] != p || !st.is_complete(j) {
                continue;
            }
            let d = st.types()[j].def();
            match d.kind {
                StructureKind::LandFactory | StructureKind::AirFactory => {
                    factories += 1;
                    tier = tier.max(d.tier);
                }
                StructureKind::Shield => shields += 1,
                StructureKind::Artillery => guns += 1,
                _ => {}
            }
        }
        let starts = &sim.map_info().starts;
        let me = starts[usize::from(p)];
        let mut zones = [0usize; 5];
        let mut idle = 0;
        let mut stuck = 0;
        for i in 0..units.len() {
            let d = units.types()[i].def();
            if units.owners()[i] != p || d.is_engineer() || d.layer == Layer::Air {
                continue;
            }
            let here = units.positions()[i].xy();
            let near_enemy = (0..players)
                .filter(|&q| q != usize::from(p))
                .any(|q| (starts[q] - here).length() < 1_500.0);
            let z = if (here - me).length() < 900.0 {
                0
            } else if (here - me).length() < 2_000.0 {
                1
            } else if near_enemy {
                3
            } else {
                2
            };
            zones[z] += 1;
            if units.targets()[i].is_none() {
                idle += 1;
            } else if z <= 1 && units.velocities()[i].xy().length() < 0.5 {
                stuck += 1;
            }
            if units.combat()[i].engaged {
                zones[4] += 1;
            }
        }
        let field: Vec<_> = (0..units.len())
            .filter(|&i| {
                let d = units.types()[i].def();
                units.owners()[i] == p
                    && !d.is_engineer()
                    && d.layer == Layer::Land
                    && (units.positions()[i].xy() - me).length() >= 2_000.0
            })
            .map(|i| units.positions()[i].xy())
            .collect();
        if !field.is_empty() {
            let c = field.iter().fold(sim::Vec2::ZERO, |a, &b| a + b) / field.len() as f32;
            let d: Vec<_> = (0..players)
                .map(|q| (starts[q] - c).length() as i32)
                .collect();
            println!(
                "      field centroid {:?}, from each base {d:?}",
                (c.x as i32, c.y as i32)
            );
        }
        println!(
            "      land army: base {} near {} field {} enemy base {}, engaged {}, idle {idle}, still at home {stuck}",
            zones[0], zones[1], zones[2], zones[3], zones[4]
        );
        let air = (0..units.len())
            .filter(|&i| units.owners()[i] == p && units.types()[i].def().layer == Layer::Air)
            .count();
        let giants = (0..units.len())
            .filter(|&i| {
                units.owners()[i] == p && units.types()[i].def().tier == sim::EXPERIMENTAL_TIER
            })
            .count();
        println!(
            "  p{}{}: T{tier} {factories} factories, {} units ({air} air), {} structures, \
             mass +{:.0}/s ({:.0}/{:.0}), energy +{:.0}/s ({:.0}/{:.0}), eff {:.2}, \
             {shields} shields, {guns} guns, {giants} tier 4",
            p + 1,
            if sim.match_state().is_defeated(p) {
                " DEFEATED"
            } else {
                ""
            },
            e.units,
            e.structures,
            e.mass_income,
            e.mass,
            e.mass_capacity,
            e.energy_income,
            e.energy,
            e.energy_capacity,
            e.efficiency,
        );
    }
}

/// Counts a player's land units near its base, or in the field, by type,
/// order, distance of the move target (from the base, or from the nearest
/// enemy start, in 100 m), whether moving and whether engaged.
fn debug_units(sim: &Sim, p: u8, field: bool) {
    let u = sim.units();
    let starts = &sim.map_info().starts;
    let me = starts[usize::from(p)];
    let enemy = |x: sim::Vec2| {
        starts
            .iter()
            .enumerate()
            .filter(|&(q, _)| q != usize::from(p))
            .map(|(_, &s)| s)
            .min_by(|a, b| (*a - x).length().total_cmp(&(*b - x).length()))
            .unwrap_or(x)
    };
    let mut lines = std::collections::BTreeMap::new();
    for i in 0..u.len() {
        let d = u.types()[i].def();
        if u.owners()[i] != p || d.is_engineer() || d.layer == Layer::Air {
            continue;
        }
        let here = u.positions()[i].xy();
        if ((here - me).length() >= 2_000.0) != field {
            continue;
        }
        let from = if field { enemy(here) } else { me };
        let t = u.targets()[i].map(|t| ((t - from).length() / 100.0) as i32);
        let key = (
            d.tier,
            ((here - from).length() / 500.0) as i32,
            format!("{:?}", u.orders()[i])
                .chars()
                .take(12)
                .collect::<String>(),
            t,
            u.velocities()[i].xy().length() > 0.5,
            u.combat()[i].engaged,
        );
        *lines.entry(key).or_insert(0) += 1;
    }
    for (k, n) in lines {
        println!("  {n:4} {k:?}");
    }
}
