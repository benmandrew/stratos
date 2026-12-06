//! A scripted match, standing in for AI opponents, played through the
//! economy.
//!
//! Before each tick the driver reads the simulation state and inserts that
//! tick's commands into the log, as AI players will. It keeps no state that
//! affects its decisions apart from the simulation itself, and every random
//! choice comes from the counter-based generator keyed by seed and tick, so
//! the same seed always gives the same match.
//!
//! Each scripted player starts with the commander of a skirmish start and
//! plays a fixed build order, every [`BRAIN_PERIOD`] ticks:
//!
//! - The commander works as an engineer that stays home: it builds and
//!   helps only within the base, and never reclaims in the field.
//! - Idle engineers first help to finish the player's unfinished sites,
//!   then start the most urgent structure: the first land factory,
//!   generators while projected energy income trails projected mass
//!   income, extractors on free deposits within a radius that grows with
//!   game time, more factories on a timetable, storage when a store is
//!   nearly full, radar of each tier as it unlocks, turrets in front of
//!   the base, and late in the match shield generators over the base and
//!   long-range artillery behind it. Spare engineers reclaim the wrecks
//!   round the rally point.
//! - Land factories share one group and air factories another. Each
//!   group's queue is kept topped up from a mix that follows the group's
//!   highest tier, with engineers added until the player has enough of
//!   each tier. Factories rally to the player's rally point.
//! - Upgrades follow a timetable, extractors and land factories first, and
//!   start only while the economy is not stalled and has mass in store, a
//!   few at a time.
//! - Units waiting at the rally point attack-move in waves every
//!   [`WAVE_PERIOD`] ticks, straight at the enemy or round a flank, one
//!   group per unit type. Idle units in the field push on to the enemy
//!   base.
//!
//! Players listed as not scripted (`--play`) get no commands from the
//! driver. The driver reads the whole state, not its players' views, so
//! it knows where the enemy base is without scouting; its orders still go
//! through the simulation's checks.

use std::collections::BTreeMap;

use sim::rng::{rand_f32, rand_u64, unit_f32};
use sim::{
    Active, Command, CommandKind, Footprint, Job, Layer, MapInfo, PlayerEconomy, Sim,
    StructureKind, StructureTypeId as S, Target, UnitHandle, UnitTypeId as U, Vec2,
};

/// Players in the demo.
pub const PLAYERS: usize = 2;

/// The scripted players think on one tick in this many, staggered.
const BRAIN_PERIOD: u32 = 10;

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
        (U::ASSAULT_WALKER, 2),
        (U::HEAVY_ARTILLERY, 1),
        (U::HEAVY_AA, 1),
        (U::SNIPER, 1),
    ],
];
const AIR_MIX: [&[(U, u32)]; 3] = [
    &[(U::INTERCEPTOR, 3), (U::LIGHT_BOMBER, 2), (U::AIR_SCOUT, 1)],
    &[(U::GUNSHIP, 3)],
    &[
        (U::AIR_SUPERIORITY, 2),
        (U::STRATEGIC_BOMBER, 1),
        (U::HEAVY_GUNSHIP, 1),
    ],
];
/// Weight factor of a group's highest tier in its mix.
const TOP_TIER_WEIGHT: u32 = 3;
/// A group's queue is topped up when it holds fewer than this many units
/// per factory.
const QUEUE_PER_FACTORY: usize = 2;

/// Upgrades in priority order, the next factory tier first: (from type,
/// earliest tick, most structures of the kind at the higher tier). Ticks
/// are at 10 per second.
const UPGRADES: [(S, u32, usize); 6] = [
    (S::LAND_FACTORY_T2, 5_400, 2),
    (S::AIR_FACTORY_T2, 6_600, 1),
    (S::MASS_EXTRACTOR_T1, 1_500, usize::MAX),
    (S::LAND_FACTORY_T1, 2_400, 5),
    (S::AIR_FACTORY_T1, 3_600, 2),
    (S::MASS_EXTRACTOR_T2, 5_400, usize::MAX),
];
/// Mass a player keeps in store before starting an upgrade.
const UPGRADE_RESERVE: f32 = 150.0;
/// Factories of each kind wanted from each tick on.
const LAND_FACTORIES: [(usize, u32); 6] = [
    (1, 0),
    (2, 1_800),
    (3, 3_600),
    (4, 5_400),
    (6, 7_200),
    (8, 9_000),
];
const AIR_FACTORIES: [(usize, u32); 4] = [(1, 3_000), (2, 6_000), (3, 8_400), (4, 9_600)];
/// More land factories are built while mass piles up, up to this many.
const MAX_LAND_FACTORIES: usize = 12;
/// Radar, turrets and strategic structures wanted from each tick on:
/// (type, count, tick).
const DEFENCES: [(S, usize, u32); 9] = [
    (S::RADAR_T1, 1, 1_200),
    (S::RADAR_T2, 1, 5_400),
    (S::RADAR_T3, 1, 8_400),
    (S::POINT_DEFENCE_T1, 2, 3_600),
    (S::ANTI_AIR_T1, 2, 3_600),
    (S::POINT_DEFENCE_T2, 2, 6_600),
    (S::ANTI_AIR_T2, 2, 6_600),
    (S::SHIELD_GENERATOR, 2, 9_000),
    (S::ARTILLERY_T3, 1, 9_600),
];
/// Extractors are built on deposits this far from the base, from each
/// tick on.
const EXPANSION: [(f32, u32); 3] = [(450.0, 0), (1_600.0, 1_800), (3_200.0, 5_400)];
/// Engineers wanted of each tier: (base, extra per minute, most).
const ENGINEERS: [(u32, u32, u32); 3] = [(5, 1, 12), (3, 0, 3), (4, 0, 4)];
/// Land factories build only engineers until this tick.
const ARMY_TICK: u32 = 1_200;

/// Energy income wanted per unit of mass income, plus a margin.
const ENERGY_PER_MASS: f32 = 8.5;
const ENERGY_MARGIN: f32 = 40.0;

