//! Replays: a starting save, every command after it, and a hash trail.
//!
//! A replay file is framed like a save (magic `STRGRPLY`, version,
//! balance fingerprint, length, body, checksum). The body holds:
//!
//! - the save the replay starts from, whole: a match from its first tick
//!   starts from a save taken before tick 0, which holds the setup (seed,
//!   map spec, income multipliers, the commanders still to spawn) and who
//!   plays each side;
//! - the first and end ticks, and the state hash at the end;
//! - the low 32 bits of the state hash of every tick in between, the
//!   *trail*;
//! - every command applied in those ticks, AI commands included, in log
//!   order.
//!
//! Playing back loads the save and feeds the logged commands tick by
//! tick. It runs no AI and no script. Each tick's hash is checked against
//! the trail, and the first tick that differs is reported.

use std::path::Path;

use crate::codec::{Persist, Reader, Writer};
use crate::commands::{Command, CommandLog};
use crate::save::{LoadError, SaveInfo, frame, get_commands, put_commands, unframe};
use crate::sim::Sim;

/// The first bytes of every replay file.
pub const REPLAY_MAGIC: [u8; 8] = *b"STRGRPLY";

/// The replay format version. Files of another version are refused.
pub const REPLAY_VERSION: u32 = 3;

/// Ticks between the saves a [`Playback`] keeps for seeking back, unless
/// set otherwise.
pub const SNAPSHOT_PERIOD: u32 = 600;

/// Deflate level for the saves a [`Playback`] keeps: the fastest.
const SNAPSHOT_LEVEL: u8 = 1;

/// A save kept for seeking back, deflated.
struct Snapshot {
    tick: u32,
    deflated: Vec<u8>,
    /// Bytes of the save.
    len: usize,
}

impl Snapshot {
    fn new(tick: u32, save: &[u8]) -> Self {
        Self {
            tick,
            deflated: miniz_oxide::deflate::compress_to_vec(save, SNAPSHOT_LEVEL),
            len: save.len(),
        }
    }

    fn save(&self) -> Result<Vec<u8>, LoadError> {
        miniz_oxide::inflate::decompress_to_vec_with_limit(&self.deflated, self.len)
            .map_err(|e| LoadError::Invalid(format!("a kept snapshot does not inflate: {e}")))
    }
}

/// A recorded match, or part of one. See the module documentation.
#[derive(Clone, Debug)]
pub struct Replay {
    /// The save the replay starts from.
    pub start: Vec<u8>,
    /// The tick of the starting save: the first tick the replay runs.
    pub start_tick: u32,
    /// The tick after the last one recorded.
    pub end_tick: u32,
    /// The state hash at `end_tick`, after the last tick recorded, as
    /// [`Sim::state_hash`] gives it.
    pub final_hash: u64,
    /// The low 32 bits of the hash [`Sim::tick`] returned for each tick
    /// from `start_tick` on.
    pub trail: Vec<u32>,
    /// The commands of ticks `start_tick..end_tick`, in log order.
    pub commands: Vec<Command>,
}

impl Replay {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.blob(&self.start);
        w.u32(self.start_tick);
        w.u32(self.end_tick);
        w.u64(self.final_hash);
        self.trail.put(&mut w);
        put_commands(&self.commands, &mut w);
        frame(REPLAY_MAGIC, REPLAY_VERSION, &w.buf)
    }

    /// Decodes a replay file and checks that its parts agree. The starting
    /// save is checked when a [`Playback`] loads it.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, LoadError> {
        let body = unframe(bytes, REPLAY_MAGIC, REPLAY_VERSION)?;
        let mut r = Reader::new(body);
        let start = r.blob()?.to_vec();
        let start_tick = r.u32()?;
        let end_tick = r.u32()?;
        let final_hash = r.u64()?;
        let trail = Vec::<u32>::get(&mut r)?;
        let commands = get_commands(&mut r)?;
        if r.remaining() != 0 {
            return Err(r.error("bytes left over after the commands").into());
        }
        if end_tick < start_tick || trail.len() as u64 != u64::from(end_tick - start_tick) {
            return Err(LoadError::Invalid(format!(
                "a trail of {} hashes for ticks {start_tick}..{end_tick}",
                trail.len()
            )));
        }
        let in_range = commands
            .iter()
            .all(|c| (start_tick..end_tick).contains(&c.tick));
        let sorted = commands
            .windows(2)
            .all(|w| w[0].sort_key() <= w[1].sort_key());
        if !in_range || !sorted {
            return Err(LoadError::Invalid(
                "commands out of order or outside the recorded ticks".into(),
            ));
        }
        Ok(Self {
            start,
            start_tick,
            end_tick,
            final_hash,
            trail,
            commands,
        })
    }

    pub fn read(path: impl AsRef<Path>) -> Result<Self, LoadError> {
        Self::from_bytes(&std::fs::read(path)?)
    }

    /// Writes the file through a temporary file and a rename, so a crash
    /// never leaves half a replay.
    pub fn write(&self, path: impl AsRef<Path>) -> std::io::Result<()> {
        write_atomic(path.as_ref(), &self.to_bytes())
    }

    /// Ticks recorded.
    pub fn ticks(&self) -> u32 {
        self.end_tick - self.start_tick
    }
}

