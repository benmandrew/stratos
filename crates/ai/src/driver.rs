//! Runs AI players beside the simulation.
//!
//! Every [`THINK_PERIOD`] ticks, staggered by player number, each AI
//! player gets a [`Snapshot`] of its view and thinks on a worker thread.
//! Its commands are stamped for the snapshot tick plus its reaction delay
//! and enter the command log like a human player's.
//!
//! The driver waits for a pending result before the tick it is stamped
//! for, and before the player's next snapshot, so that snapshot always
//! sees the player's earlier commands in the log. The decision function is
//! a pure function of the snapshot, so the match is a pure function of
//! the seed, the setup and the human players' commands, whatever the
//! thread count or timing.

use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rayon::{ThreadPool, ThreadPoolBuilder};
use sim::{Command, CommandKind, Sim};

use crate::brain::think;
use crate::snapshot::{MapData, Snapshot};

/// AI players think on one tick in this many.
pub const THINK_PERIOD: u32 = 5;

/// How hard an AI player is: an income multiplier inside the simulation
/// and a reaction delay. Every level plays the same way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Difficulty {
    Easy,
    Normal,
    Hard,
}

impl Difficulty {
    pub const ALL: [Self; 3] = [Self::Easy, Self::Normal, Self::Hard];

    /// Multiplier on the income of the AI player's commander and
    /// producing structures.
    pub fn income_multiplier(self) -> f32 {
        match self {
            Self::Easy => 0.8,
            Self::Normal => 1.0,
            Self::Hard => 1.5,
        }
    }

    /// Ticks from a snapshot to the tick its commands apply in.
    pub fn reaction_ticks(self) -> u32 {
        match self {
            Self::Easy => 20,
            Self::Normal => 10,
            Self::Hard => 5,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Easy => "easy",
            Self::Normal => "normal",
            Self::Hard => "hard",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|d| d.name() == s)
    }

    /// The level saves and replays record: 0 easy, 1 normal, 2 hard.
    pub fn level(self) -> u8 {
        self as u8
    }

    pub fn from_level(level: u8) -> Option<Self> {
        Self::ALL.get(usize::from(level)).copied()
    }
}

/// One AI player of a match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiPlayer {
    pub player: u8,
    pub difficulty: Difficulty,
}

/// Where AI players think.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Threads {
    /// On the calling thread, at once: for tests and tools.
    Inline,
    /// On a pool of worker threads of their own, apart from the
    /// simulation's.
    Workers(usize),
}

/// Decision times of one AI player.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ThinkStats {
    pub thinks: u32,
    pub total: Duration,
    pub worst: Duration,
    pub last: Duration,
    /// Commands issued in all.
    pub commands: u64,
}

impl ThinkStats {
    pub fn mean(&self) -> Duration {
        self.total / self.thinks.max(1)
    }
}

struct Output {
    commands: Vec<CommandKind>,
    elapsed: Duration,
}

enum Result {
    Ready(Output),
    /// In a mutex only so that the driver is `Sync`; one thread uses it.
    Waiting(Mutex<Receiver<Output>>),
}

/// A think whose commands are not in the log yet.
struct Job {
    /// The tick its commands apply in.
    stamp: u32,
    result: Result,
}

struct Slot {
    ai: AiPlayer,
    job: Option<Job>,
    stats: ThinkStats,
}

/// The AI players of one match. See the module documentation.
pub struct AiDriver {
    map: Arc<MapData>,
    slots: Vec<Slot>,
    pool: Option<ThreadPool>,
}

/// Runs the decision function and times it.
fn run(snap: &Snapshot) -> Output {
    let t = Instant::now();
    let commands = think(snap);
    Output {
        commands,
        elapsed: t.elapsed(),
    }
}

