//! Commanders, defeat and victory.
//!
//! A player joins the match when its first commander appears. When its
//! last commander dies, phase 6 marks it defeated at that tick, and every
//! one of its units and structures gets a destruction tick: the defeat
//! tick, plus [`DEFEAT_DELAY_TICKS`], plus an offset below
//! [`DEFEAT_WINDOW_TICKS`] from the counter-based generator, keyed by
//! (seed, defeat tick, entity ID, [`stream::DEFEAT`]). The destruction tick
//! is a pure function of that key, so it is not stored: the defeat tick,
//! which is hashed, determines it. Phase 6 destroys each entity once its
//! tick has come, leaving a wreck as for any death. Anything the player
//! gains after its defeat, such as a unit a factory finishes, goes at the
//! next tick it is due, and after the window at once.
//!
//! The defeated player's commands are ignored. Once at most one player in
//! the match is undefeated, the match is over: that player, if any, wins.

use crate::economy::MAX_PLAYERS;
use crate::events::{Event, EventKind};
use crate::hash::StateHasher;
use crate::rng::{rand_u64, stream};
use crate::sim::{Sim, TICK_RATE_HZ};
use crate::structure_types::StructureTypeId;
use crate::units::EntityId;

/// Ticks from a defeat to the first destruction: 3 s.
pub const DEFEAT_DELAY_TICKS: u32 = 3 * TICK_RATE_HZ;

/// Ticks over which a defeated player's entities are destroyed: 10 s.
pub const DEFEAT_WINDOW_TICKS: u32 = 10 * TICK_RATE_HZ;

/// The source of destruction events, after every real entity ID.
pub(crate) const DEFEAT_SOURCE: EntityId = EntityId(u64::MAX - 2);

/// The tick at which an entity of a player defeated at `defeat_tick` is
/// destroyed.
pub fn destruction_tick(seed: u64, defeat_tick: u32, entity: EntityId) -> u32 {
    let r = rand_u64(seed, defeat_tick, entity.0, stream::DEFEAT);
    defeat_tick + DEFEAT_DELAY_TICKS + (r % u64::from(DEFEAT_WINDOW_TICKS)) as u32
}

/// One player's standing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlayerStatus {
    /// Live commanders.
    pub commanders: u32,
    /// Whether the player has had a commander: it takes part in the
    /// match.
    pub in_match: bool,
    /// The tick in which the player's last commander died.
    pub defeated: Option<u32>,
}

/// How the match ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MatchResult {
    /// The tick in which the last defeat that decided the match happened.
    pub tick: u32,
    /// The only undefeated player, or `None` if the last players fell in
    /// the same tick.
    pub winner: Option<u8>,
}

/// Every player's standing, and the result once the match is over.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MatchState {
    pub(crate) players: [PlayerStatus; MAX_PLAYERS],
    pub(crate) result: Option<MatchResult>,
}

impl MatchState {
    pub fn player(&self, p: u8) -> Option<&PlayerStatus> {
        self.players.get(usize::from(p))
    }

    /// The tick in which player `p` was defeated, if it has been.
    pub fn defeated_at(&self, p: u8) -> Option<u32> {
        self.player(p).and_then(|s| s.defeated)
    }

    pub fn is_defeated(&self, p: u8) -> bool {
        self.defeated_at(p).is_some()
    }

    /// The result, once the match is over.
    pub fn result(&self) -> Option<MatchResult> {
        self.result
    }

    /// Players in the match and not defeated, in order.
    pub fn standing(&self) -> impl Iterator<Item = u8> + '_ {
        (0..MAX_PLAYERS as u8).filter(|&p| {
            let s = &self.players[usize::from(p)];
            s.in_match && s.defeated.is_none()
        })
    }

    pub(crate) fn hash_into(&self, h: &mut StateHasher) {
        for s in &self.players {
            h.write_u32x2(s.commanders, u32::from(s.in_match));
            h.write_u64(s.defeated.map_or(u64::MAX, u64::from));
        }
        match self.result {
            None => h.write_u64(u64::MAX),
            Some(r) => h.write_u32x2(r.tick, r.winner.map_or(u32::MAX, u32::from)),
        }
    }

    /// A commander of player `p` appeared.
    pub(crate) fn commander_spawned(&mut self, p: u8) {
        if let Some(s) = self.players.get_mut(usize::from(p)) {
            s.commanders += 1;
            s.in_match = true;
        }
    }

    /// A commander of player `p` died in `tick`. With its last commander
    /// gone, the player is defeated.
    pub(crate) fn commander_died(&mut self, p: u8, tick: u32) {
        let Some(s) = self.players.get_mut(usize::from(p)) else {
            return;
        };
        s.commanders -= 1;
        if s.commanders == 0 && s.defeated.is_none() {
            s.defeated = Some(tick);
        }
    }

    /// End of phase 6: if a player fell in `tick` and at most one still
    /// stands, the match is over. Checking once per tick, after every
    /// death, means players that fall in the same tick fall together.
    pub(crate) fn settle(&mut self, tick: u32) {
        if self.result.is_some() || !self.players.iter().any(|s| s.defeated == Some(tick)) {
            return;
        }
        let left: Vec<u8> = self.standing().take(2).collect();
        if left.len() < 2 {
            self.result = Some(MatchResult {
                tick,
                winner: left.first().copied(),
            });
        }
    }
}

