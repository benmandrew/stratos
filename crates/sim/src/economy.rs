//! The flow economy: phase 7.
//!
//! Each player has a store of mass and of energy, each with a cap. Income
//! flows in every tick; consumers (construction sites, repairs, factory
//! production and upgrades) draw continuously at the rate they progress.
//! When a store cannot cover the demand, every consumer of that player
//! slows down by the same factor:
//!
//! - per resource, efficiency = min(1, (stored + income) / demand);
//! - every consumer progresses at the lower of the two efficiencies, and
//!   both resources are drawn at that rate.
//!
//! The phase runs serially, in a fixed order:
//!
//! 1. Income: the commander's income plus complete producers that are
//!    not upgrading, and the caps from the commander and complete storage
//!    structures. A player without a commander has neither base income
//!    nor base storage. Then upkeep: complete radar and shield generators
//!    draw energy before any consumer. A player who cannot pay it all pays
//!    nothing, and their radar goes dark and their shields drop until they
//!    have [`UPKEEP_RESTART_SECS`] of upkeep in store, so a stalled radar
//!    does not flicker.
//! 2. Reclaim: engineers take mass from wrecks, as extra income.
//! 3. Factory work: pending upgrades start, and idle factories take items
//!    from their groups' queues.
//! 4. Demand from every consumer, at full speed, capped by what is left
//!    to do.
//! 5. Efficiency per player, then the stores are drawn and clamped to
//!    their caps.
//! 6. Progress at that efficiency: sites gain progress and health,
//!    repairs restore health, factories finish units (queued as spawns for
//!    phase 6) and upgrades finish (the structure becomes the next type).
//!    Then Bastion's power grid spends what income is left over from full
//!    stores: see [`bastion`](crate::bastion).
//! 7. Shields: bubbles regenerate, count down their recharge, or drop
//!    for want of upkeep.

use crate::engineers::Active;
use crate::events::{Event, EventKind};
use crate::hash::StateHasher;
use crate::math::Vec2;
use crate::sim::{Sim, TICK_SECONDS};
use crate::structure_types::StructureTypeId;
use crate::structures::ShieldState;
use crate::units::{EntityId, Target};
use crate::wrecks::WreckHandle;

/// Most players a match can have. Commands from other player numbers that
/// touch the economy are ignored.
pub const MAX_PLAYERS: usize = 16;

/// Most units one player may have; factories wait while a player is at
/// the cap. Debug spawns ignore it.
pub const UNIT_CAP: u32 = 2_000;

/// The stores a player starts with: what the commander can hold.
pub const START_MASS: f32 = 500.0;
pub const START_ENERGY: f32 = 5_000.0;
/// Once upkeep goes unpaid, it starts again only when the energy store
/// holds this many seconds of it.
pub const UPKEEP_RESTART_SECS: f32 = 5.0;

/// Mass per second a T1 engineer reclaims; others scale with build rate.
pub const RECLAIM_RATE: f32 = 5.0;
/// Health per second a T1 engineer repairs; others scale with build rate.
pub const REPAIR_RATE: f32 = 50.0;
/// Repairing full health costs this fraction of the target's cost.
pub const REPAIR_COST: f32 = 0.5;
/// Each factory tier above a unit's own builds it this many times faster.
pub const TIER_SPEEDUP: f32 = 1.5;
/// A new construction site has this fraction of its full health; the rest
/// comes with build progress.
pub const SITE_START_HEALTH: f32 = 0.1;

