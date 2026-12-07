//! Skips a long test that the same test binary has already passed.
//!
//! The simulation and the AI are deterministic, and the long tests read
//! nothing from outside their binary, so a binary that passed a test once
//! passes it again. [`once`] keys a pass on a hash of the running
//! executable's bytes, which covers the sources of every crate built into
//! it, the dependencies, the compiler and the profile. A change to any of
//! them gives a new binary and runs the test again; a change elsewhere,
//! such as in the client or the docs, leaves the binary as it was.
//!
//! Passes are recorded in `target/test-cache/`, in one file per test and
//! binary that holds the summary the test returned. Failures are never
//! recorded. Each test keeps the passes of its newest few binaries, so
//! runs under two profiles do not evict each other.
//! Set `STRATOS_TEST_CACHE=off` to run every test, as CI does.

#![forbid(unsafe_code)]

use std::hash::Hasher;
use std::io::Read;
use std::path::PathBuf;
use std::sync::OnceLock;

// Linked only for its dependency features; see crates/workspace-hack.
use workspace_hack as _;

/// Runs `test` unless this binary has passed `name` before; on a pass,
/// records it with the summary `test` returns. A recorded pass prints its
/// summary again and returns at once.
pub fn once(name: &str, test: impl FnOnce() -> String) {
    let entry = entry(name);
    if let Some(path) = &entry
        && let Ok(summary) = std::fs::read_to_string(path)
    {
        println!("{name}: passed before by this binary ({})", path.display());
        print!("{summary}");
        return;
    }
    let summary = test();
    if let Some(path) = entry {
        record(&path, name, &summary);
    }
}

/// The file that records a pass of `name` by this binary, or `None` with
/// the cache turned off or the binary unreadable.
fn entry(name: &str) -> Option<PathBuf> {
    if std::env::var("STRATOS_TEST_CACHE").is_ok_and(|v| v == "off") {
        return None;
    }
    let (dir, key) = binary()?;
    Some(dir.join(format!("{name}-{key:016x}")))
}

/// The cache folder and this executable's hash, computed once per
/// process.
fn binary() -> Option<(PathBuf, u64)> {
    static BINARY: OnceLock<Option<(PathBuf, u64)>> = OnceLock::new();
    BINARY
        .get_or_init(|| {
            let exe = std::env::current_exe().ok()?;
            // The target folder, which Cargo marks with `CACHEDIR.TAG`.
            let target = exe
                .ancestors()
                .find(|d| d.join("CACHEDIR.TAG").is_file())
                .or(exe.parent())?;
            let dir = target.join("test-cache");
            let mut file = std::fs::File::open(&exe).ok()?;
            let mut h = std::hash::DefaultHasher::new();
            let mut buf = vec![0; 1 << 20];
            loop {
                let n = file.read(&mut buf).ok()?;
                if n == 0 {
                    break;
                }
                h.write(&buf[..n]);
            }
            Some((dir, h.finish()))
        })
        .clone()
}

/// Passes of one test kept for other binaries, such as another profile's.
const KEEP: usize = 3;

/// Writes the pass, and removes all but the newest [`KEEP`] passes of
/// `name` by other binaries. Errors are ignored: a missing record only
/// runs the test again.
fn record(path: &PathBuf, name: &str, summary: &str) {
    let Some(dir) = path.parent() else {
        return;
    };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        let prefix = format!("{name}-");
        // The key is 16 hex digits, so `a` does not match `a_b-…`.
        let mut old: Vec<_> = entries
            .flatten()
            .filter(|e| {
                let file = e.file_name();
                let file = file.to_string_lossy();
                file.len() == prefix.len() + 16 && file.starts_with(&prefix)
            })
            .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
            .collect();
        old.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));
        for (_, p) in old.iter().skip(KEEP) {
            let _ = std::fs::remove_file(p);
        }
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    if std::fs::write(&tmp, summary).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_pass_is_recorded_and_reused() {
        let name = format!("probe_{}", std::process::id());
        if entry(&name).is_none() {
            return; // The cache is off.
        }
        let runs = Cell::new(0);
        let run = || {
            once(&name, || {
                runs.set(runs.get() + 1);
                "summary\n".into()
            })
        };
        run();
        let path = entry(&name).expect("a cache entry");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "summary\n");
        run();
        assert_eq!(runs.get(), 1, "the second call reuses the pass");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_failure_is_not_recorded() {
        let name = format!("failing_{}", std::process::id());
        if entry(&name).is_none() {
            return;
        }
        let failed = std::panic::catch_unwind(|| once(&name, || panic!("fails")));
        assert!(failed.is_err());
        assert!(!entry(&name).unwrap().exists());
    }
}
