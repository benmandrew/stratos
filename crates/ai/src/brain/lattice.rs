//! Lattice's strategy: a rail network over the map, factories that each
//! keep to one type, and an army that rides to the front.
//!
//! The army layer is the shared one: its orders ride by themselves
//! wherever rail is quicker. This module runs the base and the network.
//!
//! - Every factory is a line of its own, and builds the type its place in
//!   the list gives it, so that its runs are long.
//! - The simulation lays the track of a new extractor or hub. The AI adds
//!   three kinds of its own: junctions that join a part cut off to the
//!   rest again, junctions that close a loop where two places are close
//!   but far apart by rail, and hubs in a chain towards the enemy and on
//!   both flanks.
//! - Turrets stand at the forward hubs, and at the junctions where most
//!   track meets.
//! - The army gathers at the furthest hub that its side holds, and leaves
//!   from there in large waves. Against Bastion it strikes from an outpost
//!   by the rules of [`super::raid`].
//! - Anti-air posts and carriers stay round the commander, since Lattice has
//!   no shields to stop an air strike at it.
//! - Late in the match, a railway gun is built by the track, and follows
//!   it towards the objective.

use sim::{
    Active, CommandKind, Footprint, Job, Layer, Obstacles, OrderInfo, OwnStructureInfo,
    OwnUnitInfo, SITE_TRACK_M, StructureKind, StructureTypeId as S, Target, UNIT_CAP,
    UnitTypeId as U, Vec2, is_rail, plan_track, track_crosses, track_fits,
};

use super::army::{Role, role};
use super::economy::{ASSEMBLY_REST, Upgrade, complete, scheduled};
use super::{Brain, LANE_CELLS, stream};

/// What the land factories build, by tier: the factory at place `k` keeps
/// to entry `k`, round and round.
const LAND_LINES: [[U; 6]; 3] = [
    [
        U::LATTICE_LINE_TANK,
        U::LATTICE_LINE_TANK,
        U::LATTICE_FIELD_GUN,
        U::LATTICE_LINE_TANK,
        U::LATTICE_AA_CARRIER,
        U::LATTICE_LINE_TANK,
    ],
    [
        U::LATTICE_MEDIUM_TANK,
        U::LATTICE_MEDIUM_TANK,
        U::LATTICE_MEDIUM_TANK,
        U::LATTICE_MEDIUM_TANK,
        U::LATTICE_AA_CARRIER,
        U::LATTICE_MEDIUM_TANK,
    ],
    [
        U::LATTICE_HEAVY_GUN,
        U::LATTICE_HEAVY_TANK,
        U::LATTICE_HEAVY_GUN,
        U::LATTICE_HEAVY_TANK,
        U::LATTICE_HEAVY_AA_CARRIER,
        U::LATTICE_HEAVY_GUN,
    ],
];
const AIR_LINES: [[U; 3]; 3] = [
    [U::LATTICE_FIGHTER; 3],
    [
        U::LATTICE_LEVEL_BOMBER,
        U::LATTICE_FIGHTER,
        U::LATTICE_LEVEL_BOMBER,
    ],
    [
        U::LATTICE_HEAVY_FIGHTER,
        U::LATTICE_LEVEL_BOMBER,
        U::LATTICE_HEAVY_FIGHTER,
    ],
];
/// The anti-air unit of each tier.
const ANTI_AIR: [U; 3] = [
    U::LATTICE_AA_CARRIER,
    U::LATTICE_AA_CARRIER,
    U::LATTICE_HEAVY_AA_CARRIER,
];
/// While the enemy comes by air, one land factory in this many turns to
/// anti-air.
const AA_EVERY: usize = 3;
/// The most fighters, and the most anti-air units on the ground: this
/// many, and this many more for each enemy aircraft in vision. A line
/// that has made enough turns to bombers or to tanks.
const FIGHTERS: (usize, usize) = (30, 2);
const FLAK: (usize, usize) = (20, 1);
/// From this many units on, T1 factories build no more army: the rest of
/// the unit cap is for better units.
const T1_UNITS: u32 = 300;
/// Units queued per factory.
const QUEUE: usize = 2;
const MAX_OUTRIDERS: usize = 3;
const MAX_SPOTTERS: usize = 2;
/// Engineers wanted of each tier: (base, extra per minute, most). Track
/// needs many hands.
const ENGINEERS: [(U, u32, u32, u32); 3] = [
    (U::LATTICE_ENGINEER_T1, 5, 1, 16),
    (U::LATTICE_ENGINEER_T2, 3, 0, 3),
    (U::LATTICE_ENGINEER_T3, 4, 0, 4),
];
/// Factories build only engineers until this tick.
const ARMY_TICK: u32 = 1_200;

const UPGRADES: [Upgrade; 6] = [
    (S::LATTICE_LAND_FACTORY_T2, 5_400, 2),
    (S::LATTICE_AIR_FACTORY_T2, 7_200, 1),
    (S::LATTICE_MASS_EXTRACTOR_T1, 1_500, usize::MAX),
    (S::LATTICE_LAND_FACTORY_T1, 2_400, 5),
    (S::LATTICE_AIR_FACTORY_T1, 4_200, 1),
    (S::LATTICE_MASS_EXTRACTOR_T2, 5_400, usize::MAX),
];
/// Factories wanted from each tick on.
const LAND_FACTORIES: [(usize, u32); 6] = [
    (1, 0),
    (2, 1_800),
    (3, 3_600),
    (4, 5_400),
    (6, 7_200),
    (8, 9_000),
];
const AIR_FACTORIES: [(usize, u32); 4] = [(1, 3_600), (2, 7_200), (3, 10_800), (4, 15_000)];
/// Rich players build more land factories, up to this many.
const MAX_LAND_FACTORIES: usize = 40;
/// Mass income wanted for each land factory: a line at full speed drains
/// twice what a common factory does.
const MASS_PER_FACTORY: f32 = 4.0;
/// Radar and turrets at home, wanted from each tick on: (type, count,
/// tick). The network's own turrets come on top.
const DEFENCES: [(S, usize, u32); 6] = [
    (S::LATTICE_RADAR_T1, 1, 1_200),
    (S::LATTICE_POINT_DEFENCE_T1, 2, 3_600),
    (S::LATTICE_ANTI_AIR_T1, 2, 3_600),
    (S::LATTICE_RADAR_T2, 1, 5_400),
    (S::LATTICE_POINT_DEFENCE_T2, 3, 6_600),
    (S::LATTICE_RADAR_T3, 1, 8_400),
];
/// The air defence round the commander, in mass, wanted from each tick on:
/// Lattice has no shields, so nothing else stops a strike at the commander
/// once the army has left. It grows to the mass of the strike aircraft in
/// sight, and takes at most this share of the army's mass.
const HOME_GUARD: [(usize, u32); 5] = [
    (1_100, 6_600),
    (3_000, 18_000),
    (8_000, 25_000),
    (14_000, 28_500),
    (18_000, 39_000),
];
const HOME_GUARD_SHARE: f32 = 0.2;
/// This share of it goes to T2 anti-air posts, up to this many and never
/// fewer than the least, and the rest to heavy anti-air carriers.
const POST_SHARE: f32 = 0.55;
const HOME_POSTS: (usize, usize) = (3, 24);
const HOME_CARRIERS: usize = 35;
/// Posts this close to the commander cover it.
const COVER_M: f32 = 300.0;
/// From this tick on the commander builds no more and waits at its post,
/// which lies this far behind the base, clear of the crowd round the hub.
/// The anti-air posts stand round it. The commander needs wider lanes than
/// the base keeps, so the base often shuts it out of the last stretch:
/// this near the post is near enough, and from further off it tries again
/// once in this many ticks.
const COMMANDER_HOME: u32 = 24_000;
const COMMANDER_POST_M: f32 = 350.0;
const COMMANDER_HOME_M: f32 = 150.0;
const COMMANDER_RETRY: u32 = 300;
/// Extractors are built on deposits this far from the base, from each
/// tick on.
const EXPANSION: [(f32, u32); 4] = [
    (600.0, 0),
    (2_000.0, 1_500),
    (3_600.0, 4_500),
    (6_000.0, 9_000),
];
/// The same against Brood. The earlier start wins matches against Brood
/// and loses them against Bastion.
const EXPANSION_AGAINST_BROOD: [(f32, u32); 4] = [
    (600.0, 0),
    (2_000.0, 1_000),
    (3_600.0, 3_000),
    (6_000.0, 6_000),
];
/// An extractor's site costs as much as this many metres of an engineer's
/// walk for each metre of new track.
const TRACK_COST: f32 = 2.0;
/// Energy per unit of mass that Lattice's types cost, with a share ahead
/// of it and a margin.
const ENERGY_PER_MASS: f32 = 9.5;
const ENERGY_AHEAD: f32 = 1.2;
const ENERGY_MARGIN: f32 = 30.0;

