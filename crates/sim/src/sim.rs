//! The simulation state and its tick loop.

use std::sync::Arc;

use rayon::prelude::*;

use crate::commands::{Command, CommandKind, CommandLog, LateCommand};
use crate::events::{Event, EventKind, EventQueue};
use crate::hash::StateHasher;
use crate::heightmap::{Heightmap, METRES_PER_UNIT};
use crate::math::{Vec2, Vec3};
use crate::rng::{self, rand_f32};
use crate::units::{EntityId, NewUnit, Units};

/// Ticks per second.
pub const TICK_RATE_HZ: u32 = 10;

/// Simulated time per tick, in seconds.
pub const TICK_SECONDS: f32 = 1.0 / TICK_RATE_HZ as f32;

/// Rows per `rayon` task in the movement phase. Small enough to split
/// 16,000 units across many cores, large enough to keep overhead low.
const MOVE_MIN_LEN: usize = 256;

/// Placeholder speed range for spawned units, in metres per second.
const SPAWN_SPEED_MIN: f32 = 5.0;
const SPAWN_SPEED_RANGE: f32 = 10.0;

/// Running totals, kept as part of the state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub spawned: u64,
    pub died: u64,
}

/// A deterministic simulation: the same seed, heightmap and command log
/// give the same state hash every tick, on any thread count or platform.
#[derive(Clone, Debug)]
pub struct Sim {
    seed: u64,
    /// The next tick to run.
    tick: u32,
    heightmap: Arc<Heightmap>,
    units: Units,
    log: CommandLog,
    events: EventQueue,
    /// Scratch space for phase 6, kept to reuse its allocation.
    sorted_events: Vec<Event>,
    next_entity_id: u64,
    stats: Stats,
}

impl Sim {
    pub fn new(seed: u64, heightmap: Arc<Heightmap>) -> Self {
        Self {
            seed,
            tick: 0,
            heightmap,
            units: Units::new(),
            log: CommandLog::new(),
            events: EventQueue::new(),
            sorted_events: Vec::new(),
            next_entity_id: 0,
            stats: Stats::default(),
        }
    }

    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// The next tick to run. Equals the number of ticks run so far.
    pub fn current_tick(&self) -> u32 {
        self.tick
    }

    pub fn heightmap(&self) -> &Heightmap {
        &self.heightmap
    }

    pub fn units(&self) -> &Units {
        &self.units
    }

