//! The simulation state and its tick loop.

use std::sync::Arc;
use std::time::{Duration, Instant};

use rayon::prelude::*;

use crate::combat::{Beam, Impact};
use crate::commands::{Command, CommandKind, CommandLog, LateCommand};
use crate::events::{Event, EventKind, EventQueue};
use crate::groups::{Groups, formation};
use crate::hash::StateHasher;
use crate::heightmap::{Heightmap, METRES_PER_UNIT};
use crate::math::{Vec2, Vec3};
use crate::movement::{AIR_GAP_M, CRUISE_ALTITUDE_M, FlowCache, LAND_GAP_M, Scratch};
use crate::nav::{CELL_M, NavGrid, SNAP_RADIUS};
use crate::projectiles::{Projectiles, lifetime_ticks};
use crate::spatial::SpatialGrid;
use crate::structures::{Footprint, Structures};
use crate::unit_types::{Layer, UNIT_TYPES, UnitTypeId};
use crate::units::{
    EntityId, MoveState, NO_GROUP, NO_ROUTE, NewUnit, Order, UnitHandle, Units, move_flags,
};
use crate::wrecks::Wrecks;

/// Ticks per second.
pub const TICK_RATE_HZ: u32 = 10;

/// Simulated time per tick, in seconds.
pub const TICK_SECONDS: f32 = 1.0 / TICK_RATE_HZ as f32;

/// Largest structure side, in navigation cells.
pub const MAX_STRUCTURE_CELLS: u32 = 32;

/// How far a formation slot may move to find a cell its unit can stand
/// in, in cells.
const SLOT_SNAP_RADIUS: u32 = 8;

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
    /// Projectiles created.
    pub shots: u64,
    /// Projectiles that hit something, left the map or ran out of reach.
    pub shots_done: u64,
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
    /// Phase 2: checking and acquiring targets.
    pub targeting: Duration,
    /// Phase 3: steering and moving every unit.
    pub movement: Duration,
    /// Phase 4: weapons fire, with instant hits.
    pub weapons: Duration,
    /// Phase 5: projectile flight and hit tests.
    pub projectiles: Duration,
    /// Phase 6: events, deaths, wrecks, new projectiles, structure changes
    /// and group clean-up.
    pub events: Duration,
    /// Phase 8: the state hash.
    pub hash: Duration,
}

impl PhaseTimings {
    pub const COUNT: usize = 10;
    pub const NAMES: [&'static str; Self::COUNT] = [
        "commands",
        "spatial",
        "paths",
        "flow",
        "targeting",
        "movement",
        "weapons",
        "projectiles",
        "events",
        "hash",
    ];

