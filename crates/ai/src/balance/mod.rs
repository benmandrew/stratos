//! Measures AI matches for balance work, outside the decision function.
//!
//! A [`Tracker`] follows a match and samples, once a game minute, what each
//! player holds and has lost, priced in mass. [`play_out`] runs one AI
//! match to its result or its last minute. `examples/balance.rs` runs
//! many in parallel and prints them as a table. [`scenario`] sets up short
//! fights without the AI. Nothing here feeds back into the AI or the
//! simulation.

pub mod march;
pub mod scenario;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use sim::{EntityId, Faction, Layer, MapSpec, Sim, Vec2, generate_skirmish_map};

use crate::{AiDriver, AiPlayer, Threads};

/// Ticks per game minute.
pub const MINUTE: u32 = 600;

/// Distance from a player's start within which enemy units count as a
/// threat to its base, in metres.
pub const THREAT_RADIUS: f32 = 3_000.0;

/// One player's state at a sample, in mass.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PlayerSample {
    pub standing: bool,
    /// Mass cost of its units, carried and riding ones included and the commander
    /// left out.
    pub army: f32,
    /// Mass cost of its complete structures.
    pub base: f32,
    pub mass_income: f32,
    /// Mass cost of its units and complete structures lost so far.
    pub army_lost: f32,
    pub base_lost: f32,
    /// Mass cost of enemy units within [`THREAT_RADIUS`] of its start.
    pub threat: f32,
    /// Its commander's health as a share of full, 0 once dead.
    pub commander: f32,
}

/// Every player's state at the end of a game minute.
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    pub tick: u32,
    pub players: Vec<PlayerSample>,
}

impl Sample {
    pub fn minute(&self) -> u32 {
        self.tick / MINUTE
    }
}

/// Follows one match: call [`observe`](Self::observe) after every tick.
/// Losses are found by comparing the units and complete structures alive
/// every 10 ticks, so a unit made and lost within one second is missed.
pub struct Tracker {
    units: Vec<(EntityId, u8, f32)>,
    structures: Vec<(EntityId, u8, f32)>,
    lost: Vec<[f32; 2]>,
    /// Where each player's commander last stood.
    commanders: Vec<Option<Vec2>>,
    pub samples: Vec<Sample>,
}

impl Tracker {
    pub fn new(sim: &Sim) -> Self {
        let players = sim.map_info().starts.len();
        let mut t = Tracker {
            units: Vec::new(),
            structures: Vec::new(),
            lost: vec![[0.0; 2]; players],
            commanders: vec![None; players],
            samples: Vec::new(),
        };
        t.units = alive_units(sim);
        t.structures = alive_structures(sim);
        t
    }

    pub fn observe(&mut self, sim: &Sim) {
        let tick = sim.current_tick();
        if tick.is_multiple_of(10) {
            let units = alive_units(sim);
            for (owner, mass) in gone(&self.units, &units) {
                self.lost[usize::from(owner)][0] += mass;
            }
            // Units that fused are gone, but not lost: the new unit holds
            // their mass.
            let u = sim.units();
            for i in 0..u.len() {
                if u.types()[i].is_commander() {
                    self.commanders[usize::from(u.owners()[i])] = Some(u.positions()[i].xy());
                }
                let (id, d) = (u.ids()[i], u.types()[i].def());
                let fused = !d.buildable && d.faction.is_some();
                if fused && self.units.binary_search_by_key(&id, |x| x.0).is_err() {
                    self.lost[usize::from(u.owners()[i])][0] -= d.mass;
                }
            }
            self.units = units;
            let structures = alive_structures(sim);
            for (owner, mass) in gone(&self.structures, &structures) {
                self.lost[usize::from(owner)][1] += mass;
            }
            self.structures = structures;
        }
        if tick.is_multiple_of(MINUTE) {
            let s = self.sample(sim);
            self.samples.push(s);
        }
    }