/// Writes `bytes` to `path` through a temporary file beside it, creating
/// the directory if needed.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

/// Records a replay while a match runs: a save at the start, then each
/// tick's hash. The commands are taken from the simulation's log when the
/// replay is made.
#[derive(Clone, Debug)]
pub struct Recorder {
    start: Vec<u8>,
    start_tick: u32,
    trail: Vec<u32>,
}

impl Recorder {
    /// Starts recording from the simulation's current state. Call it
    /// before the first tick to record a whole match, or after loading a
    /// save to record from there.
    pub fn new(sim: &Sim, info: &SaveInfo) -> Self {
        Self {
            start: sim.save(info),
            start_tick: sim.current_tick(),
            trail: Vec::new(),
        }
    }

    /// Records the hash [`Sim::tick`] returned, for the tick just run.
    ///
    /// # Panics
    ///
    /// If a tick was run without being recorded.
    pub fn record(&mut self, sim: &Sim, hash: u64) {
        assert_eq!(
            sim.current_tick(),
            self.start_tick + self.trail.len() as u32 + 1,
            "every tick is recorded"
        );
        self.trail.push(hash as u32);
    }

    pub fn start_tick(&self) -> u32 {
        self.start_tick
    }

    /// The replay so far: from the start to the last tick recorded.
    ///
    /// # Panics
    ///
    /// If `sim` has run ticks that were not recorded.
    pub fn replay(&self, sim: &Sim) -> Replay {
        let end_tick = self.start_tick + self.trail.len() as u32;
        assert_eq!(sim.current_tick(), end_tick, "every tick is recorded");
        let commands = sim
            .log()
            .as_slice()
            .iter()
            .filter(|c| (self.start_tick..end_tick).contains(&c.tick))
            .cloned()
            .collect();
        Replay {
            start: self.start.clone(),
            start_tick: self.start_tick,
            end_tick,
            final_hash: sim.state_hash(),
            trail: self.trail.clone(),
            commands,
        }
    }
}

/// The first tick whose hash differs from the replay's trail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Divergence {
    pub tick: u32,
    /// The low 32 bits of the recorded hash.
    pub expected: u32,
    /// The low 32 bits of the hash this build computed.
    pub found: u32,
}

impl std::fmt::Display for Divergence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "diverged at tick {}: recorded hash {:08x}, computed {:08x}",
            self.tick, self.expected, self.found
        )
    }
}

/// The outcome of playing a replay to its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplayCheck {
    pub start_tick: u32,
    pub end_tick: u32,
    /// The state hash after the last tick, as computed.
    pub final_hash: u64,
    /// The state hash after the last tick, as recorded.
    pub expected_final: u64,
    pub divergence: Option<Divergence>,
}

impl ReplayCheck {
    /// Whether every tick matched the trail and the final hash matched.
    pub fn ok(&self) -> bool {
        self.divergence.is_none() && self.final_hash == self.expected_final
    }
}

/// Plays a replay back: loads its starting save and feeds its commands
/// tick by tick, checking each tick's hash against the trail. Keeps a
/// deflated save every so often on the way, to seek back.
pub struct Playback {
    replay: Replay,
    sim: Sim,
    info: SaveInfo,
    /// Index of the next command to feed.
    next: usize,
    divergence: Option<Divergence>,
    /// Saves taken on the way, by tick, for seeking back.
    snapshots: Vec<Snapshot>,
    snapshot_period: u32,
}

impl Playback {
    /// Loads the replay's starting save. Keeps a save every
    /// [`SNAPSHOT_PERIOD`] ticks for seeking back.
    pub fn new(replay: Replay) -> Result<Self, LoadError> {
        Self::with_snapshots(replay, SNAPSHOT_PERIOD)
    }

