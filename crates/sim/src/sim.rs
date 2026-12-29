//! The simulation state and its tick loop.

use std::sync::Arc;
use std::time::{Duration, Instant};

use rayon::prelude::*;

use crate::combat::{Beam, Impact};
use crate::commands::{Command, CommandKind, CommandLog, LateCommand};
use crate::defeat::MatchState;
use crate::economy::{Economy, MAX_PLAYERS, SITE_START_HEALTH};
use crate::engineers::Job;
use crate::events::{Event, EventKind, EventQueue};
use crate::faction::Factions;
use crate::factories::{FactoryGroups, MAX_QUEUE};
use crate::falls::{Fall, MIN_FALL_M};
use crate::groups::{Group, Groups, Waypoint, WaypointKind, formation};
use crate::hash::StateHasher;
use crate::heightmap::{Heightmap, METRES_PER_UNIT};
use crate::intel::{INTEL_PERIOD, Intel};
use crate::map::MapInfo;
use crate::math::{Vec2, Vec3};
use crate::movement::march::{block, keep_on_map};
use crate::movement::{AIR_GAP_M, FlowCache, LAND_GAP_M, RouteCache, Scratch};
use crate::nav::{CELL_M, NavGrid, SNAP_RADIUS};
use crate::projectiles::{Projectiles, lifetime_ticks};
use crate::spatial::{SpatialGrid, StructureGrid};
use crate::structure_types::{STRUCTURE_CAP, STRUCTURE_TYPES, StructureKind, StructureTypeId};
use crate::structures::{Footprint, NewStructure, StructureHandle, Structures};
use crate::unit_types::{Layer, UNIT_TYPES, UnitTypeId};
use crate::units::{
    EntityId, MoveState, NO_GROUP, NO_ROUTE, NewUnit, Order, Target, UnitHandle, Units, move_flags,
};
use crate::view::{BlipKey, blip_key};
use crate::wrecks::{WRECK_MASS_FRACTION, WreckGrid, WreckSource, Wrecks};

/// Ticks per second.
pub const TICK_RATE_HZ: u32 = 10;

/// Simulated time per tick, in seconds.
pub const TICK_SECONDS: f32 = 1.0 / TICK_RATE_HZ as f32;

/// Largest structure side, in navigation cells.
pub const MAX_STRUCTURE_CELLS: u32 = 32;

/// A build order for an extractor snaps to a deposit this close, in
/// metres.
pub const DEPOSIT_SNAP_M: f32 = 40.0;

/// Largest area-reclaim radius, in metres.
pub const MAX_AREA_RADIUS_M: f32 = 500.0;

/// The source of match-setup events, after every real entity ID.
const SETUP_SOURCE: EntityId = EntityId(u64::MAX - 1);

/// How far a formation slot may move to find a cell its unit can stand
/// in, in cells.
const SLOT_SNAP_RADIUS: u32 = 8;

/// Land units with a larger footprint radius are giants, which take rows
/// of their own in a formation. Only tier 4 units are.
const GIANT_RADIUS_M: f32 = 12.0;

/// An attack group's goal follows its target once the target is this far
/// from it, checked once in this many ticks, staggered by group.
const ATTACK_FOLLOW_M: f32 = 40.0;
const ATTACK_FOLLOW_PERIOD: u32 = 10;

/// Running totals, kept as part of the state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub spawned: u64,
    pub died: u64,
    pub structures_placed: u64,
    pub structures_removed: u64,
    /// Structures destroyed by damage; included in `structures_removed`.
    pub structures_destroyed: u64,
    pub wrecks_created: u64,
    pub wrecks_removed: u64,
    /// Units factories finished; included in `spawned`.
    pub produced: u64,
    /// Projectiles created.
    pub shots: u64,
    /// Projectiles that hit something, left the map or ran out of reach.
    pub shots_done: u64,
    /// Units each player has lost; they sum to `died`.
    pub lost: [u64; MAX_PLAYERS],
}

/// Wall-clock time spent in each part of the last tick. Not part of the
/// state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PhaseTimings {
    /// Phase 1: applying commands, including formation slots.
    pub commands: Duration,
    /// Phase 2: route planning (A* over the portal graph).
    pub paths: Duration,
    /// Phase 2: route steps, straight-line checks and flow fields.
    pub flow: Duration,
    /// Phase 2: rebuilding the spatial grid.
    pub spatial: Duration,
    /// Phase 2: rebuilding the visibility grids and ghosts, every
    /// [`INTEL_PERIOD`] ticks.
    pub intel: Duration,
    /// Phase 2: checking and acquiring targets.
    pub targeting: Duration,
    /// Phase 2: engineers' jobs.
    pub engineers: Duration,
    /// Phase 3: steering and moving every unit.
    pub movement: Duration,
    /// Phase 4: weapons fire, with instant hits.
    pub weapons: Duration,
    /// Phase 5: projectile flight and hit tests.
    pub projectiles: Duration,
    /// Phase 6: events, deaths, wrecks, new projectiles, structure changes
    /// and group clean-up.
    pub events: Duration,
    /// Phase 7: the economy.
    pub economy: Duration,
    /// Phase 8: the state hash.
    pub hash: Duration,
}

impl PhaseTimings {
    pub const COUNT: usize = 13;
    pub const NAMES: [&'static str; Self::COUNT] = [
        "commands",
        "spatial",
        "intel",
        "engineers",
        "paths",
        "flow",
        "targeting",
        "movement",
        "weapons",
        "projectiles",
        "events",
        "economy",
        "hash",
    ];

    pub fn as_array(&self) -> [Duration; Self::COUNT] {
        [
            self.commands,
            self.spatial,
            self.intel,
            self.engineers,
            self.paths,
            self.flow,
            self.targeting,
            self.movement,
            self.weapons,
            self.projectiles,
            self.events,
            self.economy,
            self.hash,
        ]
    }

    pub fn total(&self) -> Duration {
        self.as_array().iter().sum()
    }
}

/// A deterministic simulation: the same seed, heightmap and command log
/// give the same state hash every tick, on any thread count or platform.
#[derive(Clone, Debug)]
pub struct Sim {
    pub(crate) seed: u64,
    /// The next tick to run.
    pub(crate) tick: u32,
    pub(crate) heightmap: Arc<Heightmap>,
    pub(crate) units: Units,
    pub(crate) structures: Structures,
    pub(crate) groups: Groups,
    pub(crate) projectiles: Projectiles,
    pub(crate) wrecks: Wrecks,
    /// Dead aircraft still falling, in order of death.
    pub(crate) falls: Vec<Fall>,
    /// Carried units and transport jobs.
    pub(crate) transports: crate::transports::Transports,
    /// Derived: the units each set-down transport takes on this tick,
    /// listed in phase 2 and applied in phase 6.
    pub(crate) boarding: Vec<(EntityId, UnitHandle)>,
    pub(crate) economy: Economy,
    pub(crate) factory_groups: FactoryGroups,
    /// Visibility grids and remembered structures, per player.
    pub(crate) intel: Intel,
    /// Start positions and deposits: fixed for the match.
    pub(crate) map_info: Arc<MapInfo>,
    /// How to generate the map again, if known: saves store it instead of
    /// the heights.
    pub(crate) map_spec: Option<crate::save::MapSpec>,
    /// Commanders, defeats and the result.
    pub(crate) match_state: MatchState,
    /// Each player's faction, fixed at match setup.
    pub(crate) factions: Factions,
    /// The state of each faction's mechanics.
    pub(crate) bastion: crate::bastion::State,
    pub(crate) brood: crate::brood::State,
    pub(crate) lattice: crate::lattice::State,
    pub(crate) log: CommandLog,
    pub(crate) events: EventQueue,
    /// Scratch space for phase 6, kept to reuse its allocation.
    sorted_events: Vec<Event>,
    /// Per player, units that this tick's events will add: they have been
    /// promised a place under the unit cap. Set at the start of phase 6.
    pub(crate) arriving: [u32; MAX_PLAYERS],
    pub(crate) next_entity_id: u64,
    pub(crate) stats: Stats,

    // Derived data, rebuilt from the state above and left out of the hash.
    pub(crate) nav: NavGrid,
    pub(crate) spatial: SpatialGrid,
    /// Targetable structures by area, rebuilt when structures change.
    pub(crate) structure_grid: StructureGrid,
    /// Shield generators by the area of their bubbles, rebuilt with the
    /// structure grid. Whether each bubble is up is read from the
    /// structures at query time.
    pub(crate) shield_grid: StructureGrid,
    /// Wrecks by area, for reclaim searches.
    pub(crate) wreck_grid: WreckGrid,
    pub(crate) flow_cache: FlowCache,
    pub(crate) route_cache: RouteCache,
    pub(crate) scratch: Scratch,
    /// Rows of projectiles that finished in phase 5, sorted.
    pub(crate) finished_projectiles: Vec<u32>,
    /// Each unit's heading before this tick's movement, copied in phase
    /// 2, so phase 4 can lead aircraft along their turn.
    pub(crate) prev_heading: Vec<f32>,
    /// Beams and impacts of the last tick, for the client.
    pub(crate) beams: Vec<Beam>,
    pub(crate) impacts: Vec<Impact>,
    timings: PhaseTimings,
}

impl Sim {
    /// A simulation with no units, structures or deposits. Every player
    /// has the starting economy.
    pub fn new(seed: u64, heightmap: Arc<Heightmap>) -> Self {
        Self::with_map(seed, heightmap, Arc::new(MapInfo::default()))
    }

    /// A simulation on a map with deposits, but nothing on it yet.
    pub fn with_map(seed: u64, heightmap: Arc<Heightmap>, map_info: Arc<MapInfo>) -> Self {
        let nav = NavGrid::new(&heightmap);
        Self::with_map_and_nav(seed, heightmap, map_info, nav)
    }

    /// As [`with_map`](Self::with_map), with a navigation grid the caller
    /// built or will replace.
    pub(crate) fn with_map_and_nav(
        seed: u64,
        heightmap: Arc<Heightmap>,
        map_info: Arc<MapInfo>,
        nav: NavGrid,
    ) -> Self {
        let spatial = SpatialGrid::new(heightmap.extent());
        let structure_grid = StructureGrid::new(heightmap.extent());
        let shield_grid = StructureGrid::new(heightmap.extent());
        let wreck_grid = WreckGrid::new(heightmap.extent());
        let intel = Intel::new(heightmap.extent());
        Self {
            seed,
            tick: 0,
            heightmap,
            units: Units::new(),
            structures: Structures::new(),
            groups: Groups::default(),
            projectiles: Projectiles::default(),
            wrecks: Wrecks::new(),
            falls: Vec::new(),
            transports: crate::transports::Transports::default(),
            boarding: Vec::new(),
            economy: Economy::default(),
            factory_groups: FactoryGroups::default(),
            intel,
            map_info,
            map_spec: None,
            match_state: MatchState::default(),
            factions: Factions::default(),
            bastion: crate::bastion::State::default(),
            brood: crate::brood::State::default(),
            lattice: crate::lattice::State::default(),
            log: CommandLog::new(),
            events: EventQueue::new(),
            sorted_events: Vec::new(),
            arriving: [0; MAX_PLAYERS],
            next_entity_id: 0,
            stats: Stats::default(),
            nav,
            spatial,
            structure_grid,
            shield_grid,
            wreck_grid,
            flow_cache: FlowCache::default(),
            route_cache: RouteCache::default(),
            scratch: Scratch::default(),
            finished_projectiles: Vec::new(),
            prev_heading: Vec::new(),
            beams: Vec::new(),
            impacts: Vec::new(),
            timings: PhaseTimings::default(),
        }
    }

