//! Brood mechanics: nests, fusing and wreck eating.
//!
//! - *Nests* give their owner mass, unless an older one stands close by.
//! - *Fusing* turns several units of one type into one of the next type in
//!   their line. A set gathers in a move group of its own, whose members
//!   wait at their slots; once all wait, they fuse for a few seconds,
//!   holding their fire, and phase 6 replaces them. A member that dies or
//!   takes another order leaves the group, which cancels the set and
//!   frees the rest. The units used up leave no wrecks and are not losses.
//! - *Auto-fuse* is a setting of a factory group: its nests look for idle
//!   units round their rally points and fuse them.
//! - *Wreck eating*: idle combat units, and those on an attack-move with
//!   nothing to shoot at, take mass from a wreck beside them.
//! - The *colossus* splits into raiders when it dies.
//!
//! The types are in `unit_types/brood.rs` and `structure_types/brood.rs`.
//! See `docs/factions.md` for the rules.

use std::collections::BTreeMap;

use crate::codec::persist_struct;
use crate::economy::{MAX_PLAYERS, UNIT_CAP};
use crate::events::{Event, EventKind};
use crate::faction::Faction;
use crate::hash::StateHasher;
use crate::math::Vec2;
use crate::sim::{Sim, TICK_RATE_HZ};
use crate::structure_types::StructureKind;
use crate::unit_types::{Layer, UnitTypeId};
use crate::units::{NO_GROUP, Order, UnitHandle, move_flags};

/// Mass per second from a finished nest.
pub const NEST_INCOME: f32 = 0.4;
/// A nest pays only if no older finished nest of its owner stands this
/// close, in metres between centres.
pub const NEST_SPACING_M: f32 = 150.0;

/// Units of one type that fuse into the next.
pub const FUSE_COUNT: usize = 4;
/// T3 land units, of any type, that fuse into a colossus.
pub const COLOSSUS_COUNT: usize = 40;
/// How long fusing takes, once the units have gathered.
pub const FUSE_SECS: f32 = 5.0;
pub const COLOSSUS_SECS: f32 = 20.0;
/// A set that has not gathered after this long gives up. The units of a
/// colossus come from further apart, and some of them are slow.
const GATHER_SECS: f32 = 60.0;
const COLOSSUS_GATHER_SECS: f32 = 120.0;
/// The units must have come this close to the gathering point: some stop
/// up to 40 m early where the way is blocked. The corner slots of a
/// colossus's formation are 90 m out.
const GATHER_M: f32 = 80.0;
const COLOSSUS_GATHER_M: f32 = 140.0;
/// Units this close to a nest's rally point fuse if the nest is set to.
/// The T3 units of a colossus fill about half of the circle.
pub const RALLY_M: f32 = 150.0;
/// Ticks between a nest's looks at its rally point, staggered by ID.
const AUTO_PERIOD: u64 = 20;

/// A unit eats a wreck whose centre is this close to its edge, in metres.
pub const EAT_RANGE_M: f32 = 20.0;
/// Mass per second a unit takes from a wreck.
pub const EAT_RATE: f32 = 2.0;
/// The share of what a unit eats that its owner gains; the rest is lost.
/// Engineers reclaim the whole of a wreck, but have to go there.
pub const EAT_SHARE: f32 = 0.5;
/// Ticks between bites, staggered by ID: each takes the whole period's
/// mass.
const EAT_PERIOD: u64 = 10;

/// Raiders a dying colossus splits into: one for each unit in it.
pub const SPLIT_COUNT: u32 = COLOSSUS_COUNT as u32;
/// They appear on a ring this wide, clear of each other.
const SPLIT_RADIUS_M: f32 = 40.0;

/// Constants the mechanics depend on, for the balance fingerprint.
pub(crate) const BALANCE: &[f32] = &[
    NEST_INCOME,
    NEST_SPACING_M,
    FUSE_COUNT as f32,
    COLOSSUS_COUNT as f32,
    FUSE_SECS,
    COLOSSUS_SECS,
    GATHER_SECS,
    COLOSSUS_GATHER_SECS,
    GATHER_M,
    COLOSSUS_GATHER_M,
    RALLY_M,
    AUTO_PERIOD as f32,
    EAT_RANGE_M,
    EAT_RATE,
    EAT_SHARE,
    EAT_PERIOD as f32,
    SPLIT_COUNT as f32,
    SPLIT_RADIUS_M,
];