impl AiDriver {
    /// Sets up AI players: their income multipliers go into the
    /// simulation, so call this before the first tick.
    ///
    /// # Panics
    ///
    /// If a worker pool cannot be built.
    pub fn new(sim: &mut Sim, players: &[AiPlayer], threads: Threads) -> Self {
        for ai in players {
            sim.set_income_multiplier(ai.player, ai.difficulty.income_multiplier());
        }
        let map = Arc::new(MapData::from_view(&sim.view_for(0)));
        let pool = match threads {
            Threads::Inline => None,
            Threads::Workers(n) => Some(
                ThreadPoolBuilder::new()
                    .num_threads(n.max(1))
                    .thread_name(|k| format!("ai-{k}"))
                    .build()
                    .expect("AI worker pool"),
            ),
        };
        Self {
            map,
            slots: players
                .iter()
                .map(|&ai| Slot {
                    ai,
                    job: None,
                    stats: ThinkStats::default(),
                })
                .collect(),
            pool,
        }
    }

    pub fn players(&self) -> impl Iterator<Item = AiPlayer> + '_ {
        self.slots.iter().map(|s| s.ai)
    }

    /// Decision times of each AI player, in setup order.
    pub fn stats(&self) -> impl Iterator<Item = (AiPlayer, ThinkStats)> + '_ {
        self.slots.iter().map(|s| (s.ai, s.stats))
    }

    /// Puts the AI players' commands for the tick the simulation runs
    /// next into its log, waiting for any still being worked out, and
    /// starts the thinks due at this tick.
    pub fn before_tick(&mut self, sim: &mut Sim) {
        let tick = sim.current_tick();
        let over = sim.match_state().result().is_some();
        for k in 0..self.slots.len() {
            let p = self.slots[k].ai.player;
            let due = (tick + u32::from(p)).is_multiple_of(THINK_PERIOD);
            if self.slots[k]
                .job
                .as_ref()
                .is_some_and(|j| j.stamp <= tick || due)
            {
                self.collect(k, sim);
            }
            if due && !over && !sim.match_state().is_defeated(p) {
                self.start(k, sim);
            }
        }
    }

    /// Waits for every pending think and puts its commands in the log
    /// now, ahead of their ticks. Call it before saving: the driver then
    /// holds nothing a save leaves out, and a new driver for the loaded
    /// game goes on exactly as this one would have.
    ///
    /// This changes nothing in the match. The commands are stamped for
    /// later ticks either way, and the only reader of the log before
    /// then is the same player's next snapshot, which the driver always
    /// makes wait for them.
    pub fn flush(&mut self, sim: &mut Sim) {
        for k in 0..self.slots.len() {
            self.collect(k, sim);
        }
    }

    /// Whether any think's commands are not in the log yet.
    pub fn has_pending(&self) -> bool {
        self.slots.iter().any(|s| s.job.is_some())
    }

    /// Waits for slot `k`'s pending think and puts its commands in the
    /// log.
    fn collect(&mut self, k: usize, sim: &mut Sim) {
        let slot = &mut self.slots[k];
        let Some(job) = slot.job.take() else {
            return;
        };
        let out = match job.result {
            Result::Ready(o) => o,
            Result::Waiting(rx) => rx
                .into_inner()
                .expect("nothing panics while holding the lock")
                .recv()
                .expect("an AI worker panicked"),
        };
        let s = &mut slot.stats;
        s.thinks += 1;
        s.total += out.elapsed;
        s.worst = s.worst.max(out.elapsed);
        s.last = out.elapsed;
        s.commands += out.commands.len() as u64;
        for (seq, kind) in out.commands.into_iter().enumerate() {
            let cmd = Command {
                tick: job.stamp,
                player: slot.ai.player,
                seq: seq as u32,
                kind,
            };
            sim.insert_command(cmd)
                .expect("AI commands are stamped for a tick still to run");
        }
    }

    /// Takes slot `k`'s snapshot and starts its think.
    fn start(&mut self, k: usize, sim: &Sim) {
        let slot = &mut self.slots[k];
        let snap = Snapshot::capture(&sim.view_for(slot.ai.player), Arc::clone(&self.map));
        let stamp = snap.tick + slot.ai.difficulty.reaction_ticks().max(1);
        let result = match &self.pool {
            None => Result::Ready(run(&snap)),
            Some(pool) => {
                let (tx, rx) = mpsc::channel();
                pool.spawn(move || {
                    // The receiver only goes away with the driver.
                    let _ = tx.send(run(&snap));
                });
                Result::Waiting(Mutex::new(rx))
            }
        };
        slot.job = Some(Job { stamp, result });
    }
}