/// Hubs stand on the way to the enemy at the rally point and each this
/// many metres further on, the next one from each this many ticks on.
const HUB_STEP_M: f32 = 1_400.0;
const HUB_FROM: u32 = 3_000;
const HUB_TICKS: u32 = 2_400;
/// From this tick on, flank hubs stand on either side of the way to the
/// enemy: at this share of it, this far to the side. Bought in this order.
/// One goes beside the player's own track, if that comes this near to its
/// place. A flank with a hub within `FLANK_APART_M` of that spot needs none,
/// so track that later comes nearer to the place can bring a second hub.
/// The first hub on a side also serves the outer place there, unless it is
/// further than `FLANK_TRACK_M` from it.
const FLANK_FROM: u32 = 6_000;
const FLANK_HUBS: [(f32, f32); 4] = [
    (0.45, 2_000.0),
    (0.45, -2_000.0),
    (0.6, 2_800.0),
    (0.6, -2_800.0),
];
const FLANK_TRACK_M: f32 = 1_500.0;
const FLANK_APART_M: f32 = 1_000.0;
/// No hub on the straight way is planned nearer to the enemy start than
/// this.
const HUB_STOP_M: f32 = 2_000.0;
/// The army does not gather nearer to the enemy start than this.
const RALLY_STOP_M: f32 = 2_800.0;
/// Units this close to a hub, or bound for a point this close to it,
/// belong to the crowd that waits there, and those sent on from it gather
/// this widely round the next.
const CROWD_M: f32 = 500.0;
const RALLY_SPREAD_M: f32 = 200.0;
/// A wave from a forward hub holds at least one land unit in this many,
/// or this many units if that is fewer.
const WAVE_SHARE: usize = 5;
const FULL_WAVE: usize = 120;
/// Enemies this close to a place contest it.
const CONTEST_M: f32 = 500.0;
/// A hub this close to a wanted place does for it.
const HUB_NEAR_M: f32 = 350.0;
/// Turrets wanted at each forward hub from each tick on, of either kind,
/// and at each of the busiest junctions.
const HUB_TURRETS: [(usize, u32); 3] = [(1, 6_000), (2, 9_000), (4, 15_000)];
const JUNCTION_TURRETS: [(usize, u32); 2] = [(1, 9_000), (2, 18_000)];
/// A junction is worth turrets with this many links; at most this many
/// junctions get them.
const BUSY_LINKS: usize = 4;
const GUARDED_JUNCTIONS: usize = 8;
/// A turret this close to a hub or junction guards it.
const GUARD_M: f32 = 90.0;

/// The most engineers sent to lay track at once, as a share of them all.
const TRACK_CREW: usize = 4;
/// Loops are planned from this tick on, once in this many ticks, for two
/// places at most this far apart whose way by rail is this much longer.
const LOOP_FROM: u32 = 4_800;
const LOOP_TICKS: u32 = 300;
const LOOP_REACH_M: f32 = 900.0;
const LOOP_DETOUR: f32 = 3.0;

/// The railway gun is begun from this tick, mass income and energy income
/// on, with the mass store this full or the army at the unit cap.
const GUN_FROM: u32 = 12_000;
const GUN_INCOME: (f32, f32) = (60.0, 600.0);
const GUN_STORE: f32 = 0.7;
/// Its site stands within this distance of the base.
const GUN_HOME_M: f32 = 1_500.0;
/// The gun stops on the track nearest the objective, but no nearer than
/// this, and gets a new order when that place moves this far.
const GUN_KEEP_M: f32 = 1_200.0;
const GUN_RETARGET_M: f32 = 200.0;
/// A gun further than this from track cannot move, as in the simulation.
const ON_TRACK_M: f32 = 20.0;

/// The network as it will stand once every site and every order is done.
struct Track {
    at: Vec<Vec2>,
    kind: Vec<StructureKind>,
    links: Vec<Vec<usize>>,
    /// Whether track joins it to the hub nearest home.
    linked: Vec<bool>,
}

impl Track {
    fn new(b: &Brain) -> Self {
        let own = b.structures().iter();
        let sites = own
            .map(|s| (s.info.stype, s.info.footprint))
            .chain(b.planned.iter().copied())
            .filter(|(t, _)| is_rail(t.def()));
        let mut nodes: Vec<(Vec2, StructureKind)> =
            sites.map(|(t, fp)| (fp.centre(), t.def().kind)).collect();
        // A site and the job that builds it are one node.
        nodes.sort_by(|a, b| a.0.y.total_cmp(&b.0.y).then(a.0.x.total_cmp(&b.0.x)));
        nodes.dedup_by_key(|n| n.0);
        let (at, kind): (Vec<_>, Vec<_>) = nodes.into_iter().unzip();
        let n = at.len();
        let around = b.obstacles();
        let mut links = vec![Vec::new(); n];
        for i in 0..n {
            for j in i + 1..n {
                if track_fits(b.s.map.terrain(), at[i], at[j]) && around.clear(at[i], at[j]) {
                    links[i].push(j);
                    links[j].push(i);
                }
            }
        }
        // The main network is the one round the hub nearest home: a hub
        // further on that is cut off from it is of no use to the army.
        let home = (0..n)
            .filter(|&k| kind[k] == StructureKind::RailHub)
            .min_by(|&i, &j| {
                let d = |k: usize| (at[k] - b.base).length_squared();
                d(i).total_cmp(&d(j)).then(i.cmp(&j))
            });
        let mut linked: Vec<bool> = (0..n).map(|k| Some(k) == home).collect();
        let mut open: Vec<usize> = (0..n).filter(|&i| linked[i]).collect();
        while let Some(i) = open.pop() {
            for &j in &links[i] {
                if !linked[j] {
                    linked[j] = true;
                    open.push(j);
                }
            }
        }
        Self {
            at,
            kind,
            links,
            linked,
        }
    }

    /// The ends of every link, each once.
    fn spans(&self) -> Vec<(Vec2, Vec2)> {
        let ends = |i: usize| {
            let later = self.links[i].iter().filter(move |&&j| j > i);
            later.map(move |&j| (self.at[i], self.at[j]))
        };
        (0..self.at.len()).flat_map(ends).collect()
    }

    /// Metres of track from node `from` to every node, up to `reach`.
    fn distances(&self, from: usize, reach: f32) -> Vec<f32> {
        let mut d = vec![f32::INFINITY; self.at.len()];
        let mut done = vec![false; self.at.len()];
        d[from] = 0.0;
        while let Some(i) = (0..d.len())
            .filter(|&i| !done[i] && d[i] <= reach)
            .min_by(|&a, &b| d[a].total_cmp(&d[b]).then(a.cmp(&b)))
        {
            done[i] = true;
            for &j in &self.links[i] {
                d[j] = d[j].min(d[i] + (self.at[j] - self.at[i]).length());
            }
        }
        d
    }

    /// Metres to the nearest linked node.
    fn gap(&self, p: Vec2) -> f32 {
        (0..self.at.len())
            .filter(|&k| self.linked[k])
            .map(|k| (self.at[k] - p).length())
            .fold(f32::INFINITY, f32::min)
    }

    /// Whether a railway gun at `p` stands on linked track.
    fn carries(&self, p: Vec2) -> bool {
        (0..self.at.len()).filter(|&i| self.linked[i]).any(|i| {
            let a = self.at[i];
            (a - p).length() < ON_TRACK_M
                || self.links[i].iter().any(|&j| {
                    let along = self.at[j] - a;
                    let t = (p - a).dot(along) / along.length_squared().max(1.0);
                    (a + along * t.clamp(0.0, 1.0) - p).length() < ON_TRACK_M
                })
        })
    }
}

pub(super) fn plan(b: &mut Brain) {
    b.lane = LANE_CELLS;
    b.track = Track::new(b).spans();
    let saving = b.start_upgrades(&UPGRADES);
    b.run_lines(saving);
    b.lay_track();
    b.guard_commander();
    b.crew_guns();
    b.task_engineers(|b, tier, here, reach, id| b.next_rail_build(tier, here, reach, id));
    b.drive_guns();
    b.rally_forward();
    b.strike();
    b.army();
}

fn is_junction(t: S) -> bool {
    t.def().kind == StructureKind::RailJunction
}