const fn ticks(secs: f32) -> u32 {
    (secs * TICK_RATE_HZ as f32) as u32
}

/// How many units fuse into one of type `into`.
pub fn fuse_count(into: UnitTypeId) -> usize {
    if into == UnitTypeId::COLOSSUS {
        COLOSSUS_COUNT
    } else {
        FUSE_COUNT
    }
}

fn fuse_ticks(into: UnitTypeId) -> u32 {
    if into == UnitTypeId::COLOSSUS {
        ticks(COLOSSUS_SECS)
    } else {
        ticks(FUSE_SECS)
    }
}

/// How long a set for `into` may gather, in ticks, and how close to the
/// gathering point its units must come.
fn gathering(into: UnitTypeId) -> (u32, f32) {
    if into == UnitTypeId::COLOSSUS {
        (ticks(COLOSSUS_GATHER_SECS), COLOSSUS_GATHER_M)
    } else {
        (ticks(GATHER_SECS), GATHER_M)
    }
}

/// A set of units that gathers to fuse, or is fusing.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Fusion {
    /// The members' move group, whose `fuse` is set. A member is in the
    /// set only while it is in the group.
    pub group: u32,
    pub into: UnitTypeId,
    pub members: Vec<UnitHandle>,
    /// The tick the set was ordered, and then the tick it began to fuse.
    pub since: u32,
    /// Whether the members have gathered.
    pub begun: bool,
}
persist_struct!(Fusion {
    group,
    into,
    members,
    since,
    begun
});

/// The state of Brood's mechanics.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct State {
    /// Per player, units made by fusing.
    pub uses: [u64; MAX_PLAYERS],
    /// Per player, units used up by fusing. They count neither as alive
    /// nor as dead.
    pub merged: [u64; MAX_PLAYERS],
    /// Sorted by group.
    pub fusions: Vec<Fusion>,
}
persist_struct!(State {
    uses,
    merged,
    fusions
});

impl State {
    /// Player `p`'s count for reports; see [`Sim::mechanic_uses`].
    pub fn uses(&self, p: u8) -> u64 {
        self.uses.get(usize::from(p)).copied().unwrap_or(0)
    }

    pub fn hash_into(&self, h: &mut StateHasher) {
        for &n in self.uses.iter().chain(&self.merged) {
            h.write_u64(n);
        }
        h.write_u64(self.fusions.len() as u64);
        for f in &self.fusions {
            h.write_u32x2(f.group, u32::from(f.into.0) | u32::from(f.begun) << 8);
            h.write_u32x2(f.since, f.members.len() as u32);
            for m in &f.members {
                h.write_u32x2(m.index, m.generation);
            }
        }
    }

    /// Progress from 0 to 1 of the set in `group`: 0 while it gathers.
    pub fn progress(&self, group: u32, tick: u32) -> Option<f32> {
        let k = self
            .fusions
            .binary_search_by_key(&group, |f| f.group)
            .ok()?;
        let f = &self.fusions[k];
        Some(if f.begun {
            (tick.saturating_sub(f.since) as f32 / fuse_ticks(f.into) as f32).min(1.0)
        } else {
            0.0
        })
    }
}

impl Sim {
    /// How far the set in which unit row `i` gathers or fuses has come, 0
    /// to 1: 0 while it gathers.
    pub fn fusing(&self, i: usize) -> Option<f32> {
        self.brood.progress(self.units.mv[i].group, self.tick)
    }
}