    /// A skirmish match: the map's first `players` starts each get a
    /// commander, spawned in the first tick just south of the start. The
    /// commander brings the base income and storage, and the stores start
    /// full.
    pub fn new_match(
        seed: u64,
        heightmap: Arc<Heightmap>,
        map_info: Arc<MapInfo>,
        players: usize,
    ) -> Self {
        let mut sim = Self::with_map(seed, heightmap, map_info);
        let starts: Vec<Vec2> = sim.map_info.starts.iter().copied().take(players).collect();
        for (p, start) in starts.into_iter().enumerate() {
            let pos = start + Vec2::new(0.0, -40.0);
            sim.events.push(Event {
                target: EntityId::NONE,
                source: SETUP_SOURCE,
                seq: p as u32,
                kind: EventKind::Spawn {
                    owner: p as u8,
                    unit_type: UnitTypeId::COMMANDER,
                    pos: sim.heightmap.clamp(pos),
                    rally: None,
                },
            });
        }
        sim
    }

    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// Start positions and deposits.
    pub fn map_info(&self) -> &MapInfo {
        &self.map_info
    }

    pub fn economy(&self) -> &Economy {
        &self.economy
    }

    /// Sets player `p`'s income multiplier, which scales the income of its
    /// commander and producing structures (not reclaim). Part of the match
    /// setup, like the seed: AI difficulty uses it. Ignored for a player
    /// past [`MAX_PLAYERS`] or a multiplier that is negative or not
    /// finite.
    pub fn set_income_multiplier(&mut self, p: u8, multiplier: f32) {
        if multiplier.is_finite()
            && multiplier >= 0.0
            && let Some(m) = self.economy.multiplier.get_mut(usize::from(p))
        {
            *m = multiplier;
        }
    }

    pub fn factory_groups(&self) -> &FactoryGroups {
        &self.factory_groups
    }

    /// Commanders, defeats and the result of the match.
    pub fn match_state(&self) -> &MatchState {
        &self.match_state
    }

    /// The next tick to run. Equals the number of ticks run so far.
    pub fn current_tick(&self) -> u32 {
        self.tick
    }

    pub fn heightmap(&self) -> &Heightmap {
        &self.heightmap
    }

    /// The heightmap, shared, for a consumer that outlives this borrow.
    pub fn shared_heightmap(&self) -> Arc<Heightmap> {
        Arc::clone(&self.heightmap)
    }

    pub fn nav(&self) -> &NavGrid {
        &self.nav
    }

    pub fn units(&self) -> &Units {
        &self.units
    }

    pub fn structures(&self) -> &Structures {
        &self.structures
    }

    pub fn groups(&self) -> &Groups {
        &self.groups
    }

    pub fn projectiles(&self) -> &Projectiles {
        &self.projectiles
    }

    /// Every player's intel. For a player's own view, use
    /// [`Sim::view_for`].
    pub fn intel(&self) -> &Intel {
        &self.intel
    }

    pub fn wrecks(&self) -> &Wrecks {
        &self.wrecks
    }

    /// Dead aircraft still falling, in order of death. For a player's
    /// own view, use [`Sim::view_for`].
    pub fn falls(&self) -> &[Fall] {
        &self.falls
    }

    /// Beams fired in the last tick, by shooter. Not part of the state.
    pub fn beams(&self) -> &[Beam] {
        &self.beams
    }

    /// Area-damage hits and beam hits of the last tick. Not part of the
    /// state.
    pub fn impacts(&self) -> &[Impact] {
        &self.impacts
    }

