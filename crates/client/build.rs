//! Hashes the sources that decide a fast-forwarded scene's state, so a
//! cached scene is reused only while they are unchanged. See
//! `scene_cache` in `main.rs`.

use std::path::{Path, PathBuf};

/// Sources whose changes can change a fast-forwarded state.
const SOURCES: [&str; 4] = ["../sim/src", "../ai/src", "src/demo.rs", "src/battle.rs"];

fn files(path: &Path, out: &mut Vec<PathBuf>) {
    if path.is_dir() {
        for entry in std::fs::read_dir(path).expect("a readable folder") {
            files(&entry.expect("a folder entry").path(), out);
        }
    } else {
        out.push(path.to_owned());
    }
}

fn main() {
    let mut paths = Vec::new();
    for s in SOURCES {
        println!("cargo:rerun-if-changed={s}");
        files(Path::new(s), &mut paths);
    }
    paths.sort();
    // FNV-1a over each path and its bytes.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for p in &paths {
        let bytes = std::fs::read(p).expect("a readable source");
        for b in p.to_string_lossy().bytes().chain(bytes) {
            h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    println!("cargo:rustc-env=SCENE_SOURCE_HASH={h:016x}");
}