    /// What finished the commander of a match of two that `winner` has just
    /// won: the arm with more mass round the place where it stood.
    pub fn finish(&self, sim: &Sim, winner: u8) -> Option<Finish> {
        let loser = (0..self.commanders.len()).find(|&p| p != usize::from(winner))?;
        let at = self.commanders[loser]?;
        let u = sim.units();
        let (mut land, mut air) = (0.0, 0.0);
        for i in 0..u.len() {
            let d = u.types()[i].def();
            let armed = d.weapons.iter().any(|w| w.targets.hits(Layer::Land));
            let near = (u.positions()[i].xy() - at).length() < FINISH_M;
            if u.owners()[i] == winner && armed && near {
                *(if d.layer == Layer::Air {
                    &mut air
                } else {
                    &mut land
                }) += d.mass;
            }
        }
        Some(if land + air == 0.0 {
            Finish::Far
        } else if land >= air {
            Finish::Land
        } else {
            Finish::Air
        })
    }

    fn sample(&self, sim: &Sim) -> Sample {
        let n = self.lost.len();
        let mut players = vec![PlayerSample::default(); n];
        for (p, s) in players.iter_mut().enumerate() {
            s.standing = !sim.match_state().is_defeated(p as u8);
            s.army_lost = self.lost[p][0];
            s.base_lost = self.lost[p][1];
            s.mass_income = sim.economy().player(p as u8).map_or(0.0, |e| e.mass_income);
        }
        let u = sim.units();
        let starts = &sim.map_info().starts;
        for i in 0..u.len() {
            let owner = usize::from(u.owners()[i]);
            let t = u.types()[i];
            if t.is_commander() {
                players[owner].commander = u.health()[i] / t.def().health;
                continue;
            }
            let mass = t.def().mass;
            players[owner].army += mass;
            let at = u.positions()[i].xy();
            for (q, s) in players.iter_mut().enumerate() {
                if q != owner && (starts[q] - at).length() < THREAT_RADIUS {
                    s.threat += mass;
                }
            }
        }
        for t in sim.transports().as_slice() {
            for c in &t.cargo {
                players[usize::from(t.owner)].army += c.unit_type.def().mass;
            }
        }
        for (owner, r) in sim.riding() {
            players[usize::from(owner)].army += r.unit_type.def().mass;
        }
        for &(_, owner, mass) in &self.structures {
            players[usize::from(owner)].base += mass;
        }
        Sample {
            tick: sim.current_tick(),
            players,
        }
    }
}

/// Every unit, carried ones included, as (ID, owner, mass), by ID.
fn alive_units(sim: &Sim) -> Vec<(EntityId, u8, f32)> {
    let u = sim.units();
    let mut v: Vec<_> = (0..u.len())
        .map(|i| (u.ids()[i], u.owners()[i], u.types()[i].def().mass))
        .collect();
    for t in sim.transports().as_slice() {
        v.extend(
            t.cargo
                .iter()
                .map(|c| (c.id, t.owner, c.unit_type.def().mass)),
        );
    }
    v.extend(
        sim.riding()
            .map(|(owner, r)| (r.id, owner, r.unit_type.def().mass)),
    );
    v.sort_unstable_by_key(|e| e.0);
    v
}

/// Every complete structure as (ID, owner, mass), by ID.
fn alive_structures(sim: &Sim) -> Vec<(EntityId, u8, f32)> {
    let s = sim.structures();
    let mut v: Vec<_> = (0..s.len())
        .filter(|&j| s.is_complete(j))
        .map(|j| (s.ids()[j], s.owners()[j], s.types()[j].def().mass))
        .collect();
    v.sort_unstable_by_key(|e| e.0);
    v
}

/// The owner and mass of each entry of `before` missing from `after`;
/// both are sorted by ID.
fn gone<'a>(
    before: &'a [(EntityId, u8, f32)],
    after: &'a [(EntityId, u8, f32)],
) -> impl Iterator<Item = (u8, f32)> + 'a {
    let mut k = 0;
    before.iter().filter_map(move |&(id, owner, mass)| {
        while k < after.len() && after[k].0 < id {
            k += 1;
        }
        (k == after.len() || after[k].0 != id).then_some((owner, mass))
    })
}

