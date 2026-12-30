//! Brood's strategy: spread nests and extractors over the map, breed T1
//! units in every nest, and fuse the crowd at the rally point ever higher.
//!
//! The army layer is the shared one, which sends whatever waits at the
//! rally point in waves. This module runs the base: one group of nests,
//! whose auto-fuse tier rises with the match, drones that keep building
//! nests as long as the economy carries them, and, late, sets of T3 units
//! that fuse into a colossus. Units that wait at the rally point or the
//! staging point also walk to the wrecks beside them, and eat.
//!
//! Against Lattice and Bastion, unless they start far away, the army fights
//! by the rules of [`super::raid`] instead, and the nests here follow them.
//! Against Lattice, so do their mix and the defences.

use std::collections::BTreeMap;

use sim::brood::{COLOSSUS_COUNT, FUSE_COUNT, NEST_SPACING_M, RALLY_M};
use sim::{
    CommandKind, Faction, Footprint, Layer, OwnStructureInfo, OwnUnitInfo, StructureKind,
    StructureTypeId as S, UNIT_CAP, UnitHandle, UnitTypeId as U, Vec2,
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
/// The same against Lattice: mostly spitters. The lobbers and bombards they
/// fuse into outrange its tanks and gun posts, and beat an equal mass of
/// them for almost no loss until its T3 field guns come. Its aircraft
/// are mostly fighters, which cannot hit the ground and shoot down any
/// aircraft of Brood's.
const MIX_AGAINST_LATTICE: [(U, u32); 3] = [(U::RAIDER, 4), (U::SPITTER, 12), (U::NEEDLER, 2)];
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
pub(super) const AUTO_FUSE: [(u8, u32); 3] = [(0, 0), (2, 3_600), (3, 12_000)];
/// Nests wanted: one, then one more each this many ticks, up to the most.
/// Rich players build more while mass piles up.
const NEST_TICKS: u32 = 470;
const MAX_NESTS: usize = 60;
/// With this much mass in store more nests go up at once. The commander
/// then builds some at home even while the others go up at the front:
/// drones need minutes to walk there, and the mass would lie idle.
const RICH_MASS: f32 = 300.0;
/// Nests stand this far apart, a little beyond the distance within which
/// only one of them pays.
const NEST_GRID_M: f32 = NEST_SPACING_M + 10.0;
/// The nest grid reaches this many steps from the base.
const NEST_REACH: i32 = 14;
/// Against Lattice and Bastion, from this tick on and with this many nests at home,
/// nests go up behind the outpost instead, this far back from it. The
/// count sets how hard the first strikes hit, and with them the result of
/// the match-up; see `docs/factions.md`.
const FRONT_NEST_TICK: u32 = 1_500;
pub(super) const HOME_NESTS: usize = 2;
const FRONT_NEST_BACK_M: f32 = 200.0;
/// Nests this close to the base are at home.
const NEST_HOME_M: f32 = 1_500.0;
/// Extractors are built on deposits this far from the base, from each
/// tick on: further than Bastion's.
const EXPANSION: [(f32, u32); 4] = [
    (600.0, 0),
    (2_200.0, 1_200),
    (4_000.0, 3_600),
    (6_000.0, 7_200),
];
/// The same against another Brood. Against the others the mass goes to the
/// strikes first.
const EXPANSION_AGAINST_BROOD: [(f32, u32); 4] = [
    (600.0, 0),
    (2_200.0, 800),
    (4_000.0, 2_400),
    (6_000.0, 4_800),
];
/// Extractors go up this many times further out when the enemy starts far
/// away. The larger map has the deposits, and the war takes longer to come.
const FAR_EXPANSION: f32 = 1.8;
const UPGRADES: [Upgrade; 4] = [
    (S::SIPHON_T1, 2_400, usize::MAX),
    (S::POWER_CELL_T1, 4_200, usize::MAX),
    (S::SIPHON_T2, SIPHON_T3_TICK, usize::MAX),
    (S::SPINE_TURRET_T1, 7_200, 6),
];
/// Against Lattice the turrets stay T1: their mass goes to the army.
const UPGRADES_AGAINST_LATTICE: [Upgrade; 3] = [UPGRADES[0], UPGRADES[1], UPGRADES[2]];
/// Siphons go on to T3 from this tick on, with spare mass alone.
const SIPHON_T3_TICK: u32 = 12_000;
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
/// Against Lattice, which stays at home while it is under attack, turrets
/// come this much later.
const DEFENCES_LATER_TICKS: u32 = 9_000;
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
    let upgrades: &[Upgrade] = if b.against_lattice() {
        &UPGRADES_AGAINST_LATTICE
    } else {
        &UPGRADES
    };
    let saving = b.start_upgrades(upgrades);
    b.run_nests(saving);
    b.task_engineers(|b, _, here, reach, id| b.next_brood_build(here, reach, id));
    b.raid();
    b.strike();
    b.fuse_colossus();
    b.fuse_waiting();
    b.feed();
    b.army();
}

