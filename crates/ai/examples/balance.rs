//! Balance measurements without a window: many AI matches in parallel.
//!
//! `cargo run --release -p ai --example balance -- sweep [--seeds LIST]
//! [--km K] [--minutes M] [--difficulty LIST] [--factions LIST] [--jobs N]
//! [--no-stop] [--forecast] [--out DIR]`
//!
//! - `--seeds LIST`: seeds to run, as numbers and inclusive ranges,
//!   comma-separated, such as `1-12` or `10,14,24-26` (default 1-12).
//! - `--km K`: map size (default 10).
//! - `--minutes M`: game minutes to run at most (default 120).
//! - `--difficulty LIST`: one of easy, normal or hard per player,
//!   comma-separated; its length sets the player count (default
//!   normal,normal).
//! - `--factions LIST`: one of bastion, brood or lattice per player,
//!   comma-separated; the last repeats (default bastion). The sweep ends
//!   with the wins of each faction. A faction may do better from one
//!   start than the other, so run a mixed pairing both ways round.
//! - `--jobs N`: matches at once, each on one thread (default: the
//!   available cores).
//! - `--no-stop`: run stalled matches on to their last minute. By
//!   default a match stops once `ai::balance::stalled` says it will not
//!   end in time.
//! - `--forecast`: also stop a match once one army has collapsed
//!   (`ai::balance::collapsed`), and count it as ending 12 minutes later.
//!   This saves more time but misses matches whose leader cannot finish.
//! - `--out DIR`: write `series.csv` (each player's state every game
//!   minute) and `results.csv` (how each match stopped) to DIR.
//!
//! Each match runs on one thread with its AI inline and no state hash, so
//! a sweep keeps every core busy. Results do not depend on `--jobs`.
//!
//! `cargo run --release -p ai --example balance -- scenarios [NAME...]`
//! runs the standard set-piece fights of `ai::balance::scenario`, or the
//! named ones, in parallel, and prints the mass each side lost.

#![forbid(unsafe_code)]

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ai::balance::{MINUTE, MatchSpec, Outcome, Stop, play_out};
use ai::{AiPlayer, Difficulty};
use sim::Faction;

struct Sweep {
    seeds: Vec<u64>,
    km: u32,
    minutes: u32,
    difficulty: Vec<Difficulty>,
    /// Each player's faction, one per player once parsed.
    factions: Vec<Faction>,
    jobs: usize,
    stop: bool,
    forecast: bool,
    out: Option<PathBuf>,
}

fn parse_sweep(mut it: impl Iterator<Item = String>) -> Result<Sweep, String> {
    let mut a = Sweep {
        seeds: (1..=12).collect(),
        km: 10,
        minutes: 120,
        difficulty: vec![Difficulty::Normal; 2],
        factions: Vec::new(),
        jobs: std::thread::available_parallelism().map_or(4, |n| n.get()),
        stop: true,
        forecast: false,
        out: None,
    };
    while let Some(k) = it.next() {
        let mut v = || it.next().ok_or_else(|| format!("{k} needs a value"));
        let num = |s: String| s.parse::<u64>().map_err(|e| format!("{k}: {e}"));
        match k.as_str() {
            "--seeds" => {
                a.seeds.clear();
                for part in v()?.split(',') {
                    let (a0, b0) = part.split_once('-').unwrap_or((part, part));
                    let (lo, hi) = (num(a0.into())?, num(b0.into())?);
                    a.seeds.extend(lo..=hi);
                }
            }
            "--km" => a.km = num(v()?)? as u32,
            "--minutes" => a.minutes = num(v()?)? as u32,
            "--jobs" => a.jobs = (num(v()?)? as usize).max(1),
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
            "--no-stop" => a.stop = false,
            "--forecast" => a.forecast = true,
            "--out" => a.out = Some(v()?.into()),
            _ => return Err(format!("unknown argument {k}")),
        }
    }
    if !(2..=8).contains(&a.difficulty.len()) {
        return Err("2 to 8 players".into());
    }
    if a.seeds.is_empty() {
        return Err("no seeds".into());
    }
    if a.factions.len() > a.difficulty.len() {
        return Err("more factions than players".into());
    }
    a.factions = (0..a.difficulty.len())
        .map(|p| Faction::of_list(&a.factions, p))
        .collect();
    Ok(a)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let result = match args.next().as_deref() {
        Some("sweep") => parse_sweep(args).map(|a| sweep(&a)),
        Some("scenarios") => scenarios(&args.collect::<Vec<_>>()),
        _ => Err("usage: balance sweep|scenarios [options]; see the file's comment".into()),
    };
    if let Err(e) = result {
        eprintln!("{e}");
        std::process::exit(2);
    }
}