    pub fn log(&self) -> &CommandLog {
        &self.log
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// Time spent in each phase of the last tick.
    pub fn timings(&self) -> PhaseTimings {
        self.timings
    }

    /// Flow fields in the cache, for statistics.
    pub fn cached_flow_fields(&self) -> usize {
        self.flow_cache.len()
    }

    /// Adds a command to the log. Commands for a tick that has already run
    /// are refused, since applying them would change history.
    pub fn insert_command(&mut self, cmd: Command) -> Result<(), LateCommand> {
        if cmd.tick < self.tick {
            return Err(LateCommand {
                command_tick: cmd.tick,
                current_tick: self.tick,
            });
        }
        self.log.insert(cmd);
        Ok(())
    }

    /// Runs one tick and returns the state hash at its end.
    pub fn tick(&mut self) -> u64 {
        self.run_tick(true).expect("a hashed tick returns its hash")
    }

    /// Runs one tick without phase 8, for callers that would discard the
    /// state hash. The state is the same as after [`tick`](Self::tick).
    pub fn tick_unhashed(&mut self) {
        self.run_tick(false);
    }

    fn run_tick(&mut self, hashed: bool) -> Option<u64> {
        let mut t = Instant::now();
        let mut lap = || {
            let now = Instant::now();
            let d = now - t;
            t = now;
            d
        };
        let mut timings = PhaseTimings::default();
        self.apply_commands(); // Phase 1.
        timings.commands = lap();
        // Phase 2, unit logic. The spatial grid is built from the
        // positions at the start of the tick, for targeting and movement.
        self.rebuild_spatial();
        timings.spatial = lap();
        if self.tick.is_multiple_of(INTEL_PERIOD) {
            self.update_intel(hashed);
        }
        timings.intel = lap();
        self.engineer_logic();
        crate::bastion::unit_logic(self);
        crate::brood::unit_logic(self);
        crate::lattice::unit_logic(self);
        timings.engineers = lap();
        self.drop_lost_targets();
        self.advance_plans();
        self.guard_groups();
        self.answer_hits();
        self.follow_attack_targets();
        self.plan_boarding();
        self.plan_routes();
        self.plan_marches();
        timings.paths = lap();
        self.prepare_flow();
        timings.flow = lap();
        self.acquire_targets();
        timings.targeting = lap();
        self.move_units(); // Phase 3.
        self.move_marches();
        crate::lattice::gun::drive(self);
        timings.movement = lap();
        self.fire_weapons(); // Phase 4.
        timings.weapons = lap();
        self.fly_projectiles(); // Phase 5.
        timings.projectiles = lap();
        self.resolve_events(); // Phase 6.
        timings.events = lap();
        self.run_economy(); // Phase 7.
        crate::lattice::end_tick(self);
        timings.economy = lap();
        let hash = hashed.then(|| self.state_hash()); // Phase 8.
        timings.hash = lap();
        self.timings = timings;
        self.tick += 1;
        hash
    }

    /// Phase 1: applies this tick's commands in log order. Orders,
    /// queues and economy changes take effect at once; spawns, deaths and
    /// structure changes are queued for phase 6. Commands are ignored if
    /// the player is defeated or does not exist, as in a damaged save.
    fn apply_commands(&mut self) {
        let mut seq = 0u32;
        let log = std::mem::take(&mut self.log);
        for cmd in log.for_tick(self.tick) {
            if usize::from(cmd.player) >= MAX_PLAYERS || self.match_state.is_defeated(cmd.player) {
                continue;
            }
            self.apply_command(cmd, &mut seq);
        }
        self.log = log;
    }

    fn queue_event(&mut self, seq: &mut u32, target: EntityId, kind: EventKind) {
        self.events.push(Event {
            target,
            source: EntityId::NONE,
            seq: *seq,
            kind,
        });
        *seq += 1;
    }

    fn apply_command(&mut self, cmd: &Command, seq: &mut u32) {
        let player = cmd.player;
        match &cmd.kind {
            CommandKind::Move { units, target } => {
                self.clear_jobs(player, units);
                self.order_units(player, units, *target, Order::Move, None);
            }
            CommandKind::AttackMove { units, target } => {
                self.clear_jobs(player, units);
                self.order_units(player, units, *target, Order::AttackMove, None);
            }
            CommandKind::Attack { units, target } => self.attack(player, units, *target),
            CommandKind::AttackBlip { units, blip } => {
                if let Some(target) = self.resolve_blip(player, *blip) {
                    self.attack(player, units, target);
                }
            }
            CommandKind::Stop { units } => self.stop_units(player, units),
            CommandKind::Waypoint {
                units,
                target,
                kind,
                queue,
                facing,
            } => self.order_waypoint(player, units, *target, *kind, *queue, *facing, true),
            CommandKind::March {
                units,
                target,
                kind,
                queue,
                facing,
            } => self.order_waypoint(player, units, *target, *kind, *queue, *facing, false),
            CommandKind::Guard { units, target } => self.order_guard(player, units, *target),
            CommandKind::Build {
                units,
                structure_type,
                pos,
                queue,
            } => {
                let Some(t) = structure_type.get() else {
                    return;
                };
                if !t.buildable || !self.faction(player).has_structure(*structure_type) {
                    return;
                }
                let Some(footprint) = self.check_site(player, *structure_type, *pos) else {
                    return;
                };
                let jobs = self.build_jobs(player, units, *structure_type, footprint, *queue);
                for (k, job) in jobs.into_iter().enumerate() {
                    self.give_job(player, units, job, *queue || k > 0, t.tier);
                }
            }
            CommandKind::Repair {
                units,
                target,
                queue,
            } => {
                let own = match *target {
                    Target::Unit(h) => self
                        .units
                        .dense_index(h)
                        .is_some_and(|j| self.units.owner[j] == player),
                    Target::Structure(h) => self.structures.dense_index(h).is_some_and(|j| {
                        self.structures.owner[j] == player
                            && self.structures.stype[j].def().targetable()
                    }),
                };
                if own {
                    self.give_job(player, units, Job::Repair(*target), *queue, 1);
                }
            }
            CommandKind::Reclaim {
                units,
                wreck,
                queue,
            } => {
                if self.wrecks.dense_index(*wreck).is_some() {
                    self.give_job(player, units, Job::Reclaim(*wreck), *queue, 1);
                }
            }
            CommandKind::AreaReclaim {
                units,
                centre,
                radius,
                queue,
            } => {
                if !centre.is_finite() || !radius.is_finite() {
                    return;
                }
                let job = Job::AreaReclaim {
                    centre: self.heightmap.clamp(*centre),
                    radius: radius.clamp(0.0, MAX_AREA_RADIUS_M),
                    current: None,
                };
                self.give_job(player, units, job, *queue, 1);
            }
            CommandKind::PatrolReclaim { units, to, queue } => {
                if !to.is_finite() {
                    return;
                }
                let to = self.heightmap.clamp(*to);
                // Each engineer patrols from where it stands.
                for &h in units {
                    if let Some(i) = self.units.dense_index(h) {
                        let job = Job::PatrolReclaim {
                            a: self.units.pos[i].xy(),
                            b: to,
                            outbound: true,
                            current: None,
                        };
                        self.give_job(player, &[h], job, *queue, 1);
                    }
                }
            }
            CommandKind::QueueUnits {
                factories,
                unit_type,
                count,
            } => self.queue_units(player, factories, *unit_type, *count),
            CommandKind::DequeueUnits {
                factories,
                unit_type,
                count,
            } => {
                for g in self.own_groups(player, factories) {
                    let Some(group) = self.factory_groups.get_mut(g) else {
                        continue;
                    };
                    let mut left = *count;
                    while left > 0 {
                        let Some(k) = group.queue.iter().rposition(|t| t == unit_type) else {
                            break;
                        };
                        group.queue.remove(k);
                        left -= 1;
                    }
                }
            }
            CommandKind::SetRepeat { factories, repeat } => {
                for g in self.own_groups(player, factories) {
                    if let Some(group) = self.factory_groups.get_mut(g) {
                        group.repeat = *repeat;
                    }
                }
            }
            CommandKind::GroupFactories { factories } => {
                let rows = self.own_factories(player, factories);
                if rows.len() < 2 {
                    return;
                }
                let old = self.own_groups(player, factories);
                let id = self.factory_groups.push(player);
                let mut queue = Vec::new();
                let mut repeat = false;
                let mut auto_fuse = 0;
                for g in old {
                    if let Some(group) = self.factory_groups.get_mut(g) {
                        queue.append(&mut group.queue);
                        repeat |= group.repeat;
                        auto_fuse = group.auto_fuse.max(auto_fuse);
                    }
                }
                queue.truncate(MAX_QUEUE);
                let group = self.factory_groups.get_mut(id).expect("just pushed");
                group.queue = queue;
                group.repeat = repeat;
                group.auto_fuse = auto_fuse;
                for j in rows {
                    self.structures.factory[j].group = id;
                }
            }
            CommandKind::JoinGroup {
                factories,
                group_of,
            } => {
                let Some(k) = self.structures.dense_index(*group_of) else {
                    return;
                };
                let g = self.structures.factory[k].group;
                if self.structures.owner[k] != player || g == NO_GROUP {
                    return;
                }
                for j in self.own_factories(player, factories) {
                    self.structures.factory[j].group = g;
                }
            }
            CommandKind::LeaveGroup { factories } => {
                for j in self.own_factories(player, factories) {
                    let id = self.factory_groups.push(player);
                    self.structures.factory[j].group = id;
                }
            }
            CommandKind::SetRally { structures, pos } => {
                if !pos.is_finite() {
                    return;
                }
                let pos = self.heightmap.clamp(*pos);
                for j in self.own_factories(player, structures) {
                    self.structures.factory[j].rally = Some(pos);
                }
            }
            CommandKind::Upgrade { structures } => {
                for j in self.own_rows(player, structures) {
                    self.start_upgrade(j);
                }
            }
            CommandKind::Cancel { structures } => {
                for j in self.own_rows(player, structures) {
                    self.cancel(j, seq);
                }
            }
            CommandKind::Load {
                units,
                transport,
                queue,
            } => self.order_load(player, units, *transport, *queue),
            CommandKind::Unload {
                transports,
                pos,
                queue,
            } => self.order_unload(player, transports, *pos, *queue),
            CommandKind::Ferry {
                transports,
                pickup,
                dropoff,
            } => self.order_ferry(player, transports, *pickup, *dropoff),
            CommandKind::SendToFerry { units, transport } => {
                self.order_to_ferry(player, units, *transport)
            }
            CommandKind::SetGridFocus { focus } => self.set_grid_focus(player, *focus),
            CommandKind::Fuse { units } => crate::brood::order_fuse(self, player, units),
            CommandKind::SetAutoFuse { factories, tier } => {
                for g in self.own_groups(player, factories) {
                    crate::brood::set_auto_fuse(self, g, *tier);
                }
            }
            CommandKind::DebugStructure {
                structure_type,
                pos,
            } => {
                if structure_type.get().is_none() || *structure_type == StructureTypeId::BLOCK {
                    return;
                }
                let Some(footprint) = self.check_site(player, *structure_type, *pos) else {
                    return;
                };
                let kind = EventKind::PlaceStructure {
                    owner: player,
                    stype: *structure_type,
                    footprint,
                    complete: true,
                    engineer: None,
                };
                self.queue_event(seq, EntityId::NONE, kind);
            }
            CommandKind::DebugSpawn { pos, unit_type } => {
                if !pos.is_finite() || unit_type.get().is_none() {
                    return;
                }
                let kind = EventKind::Spawn {
                    owner: player,
                    unit_type: *unit_type,
                    pos: self.heightmap.clamp(*pos),
                    rally: None,
                };
                self.queue_event(seq, EntityId::NONE, kind);
            }
            CommandKind::DebugKill { units } => {
                for &h in units {
                    if let Some(i) = self.units.dense_index(h)
                        && self.units.owner[i] == player
                    {
                        let target = self.units.id[i];
                        self.queue_event(seq, target, EventKind::Death { unit: h });
                    }
                }
            }
            CommandKind::DebugPlaceStructure { pos, size } => {
                if !pos.is_finite() || !size.is_finite() {
                    return;
                }
                let footprint = self.footprint(*pos, *size);
                let kind = EventKind::PlaceStructure {
                    owner: player,
                    stype: StructureTypeId::BLOCK,
                    footprint,
                    complete: true,
                    engineer: None,
                };
                self.queue_event(seq, EntityId::NONE, kind);
            }
            CommandKind::DebugRemoveStructure { structures } => {
                for &h in structures {
                    if let Some(i) = self.structures.dense_index(h)
                        && self.structures.owner[i] == player
                    {
                        let target = self.structures.id[i];
                        let kind = EventKind::RemoveStructure {
                            structure: h,
                            refund: false,
                        };
                        self.queue_event(seq, target, kind);
                    }
                }
            }
        }
    }

    /// The footprint of a structure of a type centred on `pos`, if the
    /// player may build one there now: inside the map, on open terrain,
    /// clear of other structures, an extractor on a deposit and nothing
    /// else over one, and the player below the structure cap.
    pub fn check_site(&self, player: u8, stype: StructureTypeId, pos: Vec2) -> Option<Footprint> {
        if usize::from(player) >= MAX_PLAYERS {
            return None;
        }
        let pe = self.economy.player(player)?;
        if pe.structures as usize >= STRUCTURE_CAP {
            return None;
        }
        let footprint = site_footprint(&self.nav, &self.heightmap, &self.map_info, stype, pos)?;
        let on_rails = stype.def().assembles.is_some_and(|u| u.def().rail_bound);
        if on_rails && !crate::lattice::gun::may_site(self, player, footprint.centre()) {
            return None;
        }
        let free =
            !self.nav.has_structure(footprint) && !self.on_track(player, stype, footprint, true);
        free.then_some(footprint)
    }

    /// Rows of the player's live structures among `handles`, sorted and
    /// without repeats.
    fn own_rows(&self, player: u8, handles: &[StructureHandle]) -> Vec<usize> {
        let mut rows: Vec<usize> = handles
            .iter()
            .filter_map(|&h| self.structures.dense_index(h))
            .filter(|&j| self.structures.owner[j] == player)
            .collect();
        rows.sort_unstable();
        rows.dedup();
        rows
    }

    /// Rows of the player's factories among `handles`, finished or not.
    fn own_factories(&self, player: u8, handles: &[StructureHandle]) -> Vec<usize> {
        let mut rows = self.own_rows(player, handles);
        rows.retain(|&j| self.structures.factory[j].group != NO_GROUP);
        rows
    }

    /// The groups of the player's factories among `handles`, sorted.
    fn own_groups(&self, player: u8, handles: &[StructureHandle]) -> Vec<u32> {
        let mut groups: Vec<u32> = self
            .own_factories(player, handles)
            .into_iter()
            .map(|j| self.structures.factory[j].group)
            .collect();
        groups.sort_unstable();
        groups.dedup();
        groups
    }

    /// Spreads `count` units of a type over the groups of the listed
    /// factories that can build it.
    fn queue_units(
        &mut self,
        player: u8,
        factories: &[StructureHandle],
        unit_type: UnitTypeId,
        count: u32,
    ) {
        let Some(ut) = unit_type.get().filter(|t| t.factory_built()) else {
            return;
        };
        if !self.faction(player).has_unit(unit_type) {
            return;
        }
        // Groups of the listed factories with a member that builds the
        // type's layer.
        let mut groups = self.own_groups(player, factories);
        let s = &self.structures;
        groups.retain(|&g| {
            (0..s.len()).any(|j| s.factory[j].group == g && s.stype[j].def().kind.makes(ut.layer))
        });
        if groups.is_empty() {
            return;
        }
        for _ in 0..count.min(MAX_QUEUE as u32) {
            let best = groups
                .iter()
                .filter_map(|&g| self.factory_groups.get(g).map(|x| (x.queue.len(), g)))
                .filter(|&(n, _)| n < MAX_QUEUE)
                .min();
            let Some((_, g)) = best else {
                break;
            };
            if let Some(group) = self.factory_groups.get_mut(g) {
                group.queue.push(unit_type);
            }
        }
    }

    /// Starts an upgrade of a finished factory or extractor, or marks a
    /// busy factory to upgrade once its current unit is done.
    fn start_upgrade(&mut self, j: usize) {
        let faction = self.faction(self.structures.owner[j]);
        let s = &mut self.structures;
        let t = s.stype[j].def();
        if !t.upgrade_to.is_some_and(|to| faction.has_structure(to))
            || !s.is_complete(j)
            || s.upgrade[j].is_some()
        {
            return;
        }
        if t.kind.is_factory() && s.factory[j].current.is_some() {
            s.factory[j].upgrade_pending = true;
        } else {
            s.upgrade[j] = Some(0.0);
        }
    }

    /// Cancels the work of a structure: removes an unfinished one, or the
    /// finished site of a tier 4 unit that waits for a place, stops
    /// an upgrade, or drops a factory's current unit, with a refund of
    /// what was spent.
    fn cancel(&mut self, j: usize, seq: &mut u32) {
        let s = &mut self.structures;
        let owner = s.owner[j];
        let t = s.stype[j].def();
        if !s.is_complete(j) || t.assembles.is_some() {
            let h = s.handle_at(j);
            let target = s.id[j];
            let kind = EventKind::RemoveStructure {
                structure: h,
                refund: true,
            };
            self.queue_event(seq, target, kind);
            return;
        }
        let (mass, energy) = if let Some(up) = s.upgrade[j] {
            s.upgrade[j] = None;
            let next = t.upgrade_to.expect("upgrading type has a next").def();
            (up * next.mass, up * next.energy)
        } else if let Some(u) = s.factory[j].current {
            let f = &mut s.factory[j];
            let p = f.progress;
            f.current = None;
            f.progress = 0.0;
            f.upgrade_pending = false;
            (p * u.def().mass, p * u.def().energy)
        } else {
            s.factory[j].upgrade_pending = false;
            return;
        };
        if let Some(pe) = self.economy.player_mut(owner) {
            pe.refund(mass, energy);
        }
    }

    /// The footprint of a structure of `size` metres centred on `pos`,
    /// in whole cells and inside the map.
    fn footprint(&self, pos: Vec2, size: Vec2) -> Footprint {
        footprint_at(&self.nav, &self.heightmap, pos, size)
    }

    /// Whether `player` knows of a unit or structure well enough to
    /// attack it: a unit it detects, or a targetable structure it detects
    /// or remembers. Returns where it is, or `None`.
    pub(crate) fn known_target(&self, player: u8, target: Target) -> Option<Vec2> {
        match target {
            Target::Unit(h) => {
                let j = self.units.dense_index(h)?;
                let p = self.units.pos[j].xy();
                (self.intel.flags(player, p) != 0).then_some(p)
            }
            Target::Structure(h) => {
                let j = self.structures.dense_index(h)?;
                let fp = self.structures.footprint[j];
                let known = self.structures.stype[j].def().targetable()
                    && (self.intel.footprint_flags(player, fp) != 0
                        || self.intel.remembers(player, self.structures.id[j]));
                known.then(|| fp.centre())
            }
        }
    }

    /// Phase 1: orders units to attack an enemy the player knows of.
    fn attack(&mut self, player: u8, units: &[UnitHandle], target: Target) {
        let Some(goal) = self.known_target(player, target) else {
            return;
        };
        let owner = match target {
            Target::Unit(h) => self.units.dense_index(h).map(|j| self.units.owner[j]),
            Target::Structure(h) => self
                .structures
                .dense_index(h)
                .map(|j| self.structures.owner[j]),
        };
        if owner == Some(player) {
            return;
        }
        self.clear_jobs(player, units);
        self.order_units(player, units, goal, Order::Attack(target), Some(target));
    }

    /// The enemy unit or structure `player` knows by `key`, if any. A scan
    /// over every row: commands are rare, and the key cannot be inverted.
    fn resolve_blip(&self, player: u8, key: BlipKey) -> Option<Target> {
        let u = &self.units;
        let unit = (0..u.len())
            .find(|&i| u.owner[i] != player && blip_key(self.seed, player, u.id[i]) == key)
            .map(|i| Target::Unit(u.handle_at(i)));
        unit.or_else(|| {
            let s = &self.structures;
            (0..s.len())
                .find(|&j| s.owner[j] != player && blip_key(self.seed, player, s.id[j]) == key)
                .map(|j| Target::Structure(s.handle_at(j)))
        })
    }

    /// Phase 2: ends the attack orders, and stops the attack groups, of
    /// players that have lost their target, as if it had died. The intel
    /// is as of the last rebuild, and the positions as of now.
    fn drop_lost_targets(&mut self) {
        let lost = |owner: u8, t: Target| self.known_target(owner, t).is_none();
        let mut ended: Vec<usize> = Vec::new();
        for i in 0..self.units.len() {
            if let Order::Attack(t) = self.units.order[i]
                && lost(self.units.owner[i], t)
            {
                ended.push(i);
            }
        }
        let gone: Vec<usize> = (0..self.groups.list.len())
            .filter(|&k| {
                let g = &self.groups.list[k];
                g.attack.is_some_and(|t| lost(g.owner, t))
            })
            .collect();
        for k in gone {
            self.groups.list[k].attack = None;
        }
        let u = &mut self.units;
        for i in ended {
            u.order[i] = Order::Move;
            u.target[i] = None;
            u.mv[i] = MoveState::IDLE;
            u.combat[i].engaged = false;
        }
    }

    /// Orders a player's units to a point: one group per layer.
    pub(crate) fn order_units(
        &mut self,
        player: u8,
        units: &[UnitHandle],
        target: Vec2,
        order: Order,
        attack: Option<Target>,
    ) {
        if !target.is_finite() {
            return;
        }
        let target = self.heightmap.clamp(target);
        let mut rows: Vec<usize> = units
            .iter()
            .filter_map(|&h| self.units.dense_index(h))
            .filter(|&i| self.units.owner[i] == player)
            .collect();
        rows.sort_unstable();
        rows.dedup();
        rows = self.take_guns(rows, target, order, false);
        for layer in [Layer::Land, Layer::Air] {
            let mut members: Vec<usize> = rows
                .iter()
                .copied()
                .filter(|&i| self.units.unit_type[i].def().layer == layer)
                .collect();
            if layer == Layer::Land
                && attack.is_none()
                && let Some(kind) = WaypointKind::of(order)
            {
                let wp = Waypoint {
                    pos: target,
                    kind,
                    facing: None,
                };
                members = self.take_rail(members, wp);
            }
            if !members.is_empty() {
                self.order_group(layer, &members, target, order, attack);
            }
        }
    }

    /// Gives one layer's units of an order a group, formation slots and a
    /// fresh move state, and returns the group's ID. A move or
    /// attack-move gets a plan of one waypoint, so more can be queued.
    pub(crate) fn order_group(
        &mut self,
        layer: Layer,
        rows: &[usize],
        goal: Vec2,
        order: Order,
        attack: Option<Target>,
    ) -> u32 {
        let (centre, speed, _) = self.muster(rows);
        let heading = heading_to(centre, goal, 0.0);
        let owner = self.units.owner[rows[0]];
        let group = self.groups.push(owner, layer, goal, heading, speed, attack);
        if attack.is_none()
            && let Some(kind) = WaypointKind::of(order)
            && let Some(g) = self.groups.get_mut(group)
        {
            g.plan.push(Waypoint {
                pos: goal,
                kind,
                facing: None,
            });
        }
        self.form(group, rows, order);
        group
    }

    /// The centre of units `rows`, the slowest one's top speed and the
    /// largest one's radius.
    pub(crate) fn muster(&self, rows: &[usize]) -> (Vec2, f32, f32) {
        let u = &self.units;
        let mut centre = Vec2::ZERO;
        let mut speed = f32::INFINITY;
        let mut radius = 0.0f32;
        for &i in rows {
            centre += u.pos[i].xy();
            let t = u.unit_type[i].def();
            speed = speed.min(t.max_speed);
            radius = radius.max(t.radius);
        }
        (centre / rows.len().max(1) as f32, speed, radius)
    }

    /// Gives units `rows` of group `group` formation slots round its goal,
    /// facing its heading, and a fresh move state under `order`. Giants
    /// among smaller land units stand in rows of their own in front, so
    /// that they do not spread out the rest.
    pub(crate) fn form(&mut self, group: u32, rows: &[usize], order: Order) {
        self.lay_slots(group, rows, order);
        self.begin_march(group, rows, order);
    }

    /// Lays the slots for [`form`](Self::form). Land units on an
    /// attack-move take the block they march in.
    pub(crate) fn lay_slots(&mut self, group: u32, rows: &[usize], order: Order) {
        let Some(g) = self.groups.get(group) else {
            return;
        };
        let (layer, goal, heading) = (g.layer, g.goal, g.heading);
        let slots_of = |rows: &[usize], at: Vec2| {
            let (_, _, radius) = self.muster(rows);
            let u = &self.units;
            let spacing = 2.0 * radius + gap(layer);
            if layer == Layer::Land && order == Order::AttackMove {
                let members: Vec<_> = rows
                    .iter()
                    .map(|&i| (u.pos[i].xy(), u.id[i].0, u.unit_type[i].def()))
                    .collect();
                let mut slots = block(at, heading, spacing, &members);
                keep_on_map(&mut slots, self.heightmap.extent());
                return slots;
            }
            let members: Vec<(Vec2, u64)> =
                rows.iter().map(|&i| (u.pos[i].xy(), u.id[i].0)).collect();
            formation(at, heading, spacing, &members)
        };
        let (giants, rest): (Vec<usize>, Vec<usize>) =
            (rows.iter()).partition(|&&i| self.units.unit_type[i].def().radius > GIANT_RADIUS_M);
        if layer == Layer::Air || giants.is_empty() || rest.is_empty() {
            let slots = slots_of(rows, goal);
            self.assign(group, layer, rows, &slots, goal, order);
            return;
        }
        let slots = slots_of(&rest, goal);
        // The giants' rows start a gap ahead of the front row.
        let fwd = Vec2::new(libm::cosf(heading), libm::sinf(heading));
        let extent = |slots: &[Vec2], at: Vec2| {
            (slots.iter()).fold(0.0f32, |m, &s| m.max((s - at).dot(fwd).abs()))
        };
        let (_, _, small) = self.muster(&rest);
        let (_, _, large) = self.muster(&giants);
        let depth = extent(&slots_of(&giants, goal), goal);
        let ahead = extent(&slots, goal) + small + gap(layer) + large + depth;
        let front = slots_of(&giants, goal + fwd * ahead);
        self.assign(group, layer, &rest, &slots, goal, order);
        self.assign(group, layer, &giants, &front, goal, order);
    }

    /// Sends units `rows` of group `group` to `slots`, one each, moved
    /// onto cells land units can stand in, under `order`.
    pub(crate) fn assign(
        &mut self,
        group: u32,
        layer: Layer,
        rows: &[usize],
        slots: &[Vec2],
        goal: Vec2,
        order: Order,
    ) {
        let u = &mut self.units;
        for (&i, &slot) in rows.iter().zip(slots) {
            let mut slot = self.heightmap.clamp(slot);
            let mut flags = 0;
            if layer == Layer::Land {
                let class = u.unit_type[i].def().clearance;
                let cell = self.nav.cell_at(slot);
                if !self.nav.passable(cell, class)
                    && let Some(c) = self.nav.nearest_passable(cell, class, SLOT_SNAP_RADIUS)
                {
                    slot = self.nav.cell_centre(c);
                }
                flags = move_flags::NEED_ROUTE;
            }
            u.target[i] = Some(goal);
            u.dest[i] = slot;
            // A guard whose post follows what it guards keeps its fight;
            // any other order ends it.
            if u.order[i] != order || !matches!(order, Order::Guard(_)) {
                u.fight[i] = None;
            }
            u.order[i] = order;
            u.mv[i] = MoveState {
                group,
                route: NO_ROUTE,
                step: 0,
                flags,
                stuck: 0,
            };
        }
    }

    /// Phase 6: removes finished projectiles, then applies queued events
    /// in sorted order. This is the only place units, projectiles, wrecks
    /// and structures are inserted or removed.
    fn resolve_events(&mut self) {
        let done = std::mem::take(&mut self.finished_projectiles);
        self.projectiles.remove_sorted(&done);
        self.stats.shots_done += done.len() as u64;
        self.finished_projectiles = done;
        self.finished_projectiles.clear();

        self.land_falls();
        self.queue_defeat_destruction();
        self.events.drain_sorted_into(&mut self.sorted_events);
        let mut touched: Vec<u32> = Vec::new();
        let events = std::mem::take(&mut self.sorted_events);
        self.arriving = [0; MAX_PLAYERS];
        for e in &events {
            let owner = match e.kind {
                EventKind::Spawn { owner, .. } => Some(owner),
                EventKind::Assemble { structure } => (self.structures)
                    .dense_index(structure)
                    .map(|j| self.structures.owner[j]),
                _ => None,
            };
            if let Some(n) = owner.and_then(|p| self.arriving.get_mut(usize::from(p))) {
                *n += 1;
            }
        }
        let died_before = self.stats.died;
        let removed_before = self.stats.structures_removed;
        let placed_before = self.stats.structures_placed;
        let guarded = self.guarded();
        let mut answers = Vec::new();
        for e in &events {
            match e.kind {
                EventKind::Death { unit } => self.kill(unit),
                EventKind::Damage { unit, amount, by } => {
                    if let Some(i) = self.hurt(unit, amount) {
                        self.note_hit(&guarded, Target::Unit(unit), by);
                        if self.may_answer(i, by) {
                            answers.push((unit, by));
                        }
                    }
                }
                EventKind::Crash { unit, amount } => {
                    self.wound(unit, amount);
                }
                EventKind::Assemble { structure } => self.assemble(structure, &mut touched),
                EventKind::SpawnProjectile(p) => {
                    let id = EntityId(self.next_entity_id);
                    self.next_entity_id += 1;
                    self.projectiles.push(id, &p);
                    self.stats.shots += 1;
                }
                EventKind::Spawn {
                    owner,
                    unit_type,
                    pos,
                    rally,
                } => {
                    if e.source != EntityId::NONE && e.source != SETUP_SOURCE {
                        self.stats.produced += 1;
                    }
                    self.spawn(owner, unit_type, pos, rally);
                }
                EventKind::PlaceStructure {
                    owner,
                    stype,
                    footprint,
                    complete,
                    engineer,
                } => {
                    self.place_structure(owner, stype, footprint, complete, engineer, &mut touched)
                }
                EventKind::RemoveStructure { structure, refund } => {
                    if let Some(j) = self.structures.dense_index(structure) {
                        if refund {
                            let s = &self.structures;
                            let t = s.stype[j].def();
                            let b = s.build[j];
                            let owner = s.owner[j];
                            if let Some(pe) = self.economy.player_mut(owner) {
                                pe.refund(b * t.mass, b * t.energy);
                            }
                        }
                        self.remove_structure(structure, &mut touched);
                    }
                }
                EventKind::DamageStructure {
                    structure,
                    amount,
                    by,
                } => {
                    if let Some(j) = self.structures.dense_index(structure) {
                        let h = &mut self.structures.health[j];
                        *h -= amount;
                        if *h <= 0.0 {
                            self.destroy_structure(structure, &mut touched);
                        } else {
                            self.note_hit(&guarded, Target::Structure(structure), by);
                        }
                    }
                }
                EventKind::DestroyStructure { structure } => {
                    self.destroy_structure(structure, &mut touched);
                }
                EventKind::DamageShield { structure, amount } => {
                    if let Some(j) = self.structures.dense_index(structure) {
                        let def = self.structures.stype[j].def().shield;
                        let sh = &mut self.structures.shield[j];
                        if let Some(def) = def
                            && sh.is_up()
                        {
                            sh.absorb(amount, &def);
                        }
                    }
                }
                EventKind::RemoveWreck { wreck } => self.remove_wreck(wreck),
            }
        }
        self.sorted_events = events;
        self.sorted_events.clear();
        self.start_replies(answers);
        self.match_state.settle(self.tick);
        let mut left = crate::bastion::resolve(self);
        left |= crate::brood::resolve(self);
        left |= crate::lattice::resolve(self);
        left |= self.run_transports();
        if left || self.stats.died != died_before || self.stats.structures_removed != removed_before
        {
            self.forget_dead();
        }
        if !touched.is_empty() {
            // Clearance was updated with each change, so spawns above
            // snapped to cells that are open now. The sector graph is
            // rebuilt once for all of the tick's changes.
            touched.sort_unstable();
            touched.dedup();
            self.nav.rebuild_sectors(&touched);
            self.route_cache.clear();
            self.nav_changed(&touched);
        }
        if self.stats.structures_removed != removed_before
            || self.stats.structures_placed != placed_before
        {
            self.rebuild_structure_grid();
        }
        self.drop_empty_factory_groups();
        self.drop_empty_groups();
    }

    /// Lists targetable structures in the structure grid, and shield
    /// generators by their bubbles in the shield grid.
    pub(crate) fn rebuild_structure_grid(&mut self) {
        let s = &self.structures;
        self.structure_grid.rebuild(
            &s.owner,
            |j| s.footprint[j].bounds(),
            |j| s.stype[j].def().targetable(),
        );
        self.shield_grid.rebuild(
            &s.owner,
            |j| {
                let c = s.footprint[j].centre();
                let r = s.stype[j].def().shield.map_or(0.0, |sh| sh.radius);
                (c - Vec2::new(r, r), c + Vec2::new(r, r))
            },
            |j| s.stype[j].def().shield.is_some(),
        );
    }

    fn place_structure(
        &mut self,
        owner: u8,
        stype: StructureTypeId,
        footprint: Footprint,
        complete: bool,
        engineer: Option<UnitHandle>,
        touched: &mut Vec<u32>,
    ) {
        let (cols, rows) = (self.nav.cols(), self.nav.rows());
        if footprint.x0 + footprint.w > cols
            || footprint.y0 + footprint.h > rows
            || self.nav.has_structure(footprint)
        {
            return;
        }
        let t = stype.def();
        let typed = stype != StructureTypeId::BLOCK;
        if typed {
            let Some(pe) = self.economy.player_mut(owner) else {
                return;
            };
            if pe.structures as usize >= STRUCTURE_CAP {
                return;
            }
            pe.structures += 1;
        }
        let id = EntityId(self.next_entity_id);
        self.next_entity_id += 1;
        let (lo, hi) = footprint.bounds();
        let mut z = f32::MIN;
        for p in [
            lo,
            hi,
            Vec2::new(lo.x, hi.y),
            Vec2::new(hi.x, lo.y),
            footprint.centre(),
        ] {
            z = z.max(self.heightmap.sample(p));
        }
        let group = if t.kind.is_factory() {
            self.factory_groups.push(owner)
        } else {
            NO_GROUP
        };
        let (build, health) = if complete {
            (1.0, t.health)
        } else {
            (0.0, SITE_START_HEALTH * t.health)
        };
        let h = self.structures.insert(NewStructure {
            id,
            owner,
            stype,
            footprint,
            z,
            build,
            health,
            group,
        });
        self.stats.structures_placed += 1;
        self.nav.mark_structure(footprint, true);
        self.nav.refresh_clearance(footprint, touched);
        if let Some(i) = engineer.and_then(|e| self.units.dense_index(e)) {
            let w = &mut self.units.work[i];
            if matches!(w.jobs.first(), Some(Job::Build { footprint: f, .. }) if *f == footprint) {
                w.active = crate::engineers::Active::Build(h);
            }
        }
    }

    /// Removes a structure without a wreck.
    fn remove_structure(&mut self, h: StructureHandle, touched: &mut Vec<u32>) {
        let Some(j) = self.structures.dense_index(h) else {
            return;
        };
        let owner = self.structures.owner[j];
        let typed = self.structures.stype[j] != StructureTypeId::BLOCK;
        if let Some(fp) = self.structures.remove(h) {
            if typed && let Some(pe) = self.economy.player_mut(owner) {
                pe.structures -= 1;
            }
            self.stats.structures_removed += 1;
            self.nav.mark_structure(fp, false);
            self.nav.refresh_clearance(fp, touched);
        }
    }

    /// Destroys a structure, leaving a wreck with part of the mass spent
    /// on it.
    fn destroy_structure(&mut self, h: StructureHandle, touched: &mut Vec<u32>) {
        let Some(j) = self.structures.dense_index(h) else {
            return;
        };
        let s = &self.structures;
        let st = s.stype[j];
        let spent = if s.is_complete(j) {
            st.total_mass()
        } else {
            s.build[j] * st.def().mass
        };
        let c = s.footprint[j].centre();
        let pos = c.extend(s.z[j]);
        let id = EntityId(self.next_entity_id);
        self.next_entity_id += 1;
        let source = WreckSource::Structure(st);
        self.add_wreck(id, pos, 0.0, source, spent * WRECK_MASS_FRACTION);
        self.stats.structures_destroyed += 1;
        self.remove_structure(h, touched);
    }

    /// Removes a unit, if it is still alive. A land unit, or an aircraft
    /// on the ground, leaves its wreck on the ground where it died; an
    /// aircraft in flight falls, and leaves its wreck where it lands.
    fn kill(&mut self, unit: UnitHandle) {
        let Some(i) = self.units.dense_index(unit) else {
            return;
        };
        let p = self.units.pos[i];
        let ground = self.heightmap.sample(p.xy());
        let t = self.units.unit_type[i];
        let owner = self.units.owner[i];
        let vel = (p - self.units.prev_pos[i]) / TICK_SECONDS;
        let raiders = crate::brood::split_count(self, owner, t);
        if t.def().is_transport() {
            self.kill_cargo(self.units.id[i], p, vel, self.units.heading[i]);
        }
        if t.def().layer == Layer::Air && p.z - ground >= MIN_FALL_M {
            self.falls.push(Fall::new(
                self.seed,
                self.tick,
                self.units.id[i],
                owner,
                t,
                p,
                vel,
                self.units.heading[i],
                &self.heightmap,
            ));
        } else {
            let id = EntityId(self.next_entity_id);
            self.next_entity_id += 1;
            self.add_wreck(
                id,
                p.xy().extend(ground),
                self.units.heading[i],
                WreckSource::Unit(t),
                t.def().mass * WRECK_MASS_FRACTION - crate::brood::split_mass(raiders),
            );
        }
        if let Some(pe) = self.economy.player_mut(owner) {
            pe.units -= 1;
        }
        if t.is_commander() {
            self.match_state.commander_died(owner, self.tick);
        }
        self.units.remove(unit);
        self.stats.died += 1;
        self.stats.lost[usize::from(owner)] += 1;
        crate::brood::split(self, owner, p.xy(), raiders);
    }

    /// Phase 6: replaces a finished site by the unit it assembles, with
    /// the share of its health that the site has. No land unit is in the
    /// way, as the site blocked its cells until now.
    fn assemble(&mut self, structure: StructureHandle, touched: &mut Vec<u32>) {
        let s = &self.structures;
        let Some(j) = s.dense_index(structure) else {
            return;
        };
        let stype = s.stype[j];
        let Some(unit_type) = stype.def().assembles else {
            return;
        };
        let (owner, footprint) = (s.owner[j], s.footprint[j]);
        // Build steps add up with rounding, so a site never hit may lack a
        // little.
        let share = s.health[j] / stype.def().health;
        let share = if share > 0.999 { 1.0 } else { share };
        self.remove_structure(structure, touched);
        self.drop_build_jobs(owner, stype, footprint);
        let h = self.spawn(owner, unit_type, footprint.centre(), None);
        if let Some(i) = self.units.dense_index(h) {
            self.units.health[i] = share * unit_type.def().health;
        }
        self.stats.produced += 1;
    }

    /// Phase 6: a shot's damage to a unit. A personal shield that is up
    /// takes all of it, even if it drops. Returns the unit's row if it
    /// lives.
    fn hurt(&mut self, unit: UnitHandle, amount: f32) -> Option<usize> {
        let i = self.units.dense_index(unit)?;
        if let Some(def) = &self.units.unit_type[i].def().shield
            && self.units.shield[i].is_up()
        {
            self.units.shield[i].absorb(amount, def);
            return Some(i);
        }
        self.wound(unit, amount)
    }

    /// Phase 6: takes `amount` of health from a unit, if it is still
    /// alive. At zero it dies; otherwise its row is returned.
    fn wound(&mut self, unit: UnitHandle, amount: f32) -> Option<usize> {
        let i = self.units.dense_index(unit)?;
        let h = &mut self.units.health[i];
        *h -= amount;
        if *h <= 0.0 {
            self.kill(unit);
            None
        } else {
            Some(i)
        }
    }

    /// Start of phase 6: each hull whose fall ends in this tick deals its
    /// crash blast and leaves its wreck where it landed, in order of
    /// death.
    fn land_falls(&mut self) {
        if !self.falls.iter().any(|f| f.land_tick <= self.tick) {
            return;
        }
        let falls = std::mem::take(&mut self.falls);
        for f in &falls {
            if f.land_tick <= self.tick {
                self.crash(f);
                let id = EntityId(self.next_entity_id);
                self.next_entity_id += 1;
                let mass = f.unit_type.def().mass * WRECK_MASS_FRACTION;
                let source = WreckSource::Unit(f.unit_type);
                self.add_wreck(id, f.land, f.wreck_heading(), source, mass);
            }
        }
        self.falls = falls;
        let tick = self.tick;
        self.falls.retain(|f| f.land_tick > tick);
    }

    /// After deaths and structure removals: clears every reference to
    /// what is gone. Weapons drop dead targets, units attacking one stop,
    /// homing missiles fly straight on, and attack groups stop following.
    fn forget_dead(&mut self) {
        let Units {
            mv,
            target,
            order,
            combat,
            slots,
            ..
        } = &mut self.units;
        let slots = &*slots;
        let st = &self.structures.slots;
        let alive = |t: Target| match t {
            Target::Unit(h) => slots.resolve(h.index, h.generation).is_some(),
            Target::Structure(h) => st.resolve(h.index, h.generation).is_some(),
        };
        (
            mv.par_iter_mut(),
            target.par_iter_mut(),
            order.par_iter_mut(),
            combat.par_iter_mut(),
        )
            .into_par_iter()
            .with_min_len(1_024)
            .for_each(|(mv, target, order, combat)| {
                for w in &mut combat.weapons {
                    if w.target.is_some_and(|h| !alive(h)) {
                        w.target = None;
                        w.beam = 0;
                    }
                }
                if let Order::Attack(h) | Order::Guard(h) = *order
                    && !alive(h)
                {
                    *order = Order::Move;
                    *target = None;
                    *mv = MoveState::IDLE;
                    combat.engaged = false;
                }
            });
        for c in &mut self.structures.combat {
            for w in &mut c.weapons {
                if w.target.is_some_and(|h| !alive(h)) {
                    w.target = None;
                    w.beam = 0;
                }
            }
        }
        self.projectiles
            .target
            .par_iter_mut()
            .with_min_len(1_024)
            .for_each(|t| {
                if t.is_some_and(|h| !alive(h)) {
                    *t = None;
                }
            });
        for g in &mut self.groups.list {
            if g.attack.is_some_and(|h| !alive(h)) {
                g.attack = None;
            }
            if g.guard.is_some_and(|h| !alive(h)) {
                g.guard = None;
                g.hit = None;
            }
        }
    }

    /// Phase 2: an attack group's goal follows its target unit when the
    /// unit has moved away from it and the group's owner still detects it,
    /// and its members replan.
    fn follow_attack_targets(&mut self) {
        let tick = self.tick;
        let mut moved: Vec<(u32, Vec2)> = Vec::new();
        for g in &mut self.groups.list {
            let Some(j) = g
                .attack
                .and_then(Target::unit)
                .and_then(|h| self.units.dense_index(h))
            else {
                continue;
            };
            if !(tick + g.id).is_multiple_of(ATTACK_FOLLOW_PERIOD) {
                continue;
            }
            let p = self.units.pos[j].xy();
            if self.intel.flags(g.owner, p) == 0 {
                continue;
            }
            if (p - g.goal).length_squared() > ATTACK_FOLLOW_M * ATTACK_FOLLOW_M {
                g.goal = p;
                g.routes.clear();
                moved.push((g.id, p));
            }
        }
        if moved.is_empty() {
            return;
        }
        // Groups are sorted by ID, so `moved` is too.
        let u = &mut self.units;
        for i in 0..u.len() {
            let Ok(k) = moved.binary_search_by_key(&u.mv[i].group, |m| m.0) else {
                continue;
            };
            let goal = moved[k].1;
            u.target[i] = Some(goal);
            let t = u.unit_type[i].def();
            if t.layer == Layer::Land {
                let cell = self.nav.cell_at(goal);
                u.dest[i] = match self
                    .nav
                    .nearest_passable(cell, t.clearance, SLOT_SNAP_RADIUS)
                {
                    Some(c) if !self.nav.passable(cell, t.clearance) => self.nav.cell_centre(c),
                    _ => goal,
                };
                let m = &mut u.mv[i];
                m.route = NO_ROUTE;
                m.step = 0;
                m.flags = move_flags::NEED_ROUTE;
            } else {
                u.dest[i] = goal;
            }
        }
    }

    pub(crate) fn spawn(
        &mut self,
        owner: u8,
        unit_type: UnitTypeId,
        pos: Vec2,
        rally: Option<Vec2>,
    ) -> UnitHandle {
        let id = EntityId(self.next_entity_id);
        self.next_entity_id += 1;
        let t = unit_type.def();
        let track = t
            .rail_bound
            .then(|| crate::lattice::gun::berth(self, owner, pos))
            .flatten();
        let mut pos = track.unwrap_or(pos);
        let z = match t.layer {
            Layer::Land => {
                let cell = self.nav.cell_at(pos);
                if track.is_none()
                    && !self.nav.passable(cell, t.clearance)
                    && let Some(c) = self.nav.nearest_passable(cell, t.clearance, SNAP_RADIUS)
                {
                    pos = self.nav.cell_centre(c);
                }
                self.heightmap.sample(pos)
            }
            Layer::Air => self.heightmap.sample(pos) + t.altitude,
        };
        let h = self.units.insert(NewUnit {
            id,
            owner,
            unit_type,
            pos: pos.extend(z),
            heading: 0.0,
        });
        self.stats.spawned += 1;
        if let Some(pe) = self.economy.player_mut(owner) {
            pe.units += 1;
        }
        if unit_type.is_commander() {
            self.match_state.commander_spawned(owner);
        }
        if t.rail_bound {
            crate::lattice::gun::spawned(self, id, h);
        }
        if let Some(r) = rally {
            // A rally point at a ferry's pick-up sends boardable units to
            // the ferry.
            let ferry = (t.cargo_slots() > 0)
                .then(|| self.ferry_near(owner, r))
                .flatten();
            match (ferry, self.units.dense_index(h)) {
                (Some(pickup), Some(i)) => self.send_to_ferry(&[i], pickup),
                _ => self.order_units(owner, &[h], r, Order::Move, None),
            }
        }
        h
    }

    /// After structures change: drop flow fields over the changed sectors,
    /// replan the routes that pass through them or next to them, and the
    /// routes that found no way or fell short of their goal, and move land
    /// units off cells they can no longer stand in. Units heading straight
    /// for their slot check their line again if it crosses a changed
    /// sector.
    fn nav_changed(&mut self, touched: &[u32]) {
        self.flow_cache.invalidate(touched);
        // Neighbours share the changed sectors' edges, so their portals
        // may have changed too.
        let (sc, sr) = (self.nav.sector_cols(), self.nav.sector_rows());
        let mut affected: Vec<u32> = Vec::with_capacity(touched.len() * 5);
        for &t in touched {
            let (x, y) = (t % sc, t / sc);
            affected.push(t);
            if x > 0 {
                affected.push(t - 1);
            }
            if x + 1 < sc {
                affected.push(t + 1);
            }
            if y > 0 {
                affected.push(t - sc);
            }
            if y + 1 < sr {
                affected.push(t + sc);
            }
        }
        affected.sort_unstable();
        affected.dedup();
        let hit = |s: u32| affected.binary_search(&s).is_ok();
        // Per group: old route index -> new index, or NO_ROUTE if dropped.
        let mut remaps: Vec<Vec<u16>> = Vec::with_capacity(self.groups.list.len());
        for g in &mut self.groups.list {
            let goal = g.goal;
            let mut map = Vec::with_capacity(g.routes.len());
            let mut k = 0u16;
            g.routes.retain(|r| {
                let stale = match &r.path {
                    None => true,
                    Some(p) => {
                        p.goal != goal || hit(r.sector) || p.steps.iter().any(|s| hit(s.sector))
                    }
                };
                if stale {
                    map.push(NO_ROUTE);
                } else {
                    map.push(k);
                    k += 1;
                }
                !stale
            });
            remaps.push(map);
        }
        self.marches_replan(&remaps);
        let rects: Vec<(Vec2, Vec2)> = touched
            .iter()
            .map(|&t| {
                let r = self.nav.sector_rect(t);
                let lo = Vec2::new(r.x0 as f32, r.y0 as f32) * CELL_M;
                let hi = Vec2::new((r.x0 + r.w) as f32, (r.y0 + r.h) as f32) * CELL_M;
                (lo, hi)
            })
            .collect();
        let u = &mut self.units;
        for i in 0..u.len() {
            let t = u.unit_type[i].def();
            if t.layer != Layer::Land {
                continue;
            }
            if u.target[i].is_some() {
                let m = &mut u.mv[i];
                if m.route != NO_ROUTE {
                    let gi = self
                        .groups
                        .list
                        .binary_search_by_key(&m.group, |g| g.id)
                        .ok();
                    m.route = gi
                        .and_then(|g| remaps[g].get(usize::from(m.route)).copied())
                        .unwrap_or(NO_ROUTE);
                }
                let replan = if m.has(move_flags::NEED_ROUTE) {
                    false
                } else if m.has(move_flags::DIRECT) {
                    let (a, b) = (u.pos[i].xy(), u.dest[i]);
                    let lo = Vec2::new(a.x.min(b.x), a.y.min(b.y));
                    let hi = Vec2::new(a.x.max(b.x), a.y.max(b.y));
                    rects.iter().any(|&(rl, rh)| {
                        lo.x <= rh.x && rl.x <= hi.x && lo.y <= rh.y && rl.y <= hi.y
                    })
                } else {
                    m.route == NO_ROUTE
                };
                if replan {
                    m.route = NO_ROUTE;
                    m.step = 0;
                    m.flags = move_flags::NEED_ROUTE;
                }
            }
            let p = u.pos[i].xy();
            let cell = self.nav.cell_at(p);
            if !t.rail_bound
                && !self.nav.passable(cell, t.clearance)
                && let Some(c) = self.nav.nearest_passable(cell, t.clearance, SNAP_RADIUS)
            {
                let q = self.nav.cell_centre(c);
                u.pos[i] = q.extend(self.heightmap.sample(q));
                if u.target[i].is_some() {
                    let m = &mut u.mv[i];
                    m.route = NO_ROUTE;
                    m.step = 0;
                    m.flags = move_flags::NEED_ROUTE;
                }
            }
        }
    }

    /// Drops groups that no unit refers to any more.
    fn drop_empty_groups(&mut self) {
        let list = &mut self.groups.list;
        if list.is_empty() {
            return;
        }
        let mut live = vec![false; list.len()];
        for m in &self.units.mv {
            if m.group != NO_GROUP
                && let Ok(i) = list.binary_search_by_key(&m.group, |g| g.id)
            {
                live[i] = true;
            }
        }
        let mut k = 0;
        list.retain(|_| {
            k += 1;
            live[k - 1]
        });
    }

    /// Drops factory groups that no factory belongs to any more.
    fn drop_empty_factory_groups(&mut self) {
        let fg = &mut self.factory_groups;
        if fg.is_empty() {
            return;
        }
        let mut live = vec![false; fg.len()];
        for f in &self.structures.factory {
            if f.group != NO_GROUP
                && let Ok(i) = fg.list.binary_search_by_key(&f.group, |g| g.id)
            {
                live[i] = true;
            }
        }
        fg.retain_live(&live);
    }

    /// Phase 8: a 64-bit hash of the whole state, column by column. The
    /// heightmap enters through its digest, computed once at load. The
    /// command log is input, not state, so it is left out, as are the
    /// navigation grid, spatial grid and flow-field cache, which are
    /// derived from the state.
    pub fn state_hash(&self) -> u64 {
        let mut h = StateHasher::new();
        h.write_u64(self.seed);
        h.write_u32(self.tick);
        h.write_u64(self.heightmap.digest());
        h.write_u64(self.next_entity_id);
        h.write_u64(self.stats.spawned);
        h.write_u64(self.stats.died);
        h.write_u64(self.stats.structures_placed);
        h.write_u64(self.stats.structures_removed);
        h.write_u64(self.stats.structures_destroyed);
        h.write_u64(self.stats.wrecks_created);
        h.write_u64(self.stats.wrecks_removed);
        h.write_u64(self.stats.produced);
        h.write_u64(self.stats.shots);
        h.write_u64(self.stats.shots_done);
        for &n in &self.stats.lost {
            h.write_u64(n);
        }
        h.write_u64(self.events.len() as u64);
        self.units.hash_into(&mut h);
        self.structures.hash_into(&mut h);
        self.groups.hash_into(&mut h);
        self.projectiles.hash_into(&mut h);
        self.wrecks.hash_into(&mut h);
        h.write_column(&self.falls, |h, f| f.hash_into(h));
        self.transports.hash_into(&mut h);
        self.economy.hash_into(&mut h);
        self.factory_groups.hash_into(&mut h);
        self.intel.hash_into(&mut h);
        self.match_state.hash_into(&mut h);
        self.factions.hash_into(&mut h);
        self.bastion.hash_into(&mut h);
        self.brood.hash_into(&mut h);
        self.lattice.hash_into(&mut h);
        h.finish()
    }

    /// Checks the invariants the fuzz tests rely on: storage consistency,
    /// finite positions inside the map, counts, structures on the
    /// navigation grid, move states, land units only on cells they may
    /// stand in, health in range, no reference to a dead unit, projectile
    /// counts and ages within bounds, wreck mass within bounds, stores
    /// within their caps, build progress in range, and unit and structure
    /// counts within the caps.
    pub fn check_invariants(&self) -> Result<(), String> {
        self.units.check_invariants()?;
        self.structures.check_invariants()?;
        self.projectiles.check_invariants()?;
        self.wrecks.check_invariants()?;
        self.wreck_grid.check(&self.wrecks)?;
        self.economy.check_invariants()?;
        self.factory_groups.check_invariants()?;
        self.intel.check_invariants()?;
        self.check_combat()?;
        self.check_economy()?;
        self.check_match()?;
        self.check_transports()?;
        crate::brood::validate(self)?;
        let extent = self.heightmap.extent();
        let max_z = f32::from(u16::MAX) * METRES_PER_UNIT;
        let inside = |p: Vec3| {
            p.is_finite()
                && (0.0..=extent.x).contains(&p.x)
                && (0.0..=extent.y).contains(&p.y)
                && (0.0..=max_z).contains(&p.z)
        };
        let in_map = |t: Vec2| t.is_finite() && t == self.heightmap.clamp(t);
        let u = &self.units;
        for i in 0..u.len() {
            let (p, q) = (u.pos[i], u.prev_pos[i]);
            if !inside(p) || !inside(q) {
                return Err(format!("row {i} at {p:?} (was {q:?}) is outside the map"));
            }
            if u.target[i].is_some_and(|t| !in_map(t)) || !in_map(u.dest[i]) {
                return Err(format!(
                    "row {i} has target {:?}, destination {:?}, outside the map",
                    u.target[i], u.dest[i]
                ));
            }
            let m = &u.mv[i];
            let waiting = m.has(move_flags::WAITING);
            let ok = match u.target[i] {
                Some(_) => m.group != NO_GROUP && !waiting,
                None => (m.group != NO_GROUP) == waiting,
            };
            if !ok {
                return Err(format!("row {i}: target {:?} but {m:?}", u.target[i]));
            }
            if m.group != NO_GROUP {
                let Some(g) = self.groups.get(m.group) else {
                    return Err(format!("row {i} is in missing group {}", m.group));
                };
                if m.route != NO_ROUTE && usize::from(m.route) >= g.routes.len() {
                    return Err(format!(
                        "row {i} has route {} of {}",
                        m.route,
                        g.routes.len()
                    ));
                }
            }
            let t = u.unit_type[i].def();
            if let Some(f) = u.fight[i]
                && (t.layer != Layer::Air || t.weapons.is_empty() || !in_map(f.from))
            {
                return Err(format!("row {i} ({}) has {f:?}", t.name));
            }
            let ground = self.heightmap.sample(p.xy());
            match t.layer {
                Layer::Land => {
                    let cell = self.nav.cell_at(p.xy());
                    if !t.rail_bound
                        && !self.nav.passable(cell, t.clearance)
                        && self
                            .nav
                            .nearest_passable(cell, t.clearance, SNAP_RADIUS)
                            .is_some()
                    {
                        return Err(format!(
                            "row {i} ({}) stands at {p:?}, in cell {cell} of clearance {}",
                            t.name,
                            self.nav.clearance(cell)
                        ));
                    }
                    if p.z != ground {
                        return Err(format!("row {i} at {p:?} is off the ground ({ground})"));
                    }
                }
                Layer::Air => {
                    if p.z < ground {
                        return Err(format!("aircraft row {i} at {p:?} is below ground"));
                    }
                }
            }
        }
        let merged = self.brood.merged.iter().sum::<u64>();
        let expected = (self.stats.spawned - self.stats.died).saturating_sub(merged);
        let carried = self.transports.passengers() + self.lattice.riders().count();
        if (u.len() + carried) as u64 != expected {
            return Err(format!(
                "{} units and {carried} carried, but {} spawned, {} died and {merged} fused",
                u.len(),
                self.stats.spawned,
                self.stats.died
            ));
        }
        if self.stats.lost.iter().sum::<u64>() != self.stats.died {
            return Err(format!("losses do not sum to deaths: {:?}", self.stats));
        }
        if self.wrecks.len() as u64 != self.stats.wrecks_created - self.stats.wrecks_removed {
            return Err(format!(
                "{} wrecks, but stats say {:?}",
                self.wrecks.len(),
                self.stats
            ));
        }
        // A falling aircraft has died, and leaves its wreck when it lands.
        let falling = self.falls.len() as u64;
        if self.stats.wrecks_created + falling != self.stats.died + self.stats.structures_destroyed
        {
            return Err(format!(
                "wrecks created and {falling} falling do not match deaths: {:?}",
                self.stats
            ));
        }
        for f in &self.falls {
            f.check()?;
            if f.land_tick < self.tick || f.tick >= self.tick || !inside(f.land) {
                return Err(format!("fall at tick {} is not valid: {f:?}", self.tick));
            }
        }
        let s = &self.structures;
        if s.len() as u64 != self.stats.structures_placed - self.stats.structures_removed {
            return Err(format!(
                "{} structures, but stats say {:?}",
                s.len(),
                self.stats
            ));
        }
        let mut area = 0u64;
        for fp in s.footprints() {
            area += u64::from(fp.w) * u64::from(fp.h);
            for y in fp.y0..fp.y0 + fp.h {
                for x in fp.x0..fp.x0 + fp.w {
                    if !self.nav.is_blocked(y * self.nav.cols() + x) {
                        return Err(format!("structure {fp:?} leaves cell ({x}, {y}) open"));
                    }
                }
            }
        }
        let marked = (0..self.nav.cols() * self.nav.rows())
            .filter(|&c| self.nav.flags(c) & crate::nav::cell_flags::STRUCTURE != 0)
            .count() as u64;
        if marked != area {
            return Err(format!(
                "{marked} structure cells, but footprints cover {area}"
            ));
        }
        Ok(())
    }

    /// Per-player counts and caps, factory groups and engineers' jobs.
    fn check_economy(&self) -> Result<(), String> {
        let mut units = [0u32; MAX_PLAYERS];
        let carried = self
            .transports
            .as_slice()
            .iter()
            .flat_map(|e| e.cargo.iter().map(move |_| e.owner))
            .chain(self.lattice.riders().map(|r| r.0));
        for o in self.units.owner.iter().copied().chain(carried) {
            if let Some(c) = units.get_mut(usize::from(o)) {
                *c += 1;
            }
        }
        let mut structures = [0u32; MAX_PLAYERS];
        let s = &self.structures;
        for j in 0..s.len() {
            if s.stype[j] == StructureTypeId::BLOCK {
                continue;
            }
            let Some(c) = structures.get_mut(usize::from(s.owner[j])) else {
                return Err(format!("structure {j} has owner {}", s.owner[j]));
            };
            *c += 1;
            let g = s.factory[j].group;
            if g != NO_GROUP {
                match self.factory_groups.get(g) {
                    None => return Err(format!("factory {j} is in missing group {g}")),
                    Some(fg) if fg.owner != s.owner[j] => {
                        return Err(format!("factory {j} is in player {}'s group", fg.owner));
                    }
                    _ => {}
                }
            }
        }
        for p in 0..MAX_PLAYERS {
            let pe = &self.economy.players[p];
            if pe.units != units[p] || pe.structures != structures[p] {
                return Err(format!(
                    "player {p} counts {} units and {} structures, but has {} and {}",
                    pe.units, pe.structures, units[p], structures[p]
                ));
            }
            if structures[p] as usize > STRUCTURE_CAP {
                return Err(format!("player {p} has {} structures", structures[p]));
            }
        }
        for (i, w) in self.units.work.iter().enumerate() {
            let t = self.units.unit_type[i].def();
            if !t.is_engineer() && (*w != Default::default()) {
                return Err(format!("row {i} ({}) has engineer work", t.name));
            }
            if w.jobs.len() > crate::engineers::MAX_JOBS {
                return Err(format!("row {i} holds {} jobs", w.jobs.len()));
            }
            for j in &w.jobs {
                if let Job::Build { stype, .. } = j
                    && stype.get().is_none_or(|d| !d.buildable || d.tier > t.tier)
                {
                    return Err(format!("row {i} ({}) builds {stype:?}", t.name));
                }
            }
        }
        Ok(())
    }

    fn check_combat(&self) -> Result<(), String> {
        let u = &self.units;
        let st = &self.structures;
        let alive = |t: Target| match t {
            Target::Unit(h) => u.dense_index(h).is_some(),
            Target::Structure(h) => st.dense_index(h).is_some(),
        };
        for i in 0..u.len() {
            let t = u.unit_type[i].def();
            let h = u.health[i];
            if !(h > 0.0 && h <= t.health) {
                return Err(format!(
                    "row {i} ({}) has health {h} of {}",
                    t.name, t.health
                ));
            }
            let c = &u.combat[i];
            for (k, w) in c.weapons.iter().enumerate() {
                if k >= t.weapons.len() && *w != Default::default() {
                    return Err(format!("row {i} uses weapon slot {k} it lacks"));
                }
                if w.target.is_some_and(|h| !alive(h)) {
                    return Err(format!("row {i} weapon {k} aims at a dead target"));
                }
                if let Some(def) = t.weapons.get(k)
                    && w.reload > def.reload_ticks()
                {
                    return Err(format!("row {i} weapon {k} reload {}", w.reload));
                }
            }
            if let Order::Attack(h) = u.order[i] {
                if !alive(h) {
                    return Err(format!("row {i} attacks a dead target"));
                }
                if u.target[i].is_none() && !u.unit_type[i].def().rail_bound {
                    return Err(format!("row {i} attacks without a move order"));
                }
            }
            if let Order::Guard(h) = u.order[i] {
                let guarding = self
                    .groups
                    .get(u.mv[i].group)
                    .is_some_and(|g| g.guard == Some(h));
                if !alive(h) || !guarding {
                    return Err(format!("row {i} guards {h:?} outside a guard group"));
                }
            }
        }
        if self
            .projectiles
            .targets()
            .iter()
            .flatten()
            .any(|&h| !alive(h))
        {
            return Err("a projectile homes on a dead target".into());
        }
        let lost = |g: &&Group| g.march.as_ref().is_some_and(|m| !m.is_sane(g, &self.nav));
        if let Some(g) = self.groups.list.iter().find(lost) {
            return Err(format!("group {} marches with {:?}", g.id, g.march));
        }
        if let Some(g) = self
            .groups
            .list
            .iter()
            .find(|g| g.attack.is_some_and(|h| !alive(h)))
        {
            return Err(format!("group {} follows a dead target", g.id));
        }
        if let Some(g) = self
            .groups
            .list
            .iter()
            .find(|g| g.guard.is_some_and(|h| !alive(h)))
        {
            return Err(format!("group {} guards a dead target", g.id));
        }
        for j in 0..st.len() {
            let t = st.stype[j].def();
            for (k, w) in st.combat[j].weapons.iter().enumerate() {
                if k >= t.weapons.len() && *w != Default::default() {
                    return Err(format!("structure {j} uses weapon slot {k} it lacks"));
                }
                if w.target.is_some_and(|h| !alive(h)) {
                    return Err(format!("structure {j} weapon {k} aims at a dead target"));
                }
            }
        }
        let p = &self.projectiles;
        if p.len() as u64 != self.stats.shots - self.stats.shots_done {
            return Err(format!(
                "{} projectiles, but stats say {:?}",
                p.len(),
                self.stats
            ));
        }
        // Each weapon has at most lifetime / reload shots in flight, with a
        // structure's reload at its shortest under a power grid, and a
        // unit's shots outlive it by at most that lifetime.
        let per_unit = UNIT_TYPES
            .iter()
            .map(|t| {
                t.weapons
                    .iter()
                    .map(|w| u64::from(lifetime_ticks(w).div_ceil(w.reload_ticks()) + 1))
                    .sum::<u64>()
            })
            .max()
            .unwrap_or(0);
        let per_structure = STRUCTURE_TYPES
            .iter()
            .map(|t| {
                t.weapons
                    .iter()
                    .map(|w| {
                        u64::from(
                            lifetime_ticks(w)
                                .div_ceil(crate::bastion::fastest_reload(w.reload_ticks()))
                                + 1,
                        )
                    })
                    .sum::<u64>()
            })
            .max()
            .unwrap_or(0);
        let bound = per_unit * self.stats.spawned + per_structure * self.stats.structures_placed;
        if p.len() as u64 > bound {
            return Err(format!(
                "{} projectiles from {} units and {} structures",
                p.len(),
                self.stats.spawned,
                self.stats.structures_placed
            ));
        }
        Ok(())
    }
}

/// The direction from `from` to `to`, in radians, or `fallback` if they
/// are the same point.
pub(crate) fn heading_to(from: Vec2, to: Vec2, fallback: f32) -> f32 {
    let d = to - from;
    if d.length_squared() > 0.0 {
        libm::atan2f(d.y, d.x)
    } else {
        fallback
    }
}

/// The gap left between formation slots in a layer, beyond the members'
/// size.
pub(crate) fn gap(layer: Layer) -> f32 {
    match layer {
        Layer::Land => LAND_GAP_M,
        Layer::Air => AIR_GAP_M,
    }
}

/// The footprint of a structure of `size` metres centred on `pos`, in
/// whole cells and inside the map.
fn footprint_at(nav: &NavGrid, heightmap: &Heightmap, pos: Vec2, size: Vec2) -> Footprint {
    let (cols, rows) = (nav.cols(), nav.rows());
    // `as` saturates, so negative sizes give 0 before the clamp.
    let cells = |m: f32, limit: u32| {
        ((m / CELL_M + 0.5) as u32)
            .clamp(1, MAX_STRUCTURE_CELLS)
            .min(limit)
    };
    let w = cells(size.x, cols);
    let h = cells(size.y, rows);
    let p = heightmap.clamp(pos) / CELL_M;
    let x0 = ((p.x - w as f32 * 0.5 + 0.5).max(0.0) as u32).min(cols - w);
    let y0 = ((p.y - h as f32 * 0.5 + 0.5).max(0.0) as u32).min(rows - h);
    Footprint { x0, y0, w, h }
}

/// The footprint of a structure of a type centred on `pos`, by the rules
/// that need only public data: inside the map, on open terrain, an
/// extractor snapped to a deposit and nothing else over one. Structures
/// already on the map and the structure cap are left to the caller;
/// [`Sim::check_site`] adds them. `nav` supplies the terrain flags, so a
/// grid built from the heightmap alone gives the same answer as the
/// simulation's own.
pub fn site_footprint(
    nav: &NavGrid,
    heightmap: &Heightmap,
    map_info: &MapInfo,
    stype: StructureTypeId,
    pos: Vec2,
) -> Option<Footprint> {
    let t = stype.get()?;
    if !pos.is_finite() {
        return None;
    }
    let extractor = t.kind == StructureKind::MassExtractor;
    let footprint = if extractor {
        let d = map_info.deposit_near(pos, DEPOSIT_SNAP_M)?;
        MapInfo::deposit_footprint(d)?
    } else {
        let size = Vec2::new(t.size_m(), t.size_m());
        let fp = footprint_at(nav, heightmap, pos, size);
        if fp.w != t.cells || fp.h != t.cells {
            return None;
        }
        fp
    };
    let (cols, rows) = (nav.cols(), nav.rows());
    if footprint.x0 + footprint.w > cols || footprint.y0 + footprint.h > rows {
        return None;
    }
    for y in footprint.y0..footprint.y0 + footprint.h {
        for x in footprint.x0..footprint.x0 + footprint.w {
            if nav.flags(y * cols + x) & crate::nav::cell_flags::TERRAIN != 0 {
                return None;
            }
        }
    }
    if !extractor
        && map_info
            .deposits
            .iter()
            .filter_map(|&d| MapInfo::deposit_footprint(d))
            .any(|d| d.overlaps(&footprint))
    {
        return None;
    }
    Some(footprint)
}
