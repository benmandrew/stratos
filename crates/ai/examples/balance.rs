//! Balance measurements without a window: many AI matches in parallel.
//!
//! `cargo run --release -p ai --example balance -- sweep [--seeds LIST]
//! [--km K] [--minutes M] [--difficulty LIST] [--factions LIST] [--jobs N]
//! [--stop-stalls] [--forecast] [--both] [--verdict] [--out DIR]`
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
//!   start than the other, so run a mixed pairing with `--both`.
//! - `--both`: run each seed twice, the second time with the list of
//!   factions reversed, one after the other in a single queue.
//! - `--verdict`: for two factions, stop the sweep once the results show
//!   that the pairing is outside 45 to 55% wins (`ai::balance::Verdict`).
//!   A pairing close to even runs every seed.
//! - `--jobs N`: matches at once, each on one thread (default: the
//!   available cores).
//! - `--stop-stalls`: stop a match once `ai::balance::stalled` says that it
//!   will not end in time. The rule was fitted before bombers raided
//!   commanders, and now stops a third of the matches that would end, so
//!   do not count decided matches with it.
//! - `--no-stop`: what a sweep does by default; older tools pass it.
//! - `--forecast`: also stop a match once one army has collapsed
//!   (`ai::balance::collapsed`), and count it as ending 12 minutes later.
//!   This saves more time but misses matches whose leader cannot finish.
//! - `--out DIR`: write `series.csv` (each player's state every game
//!   minute) and `results.csv` (how each match stopped) to DIR.
//!
//! A sweep of two players counts what finished the losing commanders: land
//! units, aircraft, or long-range guns.
//!
//! A sweep ends with how the armies moved (`ai::balance::march`): the share
//! of units stuck, and of marching units with no company.
//!
//! Each match runs on one thread with its AI inline and no state hash, so
//! a sweep keeps every core busy. Results do not depend on `--jobs`:
//! `--verdict` reads them in the order of the queue, and drops the matches
//! after the one that settled it.
//!
//! `cargo run --release -p ai --example balance -- scenarios [NAME...]`
//! runs the standard set-piece fights of `ai::balance::scenario`, or the
//! named ones, in parallel, and prints the mass each side lost.

#![forbid(unsafe_code)]

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ai::balance::march::Marches;
use ai::balance::{Finish, MINUTE, MatchSpec, Outcome, Stop, Verdict, play_out_until};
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
    both: bool,
    verdict: bool,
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
        stop: false,
        forecast: false,
        both: false,
        verdict: false,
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
            "--stop-stalls" => a.stop = true,
            "--no-stop" => a.stop = false,
            "--forecast" => a.forecast = true,
            "--both" => a.both = true,
            "--verdict" => a.verdict = true,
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
    if a.verdict && (a.factions.len() != 2 || a.factions[0] == a.factions[1]) {
        return Err("--verdict needs two players of different factions".into());
    }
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

/// One match of a sweep.
struct Run {
    seed: u64,
    ais: Vec<AiPlayer>,
    factions: Vec<Faction>,
}

/// A match that ran to its stop.
struct Done {
    /// Its place in the queue.
    k: usize,
    seed: u64,
    factions: Vec<Faction>,
    outcome: Outcome,
    wall: Duration,
}

/// The matches of a sweep, in order. With `--both`, each seed is followed
/// by the same seed with the players' places reversed.
fn queue(a: &Sweep) -> Vec<Run> {
    let run = |seed, swap: bool| {
        let (mut difficulty, mut factions) = (a.difficulty.clone(), a.factions.clone());
        if swap {
            difficulty.reverse();
            factions.reverse();
        }
        let ais = (0u8..)
            .zip(difficulty)
            .map(|(player, difficulty)| AiPlayer { player, difficulty })
            .collect();
        Run {
            seed,
            ais,
            factions,
        }
    };
    let orders: &[bool] = if a.both { &[false, true] } else { &[false] };
    (a.seeds.iter())
        .flat_map(|&seed| orders.iter().map(move |&swap| run(seed, swap)))
        .collect()
}