    pub fn as_array(&self) -> [Duration; Self::COUNT] {
        [
            self.commands,
            self.spatial,
            self.paths,
            self.flow,
            self.targeting,
            self.movement,
            self.weapons,
            self.projectiles,
            self.events,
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
    log: CommandLog,
    pub(crate) events: EventQueue,
    /// Scratch space for phase 6, kept to reuse its allocation.
    sorted_events: Vec<Event>,
    next_entity_id: u64,
    stats: Stats,

    // Derived data, rebuilt from the state above and left out of the hash.
    pub(crate) nav: NavGrid,
    pub(crate) spatial: SpatialGrid,
    pub(crate) flow_cache: FlowCache,
    pub(crate) scratch: Scratch,
    /// Rows of projectiles that finished in phase 5, sorted.
    pub(crate) finished_projectiles: Vec<u32>,
    /// Beams and impacts of the last tick, for the client.
    pub(crate) beams: Vec<Beam>,
    pub(crate) impacts: Vec<Impact>,
    timings: PhaseTimings,
}

impl Sim {
    pub fn new(seed: u64, heightmap: Arc<Heightmap>) -> Self {
        let nav = NavGrid::new(&heightmap);
        let spatial = SpatialGrid::new(heightmap.extent());
        Self {
            seed,
            tick: 0,
            heightmap,
            units: Units::new(),
            structures: Structures::new(),
            groups: Groups::default(),
            projectiles: Projectiles::default(),
            wrecks: Wrecks::new(),
            log: CommandLog::new(),
            events: EventQueue::new(),
            sorted_events: Vec::new(),
            next_entity_id: 0,
            stats: Stats::default(),
            nav,
            spatial,
            flow_cache: FlowCache::default(),
            scratch: Scratch::default(),
            finished_projectiles: Vec::new(),
            beams: Vec::new(),
            impacts: Vec::new(),
            timings: PhaseTimings::default(),
        }
    }

    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// The next tick to run. Equals the number of ticks run so far.
    pub fn current_tick(&self) -> u32 {
        self.tick
    }

    pub fn heightmap(&self) -> &Heightmap {
        &self.heightmap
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

    pub fn wrecks(&self) -> &Wrecks {
        &self.wrecks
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
        self.follow_attack_targets();
        self.plan_routes();
        timings.paths = lap();
        self.prepare_flow();
        timings.flow = lap();
        self.acquire_targets();
        timings.targeting = lap();
        self.move_units(); // Phase 3.
        timings.movement = lap();
        self.fire_weapons(); // Phase 4.
        timings.weapons = lap();
        self.fly_projectiles(); // Phase 5.
        timings.projectiles = lap();
        self.resolve_events(); // Phase 6.
        timings.events = lap();
        // Phase 7, the economy, comes in M5.
        let hash = self.state_hash(); // Phase 8.
        timings.hash = lap();
        self.timings = timings;
        self.tick += 1;
        hash
    }

    /// Phase 1: applies this tick's commands in log order. Orders take
    /// effect at once; spawns, deaths and structure changes are queued for
    /// phase 6.
    fn apply_commands(&mut self) {
        let mut seq = 0u32;
        let mut queue = |events: &mut EventQueue, target: EntityId, kind: EventKind| {
            events.push(Event {
                target,
                source: EntityId::NONE,
                seq,
                kind,
            });
            seq += 1;
        };
        let log = std::mem::take(&mut self.log);
        for cmd in log.for_tick(self.tick) {
            match &cmd.kind {
                CommandKind::Move { units, target } => {
                    self.order_units(cmd.player, units, *target, Order::Move, None);
                }
                CommandKind::AttackMove { units, target } => {
                    self.order_units(cmd.player, units, *target, Order::AttackMove, None);
                }
                CommandKind::Attack { units, target } => {
                    let Some(j) = self.units.dense_index(*target) else {
                        continue;
                    };
                    if self.units.owner[j] == cmd.player {
                        continue;
                    }
                    let goal = self.units.pos[j].xy();
                    let order = Order::Attack(*target);
                    self.order_units(cmd.player, units, goal, order, Some(*target));
                }
                CommandKind::DebugSpawn { pos, unit_type } => {
                    if !pos.is_finite() || unit_type.get().is_none() {
                        continue;
                    }
                    let kind = EventKind::Spawn {
                        owner: cmd.player,
                        unit_type: *unit_type,
                        pos: self.heightmap.clamp(*pos),
                    };
                    queue(&mut self.events, EntityId::NONE, kind);
                }
                CommandKind::DebugKill { units } => {
                    for &h in units {
                        if let Some(i) = self.units.dense_index(h)
                            && self.units.owner[i] == cmd.player
                        {
                            let target = self.units.id[i];
                            queue(&mut self.events, target, EventKind::Death { unit: h });
                        }
                    }
                }
                CommandKind::DebugPlaceStructure { pos, size } => {
                    if !pos.is_finite() || !size.is_finite() {
                        continue;
                    }
                    let footprint = self.footprint(*pos, *size);
                    let kind = EventKind::PlaceStructure {
                        owner: cmd.player,
                        footprint,
                    };
                    queue(&mut self.events, EntityId::NONE, kind);
                }
                CommandKind::DebugRemoveStructure { structures } => {
                    for &h in structures {
                        if let Some(i) = self.structures.dense_index(h)
                            && self.structures.owner[i] == cmd.player
                        {
                            let target = self.structures.id[i];
                            let kind = EventKind::RemoveStructure { structure: h };
                            queue(&mut self.events, target, kind);
                        }
                    }
                }
            }
        }
        self.log = log;
    }

    /// The footprint of a structure of `size` metres centred on `pos`,
    /// in whole cells and inside the map.
    fn footprint(&self, pos: Vec2, size: Vec2) -> Footprint {
        let (cols, rows) = (self.nav.cols(), self.nav.rows());
        // `as` saturates, so negative sizes give 0 before the clamp.
        let cells = |m: f32, limit: u32| {
            ((m / CELL_M + 0.5) as u32)
                .clamp(1, MAX_STRUCTURE_CELLS)
                .min(limit)
        };
        let w = cells(size.x, cols);
        let h = cells(size.y, rows);
        let p = self.heightmap.clamp(pos) / CELL_M;
        let x0 = ((p.x - w as f32 * 0.5 + 0.5).max(0.0) as u32).min(cols - w);
        let y0 = ((p.y - h as f32 * 0.5 + 0.5).max(0.0) as u32).min(rows - h);
        Footprint { x0, y0, w, h }
    }

    /// Orders a player's units to a point: one group per layer.
    fn order_units(
        &mut self,
        player: u8,
        units: &[UnitHandle],
        target: Vec2,
        order: Order,
        attack: Option<UnitHandle>,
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
        for layer in [Layer::Land, Layer::Air] {
            let members: Vec<usize> = rows
                .iter()
                .copied()
                .filter(|&i| self.units.unit_type[i].def().layer == layer)
                .collect();
            if !members.is_empty() {
                self.order_group(layer, &members, target, order, attack);
            }
        }
    }

    /// Gives one layer's units of an order a group, formation slots and a
    /// fresh move state.
    fn order_group(
        &mut self,
        layer: Layer,
        rows: &[usize],
        goal: Vec2,
        order: Order,
        attack: Option<UnitHandle>,
    ) {
        let u = &mut self.units;
        let mut centre = Vec2::ZERO;
        let mut speed = f32::INFINITY;
        let mut radius = 0.0f32;
        for &i in rows {
            centre += u.pos[i].xy();
            let t = u.unit_type[i].def();
            speed = speed.min(t.max_speed);
            radius = radius.max(t.radius);
        }
        let centre = centre / rows.len() as f32;
        let to_goal = goal - centre;
        let heading = libm::atan2f(to_goal.y, to_goal.x);
        let gap = match layer {
            Layer::Land => LAND_GAP_M,
            Layer::Air => AIR_GAP_M,
        };
        let members: Vec<(Vec2, u64)> = rows.iter().map(|&i| (u.pos[i].xy(), u.id[i].0)).collect();
        let slots = formation(goal, heading, 2.0 * radius + gap, &members);
        let group = self.groups.push(layer, goal, heading, speed, attack);
        for (&i, &slot) in rows.iter().zip(&slots) {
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

        self.events.drain_sorted_into(&mut self.sorted_events);
        let mut touched: Vec<u32> = Vec::new();
        let events = std::mem::take(&mut self.sorted_events);
        let died_before = self.stats.died;
        for e in &events {
            match e.kind {
                EventKind::Death { unit } => self.kill(unit),
                EventKind::Damage { unit, amount } => {
                    if let Some(i) = self.units.dense_index(unit) {
                        let h = &mut self.units.health[i];
                        *h -= amount;
                        if *h <= 0.0 {
                            self.kill(unit);
                        }
                    }
                }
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
                } => self.spawn(owner, unit_type, pos),
                EventKind::PlaceStructure { owner, footprint } => {
                    if self.nav.has_structure(footprint) {
                        continue;
                    }
                    let id = EntityId(self.next_entity_id);
                    self.next_entity_id += 1;
                    self.structures.insert(id, owner, footprint);
                    self.stats.structures_placed += 1;
                    self.nav.mark_structure(footprint, true);
                    self.nav.refresh_clearance(footprint, &mut touched);
                }
                EventKind::RemoveStructure { structure } => {
                    if let Some(fp) = self.structures.remove(structure) {
                        self.stats.structures_removed += 1;
                        self.nav.mark_structure(fp, false);
                        self.nav.refresh_clearance(fp, &mut touched);
                    }
                }
            }
        }
        self.sorted_events = events;
        self.sorted_events.clear();
        if self.stats.died != died_before {
            self.forget_dead();
        }
        if !touched.is_empty() {
            // Clearance was updated with each change, so spawns above
            // snapped to cells that are open now. The sector graph is
            // rebuilt once for all of the tick's changes.
            touched.sort_unstable();
            touched.dedup();
            self.nav.rebuild_sectors(&touched);
            self.nav_changed(&touched);
        }
        self.drop_empty_groups();
    }

    /// Removes a unit, if it is still alive, and leaves its wreck on the
    /// ground where it died.
    fn kill(&mut self, unit: UnitHandle) {
        let Some(i) = self.units.dense_index(unit) else {
            return;
        };
        let p = self.units.pos[i];
        let ground = p.xy().extend(self.heightmap.sample(p.xy()));
        let id = EntityId(self.next_entity_id);
        self.next_entity_id += 1;
        self.wrecks
            .insert(id, ground, self.units.heading[i], self.units.unit_type[i]);
        self.units.remove(unit);
        self.stats.died += 1;
    }

    /// After deaths: clears every reference to a dead unit. Weapons drop
    /// dead targets, units attacking a dead unit stop, homing missiles fly
    /// straight on, and attack groups stop following.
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
        let alive = |h: UnitHandle| slots.resolve(h.index, h.generation).is_some();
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
                if let Order::Attack(h) = *order
                    && !alive(h)
                {
                    *order = Order::Move;
                    *target = None;
                    *mv = MoveState::IDLE;
                    combat.engaged = false;
                }
            });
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
        }
    }

    /// Phase 2: an attack group's goal follows its target when the target
    /// has moved away from it, and its members replan.
    fn follow_attack_targets(&mut self) {
        let tick = self.tick;
        let mut moved: Vec<(u32, Vec2)> = Vec::new();
        for g in &mut self.groups.list {
            let Some(j) = g.attack.and_then(|h| self.units.dense_index(h)) else {
                continue;
            };
            if !(tick + g.id).is_multiple_of(ATTACK_FOLLOW_PERIOD) {
                continue;
            }
            let p = self.units.pos[j].xy();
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

    fn spawn(&mut self, owner: u8, unit_type: UnitTypeId, pos: Vec2) {
        let id = EntityId(self.next_entity_id);
        self.next_entity_id += 1;
        let t = unit_type.def();
        let mut pos = pos;
        let z = match t.layer {
            Layer::Land => {
                let cell = self.nav.cell_at(pos);
                if !self.nav.passable(cell, t.clearance)
                    && let Some(c) = self.nav.nearest_passable(cell, t.clearance, SNAP_RADIUS)
                {
                    pos = self.nav.cell_centre(c);
                }
                self.heightmap.sample(pos)
            }
            Layer::Air => self.heightmap.sample(pos) + CRUISE_ALTITUDE_M,
        };
        self.units.insert(NewUnit {
            id,
            owner,
            unit_type,
            pos: pos.extend(z),
            heading: 0.0,
        });
        self.stats.spawned += 1;
    }

    /// After structures change: drop flow fields over the changed sectors,
    /// replan every land route, and move land units off cells they can no
    /// longer stand in.
    fn nav_changed(&mut self, touched: &[u32]) {
        self.flow_cache.invalidate(touched);
        for g in &mut self.groups.list {
            g.routes.clear();
        }
        let u = &mut self.units;
        for i in 0..u.len() {
            let t = u.unit_type[i].def();
            if t.layer != Layer::Land {
                continue;
            }
            if u.target[i].is_some() {
                let m = &mut u.mv[i];
                m.route = NO_ROUTE;
                m.step = 0;
                m.flags = move_flags::NEED_ROUTE;
            }
            let p = u.pos[i].xy();
            let cell = self.nav.cell_at(p);
            if !self.nav.passable(cell, t.clearance)
                && let Some(c) = self.nav.nearest_passable(cell, t.clearance, SNAP_RADIUS)
            {
                let q = self.nav.cell_centre(c);
                u.pos[i] = q.extend(self.heightmap.sample(q));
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
        h.write_u64(self.stats.shots);
        h.write_u64(self.stats.shots_done);
        h.write_u64(self.events.len() as u64);
        self.units.hash_into(&mut h);
        self.structures.hash_into(&mut h);
        self.groups.hash_into(&mut h);
        self.projectiles.hash_into(&mut h);
        self.wrecks.hash_into(&mut h);
        h.finish()
    }

    /// Checks the invariants the fuzz tests rely on: storage consistency,
    /// finite positions inside the map, counts, structures on the
    /// navigation grid, move states, land units only on cells they may
    /// stand in, health in range, no reference to a dead unit, projectile
    /// counts and ages within bounds, and wreck mass within bounds.
    pub fn check_invariants(&self) -> Result<(), String> {
        self.units.check_invariants()?;
        self.structures.check_invariants()?;
        self.projectiles.check_invariants()?;
        self.wrecks.check_invariants()?;
        self.check_combat()?;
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
            if u.target[i].is_some() != (m.group != NO_GROUP) {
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
            let ground = self.heightmap.sample(p.xy());
            match t.layer {
                Layer::Land => {
                    let cell = self.nav.cell_at(p.xy());
                    if !self.nav.passable(cell, t.clearance)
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
        let expected = self.stats.spawned - self.stats.died;
        if u.len() as u64 != expected {
            return Err(format!(
                "{} units, but {} spawned and {} died",
                u.len(),
                self.stats.spawned,
                self.stats.died
            ));
        }
        if self.wrecks.len() as u64 != self.stats.died {
            return Err(format!(
                "{} wrecks, but {} units died",
                self.wrecks.len(),
                self.stats.died
            ));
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

    fn check_combat(&self) -> Result<(), String> {
        let u = &self.units;
        let alive = |h: UnitHandle| u.dense_index(h).is_some();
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
                    return Err(format!("row {i} weapon {k} aims at a dead unit"));
                }
                if let Some(def) = t.weapons.get(k)
                    && w.reload > def.reload_ticks()
                {
                    return Err(format!("row {i} weapon {k} reload {}", w.reload));
                }
            }
            if let Order::Attack(h) = u.order[i] {
                if !alive(h) {
                    return Err(format!("row {i} attacks a dead unit"));
                }
                if u.target[i].is_none() {
                    return Err(format!("row {i} attacks without a move order"));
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
            return Err("a projectile homes on a dead unit".into());
        }
        if let Some(g) = self
            .groups
            .list
            .iter()
            .find(|g| g.attack.is_some_and(|h| !alive(h)))
        {
            return Err(format!("group {} follows a dead unit", g.id));
        }
        let p = &self.projectiles;
        if p.len() as u64 != self.stats.shots - self.stats.shots_done {
            return Err(format!(
                "{} projectiles, but stats say {:?}",
                p.len(),
                self.stats
            ));
        }
        // Each weapon has at most lifetime / reload shots in flight, and a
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
        if p.len() as u64 > per_unit * self.stats.spawned {
            return Err(format!(
                "{} projectiles from {} units",
                p.len(),
                self.stats.spawned
            ));
        }
        Ok(())
    }
}