impl Brain<'_> {
    /// Keeps the nests in one group with a rally point, its auto-fuse tier
    /// and its queue up to date.
    pub(super) fn run_nests(&mut self, saving: bool) {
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
            // Nests at the front rally to the outpost.
            let post = self.outpost_site().unwrap_or(self.rally);
            let (front, home): (Vec<&OwnStructureInfo>, Vec<&OwnStructureInfo>) = nests
                .iter()
                .filter(|s| s.factory.rally.is_none())
                .partition(|s| {
                    let at = s.info.footprint.centre();
                    (at - post).length() < (at - self.rally).length()
                });
            for (nests, pos) in [(home, self.rally), (front, post)] {
                if !nests.is_empty() {
                    self.push(CommandKind::SetRally {
                        structures: nests.iter().map(|s| s.info.handle).collect(),
                        pos: self.clamp(pos),
                    });
                }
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
        let lattice = self.against_lattice();
        let mix: &[(U, u32)] = if lattice { &MIX_AGAINST_LATTICE } else { &MIX };
        let enemy = &self.s.enemy_units;
        let flying = enemy
            .iter()
            .map(|u| u.unit_type.def())
            .filter(|d| d.layer == Layer::Air)
            // Lattice's fighters are no threat to an army without aircraft.
            .filter(|d| !lattice || d.weapons.iter().any(|w| w.targets.hits(Layer::Land)))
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
        let total: u32 = mix.iter().map(|&(t, w)| weight(t, w)).sum();
        let missing = (per_nest * finished).saturating_sub(group.queue.len());
        if missing > 0 && self.tick >= 2 * ARMY_TICK && have(U::GNAT) < MAX_GNATS {
            add(U::GNAT, 1);
        }
        for k in 0..missing {
            let mut r = (self.rand(k as u64, stream::MIX) % u64::from(total)) as u32;
            for (t, w) in mix.iter().map(|&(t, w)| (t, weight(t, w))) {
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

    /// Whether mass piles up unspent.
    fn rich(&self) -> bool {
        let e = self.s.economy;
        e.mass >= RICH_MASS.min(0.6 * e.mass_capacity)
    }

    /// The free spot for a nest nearest the base, on a grid that lets
    /// every nest pay. Against Lattice and Bastion, all but the first nests go up
    /// behind the outpost, so that the army is born at the front. The
    /// commander, which stays home, builds none of those, but adds some at
    /// home while mass piles up.
    pub(super) fn nest_site(&self, max_reach: f32) -> Option<(S, Vec2, Footprint)> {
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
        let home = |o: &&Vec2| (**o - self.base).length() < NEST_HOME_M;
        let front = self.outpost_site().filter(|_| {
            self.tick >= FRONT_NEST_TICK && own.iter().filter(home).count() >= HOME_NESTS
        });
        let stays = max_reach.is_finite();
        if front.is_some() && stays && !self.rich() {
            return None;
        }
        let anchor = match front.filter(|_| !stays) {
            Some(post) => post - self.forward * FRONT_NEST_BACK_M,
            None => self.base + self.forward * 110.0,
        };
        self.offsets(NEST_REACH).into_iter().find_map(|offset| {
            let pos = anchor + offset * NEST_GRID_M;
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
        let wider = if self.far_apart() { FAR_EXPANSION } else { 1.0 };
        let expansion = if self.enemy_faction() == Some(Faction::Brood) {
            &EXPANSION_AGAINST_BROOD
        } else {
            &EXPANSION
        };
        let reach = (wider * scheduled(expansion, tick)).min(max_reach);
        if let Some((pos, fp)) = self.site(S::SIPHON_T1, here, reach, entity) {
            return Some((S::SIPHON_T1, pos, fp));
        }
        let later = if self.against_lattice() {
            DEFENCES_LATER_TICKS
        } else {
            0
        };
        for &(t, n, after) in &DEFENCES {
            let after = if t == S::FEELER { after } else { after + later };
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
        if (due || self.rich())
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