/// One player's economy.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayerEconomy {
    pub mass: f32,
    pub energy: f32,
    pub mass_capacity: f32,
    pub energy_capacity: f32,
    /// Per second, over the last tick: income (reclaim included), what
    /// consumers asked for, and what they got.
    pub mass_income: f32,
    pub energy_income: f32,
    pub mass_demand: f32,
    pub energy_demand: f32,
    pub mass_expense: f32,
    pub energy_expense: f32,
    /// The efficiency every consumer ran at in the last tick, 0 to 1.
    pub efficiency: f32,
    /// Energy per second complete structures need to run, such as radar.
    /// Included in demand, and in expense while paid.
    pub energy_upkeep: f32,
    /// Whether the last tick's upkeep was paid. Radar works only while it
    /// is. See [`UPKEEP_RESTART_SECS`].
    pub upkeep_paid: bool,
    /// Live units, and live structures including sites.
    pub units: u32,
    pub structures: u32,
}

impl PlayerEconomy {
    /// The economy a player starts a match with: the commander's storage,
    /// full. The caps and income are worked out from the first tick on, so
    /// a player without a commander or storage loses the stores at once.
    pub const START: Self = Self {
        mass: START_MASS,
        energy: START_ENERGY,
        mass_capacity: START_MASS,
        energy_capacity: START_ENERGY,
        mass_income: 0.0,
        energy_income: 0.0,
        mass_demand: 0.0,
        energy_demand: 0.0,
        mass_expense: 0.0,
        energy_expense: 0.0,
        efficiency: 1.0,
        energy_upkeep: 0.0,
        upkeep_paid: true,
        units: 0,
        structures: 0,
    };

    /// Whether either store held back a consumer last tick.
    pub fn stalled(&self) -> bool {
        self.efficiency < 1.0
    }

    /// Adds a refund, up to the caps.
    pub(crate) fn refund(&mut self, mass: f32, energy: f32) {
        self.mass = (self.mass + mass).min(self.mass_capacity);
        self.energy = (self.energy + energy).min(self.energy_capacity);
    }

    fn hash_into(&self, h: &mut StateHasher) {
        h.write_f32x2(self.mass, self.energy);
        h.write_f32x2(self.mass_capacity, self.energy_capacity);
        h.write_f32x2(self.mass_income, self.energy_income);
        h.write_f32x2(self.mass_demand, self.energy_demand);
        h.write_f32x2(self.mass_expense, self.energy_expense);
        h.write_f32x2(self.efficiency, self.energy_upkeep);
        h.write_u32x2(self.units, self.structures);
        h.write_u8(u8::from(self.upkeep_paid));
    }
}

/// Every player's economy, indexed by player number.
#[derive(Clone, Debug, PartialEq)]
pub struct Economy {
    pub(crate) players: [PlayerEconomy; MAX_PLAYERS],
    /// Each player's income multiplier, set at match setup: AI difficulty.
    /// It scales the income of the commander and of producing structures,
    /// but not reclaim.
    pub(crate) multiplier: [f32; MAX_PLAYERS],
}

impl Default for Economy {
    fn default() -> Self {
        Self {
            players: [PlayerEconomy::START; MAX_PLAYERS],
            multiplier: [1.0; MAX_PLAYERS],
        }
    }
}

impl Economy {
    /// The economy of player `p`, or `None` past [`MAX_PLAYERS`].
    pub fn player(&self, p: u8) -> Option<&PlayerEconomy> {
        self.players.get(usize::from(p))
    }

    pub(crate) fn player_mut(&mut self, p: u8) -> Option<&mut PlayerEconomy> {
        self.players.get_mut(usize::from(p))
    }

    /// Player `p`'s income multiplier; 1 past [`MAX_PLAYERS`].
    pub fn income_multiplier(&self, p: u8) -> f32 {
        self.multiplier.get(usize::from(p)).copied().unwrap_or(1.0)
    }

    pub(crate) fn hash_into(&self, h: &mut StateHasher) {
        for p in &self.players {
            p.hash_into(h);
        }
        for [a, b] in self.multiplier.as_chunks::<2>().0 {
            h.write_f32x2(*a, *b);
        }
    }

