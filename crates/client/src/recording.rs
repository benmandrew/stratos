//! Where matches are recorded: a file the user names, or by default a new
//! file per recording in `replays/`, named by its UTC start time. The
//! newest is also copied to `replays/latest.replay`, and only the newest
//! [`KEEP`] timestamped files are kept.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The folder recordings go to unless `--record` names a file.
pub const DIR: &str = "replays";
/// The copy of the newest recording in [`DIR`].
pub const LATEST: &str = "latest.replay";
/// Timestamped recordings kept in the folder, the new one included. At
/// 6 to 8 KB per game-minute, 50 matches of 45 minutes take about 18 MB.
pub const KEEP: usize = 50;

/// Where a match is recorded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordTo {
    /// One file, rewritten by each recording.
    File(PathBuf),
    /// A new timestamped file in this folder for each recording.
    Folder(PathBuf),
}

impl RecordTo {
    /// The default: a new file per recording in [`DIR`].
    pub fn default_folder() -> Self {
        Self::Folder(DIR.into())
    }

    /// The file for a recording that starts now. For a folder, removes
    /// the oldest timestamped files so that [`KEEP`] remain with the new
    /// one, and picks a name no file has yet.
    pub fn start(&self) -> PathBuf {
        match self {
            Self::File(path) => path.clone(),
            Self::Folder(dir) => {
                if let Err(e) = prune(dir, KEEP - 1) {
                    eprintln!("replay: cannot tidy {}: {e}", dir.display());
                }
                let secs = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                fresh_name(dir, &timestamp(secs))
            }
        }
    }

    /// Where the newest recording is copied, if anywhere.
    pub fn latest(&self) -> Option<PathBuf> {
        match self {
            Self::File(_) => None,
            Self::Folder(dir) => Some(dir.join(LATEST)),
        }
    }
}

/// `YYYYMMDD-HHMMSS` in UTC for seconds since the Unix epoch.
fn timestamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        rem / 3_600,
        rem / 60 % 60,
        rem % 60
    )
}

/// The proleptic Gregorian date of a day count from 1970-01-01, after
/// Howard Hinnant's `civil_from_days`.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// `stamp.replay` in `dir`, or `stamp-2.replay` and so on if taken.
fn fresh_name(dir: &Path, stamp: &str) -> PathBuf {
    let mut path = dir.join(format!("{stamp}.replay"));
    let mut k = 2;
    while path.exists() {
        path = dir.join(format!("{stamp}-{k}.replay"));
        k += 1;
    }
    path
}

/// Whether a file name is one [`RecordTo::start`] gives:
/// `YYYYMMDD-HHMMSS.replay`, perhaps with a `-N` suffix.
fn is_timestamped(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".replay") else {
        return false;
    };
    let b = stem.as_bytes();
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    b.len() >= 15
        && digits(0..8)
        && b[8] == b'-'
        && digits(9..15)
        && (b.len() == 15 || (b[15] == b'-' && b.len() > 16 && digits(16..b.len())))
}

/// Removes the oldest timestamped recordings in `dir` beyond the newest
/// `keep`. Other files are left alone; a missing folder is no error.
fn prune(dir: &Path, keep: usize) -> std::io::Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut names: Vec<String> = entries
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| is_timestamped(n))
        .collect();
    // Same-second suffixes sort after their plain name by length first.
    names.sort_by(|a, b| (&a[..15], a.len(), a).cmp(&(&b[..15], b.len(), b)));
    let excess = names.len().saturating_sub(keep);
    for n in &names[..excess] {
        std::fs::remove_file(dir.join(n))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_are_utc_dates() {
        assert_eq!(timestamp(0), "19700101-000000");
        assert_eq!(timestamp(951_782_400), "20000229-000000");
        assert_eq!(timestamp(1_796_596_373), "20261206-223253");
        assert_eq!(timestamp(4_107_542_399), "21000228-235959");
    }

    #[test]
    fn names_are_recognised() {
        assert!(is_timestamped("20261206-224253.replay"));
        assert!(is_timestamped("20261206-224253-12.replay"));
        assert!(!is_timestamped("latest.replay"));
        assert!(!is_timestamped("20261206-224253.save"));
        assert!(!is_timestamped("20261206-224253-.replay"));
        assert!(!is_timestamped("2026120-224253.replay"));
        assert!(!is_timestamped("ai-2p-10km.replay"));
    }

    #[test]
    fn each_recording_gets_a_new_file_and_old_ones_are_pruned() {
        let dir = std::env::temp_dir().join(format!("stratos-recording-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let to = RecordTo::Folder(dir.clone());
        assert_eq!(to.latest(), Some(dir.join(LATEST)));
        std::fs::create_dir_all(&dir).unwrap();
        for k in 0..KEEP + 5 {
            std::fs::write(dir.join(format!("20200101-{:06}.replay", k)), b"x").unwrap();
        }
        std::fs::write(dir.join("20200101-000000-2.replay"), b"x").unwrap();
        std::fs::write(dir.join(LATEST), b"x").unwrap();
        std::fs::write(dir.join("mine.replay"), b"x").unwrap();
        let a = to.start();
        std::fs::write(&a, b"x").unwrap();
        let b = to.start();
        assert_ne!(
            a, b,
            "a second recording in the same second gets its own file"
        );
        std::fs::write(&b, b"x").unwrap();
        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        std::fs::remove_dir_all(&dir).ok();
        assert!(left.contains(&LATEST.to_owned()) && left.contains(&"mine.replay".to_owned()));
        let stamped: Vec<_> = left.iter().filter(|n| is_timestamped(n)).collect();
        assert_eq!(stamped.len(), KEEP, "{left:?}");
        assert!(!left.contains(&"20200101-000000.replay".to_owned()));
        assert!(!left.contains(&"20200101-000000-2.replay".to_owned()));
        assert_eq!(
            RecordTo::File("x.replay".into()).start(),
            PathBuf::from("x.replay")
        );
    }
}