/// Checks loaded state, once types and owners are known to be valid, and
/// the invariants after a tick.
pub(crate) fn validate(sim: &Sim) -> Result<(), String> {
    let b = &sim.brood;
    for p in 0..MAX_PLAYERS {
        let n = b.uses[p].max(b.merged[p]);
        if n > 0 && sim.faction(p as u8) != Faction::Brood {
            return Err(format!(
                "player {p} is not Brood, but has used it {n} times"
            ));
        }
        // Each fused unit took at least a small set, and at most a
        // colossus's.
        if b.uses[p] > sim.stats.spawned
            || b.merged[p] > sim.stats.spawned
            || b.merged[p] < b.uses[p] * FUSE_COUNT as u64
            || b.merged[p] > b.uses[p] * COLOSSUS_COUNT as u64
        {
            return Err(format!(
                "player {p} fused {} units into {}",
                b.merged[p], b.uses[p]
            ));
        }
    }
    if b.merged.iter().sum::<u64>() > sim.stats.spawned - sim.stats.died {
        return Err("more units fused than were spawned".into());
    }
    for g in &sim.factory_groups.list {
        let ok = g.auto_fuse == 0
            || ((2..=4).contains(&g.auto_fuse) && sim.faction(g.owner) == Faction::Brood);
        if !ok {
            return Err(format!("factory group {} fuses to {}", g.id, g.auto_fuse));
        }
    }
    let u = &sim.units;
    if b.fusions.windows(2).any(|w| w[0].group >= w[1].group) {
        return Err("fusions are not sorted by group".into());
    }
    let mut fusing = 0;
    for f in &b.fusions {
        let bad = |what: &str| Err(format!("the fusion of group {} {what}", f.group));
        let Some(g) = sim.groups.get(f.group).filter(|g| g.fuse) else {
            return bad("has no group to gather in");
        };
        if sim.faction(g.owner) != Faction::Brood || f.since > sim.tick {
            return bad("is not possible");
        }
        if f.into.get().is_none() || f.members.len() != fuse_count(f.into) {
            return bad("has the wrong members");
        }
        for (k, &h) in f.members.iter().enumerate() {
            let Some(i) = u.dense_index(h) else {
                return bad("has a dead member");
            };
            if u.owner[i] != g.owner
                || u.mv[i].group != f.group
                || u.unit_type[i].def().fuses_into != Some(f.into)
                || u.mv[i].has(move_flags::FUSING) != f.begun
                || f.members[..k].contains(&h)
            {
                return bad("has a member that cannot fuse");
            }
        }
        fusing += if f.begun { f.members.len() } else { 0 };
    }
    // Every fuse group has a set, and only its members hold their fire.
    if sim.groups.list.iter().filter(|g| g.fuse).count() != b.fusions.len() {
        return Err("a group gathers to fuse without a fusion".into());
    }
    let holding = |m: &&crate::units::MoveState| m.has(move_flags::FUSING);
    if u.mv.iter().filter(holding).count() != fusing {
        return Err("a unit holds its fire to fuse without a fusion".into());
    }
    if u.mv
        .iter()
        .any(|m| m.has(move_flags::FUSING) && !m.has(move_flags::WAITING))
    {
        return Err("a unit fuses on the move".into());
    }
    Ok(())
}

/// Phase 1: a player's units among `units` part into sets that fuse.
pub(crate) fn order_fuse(sim: &mut Sim, player: u8, units: &[UnitHandle]) {
    if sim.faction(player) != Faction::Brood {
        return;
    }
    let mut rows: Vec<usize> = units
        .iter()
        .filter_map(|&h| sim.units.dense_index(h))
        .filter(|&i| sim.units.owner[i] == player)
        .collect();
    rows.sort_unstable();
    rows.dedup();
    fuse_rows(sim, &rows, u8::MAX);
}

/// Phase 1: sets how far a factory group's units fuse on their own.
pub(crate) fn set_auto_fuse(sim: &mut Sim, group: u32, tier: u8) {
    if let Some(g) = sim.factory_groups.get(group)
        && sim.faction(g.owner) == Faction::Brood
        && let Some(g) = sim.factory_groups.get_mut(group)
    {
        g.auto_fuse = if tier < 2 { 0 } else { tier.min(4) };
    }
}

/// Parts units of one player into sets of neighbours, one type of result
/// at a time, and sends each set to gather. Units already in a set, and
/// those with nothing to fuse into up to `max_tier`, are left alone.
fn fuse_rows(sim: &mut Sim, rows: &[usize], max_tier: u8) {
    let mut lines: BTreeMap<UnitTypeId, Vec<usize>> = BTreeMap::new();
    let u = &sim.units;
    for &i in rows {
        if let Some(into) = u.unit_type[i].def().fuses_into
            && into.def().tier <= max_tier
            && !sim.groups.get(u.mv[i].group).is_some_and(|g| g.fuse)
        {
            lines.entry(into).or_default().push(i);
        }
    }
    // Neighbours follow each other along a path that sweeps the map in
    // strips, to and fro.
    const STRIP_M: f32 = 48.0;
    let key = |i: usize| {
        let p = u.pos[i].xy() / STRIP_M;
        let (x, y) = (p.x as i32, p.y as i32);
        (y, if y % 2 == 0 { x } else { -x }, u.id[i])
    };
    for of in lines.values_mut() {
        of.sort_unstable_by_key(|&i| key(i));
    }
    for (into, of) in lines {
        for set in of.chunks_exact(fuse_count(into)) {
            gather(sim, set, into);
        }
    }
}