/// Fractions of the way from a base to the enemy base.
const RALLY_FRACTION: f32 = 0.2;

/// Idle units this close to their own base centre walk to the rally point.
const BASE_RADIUS_M: f32 = 700.0;
/// Idle units this close to the rally point wait there for a wave.
const RALLY_RADIUS_M: f32 = 500.0;
/// Units scatter this far around the rally point.
const RALLY_SPREAD_M: f32 = 250.0;
/// Idle units this close to the enemy base centre mill about inside it.
const ENEMY_BASE_RADIUS_M: f32 = 1_200.0;

/// Ticks between waves for one player. The two players alternate.
const WAVE_PERIOD: u32 = 300;
/// A wave leaves only if at least this many units wait at the rally point.
const WAVE_MIN: usize = 15;
/// Chance that a waiting unit joins a wave; the rest stay as a garrison.
const WAVE_JOIN_CHANCE: f32 = 0.85;
/// Sideways offset of a flanking waypoint from the line between bases.
const FLANK_OFFSET_M: f32 = 1_200.0;

/// Idle units are reconsidered on one tick in this many, staggered by ID,
/// so orders are spread out rather than sent in bursts.
const IDLE_STAGGER: u64 = 10;
/// Idle units in one cell of this size, in metres, move as one group.
const BATCH_CELL_M: f32 = 800.0;
/// Half the width of a wave's front: its groups, one per unit type, are
/// spread across it.
const WAVE_FRONT_M: f32 = 350.0;
/// Fighting is counted in cells of this size, in metres, to find the
/// hotspot.
const HOTSPOT_CELL_M: f32 = 400.0;
/// Spare engineers reclaim wrecks this close to the rally point.
const RECLAIM_RADIUS_M: f32 = 700.0;

/// Units are kept this far from the map edge.
const EDGE_MARGIN_M: f32 = 150.0;

/// Random streams used by the driver, apart from the simulation's own.
mod stream {
    pub const RALLY: u64 = 0xD002;
    pub const ROUTE: u64 = 0xD003;
    pub const JOIN: u64 = 0xD004;
    pub const WAVE_JITTER: u64 = 0xD005;
    pub const PUSH: u64 = 0xD006;
    pub const MILL: u64 = 0xD008;
    pub const MIX: u64 = 0xD009;
}

