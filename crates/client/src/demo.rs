//! A scripted two-player match, standing in for AI opponents.
//!
//! Before each tick the driver reads the simulation state and inserts that
//! tick's commands into the log, as AI players will. It keeps no state that
//! affects its decisions apart from the simulation itself, and every random
//! choice comes from the counter-based generator keyed by seed and tick, so
//! the same seed always gives the same match.
//!
//! - Each player has a base in one corner, with factories (structures,
//!   placed at tick 0) that spawn units until the player has [`UNIT_CAP`]
//!   units. One factory is an airfield that builds aircraft; the others
//!   build a mix of small, medium and large land units.
//! - New units walk to a rally point in front of the base. Every
//!   [`WAVE_PERIOD`] ticks, most of the units waiting there attack, either
//!   straight at the enemy or round one of the flanks. A wave is one group
//!   move per unit type, so each type keeps formation at its own pace.
//! - At tick 0 each player also gets a garrison at its rally point and an
//!   advance guard in the field, so the armies meet within a few minutes.
//! - Idle units are ordered in batches: one group move for the idle units
//!   of a player in one cell of a coarse grid.
//! - Combat is a placeholder. Units within [`CONTACT_RANGE_M`] of an enemy
//!   are removed at random with `DebugKill`, faster when outnumbered.

use std::collections::BTreeMap;

use sim::rng::{rand_f32, rand_u64, unit_f32};
use sim::{Command, CommandKind, Sim, UnitHandle, UnitTypeId, Vec2};

/// Players in the demo.
pub const PLAYERS: usize = 2;

/// Production stops when a player has this many units.
pub const UNIT_CAP: usize = 2_000;

/// Enemy units closer than this are in contact, in metres.
pub const CONTACT_RANGE_M: f32 = 60.0;

/// Ticks between spawns at one land factory.
const SPAWN_PERIOD: u32 = 5;
/// Ticks between spawns at the airfield.
const AIR_SPAWN_PERIOD: u32 = 30;
/// Factories per base, on a circle around the base centre. Factory 0 is
/// the airfield.
const FACTORIES: usize = 5;
const FACTORY_RING_M: f32 = 450.0;
/// Side of a factory's square footprint, in metres.
pub const FACTORY_SIZE_M: f32 = 80.0;
/// Land units leave a factory this far out from its centre.
const FACTORY_EXIT_M: f32 = 70.0;
/// Land factory output, in turn.
const LAND_MIX: [UnitTypeId; 4] = [
    UnitTypeId::SMALL,
    UnitTypeId::SMALL,
    UnitTypeId::MEDIUM,
    UnitTypeId::LARGE,
];

/// Units of each side's advance guard, placed in the field at tick 0.
const ADVANCE_GUARD: u32 = 900;
/// Units each side starts with at its rally point, at tick 0.
const STARTING_GARRISON: u32 = 400;

/// Fractions of the way from a base to the enemy base.
const RALLY_FRACTION: f32 = 0.09;
const ADVANCE_FRACTION: f32 = 0.34;

/// Idle units this close to their own base centre walk to the rally point.
const BASE_RADIUS_M: f32 = 600.0;
/// Idle units this close to the rally point wait there for a wave.
const RALLY_RADIUS_M: f32 = 500.0;
/// Units scatter this far around the rally point.
const RALLY_SPREAD_M: f32 = 350.0;
/// Idle units this close to the enemy base centre mill about inside it.
const ENEMY_BASE_RADIUS_M: f32 = 1_200.0;

/// Ticks between waves for one player. The two players alternate.
const WAVE_PERIOD: u32 = 200;
/// A wave leaves only if at least this many units wait at the rally point.
const WAVE_MIN: usize = 40;
/// Chance that a waiting unit joins a wave; the rest stay as a garrison.
const WAVE_JOIN_CHANCE: f32 = 0.85;
/// Sideways offset of a flanking waypoint from the line between bases.
const FLANK_OFFSET_M: f32 = 2_000.0;