    /// As [`new`](Self::new), keeping a save every `period` ticks; 0 keeps
    /// none, so seeking back restarts from the beginning.
    pub fn with_snapshots(replay: Replay, period: u32) -> Result<Self, LoadError> {
        let (mut sim, info) = Sim::load(&replay.start, None)?;
        if sim.current_tick() != replay.start_tick {
            return Err(LoadError::Invalid(format!(
                "the replay starts at tick {}, its save at tick {}",
                replay.start_tick,
                sim.current_tick()
            )));
        }
        // The replay's own commands stand in for those pending in the
        // save.
        sim.log = CommandLog::new();
        Ok(Self {
            replay,
            sim,
            info,
            next: 0,
            divergence: None,
            snapshots: Vec::new(),
            snapshot_period: period,
        })
    }

    pub fn sim(&self) -> &Sim {
        &self.sim
    }

    pub fn replay(&self) -> &Replay {
        &self.replay
    }

    /// Exchanges the playback's simulation with `sim`, for a viewer that
    /// keeps the simulation it shows in its own place. Swap back before
    /// the next call to [`step`](Self::step), [`seek`](Self::seek) or
    /// [`at_end`](Self::at_end).
    pub fn swap_sim(&mut self, sim: &mut Sim) {
        std::mem::swap(&mut self.sim, sim);
    }

    /// Who played each side, from the starting save.
    pub fn info(&self) -> &SaveInfo {
        &self.info
    }

    pub fn at_end(&self) -> bool {
        self.sim.current_tick() >= self.replay.end_tick
    }

    /// The first tick that differed from the trail, if any so far.
    pub fn divergence(&self) -> Option<Divergence> {
        self.divergence
    }

    /// Runs the next tick, unless the replay is over, and returns its
    /// hash.
    pub fn step(&mut self) -> Option<u64> {
        if self.at_end() {
            return None;
        }
        let tick = self.sim.current_tick();
        let k = tick - self.replay.start_tick;
        if self.snapshot_period > 0
            && k.is_multiple_of(self.snapshot_period)
            && self.snapshots.last().is_none_or(|s| s.tick < tick)
        {
            let save = self.sim.save(&self.info);
            self.snapshots.push(Snapshot::new(tick, &save));
        }
        let cmds = &self.replay.commands;
        while self.next < cmds.len() && cmds[self.next].tick == tick {
            self.sim
                .insert_command(cmds[self.next].clone())
                .expect("replay commands are fed before their tick");
            self.next += 1;
        }
        let hash = self.sim.tick();
        let expected = self.replay.trail[k as usize];
        let mut found = hash as u32;
        if self.at_end() && found == expected && self.sim.state_hash() != self.replay.final_hash {
            // The low half of the last tick's hash matched, the full
            // final hash does not.
            found = !expected;
        }
        if found != expected && self.divergence.is_none_or(|d| d.tick > tick) {
            self.divergence = Some(Divergence {
                tick,
                expected,
                found,
            });
        }
        Some(hash)
    }

    /// Moves to `tick`, clamped to the replay: forward by running ticks,
    /// back by loading the latest save at or before it and running on
    /// from there.
    pub fn seek(&mut self, tick: u32) -> Result<(), LoadError> {
        let tick = tick.clamp(self.replay.start_tick, self.replay.end_tick);
        if tick < self.sim.current_tick() {
            let k = self.snapshots.partition_point(|s| s.tick <= tick);
            let (sim, _) = match k.checked_sub(1) {
                Some(k) => Sim::load(&self.snapshots[k].save()?, Some(&self.sim))?,
                None => Sim::load(&self.replay.start, Some(&self.sim))?,
            };
            self.sim = sim;
            self.sim.log = CommandLog::new();
            let now = self.sim.current_tick();
            self.next = self.replay.commands.partition_point(|c| c.tick < now);
        }
        while self.sim.current_tick() < tick {
            self.step();
        }
        Ok(())
    }

    /// The snapshots kept for seeking back: how many, and the bytes they
    /// take, deflated.
    pub fn snapshot_memory(&self) -> (usize, usize) {
        let bytes = self.snapshots.iter().map(|s| s.deflated.len()).sum();
        (self.snapshots.len(), bytes)
    }

    /// Plays the rest of the replay and reports how it compared.
    pub fn run_to_end(&mut self) -> ReplayCheck {
        while self.step().is_some() {}
        ReplayCheck {
            start_tick: self.replay.start_tick,
            end_tick: self.replay.end_tick,
            final_hash: self.sim.state_hash(),
            expected_final: self.replay.final_hash,
            divergence: self.divergence,
        }
    }
}