    pub fn check_invariants(&self) -> Result<(), String> {
        for (k, p) in self.players.iter().enumerate() {
            let ok = |v: f32, cap: f32| v.is_finite() && (0.0..=cap).contains(&v);
            if !ok(p.mass, p.mass_capacity) || !ok(p.energy, p.energy_capacity) {
                return Err(format!(
                    "player {k} stores {} of {} mass and {} of {} energy",
                    p.mass, p.mass_capacity, p.energy, p.energy_capacity
                ));
            }
            let m = self.multiplier[k];
            if !(m.is_finite() && m >= 0.0) {
                return Err(format!("player {k} income multiplier {m}"));
            }
            if !(0.0..=1.0).contains(&p.efficiency) {
                return Err(format!("player {k} efficiency {}", p.efficiency));
            }
            let rates = [
                p.energy_upkeep,
                p.mass_income,
                p.energy_income,
                p.mass_demand,
                p.energy_demand,
                p.mass_expense,
                p.energy_expense,
            ];
            if rates.iter().any(|r| !(r.is_finite() && *r >= 0.0)) {
                return Err(format!("player {k} has rates {rates:?}"));
            }
        }
        Ok(())
    }
}

/// What one consumer wants this tick.
#[derive(Clone, Copy, Debug)]
enum Use {
    /// Build progress on a site, by structure row.
    Site { row: usize, dp: f32 },
    /// Health restored to a structure.
    RepairStructure { row: usize, hp: f32 },
    /// Health restored to a unit.
    RepairUnit { row: usize, hp: f32 },
    /// Unit progress at a factory.
    Produce { row: usize, dp: f32 },
    /// Upgrade progress.
    Upgrade { row: usize, dp: f32 },
}

/// Seconds a factory of tier `factory` takes to build a unit type.
pub fn production_secs(unit_build_time: f32, unit_tier: u8, factory_tier: u8) -> f32 {
    let mut t = unit_build_time;
    for _ in unit_tier..factory_tier {
        t /= TIER_SPEEDUP;
    }
    t
}