/// Sends units `rows` to their centre, to fuse into `into`.
fn gather(sim: &mut Sim, rows: &[usize], into: UnitTypeId) {
    let (centre, _, _) = sim.muster(rows);
    let centre = sim.heightmap.clamp(centre);
    let members = rows.iter().map(|&i| sim.units.handle_at(i)).collect();
    let group = sim.order_group(into.def().layer, rows, centre, Order::Move, None);
    if let Some(g) = sim.groups.get_mut(group) {
        g.fuse = true;
    }
    // Most sets are neighbours on open ground. Those need no route, and an
    // order to a whole army makes hundreds of sets in one tick.
    if into.def().layer == Layer::Land {
        for &i in rows {
            let u = &mut sim.units;
            let class = u.unit_type[i].def().clearance;
            if sim.nav.line_clear(u.pos[i].xy(), u.dest[i], class) {
                u.mv[i].flags = move_flags::DIRECT;
            }
        }
    }
    // Group IDs only grow, so the list stays sorted.
    sim.brood.fusions.push(Fusion {
        group,
        into,
        members,
        since: sim.tick,
        begun: false,
    });
}

/// The rows of a set's members, if all are alive and still in it.
fn members(sim: &Sim, f: &Fusion) -> Option<Vec<usize>> {
    let g = sim.groups.get(f.group)?;
    if !g.fuse || sim.match_state.is_defeated(g.owner) {
        return None;
    }
    f.members
        .iter()
        .map(|&h| {
            sim.units
                .dense_index(h)
                .filter(|&i| sim.units.mv[i].group == f.group)
        })
        .collect()
}

/// Frees what is left of a cancelled set, where it stands. If waypoints
/// were queued for it, the units go on to them instead.
fn release(sim: &mut Sim, f: &Fusion) {
    let gathers = sim.groups.get(f.group).is_some_and(|g| g.fuse);
    for &h in &f.members {
        if let Some(i) = sim.units.dense_index(h) {
            let m = &mut sim.units.mv[i];
            m.flags &= !move_flags::FUSING;
            if gathers && m.group == f.group {
                sim.units.clear_order(i);
            }
        }
    }
    if let Some(g) = sim.groups.get_mut(f.group) {
        g.fuse = false;
    }
}

/// Phase 2, after the engineers and before targets, plans and routes, so
/// that orders given here are routed in the same tick.
pub(crate) fn unit_logic(sim: &mut Sim) {
    let tick = sim.tick;
    let mut fusions = std::mem::take(&mut sim.brood.fusions);
    fusions.retain_mut(|f| {
        let Some(rows) = members(sim, f) else {
            release(sim, f);
            return false;
        };
        if f.begun {
            return true;
        }
        let (patience, reach) = gathering(f.into);
        let u = &sim.units;
        if rows.iter().all(|&i| u.mv[i].has(move_flags::WAITING)) {
            let goal = sim.groups.get(f.group).map_or(Vec2::ZERO, |g| g.goal);
            let far = |&i: &usize| (u.pos[i].xy() - goal).length() > reach;
            if !rows.iter().any(far) {
                for i in rows {
                    sim.units.mv[i].flags |= move_flags::FUSING;
                }
                f.begun = true;
                f.since = tick;
                return true;
            }
        } else if tick - f.since < patience {
            return true;
        }
        release(sim, f);
        false
    });
    sim.brood.fusions = fusions;
    auto_fuse(sim);
}

