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
//!   build land units. Production follows a compressed tech timeline: T1
//!   only at first, T2 from [`T2_TICK`] and T3 from [`T3_TICK`], with T1
//!   still built for its late roles.
//! - New units walk to a rally point in front of the base. Every
//!   [`WAVE_PERIOD`] ticks, most of the units waiting there attack-move,
//!   either straight at the enemy or round one of the flanks. A wave is one
//!   group per unit type, so each type keeps formation at its own pace;
//!   units stop to fight what they meet and then go on.
//! - At tick 0 each player also gets a garrison at its rally point and an
//!   advance guard of T1 units in the field, so the armies meet within a
//!   few minutes.
//! - Idle units are ordered in batches: one group order for the idle units
//!   of a player in one cell of a coarse grid. Units in the field
//!   attack-move on to the enemy base.
//! - Combat is the simulation's own: weapons, projectiles and damage.

use std::collections::BTreeMap;

use sim::rng::{rand_f32, rand_u64, unit_f32};
use sim::{Command, CommandKind, Layer, Sim, UnitHandle, UnitTypeId, Vec2};

/// Players in the demo.
pub const PLAYERS: usize = 2;

/// Production stops when a player has this many units.
pub const UNIT_CAP: usize = 2_000;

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

/// T2 and T3 production start at these ticks: 2 and 4 minutes, much
/// sooner than in a real match, so the demo shows every tier.
pub const T2_TICK: u32 = 1_200;
pub const T3_TICK: u32 = 2_400;

/// Production weights by tier: land factories, then the airfield. Each
/// tier's list joins the mix once it unlocks.
const LAND_T1: &[(UnitTypeId, u32)] = &[
    (UnitTypeId::LIGHT_TANK, 6),
    (UnitTypeId::SCOUT, 1),
    (UnitTypeId::LIGHT_ARTILLERY, 2),
    (UnitTypeId::MOBILE_AA, 2),
];
const LAND_T2: &[(UnitTypeId, u32)] = &[
    (UnitTypeId::MAIN_BATTLE_TANK, 5),
    (UnitTypeId::MISSILE_LAUNCHER, 2),
    (UnitTypeId::MOBILE_FLAK, 2),
];
const LAND_T3: &[(UnitTypeId, u32)] = &[
    (UnitTypeId::ASSAULT_WALKER, 2),
    (UnitTypeId::HEAVY_ARTILLERY, 1),
    (UnitTypeId::HEAVY_AA, 1),
    (UnitTypeId::SNIPER, 1),
];
const AIR_T1: &[(UnitTypeId, u32)] = &[(UnitTypeId::INTERCEPTOR, 3), (UnitTypeId::LIGHT_BOMBER, 2)];
const AIR_T2: &[(UnitTypeId, u32)] = &[(UnitTypeId::GUNSHIP, 3)];
const AIR_T3: &[(UnitTypeId, u32)] = &[
    (UnitTypeId::AIR_SUPERIORITY, 2),
    (UnitTypeId::STRATEGIC_BOMBER, 1),
    (UnitTypeId::HEAVY_GUNSHIP, 1),
];

/// Units of each side's advance guard, placed in the field at tick 0.
const ADVANCE_GUARD: u32 = 700;
/// Units each side starts with at its rally point, at tick 0.
const STARTING_GARRISON: u32 = 400;

/// Fractions of the way from a base to the enemy base.
const RALLY_FRACTION: f32 = 0.25;
const ADVANCE_FRACTION: f32 = 0.42;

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
    pub const MILL: u64 = 0xD008;
    pub const MIX: u64 = 0xD009;
}

/// Picks from the tiers unlocked at `tick`, by weight, with the random
/// value `r`.
fn pick(tiers: [&[(UnitTypeId, u32)]; 3], tick: u32, r: u64) -> UnitTypeId {
    let unlocked = 1 + usize::from(tick >= T2_TICK) + usize::from(tick >= T3_TICK);
    let mix = || tiers[..unlocked].iter().flat_map(|t| t.iter());
    let total: u32 = mix().map(|&(_, w)| w).sum();
    let mut k = (r % u64::from(total)) as u32;
    for &(t, w) in mix() {
        if k < w {
            return t;
        }
        k -= w;
    }
    unreachable!("k is below the total weight")
}

