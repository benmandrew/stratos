//! The strategic layer: economy, factories, engineers and upgrades.

use sim::{
    Active, CommandKind, Faction, Footprint, Job, Layer, OwnStructureInfo, StructureKind,
    StructureTypeId as S, Target, UNIT_CAP, UnitTypeId as U, Vec2,
};

use super::army::{Role, role};
use super::transport::{LIFT_M, TRANSPORTS};
use super::{Brain, stream};

/// Production mixes by tier: land, then air. A group draws from every
/// tier up to its highest, with its highest tier weighted up.
const LAND_MIX: [&[(U, u32)]; 3] = [
    &[
        (U::LIGHT_TANK, 6),
        (U::SCOUT, 1),
        (U::LIGHT_ARTILLERY, 2),
        (U::MOBILE_AA, 2),
    ],
    &[
        (U::MAIN_BATTLE_TANK, 5),
        (U::MISSILE_LAUNCHER, 2),
        (U::MOBILE_FLAK, 2),
    ],
    &[
        (U::ASSAULT_WALKER, 3),
        (U::HEAVY_ARTILLERY, 1),
        (U::HEAVY_AA, 1),
        (U::SNIPER, 1),
    ],
];
/// More artillery, against an enemy that plays Brood and comes in crowds.
const LAND_MIX_AGAINST_BROOD: [&[(U, u32)]; 3] = [
    &[
        (U::LIGHT_TANK, 5),
        (U::SCOUT, 1),
        (U::LIGHT_ARTILLERY, 5),
        (U::MOBILE_AA, 2),
    ],
    &[
        (U::MAIN_BATTLE_TANK, 5),
        (U::MISSILE_LAUNCHER, 2),
        (U::MOBILE_FLAK, 2),
    ],
    &[
        (U::ASSAULT_WALKER, 3),
        (U::HEAVY_ARTILLERY, 3),
        (U::HEAVY_AA, 1),
        (U::SNIPER, 1),
    ],
];
const AIR_MIX: [&[(U, u32)]; 3] = [
    &[(U::INTERCEPTOR, 3), (U::LIGHT_BOMBER, 2), (U::AIR_SCOUT, 1)],
    &[(U::GUNSHIP, 3), (U::INTERCEPTOR, 1)],
    &[
        (U::AIR_SUPERIORITY, 2),
        (U::STRATEGIC_BOMBER, 2),
        (U::HEAVY_GUNSHIP, 2),
    ],
];
/// Bombers rather than fighters, for the same reason.
const AIR_MIX_AGAINST_BROOD: [&[(U, u32)]; 3] = [
    &[(U::INTERCEPTOR, 1), (U::LIGHT_BOMBER, 3), (U::AIR_SCOUT, 1)],
    AIR_MIX[1],
    AIR_MIX[2],
];
/// Weight factor of a group's highest tier in its mix.
const TOP_TIER_WEIGHT: u32 = 3;
/// A group's queue is topped up when it holds fewer than this many units
/// per factory.
const QUEUE_PER_FACTORY: usize = 2;
/// Most scouts and air scouts kept at once.
const MAX_SCOUTS: usize = 3;
const MAX_AIR_SCOUTS: usize = 2;

/// An upgrade wanted: (from type, earliest tick, most structures of the
/// kind at the higher tier). Ticks are at 10 per second.
pub(super) type Upgrade = (S, u32, usize);
/// What an engineer builds next: see [`Brain::next_build`].
pub(super) type NextBuild = fn(&Brain, u8, Vec2, f32, u64) -> Option<(S, Vec2, Footprint)>;