/// The first match of the queue after which the results settle that
/// `first` wins too many or too few, reading only the matches that every
/// earlier match has joined, and what they settle. `done` is in order.
fn settled(done: &[Done], first: Faction) -> Option<(usize, Verdict)> {
    let (mut won, mut decided) = (0, 0);
    for (k, d) in done.iter().enumerate() {
        if d.k != k {
            return None;
        }
        if let Stop::Result {
            winner: Some(w), ..
        } = d.outcome.stop
        {
            decided += 1;
            won += u32::from(d.factions[usize::from(w)] == first);
            let v = Verdict::of(won, decided);
            if v != Verdict::Open {
                return Some((k, v));
            }
        }
    }
    None
}

fn sweep(a: &Sweep) {
    let names: Vec<_> = a
        .difficulty
        .iter()
        .zip(&a.factions)
        .map(|(d, f)| format!("{} {}", d.name(), f.name()))
        .collect();
    let runs = queue(a);
    let jobs = a.jobs.min(runs.len());
    println!(
        "{} on a {} km map, {} seeds{}, up to {} minutes, {jobs} at once",
        names.join(" against "),
        a.km,
        a.seeds.len(),
        if a.both { " in both orders" } else { "" },
        a.minutes,
    );
    let next = AtomicUsize::new(0);
    let cancel = AtomicBool::new(false);
    let done: Mutex<Vec<Done>> = Mutex::new(Vec::new());
    let start = Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..jobs {
            scope.spawn(|| {
                let pool = rayon::ThreadPoolBuilder::new()
                    .num_threads(1)
                    .build()
                    .expect("thread pool");
                while !cancel.load(Ordering::Relaxed) {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some(run) = runs.get(k) else {
                        break;
                    };
                    let spec = MatchSpec {
                        seed: run.seed,
                        km: a.km,
                        ais: run.ais.clone(),
                        factions: run.factions.clone(),
                        minutes: a.minutes,
                        stop_stalls: a.stop,
                        forecast: a.forecast,
                    };
                    let t = Instant::now();
                    let Some(outcome) = pool.install(|| play_out_until(&spec, &cancel)) else {
                        break;
                    };
                    let d = Done {
                        k,
                        seed: run.seed,
                        factions: run.factions.clone(),
                        outcome,
                        wall: t.elapsed(),
                    };
                    println!("  {}", row(&d));
                    let mut done = done.lock().expect("results");
                    let at = done.partition_point(|x| x.k < k);
                    done.insert(at, d);
                    if a.verdict && settled(&done, a.factions[0]).is_some() {
                        cancel.store(true, Ordering::Relaxed);
                    }
                }
            });
        }
    });
    let mut done = done.into_inner().expect("results");
    let verdict = (a.verdict).then(|| settled(&done, a.factions[0]));
    if let Some(Some((k, _))) = verdict {
        done.truncate(k + 1);
    }
    println!("\nseed  {:48}  wall", "stop");
    for d in &done {
        println!("{}", row(d));
    }
    let ended = done
        .iter()
        .filter(|d| matches!(d.outcome.stop, Stop::Result { .. }))
        .count();
    let forecast = done
        .iter()
        .filter(|d| {
            matches!(d.outcome.stop, Stop::Collapsed { .. }) && d.outcome.stop.ends_by(a.minutes)
        })
        .count();
    let minutes: f32 = done
        .iter()
        .map(|d| d.outcome.samples.last().map_or(0, |s| s.tick) as f32 / MINUTE as f32)
        .sum();
    let cpu: Duration = done.iter().map(|d| d.wall).sum();
    println!(
        "{ended} of {} ended within {} minutes, and {forecast} more are forecast to; \
         {minutes:.0} game minutes run, {:.1?} in all, {cpu:.1?} of match time",
        done.len(),
        a.minutes,
        start.elapsed()
    );
    print_wins(&a.factions, &done);
    if a.factions.len() == 2 {
        let by = |f: Finish| done.iter().filter(|d| d.outcome.finish == Some(f)).count();
        println!(
            "finished by land units {}, by aircraft {}, from afar {}",
            by(Finish::Land),
            by(Finish::Air),
            by(Finish::Far)
        );
    }
    if let Some(v) = verdict {
        let name = a.factions[0].name();
        match v {
            Some((k, Verdict::Over)) => {
                println!("verdict: {name} wins too many, settled by match {}", k + 1);
            }
            Some((k, _)) => println!("verdict: {name} wins too few, settled by match {}", k + 1),
            None => println!("verdict: open; not shown to be outside 45 to 55%"),
        }
    }
    let mut marches = Marches::default();
    done.iter().for_each(|d| marches.add(&d.outcome.marches));
    println!("{marches}");
    if let Some(dir) = &a.out {
        write_csv(dir, &done).unwrap_or_else(|e| eprintln!("{}: {e}", dir.display()));
    }
}

