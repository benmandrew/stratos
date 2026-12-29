//! Brood's strategy: spread nests and extractors over the map, breed T1
//! units in every nest, and fuse the crowd at the rally point ever higher.
//!
//! The army layer is the shared one, which sends whatever waits at the
//! rally point in waves. This module runs the base: one group of nests,
//! whose auto-fuse tier rises with the match, drones that keep building
//! nests as long as the economy carries them, and, late, sets of T3 units
//! that fuse into a colossus. Units that wait at the rally point or the
//! staging point also walk to the wrecks beside them, and eat.

use std::collections::BTreeMap;

use sim::brood::{COLOSSUS_COUNT, FUSE_COUNT, NEST_SPACING_M, RALLY_M};
use sim::{
    CommandKind, Footprint, Layer, OwnUnitInfo, StructureKind, StructureTypeId as S, UNIT_CAP,
    UnitHandle, UnitTypeId as U, Vec2,
};

use super::army::{Role, role};
use super::economy::{Upgrade, complete, scheduled};
use super::{Brain, stream};

/// What the nests build, by weight.
const MIX: [(U, u32); 5] = [
    (U::RAIDER, 9),
    (U::SPITTER, 5),
    (U::NEEDLER, 2),
    (U::WASP, 1),
    (U::STINGER, 1),
];
/// The weight of anti-air types is multiplied by this while the enemy
/// comes by air.
const AA_BOOST: u32 = 3;
/// Aircraft come once the ground army is up.
const AIR_TICK: u32 = 6_000;
const MAX_GNATS: usize = 2;
/// Drones wanted: at the start, one more each this many ticks, and one
/// more per this many nests, up to the most.
const DRONES: usize = 5;
const DRONE_TICKS: u32 = 600;
const NESTS_PER_DRONE: usize = 3;
const MAX_DRONES: usize = 40;
/// Drones on their way at once, for each nest.
const DRONES_PER_NEST: usize = 2;
/// Nests breed only drones until this tick.
const ARMY_TICK: u32 = 900;
/// Units queued per nest.
const QUEUE_PER_NEST: usize = 2;
/// How far the group fuses at the rally point, from each tick on.
const AUTO_FUSE: [(u8, u32); 3] = [(0, 0), (2, 3_600), (3, 12_000)];
/// Nests wanted: one, then one more each this many ticks, up to the most.
/// Rich players build more while mass piles up.
const NEST_TICKS: u32 = 700;
const MAX_NESTS: usize = 60;
/// Nests stand this far apart, a little beyond the distance within which
/// only one of them pays.
const NEST_GRID_M: f32 = NEST_SPACING_M + 10.0;
/// The nest grid reaches this many steps from the base.
const NEST_REACH: i32 = 14;
/// Extractors are built on deposits this far from the base, from each
/// tick on: earlier and further than Bastion's.
const EXPANSION: [(f32, u32); 4] = [
    (600.0, 0),
    (2_200.0, 1_200),
    (4_000.0, 3_600),
    (6_000.0, 7_200),
];
const UPGRADES: [Upgrade; 3] = [
    (S::SIPHON_T1, 2_400, usize::MAX),
    (S::POWER_CELL_T1, 4_200, usize::MAX),
    (S::SPINE_TURRET_T1, 7_200, 6),
];
/// Radar and turrets wanted from each tick on: (type, count, tick).
const DEFENCES: [(S, usize, u32); 7] = [
    (S::FEELER, 1, 1_200),
    (S::SPINE_TURRET_T1, 2, 3_600),
    (S::NEEDLE_TURRET, 2, 3_600),
    (S::NEEDLE_TURRET, 4, 6_600),
    (S::SPINE_TURRET_T1, 4, 7_200),
    (S::NEEDLE_TURRET, 8, 10_800),
    (S::SPINE_TURRET_T1, 8, 12_000),
];
/// Energy per unit of mass that Brood's types cost, with a share ahead of
/// it and a margin.
const ENERGY_PER_MASS: f32 = 8.5;
const ENERGY_AHEAD: f32 = 1.2;
const ENERGY_MARGIN: f32 = 30.0;
/// From this tick on, T3 units at the rally point fuse into colossi, while
/// the player has fewer than one for each this many ticks more.
const COLOSSUS_TICK: u32 = 21_000;
const COLOSSUS_TICKS: u32 = 3_000;
/// With at least this mass income, T3 units stay at the rally point until
/// there are enough of them: waves would otherwise take them all.
const COLOSSUS_INCOME: f32 = 60.0;
/// Waiting units go for wrecks this close to the rally or staging point,
/// one to each, and this many at most in one think.
const FEED_RADIUS_M: f32 = 400.0;
const FEEDERS: usize = 16;