/// A two-or-more-player AI match to run.
#[derive(Clone, Debug)]
pub struct MatchSpec {
    pub seed: u64,
    pub km: u32,
    pub ais: Vec<AiPlayer>,
    /// Each player's faction, in order; the last repeats, and an empty
    /// list is all Bastion.
    pub factions: Vec<Faction>,
    /// The last game minute to run.
    pub minutes: u32,
    /// Stop once [`stalled`] holds: the match will not end in time.
    pub stop_stalls: bool,
    /// Stop once [`collapsed`] holds, and forecast the end.
    pub forecast: bool,
}

/// Why a match stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// It has a result: the winner, if any, and the tick.
    Result { winner: Option<u8>, tick: u32 },
    /// [`stalled`] held at this tick.
    Stalled { tick: u32 },
    /// [`collapsed`] held at this tick, with this player far ahead; the
    /// match is forecast to end [`COLLAPSE_LAG`] minutes later.
    Collapsed { tick: u32, leader: u8 },
    /// It reached its last minute.
    Time,
}

impl Stop {
    /// Whether the match ended, or is forecast to end, by `minutes`.
    pub fn ends_by(&self, minutes: u32) -> bool {
        match *self {
            Stop::Result { tick, .. } => tick <= minutes * MINUTE,
            Stop::Collapsed { tick, .. } => tick + COLLAPSE_LAG * MINUTE <= minutes * MINUTE,
            Stop::Stalled { .. } | Stop::Time => false,
        }
    }
}

/// Units of the winner this close to a commander that falls finished it.
const FINISH_M: f32 = 900.0;

/// What finished the losing commander: see [`Tracker::finish`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finish {
    Land,
    Air,
    /// Nobody near: long-range guns.
    Far,
}

impl Finish {
    pub fn name(self) -> &'static str {
        match self {
            Self::Land => "land",
            Self::Air => "air",
            Self::Far => "far",
        }
    }
}

/// What [`play_out`] found.
#[derive(Clone, Debug)]
pub struct Outcome {
    pub stop: Stop,
    /// What finished the loser, in a match of two with a winner.
    pub finish: Option<Finish>,
    pub samples: Vec<Sample>,
    pub marches: march::Marches,
    /// The final state's hash, which tells whether a change to the code
    /// changed the match.
    pub hash: u64,
}

/// Sets up an AI match on a generated skirmish map of `km` kilometres.
pub fn skirmish(
    seed: u64,
    km: u32,
    players: usize,
    ais: &[AiPlayer],
    threads: Threads,
) -> (Sim, AiDriver) {
    let samples = km * 100 + 1;
    let (map, info) = generate_skirmish_map(seed, samples, players);
    let mut sim = Sim::new_match(seed, Arc::new(map), Arc::new(info), players);
    sim.set_map_spec(MapSpec::Skirmish {
        seed,
        samples,
        players: players as u8,
    });
    let driver = AiDriver::new(&mut sim, ais, threads);
    (sim, driver)
}

/// Runs a match with its AI inline, on the caller's thread and `rayon`
/// pool, without the state hash, until it has a result, stalls or
/// collapses (if asked) or reaches its last minute.
pub fn play_out(spec: &MatchSpec) -> Outcome {
    play_out_until(spec, &AtomicBool::new(false)).expect("not cancelled")
}