/// Nests of groups set to auto-fuse fuse the idle units round their rally
/// points. Each nest looks once in [`AUTO_PERIOD`] ticks, and nests that
/// share a rally point and a setting look once between them.
fn auto_fuse(sim: &mut Sim) {
    if sim.factory_groups.list.iter().all(|g| g.auto_fuse == 0) {
        return;
    }
    let tick = u64::from(sim.tick);
    let s = &sim.structures;
    let mut looks: Vec<(u8, u8, [u32; 2])> = Vec::new();
    for j in 0..s.len() {
        let f = &s.factory[j];
        if f.group == NO_GROUP
            || !(tick + s.id[j].0).is_multiple_of(AUTO_PERIOD)
            || !s.is_complete(j)
        {
            continue;
        }
        let tier = sim.factory_groups.get(f.group).map_or(0, |g| g.auto_fuse);
        if tier == 0 {
            continue;
        }
        let at = f.rally.unwrap_or_else(|| {
            // Units without a rally point stop just south of the nest.
            let (lo, hi) = s.footprint[j].bounds();
            Vec2::new(0.5 * (lo.x + hi.x), lo.y)
        });
        looks.push((s.owner[j], tier, [at.x.to_bits(), at.y.to_bits()]));
    }
    looks.sort_unstable();
    looks.dedup();
    let mut rows = Vec::new();
    for (owner, tier, at) in looks {
        let at = Vec2::new(f32::from_bits(at[0]), f32::from_bits(at[1]));
        rows.clear();
        let u = &sim.units;
        for layer in [Layer::Land, Layer::Air] {
            sim.spatial.for_each_near(layer, at, RALLY_M, |e| {
                let i = sim.spatial.layer(layer).rows[e] as usize;
                if u.owner[i] == owner
                    && u.mv[i].group == NO_GROUP
                    && u.target[i].is_none()
                    && !u.combat[i].engaged
                    && (u.pos[i].xy() - at).length() <= RALLY_M
                {
                    rows.push(i);
                }
            });
        }
        rows.sort_unstable();
        fuse_rows(sim, &rows, tier);
    }
}

/// Phase 6, after the queued events and before references to dead units
/// are dropped: sets that have fused long enough become one unit, and
/// those that lost a member this tick are freed. Returns whether it
/// removed any units.
pub(crate) fn resolve(sim: &mut Sim) -> bool {
    let mut removed = false;
    let mut fusions = std::mem::take(&mut sim.brood.fusions);
    fusions.retain(|f| {
        let Some(rows) = members(sim, f) else {
            release(sim, f);
            return false;
        };
        if !f.begun || sim.tick + 1 < f.since + fuse_ticks(f.into) {
            return true;
        }
        let u = &sim.units;
        let owner = u.owner[rows[0]];
        let heading = u.heading[rows[0]];
        let share = rows
            .iter()
            .map(|&i| u.health[i] / u.unit_type[i].def().health)
            .sum::<f32>()
            / rows.len() as f32;
        let (centre, _, _) = sim.muster(&rows);
        for &h in &f.members {
            sim.units.remove(h);
        }
        let n = rows.len();
        if let Some(pe) = sim.economy.player_mut(owner) {
            pe.units -= n as u32;
        }
        let p = usize::from(owner);
        sim.brood.merged[p] += n as u64;
        sim.brood.uses[p] += 1;
        sim.spawn(owner, f.into, sim.heightmap.clamp(centre), None);
        let i = sim.units.len() - 1;
        let max = f.into.def().health;
        sim.units.health[i] = (share * max).clamp(1.0, max);
        sim.units.heading[i] = heading;
        removed = true;
        false
    });
    sim.brood.fusions = fusions;
    removed
}

/// Raiders that a unit of type `t` splits into as it dies: as many as the
/// unit cap leaves room for beside the units due this tick, and none once
/// its owner is defeated.
pub(crate) fn split_count(sim: &Sim, owner: u8, t: UnitTypeId) -> u32 {
    if t != UnitTypeId::COLOSSUS || sim.match_state.is_defeated(owner) {
        return 0;
    }
    // The colossus itself still counts, and makes room for one.
    let units = sim.economy.player(owner).map_or(UNIT_CAP, |e| e.units);
    let due = sim.arriving.get(usize::from(owner)).map_or(0, |&n| n);
    (UNIT_CAP + 1).saturating_sub(units + due).min(SPLIT_COUNT)
}

/// The mass that `n` raiders take out of the wreck.
pub(crate) fn split_mass(n: u32) -> f32 {
    n as f32 * UnitTypeId::RAIDER.def().mass
}

/// Phase 6: puts `n` raiders round where a colossus died.
pub(crate) fn split(sim: &mut Sim, owner: u8, at: Vec2, n: u32) {
    for k in 0..n {
        let a = std::f32::consts::TAU * k as f32 / n as f32;
        let p = at + Vec2::new(libm::cosf(a), libm::sinf(a)) * SPLIT_RADIUS_M;
        sim.spawn(owner, UnitTypeId::RAIDER, sim.heightmap.clamp(p), None);
    }
}