/// A land unit for a factory at `tick`.
fn land_type(tick: u32, r: u64) -> UnitTypeId {
    pick([LAND_T1, LAND_T2, LAND_T3], tick, r)
}

/// An aircraft for the airfield at `tick`.
fn air_type(tick: u32, r: u64) -> UnitTypeId {
    pick([AIR_T1, AIR_T2, AIR_T3], tick, r)
}

/// The unit type for a unit of a starting force: T1 only, one in ten an
/// aircraft.
fn opening_type(seed: u64, key: u64) -> UnitTypeId {
    let r = rand_u64(seed, 0, key, stream::MIX);
    if r.is_multiple_of(10) {
        air_type(0, r >> 8)
    } else {
        land_type(0, r >> 8)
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

/// Running totals for the HUD. They do not affect the driver's decisions.
#[derive(Clone, Copy, Debug, Default)]
pub struct DemoStats {
    /// Units spawned for each player.
    pub spawned: [u64; PLAYERS],
    /// Units each player has lost, as of the last tick.
    pub losses: [u64; PLAYERS],
    /// Units with a weapon target at the last tick.
    pub in_contact: usize,
    /// Waves launched by each player.
    pub waves: [u32; PLAYERS],
}

/// The scripted driver.
pub struct Demo {
    seed: u64,
    extent: Vec2,
    pub players: [PlayerLayout; PLAYERS],
    /// Command sequence number for each player within the current tick.
    seq: [u32; PLAYERS],
    pub stats: DemoStats,
    /// The grid cell with the most units in contact at the last tick.
    hotspot: Option<Vec2>,
}

impl Demo {
    /// Lays out the bases for a map of the given extent, in metres.
    pub fn new(seed: u64, extent: Vec2) -> Self {
        let near = Vec2::new(extent.x * 0.22, extent.y * 0.22);
        let far = Vec2::new(extent.x * 0.78, extent.y * 0.78);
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
        self.survey(sim);
        for (player, kind) in out {
            if matches!(kind, CommandKind::DebugSpawn { .. }) {
                self.stats.spawned[player] += 1;
            }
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
                let r = rand_u64(self.seed, tick, key, stream::MIX);
                let (pos, unit_type) = if f == 0 {
                    (factory + jitter, air_type(tick, r))
                } else {
                    let out_dir = (factory - layout.base) / FACTORY_RING_M;
                    (
                        factory + out_dir * FACTORY_EXIT_M + jitter,
                        land_type(tick, r),
                    )
                };
                out.push((p, CommandKind::DebugSpawn { pos, unit_type }));
            }
        }
    }

    /// Gives idle units something to do, by where they stand: fresh units
    /// go to the rally point, units in the field attack-move on to the
    /// enemy base, and units inside the enemy base attack-move about it. Units at the rally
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
            let kind = match errand {
                Errand::Rally => CommandKind::Move { units, target },
                Errand::Push | Errand::Mill => CommandKind::AttackMove { units, target },
            };
            out.push((p, kind));
        }
    }

    /// Sends most of the units waiting at a rally point to attack-move,
    /// straight or round a flank. Each unit keeps roughly its place in the crowd, so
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
            let mut groups: BTreeMap<UnitTypeId, Vec<UnitHandle>> = BTreeMap::new();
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

    /// Counts losses and fighting for the HUD, and finds the hotspot: the
    /// cell with the most units that have a weapon target.
    fn survey(&mut self, sim: &Sim) {
        let u = sim.units();
        let mut alive = [0u64; PLAYERS];
        for &o in u.owners() {
            alive[usize::from(o)] += 1;
        }
        for p in 0..PLAYERS {
            self.stats.losses[p] = self.stats.spawned[p] - alive[p];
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
        self.stats.in_contact = in_contact;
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
    fn production_unlocks_tiers_over_time() {
        let tiers = |tick: u32| {
            let mut seen = [false; 3];
            for r in 0..200 {
                seen[usize::from(land_type(tick, r).def().tier) - 1] = true;
                seen[usize::from(air_type(tick, r).def().tier) - 1] = true;
            }
            seen
        };
        assert_eq!(tiers(0), [true, false, false]);
        assert_eq!(tiers(T2_TICK), [true, true, false]);
        assert_eq!(tiers(T3_TICK), [true, true, true]);
    }
}