/// [`play_out`], given up with `None` within a game minute of `cancel`
/// being set.
pub fn play_out_until(spec: &MatchSpec, cancel: &AtomicBool) -> Option<Outcome> {
    let players = spec.ais.len();
    let (mut sim, mut driver) = skirmish(spec.seed, spec.km, players, &spec.ais, Threads::Inline);
    sim.set_factions(players, &spec.factions);
    let mut tracker = Tracker::new(&sim);
    let mut marches = march::Observer::default();
    let end = spec.minutes * MINUTE;
    let stop = loop {
        if let Some(r) = sim.match_state().result() {
            break Stop::Result {
                winner: r.winner,
                tick: r.tick,
            };
        }
        if sim.current_tick() >= end {
            break Stop::Time;
        }
        driver.before_tick(&mut sim);
        sim.tick_unhashed();
        tracker.observe(&sim);
        marches.observe(&sim);
        if !sim.current_tick().is_multiple_of(MINUTE) {
            continue;
        }
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let tick = sim.current_tick();
        if spec.forecast
            && let Some(leader) = collapsed(&tracker.samples)
        {
            break Stop::Collapsed { tick, leader };
        }
        if spec.stop_stalls && stalled(&tracker.samples, spec.minutes) {
            break Stop::Stalled { tick };
        }
    };
    let finish = match stop {
        Stop::Result {
            winner: Some(w), ..
        } if players == 2 => tracker.finish(&sim, w),
        _ => None,
    };
    Some(Outcome {
        stop,
        finish,
        samples: tracker.samples,
        marches: marches.total,
        hash: sim.state_hash(),
    })
}

/// The share of decided matches that each side of a pairing should win.
pub const FAIR_SHARE: std::ops::RangeInclusive<f64> = 0.45..=0.55;
/// How often [`Verdict::of`] may call a fair pairing unfair, however many
/// times a sweep asks.
pub const VERDICT_ERROR: f64 = 0.05;

/// What the matches decided so far say about a pairing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The first side wins more than [`FAIR_SHARE`].
    Over,
    /// The first side wins less than [`FAIR_SHARE`].
    Under,
    /// Neither is shown yet.
    Open,
}

impl Verdict {
    /// The verdict after the first side won `won` of `decided` matches.
    ///
    /// It weighs the results under a win chance at the near end of the
    /// fair range against a chance spread evenly over 0 to 1. Under a fair
    /// chance that ratio passes 1 / [`VERDICT_ERROR`] at any point of a
    /// sweep with at most that probability (Ville's inequality), so a
    /// sweep may ask after every match and stop at the first answer.
    pub fn of(won: u32, decided: u32) -> Verdict {
        let lost = decided - won;
        // The logarithm of won! lost! / (decided + 1)!, the chance of this
        // run of results when every win chance is as likely.
        let ln_fact = |n: u32| (2..=n).map(|k| f64::from(k).ln()).sum::<f64>();
        let even = ln_fact(won) + ln_fact(lost) - ln_fact(decided + 1);
        let against = |p: f64| even - f64::from(won) * p.ln() - f64::from(lost) * (1.0 - p).ln();
        let shown = -VERDICT_ERROR.ln();
        let share = f64::from(won) / f64::from(decided.max(1));
        let (lo, hi) = (*FAIR_SHARE.start(), *FAIR_SHARE.end());
        if share > hi && against(hi) >= shown {
            Verdict::Over
        } else if share < lo && against(lo) >= shown {
            Verdict::Under
        } else {
            Verdict::Open
        }
    }
}

// The rules below were fitted to 24 two-player matches of normal against
// normal on a 10 km map, run to 120 minutes (seeds 1 to 24), and checked
// on 12 more; see "Balance measurement" in docs/architecture.md. Matches
// between equal AI players end after one side's army collapses: the army
// ratio passes 3, and the match ends 8 to 22 minutes later.

/// Minutes before the horizon in which [`stalled`] may hold.
pub const STALL_WINDOW: u32 = 30;
/// Army ratio, larger over smaller, below which a match is balanced.
pub const STALL_RATIO: f32 = 2.0;
/// Enemy army near a base, over the base owner's army, below which no
/// base is under siege.
pub const STALL_THREAT: f32 = 0.5;
/// Army ratio from which a match has collapsed.
pub const COLLAPSE_RATIO: f32 = 3.0;
/// Minutes in a row the ratio must hold for [`collapsed`].
pub const COLLAPSE_MINUTES: u32 = 5;
/// Minutes from a collapse to the forecast end.
pub const COLLAPSE_LAG: u32 = 12;