/// Prints each faction's wins: matches won and, with `--forecast`,
/// matches it is forecast to win, of those with a winner.
fn print_wins(factions: &[Faction], done: &[Done]) {
    for f in Faction::ALL.into_iter().filter(|f| factions.contains(f)) {
        let (mut won, mut decided, mut leads, mut collapsed) = (0, 0, 0, 0);
        for d in done {
            let of = |p: u8| d.factions[usize::from(p)];
            match d.outcome.stop {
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

/// A match as one line: its seed, factions if they differ, stop and time.
fn row(d: &Done) -> String {
    let mut stop = describe(&d.outcome.stop);
    if let Stop::Result {
        winner: Some(w), ..
    } = d.outcome.stop
        && d.factions.iter().any(|f| *f != d.factions[0])
    {
        stop = format!("{stop}, {}", d.factions[usize::from(w)].name());
    }
    format!("{:4}  {stop:48}  {:5.1?}", d.seed, d.wall)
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

fn write_csv(dir: &std::path::Path, done: &[Done]) -> std::io::Result<()> {
    let names = |d: &Done| {
        let names: Vec<_> = d.factions.iter().map(|f| f.name()).collect();
        names.join(" ")
    };
    std::fs::create_dir_all(dir)?;
    let mut f = std::io::BufWriter::new(std::fs::File::create(dir.join("series.csv"))?);
    writeln!(
        f,
        "seed,minute,player,standing,army,base,mass_income,army_lost,base_lost,threat,commander,\
         factions"
    )?;
    for d in done {
        for s in &d.outcome.samples {
            for (p, x) in s.players.iter().enumerate() {
                writeln!(
                    f,
                    "{},{},{p},{},{:.0},{:.0},{:.2},{:.0},{:.0},{:.0},{:.3},{}",
                    d.seed,
                    s.minute(),
                    u8::from(x.standing),
                    x.army,
                    x.base,
                    x.mass_income,
                    x.army_lost,
                    x.base_lost,
                    x.threat,
                    x.commander,
                    names(d)
                )?;
            }
        }
    }
    let mut f = std::io::BufWriter::new(std::fs::File::create(dir.join("results.csv"))?);
    writeln!(f, "seed,stop,winner,tick,wall_s,hash,factions,finish")?;
    for d in done {
        let o = &d.outcome;
        let (kind, winner, tick) = match o.stop {
            Stop::Result { winner, tick } => ("result", winner.map(i32::from).unwrap_or(-1), tick),
            Stop::Stalled { tick } => ("stalled", -1, tick),
            Stop::Collapsed { tick, leader } => ("collapsed", i32::from(leader), tick),
            Stop::Time => ("time", -1, o.samples.last().map_or(0, |s| s.tick)),
        };
        writeln!(
            f,
            "{},{kind},{winner},{tick},{:.1},{:016x},{},{}",
            d.seed,
            d.wall.as_secs_f32(),
            o.hash,
            names(d),
            o.finish.map_or("", Finish::name)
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