/// Upgrades in priority order, the next factory tier first.
const UPGRADES: [Upgrade; 6] = [
    (S::LAND_FACTORY_T2, 5_400, 2),
    (S::AIR_FACTORY_T2, 6_600, 1),
    (S::MASS_EXTRACTOR_T1, 1_500, usize::MAX),
    (S::LAND_FACTORY_T1, 2_400, 5),
    (S::AIR_FACTORY_T1, 3_600, 2),
    (S::MASS_EXTRACTOR_T2, 5_400, usize::MAX),
];
/// Mass kept in store before starting an upgrade.
const UPGRADE_RESERVE: f32 = 150.0;
/// Extractors upgrade only from this mass income on.
const EXTRACTOR_UPGRADE_INCOME: f32 = 12.0;
/// From this mass income on, production holds back for a due extractor
/// upgrade as it does for a factory upgrade.
const EXTRACTOR_SAVE_INCOME: f32 = 25.0;
/// Bastion and Lattice start extractor upgrades from their running income
/// while at least this share of the energy store is full. They spend twice
/// what they earn, so waiting for mass in store would delay T2 by ten
/// minutes or more.
const UPGRADE_ENERGY: f32 = 0.1;
/// A power cell upgrades only while the energy income is less than this
/// many times what the player needs: 440 mass is too much for spare power.
const POWER_AHEAD: f32 = 1.5;
const POWER_PER_MASS: f32 = 10.0;
/// Upgrades that Bastion runs at once beyond the usual number.
const BASTION_UPGRADES: usize = 1;
/// Factories of each kind wanted from each tick on.
const LAND_FACTORIES: [(usize, u32); 6] = [
    (1, 0),
    (2, 1_800),
    (3, 3_600),
    (4, 5_400),
    (6, 7_200),
    (8, 9_000),
];
const AIR_FACTORIES: [(usize, u32); 6] = [
    (1, 3_000),
    (2, 6_000),
    (3, 8_400),
    (4, 9_600),
    (6, 13_200),
    (8, 16_800),
];
/// More land factories are built while mass piles up, up to this many.
const MAX_LAND_FACTORIES: usize = 48;
/// Each this much mass income, in mass per second, allows one more set of
/// factory upgrades: a factory drains about 7 mass/s.
const UPGRADE_SET_INCOME: f32 = 100.0;
/// Radar, turrets and strategic structures wanted from each tick on:
/// (type, count, tick).
const DEFENCES: [(S, usize, u32); 10] = [
    (S::RADAR_T1, 1, 1_200),
    (S::RADAR_T2, 1, 5_400),
    (S::RADAR_T3, 1, 8_400),
    (S::POINT_DEFENCE_T1, 2, 3_600),
    (S::ANTI_AIR_T1, 2, 3_600),
    (S::POINT_DEFENCE_T2, 2, 6_600),
    (S::ANTI_AIR_T2, 2, 6_600),
    (S::SHIELD_GENERATOR, 2, 9_000),
    (S::ARTILLERY_T3, 1, 9_600),
    (S::ARTILLERY_T3, 2, 13_200),
];
/// Anti-air turrets wanted round the start, where the commander stays, from
/// each tick on. Without
/// them a raid on it ends most matches that Bastion loses.
const AIR_GUARD: [(usize, u32); 5] = [
    (3, 9_000),
    (6, 13_000),
    (10, 18_000),
    (14, 24_000),
    (18, 32_000),
];
/// Turrets this close to the start count towards the guard, and new ones stand
/// a little nearer, on a grid of this step.
const AIR_GUARD_M: f32 = 350.0;
const AIR_GUARD_SITE_M: f32 = 330.0;
const AIR_GUARD_GRID_M: f32 = 50.0;
/// Turrets wanted early against an enemy that plays Brood, whose crowds of
/// T1 units come long before the other defences are due.
const TURRETS_AGAINST_BROOD: [(S, usize, u32); 10] = [
    (S::POINT_DEFENCE_T1, 2, 1_800),
    (S::ANTI_AIR_T1, 2, 2_700),
    (S::POINT_DEFENCE_T1, 4, 3_000),
    (S::POINT_DEFENCE_T1, 6, 4_200),
    (S::ANTI_AIR_T1, 4, 5_400),
    (S::POINT_DEFENCE_T1, 10, 6_000),
    (S::ANTI_AIR_T1, 6, 7_200),
    (S::POINT_DEFENCE_T2, 4, 7_800),
    (S::POINT_DEFENCE_T2, 8, 10_800),
    (S::POINT_DEFENCE_T2, 12, 14_400),
];
/// With mass to spare and nothing else to build, engineers add
/// long-range guns up to this count: structures do not count toward the
/// unit cap, so they spend what a capped army cannot. Guns rather than
/// turrets and shields, which would only make bases harder to take.
const SURPLUS_GUNS: usize = 6;
/// Spare mass: this share of the store, at this income or more.
const SURPLUS_STORE: f32 = 0.8;
const SURPLUS_INCOME: f32 = 60.0;
/// Tier 4 units are built one at a time, from this mass and energy income
/// on, while the stores are this full or the army is at the unit cap. At
/// the cap nothing else can spend the income, and a tier 4 unit is worth
/// some thirty others for one place.
const ASSEMBLY_INCOME: (f32, f32) = (60.0, 600.0);
const ASSEMBLY_STORE: (f32, f32) = (0.8, 0.5);
/// Within this many units of the cap, the army counts as at the cap:
/// production stops 20 short of it.
const NEAR_CAP: u32 = 60;
/// A T3 engineer on a tier 4 site draws 40 mass/s. One works on it, and
/// one more for each this much mass income; below the cap, as many again
/// need three times the income, so that the site takes no more than about
/// a third of it.
const ASSEMBLY_HELPER_INCOME: f32 = 40.0;
/// Below the cap, the site rests while either store is under this share.
pub(super) const ASSEMBLY_REST: f32 = 0.2;
/// Cells kept clear round a tier 4 site, so that the unit can walk off.
const ASSEMBLY_LANE_CELLS: u32 = 5;
/// Extractors are built on deposits this far from the base, from each
/// tick on.
const EXPANSION: [(f32, u32); 4] = [
    (450.0, 0),
    (1_600.0, 900),
    (3_200.0, 2_700),
    (5_000.0, 5_400),
];
/// Engineers wanted of each tier: (base, extra per minute, most).
const ENGINEERS: [(u32, u32, u32); 3] = [(5, 1, 12), (3, 0, 3), (4, 0, 4)];
/// Land factories build only engineers until this tick.
const ARMY_TICK: u32 = 1_200;
/// Energy income wanted per unit of mass income, by the highest factory
/// tier, until consumers draw enough mass to measure their own ratio;
/// the measured ratio is held within the bounds. Power is built a share
/// ahead of that, plus upkeep and a margin.
const ENERGY_PER_MASS: [f32; 3] = [9.0, 10.0, 11.0];
const ENERGY_PER_MASS_BOUNDS: (f32, f32) = (6.0, 16.0);
const ENERGY_AHEAD: f32 = 1.2;
const ENERGY_MARGIN: f32 = 30.0;
/// An energy store this full means the power is enough for now: the
/// ratio is measured at one moment, and generators built for a moment's
/// demand stay.
const ENERGY_FULL: f32 = 0.9;
/// The commander builds and helps only this close to the base.
pub(super) const BASE_RADIUS_M: f32 = 700.0;
/// Spare engineers reclaim wrecks this close to the rally point.
const RECLAIM_RADIUS_M: f32 = 700.0;
/// Spare engineers repair structures, help at sites and reclaim wrecks
/// this close to them, wrecks only this close to the base, and only
/// this far from armed enemies in vision.
const SPARE_REACH_M: f32 = 2_500.0;
const WRECK_REACH_M: f32 = 3_000.0;
const SPARE_SAFE_M: f32 = 600.0;
/// A spare engineer reclaims round a wreck within this radius.
const WRECK_RADIUS_M: f32 = 250.0;

/// Work for an engineer with nothing to build.
#[derive(Clone, Copy, Debug)]
enum Spare {
    Repair(sim::StructureHandle),
    Help(sim::StructureHandle),
    Reclaim(Vec2),
}

/// Picks from a mix for a group whose highest tier is `tier`, with the
/// random value `r`. `boost` multiplies the weight of anti-air types.
fn pick(mix: [&[(U, u32)]; 3], tier: u8, r: u64, boost_aa: bool) -> U {
    let top = usize::from(tier.clamp(1, 3));
    let weighted = || {
        mix[..top].iter().enumerate().flat_map(move |(k, list)| {
            let f = if k + 1 == top { TOP_TIER_WEIGHT } else { 1 };
            list.iter().map(move |&(t, w)| {
                let aa = boost_aa && is_anti_air(t);
                (t, w * f * if aa { 3 } else { 1 })
            })
        })
    };
    let total: u32 = weighted().map(|(_, w)| w).sum();
    let mut k = (r % u64::from(total)) as u32;
    for (t, w) in weighted() {
        if k < w {
            return t;
        }
        k -= w;
    }
    unreachable!("k is below the total weight")
}

/// Whether a type fights only aircraft.
pub(super) fn is_anti_air(t: U) -> bool {
    let w = t.def().weapons;
    !w.is_empty() && w.iter().all(|w| !w.targets.hits(Layer::Land))
}