/// Picks from a mix for a group whose highest tier is `tier`, with the
/// random value `r`.
fn pick(mix: [&[(U, u32)]; 3], tier: u8, r: u64) -> U {
    let top = usize::from(tier.clamp(1, 3));
    let weighted = || {
        mix[..top].iter().enumerate().flat_map(move |(k, list)| {
            let f = if k + 1 == top { TOP_TIER_WEIGHT } else { 1 };
            list.iter().map(move |&(t, w)| (t, w * f))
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

/// One player's fixed layout.
#[derive(Clone, Debug)]
pub struct PlayerLayout {
    pub base: Vec2,
    pub rally: Vec2,
    /// Unit vector from the base towards the enemy base.
    forward: Vec2,
    enemy: usize,
}

/// Running totals for the HUD and tests. They do not affect the driver's
/// decisions.
#[derive(Clone, Copy, Debug, Default)]
pub struct DemoStats {
    /// Units each player has had, counted by new IDs.
    pub spawned: [u64; PLAYERS],
    /// Units each player has lost.
    pub losses: [u64; PLAYERS],
    /// Units with a weapon target at the last tick.
    pub in_contact: usize,
    /// Waves launched by each player.
    pub waves: [u32; PLAYERS],
    /// Highest factory tier each player has finished.
    pub tier: [u8; PLAYERS],
    /// Tick at which each player first finished a T2 and a T3 factory.
    pub tier_tick: [[Option<u32>; 2]; PLAYERS],
    /// One more than the highest unit ID seen for each player, for
    /// counting new units.
    next_id: [u64; PLAYERS],
}

/// The scripted driver.
pub struct Demo {
    seed: u64,
    extent: Vec2,
    pub players: [PlayerLayout; PLAYERS],
    /// Which players the driver plays.
    pub scripted: [bool; PLAYERS],
    /// Command sequence number for each player within the current tick.
    seq: [u32; PLAYERS],
    pub stats: DemoStats,
    /// The grid cell with the most units in contact at the last tick.
    hotspot: Option<Vec2>,
}

/// One scripted player's view of its own side, taken at a brain tick.
struct Side<'a> {
    sim: &'a Sim,
    owner: u8,
    economy: PlayerEconomy,
    /// Rows of the player's structures, by ID.
    structures: Vec<usize>,
    /// Rows of the player's engineers, by ID.
    engineers: Vec<usize>,
    /// Footprints and types of builds that engineers are on their way to,
    /// including those ordered this tick.
    planned: Vec<(S, Footprint)>,
}

impl<'a> Side<'a> {
    fn new(sim: &'a Sim, p: usize) -> Self {
        let owner = p as u8;
        let s = sim.structures();
        let u = sim.units();
        let mut structures: Vec<usize> = (0..s.len()).filter(|&j| s.owners()[j] == owner).collect();
        structures.sort_unstable_by_key(|&j| s.ids()[j]);
        let mut engineers: Vec<usize> = (0..u.len())
            .filter(|&i| u.owners()[i] == owner && u.types()[i].def().is_engineer())
            .collect();
        engineers.sort_unstable_by_key(|&i| u.ids()[i]);
        let mut planned = Vec::new();
        for &i in &engineers {
            for job in &u.work()[i].jobs {
                if let Job::Build { stype, footprint } = *job {
                    planned.push((stype, footprint));
                }
            }
        }
        Self {
            sim,
            owner,
            economy: *sim.economy().player(owner).expect("demo players exist"),
            structures,
            engineers,
            planned,
        }
    }

    /// Structures of a type, finished or not, plus planned ones.
    fn count(&self, t: S) -> usize {
        let s = self.sim.structures();
        self.structures
            .iter()
            .filter(|&&j| s.types()[j] == t)
            .count()
            + self.planned.iter().filter(|p| p.0 == t).count()
    }

    /// Structures of a kind, finished or not, plus planned ones.
    fn count_kind(&self, k: StructureKind) -> usize {
        let s = self.sim.structures();
        self.structures
            .iter()
            .filter(|&&j| s.types()[j].def().kind == k)
            .count()
            + self.planned.iter().filter(|p| p.0.def().kind == k).count()
    }

    /// Mass and energy income per second once every site and planned
    /// build is finished.
    fn projected_income(&self) -> (f32, f32) {
        let s = self.sim.structures();
        let types = self
            .structures
            .iter()
            .map(|&j| s.types()[j])
            .chain(self.planned.iter().map(|p| p.0));
        // The commander's income, then the structures'.
        let u = self.sim.units();
        let (mut m, mut e) = (0.0, 0.0);
        for i in 0..u.len() {
            if u.owners()[i] == self.owner {
                m += u.types()[i].def().mass_income;
                e += u.types()[i].def().energy_income;
            }
        }
        for t in types {
            m += t.def().mass_income;
            e += t.def().energy_income;
        }
        (m, e)
    }

    fn reserved(&self, fp: &Footprint) -> bool {
        self.planned.iter().any(|(_, p)| p.overlaps(fp))
    }

    /// Where to build a structure of type `t`: for an extractor, the free
    /// deposit nearest `near` within `reach` of the base; otherwise the
    /// free spot nearest an anchor that depends on the kind, on a grid
    /// spaced to leave lanes between structures.
    fn site(&self, me: &PlayerLayout, t: S, near: Vec2, reach: f32) -> Option<(Vec2, Footprint)> {
        let def = t.def();
        if def.kind == StructureKind::MassExtractor {
            return self
                .sim
                .map_info()
                .deposits
                .iter()
                .filter(|&&d| (d - me.base).length() <= reach)
                .filter_map(|&d| {
                    let fp = self.sim.check_site(self.owner, t, d)?;
                    (!self.reserved(&fp)).then_some(((d - near).length_squared(), d, fp))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, d, fp)| (d, fp));
        }
        let (anchor, spacing) = match def.kind {
            StructureKind::LandFactory | StructureKind::AirFactory => {
                (me.base + me.forward * 110.0, 110.0)
            }
            StructureKind::Turret => (me.base + me.forward * 420.0, 60.0),
            // Shields over the factories and the base's core.
            StructureKind::Shield => (me.base + me.forward * 60.0, 70.0),
            StructureKind::Artillery => (me.base - me.forward * 320.0, 90.0),
            _ => (
                me.base - me.forward * 150.0,
                (def.size_m() + 20.0).max(30.0),
            ),
        };
        const REACH: i32 = 7;
        let mut offsets: Vec<(i32, i32)> = (-REACH..=REACH)
            .flat_map(|i| (-REACH..=REACH).map(move |j| (i, j)))
            .collect();
        offsets.sort_unstable_by_key(|&(i, j)| (i * i + j * j, i, j));
        offsets.into_iter().find_map(|(i, j)| {
            let pos = anchor + Vec2::new(i as f32, j as f32) * spacing;
            let fp = self.sim.check_site(self.owner, t, pos)?;
            (!self.reserved(&fp)).then_some((pos, fp))
        })
    }
}

/// The first entry of a timetable whose tick has passed, counting from the
/// end, as a value.
fn scheduled<T: Copy + Default>(table: &[(T, u32)], tick: u32) -> T {
    table
        .iter()
        .rev()
        .find(|&&(_, t)| tick >= t)
        .map_or_else(T::default, |&(v, _)| v)
}

impl Demo {
    /// Lays out the bases from the map's starts.
    pub fn new(seed: u64, extent: Vec2, info: &MapInfo) -> Self {
        let layout = |me: usize, enemy: usize| {
            let base = info.starts[me];
            let to_enemy = info.starts[enemy] - base;
            PlayerLayout {
                base,
                rally: base + to_enemy * RALLY_FRACTION,
                forward: to_enemy / to_enemy.length(),
                enemy,
            }
        };
        Self {
            seed,
            extent,
            players: [layout(0, 1), layout(1, 0)],
            scripted: [true; PLAYERS],
            seq: [0; PLAYERS],
            stats: DemoStats::default(),
            hotspot: None,
        }
    }

    /// The point with the most fighting at the last tick, if any.
    pub fn hotspot(&self) -> Option<Vec2> {
        self.hotspot
    }

    /// Inserts the commands for the tick the simulation runs next.
    pub fn issue(&mut self, sim: &mut Sim) {
        let tick = sim.current_tick();
        self.seq = [0; PLAYERS];
        let mut out = Vec::new();
        for p in 0..PLAYERS {
            if self.scripted[p] && (tick + p as u32 * BRAIN_PERIOD / 2).is_multiple_of(BRAIN_PERIOD)
            {
                self.brain(sim, p, tick, &mut out);
            }
        }
        self.handle_idle(sim, tick, &mut out);
        self.launch_waves(sim, tick, &mut out);
        self.survey(sim);
        for (player, kind) in out {
            let seq = self.seq[player];
            self.seq[player] += 1;
            let cmd = Command {
                tick,
                player: player as u8,
                seq,
                kind,
            };
            sim.insert_command(cmd)
                .expect("the driver only issues commands for the next tick");
        }
    }

    /// One scripted player's economy: factories, upgrades and engineers.
    fn brain(&self, sim: &Sim, p: usize, tick: u32, out: &mut Vec<(usize, CommandKind)>) {
        let mut side = Side::new(sim, p);
        let saving = self.start_upgrades(&side, p, tick, out);
        self.run_factories(&side, p, tick, saving, out);
        self.task_engineers(&mut side, p, tick, out);
    }

    /// Groups each kind of factory into one group, sets rally points and
    /// keeps the queues topped up.
    fn run_factories(
        &self,
        side: &Side,
        p: usize,
        tick: u32,
        saving: bool,
        out: &mut Vec<(usize, CommandKind)>,
    ) {
        let me = &self.players[p];
        let s = side.sim.structures();
        let u = side.sim.units();
        for layer in [Layer::Land, Layer::Air] {
            let rows: Vec<usize> = side
                .structures
                .iter()
                .copied()
                .filter(|&j| s.types()[j].def().kind.builds() == Some(layer))
                .collect();
            let Some(&main) = rows.iter().find(|&&j| s.is_complete(j)) else {
                continue;
            };
            let group = s.factories()[main].group;
            let strays: Vec<_> = rows
                .iter()
                .filter(|&&j| s.factories()[j].group != group)
                .map(|&j| s.handle_at(j))
                .collect();
            if !strays.is_empty() {
                out.push((
                    p,
                    CommandKind::JoinGroup {
                        factories: strays,
                        group_of: s.handle_at(main),
                    },
                ));
            }
            let unrallied: Vec<_> = rows
                .iter()
                .filter(|&&j| s.factories()[j].rally.is_none())
                .map(|&j| s.handle_at(j))
                .collect();
            if !unrallied.is_empty() {
                let side_step = Vec2::new(-me.forward.y, me.forward.x);
                let offset = if layer == Layer::Air { 150.0 } else { -60.0 };
                out.push((
                    p,
                    CommandKind::SetRally {
                        structures: unrallied,
                        pos: me.rally + side_step * offset,
                    },
                ));
            }
            let finished: Vec<usize> = rows.iter().copied().filter(|&j| s.is_complete(j)).collect();
            let tier = finished
                .iter()
                .map(|&j| s.types()[j].def().tier)
                .max()
                .unwrap_or(1);
            let Some(queue) = side.sim.factory_groups().get(group).map(|g| &g.queue) else {
                continue;
            };
            let handle = vec![s.handle_at(main)];
            let mut batch = Vec::new();
            if layer == Layer::Land {
                // Engineers first, at most two of a tier at a time.
                let mut have = [0u32; 3];
                for &i in &side.engineers {
                    let t = u.types()[i].def();
                    if t.buildable {
                        have[usize::from(t.tier) - 1] += 1;
                    }
                }
                let engineer = [U::ENGINEER_T1, U::ENGINEER_T2, U::ENGINEER_T3];
                for (k, &(base, per_min, most)) in ENGINEERS.iter().enumerate() {
                    if k + 1 > usize::from(tier) {
                        break;
                    }
                    let coming = queue.iter().filter(|&&t| t == engineer[k]).count()
                        + rows
                            .iter()
                            .filter(|&&j| s.factories()[j].current == Some(engineer[k]))
                            .count();
                    let want = (base + per_min * tick / 600).min(most) as usize;
                    let short = want.saturating_sub(have[k] as usize + coming);
                    for _ in 0..short.min(2usize.saturating_sub(coming)) {
                        batch.push(engineer[k]);
                    }
                }
            }
            // Combat units only once the base has its first extractors, and
            // none while the economy stalls hard or saves for a factory
            // upgrade: one per factory while it stalls a little, more while
            // it keeps up, and more again while mass piles up.
            let e = &side.economy;
            let per_factory = if tick < ARMY_TICK || saving || e.efficiency < 0.7 {
                0
            } else if e.efficiency < 0.95 {
                1
            } else if e.mass >= 0.8 * e.mass_capacity {
                QUEUE_PER_FACTORY + 2
            } else {
                QUEUE_PER_FACTORY
            };
            // Each factory's share is picked for its own tier, so that
            // lower-tier factories have work they can take; an idle
            // factory that can take nothing in the queue gets its share at
            // once.
            let mix = if layer == Layer::Land {
                LAND_MIX
            } else {
                AIR_MIX
            };
            let mut shares: Vec<u8> = Vec::new();
            let missing = (per_factory * finished.len()).saturating_sub(queue.len());
            for k in 0..missing {
                shares.push(s.types()[finished[k % finished.len()]].def().tier);
            }
            for &j in &finished {
                let ftier = s.types()[j].def().tier;
                let idle = s.factories()[j].current.is_none() && s.upgrades()[j].is_none();
                let stuck = !queue.iter().any(|q| q.def().tier <= ftier);
                if per_factory > 0 && idle && stuck && !shares.contains(&ftier) {
                    shares.extend(std::iter::repeat_n(ftier, per_factory));
                }
            }
            for (k, ftier) in shares.into_iter().enumerate() {
                let key = (p as u64) << 32 | (k as u64) << 8 | u64::from(layer == Layer::Air);
                batch.push(pick(
                    mix,
                    ftier,
                    rand_u64(self.seed, tick, key, stream::MIX),
                ));
            }
            for unit_type in batch {
                out.push((
                    p,
                    CommandKind::QueueUnits {
                        factories: handle.clone(),
                        unit_type,
                        count: 1,
                    },
                ));
            }
        }
    }

    /// Starts at most one upgrade from the timetable, a few at a time,
    /// while the economy keeps up and has mass in store. Returns whether a
    /// factory upgrade is due but waits for mass, so that production
    /// holds back.
    fn start_upgrades(
        &self,
        side: &Side,
        p: usize,
        tick: u32,
        out: &mut Vec<(usize, CommandKind)>,
    ) -> bool {
        let me = &self.players[p];
        let s = side.sim.structures();
        let e = &side.economy;
        let busy = |j: usize| s.upgrades()[j].is_some() || s.factories()[j].upgrade_pending;
        let running = side.structures.iter().filter(|&&j| busy(j)).count();
        let allowed = 1
            + usize::from(e.mass_income >= 15.0)
            + usize::from(e.mass_income >= 40.0)
            + usize::from(e.mass >= 0.5 * e.mass_capacity);
        let healthy = e.efficiency >= 0.9 && e.mass >= UPGRADE_RESERVE.min(0.5 * e.mass_capacity);
        // Factories may take one slot past the limit, so that slow
        // extractor upgrades in a stalled economy cannot hold back the
        // next tier.
        if running > allowed {
            return false;
        }
        for &(from, after, most) in &UPGRADES {
            if tick < after {
                continue;
            }
            let kind = from.def().kind;
            if running >= allowed && !kind.is_factory() {
                continue;
            }
            let higher = side
                .structures
                .iter()
                .filter(|&&j| {
                    let def = s.types()[j].def();
                    def.kind == kind
                        && (def.tier > from.def().tier || (s.types()[j] == from && busy(j)))
                })
                .count();
            if higher >= most {
                continue;
            }
            // Keep one factory of each kind producing.
            if kind.is_factory() {
                let producing = side
                    .structures
                    .iter()
                    .filter(|&&j| s.types()[j].def().kind == kind && s.is_complete(j) && !busy(j))
                    .count();
                if producing < 2
                    && side
                        .structures
                        .iter()
                        .any(|&j| busy(j) && s.types()[j].def().kind == kind)
                {
                    continue;
                }
            }
            let best = side
                .structures
                .iter()
                .copied()
                .filter(|&j| s.types()[j] == from && s.is_complete(j) && !busy(j))
                .min_by(|&a, &b| {
                    let d = |j: usize| (s.footprints()[j].centre() - me.base).length_squared();
                    d(a).total_cmp(&d(b)).then(s.ids()[a].cmp(&s.ids()[b]))
                });
            if let Some(j) = best {
                if !healthy {
                    if kind.is_factory() {
                        return true;
                    }
                    continue;
                }
                out.push((
                    p,
                    CommandKind::Upgrade {
                        structures: vec![s.handle_at(j)],
                    },
                ));
                return false;
            }
        }
        false
    }

    /// Gives each idle engineer a job: help to finish a site, start the
    /// most urgent structure, or reclaim near the rally point.
    fn task_engineers(
        &self,
        side: &mut Side,
        p: usize,
        tick: u32,
        out: &mut Vec<(usize, CommandKind)>,
    ) {
        let me = &self.players[p];
        let sim = side.sim;
        let s = sim.structures();
        let u = sim.units();
        // Unfinished sites and the engineers on each.
        let mut sites: Vec<(usize, usize)> = side
            .structures
            .iter()
            .filter(|&&j| !s.is_complete(j))
            .map(|&j| (j, 0))
            .collect();
        for &i in &side.engineers {
            let w = &u.work()[i];
            let on = match (w.active, w.jobs.first()) {
                (Active::Build(h), _) => Some(h),
                (_, Some(Job::Repair(Target::Structure(h)))) => Some(*h),
                _ => None,
            };
            if let Some(site) = on.and_then(|h| s.dense_index(h))
                && let Some(entry) = sites.iter_mut().find(|e| e.0 == site)
            {
                entry.1 += 1;
            }
        }
        let wreck_near_rally = sim
            .wrecks()
            .positions()
            .iter()
            .any(|w| (w.xy() - me.rally).length() < RECLAIM_RADIUS_M);
        // With energy gone, every builder moves to the unfinished
        // generators: the flow economy shares energy among all builds, so
        // only fewer builds finish the generators sooner.
        let e = &side.economy;
        let crisis = e.energy < 0.1 * e.energy_capacity && e.energy_demand > e.energy_income;
        let generators: Vec<usize> = sites
            .iter()
            .map(|&(j, _)| j)
            .filter(|&j| s.types()[j].def().kind == StructureKind::EnergyGenerator)
            .collect();
        let on_generator = |i: usize| {
            let w = &u.work()[i];
            match (w.active, w.jobs.first().copied()) {
                (Active::Build(h), _) | (_, Some(Job::Repair(Target::Structure(h)))) => s
                    .dense_index(h)
                    .is_some_and(|j| s.types()[j].def().kind == StructureKind::EnergyGenerator),
                (_, Some(Job::Build { stype, .. })) => {
                    stype.def().kind == StructureKind::EnergyGenerator
                }
                _ => false,
            }
        };
        for k in 0..side.engineers.len() {
            let i = side.engineers[k];
            let here = u.positions()[i].xy();
            if crisis && !on_generator(i) {
                let commander = u.types()[i].is_commander();
                let nearest = generators
                    .iter()
                    .copied()
                    .filter(|&j| {
                        !commander
                            || (s.footprints()[j].centre() - me.base).length() < BASE_RADIUS_M
                    })
                    .min_by(|&a, &b| {
                        let d = |j: usize| (s.footprints()[j].centre() - here).length_squared();
                        d(a).total_cmp(&d(b)).then(s.ids()[a].cmp(&s.ids()[b]))
                    });
                if let Some(j) = nearest {
                    out.push((
                        p,
                        CommandKind::Repair {
                            units: vec![u.handle_at(i)],
                            target: Target::Structure(s.handle_at(j)),
                            queue: false,
                        },
                    ));
                    continue;
                }
            }
            if !u.work()[i].is_idle() {
                continue;
            }
            let units = vec![u.handle_at(i)];
            let tier = u.types()[i].def().tier;
            // The commander stays home. It builds ten times as fast as an
            // engineer, so its demand alone can stall the economy: while
            // the economy stalls it builds only power and extractors.
            let commander = u.types()[i].is_commander();
            let home = |at: Vec2| !commander || (at - me.base).length() < BASE_RADIUS_M;
            let afford = |t: S| {
                !commander
                    || e.efficiency >= 0.9
                    || matches!(
                        t.def().kind,
                        StructureKind::EnergyGenerator | StructureKind::MassExtractor
                    )
                    || side.count_kind(StructureKind::LandFactory) == 0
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
                    let cells = s.types()[*j].def().cells as usize;
                    (*n == 0 || (cells >= 3 && *n < 1 + cells / 2))
                        && home(s.footprints()[*j].centre())
                        && afford(s.types()[*j])
                })
                .min_by(|a, b| {
                    let d = |j: usize| (s.footprints()[j].centre() - here).length_squared();
                    d(a.0).total_cmp(&d(b.0))
                });
            if let Some((j, n)) = help {
                *n += 1;
                let target = Target::Structure(s.handle_at(*j));
                out.push((
                    p,
                    CommandKind::Repair {
                        units,
                        target,
                        queue: false,
                    },
                ));
                continue;
            }
            if let Some((structure_type, pos, fp)) = self
                .next_build(side, me, tier, here, tick, reach)
                .filter(|b| home(b.1) && afford(b.0))
            {
                side.planned.push((structure_type, fp));
                out.push((
                    p,
                    CommandKind::Build {
                        units,
                        structure_type,
                        pos,
                        queue: false,
                    },
                ));
                continue;
            }
            if commander {
                if !home(here) || (here - me.base).length() > 0.5 * BASE_RADIUS_M {
                    out.push((
                        p,
                        CommandKind::Move {
                            units,
                            target: me.base,
                        },
                    ));
                }
                continue;
            }
            if wreck_near_rally {
                out.push((
                    p,
                    CommandKind::AreaReclaim {
                        units,
                        centre: me.rally,
                        radius: RECLAIM_RADIUS_M,
                        queue: false,
                    },
                ));
            }
        }
    }

    /// The most urgent structure for an engineer of `tier` at `here`, and
    /// where to put it. Extractors are looked for at most `max_reach`
    /// from the base.
    fn next_build(
        &self,
        side: &Side,
        me: &PlayerLayout,
        tier: u8,
        here: Vec2,
        tick: u32,
        max_reach: f32,
    ) -> Option<(S, Vec2, Footprint)> {
        let e = &side.economy;
        let try_build = |t: S| {
            if t.def().tier > tier {
                return None;
            }
            side.site(me, t, here, 0.0).map(|(pos, fp)| (t, pos, fp))
        };
        let lands = side.count_kind(StructureKind::LandFactory);
        if lands == 0 {
            return try_build(S::LAND_FACTORY_T1);
        }
        let (mass, energy) = side.projected_income();
        let low_power = energy < ENERGY_PER_MASS * mass + ENERGY_MARGIN;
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
            && side.count(S::MASS_STORAGE) < 4
            && let Some(b) = try_build(S::MASS_STORAGE)
        {
            return Some(b);
        }
        let reach = scheduled(&EXPANSION, tick).min(max_reach);
        if let Some((pos, fp)) = side.site(me, S::MASS_EXTRACTOR_T1, here, reach) {
            return Some((S::MASS_EXTRACTOR_T1, pos, fp));
        }
        let short = e.energy < 0.5 * e.energy_capacity || e.energy_demand > e.energy_income;
        if short
            && low_power
            && let Some(b) = try_build(generator)
        {
            return Some(b);
        }
        let rich =
            e.mass_income >= 40.0 && e.mass >= 0.8 * e.mass_capacity && lands < MAX_LAND_FACTORIES;
        if ((lands < scheduled(&LAND_FACTORIES, tick) && mass >= 4.0 * lands as f32) || rich)
            && let Some(b) = try_build(S::LAND_FACTORY_T1)
        {
            return Some(b);
        }
        if side.count_kind(StructureKind::AirFactory) < scheduled(&AIR_FACTORIES, tick)
            && let Some(b) = try_build(S::AIR_FACTORY_T1)
        {
            return Some(b);
        }
        if e.mass >= 0.85 * e.mass_capacity
            && e.mass_income >= 10.0
            && side.count(S::MASS_STORAGE) < 4
            && let Some(b) = try_build(S::MASS_STORAGE)
        {
            return Some(b);
        }
        if e.energy >= 0.85 * e.energy_capacity
            && e.energy_income >= 300.0
            && side.count(S::ENERGY_STORAGE) < 2
            && let Some(b) = try_build(S::ENERGY_STORAGE)
        {
            return Some(b);
        }
        for &(t, n, after) in &DEFENCES {
            if tick >= after
                && side.count(t) < n
                && let Some(b) = try_build(t)
            {
                return Some(b);
            }
        }
        None
    }

    /// Gives idle combat units something to do, by where they stand: fresh
    /// units go to the rally point, units in the field attack-move on to
    /// the enemy base, and units inside the enemy base attack-move about
    /// it. Units at the rally point wait for a wave. Idle units of one
    /// player, with the same errand, in one cell of a coarse grid, move as
    /// one group. Engineers are left to the brain.
    fn handle_idle(&self, sim: &Sim, tick: u32, out: &mut Vec<(usize, CommandKind)>) {
        /// What a batch of idle units does next.
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        enum Errand {
            Rally,
            Push,
            Mill,
        }
        let u = sim.units();
        let cols = (self.extent.x / BATCH_CELL_M) as u32 + 1;
        let mut batches: BTreeMap<(usize, Errand, u32), Vec<UnitHandle>> = BTreeMap::new();
        for i in 0..u.len() {
            let id = u.ids()[i].0;
            if u.targets()[i].is_some() || !(u64::from(tick) + id).is_multiple_of(IDLE_STAGGER) {
                continue;
            }
            let p = usize::from(u.owners()[i]);
            if !self.scripted[p] || u.types()[i].def().is_engineer() {
                continue;
            }
            let me = &self.players[p];
            let enemy = &self.players[me.enemy];
            let here = u.positions()[i].xy();
            let errand = if (here - me.base).length() < BASE_RADIUS_M {
                Errand::Rally
            } else if (here - me.rally).length() < RALLY_RADIUS_M {
                continue;
            } else if (here - enemy.base).length() < ENEMY_BASE_RADIUS_M {
                Errand::Mill
            } else {
                Errand::Push
            };
            let c = (here / BATCH_CELL_M).clamp(Vec2::ZERO, Vec2::new(1e6, 1e6));
            let cell = c.y as u32 * cols + c.x as u32;
            batches
                .entry((p, errand, cell))
                .or_default()
                .push(u.handle_at(i));
        }
        for ((p, errand, cell), units) in batches {
            let me = &self.players[p];
            let enemy = &self.players[me.enemy];
            let key = (p as u64) << 40 | (errand as u64) << 32 | u64::from(cell);
            let target = match errand {
                Errand::Rally => {
                    me.rally + disc(self.seed, tick, key, stream::RALLY) * RALLY_SPREAD_M
                }
                Errand::Mill => {
                    if rand_f32(self.seed, tick, key, stream::MILL) > 0.3 {
                        continue;
                    }
                    enemy.base + disc(self.seed, tick, key, stream::PUSH) * 900.0
                }
                Errand::Push => enemy.base + disc(self.seed, tick, key, stream::PUSH) * 700.0,
            };
            let target = self.clamp(target);
            let kind = match errand {
                Errand::Rally => CommandKind::Move { units, target },
                Errand::Push | Errand::Mill => CommandKind::AttackMove { units, target },
            };
            out.push((p, kind));
        }
    }

    /// Sends most of the combat units waiting at a rally point to
    /// attack-move, straight or round a flank. Each unit keeps roughly its
    /// place in the crowd, so the wave moves as a broad front rather than a
    /// single file.
    fn launch_waves(&mut self, sim: &Sim, tick: u32, out: &mut Vec<(usize, CommandKind)>) {
        let u = sim.units();
        for p in 0..PLAYERS {
            let offset = p as u32 * WAVE_PERIOD / 2;
            if !self.scripted[p] || tick < offset || !(tick - offset).is_multiple_of(WAVE_PERIOD) {
                continue;
            }
            let me = &self.players[p];
            let enemy = &self.players[me.enemy];
            let mut reserve = Vec::new();
            let mut centroid = Vec2::ZERO;
            for i in 0..u.len() {
                if usize::from(u.owners()[i]) == p
                    && !u.types()[i].def().is_engineer()
                    && u.targets()[i].is_none()
                    && (u.positions()[i].xy() - me.rally).length() < RALLY_RADIUS_M
                {
                    reserve.push(i);
                    centroid += u.positions()[i].xy();
                }
            }
            if reserve.len() < WAVE_MIN {
                continue;
            }
            centroid = centroid / reserve.len() as f32;

            // Three waves in five go straight at the enemy rally point; the
            // others swing out to either side of the line between the
            // bases.
            let route = rand_u64(self.seed, tick, p as u64, stream::ROUTE) % 5;
            let axis = enemy.base - me.base;
            let side = Vec2::new(-axis.y, axis.x) / axis.length();
            let mid = (me.rally + enemy.rally) * 0.5;
            let waypoint = match route {
                0..=2 => enemy.rally,
                3 => mid + side * FLANK_OFFSET_M,
                _ => mid - side * FLANK_OFFSET_M,
            };
            // One group per unit type, side by side across the line of
            // advance, so each keeps formation at its own speed.
            let mut groups: BTreeMap<U, Vec<UnitHandle>> = BTreeMap::new();
            for &i in &reserve {
                let id = u.ids()[i].0;
                if rand_f32(self.seed, tick, id, stream::JOIN) >= WAVE_JOIN_CHANCE {
                    continue;
                }
                groups.entry(u.types()[i]).or_default().push(u.handle_at(i));
            }
            let forward = (waypoint - centroid) / (waypoint - centroid).length().max(1.0);
            let across = Vec2::new(-forward.y, forward.x);
            let jitter = disc(self.seed, tick, p as u64, stream::WAVE_JITTER) * 80.0;
            let n = groups.len();
            for (k, (t, units)) in groups.into_iter().enumerate() {
                // Land groups spread across the front; aircraft go up the
                // middle.
                let slot = match t.def().layer {
                    Layer::Land if n > 1 => 2.0 * k as f32 / (n - 1) as f32 - 1.0,
                    _ => 0.0,
                };
                let target = waypoint + across * (slot * WAVE_FRONT_M) + jitter;
                let target = self.clamp(target);
                out.push((p, CommandKind::AttackMove { units, target }));
            }
            self.stats.waves[p] += 1;
        }
    }

    /// Counts units, losses, tiers and fighting for the HUD, and finds the
    /// hotspot: the cell with the most units that have a weapon target.
    fn survey(&mut self, sim: &Sim) {
        let u = sim.units();
        let stats = &mut self.stats;
        let mut alive = [0u64; PLAYERS];
        let mut next = stats.next_id;
        for (i, &o) in u.owners().iter().enumerate() {
            let p = usize::from(o);
            alive[p] += 1;
            let id = u.ids()[i].0;
            if id >= stats.next_id[p] {
                stats.spawned[p] += 1;
                next[p] = next[p].max(id + 1);
            }
        }
        stats.next_id = next;
        let s = sim.structures();
        for j in 0..s.len() {
            let p = usize::from(s.owners()[j]);
            let def = s.types()[j].def();
            let tier = def.tier;
            if p < PLAYERS && def.kind.is_factory() && s.is_complete(j) && tier > stats.tier[p] {
                stats.tier[p] = tier;
                if tier >= 2 {
                    let slot = &mut stats.tier_tick[p][usize::from(tier) - 2];
                    slot.get_or_insert(sim.current_tick());
                }
            }
        }
        for p in 0..PLAYERS {
            stats.losses[p] = stats.spawned[p] - alive[p];
        }
        let cols = (self.extent.x / HOTSPOT_CELL_M) as usize + 1;
        let rows = (self.extent.y / HOTSPOT_CELL_M) as usize + 1;
        let mut cells = vec![0u32; cols * rows];
        let mut in_contact = 0;
        for (i, c) in u.combat().iter().enumerate() {
            if !c.weapons.iter().any(|w| w.target.is_some()) {
                continue;
            }
            in_contact += 1;
            let at = u.positions()[i].xy() / HOTSPOT_CELL_M;
            let col = (at.x.max(0.0) as usize).min(cols - 1);
            let row = (at.y.max(0.0) as usize).min(rows - 1);
            cells[row * cols + col] += 1;
        }
        stats.in_contact = in_contact;
        self.hotspot = cells
            .iter()
            .enumerate()
            .max_by_key(|&(c, &n)| (n, std::cmp::Reverse(c)))
            .filter(|&(_, &n)| n > 0)
            .map(|(c, _)| {
                Vec2::new((c % cols) as f32 + 0.5, (c / cols) as f32 + 0.5) * HOTSPOT_CELL_M
            });
    }

    fn clamp(&self, p: Vec2) -> Vec2 {
        let m = Vec2::new(EDGE_MARGIN_M, EDGE_MARGIN_M);
        p.clamp(m, self.extent - m)
    }
}

/// A one-line summary of a player's factories and engineers, for
/// `--headless`.
pub fn describe_side(sim: &Sim, p: usize) -> String {
    let side = Side::new(sim, p);
    let s = sim.structures();
    let u = sim.units();
    let mut factories = [[0; 3]; 2];
    let (mut building, mut upgrading, mut sites) = (0, 0, 0);
    let (mut shields, mut guns) = (0, 0);
    for &j in &side.structures {
        let def = s.types()[j].def();
        if !s.is_complete(j) {
            sites += 1;
        } else if def.kind == StructureKind::Shield {
            shields += 1;
        } else if def.kind == StructureKind::Artillery {
            guns += 1;
        }
        if s.upgrades()[j].is_some() {
            upgrading += 1;
        }
        if let Some(layer) = def.kind.builds() {
            factories[usize::from(layer == Layer::Air)][usize::from(def.tier) - 1] += 1;
            building += usize::from(s.factories()[j].current.is_some());
        }
    }
    let queues: Vec<usize> = sim
        .factory_groups()
        .as_slice()
        .iter()
        .filter(|g| usize::from(g.owner) == p)
        .map(|g| g.queue.len())
        .collect();
    let mut tiers = [0; 3];
    for &i in &side.engineers {
        tiers[usize::from(u.types()[i].def().tier) - 1] += 1;
    }
    let idle = side
        .engineers
        .iter()
        .filter(|&&i| u.work()[i].is_idle())
        .count();
    format!(
        "land {:?} air {:?}, {building} building, {upgrading} upgrading, {sites} sites, \
         {shields} shields, {guns} guns, queues {queues:?}, engineers {:?} ({idle} idle)",
        factories[0], factories[1], tiers
    )
}

/// A uniformly random point in the unit disc.
fn disc(seed: u64, tick: u32, entity: u64, stream: u64) -> Vec2 {
    let r = rand_u64(seed, tick, entity, stream);
    let radius = unit_f32(r).sqrt();
    let angle = unit_f32(r << 24) * std::f32::consts::TAU;
    Vec2::new(libm::cosf(angle), libm::sinf(angle)) * radius
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use sim::generate_skirmish_map;

    use super::*;

    fn new_match(seed: u64, samples: u32) -> (Sim, Demo) {
        let (map, info) = generate_skirmish_map(seed, samples, PLAYERS);
        let map = Arc::new(map);
        let demo = Demo::new(seed, map.extent(), &info);
        (Sim::new_match(seed, map, Arc::new(info), PLAYERS), demo)
    }

    fn run(ticks: u32) -> (Vec<u64>, Sim) {
        let (mut sim, mut demo) = new_match(3, 401);
        let hashes = (0..ticks)
            .map(|_| {
                demo.issue(&mut sim);
                sim.tick()
            })
            .collect();
        (hashes, sim)
    }

    #[test]
    fn demo_is_deterministic() {
        let (a, sim) = run(600);
        let (b, _) = run(600);
        assert_eq!(a, b);
        sim.check_invariants().unwrap();
        assert!(sim.stats().structures_placed > 3, "the engineers build");
    }

    #[test]
    fn mixes_follow_the_top_tier() {
        let tiers = |tier: u8| {
            let mut seen = [false; 3];
            for r in 0..200 {
                seen[usize::from(pick(LAND_MIX, tier, r).def().tier) - 1] = true;
                seen[usize::from(pick(AIR_MIX, tier, r).def().tier) - 1] = true;
            }
            seen
        };
        assert_eq!(tiers(1), [true, false, false]);
        assert_eq!(tiers(2), [true, true, false]);
        assert_eq!(tiers(3), [true, true, true]);
    }

    /// Thirty minutes of the full-size demo: both sides grow their economy,
    /// reach T3 by twenty minutes, then raise shields and long-range guns. Slow without optimisation, so it runs in release
    /// builds only: `cargo test --release -p client`.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "needs a release build")]
    fn both_sides_reach_t3_then_build_strategic_weapons() {
        let (mut sim, mut demo) = new_match(crate::SEED, crate::MAP_SAMPLES);
        let start = [0, 1].map(|p| *sim.economy().player(p).unwrap());
        while sim.current_tick() < 12_000 {
            demo.issue(&mut sim);
            sim.tick();
        }
        sim.check_invariants().unwrap();
        for p in 0..PLAYERS {
            let e = sim.economy().player(p as u8).unwrap();
            println!(
                "player {p}: mass {:.0}/s, energy {:.0}/s, {} structures, {} units, \
                 T2 at {:?}, T3 at {:?}",
                e.mass_income,
                e.energy_income,
                e.structures,
                e.units,
                demo.stats.tier_tick[p][0],
                demo.stats.tier_tick[p][1],
            );
            assert!(
                e.mass_income >= 10.0 * start[p].mass_income,
                "player {p} mass"
            );
            assert!(
                e.energy_income >= 10.0 * start[p].energy_income,
                "player {p} energy"
            );
            assert_eq!(demo.stats.tier[p], 3, "player {p} reaches T3");
            assert!(demo.stats.waves[p] > 0, "player {p} attacks");
        }
        // Late in the match, both sides raise shields and long-range guns.
        while sim.current_tick() < 18_000 {
            demo.issue(&mut sim);
            sim.tick();
        }
        sim.check_invariants().unwrap();
        let s = sim.structures();
        for p in 0..PLAYERS {
            let side = Side::new(&sim, p);
            let built = |k: StructureKind| {
                side.structures
                    .iter()
                    .filter(|&&j| s.is_complete(j) && s.types()[j].def().kind == k)
                    .count()
            };
            assert!(built(StructureKind::Shield) > 0, "player {p} shields");
            assert!(
                built(StructureKind::Artillery) > 0,
                "player {p} long-range gun"
            );
        }
    }
}
