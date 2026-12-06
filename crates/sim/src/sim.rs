//! The simulation state and its tick loop.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::commands::{Command, CommandKind, CommandLog, LateCommand};
use crate::events::{Event, EventKind, EventQueue};
use crate::groups::{Groups, formation};
use crate::hash::StateHasher;
use crate::heightmap::{Heightmap, METRES_PER_UNIT};
use crate::math::{Vec2, Vec3};
use crate::movement::{AIR_GAP_M, CRUISE_ALTITUDE_M, FlowCache, LAND_GAP_M, Scratch};
use crate::nav::{CELL_M, NavGrid, SNAP_RADIUS};
use crate::spatial::SpatialGrid;
use crate::structures::{Footprint, Structures};
use crate::unit_types::{Layer, UnitTypeId};
use crate::units::{EntityId, MoveState, NO_GROUP, NO_ROUTE, NewUnit, Units, move_flags};

/// Ticks per second.
pub const TICK_RATE_HZ: u32 = 10;

/// Simulated time per tick, in seconds.
pub const TICK_SECONDS: f32 = 1.0 / TICK_RATE_HZ as f32;

/// Largest structure side, in navigation cells.
pub const MAX_STRUCTURE_CELLS: u32 = 32;

/// How far a formation slot may move to find a cell its unit can stand
/// in, in cells.
const SLOT_SNAP_RADIUS: u32 = 8;

/// Running totals, kept as part of the state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub spawned: u64,
    pub died: u64,
    pub structures_placed: u64,
    pub structures_removed: u64,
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
    /// Phase 3: rebuilding the spatial grid.
    pub spatial: Duration,
    /// Phase 3: steering and moving every unit.
    pub movement: Duration,
    /// Phase 6: events, structure changes and group clean-up.
    pub events: Duration,
    /// Phase 8: the state hash.
    pub hash: Duration,
}

impl PhaseTimings {
    pub const NAMES: [&'static str; 7] = [
        "commands", "paths", "flow", "spatial", "movement", "events", "hash",
    ];

    pub fn as_array(&self) -> [Duration; 7] {
        [
            self.commands,
            self.paths,
            self.flow,
            self.spatial,
            self.movement,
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
    log: CommandLog,
    events: EventQueue,
    /// Scratch space for phase 6, kept to reuse its allocation.
    sorted_events: Vec<Event>,
    next_entity_id: u64,
    stats: Stats,

    // Derived data, rebuilt from the state above and left out of the hash.
    pub(crate) nav: NavGrid,
    pub(crate) spatial: SpatialGrid,
    pub(crate) flow_cache: FlowCache,
    pub(crate) scratch: Scratch,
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
            log: CommandLog::new(),
            events: EventQueue::new(),
            sorted_events: Vec::new(),
            next_entity_id: 0,
            stats: Stats::default(),
            nav,
            spatial,
            flow_cache: FlowCache::default(),
            scratch: Scratch::default(),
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
        // Phase 2, unit logic: for now only path requests. Phases 4
        // (weapons), 5 (projectiles) and 7 (economy) join this sequence in
        // later milestones.
        self.plan_routes();
        timings.paths = lap();
        self.prepare_flow();
        timings.flow = lap();
        self.rebuild_spatial(); // Phase 3.
        timings.spatial = lap();
        self.move_units();
        timings.movement = lap();
        self.resolve_events(); // Phase 6.
        timings.events = lap();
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
                    if !target.is_finite() {
                        continue;
                    }
                    let target = self.heightmap.clamp(*target);
                    let mut rows: Vec<usize> = units
                        .iter()
                        .filter_map(|&h| self.units.dense_index(h))
                        .filter(|&i| self.units.owner[i] == cmd.player)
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
                            self.order_group(layer, &members, target);
                        }
                    }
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

    /// Gives one layer's units of a move command a group, formation slots
    /// and a fresh move state.
    fn order_group(&mut self, layer: Layer, rows: &[usize], goal: Vec2) {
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
        let group = self.groups.push(layer, goal, heading, speed);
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
            u.mv[i] = MoveState {
                group,
                route: NO_ROUTE,
                step: 0,
                flags,
                stuck: 0,
            };
        }
    }

    /// Phase 6: applies queued events in sorted order. This is the only
    /// place units and structures are inserted or removed.
    fn resolve_events(&mut self) {
        self.events.drain_sorted_into(&mut self.sorted_events);
        let mut touched: Vec<u32> = Vec::new();
        let events = std::mem::take(&mut self.sorted_events);
        for e in &events {
            match e.kind {
                EventKind::Death { unit } => {
                    if self.units.remove(unit) {
                        self.stats.died += 1;
                    }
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

    /// Phase 8: a 64-bit hash of the whole state, in dense order. The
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
        h.write_u64(self.events.len() as u64);
        self.units.hash_into(&mut h);
        self.structures.hash_into(&mut h);
        self.groups.hash_into(&mut h);
        h.finish()
    }

    /// Checks the invariants the fuzz tests rely on: storage consistency,
    /// finite positions inside the map, counts, structures on the
    /// navigation grid, move states, and land units only on cells they may
    /// stand in.
    pub fn check_invariants(&self) -> Result<(), String> {
        self.units.check_invariants()?;
        self.structures.check_invariants()?;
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
}