impl Brain<'_> {
    /// What track must go round: every structure the player knows of,
    /// built or planned.
    fn obstacles(&self) -> Obstacles {
        let own = (self.structures().iter()).map(|s| (s.info.stype, s.info.footprint));
        let enemy = (self.s.enemy_structures.iter()).map(|s| (s.stype, s.footprint));
        let ghosts = self.s.ghosts.iter().map(|g| (g.stype, g.footprint));
        Obstacles::new(
            own.chain(enemy)
                .chain(ghosts)
                .chain(self.planned.iter().copied()),
        )
    }

    /// Whether no track of the player's runs over a site.
    pub(super) fn off_track(&self, fp: &Footprint) -> bool {
        !(self.track.iter()).any(|&(a, b)| track_crosses(fp, a, b))
    }

    /// Units of a type, riders included.
    fn have(&self, t: U) -> usize {
        let walking = self.s.units.iter().filter(|u| u.info.unit_type == t);
        let riding = self.s.riders.iter().filter(|r| r.unit.unit_type == t);
        walking.count() + riding.count()
    }

    /// Tops up each factory's own queue: engineers and eyes first, from
    /// the factory with the least to lose, then the type of its line.
    fn run_lines(&mut self, saving: bool) {
        let s = self.s;
        let pending = |f: fn(&CommandKind) -> bool| s.pending.iter().any(|c| f(&c.kind));
        let e = s.economy;
        let enemy = &s.enemy_units;
        let flying = (enemy.iter())
            .filter(|u| u.unit_type.def().layer == Layer::Air)
            .count();
        let air_raid = flying >= 6 && 3 * flying >= enemy.len();
        if !pending(|c| matches!(c, CommandKind::SetRally { .. })) {
            for layer in [Layer::Land, Layer::Air] {
                let unrallied: Vec<_> = (self.structures().iter())
                    .filter(|s| s.info.stype.def().kind.builds() == Some(layer))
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
        }
        if pending(|c| matches!(c, CommandKind::QueueUnits { .. })) {
            return;
        }
        let fighters = self.have(U::LATTICE_FIGHTER) + self.have(U::LATTICE_HEAVY_FIGHTER);
        let flak = self.have(U::LATTICE_AA_CARRIER) + self.have(U::LATTICE_HEAVY_AA_CARRIER);
        let guards = self.home_guard().1;
        let guards_short = self.guarding() < guards;
        let army =
            !(self.tick < ARMY_TICK || saving || e.efficiency < 0.7 || e.units + 20 >= UNIT_CAP);
        for layer in [Layer::Land, Layer::Air] {
            let rows: Vec<&OwnStructureInfo> = (self.structures().iter())
                .filter(|s| s.info.stype.def().kind.builds() == Some(layer))
                .filter(|s| complete(s))
                .collect();
            let queue = |s: &OwnStructureInfo| {
                let g = s.factory.group;
                self.s.groups.iter().find(|x| x.id == g).map(|x| &x.queue)
            };
            let coming = |t: U| {
                let queued: usize = (rows.iter())
                    .filter_map(|s| queue(s))
                    .map(|q| q.iter().filter(|&&x| x == t).count())
                    .sum();
                let making = rows.iter().filter(|s| s.factory.current == Some(t));
                queued + making.count()
            };
            // The factory whose run is shortest, of tier `tier` or more.
            let built = |s: &OwnStructureInfo| {
                let line = self.s.lines.iter().find(|l| l.0 == s.info.handle);
                line.map_or(0, |l| l.1.built)
            };
            let spare = |tier: u8| {
                (0..rows.len())
                    .filter(|&k| rows[k].info.stype.def().tier >= tier)
                    .filter(|&k| rows[k].upgrade.is_none())
                    .min_by_key(|&k| (rows[k].info.stype.def().tier, built(rows[k]), k))
            };
            let mut extra: Vec<(usize, U, u32)> = Vec::new();
            if layer == Layer::Land {
                for &(t, base, per_min, most) in &ENGINEERS {
                    let want = (base + per_min * self.tick / 600).min(most) as usize;
                    let on_way = coming(t);
                    let short = want.saturating_sub(self.have(t) + on_way);
                    let n = short.min(2usize.saturating_sub(on_way));
                    if n > 0
                        && let Some(k) = spare(t.def().tier)
                    {
                        extra.push((k, t, n as u32));
                    }
                }
            }
            let (eyes, most) = match layer {
                Layer::Land => (U::LATTICE_OUTRIDER, MAX_OUTRIDERS),
                Layer::Air => (U::LATTICE_SPOTTER, MAX_SPOTTERS),
            };
            if army
                && coming(eyes) == 0
                && self.have(eyes) < most
                && let Some(k) = spare(1)
            {
                extra.push((k, eyes, 1));
            }
            let mut orders = Vec::new();
            for (k, s) in rows.iter().enumerate() {
                let own = extra.iter().filter(|x| x.0 == k);
                orders.extend(own.map(|x| (s.info.handle, x.1, x.2)));
                let queued = queue(s).map_or(0, |q| q.len());
                if !army || s.upgrade.is_some() || queued >= QUEUE {
                    continue;
                }
                let tier = usize::from(s.info.stype.def().tier.clamp(1, 3)) - 1;
                let t = match layer {
                    Layer::Land
                        if (air_raid || guards_short && tier == 2)
                            && k % AA_EVERY == AA_EVERY - 1 =>
                    {
                        ANTI_AIR[tier]
                    }
                    Layer::Land => LAND_LINES[tier][k % LAND_LINES[tier].len()],
                    Layer::Air => AIR_LINES[tier][k % AIR_LINES[tier].len()],
                };
                let enough = |have: usize, most: (usize, usize)| have >= most.0 + most.1 * flying;
                let t = match layer {
                    _ if tier == 0 && e.units >= T1_UNITS => continue,
                    Layer::Air if enough(fighters, FIGHTERS) && tier > 0 => U::LATTICE_LEVEL_BOMBER,
                    Layer::Air if enough(fighters, FIGHTERS) => continue,
                    Layer::Land
                        if ANTI_AIR.contains(&t) && enough(flak, (FLAK.0 + guards, FLAK.1)) =>
                    {
                        LAND_LINES[tier][0]
                    }
                    _ => t,
                };
                let n = if e.efficiency < 0.95 && queued > 0 {
                    0
                } else {
                    QUEUE - queued
                };
                if n > 0 {
                    orders.push((s.info.handle, t, n as u32));
                }
            }
            for (factory, unit_type, count) in orders {
                self.push(CommandKind::QueueUnits {
                    factories: vec![factory],
                    unit_type,
                    count,
                });
            }
        }
    }

    /// The nearest engineer to a point with nothing to do.
    fn idle_engineer(&self, at: Vec2) -> Option<&OwnUnitInfo> {
        self.free_units()
            .filter(|u| {
                let t = u.info.unit_type;
                t.def().is_engineer() && !t.is_commander() && u.jobs.is_empty()
            })
            .min_by(|a, b| {
                let d = |u: &OwnUnitInfo| (u.info.pos.xy() - at).length_squared();
                d(a).total_cmp(&d(b)).then(a.info.id.cmp(&b.info.id))
            })
    }

    /// Sends an engineer to lay the track that is missing: first to join
    /// a stranded railway gun or a cut-off extractor or hub to the network
    /// again, then to close a loop.
    fn lay_track(&mut self) {
        let engineers = (self.s.units.iter())
            .filter(|u| u.info.unit_type.def().is_engineer())
            .count();
        let laying = (self.s.units.iter())
            .filter(
                |u| matches!(u.jobs.first(), Some(Job::Build { stype, .. }) if is_junction(*stype)),
            )
            .count();
        let coming = (self.s.pending.iter()).any(|c| {
            matches!(c.kind, CommandKind::Build { structure_type, .. } if is_junction(structure_type))
        });
        if coming || laying * TRACK_CREW >= engineers {
            return;
        }
        let net = Track::new(self);
        let n = net.at.len();
        let main: Vec<Vec2> = (0..n)
            .filter(|&k| net.linked[k])
            .map(|k| net.at[k])
            .collect();
        // Start with another one each time, so that one that cannot be
        // reached does not hold up the rest.
        let turn = (self.tick / crate::THINK_PERIOD) as usize;
        let stranded: Vec<Vec2> = (self.s.units.iter())
            .filter(|u| u.info.unit_type.def().rail_bound)
            .map(|u| u.info.pos.xy())
            .filter(|&p| !net.carries(p) && !self.contested(p))
            .collect();
        if !stranded.is_empty()
            && turn.is_multiple_of(2)
            && let Some(at) = self.junction_under(stranded[turn / 2 % stranded.len()])
        {
            self.join(at, &main, true);
            return;
        }
        let cut: Vec<usize> = (0..n)
            .filter(|&k| !net.linked[k] && net.kind[k] != StructureKind::RailJunction)
            .filter(|&k| !self.contested(net.at[k]))
            .collect();
        if !cut.is_empty() {
            let from = net.at[cut[turn % cut.len()]];
            self.join(from, &main, false);
            return;
        }
        let period = LOOP_TICKS / crate::THINK_PERIOD;
        if self.tick < LOOP_FROM || !(turn as u32 + u32::from(self.me)).is_multiple_of(period) {
            return;
        }
        if let Some((a, b)) = self.loop_to_close(&net, turn / period as usize) {
            self.join(a, &[b], false);
        }
    }

    /// Where a junction can stand so that the gun at `p` is on its track.
    fn junction_under(&self, p: Vec2) -> Option<Vec2> {
        const STEP: f32 = 10.0;
        let mut spots: Vec<Vec2> = (0..9)
            .map(|k| p + Vec2::new((k % 3) as f32 - 1.0, (k / 3) as f32 - 1.0) * STEP)
            .filter_map(|at| self.s.map.site(S::LATTICE_JUNCTION, at))
            .filter(|fp| self.clear(fp))
            .map(|fp| fp.centre())
            .filter(|&at| (at - p).length() < ON_TRACK_M - 2.0)
            .collect();
        spots.sort_by(|a, b| (*a - p).length().total_cmp(&(*b - p).length()));
        spots.first().copied()
    }

    /// Orders the junctions between a point and the nearest of `targets`,
    /// and one at the point itself if there is to be a `new` one.
    fn join(&mut self, from: Vec2, targets: &[Vec2], new: bool) {
        let map = &self.s.map;
        let site = |p: Vec2| map.site(S::LATTICE_JUNCTION, p).filter(|fp| self.clear(fp));
        let Some(route) = plan_track(
            map.terrain(),
            &self.obstacles(),
            |p| site(p).is_some(),
            from,
            targets,
        ) else {
            return;
        };
        let Some(engineer) = self
            .idle_engineer(from)
            .map(|u| (u.info.handle, u.info.pos.xy()))
        else {
            return;
        };
        let mut route: Vec<(Vec2, Footprint)> = (new.then_some(from).into_iter())
            .chain(route)
            .filter_map(|p| Some((p, site(p)?)))
            .collect();
        if let (Some(a), Some(b)) = (route.first(), route.last())
            && (b.0 - engineer.1).length() < (a.0 - engineer.1).length()
        {
            route.reverse();
        }
        for (k, (pos, fp)) in route.into_iter().enumerate() {
            self.plan(S::LATTICE_JUNCTION, fp);
            self.push(CommandKind::Build {
                units: vec![engineer.0],
                structure_type: S::LATTICE_JUNCTION,
                pos,
                queue: k > 0,
            });
        }
        self.mark_busy(&[engineer.0]);
    }

    /// Two places near each other but far apart by rail, so that one cut
    /// would part them: extractors or hubs, looked at from another one
    /// each time.
    fn loop_to_close(&self, net: &Track, turn: usize) -> Option<(Vec2, Vec2)> {
        let ends: Vec<usize> = (0..net.at.len())
            .filter(|&k| net.linked[k] && net.kind[k] != StructureKind::RailJunction)
            .collect();
        let from = *ends.get(turn % ends.len().max(1))?;
        let a = net.at[from];
        let by_rail = net.distances(from, LOOP_DETOUR * LOOP_REACH_M);
        ends.iter()
            .filter(|&&k| k != from)
            .map(|&k| ((net.at[k] - a).length(), k))
            .filter(|&(d, k)| d <= LOOP_REACH_M && by_rail[k] > LOOP_DETOUR * d.max(300.0))
            .filter(|&(_, k)| !self.threatened(net.at[k]))
            .min_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)))
            .map(|(_, k)| (a, net.at[k]))
    }

    /// Whether the enemy contests the ground at a point: one of its turrets
    /// stands near, or armed land units over half as many as our own there.
    /// Passing aircraft do not stop the chain of hubs, and nor do a few
    /// raiders where our own army stands.
    fn contested(&self, p: Vec2) -> bool {
        self.held_by_enemy(p, 2)
    }

    /// Whether the enemy has a turret near a point, or its armed land
    /// units near it, counted `weight` times each, outnumber our own.
    fn held_by_enemy(&self, p: Vec2, weight: usize) -> bool {
        let near = |at: Vec2| (at - p).length() < CONTEST_M;
        let armed = |t: U| t.def().layer == Layer::Land && !t.def().weapons.is_empty();
        let foes = (self.s.enemy_units.iter())
            .filter(|u| armed(u.unit_type) && near(u.pos.xy()))
            .count();
        let own = (self.s.units.iter())
            .filter(|u| armed(u.info.unit_type) && near(u.info.pos.xy()))
            .count();
        weight * foes > own
            || (self.s.enemy_structures.iter())
                .any(|s| !s.stype.def().weapons.is_empty() && near(s.footprint.centre()))
    }

    /// Moves the rally point to the furthest hub on the way to the enemy
    /// that track joins to home and our own side holds. New units ride
    /// there, and a wave sets out from there together, instead of
    /// stringing out on a march from home. If the hub falls, the rally
    /// point falls back to the one before.
    fn rally_forward(&mut self) {
        let rail = &self.s.rail;
        let near_home = |k: &usize| (rail.nodes[*k].pos - self.base).length_squared();
        let hubs = || (0..rail.nodes.len()).filter(|&k| rail.nodes[k].hub);
        let Some(home) = hubs().min_by(|a, b| near_home(a).total_cmp(&near_home(b))) else {
            return;
        };
        let mut links = vec![Vec::new(); rail.nodes.len()];
        for &(a, b) in &rail.links {
            links[a as usize].push(b as usize);
            links[b as usize].push(a as usize);
        }
        let mut joined = vec![false; rail.nodes.len()];
        joined[home] = true;
        let mut open = vec![home];
        while let Some(i) = open.pop() {
            for &j in &links[i] {
                if !joined[j] {
                    joined[j] = true;
                    open.push(j);
                }
            }
        }
        let along = |p: Vec2| (p - self.base).dot(self.forward);
        let front = hubs()
            .filter(|&k| joined[k])
            .map(|k| rail.nodes[k].pos)
            .filter(|&p| along(p) > along(self.rally) + HUB_NEAR_M)
            .filter(|&p| (p - self.enemy_base).length() >= RALLY_STOP_M)
            .filter(|&p| !self.held_by_enemy(p, 1))
            .max_by(|&a, &b| along(a).total_cmp(&along(b)));
        let Some(front) = front else {
            return;
        };
        let home = std::mem::replace(&mut self.rally, front);
        // Those that wait, or are on their way to wait, further back come
        // too, one order for each crowd.
        let mut back: Vec<Vec2> = vec![home];
        back.extend(hubs().filter(|&k| joined[k]).map(|k| rail.nodes[k].pos));
        back.retain(|&p| along(p) + HUB_NEAR_M < along(front));
        let mut army = 0;
        let mut late = vec![Vec::new(); back.len()];
        for u in &self.s.units {
            if role(u.info.unit_type) != Role::Land {
                continue;
            }
            army += 1;
            let to = match u.move_target {
                None => u.info.pos.xy(),
                Some(t) if u.order == OrderInfo::Move => t,
                Some(_) => continue,
            };
            let crowd = back.iter().position(|&p| (p - to).length() < CROWD_M);
            if !u.engaged
                && !self.is_busy(u.info.handle)
                && let Some(k) = crowd
            {
                late[k].push(u.info.handle);
            }
        }
        self.wave = self.wave.max((army / WAVE_SHARE).min(FULL_WAVE));
        for (k, units) in late.into_iter().enumerate() {
            if !units.is_empty() {
                self.mark_busy(&units);
                let spread = self.disc(k as u64, stream::RALLY) * RALLY_SPREAD_M;
                self.push(CommandKind::Move {
                    units,
                    target: self.clamp(front + spread),
                });
            }
        }
    }

    /// The centres of the player's hubs, built or planned.
    fn hubs(&self) -> Vec<Vec2> {
        (self.structures().iter())
            .map(|s| (s.info.stype, s.info.footprint))
            .chain(self.planned.iter().copied())
            .filter(|(t, _)| *t == S::LATTICE_HUB)
            .map(|(_, fp)| fp.centre())
            .collect()
    }

    /// The first flank that is due a hub and has none. Flank hubs let the
    /// army board and leave the railway near the outer extractors, and the
    /// turrets that guard every hub then cover them.
    fn flank_hub(&self) -> Option<(S, Vec2, Footprint)> {
        if self.tick < FLANK_FROM {
            return None;
        }
        let way = self.enemy_base - self.base;
        let side = Vec2::new(-self.forward.y, self.forward.x);
        let hubs = self.hubs();
        FLANK_HUBS.into_iter().find_map(|(along, off)| {
            let at = self.clamp(self.base + way * along + side * off);
            let from = |p: Vec2| (p - at).length();
            let track = (self.s.rail.nodes.iter())
                .filter(|n| n.linked)
                .map(|n| n.pos)
                .min_by(|a, b| from(*a).total_cmp(&from(*b)))?;
            let at = if from(track) < FLANK_TRACK_M {
                track
            } else {
                at
            };
            let taken = hubs.iter().any(|&h| (h - at).length() < FLANK_APART_M);
            if taken || self.contested(at) {
                return None;
            }
            (self.beside(S::LATTICE_HUB, at, 80.0, 200.0, 0))
                .filter(|b| self.s.map.joined(b.1, self.base, 2))
        })
    }

    /// The first place on the way to the enemy that is due a hub and has
    /// none.
    fn hub_site(&self) -> Option<(S, Vec2, Footprint)> {
        let due = self.tick.checked_sub(HUB_FROM)? / HUB_TICKS;
        let hubs = self.hubs();
        let first = (self.rally - self.base).length();
        for k in 0..=due {
            let far = first + k as f32 * HUB_STEP_M;
            let at = self.base + self.forward * far;
            if (at - self.enemy_base).length() < HUB_STOP_M || self.contested(at) {
                return None;
            }
            if hubs.iter().any(|&h| (h - at).length() < HUB_NEAR_M) {
                continue;
            }
            // Beside the straight line, in reach of the base by land.
            let side = Vec2::new(-self.forward.y, self.forward.x);
            for (i, j) in [
                (0, 1),
                (0, -1),
                (1, 0),
                (-1, 0),
                (0, 3),
                (0, -3),
                (2, 2),
                (-2, 2),
                (2, -2),
                (-2, -2),
            ] {
                let pos = at + self.forward * (i as f32 * 80.0) + side * (j as f32 * 80.0);
                if let Some(fp) = self.s.map.site(S::LATTICE_HUB, pos)
                    && self.clear(&fp)
                    && self.off_track(&fp)
                    && self.s.map.joined(pos, self.base, 2)
                {
                    return Some((S::LATTICE_HUB, pos, fp));
                }
            }
        }
        None
    }

    /// A free spot for a structure round a point, `gap` metres from it or
    /// a little further, with `lane` navigation cells kept free round it.
    fn beside(
        &self,
        t: S,
        at: Vec2,
        gap: f32,
        reach: f32,
        lane: u32,
    ) -> Option<(S, Vec2, Footprint)> {
        const BEARINGS: usize = 12;
        let toward = libm::atan2f(self.forward.y, self.forward.x);
        [gap, gap + 15.0, gap + 30.0].into_iter().find_map(|r| {
            // First on the enemy's side, then round both ways.
            (0..BEARINGS).find_map(|k| {
                let turn = k.div_ceil(2) as f32 * if k % 2 == 0 { 1.0 } else { -1.0 };
                let angle = toward + turn * std::f32::consts::TAU / BEARINGS as f32;
                let pos = at + Vec2::new(libm::cosf(angle), libm::sinf(angle)) * r;
                let fp = self.s.map.site(t, pos)?;
                let near = (fp.centre() - at).length() <= reach;
                (near && self.roomy(&fp, lane) && self.off_track(&fp)).then_some((t, pos, fp))
            })
        })
    }

    /// The posts and the carriers wanted round the commander.
    fn home_guard(&self) -> (usize, usize) {
        let s = self.s;
        let army: f32 = (s.units.iter())
            .filter(|u| !u.info.unit_type.is_commander() && !u.info.unit_type.def().is_engineer())
            .map(|u| u.info.unit_type.def().mass)
            .sum();
        let strikers: f32 = (s.enemy_units.iter())
            .map(|u| u.unit_type.def())
            .filter(|d| d.layer == Layer::Air && d.tier >= 2)
            .filter(|d| d.weapons.iter().any(|w| w.targets.hits(Layer::Land)))
            .map(|d| d.mass)
            .sum();
        let want = strikers
            .max(scheduled(&HOME_GUARD, self.tick) as f32)
            .min(HOME_GUARD_SHARE * army);
        let post = S::LATTICE_ANTI_AIR_T2.def().mass;
        let carrier = U::LATTICE_HEAVY_AA_CARRIER.def().mass;
        let posts = (POST_SHARE * want / post) as usize;
        let carriers = ((1.0 - POST_SHARE) * want / carrier) as usize;
        (
            posts.clamp(HOME_POSTS.0, HOME_POSTS.1),
            carriers.min(HOME_CARRIERS),
        )
    }

    /// Where the commander waits out the later part of the match.
    fn commander_post(&self) -> Vec2 {
        self.clamp(self.base - self.forward * COMMANDER_POST_M)
    }

    fn commander(&self) -> Option<&OwnUnitInfo> {
        (self.s.units.iter()).find(|u| u.info.unit_type.is_commander())
    }

    /// How many carriers guard the commander.
    fn guarding(&self) -> usize {
        let Some(c) = self.commander() else { return 0 };
        let order = OrderInfo::Guard(Target::Unit(c.info.handle));
        (self.s.units.iter())
            .filter(|u| u.info.unit_type == U::LATTICE_HEAVY_AA_CARRIER && u.order == order)
            .count()
    }

    /// Keeps heavy anti-air carriers round the commander. Those that guard
    /// it stay, and never join a wave.
    fn guard_commander(&mut self) {
        let Some(c) = self.commander() else { return };
        let (at, commander) = (c.info.pos.xy(), c.info.handle);
        let target = Target::Unit(commander);
        if self.tick >= COMMANDER_HOME && !self.is_busy(commander) {
            let post = self.commander_post();
            let home = (at - post).length() < COMMANDER_HOME_M;
            let walking = c.order == OrderInfo::Move && c.move_target.is_some();
            let retry = !home && !walking && self.window(COMMANDER_RETRY);
            if !c.jobs.is_empty() || retry {
                self.push(CommandKind::Move {
                    units: vec![commander],
                    target: post,
                });
            }
            self.mark_busy(&[commander]);
        }
        let guards = |u: &OwnUnitInfo| u.order == OrderInfo::Guard(target);
        let (mut on, mut off): (Vec<_>, Vec<_>) = self
            .free_units()
            .filter(|u| u.info.unit_type == U::LATTICE_HEAVY_AA_CARRIER)
            .partition(|u| guards(u));
        let short = self.home_guard().1.saturating_sub(self.guarding());
        off.retain(|u| !u.engaged);
        off.sort_by(|a, b| {
            let d = |u: &OwnUnitInfo| (u.info.pos.xy() - at).length_squared();
            d(a).total_cmp(&d(b)).then(a.info.id.cmp(&b.info.id))
        });
        off.truncate(short);
        let new: Vec<_> = off.iter().map(|u| u.info.handle).collect();
        on.append(&mut off);
        let all: Vec<_> = on.iter().map(|u| u.info.handle).collect();
        self.mark_busy(&all);
        if !new.is_empty() {
            self.push(CommandKind::Guard { units: new, target });
        }
    }

    /// The next anti-air post round the commander.
    fn home_flak(&self) -> Option<(S, Vec2, Footprint)> {
        let t = S::LATTICE_ANTI_AIR_T2;
        if self.tick < HOME_GUARD[0].1 {
            return None;
        }
        let at = self.commander_post();
        let have = (self.structures().iter())
            .map(|s| (s.info.stype, s.info.footprint))
            .chain(self.planned.iter().copied())
            .filter(|(x, fp)| *x == t && (fp.centre() - at).length() < COVER_M)
            .count();
        if have >= self.home_guard().0 {
            return None;
        }
        [60.0, 110.0, 160.0, 210.0, 260.0]
            .into_iter()
            .find_map(|gap| self.beside(t, at, gap, COVER_M, LANE_CELLS))
    }

    /// The next turret for the network: at the forward hubs, then at the
    /// junctions where most track meets.
    fn guard_site(&self, tier: u8) -> Option<(S, Vec2, Footprint)> {
        let turrets: Vec<(Vec2, bool)> = (self.structures().iter())
            .map(|s| (s.info.stype, s.info.footprint))
            .chain(self.planned.iter().copied())
            .filter(|(t, _)| t.def().kind == StructureKind::Turret)
            .map(|(t, fp)| (fp.centre(), t.def().weapons[0].targets.hits(Layer::Land)))
            .collect();
        let want = |at: Vec2, n: usize| {
            let near = |land: bool| {
                (turrets.iter())
                    .filter(|t| t.1 == land && (t.0 - at).length() < GUARD_M)
                    .count()
            };
            let (guns, flak) = (near(true), near(false));
            if guns + flak >= n || self.threatened(at) {
                return None;
            }
            // Every fourth turret of a place is anti-air.
            let t = match (4 * flak < guns, tier >= 2) {
                (true, true) => S::LATTICE_ANTI_AIR_T2,
                (true, false) => S::LATTICE_ANTI_AIR_T1,
                (false, true) => S::LATTICE_POINT_DEFENCE_T2,
                (false, false) => S::LATTICE_POINT_DEFENCE_T1,
            };
            // Units set down at a hub must be able to walk away from it, so
            // it goes without a turret that has no room.
            self.beside(t, at, 40.0, GUARD_M - 5.0, LANE_CELLS)
        };
        let rail = &self.s.rail;
        let at_hubs = scheduled(&HUB_TURRETS, self.tick);
        let hubs = rail.nodes.iter().filter(|n| n.hub && n.linked);
        for h in hubs.filter(|n| (n.pos - self.base).length() > 400.0) {
            if let Some(b) = want(h.pos, at_hubs) {
                return Some(b);
            }
        }
        let at_junctions = scheduled(&JUNCTION_TURRETS, self.tick);
        let mut links = vec![0; rail.nodes.len()];
        for &(a, b) in &rail.links {
            links[a as usize] += 1;
            links[b as usize] += 1;
        }
        let mut busy: Vec<usize> = (0..rail.nodes.len())
            .filter(|&k| links[k] >= BUSY_LINKS && !rail.nodes[k].hub && rail.nodes[k].linked)
            .filter(|&k| (rail.nodes[k].pos - self.base).length() > 800.0)
            .collect();
        busy.sort_by_key(|&k| (std::cmp::Reverse(links[k]), k));
        busy.truncate(GUARDED_JUNCTIONS);
        busy.into_iter()
            .find_map(|k| want(rail.nodes[k].pos, at_junctions))
    }

    /// The deposit that is worth an extractor most: near the engineer, and
    /// nearer still to the network.
    fn deposit(&self, here: Vec2, reach: f32, entity: u64) -> Option<(S, Vec2, Footprint)> {
        let t = S::LATTICE_MASS_EXTRACTOR_T1;
        let map = &self.s.map;
        let net = Track::new(self);
        let mut options: Vec<(f32, Vec2, Footprint)> = (map.info.deposits.iter())
            .filter(|&&d| (d - self.base).length() <= reach && !self.threatened(d))
            .filter_map(|&d| {
                let fp = map.site(t, d)?;
                let cost = (d - here).length() + TRACK_COST * net.gap(d);
                (self.clear(&fp) && map.joined(d, self.base, 1)).then_some((cost, d, fp))
            })
            .collect();
        options.sort_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then(a.1.y.total_cmp(&b.1.y))
                .then(a.1.x.total_cmp(&b.1.x))
        });
        let few = options.len().min(3) as u64;
        let k = self.rand(entity, stream::EXTRACTOR).checked_rem(few)?;
        let (_, d, fp) = options[k as usize];
        Some((t, d, fp))
    }

    /// The most urgent structure for an engineer of `tier` at `here`, as
    /// [`Brain::next_build`] is for Bastion.
    fn next_rail_build(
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
            return try_build(S::LATTICE_LAND_FACTORY_T1);
        }
        let (mass, energy, upkeep) = self.projected_income();
        let generator = if tier >= 3 && mass >= 30.0 {
            S::LATTICE_ENERGY_GENERATOR_T3
        } else if tier >= 2 && mass >= 10.0 {
            S::LATTICE_ENERGY_GENERATOR_T2
        } else {
            S::LATTICE_ENERGY_GENERATOR_T1
        };
        let want = ENERGY_AHEAD * ENERGY_PER_MASS * mass + upkeep + ENERGY_MARGIN;
        let need = ENERGY_PER_MASS * e.mass_income + upkeep;
        let empty = e.energy < 0.2 * e.energy_capacity;
        if energy < want
            && empty
            && let Some(b) = try_build(generator)
        {
            return Some(b);
        }
        // With no hub no extractor pays.
        if self.count(S::LATTICE_HUB) == 0
            && let Some(b) = try_build(S::LATTICE_HUB)
        {
            return Some(b);
        }
        if e.mass >= 0.85 * e.mass_capacity
            && e.mass_income >= 10.0
            && self.count(S::LATTICE_MASS_STORAGE) < 4
            && let Some(b) = try_build(S::LATTICE_MASS_STORAGE)
        {
            return Some(b);
        }
        if tier >= 2
            && tick >= COMMANDER_HOME
            && let Some(b) = self.home_flak()
        {
            return Some(b);
        }
        let expansion = if self.against_brood() {
            &EXPANSION_AGAINST_BROOD
        } else {
            &EXPANSION
        };
        let reach = scheduled(expansion, tick).min(max_reach);
        if let Some(b) = self.deposit(here, reach, entity) {
            return Some(b);
        }
        let short = e.energy_demand > e.energy_income && e.energy < 0.9 * e.energy_capacity;
        if ((short && energy < want) || energy < need)
            && let Some(b) = try_build(generator)
        {
            return Some(b);
        }
        let field = max_reach.is_infinite();
        if field && let Some(b) = self.hub_site().or_else(|| self.flank_hub()) {
            return Some(b);
        }
        if (e.mass >= GUN_STORE * e.mass_capacity || self.at_cap())
            && let Some(b) = self.gun_site(tier)
        {
            return Some(b);
        }
        let rich =
            e.mass_income >= 40.0 && e.mass >= 0.8 * e.mass_capacity && lands < MAX_LAND_FACTORIES;
        if ((lands < scheduled(&LAND_FACTORIES, tick) && mass >= MASS_PER_FACTORY * lands as f32)
            || rich)
            && let Some(b) = try_build(S::LATTICE_LAND_FACTORY_T1)
        {
            return Some(b);
        }
        if self.count_kind(StructureKind::AirFactory) < scheduled(&AIR_FACTORIES, tick)
            && let Some(b) = try_build(S::LATTICE_AIR_FACTORY_T1)
        {
            return Some(b);
        }
        if e.energy >= 0.85 * e.energy_capacity
            && e.energy_income >= 300.0
            && self.count(S::LATTICE_ENERGY_STORAGE) < 2
            && let Some(b) = try_build(S::LATTICE_ENERGY_STORAGE)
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
        if tier >= 2
            && let Some(b) = self.home_flak()
        {
            return Some(b);
        }
        if field && let Some(b) = self.guard_site(tier) {
            return Some(b);
        }
        if e.mass >= 0.6 * e.mass_capacity
            && e.energy < 0.9 * e.energy_capacity
            && energy < 1.3 * ENERGY_PER_MASS * mass + upkeep
        {
            return try_build(generator);
        }
        None
    }

    /// Where to build a railway gun: beside linked track near home, on the
    /// enemy's side. One site at a time.
    fn gun_site(&self, tier: u8) -> Option<(S, Vec2, Footprint)> {
        let t = S::LATTICE_RAILWAY_GUN_SITE;
        let e = &self.s.economy;
        if tier < t.def().tier
            || self.tick < GUN_FROM
            || e.mass_income < GUN_INCOME.0
            || e.energy_income < GUN_INCOME.1
            || self.count_kind(StructureKind::Assembly) > 0
        {
            return None;
        }
        let front = self.base + self.forward * 700.0;
        let mut nodes: Vec<Vec2> = (self.s.rail.nodes.iter())
            .filter(|n| n.linked && (n.pos - self.base).length() < GUN_HOME_M)
            .map(|n| n.pos)
            .collect();
        nodes.sort_by(|a, b| {
            let d = |p: &Vec2| (*p - front).length_squared();
            d(a).total_cmp(&d(b)).then(a.y.total_cmp(&b.y))
        });
        let gap = t.def().size_m() / 2.0 + 15.0;
        nodes
            .into_iter()
            .find_map(|at| self.beside(t, at, gap, SITE_TRACK_M - 5.0, 0))
    }

    /// With mass to spare, every T3 engineer drops its other work to build
    /// the next railway gun, and stays on it until the stores run low.
    fn crew_guns(&mut self) {
        let e = self.s.economy;
        let spare = e.mass >= GUN_STORE * e.mass_capacity;
        let low = |have: f32, cap: f32| have < ASSEMBLY_REST * cap;
        if low(e.mass, e.mass_capacity) || low(e.energy, e.energy_capacity) {
            return;
        }
        let site = (self.structures().iter())
            .find(|s| s.info.stype.def().assembles.is_some() && !complete(s))
            .map(|s| s.info.handle);
        let hands: Vec<_> = self
            .free_units()
            .filter(|u| {
                let def = u.info.unit_type.def();
                def.is_engineer() && def.tier >= 3
            })
            .map(|u| {
                (
                    u.info.handle,
                    u.info.pos.xy(),
                    u.active,
                    u.jobs.first().copied(),
                )
            })
            .collect();
        let Some(site) = site else {
            let near = (hands.iter()).min_by(|a, b| {
                let d = |p: Vec2| (p - self.base).length_squared();
                d(a.1).total_cmp(&d(b.1)).then(a.0.cmp(&b.0))
            });
            if spare
                && let Some(&(unit, ..)) = near
                && let Some((structure_type, pos, fp)) = self.gun_site(3)
            {
                self.plan(structure_type, fp);
                self.push(CommandKind::Build {
                    units: vec![unit],
                    structure_type,
                    pos,
                    queue: false,
                });
                self.mark_busy(&[unit]);
            }
            return;
        };
        let target = Target::Structure(site);
        for (unit, _, active, job) in hands {
            let there = matches!(active, Active::Build(h) if h == site)
                || matches!(job, Some(Job::Repair(t)) if t == target);
            if !there && spare {
                self.push(CommandKind::Repair {
                    units: vec![unit],
                    target,
                    queue: false,
                });
            }
            if there || spare {
                self.mark_busy(&[unit]);
            }
        }
    }

    /// Railway guns follow the track to its nearest point to the
    /// objective, and fire on what they meet.
    fn drive_guns(&mut self) {
        let guns: Vec<_> = self
            .free_units()
            .filter(|u| u.info.unit_type.def().rail_bound)
            .map(|u| (u.info.handle, u.info.pos.xy(), u.move_target))
            .collect();
        if guns.is_empty() {
            return;
        }
        let objective = self.objective();
        let far = |p: Vec2| (p - objective).length();
        let goal = (self.s.rail.nodes.iter())
            .filter(|n| n.linked && far(n.pos) >= GUN_KEEP_M)
            .min_by(|a, b| far(a.pos).total_cmp(&far(b.pos)));
        let Some(goal) = goal.map(|n| n.pos) else {
            return;
        };
        for (unit, here, target) in guns {
            if (target.unwrap_or(here) - goal).length() > GUN_RETARGET_M {
                self.push(CommandKind::AttackMove {
                    units: vec![unit],
                    target: goal,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use sim::{Command, Faction, Heightmap, MapInfo, Sim};

    use super::*;
    use crate::snapshot::{MapData, Snapshot};

    const HOME: Vec2 = Vec2::new(1_000.0, 1_000.0);
    const ENEMY: Vec2 = Vec2::new(9_000.0, 1_000.0);
    /// A hub on the way to the enemy.
    const FRONT: Vec2 = Vec2::new(4_000.0, 1_000.0);

    fn unit(unit_type: U, pos: Vec2) -> CommandKind {
        CommandKind::DebugSpawn { pos, unit_type }
    }

    fn structure(structure_type: S, pos: Vec2) -> CommandKind {
        CommandKind::DebugStructure {
            structure_type,
            pos,
        }
    }

    /// Track from the free hub at home to the front, with a gap from
    /// 2,000 to 3,000 m if it is cut.
    fn track(cut: bool) -> Vec<(u8, CommandKind)> {
        (0..=17)
            .map(|k| 1_120.0 + 160.0 * k as f32)
            .filter(|&x| !cut || !(2_000.0..3_000.0).contains(&x))
            .map(|x| structure(S::LATTICE_JUNCTION, Vec2::new(x, 1_000.0)))
            .chain([structure(S::LATTICE_HUB, FRONT)])
            .map(|k| (0, k))
            .collect()
    }

    /// Player 0's view of a flat map with both commanders and `extra`.
    fn view(extra: Vec<(u8, CommandKind)>) -> Snapshot {
        view_between(HOME, ENEMY, extra)
    }

    fn view_between(home: Vec2, enemy: Vec2, extra: Vec<(u8, CommandKind)>) -> Snapshot {
        let info = MapInfo {
            starts: vec![home, enemy],
            deposits: Vec::new(),
        };
        let map = Arc::new(Heightmap::flat(1_001, 1_001));
        let mut sim = Sim::with_map(1, map, Arc::new(info));
        sim.set_faction(0, Faction::Lattice);
        let commanders = [
            (0, unit(U::COMMANDER, home)),
            (1, unit(U::COMMANDER, enemy)),
        ];
        for (seq, (player, kind)) in commanders.into_iter().chain(extra).enumerate() {
            sim.insert_command(Command {
                tick: 0,
                player,
                seq: seq as u32,
                kind,
            })
            .unwrap();
        }
        for _ in 0..6 {
            sim.tick();
        }
        let view = sim.view_for(0);
        Snapshot::capture(&view, Arc::new(MapData::from_view(&view)))
    }

    fn rally(s: &Snapshot) -> Vec2 {
        let mut b = Brain::new(s).unwrap();
        b.rally_forward();
        b.rally
    }

    fn near(a: Vec2, b: Vec2) -> bool {
        (a - b).length() < 50.0
    }

    /// The army gathers at the furthest hub joined to home, and falls back
    /// when the track is cut or the enemy holds the ground there.
    #[test]
    fn the_army_gathers_at_the_front_hub() {
        let s = view(track(false));
        assert!(near(rally(&s), FRONT), "{:?}", rally(&s));
        let home = Brain::new(&s).unwrap().rally;
        assert!(near(rally(&view(track(true))), home));

        let mut lost = track(false);
        let spot = |k: usize| FRONT + Vec2::new(100.0, 20.0 * k as f32);
        lost.extend((0..4).map(|k| (1, unit(U::LIGHT_TANK, spot(k)))));
        // Something to see them with.
        lost.push((0, unit(U::LATTICE_OUTRIDER, FRONT - Vec2::new(60.0, 60.0))));
        let s = view(lost);
        assert_eq!(s.enemy_units.len(), 4);
        assert!(near(rally(&s), home));
    }

    /// The flanks get hubs one after the other, beside our own track if
    /// it is near, and none too early or on ground the enemy holds.
    #[test]
    fn hubs_stand_on_both_flanks() {
        let place = |s: &Snapshot| Brain::new(s).unwrap().flank_hub().map(|b| b.1);
        let mut s = view(track(false));
        assert!(place(&s).is_none());
        s.tick = FLANK_FROM;
        // The map ends short of the place on one side, which moves the hub
        // to its edge or to the track there.
        let mut found = Vec::new();
        let mut extra = track(false);
        while let Some(at) = place(&s) {
            let free = |&h: &Vec2| (at - h).length() > FLANK_APART_M - 200.0;
            assert!(found.iter().all(free), "{at:?} beside {found:?}");
            found.push(at);
            extra.push((0, structure(S::LATTICE_HUB, at)));
            s = view(extra.clone());
            s.tick = FLANK_FROM;
        }
        assert!((2..=FLANK_HUBS.len()).contains(&found.len()), "{found:?}");
        let first = Vec2::new(1_000.0 + 8_000.0 * FLANK_HUBS[0].0, 3_000.0);
        assert!((found[0] - first).length() < 200.0, "{found:?}");

        let mut held = track(false);
        let spot = |k: usize| first + Vec2::new(100.0, 20.0 * k as f32);
        held.extend((0..4).map(|k| (1, unit(U::LIGHT_TANK, spot(k)))));
        held.push((0, unit(U::LATTICE_OUTRIDER, first)));
        let mut s = view(held);
        s.tick = FLANK_FROM;
        let next = place(&s);
        assert!(
            next.is_none_or(|p| (p - first).length() > 500.0),
            "{next:?}"
        );
    }

    /// With room on both sides, each side of the way gets a hub. On a way
    /// this short they serve the outer places too.
    #[test]
    fn each_side_of_the_way_gets_a_hub() {
        let up = Vec2::new(0.0, 4_000.0);
        let mut extra = track(false);
        for (_, kind) in &mut extra {
            if let CommandKind::DebugStructure { pos, .. } = kind {
                *pos += up;
            }
        }
        let mut next = || {
            let mut s = view_between(HOME + up, ENEMY + up, extra.clone());
            s.tick = FLANK_FROM;
            let at = Brain::new(&s).unwrap().flank_hub().map(|b| b.1);
            extra.extend(at.map(|at| (0, structure(S::LATTICE_HUB, at))));
            at.map(|at| at.y - (HOME + up).y)
        };
        let (left, right) = (next().unwrap(), next().unwrap());
        assert!(left > 1_500.0 && right < -1_500.0, "{left} {right}");
        assert!(next().is_none());
    }

    /// Units that wait at home are sent on to the front hub.
    #[test]
    fn units_at_home_go_on_to_the_front() {
        let mut all = track(false);
        let tank = Vec2::new(1_900.0, 1_100.0);
        all.push((0, unit(U::LATTICE_HEAVY_TANK, tank)));
        let s = view(all);
        let tank = (s.units.iter())
            .find(|u| u.info.unit_type == U::LATTICE_HEAVY_TANK)
            .unwrap();
        let mut b = Brain::new(&s).unwrap();
        b.rally_forward();
        assert!(b.out.iter().any(|c| matches!(
            c,
            CommandKind::Move { units, target }
                if units.contains(&tank.info.handle)
                    && (*target - FRONT).length() <= RALLY_SPREAD_M + 50.0
        )));
    }

    /// A hub cut off from home is joined up again, although it is a hub
    /// itself.
    #[test]
    fn a_cut_off_hub_is_joined_up_again() {
        let mut all = track(true);
        let by_hub = FRONT + Vec2::new(-60.0, 40.0);
        all.push((0, unit(U::LATTICE_ENGINEER_T1, by_hub)));
        let s = view(all);
        let mut b = Brain::new(&s).unwrap();
        b.lay_track();
        assert!(b.out.iter().any(|c| matches!(
            c,
            CommandKind::Build { structure_type, .. } if is_junction(*structure_type)
        )));
    }

    /// A railway gun whose track is gone is joined to the network again;
    /// one on its track is left to it.
    #[test]
    fn a_stranded_gun_gets_its_track_back() {
        let at_gun = |cut: bool| {
            let mut all = track(cut);
            // The rest of the track, but not the hub, went with the gap.
            all.retain(|(_, k)| match k {
                CommandKind::DebugStructure { pos, .. } => !cut || pos.x < 2_000.0,
                _ => true,
            });
            let x = if cut { 2_160.0 } else { 1_760.0 };
            let gun = Vec2::new(x, 1_000.0);
            all.push((0, unit(U::LATTICE_RAILWAY_GUN, gun)));
            all.push((0, unit(U::LATTICE_ENGINEER_T1, gun - Vec2::new(0.0, 60.0))));
            let mut s = view(all);
            let turns = 2 * crate::THINK_PERIOD;
            s.tick = s.tick.next_multiple_of(turns);
            // Where a gun stands once its track has been shot from under it.
            let u = (s.units.iter_mut())
                .find(|u| u.info.unit_type == U::LATTICE_RAILWAY_GUN)
                .unwrap();
            (u.info.pos.x, u.info.pos.y) = (gun.x, gun.y);
            let mut b = Brain::new(&s).unwrap();
            b.lay_track();
            (b.out.iter()).any(|c| {
                matches!(c, CommandKind::Build { structure_type, pos, .. }
                    if is_junction(*structure_type) && (*pos - gun).length() < ON_TRACK_M)
            })
        };
        assert!(at_gun(true));
        assert!(!at_gun(false));
    }

    /// Heavy carriers guard the commander, more of them the more strike
    /// aircraft are in sight, and the guards join no wave.
    #[test]
    fn carriers_guard_the_commander() {
        let carriers = 60;
        let mut all: Vec<_> = (0..carriers)
            .map(|k| {
                let at = HOME
                    + Vec2::new(
                        -300.0 + 30.0 * (k % 10) as f32,
                        200.0 + 30.0 * (k / 10) as f32,
                    );
                (0, unit(U::LATTICE_HEAVY_AA_CARRIER, at))
            })
            .collect();
        for k in 0..12 {
            let at = HOME + Vec2::new(100.0 + 30.0 * k as f32, -200.0);
            all.push((1, unit(U::STRATEGIC_BOMBER, at)));
        }
        // An army large enough that its share does not cap the guard.
        for k in 0..3 {
            let at = HOME + Vec2::new(400.0, 200.0 * k as f32);
            all.push((0, unit(U::LATTICE_RAILWAY_GUN, at)));
        }
        let mut s = view(all);
        s.tick = HOME_GUARD[1].1;
        // The carriers may have shot some down by now.
        assert!(s.enemy_units.len() >= 8);
        let commander = (s.units.iter())
            .find(|u| u.info.unit_type.is_commander())
            .unwrap()
            .info
            .handle;
        let guards = |s: &Snapshot| {
            let mut b = Brain::new(s).unwrap();
            b.guard_commander();
            let sent: Vec<_> = (b.out.iter())
                .filter_map(|c| match c {
                    CommandKind::Guard { units, target } if *target == Target::Unit(commander) => {
                        Some(units.clone())
                    }
                    _ => None,
                })
                .flatten()
                .collect();
            assert!(sent.iter().all(|&h| b.is_busy(h)));
            sent
        };
        let under_strike = guards(&s);
        s.enemy_units.clear();
        let quiet = guards(&s);
        assert!(!quiet.is_empty());
        assert!(under_strike.len() > quiet.len());
        assert!(under_strike.len() <= HOME_CARRIERS);

        // Once on guard they are not sent again, and stay out of waves.
        for u in &mut s.units {
            if quiet.contains(&u.info.handle) {
                u.order = OrderInfo::Guard(Target::Unit(commander));
            }
        }
        assert!(guards(&s).is_empty());
        let mut b = Brain::new(&s).unwrap();
        b.guard_commander();
        assert!(quiet.iter().all(|&h| b.is_busy(h)));
    }

    /// The commander waits behind the base late in the match, and the next
    /// anti-air post stands where it covers it there.
    #[test]
    fn posts_cover_the_commander() {
        let mut s = view(Vec::new());
        s.tick = COMMANDER_HOME;
        let mut b = Brain::new(&s).unwrap();
        let post = b.commander_post();
        let (t, at, _) = b.home_flak().unwrap();
        assert_eq!(t, S::LATTICE_ANTI_AIR_T2);
        assert!((at - post).length() <= COVER_M);
        b.guard_commander();
        assert!(b.out.iter().any(|c| matches!(
            c,
            CommandKind::Move { target, .. } if *target == post
        )));
    }

    /// A commander that cannot reach its post is not sent there again on
    /// every think, and one that stands near enough is left alone.
    #[test]
    fn the_commander_is_not_sent_home_over_and_over() {
        let mut s = view(Vec::new());
        let mut orders = |at: Option<Vec2>| {
            (0..COMMANDER_RETRY / crate::THINK_PERIOD)
                .filter(|k| {
                    s.tick = COMMANDER_HOME + k * crate::THINK_PERIOD;
                    if let (Some(at), Some(u)) = (at, s.units.first_mut()) {
                        assert!(u.info.unit_type.is_commander());
                        (u.info.pos.x, u.info.pos.y) = (at.x, at.y);
                    }
                    let mut b = Brain::new(&s).unwrap();
                    b.guard_commander();
                    !b.out.is_empty()
                })
                .count()
        };
        assert_eq!(orders(None), 1);
        assert_eq!(orders(Some(HOME - Vec2::new(250.0, 0.0))), 0);
    }

    /// With mass to spare every T3 engineer builds the next railway gun,
    /// whatever else it was at; with little mass none is sent.
    #[test]
    fn spare_mass_goes_into_railway_guns() {
        let mut all = track(false);
        for k in 0..3 {
            let at = HOME + Vec2::new(300.0, 300.0 + 30.0 * k as f32);
            all.push((0, unit(U::LATTICE_ENGINEER_T3, at)));
        }
        let post = HOME - Vec2::new(300.0, 300.0);
        all.push((0, structure(S::LATTICE_ANTI_AIR_T1, post)));
        let mut s = view(all);
        s.tick = GUN_FROM;
        (s.economy.mass_income, s.economy.energy_income) = GUN_INCOME;
        s.economy.energy = s.economy.energy_capacity;
        s.economy.mass = s.economy.mass_capacity;
        let far = Job::Repair(Target::Structure(s.structures[0].info.handle));
        for u in &mut s.units {
            u.jobs = vec![far];
        }
        let sent = |s: &Snapshot| {
            let mut b = Brain::new(s).unwrap();
            b.crew_guns();
            b.out
        };
        let builds = |c: &CommandKind| matches!(c, CommandKind::Build { structure_type, .. } if *structure_type == S::LATTICE_RAILWAY_GUN_SITE);
        let first = sent(&s);
        assert!(first.len() == 1 && builds(&first[0]), "{first:?}");

        // Stand the site in for the turret.
        let site = (s.structures.iter_mut())
            .find(|x| x.info.stype == S::LATTICE_ANTI_AIR_T1)
            .unwrap();
        site.info.stype = S::LATTICE_RAILWAY_GUN_SITE;
        site.info.build = 0.5;
        let target = Target::Structure(site.info.handle);
        let help =
            |c: &CommandKind| matches!(c, CommandKind::Repair { target: t, .. } if *t == target);
        let helpers = sent(&s);
        assert!(helpers.len() == 3 && helpers.iter().all(help));

        s.economy.mass = 0.5 * s.economy.mass_capacity;
        assert!(sent(&s).is_empty());
    }
}