/// Idle units are reconsidered on one tick in this many, staggered by ID,
/// so orders are spread out rather than sent in bursts.
const IDLE_STAGGER: u64 = 10;
/// Idle units in one cell of this size, in metres, move as one group.
const BATCH_CELL_M: f32 = 800.0;
/// Lateral offsets of a wave's groups by unit type, as fractions of
/// [`WAVE_FRONT_M`]: small on one wing, large on the other.
const WAVE_SLOTS: [f32; 4] = [-1.0, 0.0, 1.0, 0.0];
const WAVE_FRONT_M: f32 = 350.0;

/// Chance per tick, per enemy in range (up to [`MAX_ODDS`]), that a unit in
/// contact is removed.
const KILL_CHANCE_PER_ENEMY: f32 = 0.005;
const MAX_ODDS: u32 = 8;

/// Units are kept this far from the map edge.
const EDGE_MARGIN_M: f32 = 150.0;

/// Random streams used by the driver, apart from the simulation's own.
mod stream {
    pub const FACTORY: u64 = 0xD000;
    pub const ADVANCE: u64 = 0xD001;
    pub const RALLY: u64 = 0xD002;
    pub const ROUTE: u64 = 0xD003;
    pub const JOIN: u64 = 0xD004;
    pub const WAVE_JITTER: u64 = 0xD005;
    pub const PUSH: u64 = 0xD006;
    pub const KILL: u64 = 0xD007;
    pub const MILL: u64 = 0xD008;
    pub const MIX: u64 = 0xD009;
}

/// The unit type for the `i`th unit of a starting force: as in the
/// benchmark, 40% small, 30% medium, 20% large and 10% aircraft.
fn opening_type(seed: u64, key: u64) -> UnitTypeId {
    match rand_u64(seed, 0, key, stream::MIX) % 10 {
        0..=3 => UnitTypeId::SMALL,
        4..=6 => UnitTypeId::MEDIUM,
        7 | 8 => UnitTypeId::LARGE,
        _ => UnitTypeId::AIRCRAFT,
    }
}

/// One player's fixed layout.
#[derive(Clone, Debug)]
pub struct PlayerLayout {
    pub base: Vec2,
    pub factories: Vec<Vec2>,
    pub rally: Vec2,
    advance: Vec2,
    enemy: usize,
}

/// Running totals for the HUD.
#[derive(Clone, Copy, Debug, Default)]
pub struct DemoStats {
    /// Units each player has lost to placeholder combat.
    pub losses: [u64; PLAYERS],
    /// Units in contact with an enemy at the last tick.
    pub in_contact: usize,
    /// Waves launched by each player.
    pub waves: [u32; PLAYERS],
}

/// The scripted driver.
pub struct Demo {
    seed: u64,
    extent: Vec2,
    pub players: [PlayerLayout; PLAYERS],
    grid: ContactGrid,
    /// Command sequence number for each player within the current tick.
    seq: [u32; PLAYERS],
    pub stats: DemoStats,
    /// The grid cell with the most units in contact at the last tick.
    hotspot: Option<Vec2>,
}