fn sweep(a: &Sweep) {
    let ais: Vec<AiPlayer> = a
        .difficulty
        .iter()
        .enumerate()
        .map(|(p, &difficulty)| AiPlayer {
            player: p as u8,
            difficulty,
        })
        .collect();
    let names: Vec<_> = a
        .difficulty
        .iter()
        .zip(&a.factions)
        .map(|(d, f)| format!("{} {}", d.name(), f.name()))
        .collect();
    println!(
        "{} on a {} km map, {} seeds, up to {} minutes, {} at once",
        names.join(" against "),
        a.km,
        a.seeds.len(),
        a.minutes,
        a.jobs.min(a.seeds.len())
    );
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<(u64, Outcome, Duration)>> = Mutex::new(Vec::new());
    let start = Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..a.jobs.min(a.seeds.len()) {
            scope.spawn(|| {
                let pool = rayon::ThreadPoolBuilder::new()
                    .num_threads(1)
                    .build()
                    .expect("thread pool");
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some(&seed) = a.seeds.get(k) else {
                        break;
                    };
                    let spec = MatchSpec {
                        seed,
                        km: a.km,
                        ais: ais.clone(),
                        factions: a.factions.clone(),
                        minutes: a.minutes,
                        stop_stalls: a.stop,
                        forecast: a.forecast,
                    };
                    let t = Instant::now();
                    let outcome = pool.install(|| play_out(&spec));
                    let wall = t.elapsed();
                    println!("  seed {seed:3}: {} in {wall:.1?}", describe(&outcome.stop));
                    done.lock().expect("results").push((seed, outcome, wall));
                }
            });
        }
    });
    let mut done = done.into_inner().expect("results");
    done.sort_by_key(|d| d.0);
    println!("\nseed  {:48}  wall", "stop");
    for (seed, o, wall) in &done {
        println!("{seed:4}  {:48}  {wall:5.1?}", describe(&o.stop));
    }
    let ended = done
        .iter()
        .filter(|d| matches!(d.1.stop, Stop::Result { .. }))
        .count();
    let forecast = done
        .iter()
        .filter(|d| matches!(d.1.stop, Stop::Collapsed { .. }) && d.1.stop.ends_by(a.minutes))
        .count();
    let minutes: f32 = done
        .iter()
        .map(|d| d.1.samples.last().map_or(0, |s| s.tick) as f32 / MINUTE as f32)
        .sum();
    let cpu: Duration = done.iter().map(|d| d.2).sum();
    println!(
        "{ended} of {} ended within {} minutes, and {forecast} more are forecast to; \
         {minutes:.0} game minutes run, {:.1?} in all, {cpu:.1?} of match time",
        done.len(),
        a.minutes,
        start.elapsed()
    );
    print_wins(&a.factions, &done);
    if let Some(dir) = &a.out {
        write_csv(dir, &a.factions, &done).unwrap_or_else(|e| eprintln!("{}: {e}", dir.display()));
    }
}

/// Prints each faction's wins: matches won and, with `--forecast`,
/// matches it is forecast to win, of those with a winner.
fn print_wins(factions: &[Faction], done: &[(u64, Outcome, Duration)]) {
    let of = |p: u8| factions[usize::from(p)];
    for f in Faction::ALL.into_iter().filter(|f| factions.contains(f)) {
        let (mut won, mut decided, mut leads, mut collapsed) = (0, 0, 0, 0);
        for (_, o, _) in done {
            match o.stop {
                Stop::Result {
                    winner: Some(w), ..
                } => {
                    decided += 1;
                    won += usize::from(of(w) == f);
                }
                Stop::Collapsed { leader, .. } => {
                    collapsed += 1;
                    leads += usize::from(of(leader) == f);
                }
                _ => {}
            }
        }
        println!(
            "wins {}: {won} of {decided} decided, {leads} of {collapsed} forecast",
            f.name()
        );
    }
}