impl Sim {
    /// Phase 7: income, reclaim, factory work, demand, efficiency and
    /// progress, in that order.
    pub(crate) fn run_economy(&mut self) {
        let dt = TICK_SECONDS;
        let n_players = MAX_PLAYERS;

        // 1. Income and caps.
        let mut mass_in = [0.0f32; MAX_PLAYERS];
        let mut energy_in = [0.0f32; MAX_PLAYERS];
        let mut mass_cap = [0.0f32; MAX_PLAYERS];
        let mut energy_cap = [0.0f32; MAX_PLAYERS];
        let mut upkeep = [0.0f32; MAX_PLAYERS];
        // Commanders, in row order.
        let u = &self.units;
        for i in 0..u.len() {
            let t = u.unit_type[i].def();
            if !u.unit_type[i].is_commander() {
                continue;
            }
            let p = usize::from(u.owner[i]);
            if p >= n_players {
                continue;
            }
            mass_in[p] += t.mass_income;
            energy_in[p] += t.energy_income;
            mass_cap[p] += t.mass_storage;
            energy_cap[p] += t.energy_storage;
        }
        let s = &self.structures;
        for j in 0..s.len() {
            let p = usize::from(s.owner[j]);
            if p >= n_players || !s.is_complete(j) {
                continue;
            }
            let t = s.stype[j].def();
            mass_cap[p] += t.mass_storage;
            energy_cap[p] += t.energy_storage;
            upkeep[p] += t.energy_upkeep;
            if s.upgrade[j].is_none() {
                mass_in[p] += t.mass_income;
                energy_in[p] += t.energy_income;
            }
        }

        crate::bastion::income(self, &mut mass_in, &mut energy_in);
        crate::brood::income(self, &mut mass_in, &mut energy_in);
        crate::lattice::income(self, &mut mass_in, &mut energy_in);
        for p in 0..n_players {
            let k = self.economy.multiplier[p];
            mass_in[p] *= k;
            energy_in[p] *= k;
        }

        // Engineers' work, in unit row order.
        let mut sites: Vec<(usize, f32)> = Vec::new();
        let mut repairs: Vec<(Target, f32)> = Vec::new();
        let mut reclaim: Vec<(usize, WreckHandle, f32)> = Vec::new();
        let u = &self.units;
        for i in 0..u.len() {
            let rate = u.unit_type[i].def().build_rate;
            match u.work[i].active {
                Active::None => {}
                Active::Build(h) => {
                    if let Some(j) = s.dense_index(h)
                        && s.owner[j] == u.owner[i]
                    {
                        if s.is_complete(j) {
                            repairs.push((Target::Structure(h), rate));
                        } else {
                            sites.push((j, rate));
                        }
                    }
                }
                Active::Repair(t) => repairs.push((t, rate)),
                Active::Reclaim(w) => reclaim.push((i, w, rate)),
            }
        }

        // 2. Reclaim, in engineer order.
        let mut empty: Vec<(EntityId, EntityId, WreckHandle)> = Vec::new();
        for &(i, w, rate) in &reclaim {
            let Some(k) = self.wrecks.dense_index(w) else {
                continue;
            };
            let p = usize::from(self.units.owner[i]);
            let m = &mut self.wrecks.mass[k];
            if *m <= 0.0 || p >= n_players {
                continue;
            }
            let take = (RECLAIM_RATE * rate * dt).min(*m);
            *m -= take;
            if *m <= 0.0 {
                *m = 0.0;
                empty.push((self.wrecks.id[k], self.units.id[i], w));
            }
            mass_in[p] += take / dt;
        }
        crate::brood::eat_wrecks(self, &mut mass_in, dt);
        for (target, source, wreck) in empty {
            self.events.push(Event {
                target,
                source,
                seq: 0,
                kind: EventKind::RemoveWreck { wreck },
            });
        }

        // 3. Factory work.
        self.assign_factories();

        // 4. Demand.
        let s = &self.structures;
        let u = &self.units;
        let mut uses: Vec<(u8, Use, f32, f32)> = Vec::new();
        // Sites: the rates of every engineer on one site add.
        sites.sort_by_key(|&(j, _)| j);
        let mut k = 0;
        while k < sites.len() {
            let j = sites[k].0;
            let mut rate = 0.0;
            while k < sites.len() && sites[k].0 == j {
                rate += sites[k].1;
                k += 1;
            }
            let t = s.stype[j].def();
            let dp = (rate * dt / t.work.max(dt)).min(1.0 - s.build[j]);
            if dp > 0.0 {
                uses.push((
                    s.owner[j],
                    Use::Site { row: j, dp },
                    dp * t.mass,
                    dp * t.energy,
                ));
            }
        }
        // Repairs, merged by target.
        repairs.sort_by_key(|&(t, _)| t);
        let mut k = 0;
        while k < repairs.len() {
            let t = repairs[k].0;
            let mut rate = 0.0;
            while k < repairs.len() && repairs[k].0 == t {
                rate += repairs[k].1;
                k += 1;
            }
            let want = REPAIR_RATE * rate * dt;
            match t {
                Target::Structure(h) => {
                    let Some(j) = s.dense_index(h) else { continue };
                    if !s.is_complete(j) {
                        continue;
                    }
                    let st = s.stype[j];
                    let def = st.def();
                    let hp = want.min(def.health - s.health[j]);
                    if hp > 0.0 {
                        let f = REPAIR_COST * hp / def.health;
                        let e = total_energy(st);
                        uses.push((
                            s.owner[j],
                            Use::RepairStructure { row: j, hp },
                            f * st.total_mass(),
                            f * e,
                        ));
                    }
                }
                Target::Unit(h) => {
                    let Some(j) = u.dense_index(h) else { continue };
                    let def = u.unit_type[j].def();
                    let hp = want.min(def.health - u.health[j]);
                    if hp > 0.0 {
                        let f = REPAIR_COST * hp / def.health;
                        uses.push((
                            u.owner[j],
                            Use::RepairUnit { row: j, hp },
                            f * def.mass,
                            f * def.energy,
                        ));
                    }
                }
            }
        }
        // Factories and upgrades.
        for j in 0..s.len() {
            if !s.is_complete(j) {
                continue;
            }
            let t = s.stype[j].def();
            if let Some(up) = s.upgrade[j] {
                let next = t.upgrade_to.expect("upgrading type has a next").def();
                let dp = (dt / next.upgrade_secs).min(1.0 - up);
                if dp > 0.0 {
                    uses.push((
                        s.owner[j],
                        Use::Upgrade { row: j, dp },
                        dp * next.mass,
                        dp * next.energy,
                    ));
                }
                continue;
            }
            let f = &s.factory[j];
            if let Some(ut) = f.current {
                let ud = ut.def();
                let secs = production_secs(ud.build_time, ud.tier, t.tier);
                let line = crate::lattice::line::speed(self, j, ut);
                let dp = (dt * line / secs).min(1.0 - f.progress);
                if dp > 0.0 {
                    uses.push((
                        s.owner[j],
                        Use::Produce { row: j, dp },
                        dp * ud.mass,
                        dp * ud.energy,
                    ));
                }
            }
        }

        // 5. Efficiency and drain.
        let mut mass_want = [0.0f32; MAX_PLAYERS];
        let mut energy_want = [0.0f32; MAX_PLAYERS];
        for &(p, _, m, e) in &uses {
            if let Some(w) = mass_want.get_mut(usize::from(p)) {
                *w += m;
                energy_want[usize::from(p)] += e;
            }
        }
        let mut eff = [1.0f32; MAX_PLAYERS];
        // Income that neither the consumers nor the full stores took.
        let mut mass_over = [0.0f32; MAX_PLAYERS];
        let mut energy_over = [0.0f32; MAX_PLAYERS];
        for p in 0..n_players {
            let pe = &mut self.economy.players[p];
            let have_m = pe.mass + mass_in[p] * dt;
            let mut have_e = pe.energy + energy_in[p] * dt;
            // Upkeep comes first, all or nothing.
            let due = upkeep[p] * dt;
            let need = if pe.upkeep_paid {
                due
            } else {
                upkeep[p] * UPKEEP_RESTART_SECS
            };
            pe.upkeep_paid = have_e >= need.max(due);
            let paid = if pe.upkeep_paid { due } else { 0.0 };
            have_e -= paid;
            let em = if mass_want[p] > have_m {
                have_m / mass_want[p]
            } else {
                1.0
            };
            let ee = if energy_want[p] > have_e {
                have_e / energy_want[p]
            } else {
                1.0
            };
            let e = em.min(ee).clamp(0.0, 1.0);
            eff[p] = e;
            let spent_m = mass_want[p] * e;
            let spent_e = energy_want[p] * e;
            mass_over[p] = (have_m - spent_m - mass_cap[p])
                .min(mass_in[p] * dt - spent_m)
                .max(0.0);
            energy_over[p] = (have_e - spent_e - energy_cap[p])
                .min(energy_in[p] * dt - paid - spent_e)
                .max(0.0);
            pe.mass_capacity = mass_cap[p];
            pe.energy_capacity = energy_cap[p];
            pe.mass = (have_m - spent_m).clamp(0.0, mass_cap[p]);
            pe.energy = (have_e - spent_e).clamp(0.0, energy_cap[p]);
            pe.mass_income = mass_in[p];
            pe.energy_income = energy_in[p];
            pe.mass_demand = mass_want[p] / dt;
            pe.energy_demand = energy_want[p] / dt + upkeep[p];
            pe.mass_expense = spent_m / dt;
            pe.energy_expense = (spent_e + paid) / dt;
            pe.energy_upkeep = upkeep[p];
            pe.efficiency = e;
        }

        // 6. Progress.
        let mut spawns_due: Vec<usize> = Vec::new();
        let mut upgraded: Vec<usize> = Vec::new();
        for &(p, used, _, _) in &uses {
            let Some(&e) = eff.get(usize::from(p)) else {
                continue;
            };
            if e <= 0.0 {
                continue;
            }
            let s = &mut self.structures;
            match used {
                Use::Site { row, dp } => {
                    let max = s.stype[row].def().health;
                    let d = dp * e;
                    s.build[row] = (s.build[row] + d).min(1.0);
                    if 1.0 - s.build[row] < 1e-5 {
                        s.build[row] = 1.0;
                    }
                    s.health[row] = (s.health[row] + (1.0 - SITE_START_HEALTH) * d * max).min(max);
                }
                Use::RepairStructure { row, hp } => {
                    let max = s.stype[row].def().health;
                    s.health[row] = (s.health[row] + hp * e).min(max);
                }
                Use::RepairUnit { row, hp } => {
                    let max = self.units.unit_type[row].def().health;
                    let h = &mut self.units.health[row];
                    *h = (*h + hp * e).min(max);
                }
                Use::Produce { row, dp } => {
                    let f = &mut s.factory[row];
                    f.progress = (f.progress + dp * e).min(1.0);
                    if 1.0 - f.progress < 1e-5 {
                        f.progress = 1.0;
                        spawns_due.push(row);
                    }
                }
                Use::Upgrade { row, dp } => {
                    let up = s.upgrade[row].get_or_insert(0.0);
                    *up = (*up + dp * e).min(1.0);
                    if 1.0 - *up < 1e-5 {
                        upgraded.push(row);
                    }
                }
            }
        }
        self.run_power_grid(&mass_over, &energy_over);

        // Finished units count toward the cap from here on. The sites of
        // tier 4 units have the first claim on a free place, as factories
        // would otherwise take every one: a finished site stands until its
        // owner is below the cap, and becomes its unit in the next phase 6.
        let mut pending = [0u32; MAX_PLAYERS];
        let s = &self.structures;
        for j in 0..s.len() {
            let p = usize::from(s.owner[j]);
            if s.stype[j].def().assembles.is_none()
                || !s.is_complete(j)
                || p >= n_players
                || self.match_state.is_defeated(p as u8)
                || self.economy.players[p].units + pending[p] >= UNIT_CAP
            {
                continue;
            }
            pending[p] += 1;
            self.events.push(Event {
                target: s.id[j],
                source: s.id[j],
                seq: 0,
                kind: EventKind::Assemble {
                    structure: s.handle_at(j),
                },
            });
        }
        // Factories that finished a unit: spawn it if the owner is below
        // the cap, or hold it until there is room.
        for j in 0..self.structures.len() {
            let f = self.structures.factory[j];
            if f.current.is_none() || f.progress < 1.0 || self.structures.upgrade[j].is_some() {
                continue;
            }
            let p = usize::from(self.structures.owner[j]);
            if p >= n_players || self.economy.players[p].units + pending[p] >= UNIT_CAP {
                continue;
            }
            pending[p] += 1;
            let unit_type = f.current.expect("checked above");
            let fp = self.structures.footprint[j];
            let (lo, hi) = fp.bounds();
            // Out of the factory's south side, spread across it so new
            // units do not queue up in single file.
            let spread = ((self.stats.spawned + u64::from(pending[p])) % 5) as f32 - 2.0;
            let x = 0.5 * (lo.x + hi.x) + spread * 0.2 * (hi.x - lo.x);
            let pos = Vec2::new(x, lo.y - 10.0);
            self.events.push(Event {
                target: EntityId::NONE,
                source: self.structures.id[j],
                seq: 0,
                kind: EventKind::Spawn {
                    owner: p as u8,
                    unit_type,
                    pos: self.heightmap.clamp(pos),
                    rally: Some(f.rally.map_or(Vec2::new(x, lo.y - 40.0), |r| {
                        r + Vec2::new(spread * 12.0, 0.0)
                    })),
                },
            });
            let f = &mut self.structures.factory[j];
            f.current = None;
            f.progress = 0.0;
            crate::lattice::line::finished(self, j, unit_type);
        }
        let _ = spawns_due;
        for j in upgraded {
            let s = &mut self.structures;
            let old = s.stype[j];
            let next = old.def().upgrade_to.expect("upgrading type has a next");
            s.stype[j] = next;
            s.upgrade[j] = None;
            let gain = next.def().health - old.def().health;
            s.health[j] = (s.health[j] + gain).min(next.def().health);
        }

        // 7. Shields.
        let s = &mut self.structures;
        let powered = |o: u8| self.economy.player(o).is_some_and(|pe| pe.upkeep_paid);
        for j in 0..s.len() {
            let Some(def) = s.stype[j].def().shield else {
                continue;
            };
            let up = s.build[j] >= 1.0 && powered(s.owner[j]);
            let sh = &mut s.shield[j];
            if !up {
                // Unbuilt or unpowered: down, and the recharge waits.
                *sh = ShieldState {
                    hp: 0.0,
                    down: def.recharge_ticks(),
                };
            } else {
                sh.recover(&def);
            }
        }
        // Personal shields need no energy.
        let u = &mut self.units;
        for (sh, t) in u.shield.iter_mut().zip(&u.unit_type) {
            if let Some(def) = &t.def().shield {
                sh.recover(def);
            }
        }
    }