impl Demo {
    /// Lays out the bases for a map of the given extent, in metres.
    pub fn new(seed: u64, extent: Vec2) -> Self {
        let near = Vec2::new(extent.x * 0.12, extent.y * 0.12);
        let far = Vec2::new(extent.x * 0.88, extent.y * 0.88);
        let layout = |base: Vec2, enemy_base: Vec2, enemy: usize, phase: f32| {
            let to_enemy = enemy_base - base;
            let factories = (0..FACTORIES)
                .map(|i| {
                    let a = phase + i as f32 * std::f32::consts::TAU / FACTORIES as f32;
                    base + Vec2::new(libm::cosf(a), libm::sinf(a)) * FACTORY_RING_M
                })
                .collect();
            PlayerLayout {
                base,
                factories,
                rally: base + to_enemy * RALLY_FRACTION,
                advance: base + to_enemy * ADVANCE_FRACTION,
                enemy,
            }
        };
        Self {
            seed,
            extent,
            players: [layout(near, far, 1, 0.3), layout(far, near, 0, 1.9)],
            grid: ContactGrid::new(extent, CONTACT_RANGE_M),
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
        if tick == 0 {
            self.place_factories(&mut out);
            self.opening_forces(&mut out);
        }
        self.produce(sim, tick, &mut out);
        self.handle_idle(sim, tick, &mut out);
        self.launch_waves(sim, tick, &mut out);
        self.combat(sim, tick, &mut out);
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

    fn place_factories(&self, out: &mut Vec<(usize, CommandKind)>) {
        for (p, layout) in self.players.iter().enumerate() {
            for &pos in &layout.factories {
                let size = Vec2::new(FACTORY_SIZE_M, FACTORY_SIZE_M);
                out.push((p, CommandKind::DebugPlaceStructure { pos, size }));
            }
        }
    }

    fn opening_forces(&self, out: &mut Vec<(usize, CommandKind)>) {
        for (p, layout) in self.players.iter().enumerate() {
            for i in 0..ADVANCE_GUARD {
                let key = (p as u64) << 32 | u64::from(i);
                let pos = layout.advance + disc(self.seed, 0, key, stream::ADVANCE) * 700.0;
                let unit_type = opening_type(self.seed, key);
                out.push((p, CommandKind::DebugSpawn { pos, unit_type }));
            }
            for i in 0..STARTING_GARRISON {
                let key = (p as u64) << 32 | u64::from(ADVANCE_GUARD + i);
                let pos = layout.rally + disc(self.seed, 0, key, stream::RALLY) * RALLY_SPREAD_M;
                let unit_type = opening_type(self.seed, key);
                out.push((p, CommandKind::DebugSpawn { pos, unit_type }));
            }
        }
    }

    /// Each land factory spawns a unit every [`SPAWN_PERIOD`] ticks, and
    /// the airfield an aircraft every [`AIR_SPAWN_PERIOD`] ticks,
    /// staggered, while the player is under the cap. Land units appear on
    /// the outer side of the factory, aircraft over its centre.
    fn produce(&self, sim: &Sim, tick: u32, out: &mut Vec<(usize, CommandKind)>) {
        let mut counts = [0usize; PLAYERS];
        for &o in sim.units().owners() {
            counts[usize::from(o)] += 1;
        }
        for (p, layout) in self.players.iter().enumerate() {
            for (f, &factory) in layout.factories.iter().enumerate() {
                let period = if f == 0 {
                    AIR_SPAWN_PERIOD
                } else {
                    SPAWN_PERIOD
                };
                let phase = tick + f as u32;
                if counts[p] >= UNIT_CAP || !phase.is_multiple_of(period) {
                    continue;
                }
                counts[p] += 1;
                let key = (p as u64) << 32 | f as u64;
                let jitter = disc(self.seed, tick, key, stream::FACTORY) * 15.0;
                let (pos, unit_type) = if f == 0 {
                    (factory + jitter, UnitTypeId::AIRCRAFT)
                } else {
                    let out_dir = (factory - layout.base) / FACTORY_RING_M;
                    let k = (phase / period) as usize % LAND_MIX.len();
                    (factory + out_dir * FACTORY_EXIT_M + jitter, LAND_MIX[k])
                };
                out.push((p, CommandKind::DebugSpawn { pos, unit_type }));
            }
        }
    }

    /// Gives idle units something to do, by where they stand: fresh units
    /// go to the rally point, units in the field push on to the enemy base,
    /// and units inside the enemy base move about it. Units at the rally
    /// point wait for a wave. Idle units of one player, with the same
    /// errand, in one cell of a coarse grid, move as one group.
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
            out.push((p, CommandKind::Move { units, target }));
        }
    }