/// The first entry of a timetable whose tick has passed, counting from the
/// end, as a value.
pub(super) fn scheduled<T: Copy + Default>(table: &[(T, u32)], tick: u32) -> T {
    table
        .iter()
        .rev()
        .find(|&&(_, t)| tick >= t)
        .map_or_else(T::default, |&(v, _)| v)
}

pub(super) fn complete(s: &OwnStructureInfo) -> bool {
    s.info.build >= 1.0
}

fn upgrading(s: &OwnStructureInfo) -> bool {
    s.upgrade.is_some() || s.factory.upgrade_pending
}

impl Brain<'_> {
    /// The strategic layer, in order: upgrades, factories, engineers.
    pub(super) fn economy(&mut self) {
        // Against Brood, production waits for an upgrade only once the army
        // can hold its crowds.
        let due = self.start_upgrades(&UPGRADES);
        let saving = due && !(self.against_brood() && self.army_size() < self.guard_wanted());
        self.run_factories(saving);
        self.task_engineers(|b, tier, here, reach, id| b.next_build(tier, here, reach, id));
    }

    /// Whether a standing enemy plays Brood.
    pub(super) fn against_brood(&self) -> bool {
        let brood = |p| p != self.me && self.s.factions.get(p) == Faction::Brood;
        self.s.match_state.standing().any(brood)
    }

    /// The next turret of the commander's guard against aircraft, on the
    /// free spot nearest the start.
    pub(super) fn air_guard(&self, t: S, tier: u8) -> Option<(S, Vec2, Footprint)> {
        let want = scheduled(&AIR_GUARD, self.tick);
        let near = |fp: &Footprint, m: f32| (fp.centre() - self.base).length() < m;
        let have = (self.structures().iter())
            .map(|s| (s.info.stype, s.info.footprint))
            .chain(self.planned.iter().copied())
            .filter(|(x, fp)| *x == t && near(fp, AIR_GUARD_M))
            .count();
        if have >= want || t.def().tier > tier {
            return None;
        }
        self.offsets(6).into_iter().find_map(|o| {
            let pos = self.base + o * AIR_GUARD_GRID_M;
            let fp = self.s.map.site(t, pos)?;
            (near(&fp, AIR_GUARD_SITE_M) && self.roomy(&fp, self.lane.min(2)))
                .then_some((t, pos, fp))
        })
    }

    fn army_size(&self) -> usize {
        let own = self.s.units.iter();
        own.filter(|u| role(u.info.unit_type) == Role::Land).count()
    }

    /// Land units wanted before upgrades come first, against Brood.
    fn guard_wanted(&self) -> usize {
        (self.tick / 240).min(30) as usize
    }

    /// Structures of a type, finished or not, plus planned ones.
    pub(super) fn count(&self, t: S) -> usize {
        self.structures()
            .iter()
            .filter(|s| s.info.stype == t)
            .count()
            + self.planned.iter().filter(|p| p.0 == t).count()
    }

    /// Structures of a kind, finished or not, plus planned ones.
    pub(super) fn count_kind(&self, k: StructureKind) -> usize {
        self.structures()
            .iter()
            .filter(|s| s.info.stype.def().kind == k)
            .count()
            + self.planned.iter().filter(|p| p.0.def().kind == k).count()
    }

    /// Mass and energy income per second once every site and planned
    /// build is finished, with the income multiplier, and the energy
    /// upkeep of those structures.
    pub(super) fn projected_income(&self) -> (f32, f32, f32) {
        let (mut m, mut e, mut upkeep) = (0.0, 0.0, 0.0);
        for u in &self.s.units {
            let d = u.info.unit_type.def();
            m += d.mass_income;
            e += d.energy_income;
        }
        let types = self
            .structures()
            .iter()
            .map(|s| s.info.stype)
            .chain(self.planned.iter().map(|p| p.0));
        for t in types {
            m += t.def().mass_income;
            e += t.def().energy_income;
            upkeep += t.def().energy_upkeep;
        }
        let k = self.s.income_multiplier;
        (m * k, e * k, upkeep)
    }

    /// Where to build a structure of type `t`: for an extractor, a free
    /// deposit near `near` within `reach` of the base; otherwise the free
    /// spot nearest an anchor that depends on the kind, on a grid spaced
    /// to leave lanes between structures. `entity` keys the random choice
    /// among the nearest deposits, so that one the AI cannot see is taken
    /// does not hold an engineer for good.
    pub(super) fn site(
        &self,
        t: S,
        near: Vec2,
        reach: f32,
        entity: u64,
    ) -> Option<(Vec2, Footprint)> {
        let def = t.def();
        let map = &self.s.map;
        if def.kind == StructureKind::MassExtractor {
            let mut options: Vec<(f32, Vec2, Footprint)> = map
                .info
                .deposits
                .iter()
                .filter(|&&d| (d - self.base).length() <= reach)
                .filter(|&&d| !self.threatened(d))
                .filter_map(|&d| {
                    let fp = map.site(t, d)?;
                    self.clear(&fp)
                        .then_some(((d - near).length_squared(), d, fp))
                })
                .collect();
            options.sort_by(|a, b| {
                a.0.total_cmp(&b.0)
                    .then(a.1.y.total_cmp(&b.1.y))
                    .then(a.1.x.total_cmp(&b.1.x))
            });
            if options.is_empty() {
                return None;
            }
            let k = self.rand(entity, stream::EXTRACTOR) % options.len().min(3) as u64;
            let (_, d, fp) = options[k as usize];
            return Some((d, fp));
        }
        let forward = self.forward;
        // The lanes between the structures behind the base.
        let gap = 20.0_f32.max(self.lane as f32 * def.size_m() / def.cells as f32);
        let (anchor, spacing) = match def.kind {
            StructureKind::LandFactory | StructureKind::AirFactory => {
                (self.base + forward * 110.0, 110.0)
            }
            StructureKind::Turret => (self.base + forward * 420.0, 60.0),
            // Shields over the factories and the base's core.
            StructureKind::Shield => (self.base + forward * 60.0, 70.0),
            StructureKind::Artillery => (self.base - forward * 320.0, 90.0),
            // In front of the turrets, on the way to the enemy.
            StructureKind::Assembly => (self.base + forward * 600.0, 100.0),
            _ => (self.base - forward * 150.0, (def.size_m() + gap).max(30.0)),
        };
        const REACH: i32 = 8;
        let find = |lane: u32| {
            self.offsets(REACH).into_iter().find_map(|offset| {
                let pos = anchor + offset * spacing;
                let fp = map.site(t, pos)?;
                let free = match def.assembles {
                    Some(unit) => self.can_leave(unit, &fp),
                    None => self.roomy(&fp, lane),
                };
                (free && self.off_track(&fp)).then_some((pos, fp))
            })
        };
        find(self.lane).or_else(|| (self.lane > 0).then(|| find(0)).flatten())
    }

    /// Whether a tier 4 unit built on `fp` can walk to the enemy base: the
    /// ground round the site is clear of structures, and the terrain has a
    /// way through for its size.
    fn can_leave(&self, unit: U, fp: &Footprint) -> bool {
        if !self.roomy(fp, ASSEMBLY_LANE_CELLS) {
            return false;
        }
        let class = unit.def().clearance;
        (self.s.map).joined(fp.centre(), self.enemy_base, class)
    }

    /// Whether the army is as large as the unit cap lets it grow.
    pub(super) fn at_cap(&self) -> bool {
        self.s.economy.units + NEAR_CAP >= UNIT_CAP
    }

    /// The most engineers to put on a tier 4 site now.
    fn assembly_crew(&self) -> usize {
        let e = &self.s.economy;
        let per = ASSEMBLY_HELPER_INCOME * if self.at_cap() { 1.0 } else { 3.0 };
        let low = |have: f32, cap: f32| have < ASSEMBLY_REST * cap;
        if !self.at_cap() && (low(e.mass, e.mass_capacity) || low(e.energy, e.energy_capacity)) {
            return 0;
        }
        1 + (e.mass_income / per) as usize
    }

    /// Whether known enemy combat units or armed structures stand near a
    /// point.
    pub(super) fn threatened(&self, p: Vec2) -> bool {
        const R: f32 = 500.0;
        self.s.enemy_units.iter().any(|u| {
            !u.unit_type.def().weapons.is_empty() && (u.pos.xy() - p).length_squared() < R * R
        }) || self
            .s
            .enemy_structures
            .iter()
            .any(|s| !s.stype.def().weapons.is_empty() && (s.footprint.centre() - p).length() < R)
    }

    /// Whether an extractor may start its upgrade. Brood waits as for any
    /// other upgrade: its strikes need the mass first.
    fn extractor_ready(&self, healthy: bool) -> bool {
        let e = self.s.economy;
        match self.s.factions.get(self.me) {
            Faction::Brood => healthy,
            _ => e.energy > UPGRADE_ENERGY * e.energy_capacity,
        }
    }

    /// Starts at most one upgrade from the timetable, a few at a time,
    /// while the economy keeps up and has mass in store; extractors go by
    /// [`Self::extractor_ready`]. Returns whether a
    /// factory upgrade, or an extractor upgrade in a grown base, is due
    /// but waits for mass, so that production holds back.
    pub(super) fn start_upgrades(&mut self, upgrades: &[Upgrade]) -> bool {
        let tick = self.tick;
        let e = self.s.economy;
        let pending: Vec<_> = self
            .s
            .pending
            .iter()
            .filter_map(|c| match &c.kind {
                CommandKind::Upgrade { structures } => Some(structures.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        if !pending.is_empty() {
            return false;
        }
        let st = self.structures();
        let running = st.iter().filter(|s| upgrading(s)).count();
        let allowed = 1
            + usize::from(e.mass_income >= 15.0)
            + usize::from(e.mass_income >= 40.0)
            + usize::from(e.mass_income >= 100.0)
            + usize::from(e.mass >= 0.5 * e.mass_capacity)
            + match self.s.factions.get(self.me) {
                Faction::Bastion => BASTION_UPGRADES,
                _ => 0,
            };
        let healthy = e.efficiency >= 0.9 && e.mass >= UPGRADE_RESERVE.min(0.5 * e.mass_capacity);
        if running > allowed {
            return false;
        }
        for &(from, after, most) in upgrades {
            if tick < after {
                continue;
            }
            let kind = from.def().kind;
            if running >= allowed && !kind.is_factory() {
                continue;
            }
            let need = e.energy_demand.max(POWER_PER_MASS * e.mass_income);
            if kind == StructureKind::EnergyGenerator && e.energy_income > POWER_AHEAD * need {
                continue;
            }
            // An extractor stops while it upgrades: a small economy
            // cannot spare one.
            if kind == StructureKind::MassExtractor && e.mass_income < EXTRACTOR_UPGRADE_INCOME {
                continue;
            }
            let higher = st
                .iter()
                .filter(|s| {
                    let def = s.info.stype.def();
                    def.kind == kind
                        && (def.tier > from.def().tier || (s.info.stype == from && upgrading(s)))
                })
                .count();
            // Rich players upgrade more factories, to spend their income.
            let most = if kind.is_factory() {
                most * (1 + (e.mass_income / UPGRADE_SET_INCOME) as usize)
            } else {
                most
            };
            if higher >= most {
                continue;
            }
            // Keep one factory of each kind producing.
            if kind.is_factory() {
                let producing = st
                    .iter()
                    .filter(|s| s.info.stype.def().kind == kind && complete(s) && !upgrading(s))
                    .count();
                if producing < 2
                    && st
                        .iter()
                        .any(|s| upgrading(s) && s.info.stype.def().kind == kind)
                {
                    continue;
                }
            }
            let base = self.base;
            let best = st
                .iter()
                .filter(|s| s.info.stype == from && complete(s) && !upgrading(s))
                .min_by(|a, b| {
                    let d =
                        |s: &OwnStructureInfo| (s.info.footprint.centre() - base).length_squared();
                    d(a).total_cmp(&d(b)).then(a.info.id.cmp(&b.info.id))
                });
            if let Some(s) = best {
                let ready = if kind == StructureKind::MassExtractor {
                    self.extractor_ready(healthy)
                } else {
                    healthy
                };
                if !ready {
                    // Production holds back for a due factory upgrade,
                    // and for an extractor upgrade once the base has
                    // grown: otherwise factories spend every bit of mass
                    // as it comes, and extractors never upgrade. Brood's T3
                    // siphons wait for spare mass: its strikes need the rest.
                    if kind.is_factory()
                        || (kind == StructureKind::MassExtractor
                            && from != S::SIPHON_T2
                            && e.mass_income >= EXTRACTOR_SAVE_INCOME)
                    {
                        return true;
                    }
                    continue;
                }
                let structures = vec![s.info.handle];
                self.push(CommandKind::Upgrade { structures });
                return false;
            }
        }
        false
    }

    /// Groups each kind of factory into one group, sets rally points and
    /// keeps the queues topped up.
    fn run_factories(&mut self, saving: bool) {
        let tick = self.tick;
        let pending_admin = self.s.pending.iter().any(|c| {
            matches!(
                c.kind,
                CommandKind::JoinGroup { .. } | CommandKind::SetRally { .. }
            )
        });
        let pending_queue = self
            .s
            .pending
            .iter()
            .any(|c| matches!(c.kind, CommandKind::QueueUnits { .. }));
        let enemy_air = self
            .s
            .enemy_units
            .iter()
            .filter(|u| u.unit_type.def().layer == Layer::Air)
            .count();
        let boost_aa = enemy_air >= 6 && 3 * enemy_air >= self.s.enemy_units.len();
        let st = self.structures();
        let e = self.s.economy;
        for layer in [Layer::Land, Layer::Air] {
            let rows: Vec<&OwnStructureInfo> = st
                .iter()
                .filter(|s| s.info.stype.def().kind.builds() == Some(layer))
                .collect();
            let Some(main) = rows.iter().find(|s| complete(s)) else {
                continue;
            };
            let group = main.factory.group;
            if !pending_admin {
                let strays: Vec<_> = rows
                    .iter()
                    .filter(|s| s.factory.group != group)
                    .map(|s| s.info.handle)
                    .collect();
                if !strays.is_empty() {
                    self.push(CommandKind::JoinGroup {
                        factories: strays,
                        group_of: main.info.handle,
                    });
                }
                let unrallied: Vec<_> = rows
                    .iter()
                    .filter(|s| s.factory.rally.is_none())
                    .map(|s| s.info.handle)
                    .collect();
                if !unrallied.is_empty() {
                    let side = Vec2::new(-self.forward.y, self.forward.x);
                    let offset = if layer == Layer::Air { 150.0 } else { -60.0 };
                    let pos = self.clamp(self.rally + side * offset);
                    self.push(CommandKind::SetRally {
                        structures: unrallied,
                        pos,
                    });
                }
            }
            if pending_queue {
                continue;
            }
            let finished: Vec<&OwnStructureInfo> =
                rows.iter().copied().filter(|s| complete(s)).collect();
            let tier = finished
                .iter()
                .map(|s| s.info.stype.def().tier)
                .max()
                .unwrap_or(1);
            let Some(queue) = self
                .s
                .groups
                .iter()
                .find(|g| g.id == group)
                .map(|g| &g.queue)
            else {
                continue;
            };
            let coming = |t: U| {
                queue.iter().filter(|&&q| q == t).count()
                    + rows.iter().filter(|s| s.factory.current == Some(t)).count()
            };
            let have = |t: U| {
                self.s
                    .units
                    .iter()
                    .filter(|u| u.info.unit_type == t)
                    .count()
            };
            let handle = vec![main.info.handle];
            let mut batch = Vec::new();
            if layer == Layer::Land {
                // Engineers first, at most two of a tier at a time.
                let engineer = [U::ENGINEER_T1, U::ENGINEER_T2, U::ENGINEER_T3];
                for (k, &(base, per_min, most)) in ENGINEERS.iter().enumerate() {
                    if k + 1 > usize::from(tier) {
                        break;
                    }
                    let on_way = coming(engineer[k]);
                    let want = (base + per_min * tick / 600).min(most) as usize;
                    let short = want.saturating_sub(have(engineer[k]) + on_way);
                    for _ in 0..short.min(2usize.saturating_sub(on_way)) {
                        batch.push(engineer[k]);
                    }
                }
            }
            // Combat units only once the base has its first extractors, and
            // none while the economy stalls hard or saves for a factory
            // upgrade: one per factory while it stalls a little, more while
            // it keeps up, and more again while mass piles up.
            let per_factory =
                if tick < ARMY_TICK || saving || e.efficiency < 0.7 || e.units + 20 >= UNIT_CAP {
                    0
                } else if e.efficiency < 0.95 {
                    1
                } else if e.mass >= 0.8 * e.mass_capacity {
                    QUEUE_PER_FACTORY + 2
                } else {
                    QUEUE_PER_FACTORY
                };
            let mix = match layer {
                Layer::Air if self.against_brood() => AIR_MIX_AGAINST_BROOD,
                Layer::Air => AIR_MIX,
                Layer::Land if self.against_brood() => LAND_MIX_AGAINST_BROOD,
                Layer::Land => LAND_MIX,
            };
            let mut shares: Vec<u8> = Vec::new();
            let missing = (per_factory * finished.len()).saturating_sub(queue.len());
            for k in 0..missing {
                shares.push(finished[k % finished.len()].info.stype.def().tier);
            }
            // An idle factory that can take nothing in the queue gets its
            // share at once.
            for s in &finished {
                let ftier = s.info.stype.def().tier;
                let idle = s.factory.current.is_none() && s.upgrade.is_none();
                let stuck = !queue.iter().any(|q| q.def().tier <= ftier);
                if per_factory > 0 && idle && stuck && !shares.contains(&ftier) {
                    shares.extend(std::iter::repeat_n(ftier, per_factory));
                }
            }
            // Transports once the group reaches T2, one at a time.
            if layer == Layer::Air
                && tier >= 2
                && per_factory > 0
                && coming(U::TRANSPORT) == 0
                && have(U::TRANSPORT) < scheduled(&TRANSPORTS, tick)
            {
                batch.push(U::TRANSPORT);
            }
            let mut scouts = have(U::SCOUT) + coming(U::SCOUT);
            let mut air_scouts = have(U::AIR_SCOUT) + coming(U::AIR_SCOUT);
            for (k, ftier) in shares.into_iter().enumerate() {
                let key = (k as u64) << 8 | u64::from(layer == Layer::Air);
                let mut t = pick(mix, ftier, self.rand(key, stream::MIX), boost_aa);
                // Scouts are capped; their share goes to the first type.
                if t == U::SCOUT {
                    scouts += 1;
                    if scouts > MAX_SCOUTS {
                        t = U::LIGHT_TANK;
                    }
                }
                if t == U::AIR_SCOUT {
                    air_scouts += 1;
                    if air_scouts > MAX_AIR_SCOUTS {
                        t = U::INTERCEPTOR;
                    }
                }
                batch.push(t);
            }
            // One command per type, in first-seen order.
            let mut counts: Vec<(U, u32)> = Vec::new();
            for t in batch {
                match counts.iter_mut().find(|c| c.0 == t) {
                    Some(c) => c.1 += 1,
                    None => counts.push((t, 1)),
                }
            }
            for (unit_type, count) in counts {
                self.push(CommandKind::QueueUnits {
                    factories: handle.clone(),
                    unit_type,
                    count,
                });
            }
        }
    }

    /// Gives each idle engineer a job: help to finish a site, start the
    /// most urgent structure, or else repair, help at any site or
    /// reclaim, so that no engineer stands idle while work is in reach.
    pub(super) fn task_engineers(&mut self, next_build: NextBuild) {
        let s = self.s;
        let st = &s.structures;
        // Unfinished sites and the engineers on each.
        let mut sites: Vec<(usize, usize)> = (0..st.len())
            .filter(|&j| !complete(&st[j]))
            .map(|j| (j, 0))
            .collect();
        let site_of = |h| st.iter().position(|x| x.info.handle == h);
        let engineers: Vec<usize> = (0..s.units.len())
            .filter(|&i| s.units[i].info.unit_type.def().is_engineer())
            .collect();
        for &i in &engineers {
            let w = &s.units[i];
            let on = match (w.active, w.jobs.first()) {
                (Active::Build(h), _) => Some(h),
                (_, Some(Job::Repair(Target::Structure(h)))) => Some(*h),
                _ => None,
            };
            if let Some(j) = on.and_then(site_of)
                && let Some(entry) = sites.iter_mut().find(|e| e.0 == j)
            {
                entry.1 += 1;
            }
        }
        let wreck_near_rally = s
            .wrecks
            .iter()
            .any(|w| (w.pos.xy() - self.rally).length() < RECLAIM_RADIUS_M);
        // With energy gone, every builder moves to the unfinished
        // generators: the flow economy shares energy among all builds, so
        // only fewer builds finish the generators sooner.
        let e = s.economy;
        let crisis = e.energy < 0.1 * e.energy_capacity && e.energy_demand > e.energy_income;
        let generators: Vec<usize> = sites
            .iter()
            .map(|&(j, _)| j)
            .filter(|&j| st[j].info.stype.def().kind == StructureKind::EnergyGenerator)
            .collect();
        let on_generator = |i: usize| {
            let w = &s.units[i];
            match (w.active, w.jobs.first().copied()) {
                (Active::Build(h), _) | (_, Some(Job::Repair(Target::Structure(h)))) => site_of(h)
                    .is_some_and(|j| st[j].info.stype.def().kind == StructureKind::EnergyGenerator),
                (_, Some(Job::Build { stype, .. })) => {
                    stype.def().kind == StructureKind::EnergyGenerator
                }
                _ => false,
            }
        };
        let lands =
            self.count_kind(StructureKind::LandFactory) + self.count_kind(StructureKind::Nest);
        // A tier 4 site takes only the engineers the economy can feed.
        // Those over that number leave it, as when the stores run low.
        let crew = self.assembly_crew();
        let is_assembly = |j: usize| st[j].info.stype.def().assembles.is_some();
        for i in engineers {
            let u = &s.units[i];
            if self.is_busy(u.info.handle) {
                continue;
            }
            if let Active::Build(h) = u.active
                && let Some(entry) =
                    (sites.iter_mut()).find(|e| is_assembly(e.0) && st[e.0].info.handle == h)
                && entry.1 > crew
            {
                entry.1 -= 1;
                self.push(CommandKind::Stop {
                    units: vec![u.info.handle],
                });
                continue;
            }
            let here = u.info.pos.xy();
            let commander = u.info.unit_type.is_commander();
            let base = self.base;
            let home = |at: Vec2| !commander || (at - base).length() < BASE_RADIUS_M;
            if crisis && !on_generator(i) {
                let nearest = generators
                    .iter()
                    .copied()
                    .filter(|&j| home(st[j].info.footprint.centre()))
                    .min_by(|&a, &b| {
                        let d = |j: usize| (st[j].info.footprint.centre() - here).length_squared();
                        d(a).total_cmp(&d(b))
                            .then(st[a].info.id.cmp(&st[b].info.id))
                    });
                if let Some(j) = nearest {
                    self.push(CommandKind::Repair {
                        units: vec![u.info.handle],
                        target: Target::Structure(st[j].info.handle),
                        queue: false,
                    });
                    continue;
                }
            }
            if !u.jobs.is_empty() {
                continue;
            }
            let units = vec![u.info.handle];
            let tier = u.info.unit_type.def().tier;
            // The commander stays home. It builds ten times as fast as an
            // engineer, so its demand alone can stall the economy: while
            // the economy stalls it builds only power and extractors.
            let afford = |t: S| {
                !commander
                    || e.efficiency >= 0.9
                    || matches!(
                        t.def().kind,
                        StructureKind::EnergyGenerator | StructureKind::MassExtractor
                    )
                    || lands == 0
            };
            let reach = if commander {
                BASE_RADIUS_M
            } else {
                f32::INFINITY
            };
            // Help to finish a large site, nearest first.
            let help = sites
                .iter_mut()
                .filter(|(j, n)| {
                    // Large sites take several helpers; abandoned ones one.
                    let cells = st[*j].info.stype.def().cells as usize;
                    let most = if is_assembly(*j) {
                        crew
                    } else if cells >= 3 {
                        1 + cells / 2
                    } else {
                        1
                    };
                    *n < most
                        && home(st[*j].info.footprint.centre())
                        && afford(st[*j].info.stype)
                        && (commander || (st[*j].info.footprint.centre() - here).length() < 2_500.0)
                })
                .min_by(|a, b| {
                    let d = |j: usize| (st[j].info.footprint.centre() - here).length_squared();
                    d(a.0).total_cmp(&d(b.0)).then(a.0.cmp(&b.0))
                });
            if let Some((j, n)) = help {
                *n += 1;
                self.push(CommandKind::Repair {
                    units,
                    target: Target::Structure(st[*j].info.handle),
                    queue: false,
                });
                continue;
            }
            if let Some((structure_type, pos, fp)) =
                next_build(self, tier, here, reach, u.info.id.0)
                    .filter(|b| home(b.1) && afford(b.0))
            {
                self.plan(structure_type, fp);
                // A far extractor: by transport, if one is free; the
                // engineer is set down idle and takes the job from there.
                if !commander
                    && structure_type.def().kind == StructureKind::MassExtractor
                    && (pos - here).length() >= LIFT_M
                    && self.lift(u.info.handle, here, pos)
                {
                    continue;
                }
                self.push(CommandKind::Build {
                    units,
                    structure_type,
                    pos,
                    queue: false,
                });
                continue;
            }
            if commander {
                if u.move_target.is_none() && (here - base).length() > 0.5 * BASE_RADIUS_M {
                    self.push(CommandKind::Move {
                        units,
                        target: base,
                    });
                }
                continue;
            }
            if let Some(job) = self.spare_job(here, &sites, crew) {
                match job {
                    Spare::Repair(h) | Spare::Help(h) => {
                        if let Spare::Help(h) = job
                            && let Some(entry) = sites.iter_mut().find(|e| st[e.0].info.handle == h)
                        {
                            entry.1 += 1;
                        }
                        self.push(CommandKind::Repair {
                            units,
                            target: Target::Structure(h),
                            queue: false,
                        });
                    }
                    Spare::Reclaim(centre) => self.push(CommandKind::AreaReclaim {
                        units,
                        centre,
                        radius: WRECK_RADIUS_M,
                        queue: false,
                    }),
                }
            } else if wreck_near_rally {
                self.push(CommandKind::AreaReclaim {
                    units,
                    centre: self.rally,
                    radius: RECLAIM_RADIUS_M,
                    queue: false,
                });
            } else if u.move_target.is_none() && (here - base).length() > 1_200.0 {
                // Idle far afield: come home, where the work is.
                self.push(CommandKind::Move {
                    units,
                    target: base - self.forward * 100.0,
                });
            }
        }
    }

    /// Work for an engineer at `here` with nothing to build: the nearest
    /// damaged structure to repair; else the nearest site to help at,
    /// however many already work there, but only `crew` at a tier 4
    /// site; else the nearest wreck to
    /// reclaim near the base. Each is within reach and away from armed
    /// enemies in vision.
    fn spare_job(&self, here: Vec2, sites: &[(usize, usize)], crew: usize) -> Option<Spare> {
        let s = self.s;
        let st = &s.structures;
        let safe = |p: Vec2| {
            !s.enemy_units.iter().any(|u| {
                !u.unit_type.def().weapons.is_empty() && (u.pos.xy() - p).length() < SPARE_SAFE_M
            }) && !s.enemy_structures.iter().any(|x| {
                !x.stype.def().weapons.is_empty()
                    && (x.footprint.centre() - p).length() < SPARE_SAFE_M
            })
        };
        let near = |p: Vec2| (p - here).length() < SPARE_REACH_M && safe(p);
        let closer = |a: &&OwnStructureInfo, b: &&OwnStructureInfo| {
            (a.info.footprint.centre() - here)
                .length_squared()
                .total_cmp(&(b.info.footprint.centre() - here).length_squared())
                .then(a.info.id.cmp(&b.info.id))
        };
        let damaged = st
            .iter()
            .filter(|x| {
                complete(x)
                    && !upgrading(x)
                    && x.info.health < 0.9 * x.info.stype.def().health
                    && near(x.info.footprint.centre())
            })
            .min_by(closer);
        if let Some(x) = damaged {
            return Some(Spare::Repair(x.info.handle));
        }
        let site = sites
            .iter()
            .filter(|&&(j, n)| st[j].info.stype.def().assembles.is_none() || n < crew)
            .map(|&(j, _)| &st[j])
            .filter(|x| near(x.info.footprint.centre()))
            .min_by(closer);
        if let Some(x) = site {
            return Some(Spare::Help(x.info.handle));
        }
        let base = self.base;
        s.wrecks
            .iter()
            .filter(|w| {
                let p = w.pos.xy();
                (p - base).length() < WRECK_REACH_M && near(p)
            })
            .min_by(|a, b| {
                (a.pos.xy() - here)
                    .length_squared()
                    .total_cmp(&(b.pos.xy() - here).length_squared())
                    .then(a.id.cmp(&b.id))
            })
            .map(|w| Spare::Reclaim(w.pos.xy()))
    }

    /// The most urgent structure for an engineer of `tier` at `here`, and
    /// where to put it. Extractors are looked for at most `max_reach`
    /// from the base.
    fn next_build(
        &self,
        tier: u8,
        here: Vec2,
        max_reach: f32,
        entity: u64,
    ) -> Option<(S, Vec2, Footprint)> {
        let e = &self.s.economy;
        let tick = self.tick;
        let try_build = |t: S| {
            if t.def().tier > tier {
                return None;
            }
            self.site(t, here, 0.0, entity)
                .map(|(pos, fp)| (t, pos, fp))
        };
        let lands = self.count_kind(StructureKind::LandFactory);
        if lands == 0 {
            return try_build(S::LAND_FACTORY_T1);
        }
        let (mass, energy, upkeep) = self.projected_income();
        // Power ahead of demand: of what projected mass income needs at
        // the energy per mass consumers draw, plus upkeep, and of what
        // consumers ask for now, unless they wait on mass anyway.
        let top = self
            .structures()
            .iter()
            .filter(|s| s.info.stype.def().kind.is_factory())
            .map(|s| s.info.stype.def().tier)
            .max()
            .unwrap_or(1);
        let per_mass = if e.mass_demand >= 5.0 {
            let (lo, hi) = ENERGY_PER_MASS_BOUNDS;
            ((e.energy_demand - e.energy_upkeep).max(0.0) / e.mass_demand).clamp(lo, hi)
        } else {
            ENERGY_PER_MASS[usize::from(top.clamp(1, 3)) - 1]
        };
        let mass_bound = if e.mass < 0.05 * e.mass_capacity && e.mass_demand > 0.0 {
            (e.mass_income / e.mass_demand).min(1.0)
        } else {
            1.0
        };
        // Power for the mass income now, and ahead of it for the
        // projected income: a full store holds off only the second.
        let need = per_mass * e.mass_income + upkeep;
        let want = ENERGY_AHEAD * per_mass * mass + upkeep + ENERGY_MARGIN;
        let low_power = energy < want;
        let generator = if tier >= 3 && mass >= 30.0 {
            S::ENERGY_GENERATOR_T3
        } else if tier >= 2 && mass >= 10.0 {
            S::ENERGY_GENERATOR_T2
        } else {
            S::ENERGY_GENERATOR_T1
        };
        // Power before more mass once energy runs out: the commander
        // builds fast enough to outrun its energy.
        if low_power
            && e.energy < 0.2 * e.energy_capacity
            && let Some(b) = try_build(generator)
        {
            return Some(b);
        }
        // Storage before more extractors once mass overflows.
        if e.mass >= 0.85 * e.mass_capacity
            && e.mass_income >= 10.0
            && self.count(S::MASS_STORAGE) < 4
            && let Some(b) = try_build(S::MASS_STORAGE)
        {
            return Some(b);
        }
        let reach = scheduled(&EXPANSION, tick).min(max_reach);
        if let Some((pos, fp)) = self.site(S::MASS_EXTRACTOR_T1, here, reach, entity) {
            return Some((S::MASS_EXTRACTOR_T1, pos, fp));
        }
        // Consumers that wait on mass ask for more energy than they draw,
        // and a full store shows the power is enough for now.
        let short = e.energy < 0.2 * e.energy_capacity
            || (mass_bound * e.energy_demand > e.energy_income
                && e.energy < ENERGY_FULL * e.energy_capacity);
        if ((short && low_power) || energy < need)
            && let Some(b) = try_build(generator)
        {
            return Some(b);
        }
        // A tier 4 unit, once the stores overflow or the unit cap stops
        // everything else that could spend the income.
        let stores = e.mass >= ASSEMBLY_STORE.0 * e.mass_capacity
            && e.energy >= ASSEMBLY_STORE.1 * e.energy_capacity;
        if (stores || self.at_cap())
            && e.mass_income >= ASSEMBLY_INCOME.0
            && e.energy_income >= ASSEMBLY_INCOME.1
            && self.count_kind(StructureKind::Assembly) == 0
            && let Some(b) = try_build(S::SIEGE_WALKER_SITE)
        {
            return Some(b);
        }
        if let Some(b) = self.air_guard(S::ANTI_AIR_T2, tier) {
            return Some(b);
        }
        if self.against_brood() {
            for &(t, n, after) in &TURRETS_AGAINST_BROOD {
                if tick >= after
                    && self.count(t) < n
                    && let Some(b) = try_build(t)
                {
                    return Some(b);
                }
            }
        }
        let rich =
            e.mass_income >= 40.0 && e.mass >= 0.8 * e.mass_capacity && lands < MAX_LAND_FACTORIES;
        if ((lands < scheduled(&LAND_FACTORIES, tick) && mass >= 4.0 * lands as f32) || rich)
            && let Some(b) = try_build(S::LAND_FACTORY_T1)
        {
            return Some(b);
        }
        if self.count_kind(StructureKind::AirFactory) < scheduled(&AIR_FACTORIES, tick)
            && let Some(b) = try_build(S::AIR_FACTORY_T1)
        {
            return Some(b);
        }
        if e.energy >= 0.85 * e.energy_capacity
            && e.energy_income >= 300.0
            && self.count(S::ENERGY_STORAGE) < 2
            && let Some(b) = try_build(S::ENERGY_STORAGE)
        {
            return Some(b);
        }
        for &(t, n, after) in &DEFENCES {
            if tick >= after
                && self.count(t) < n
                && let Some(b) = try_build(t)
            {
                return Some(b);
            }
        }
        // Spare mass and power: more power for the next tier's demand.
        if e.mass >= 0.6 * e.mass_capacity
            && e.energy < ENERGY_FULL * e.energy_capacity
            && energy < 1.3 * per_mass * mass + upkeep
            && let Some(b) = try_build(generator)
        {
            return Some(b);
        }
        if e.mass >= SURPLUS_STORE * e.mass_capacity
            && e.mass_income >= SURPLUS_INCOME
            && self.count(S::ARTILLERY_T3) < SURPLUS_GUNS
            && let Some(b) = try_build(S::ARTILLERY_T3)
        {
            return Some(b);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::super::scene::{DEPOSIT, HOME, Order, structure, view, view_as};
    use super::*;

    /// The guard grows with time, turret by turret, all of them near the
    /// commander, and needs an engineer that can build them.
    #[test]
    fn anti_air_guards_the_commander() {
        let next = |tick: u32, extra: &[Order], tier: u8| {
            let s = view(tick, extra.to_vec());
            let b = Brain::new(&s).unwrap();
            b.air_guard(S::ANTI_AIR_T2, tier).map(|b| b.1)
        };
        let (first, from) = AIR_GUARD[0];
        assert!(next(from - 1, &[], 2).is_none());
        assert!(next(from, &[], 1).is_none());
        let mut built = Vec::new();
        while let Some(at) = next(from, &built, 2) {
            assert!((at - HOME).length() < AIR_GUARD_M, "{at:?}");
            built.push(structure(0, S::ANTI_AIR_T2, at));
            assert!(built.len() <= first);
        }
        assert_eq!(built.len(), first);
        assert!(next(AIR_GUARD[1].1, &built, 2).is_some());
    }

    /// Bastion and Lattice upgrade extractors with an empty mass store,
    /// but not without energy. Brood waits for mass.
    #[test]
    fn extractors_upgrade_from_running_income() {
        let ready = |faction: Faction, energy: f32| {
            let mut s = view_as(faction, 0, Vec::new());
            s.economy.energy = energy * s.economy.energy_capacity;
            Brain::new(&s).unwrap().extractor_ready(false)
        };
        for faction in [Faction::Bastion, Faction::Lattice] {
            assert!(ready(faction, 0.5) && !ready(faction, 0.05));
        }
        assert!(!ready(Faction::Brood, 0.5));

        let mut s = view(
            UPGRADES[2].1,
            vec![structure(0, S::MASS_EXTRACTOR_T1, DEPOSIT)],
        );
        let e = &mut s.economy;
        (e.mass, e.efficiency, e.energy) = (0.0, 0.5, e.energy_capacity);
        e.mass_income = EXTRACTOR_UPGRADE_INCOME;
        let mut b = Brain::new(&s).unwrap();
        b.start_upgrades(&UPGRADES[2..3]);
        assert!(matches!(b.out[..], [CommandKind::Upgrade { .. }]));
    }

    /// Production waits for a siphon's T2 upgrade, but not for its T3,
    /// which takes spare mass alone.
    #[test]
    fn third_siphon_tier_takes_spare_mass() {
        let start = |siphon: S, mass: f32| {
            let mut s = view_as(Faction::Brood, 0, vec![structure(0, siphon, DEPOSIT)]);
            let e = &mut s.economy;
            (e.mass, e.efficiency) = (mass, 1.0);
            e.mass_income = EXTRACTOR_SAVE_INCOME;
            let mut b = Brain::new(&s).unwrap();
            let waits = b.start_upgrades(&[(siphon, 0, usize::MAX)]);
            (waits, b.out.len())
        };
        assert_eq!(start(S::SIPHON_T1, 0.0), (true, 0));
        assert_eq!(start(S::SIPHON_T2, 0.0), (false, 0));
        assert_eq!(start(S::SIPHON_T2, UPGRADE_RESERVE), (false, 1));
    }
}
