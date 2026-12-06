//! Plays replay files back without a window, AI or script, and checks
//! each against its hash trail.
//!
//! `cargo run --release -p sim --bin replay-check -- [--quiet] PATH...`
//!
//! For each file it prints the ticks run, the final state hash, and
//! either `ok` or the first tick whose hash differs from the recording.
//! The last line for each file, `final NAME HASH`, is meant for
//! comparing builds. The exit code is 0 if every replay matched, 1 if any
//! diverged, and 2 if a file could not be read.

#![forbid(unsafe_code)]

use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use sim::{Playback, Replay};

fn check(path: &Path, quiet: bool) -> Result<bool, String> {
    let t = Instant::now();
    let replay = Replay::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let ticks = replay.ticks();
    let commands = replay.commands.len();
    let mut playback =
        Playback::with_snapshots(replay, 0).map_err(|e| format!("{}: {e}", path.display()))?;
    if !quiet {
        let info = playback.info();
        println!(
            "{}: {} - ticks {}..{}, {commands} commands, loaded in {:.2?}",
            path.display(),
            if info.label.is_empty() {
                "unlabelled"
            } else {
                &info.label
            },
            playback.replay().start_tick,
            playback.replay().end_tick,
            t.elapsed()
        );
    }
    let t = Instant::now();
    let report = playback.run_to_end();
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    if !quiet {
        println!(
            "  {ticks} ticks in {:.2?}; final hash {:016x}, recorded {:016x}",
            t.elapsed(),
            report.final_hash,
            report.expected_final
        );
        match report.divergence {
            Some(d) => println!("  DIVERGED: {d}"),
            None if report.ok() => println!("  ok"),
            None => println!("  DIVERGED: final hash differs"),
        }
    }
    println!("final {name} {:016x}", report.final_hash);
    Ok(report.ok())
}

fn main() -> ExitCode {
    let mut quiet = false;
    let mut paths = Vec::new();
    for a in std::env::args().skip(1) {
        match a.as_str() {
            "-q" | "--quiet" => quiet = true,
            "-h" | "--help" => {
                println!("Usage: replay-check [--quiet] PATH...");
                return ExitCode::SUCCESS;
            }
            _ => paths.push(a),
        }
    }
    if paths.is_empty() {
        eprintln!("Usage: replay-check [--quiet] PATH...");
        return ExitCode::from(2);
    }
    let mut diverged = false;
    for p in &paths {
        match check(Path::new(p), quiet) {
            Ok(ok) => diverged |= !ok,
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::from(2);
            }
        }
    }
    if diverged {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}