impl Sim {
    /// Phase 6, before the queued events: queues the destruction of every
    /// unit and structure of a defeated player whose tick has come. Debug
    /// blocks stay.
    pub(crate) fn queue_defeat_destruction(&mut self) {
        let tick = self.tick;
        let mut due = [None; MAX_PLAYERS];
        let mut any = false;
        for (p, s) in self.match_state.players.iter().enumerate() {
            let Some(d) = s.defeated else { continue };
            let e = &self.economy.players[p];
            if tick >= d + DEFEAT_DELAY_TICKS && e.units + e.structures > 0 {
                due[p] = Some(d);
                any = true;
            }
        }
        if !any {
            return;
        }
        let seed = self.seed;
        let ready = |owner: u8, id: EntityId| {
            due.get(usize::from(owner))
                .copied()
                .flatten()
                .is_some_and(|d| destruction_tick(seed, d, id) <= tick)
        };
        let u = &self.units;
        for i in 0..u.len() {
            if ready(u.owner[i], u.id[i]) {
                self.events.push(Event {
                    target: u.id[i],
                    source: DEFEAT_SOURCE,
                    seq: 0,
                    kind: EventKind::Death {
                        unit: u.handle_at(i),
                    },
                });
            }
        }
        let s = &self.structures;
        for j in 0..s.len() {
            if s.stype[j] != StructureTypeId::BLOCK && ready(s.owner[j], s.id[j]) {
                self.events.push(Event {
                    target: s.id[j],
                    source: DEFEAT_SOURCE,
                    seq: 0,
                    kind: EventKind::DestroyStructure {
                        structure: s.handle_at(j),
                    },
                });
            }
        }
    }

    /// Checks commander counts and defeats against the units.
    pub(crate) fn check_match(&self) -> Result<(), String> {
        let mut commanders = [0u32; MAX_PLAYERS];
        for (i, t) in self.units.unit_type.iter().enumerate() {
            if t.is_commander()
                && let Some(c) = commanders.get_mut(usize::from(self.units.owner[i]))
            {
                *c += 1;
            }
        }
        let m = &self.match_state;
        for (p, s) in m.players.iter().enumerate() {
            if s.commanders != commanders[p] {
                return Err(format!(
                    "player {p} counts {} commanders, has {}",
                    s.commanders, commanders[p]
                ));
            }
            if s.commanders > 0 && !s.in_match {
                return Err(format!("player {p} has a commander outside the match"));
            }
            if let Some(d) = s.defeated {
                if !s.in_match || d >= self.tick {
                    return Err(format!("player {p} defeated at {d}: {s:?}"));
                }
                // Nothing of a defeated player outlives the window by more
                // than the two ticks a factory's last unit takes to appear
                // and go.
                let e = &self.economy.players[p];
                if self.tick > d + DEFEAT_DELAY_TICKS + DEFEAT_WINDOW_TICKS + 2
                    && e.units + e.structures > 0
                {
                    return Err(format!(
                        "player {p}, defeated at {d}, still has {} units and {} structures",
                        e.units, e.structures
                    ));
                }
            }
        }
        // The result is final: the winner may fall later, but nobody
        // else stands.
        if let Some(r) = m.result {
            let standing: Vec<u8> = m.standing().collect();
            if standing.iter().any(|&p| Some(p) != r.winner) {
                return Err(format!("match over with {r:?}, but {standing:?} stand"));
            }
        }
        Ok(())
    }
}