fn describe(stop: &Stop) -> String {
    let min = |t: u32| t as f32 / MINUTE as f32;
    match *stop {
        Stop::Result {
            winner: Some(w),
            tick,
        } => format!("player {} wins at {:.1} min", w + 1, min(tick)),
        Stop::Result { winner: None, tick } => format!("draw at {:.1} min", min(tick)),
        Stop::Stalled { tick } => format!("stalled at {:.0} min", min(tick)),
        Stop::Collapsed { tick, leader } => format!(
            "player {} leads at {:.0} min, end forecast at {:.0}",
            leader + 1,
            min(tick),
            min(tick) + ai::balance::COLLAPSE_LAG as f32
        ),
        Stop::Time => "no result".into(),
    }
}

fn write_csv(
    dir: &std::path::Path,
    factions: &[Faction],
    done: &[(u64, Outcome, Duration)],
) -> std::io::Result<()> {
    let names: Vec<_> = factions.iter().map(|f| f.name()).collect();
    let names = names.join(" ");
    std::fs::create_dir_all(dir)?;
    let mut f = std::io::BufWriter::new(std::fs::File::create(dir.join("series.csv"))?);
    writeln!(
        f,
        "seed,minute,player,standing,army,base,mass_income,army_lost,base_lost,threat,commander"
    )?;
    for (seed, o, _) in done {
        for s in &o.samples {
            for (p, x) in s.players.iter().enumerate() {
                writeln!(
                    f,
                    "{seed},{},{p},{},{:.0},{:.0},{:.2},{:.0},{:.0},{:.0},{:.3}",
                    s.minute(),
                    u8::from(x.standing),
                    x.army,
                    x.base,
                    x.mass_income,
                    x.army_lost,
                    x.base_lost,
                    x.threat,
                    x.commander
                )?;
            }
        }
    }
    let mut f = std::io::BufWriter::new(std::fs::File::create(dir.join("results.csv"))?);
    writeln!(f, "seed,stop,winner,tick,wall_s,factions")?;
    for (seed, o, wall) in done {
        let (kind, winner, tick) = match o.stop {
            Stop::Result { winner, tick } => ("result", winner.map(i32::from).unwrap_or(-1), tick),
            Stop::Stalled { tick } => ("stalled", -1, tick),
            Stop::Collapsed { tick, leader } => ("collapsed", i32::from(leader), tick),
            Stop::Time => ("time", -1, o.samples.last().map_or(0, |s| s.tick)),
        };
        writeln!(
            f,
            "{seed},{kind},{winner},{tick},{:.1},{names}",
            wall.as_secs_f32()
        )?;
    }
    Ok(())
}

fn scenarios(names: &[String]) -> Result<(), String> {
    use ai::balance::scenario::{Report, run, standard};
    let all = standard();
    for n in names {
        if !all.iter().any(|s| s.name == n) {
            return Err(format!("unknown scenario {n}"));
        }
    }
    let chosen: Vec<_> = all
        .into_iter()
        .filter(|s| names.is_empty() || names.iter().any(|n| n == s.name))
        .collect();
    let start = Instant::now();
    let reports: Vec<(Report, Duration)> = std::thread::scope(|scope| {
        let runs: Vec<_> = chosen
            .iter()
            .map(|s| {
                scope.spawn(move || {
                    let pool = rayon::ThreadPoolBuilder::new()
                        .num_threads(1)
                        .build()
                        .expect("thread pool");
                    let t = Instant::now();
                    (pool.install(|| run(s)), t.elapsed())
                })
            })
            .collect();
        runs.into_iter().map(|r| r.join().expect("run")).collect()
    });
    for (s, (r, wall)) in chosen.iter().zip(&reports) {
        let left = r.left();
        println!("{}: {}", s.name, s.question);
        println!(
            "  attacker {:.0} mass, lost {:.0} ({:.0}% left); defender {:.0}, lost {:.0} \
             ({:.0}% left); exchange {:.2}; ended at {:.1} min, in {wall:.1?}",
            r.mass[0],
            r.lost[0],
            100.0 * left[0],
            r.mass[1],
            r.lost[1],
            100.0 * left[1],
            r.exchange(),
            r.tick as f32 / MINUTE as f32,
        );
    }
    println!("{} fights in {:.1?}", chosen.len(), start.elapsed());
    Ok(())
}