pub(super) fn plan(b: &mut Brain) {
    let saving = b.start_upgrades(&UPGRADES);
    b.run_nests(saving);
    b.task_engineers(|b, _, here, reach, id| b.next_brood_build(here, reach, id));
    b.fuse_colossus();
    b.fuse_waiting();
    b.feed();
    b.army();
}

impl Brain<'_> {
    /// Keeps the nests in one group with a rally point, its auto-fuse tier
    /// and its queue up to date.
    fn run_nests(&mut self, saving: bool) {
        let pending = |f: fn(&CommandKind) -> bool| self.s.pending.iter().any(|c| f(&c.kind));
        let pending_admin = pending(|c| {
            matches!(
                c,
                CommandKind::JoinGroup { .. }
                    | CommandKind::SetRally { .. }
                    | CommandKind::SetAutoFuse { .. }
            )
        });
        let pending_queue = pending(|c| matches!(c, CommandKind::QueueUnits { .. }));
        let nests: Vec<_> = self
            .structures()
            .iter()
            .filter(|s| s.info.stype.def().kind == StructureKind::Nest)
            .collect();
        let Some(main) = nests.iter().find(|s| complete(s)) else {
            return;
        };
        let group = main.factory.group;
        let Some(group) = self.s.groups.iter().find(|g| g.id == group) else {
            return;
        };
        let factories = vec![main.info.handle];
        if !pending_admin {
            let strays: Vec<_> = nests
                .iter()
                .filter(|s| s.factory.group != group.id)
                .map(|s| s.info.handle)
                .collect();
            if !strays.is_empty() {
                self.push(CommandKind::JoinGroup {
                    factories: strays,
                    group_of: main.info.handle,
                });
            }
            let unrallied: Vec<_> = nests
                .iter()
                .filter(|s| s.factory.rally.is_none())
                .map(|s| s.info.handle)
                .collect();
            if !unrallied.is_empty() {
                self.push(CommandKind::SetRally {
                    structures: unrallied,
                    pos: self.clamp(self.rally),
                });
            }
            let tier = scheduled(&AUTO_FUSE, self.tick);
            if group.auto_fuse != tier {
                self.push(CommandKind::SetAutoFuse {
                    factories: factories.clone(),
                    tier,
                });
            }
        }
        if pending_queue {
            return;
        }
        let finished = nests.iter().filter(|s| complete(s)).count();
        let e = self.s.economy;
        let coming = |t: U| {
            group.queue.iter().filter(|&&q| q == t).count()
                + nests
                    .iter()
                    .filter(|s| s.factory.current == Some(t))
                    .count()
        };
        let have = |t: U| {
            let own = self.s.units.iter();
            own.filter(|u| u.info.unit_type == t).count() + coming(t)
        };
        let mut counts: Vec<(U, u32)> = Vec::new();
        let mut add = |t: U, n: usize| {
            if n == 0 {
                return;
            }
            match counts.iter_mut().find(|c| c.0 == t) {
                Some(c) => c.1 += n as u32,
                None => counts.push((t, n as u32)),
            }
        };
        let want = DRONES + (self.tick / DRONE_TICKS) as usize + nests.len() / NESTS_PER_DRONE;
        let short = want.min(MAX_DRONES).saturating_sub(have(U::DRONE));
        add(
            U::DRONE,
            short.min((DRONES_PER_NEST * finished).saturating_sub(coming(U::DRONE))),
        );
        let per_nest =
            if self.tick < ARMY_TICK || saving || e.efficiency < 0.7 || e.units + 20 >= UNIT_CAP {
                0
            } else if e.efficiency < 0.95 {
                1
            } else {
                QUEUE_PER_NEST
            };
        let enemy = &self.s.enemy_units;
        let flying = enemy
            .iter()
            .filter(|u| u.unit_type.def().layer == Layer::Air)
            .count();
        let boost = if flying >= 6 && 3 * flying >= enemy.len() {
            AA_BOOST
        } else {
            1
        };
        let weight = |t: U, w: u32| match t {
            U::WASP | U::STINGER if self.tick < AIR_TICK && boost == 1 => 0,
            U::NEEDLER | U::WASP => w * boost,
            _ => w,
        };
        let total: u32 = MIX.iter().map(|&(t, w)| weight(t, w)).sum();
        let missing = (per_nest * finished).saturating_sub(group.queue.len());
        if missing > 0 && self.tick >= 2 * ARMY_TICK && have(U::GNAT) < MAX_GNATS {
            add(U::GNAT, 1);
        }
        for k in 0..missing {
            let mut r = (self.rand(k as u64, stream::MIX) % u64::from(total)) as u32;
            for (t, w) in MIX.map(|(t, w)| (t, weight(t, w))) {
                if r < w {
                    add(t, 1);
                    break;
                }
                r -= w;
            }
        }
        for (unit_type, count) in counts {
            self.push(CommandKind::QueueUnits {
                factories: factories.clone(),
                unit_type,
                count,
            });
        }
    }

    /// The free spot for a nest nearest the base, on a grid that lets
    /// every nest pay.
    fn nest_site(&self, max_reach: f32) -> Option<(S, Vec2, Footprint)> {
        let nest = |t: S| t.def().kind == StructureKind::Nest;
        let own: Vec<Vec2> = self
            .structures()
            .iter()
            .filter(|s| nest(s.info.stype))
            .map(|s| s.info.footprint.centre())
            .chain(
                self.planned
                    .iter()
                    .filter(|p| nest(p.0))
                    .map(|p| p.1.centre()),
            )
            .collect();
        let anchor = self.base + self.forward * 110.0;
        let mut offsets: Vec<(i32, i32)> = (-NEST_REACH..=NEST_REACH)
            .flat_map(|i| (-NEST_REACH..=NEST_REACH).map(move |j| (i, j)))
            .collect();
        offsets.sort_unstable_by_key(|&(i, j)| (i * i + j * j, i, j));
        offsets.into_iter().find_map(|(i, j)| {
            let pos = anchor + Vec2::new(i as f32, j as f32) * NEST_GRID_M;
            if (pos - self.base).length() > max_reach {
                return None;
            }
            let fp = self.s.map.site(S::NEST, pos)?;
            let at = fp.centre();
            let pays = own.iter().all(|&o| (o - at).length() > NEST_SPACING_M);
            (pays && self.clear(&fp) && !self.threatened(at)).then_some((S::NEST, pos, fp))
        })
    }

    /// The most urgent structure for a drone or the commander, as
    /// [`Brain::next_build`] is for Bastion: a nest, then power, deposits,
    /// more nests, and defences last.
    fn next_brood_build(
        &self,
        here: Vec2,
        max_reach: f32,
        entity: u64,
    ) -> Option<(S, Vec2, Footprint)> {
        let e = &self.s.economy;
        let tick = self.tick;
        let try_build = |t: S| {
            self.site(t, here, 0.0, entity)
                .map(|(pos, fp)| (t, pos, fp))
        };
        let nests = self.count_kind(StructureKind::Nest);
        if nests == 0 {
            return self.nest_site(max_reach);
        }
        let (mass, energy, upkeep) = self.projected_income();
        let want = ENERGY_AHEAD * ENERGY_PER_MASS * mass + upkeep + ENERGY_MARGIN;
        let need = ENERGY_PER_MASS * e.mass_income + upkeep;
        let empty = e.energy < 0.2 * e.energy_capacity;
        if (energy < want && empty || energy < need)
            && let Some(b) = try_build(S::POWER_CELL_T1)
        {
            return Some(b);
        }
        let overflow = e.mass >= 0.85 * e.mass_capacity;
        if overflow
            && e.mass_income >= 10.0
            && self.count(S::MASS_VAT) < 6
            && let Some(b) = try_build(S::MASS_VAT)
        {
            return Some(b);
        }
        let reach = scheduled(&EXPANSION, tick).min(max_reach);
        if let Some((pos, fp)) = self.site(S::SIPHON_T1, here, reach, entity) {
            return Some((S::SIPHON_T1, pos, fp));
        }
        for &(t, n, after) in &DEFENCES {
            // An upgraded turret still counts.
            let have = self.count(t)
                + if t == S::SPINE_TURRET_T1 {
                    self.count(S::SPINE_TURRET_T2)
                } else {
                    0
                };
            if tick >= after
                && have < n
                && let Some(b) = try_build(t)
            {
                return Some(b);
            }
        }
        let due = nests < 1 + (tick / NEST_TICKS) as usize && e.efficiency >= 0.8;
        if (due || e.mass >= 0.6 * e.mass_capacity)
            && nests < MAX_NESTS
            && let Some(b) = self.nest_site(max_reach)
        {
            return Some(b);
        }
        if energy < want
            && e.energy < 0.9 * e.energy_capacity
            && let Some(b) = try_build(S::POWER_CELL_T1)
        {
            return Some(b);
        }
        if e.energy >= 0.85 * e.energy_capacity
            && e.energy_income >= 300.0
            && self.count(S::ENERGY_VAT) < 3
            && let Some(b) = try_build(S::ENERGY_VAT)
        {
            return Some(b);
        }
        None
    }

    /// Late in the match, fuses the T3 land units nearest the rally point
    /// into a colossus, and keeps them out of the waves until there are
    /// enough, unless the base is under threat.
    fn fuse_colossus(&mut self) {
        let Some(late) = self.tick.checked_sub(COLOSSUS_TICK) else {
            return;
        };
        let own = |t: U| {
            let units = self.s.units.iter();
            units.filter(|u| u.info.unit_type == t).count()
        };
        if own(U::COLOSSUS) > (late / COLOSSUS_TICKS) as usize {
            return;
        }
        let mut waiting: Vec<(f32, &OwnUnitInfo)> = self
            .free_units()
            .filter(|u| u.info.unit_type.def().fuses_into == Some(U::COLOSSUS) && self.waiting(u))
            .map(|u| ((u.info.pos.xy() - self.rally).length_squared(), u))
            .collect();
        waiting.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.info.id.cmp(&b.1.info.id)));
        waiting.truncate(COLOSSUS_COUNT);
        let units: Vec<UnitHandle> = waiting.iter().map(|w| w.1.info.handle).collect();
        let enough = units.len() == COLOSSUS_COUNT;
        if enough || (self.s.economy.mass_income >= COLOSSUS_INCOME && self.threat().is_none()) {
            self.mark_busy(&units);
        }
        if enough {
            self.push(CommandKind::Fuse { units });
        }
    }

    /// Fuses land units that wait at the rally point, but too far out in
    /// the crowd for the nests' auto-fuse, up to the same tier.
    fn fuse_waiting(&mut self) {
        let tier = scheduled(&AUTO_FUSE, self.tick);
        let mut kinds: BTreeMap<U, Vec<UnitHandle>> = BTreeMap::new();
        for u in self.free_units() {
            let into = u.info.unit_type.def().fuses_into;
            let far = (u.info.pos.xy() - self.rally).length() > RALLY_M;
            if into.is_some_and(|t| t.def().tier <= tier)
                && role(u.info.unit_type) == Role::Land
                && far
                && self.waiting(u)
            {
                kinds
                    .entry(u.info.unit_type)
                    .or_default()
                    .push(u.info.handle);
            }
        }
        let units: Vec<UnitHandle> = kinds
            .into_values()
            .flat_map(|mut v| {
                v.truncate(v.len() / FUSE_COUNT * FUSE_COUNT);
                v
            })
            .collect();
        if !units.is_empty() {
            self.mark_busy(&units);
            self.push(CommandKind::Fuse { units });
        }
    }

    /// Sends the nearest land unit waiting at the rally point to each
    /// wreck beside it. It eats once it stands there.
    fn feed(&mut self) {
        let rally = self.rally;
        let mut wrecks: Vec<(f32, Vec2)> = self
            .s
            .wrecks
            .iter()
            .map(|w| ((w.pos.xy() - rally).length(), w.pos.xy()))
            .filter(|w| w.0 < FEED_RADIUS_M)
            .collect();
        wrecks.sort_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then(a.1.x.total_cmp(&b.1.x))
                .then(a.1.y.total_cmp(&b.1.y))
        });
        let mut eaters: Vec<(UnitHandle, Vec2)> = self
            .free_units()
            .filter(|u| {
                role(u.info.unit_type) == Role::Land
                    && u.move_target.is_none()
                    && !u.engaged
                    && (u.info.pos.xy() - rally).length() < FEED_RADIUS_M
            })
            .map(|u| (u.info.handle, u.info.pos.xy()))
            .collect();
        for (_, at) in wrecks.into_iter().take(FEEDERS) {
            let nearest = eaters
                .iter()
                .enumerate()
                .map(|(k, e)| ((e.1 - at).length(), k))
                .min_by(|a, b| a.0.total_cmp(&b.0));
            let Some((d, k)) = nearest else {
                return;
            };
            let (unit, _) = eaters.swap_remove(k);
            // One that stands beside the wreck eats already.
            if d > 15.0 {
                self.mark_busy(&[unit]);
                self.push(CommandKind::AttackMove {
                    units: vec![unit],
                    target: at,
                });
            }
        }
    }
}