    /// Sends most of the units waiting at a rally point to attack, straight
    /// or round a flank. Each unit keeps roughly its place in the crowd, so
    /// the wave moves as a broad front rather than a single file.
    fn launch_waves(&mut self, sim: &Sim, tick: u32, out: &mut Vec<(usize, CommandKind)>) {
        let u = sim.units();
        for p in 0..PLAYERS {
            let offset = p as u32 * WAVE_PERIOD / 2;
            if tick < offset || !(tick - offset).is_multiple_of(WAVE_PERIOD) {
                continue;
            }
            let me = &self.players[p];
            let enemy = &self.players[me.enemy];
            let mut reserve = Vec::new();
            let mut centroid = Vec2::ZERO;
            for i in 0..u.len() {
                if usize::from(u.owners()[i]) == p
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

            // Route 0 goes straight at the enemy rally point; 1 and 2 swing
            // out to either side of the line between the bases.
            let route = rand_u64(self.seed, tick, p as u64, stream::ROUTE) % 3;
            let axis = enemy.base - me.base;
            let side = Vec2::new(-axis.y, axis.x) / axis.length();
            let mid = (me.rally + enemy.rally) * 0.5;
            let waypoint = match route {
                0 => enemy.rally,
                1 => mid + side * FLANK_OFFSET_M,
                _ => mid - side * FLANK_OFFSET_M,
            };
            // One group per unit type, side by side across the line of
            // advance, so each keeps formation at its own speed.
            let mut groups: [Vec<UnitHandle>; 4] = Default::default();
            for &i in &reserve {
                let id = u.ids()[i].0;
                if rand_f32(self.seed, tick, id, stream::JOIN) >= WAVE_JOIN_CHANCE {
                    continue;
                }
                let t = usize::from(u.types()[i].0).min(groups.len() - 1);
                groups[t].push(u.handle_at(i));
            }
            let forward = (waypoint - centroid) / (waypoint - centroid).length().max(1.0);
            let across = Vec2::new(-forward.y, forward.x);
            let jitter = disc(self.seed, tick, p as u64, stream::WAVE_JITTER) * 80.0;
            for (t, units) in groups.into_iter().enumerate() {
                if units.is_empty() {
                    continue;
                }
                let target = waypoint + across * (WAVE_SLOTS[t] * WAVE_FRONT_M) + jitter;
                let target = self.clamp(target);
                out.push((p, CommandKind::Move { units, target }));
            }
            self.stats.waves[p] += 1;
        }
    }

    /// Placeholder combat. Each unit within range of an enemy is removed
    /// with a chance that grows with the number of enemies in range.
    fn combat(&mut self, sim: &Sim, tick: u32, out: &mut Vec<(usize, CommandKind)>) {
        let u = sim.units();
        self.grid.rebuild(u.positions().iter().map(|p| p.xy()));
        let range_sq = CONTACT_RANGE_M * CONTACT_RANGE_M;
        let mut kills: [Vec<_>; PLAYERS] = Default::default();
        let mut in_contact = 0;
        let mut cell_contacts = vec![0u32; self.grid.cells()];
        for i in 0..u.len() {
            let here = u.positions()[i].xy();
            let owner = u.owners()[i];
            let mut enemies = 0u32;
            self.grid.for_each_near(here, |j| {
                if enemies < MAX_ODDS
                    && u.owners()[j] != owner
                    && (u.positions()[j].xy() - here).length_squared() <= range_sq
                {
                    enemies += 1;
                }
            });
            if enemies == 0 {
                continue;
            }
            in_contact += 1;
            cell_contacts[self.grid.cell_of(here)] += 1;
            let id = u.ids()[i].0;
            let chance = KILL_CHANCE_PER_ENEMY * enemies as f32;
            if rand_f32(self.seed, tick, id, stream::KILL) < chance {
                kills[usize::from(owner)].push(u.handle_at(i));
            }
        }
        self.stats.in_contact = in_contact;
        self.hotspot = cell_contacts
            .iter()
            .enumerate()
            .max_by_key(|&(c, &n)| (n, std::cmp::Reverse(c)))
            .filter(|&(_, &n)| n > 0)
            .map(|(c, _)| self.grid.cell_centre(c));
        for (p, units) in kills.into_iter().enumerate() {
            if !units.is_empty() {
                self.stats.losses[p] += units.len() as u64;
                out.push((p, CommandKind::DebugKill { units }));
            }
        }
    }

    fn clamp(&self, p: Vec2) -> Vec2 {
        let m = Vec2::new(EDGE_MARGIN_M, EDGE_MARGIN_M);
        p.clamp(m, self.extent - m)
    }
}

/// A uniformly random point in the unit disc.
fn disc(seed: u64, tick: u32, entity: u64, stream: u64) -> Vec2 {
    let r = rand_u64(seed, tick, entity, stream);
    let radius = unit_f32(r).sqrt();
    let angle = unit_f32(r << 24) * std::f32::consts::TAU;
    Vec2::new(libm::cosf(angle), libm::sinf(angle)) * radius
}

/// A uniform grid over the map, rebuilt each tick with a counting sort, for
/// finding units near a point without an all-pairs scan.
struct ContactGrid {
    cell: f32,
    cols: usize,
    rows: usize,
    /// Start of each cell's run in `order`; one extra entry at the end.
    starts: Vec<u32>,
    /// Dense unit rows, grouped by cell.
    order: Vec<u32>,
    cell_of_row: Vec<u32>,
}

impl ContactGrid {
    fn new(extent: Vec2, cell: f32) -> Self {
        let cols = (extent.x / cell) as usize + 1;
        let rows = (extent.y / cell) as usize + 1;
        Self {
            cell,
            cols,
            rows,
            starts: vec![0; cols * rows + 1],
            order: Vec::new(),
            cell_of_row: Vec::new(),
        }
    }