    pub fn log(&self) -> &CommandLog {
        &self.log
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// Adds a command to the log. Commands for a tick that has already run
    /// are refused, since applying them would change history.
    pub fn insert_command(&mut self, cmd: Command) -> Result<(), LateCommand> {
        if cmd.tick < self.tick {
            return Err(LateCommand {
                command_tick: cmd.tick,
                current_tick: self.tick,
            });
        }
        self.log.insert(cmd);
        Ok(())
    }

    /// Runs one tick and returns the state hash at its end.
    pub fn tick(&mut self) -> u64 {
        self.apply_commands(); // Phase 1.
        // Phases 2 (unit logic), 4 (weapons), 5 (projectiles) and 7
        // (economy) join this sequence, in phase order, in later milestones.
        self.movement(); // Phase 3.
        self.resolve_events(); // Phase 6.
        let hash = self.state_hash(); // Phase 8.
        self.tick += 1;
        hash
    }

    /// Phase 1: applies this tick's commands in log order. Orders take
    /// effect at once; spawns and deaths are queued for phase 6.
    fn apply_commands(&mut self) {
        let mut seq = 0u32;
        let mut queue = |events: &mut EventQueue, target: EntityId, kind: EventKind| {
            events.push(Event {
                target,
                source: EntityId::NONE,
                seq,
                kind,
            });
            seq += 1;
        };
        for cmd in self.log.for_tick(self.tick) {
            match &cmd.kind {
                CommandKind::Move { units, target } => {
                    if !target.is_finite() {
                        continue;
                    }
                    let target = self.heightmap.clamp(*target);
                    for &h in units {
                        if let Some(i) = self.units.dense_index(h)
                            && self.units.owner[i] == cmd.player
                        {
                            self.units.target[i] = Some(target);
                        }
                    }
                }
                CommandKind::DebugSpawn { pos } => {
                    if !pos.is_finite() {
                        continue;
                    }
                    let kind = EventKind::Spawn {
                        owner: cmd.player,
                        pos: self.heightmap.clamp(*pos),
                    };
                    queue(&mut self.events, EntityId::NONE, kind);
                }
                CommandKind::DebugKill { units } => {
                    for &h in units {
                        if let Some(i) = self.units.dense_index(h)
                            && self.units.owner[i] == cmd.player
                        {
                            let target = self.units.id[i];
                            queue(&mut self.events, target, EventKind::Death { unit: h });
                        }
                    }
                }
            }
        }
    }

    /// Phase 3: each unit with a move target steps straight towards it at
    /// its speed, and takes its height from the terrain. Runs in parallel;
    /// each item reads the shared heightmap and writes only its own row.
    fn movement(&mut self) {
        let map = &*self.heightmap;
        let u = &mut self.units;
        (
            u.pos.par_iter_mut(),
            u.prev_pos.par_iter_mut(),
            u.heading.par_iter_mut(),
            u.target.par_iter_mut(),
            u.speed.par_iter(),
        )
            .into_par_iter()
            .with_min_len(MOVE_MIN_LEN)
            .for_each(|(pos, prev, heading, target, &speed)| {
                *prev = *pos;
                let Some(goal) = *target else {
                    return;
                };
                let here = pos.xy();
                let d = goal - here;
                let dist_sq = d.length_squared();
                let step = speed * TICK_SECONDS;
                let next = if dist_sq <= step * step {
                    *target = None;
                    goal
                } else {
                    here + d * (step / dist_sq.sqrt())
                };
                if dist_sq > 0.0 {
                    *heading = libm::atan2f(d.y, d.x);
                }
                // Rounding can leave a step a hair outside the map.
                let next = map.clamp(next);
                *pos = next.extend(map.sample(next));
            });
    }

    /// Phase 6: applies queued events in sorted order. This is the only
    /// place units are inserted or removed.
    fn resolve_events(&mut self) {
        self.events.drain_sorted_into(&mut self.sorted_events);
        for e in self.sorted_events.drain(..) {
            match e.kind {
                EventKind::Death { unit } => {
                    if self.units.remove(unit) {
                        self.stats.died += 1;
                    }
                }
                EventKind::Spawn { owner, pos } => {
                    let id = EntityId(self.next_entity_id);
                    self.next_entity_id += 1;
                    let r = rand_f32(self.seed, self.tick, id.0, rng::stream::SPAWN_SPEED);
                    self.units.insert(NewUnit {
                        id,
                        owner,
                        pos: pos.extend(self.heightmap.sample(pos)),
                        heading: 0.0,
                        speed: SPAWN_SPEED_MIN + SPAWN_SPEED_RANGE * r,
                    });
                    self.stats.spawned += 1;
                }
            }
        }
    }

    /// Phase 8: a 64-bit hash of the whole state, in dense order. The
    /// heightmap enters through its digest, computed once at load. The
    /// command log is input, not state, so it is left out.
    pub fn state_hash(&self) -> u64 {
        let mut h = StateHasher::new();
        h.write_u64(self.seed);
        h.write_u32(self.tick);
        h.write_u64(self.heightmap.digest());
        h.write_u64(self.next_entity_id);
        h.write_u64(self.stats.spawned);
        h.write_u64(self.stats.died);
        h.write_u64(self.events.len() as u64);
        self.units.hash_into(&mut h);
        h.finish()
    }

    /// Checks the invariants the fuzz tests rely on: storage consistency,
    /// finite positions inside the map, and the unit count.
    pub fn check_invariants(&self) -> Result<(), String> {
        self.units.check_invariants()?;
        let extent = self.heightmap.extent();
        let max_z = f32::from(u16::MAX) * METRES_PER_UNIT;
        let inside = |p: Vec3| {
            p.is_finite()
                && (0.0..=extent.x).contains(&p.x)
                && (0.0..=extent.y).contains(&p.y)
                && (0.0..=max_z).contains(&p.z)
        };
        for (i, (&p, &q)) in self.units.pos.iter().zip(&self.units.prev_pos).enumerate() {
            if !inside(p) || !inside(q) {
                return Err(format!("row {i} at {p:?} (was {q:?}) is outside the map"));
            }
        }
        let in_map = |t: Vec2| t.is_finite() && t == self.heightmap.clamp(t);
        if let Some(i) = self
            .units
            .target
            .iter()
            .position(|t| t.is_some_and(|t| !in_map(t)))
        {
            return Err(format!(
                "row {i} has target {:?} outside the map",
                self.units.target[i]
            ));
        }
        let expected = self.stats.spawned - self.stats.died;
        if self.units.len() as u64 != expected {
            return Err(format!(
                "{} units, but {} spawned and {} died",
                self.units.len(),
                self.stats.spawned,
                self.stats.died
            ));
        }
        Ok(())
    }
}