/// Larger standing army over smaller, among standing players.
fn army_ratio(s: &Sample) -> (f32, Option<u8>) {
    let standing = s.players.iter().enumerate().filter(|(_, p)| p.standing);
    let (mut lo, mut hi, mut leader) = (f32::MAX, 0.0f32, None);
    for (q, p) in standing {
        lo = lo.min(p.army);
        if p.army > hi {
            hi = p.army;
            leader = Some(q as u8);
        }
    }
    (hi / lo.max(1.0), leader)
}

/// Enemy army near a base over the base owner's own army, for the most
/// threatened standing player.
fn threat_ratio(s: &Sample) -> f32 {
    s.players
        .iter()
        .filter(|p| p.standing)
        .map(|p| p.threat / p.army.max(1.0))
        .fold(0.0, f32::max)
}

/// Whether a match run to `horizon` minutes will not end in time: within
/// [`STALL_WINDOW`] minutes of the horizon, the armies are within
/// [`STALL_RATIO`] of each other and no base is under siege. On the
/// fitting and checking seeds it stopped no match that ended within 120
/// minutes; within 90, it stopped one that ended suddenly at 84 minutes
/// without a collapse.
///
/// Those seeds are from before bombers raided commanders. Since then the
/// smaller army often wins at once, and the rule stops about a third of the
/// matches that would end, so a sweep uses it only on request.
pub fn stalled(samples: &[Sample], horizon: u32) -> bool {
    let Some(s) = samples.last() else {
        return false;
    };
    s.minute() + STALL_WINDOW >= horizon
        && army_ratio(s).0 < STALL_RATIO
        && threat_ratio(s) < STALL_THREAT
}

/// The leader, if one side's army has been at least [`COLLAPSE_RATIO`]
/// times the other's for the last [`COLLAPSE_MINUTES`] samples. A
/// collapse is a forecast, not a result: on 2 of the 24 fitting seeds the
/// leader never finished the match.
pub fn collapsed(samples: &[Sample]) -> Option<u8> {
    let n = COLLAPSE_MINUTES as usize;
    if samples.len() < n {
        return None;
    }
    let recent = &samples[samples.len() - n..];
    let leader = army_ratio(recent.last()?).1;
    recent
        .iter()
        .all(|s| {
            let (r, l) = army_ratio(s);
            r >= COLLAPSE_RATIO && l == leader
        })
        .then_some(leader)
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verdicts_need_enough_matches() {
        assert_eq!(Verdict::of(0, 0), Verdict::Open);
        assert_eq!(Verdict::of(3, 3), Verdict::Open);
        assert_eq!(Verdict::of(9, 9), Verdict::Over);
        assert_eq!(Verdict::of(0, 9), Verdict::Under);
        assert_eq!(Verdict::of(34, 36), Verdict::Over);
        assert_eq!(Verdict::of(18, 32), Verdict::Open);
        assert_eq!(Verdict::of(500, 1_000), Verdict::Open);
    }

    /// Asks after every match of 2,000 made-up sweeps of 100 matches.
    fn called(share: f64) -> [u32; 2] {
        let mut calls = [0; 2];
        for sweep in 0..2_000u64 {
            let mut won = 0;
            for n in 1..=100u32 {
                let r = sim::rng::rand_u64(sweep, n, 1, 0) as f64 / u64::MAX as f64;
                won += u32::from(r < share);
                match Verdict::of(won, n) {
                    Verdict::Over => calls[0] += 1,
                    Verdict::Under => calls[1] += 1,
                    Verdict::Open => continue,
                }
                break;
            }
        }
        calls
    }

    #[test]
    fn fair_pairings_are_rarely_called_unfair() {
        // At the edge of the fair range, at most 5% of 2,000 on that side.
        assert!(called(0.55)[0] <= 100, "{:?}", called(0.55));
        let [over, under] = called(0.5);
        assert!(over + under <= 100, "{over} over, {under} under");
        // A pairing that is far off is nearly always caught.
        assert!(called(0.85)[0] >= 1_950, "{:?}", called(0.85));
    }
}