    fn cells(&self) -> usize {
        self.cols * self.rows
    }

    fn col_row(&self, p: Vec2) -> (usize, usize) {
        let c = ((p.x / self.cell).max(0.0) as usize).min(self.cols - 1);
        let r = ((p.y / self.cell).max(0.0) as usize).min(self.rows - 1);
        (c, r)
    }

    fn cell_of(&self, p: Vec2) -> usize {
        let (c, r) = self.col_row(p);
        r * self.cols + c
    }

    fn cell_centre(&self, cell: usize) -> Vec2 {
        let (c, r) = (cell % self.cols, cell / self.cols);
        Vec2::new(c as f32 + 0.5, r as f32 + 0.5) * self.cell
    }

    fn rebuild(&mut self, positions: impl ExactSizeIterator<Item = Vec2>) {
        self.starts.fill(0);
        self.cell_of_row.clear();
        for p in positions {
            let c = self.cell_of(p);
            self.cell_of_row.push(c as u32);
            self.starts[c + 1] += 1;
        }
        for c in 0..self.cells() {
            self.starts[c + 1] += self.starts[c];
        }
        self.order.clear();
        self.order.resize(self.cell_of_row.len(), 0);
        let mut next = self.starts.clone();
        for (row, &c) in self.cell_of_row.iter().enumerate() {
            let slot = &mut next[c as usize];
            self.order[*slot as usize] = row as u32;
            *slot += 1;
        }
    }

    /// Calls `f` with every row in the 3 × 3 cells around `p`. The cell
    /// size equals the search range, so this covers it.
    fn for_each_near(&self, p: Vec2, mut f: impl FnMut(usize)) {
        let (c, r) = self.col_row(p);
        for rr in r.saturating_sub(1)..=(r + 1).min(self.rows - 1) {
            let lo = rr * self.cols + c.saturating_sub(1);
            let hi = rr * self.cols + (c + 1).min(self.cols - 1);
            let (a, b) = (self.starts[lo] as usize, self.starts[hi + 1] as usize);
            for &row in &self.order[a..b] {
                f(row as usize);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use sim::Heightmap;

    use super::*;

    fn run(ticks: u32) -> (Vec<u64>, Sim) {
        let map = Arc::new(Heightmap::generate_test_map(3, 201, 201));
        let mut sim = Sim::new(3, map);
        let mut demo = Demo::new(3, sim.heightmap().extent());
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
        let (a, sim) = run(400);
        let (b, _) = run(400);
        assert_eq!(a, b);
        sim.check_invariants().unwrap();
        assert!(sim.stats().spawned > 0);
    }

    #[test]
    fn grid_finds_neighbours() {
        let mut g = ContactGrid::new(Vec2::new(1000.0, 1000.0), 60.0);
        let pts = [
            Vec2::new(10.0, 10.0),
            Vec2::new(65.0, 10.0),
            Vec2::new(500.0, 500.0),
            Vec2::new(1000.0, 1000.0),
        ];
        g.rebuild(pts.iter().copied());
        let mut near = Vec::new();
        g.for_each_near(Vec2::new(20.0, 20.0), |r| near.push(r));
        near.sort_unstable();
        assert_eq!(near, [0, 1]);
        near.clear();
        g.for_each_near(Vec2::new(990.0, 990.0), |r| near.push(r));
        assert_eq!(near, [3]);
    }
}