/// Phase 7, with the engineers' reclaim, and like it outside the income
/// multiplier: Brood's land combat units bite the wrecks beside them, if
/// they are idle or on an attack-move, and have nothing to shoot at.
/// `mass_in` is in units per second.
pub(crate) fn eat_wrecks(sim: &mut Sim, mass_in: &mut [f32; MAX_PLAYERS], dt: f32) {
    if sim.wrecks.is_empty() {
        return;
    }
    let tick = u64::from(sim.tick);
    for i in 0..sim.units.len() {
        let u = &sim.units;
        if !(tick + u.id[i].0).is_multiple_of(EAT_PERIOD) {
            continue;
        }
        let t = u.unit_type[i].def();
        let p = usize::from(u.owner[i]);
        if t.faction != Some(Faction::Brood)
            || t.layer != Layer::Land
            || t.weapons.is_empty()
            || p >= MAX_PLAYERS
            || sim.factions.get(u.owner[i]) != Faction::Brood
            || u.combat[i].engaged
            || u.mv[i].has(move_flags::FUSING)
            || !(u.target[i].is_none() || u.order[i] == Order::AttackMove)
        {
            continue;
        }
        let (at, source) = (u.pos[i].xy(), u.id[i]);
        let Some(wreck) = sim.nearest_wreck(at, EAT_RANGE_M + t.radius) else {
            continue;
        };
        let Some(k) = sim.wrecks.dense_index(wreck) else {
            continue;
        };
        let m = &mut sim.wrecks.mass[k];
        let take = (EAT_RATE * EAT_PERIOD as f32 * dt).min(*m);
        *m -= take;
        mass_in[p] += EAT_SHARE * take / dt;
        if *m <= 0.0 {
            *m = 0.0;
            sim.events.push(Event {
                target: sim.wrecks.id[k],
                source,
                seq: 0,
                kind: EventKind::RemoveWreck { wreck },
            });
        }
    }
}

/// Phase 7: changes each player's income of mass and energy, in units per
/// second, before the income multiplier applies.
pub(crate) fn income(sim: &Sim, mass: &mut [f32; MAX_PLAYERS], _energy: &mut [f32; MAX_PLAYERS]) {
    for j in 0..sim.structures.len() {
        if nest_pays(sim, j)
            && let Some(m) = mass.get_mut(usize::from(sim.structures.owner[j]))
        {
            *m += NEST_INCOME;
        }
    }
}