    /// Phase 7, step 3: idle factories start pending upgrades, then take
    /// items from their groups' queues.
    fn assign_factories(&mut self) {
        let s = &mut self.structures;
        // Idle, working factories by (group, tier, ID).
        let mut idle: Vec<(u32, u8, EntityId, usize)> = Vec::new();
        for j in 0..s.len() {
            let t = s.stype[j].def();
            if !t.kind.is_factory() || !s.is_complete(j) || s.upgrade[j].is_some() {
                continue;
            }
            let f = &mut s.factory[j];
            if f.current.is_some() {
                continue;
            }
            if f.upgrade_pending {
                f.upgrade_pending = false;
                if t.upgrade_to.is_some() {
                    s.upgrade[j] = Some(0.0);
                }
                continue;
            }
            idle.push((f.group, t.tier, s.id[j], j));
        }
        if idle.is_empty() {
            return;
        }
        idle.sort_unstable();
        let mut k = 0;
        while k < idle.len() {
            let g = idle[k].0;
            let mut end = k;
            while end < idle.len() && idle[end].0 == g {
                end += 1;
            }
            let Some(group) = self.factory_groups.get_mut(g) else {
                k = end;
                continue;
            };
            let mut free: Vec<usize> = idle[k..end].iter().map(|x| x.3).collect();
            let len = group.queue.len();
            let mut q = 0;
            let mut seen = 0;
            while seen < len && !free.is_empty() {
                seen += 1;
                let ut = group.queue[q];
                let ud = ut.def();
                // The lowest tier that can build it; `free` is sorted by
                // tier, then ID.
                let pick = free.iter().position(|&j| {
                    let t = s.stype[j].def();
                    t.kind.makes(ud.layer) && t.tier >= ud.tier
                });
                let Some(at) = pick else {
                    q += 1;
                    continue;
                };
                let j = free.remove(at);
                s.factory[j].current = Some(ut);
                s.factory[j].progress = 0.0;
                group.queue.remove(q);
                if group.repeat {
                    group.queue.push(ut);
                }
            }
            k = end;
        }
    }
}

/// Energy spent on a complete structure of this type, upgrades included.
pub fn total_energy(t: StructureTypeId) -> f32 {
    let mut e = t.def().energy;
    let mut x = t;
    while let Some(f) = x.upgrade_from() {
        e += f.def().energy;
        x = f;
    }
    e
}