/// Whether structure `j` is a finished nest with no older finished nest
/// of its owner within [`NEST_SPACING_M`].
fn nest_pays(sim: &Sim, j: usize) -> bool {
    let s = &sim.structures;
    let nest = |k: usize| s.stype[k].def().kind == StructureKind::Nest && s.is_complete(k);
    if !nest(j) {
        return false;
    }
    let c = s.footprint[j].centre();
    let mut pays = true;
    sim.structure_grid.for_each_near(c, NEST_SPACING_M, |k| {
        pays &= !(s.owner[k] == s.owner[j]
            && s.id[k] < s.id[j]
            && nest(k)
            && (s.footprint[k].centre() - c).length() < NEST_SPACING_M);
    });
    pays
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::commands::{Command, CommandKind};
    use crate::heightmap::Heightmap;
    use crate::map::MapInfo;
    use crate::save::SaveInfo;

    /// Four raiders of player 0, which plays Brood, that began to fuse a
    /// moment ago.
    fn fusing() -> Sim {
        let info = MapInfo {
            starts: vec![Vec2::new(300.0, 300.0), Vec2::new(1_700.0, 1_700.0)],
            deposits: vec![],
        };
        let map = Arc::new(Heightmap::flat(201, 201));
        let mut sim = Sim::new_match(3, map, Arc::new(info), 2);
        sim.set_faction(0, Faction::Brood);
        let order = |sim: &mut Sim, seq, kind| {
            sim.insert_command(Command {
                tick: sim.tick,
                player: 0,
                seq,
                kind,
            })
            .unwrap();
        };
        for k in 0..5u32 {
            let kind = CommandKind::DebugSpawn {
                pos: Vec2::new(900.0 + 20.0 * k as f32, 900.0),
                unit_type: UnitTypeId::RAIDER,
            };
            order(&mut sim, k, kind);
        }
        sim.tick();
        let raiders = |i: &usize| sim.units.unit_type[*i] == UnitTypeId::RAIDER;
        let units: Vec<_> = (0..sim.units.len()).filter(raiders).collect();
        let units = units.iter().map(|&i| sim.units.handle_at(i)).collect();
        order(&mut sim, 0, CommandKind::Fuse { units });
        for _ in 0..200 {
            sim.tick();
            if sim.brood.fusions[0].begun {
                sim.tick();
                return sim;
            }
        }
        panic!("the set never gathered");
    }

    #[test]
    fn a_fused_unit_keeps_the_mean_health_share() {
        let mut sim = fusing();
        let members = sim.brood.fusions[0].members.clone();
        for (h, share) in members.into_iter().zip([1.0, 0.5, 0.25, 0.25]) {
            let i = sim.units.dense_index(h).unwrap();
            sim.units.health[i] = share * UnitTypeId::RAIDER.def().health;
        }
        for _ in 0..fuse_ticks(UnitTypeId::MAULER) {
            sim.tick();
            sim.check_invariants().unwrap();
        }
        let is = |i: &usize| sim.units.unit_type[*i] == UnitTypeId::MAULER;
        let i = (0..sim.units.len()).find(is).unwrap();
        let share = sim.units.health[i] / UnitTypeId::MAULER.def().health;
        assert!((share - 0.5).abs() < 1e-4, "{share}");
    }

    /// Fusions that could not have come about are refused on load, with
    /// their own reason.
    #[test]
    fn tampered_fusions_are_refused() {
        let load = |sim: &Sim| {
            let bytes = sim.save(&SaveInfo::default());
            Sim::load(&bytes, Some(sim)).map(|_| ())
        };
        let sim = fusing();
        load(&sim).expect("the unchanged save loads");
        type Change = fn(&mut Sim);
        let changes: [(Change, &str); 16] = [
            (|s| s.brood.fusions.clear(), "without a fusion"),
            (|s| s.brood.fusions[0].group += 1, "no group"),
            (|s| s.groups.list[0].fuse = false, "no group"),
            (|s| s.brood.fusions[0].since = s.tick + 1, "not possible"),
            (
                |s| s.brood.fusions[0].into = UnitTypeId(250),
                "wrong members",
            ),
            (
                |s| s.brood.fusions[0].into = UnitTypeId::LOBBER,
                "cannot fuse",
            ),
            (
                |s| s.brood.fusions[0].into = UnitTypeId::COLOSSUS,
                "wrong members",
            ),
            (|s| s.brood.fusions[0].members.truncate(3), "wrong members"),
            (
                |s| s.brood.fusions[0].members[0].generation += 1,
                "dead member",
            ),
            (
                |s| {
                    let h = s.brood.fusions[0].members[1];
                    s.brood.fusions[0].members[0] = h;
                },
                "cannot fuse",
            ),
            (|s| s.brood.fusions[0].begun = false, "cannot fuse"),
            (
                |s| {
                    let twin = s.brood.fusions[0].clone();
                    s.brood.fusions.push(twin);
                },
                "not sorted",
            ),
            (
                |s| {
                    let idle = |i: &usize| {
                        s.units.mv[*i].group == NO_GROUP
                            && s.units.unit_type[*i] == UnitTypeId::RAIDER
                    };
                    let i = (0..s.units.len()).find(idle).unwrap();
                    s.units.mv[i].flags |= move_flags::FUSING;
                },
                "holds its fire",
            ),
            (|s| s.brood.uses[0] = 1, "fused 0 units into 1"),
            (|s| s.brood.uses[0] = u64::MAX, "fused 0 units"),
            (
                |s| {
                    s.brood.uses[1] = 1;
                    s.brood.merged[1] = 4;
                },
                "has used it",
            ),
        ];
        for (k, (change, why)) in changes.into_iter().enumerate() {
            let mut bad = sim.clone();
            change(&mut bad);
            let e = load(&bad).expect_err(why).to_string();
            assert!(e.contains(why), "change {k}: {e}");
        }
        let mut bad = sim.clone();
        let g = bad.factory_groups.push(1);
        bad.factory_groups.get_mut(g).unwrap().auto_fuse = 2;
        assert!(load(&bad).unwrap_err().to_string().contains("fuses to 2"));
    }
}
