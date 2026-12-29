//! Riding: land units travel by rail between hubs.
//!
//! An order whose way is quicker by rail becomes a [`Trip`]. Its units
//! walk to a hub as one group that waits to board
//! ([`Board::Rail`](crate::groups::Board)), and leave the map one at a time
//! as the hub takes them on, as a transport's passengers do: a rider's row
//! is removed and its slot parked, so nothing can see, hit or order it. Each
//! rider moves from node to node, and waits at the last one until all of
//! the trip's units are there. Then they get off together and go on with
//! the order.
//!
//! When track is cut, a rider on it rolls back to the last node, takes
//! another way if there is one, or else gets off there and walks. If the
//! hub they ride to is lost, they ride to the node nearest to their goal.

use std::collections::BTreeMap;

use super::net::{LINK_M, NOWHERE};
use crate::codec::persist_struct;
use crate::faction::Faction;
use crate::groups::{Board, MAX_WAYPOINTS, NO_LOOP, NOT_ARRIVED, Waypoint, WaypointKind};
use crate::groups::{formation, ring};
use crate::hash::StateHasher;
use crate::math::Vec2;
use crate::movement::LAND_GAP_M;
use crate::nav::{CELL_M, SNAP_RADIUS};
use crate::sim::{Sim, TICK_SECONDS, heading_to};
use crate::structures::StructureHandle;
use crate::transports::Passenger;
use crate::unit_types::{Layer, UnitTypeId};
use crate::units::{EntityId, NO_GROUP, Order, move_flags};
use crate::wrecks::{WRECK_MASS_FRACTION, WreckSource};

/// Riders move this fast, in metres per second.
pub const RAIL_SPEED: f32 = 50.0;
/// A hub takes on this many units in [`BOARD_PERIOD`] ticks: 8 a second.
pub const BOARD_COUNT: u32 = 4;
pub const BOARD_PERIOD: u32 = 5;
/// Units board from this far from the hub's centre, in metres.
pub const BOARD_M: f32 = 60.0;
/// Rail is worth it when it takes at most this share of the time to walk.
pub const RAIL_GAIN: f32 = 0.8;
/// Orders to points nearer than this always walk, in metres.
pub const MIN_RIDE_M: f32 = 400.0;
/// Units look for a way in at this many of the nearest hubs.
pub(crate) const ENTRY_HUBS: usize = 3;
/// Riders wait at the last node this many ticks for the rest of the trip.
pub const GATHER_TICKS: u32 = 300;
/// Largest footprint radius that can ride, in metres.
pub const MAX_RIDER_M: f32 = 12.0;
/// The waiting units close up round the hub once in this many ticks.
pub(crate) const CLOSE_UP_PERIOD: u32 = 20;

/// The connected parts of the map from which units of each clearance class
/// can walk to a hub.
type Gate = [Vec<u32>; 3];

/// A unit on the rails, between node `at`, at `from`, and node `next`, at
/// `to`; the two are the same while it stands at a node.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rider {
    pub unit: Passenger,
    pub at: StructureHandle,
    pub next: StructureHandle,
    pub from: Vec2,
    pub to: Vec2,
    /// Metres travelled from `from`.
    pub dist: f32,
}
persist_struct!(Rider {
    unit,
    at,
    next,
    from,
    to,
    dist
});

impl Rider {
    pub fn pos(&self) -> Vec2 {
        let d = self.to - self.from;
        let len = d.length();
        if len > 0.0 {
            self.from + d * (self.dist / len).min(1.0)
        } else {
            self.from
        }
    }
}

/// One order's journey by rail.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Trip {
    /// The move group of the units walking to the hub: the sort key.
    pub id: u32,
    pub owner: u8,
    /// The hub they board at, and the node they ride to.
    pub from: StructureHandle,
    pub to: StructureHandle,
    /// What they do once they are off, as in a group's plan.
    pub plan: Vec<Waypoint>,
    pub loop_start: u16,
    /// The tick the first of the riders now waiting reached `to`, or
    /// [`NOT_ARRIVED`].
    pub arrived: u32,
    pub riders: Vec<Rider>,
}
persist_struct!(Trip {
    id,
    owner,
    from,
    to,
    plan,
    loop_start,
    arrived,
    riders
});

impl Trip {
    /// Where the riders go once they are off.
    pub fn goal(&self) -> Vec2 {
        self.plan.first().map_or(Vec2::ZERO, |w| w.pos)
    }

    pub fn hash_into(&self, h: &mut StateHasher) {
        let handle = |h: &mut StateHasher, s: StructureHandle| h.write_u32x2(s.index, s.generation);
        h.write_u32x2(self.id, u32::from(self.owner));
        handle(h, self.from);
        handle(h, self.to);
        h.write_u64(self.plan.len() as u64);
        for w in &self.plan {
            h.write_f32x2(w.pos.x, w.pos.y);
            h.write_u32x2(w.kind as u32, w.facing.map_or(u32::MAX, f32::to_bits));
        }
        h.write_u32x2(u32::from(self.loop_start), self.arrived);
        h.write_u64(self.riders.len() as u64);
        for r in &self.riders {
            h.write_u64(r.unit.id.0);
            h.write_u32x2(r.unit.handle.index, r.unit.handle.generation);
            h.write_u8(r.unit.unit_type.0);
            h.write_f32x2(r.unit.health, r.dist);
            handle(h, r.at);
            handle(h, r.next);
            h.write_f32x2(r.from.x, r.from.y);
            h.write_f32x2(r.to.x, r.to.y);
        }
    }

    /// Adds a waypoint to what the riders do once off, by the rules of a
    /// group's plan.
    fn append(&mut self, wp: Waypoint) {
        if self.plan.len() >= MAX_WAYPOINTS {
            return;
        }
        let patrol = wp.kind == WaypointKind::Patrol;
        if self.loop_start != NO_LOOP {
            if patrol {
                self.plan.push(wp);
            }
            return;
        }
        if patrol && let Some(last) = self.plan.last_mut() {
            last.kind = WaypointKind::Patrol;
            self.loop_start = (self.plan.len() - 1) as u16;
        }
        self.plan.push(wp);
    }
}

/// Whether units of a type can ride: land units other than the commander
/// and those that move on the rails themselves.
pub(crate) fn can_ride(t: UnitTypeId) -> bool {
    let d = t.def();
    d.layer == Layer::Land && d.buildable && !d.rail_bound && d.radius <= MAX_RIDER_M
}

/// What a rider did in a tick.
enum Step {
    Rolling,
    Arrived,
    /// Standing at a node with no way on to the trip's end.
    NoWay,
    /// The track is gone at both ends: off, where it is.
    Off,
}

impl Sim {
    /// Phases 1 and 6: sends those of the land units `rows` that would
    /// get to waypoint `wp` sooner by rail to a hub, and returns the rest
    /// for the caller to order. Only Lattice's units ride, and patrols
    /// walk.
    pub(crate) fn take_rail(&mut self, rows: Vec<usize>, wp: Waypoint) -> Vec<usize> {
        let Some(&first) = rows.first() else {
            return rows;
        };
        let owner = self.units.owner[first];
        if self.faction(owner) != Faction::Lattice || wp.kind == WaypointKind::Patrol {
            return rows;
        }
        let (riders, rest): (Vec<usize>, Vec<usize>) = rows
            .iter()
            .partition(|&&i| can_ride(self.units.unit_type[i]));
        if riders.is_empty() {
            return rows;
        }
        let (centre, speed, _) = self.muster(&riders);
        let Some((from, to)) = self.quicker_by_rail(owner, centre, wp.pos, speed, &riders) else {
            return rows;
        };
        let hub = &self.lattice.net.players[usize::from(owner)].nodes[from as usize];
        let (from, at) = (hub.handle, hub.pos);
        let to = self.lattice.net.players[usize::from(owner)].nodes[to as usize].handle;
        let id = self.order_group(Layer::Land, &riders, at, Order::Move, None);
        if let Some(g) = self.groups.get_mut(id) {
            g.board = Some(Board::Rail);
        }
        self.lattice.trips.push(Trip {
            id,
            owner,
            from,
            to,
            plan: vec![wp],
            loop_start: NO_LOOP,
            arrived: NOT_ARRIVED,
            riders: Vec::new(),
        });
        rest
    }

    /// The hubs to board and leave at, by index, on the way from `a` to
    /// `b` for units `rows` walking at `speed`, if rail is quicker enough.
    /// Ways on foot count as straight lines, but all of the units must be
    /// able to walk to the hub.
    fn quicker_by_rail(
        &mut self,
        owner: u8,
        a: Vec2,
        b: Vec2,
        speed: f32,
        rows: &[usize],
    ) -> Option<(u32, u32)> {
        let far = (b - a).length();
        if far < MIN_RIDE_M {
            return None;
        }
        let mut entries: Vec<(f32, u32)> =
            (self.lattice.net.players.get(usize::from(owner))?.nodes)
                .iter()
                .enumerate()
                .filter(|(_, n)| n.hub)
                .map(|(k, n)| ((n.pos - a).length(), k as u32))
                .collect();
        entries.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        entries.truncate(ENTRY_HUBS);
        entries.retain(|&(_, k)| {
            let gate =
                self.gate(self.lattice.net.players[usize::from(owner)].nodes[k as usize].pos);
            rows.iter().all(|&i| self.can_reach(i, &gate))
        });
        let net = &mut self.lattice.net.players[usize::from(owner)];
        let queue = rows.len() as f32 * BOARD_PERIOD as f32 / BOARD_COUNT as f32 * TICK_SECONDS;
        let mut best: Option<(f32, (u32, u32))> = None;
        for &(walk, from) in &entries {
            let ways = net.field(from);
            for (k, node) in net.nodes.iter().enumerate() {
                let track = ways.dist[k];
                if !node.hub || k as u32 == from || !track.is_finite() {
                    continue;
                }
                let on_foot = walk + (b - node.pos).length();
                let secs = on_foot / speed + track / RAIL_SPEED + queue;
                if best.is_none_or(|(s, _)| secs < s) {
                    best = Some((secs, (from, k as u32)));
                }
            }
        }
        best.filter(|&(secs, _)| secs <= RAIL_GAIN * far / speed)
            .map(|(_, way)| way)
    }

    /// From where units can walk to a hub at `hub` and board: the connected
    /// parts of the map near enough to it, for each clearance class.
    fn gate(&self, hub: Vec2) -> Gate {
        let nav = &self.nav;
        let (cx, cy) = nav.cell_xy(hub);
        let reach = (BOARD_M / CELL_M) as u32;
        let mut gate = Gate::default();
        for y in cy.saturating_sub(reach)..=(cy + reach).min(nav.rows() - 1) {
            for x in cx.saturating_sub(reach)..=(cx + reach).min(nav.cols() - 1) {
                let cell = y * nav.cols() + x;
                if (nav.cell_centre(cell) - hub).length_squared() > BOARD_M * BOARD_M {
                    continue;
                }
                for (parts, class) in gate.iter_mut().zip(1..) {
                    if let Some(c) = nav.component(cell, class)
                        && !parts.contains(&c)
                    {
                        parts.push(c);
                    }
                }
            }
        }
        gate
    }

    /// Whether the unit at `row` can walk to the hub of `gate`. One that
    /// was pushed to where it does not fit counts from the nearest place
    /// where it does.
    fn can_reach(&self, row: usize, gate: &Gate) -> bool {
        let class = self.units.unit_type[row].def().clearance;
        let nav = &self.nav;
        nav.nearest_passable(nav.cell_at(self.units.pos[row].xy()), class, SNAP_RADIUS)
            .and_then(|c| nav.component(c, class))
            .is_some_and(|c| gate[usize::from(class) - 1].contains(&c))
    }

    /// Adds a waypoint to what a trip's units do once off, if group `id`
    /// is walking to board one.
    pub(crate) fn append_to_trip(&mut self, id: u32, wp: Waypoint) -> bool {
        match self.lattice.trip(id) {
            Some(k) => {
                self.lattice.trips[k].append(wp);
                true
            }
            None => false,
        }
    }

    /// Group `new` was split off group `id`: if that was walking to
    /// board, the new group is to make the same trip on its own.
    pub(crate) fn split_trip(&mut self, id: u32, new: u32) {
        if let Some(k) = self.lattice.trip(id) {
            let t = &self.lattice.trips[k];
            let copy = Trip {
                id: new,
                riders: Vec::new(),
                arrived: NOT_ARRIVED,
                ..t.clone()
            };
            self.lattice.trips.push(copy);
        }
    }

    /// Phase 6: takes units on, moves the riders, and sets down those
    /// that have arrived. Returns whether it took any units off the map.
    pub(super) fn run_trips(&mut self) -> bool {
        if self.lattice.trips.is_empty() {
            return false;
        }
        let mut trips = std::mem::take(&mut self.lattice.trips);
        let ids: Vec<u32> = trips.iter().map(|t| t.id).collect();
        // Rows change as units board and get off, so walkers are held by
        // handle, sorted by ID.
        let mut walkers: Vec<Vec<(EntityId, crate::units::UnitHandle)>> =
            vec![Vec::new(); ids.len()];
        for (i, m) in self.units.mv.iter().enumerate() {
            if m.group != NO_GROUP
                && let Ok(k) = ids.binary_search(&m.group)
            {
                walkers[k].push((self.units.id[i], self.units.handle_at(i)));
            }
        }
        // Hubs that have taken on a unit in this tick.
        let mut busy: Vec<StructureHandle> = Vec::new();
        let open = self.tick % BOARD_PERIOD < BOARD_COUNT;
        // The gates of the hubs looked at in this tick.
        let mut gates: BTreeMap<StructureHandle, Gate> = BTreeMap::new();
        let mut boarded = false;
        for (t, walk) in trips.iter_mut().zip(&mut walkers) {
            walk.sort_unstable();
            if self.match_state.is_defeated(t.owner) {
                self.kill_riders(t);
                walk.clear();
                continue;
            }
            if !walk.is_empty() && !self.can_board(t) {
                let rows: Vec<usize> = walk
                    .iter()
                    .filter_map(|w| self.units.dense_index(w.1))
                    .collect();
                self.set_out(&rows, t);
                walk.clear();
            }
            if open && !walk.is_empty() && !busy.contains(&t.from) {
                boarded |= self.board_one(t, walk, &mut busy);
            }
            if !walk.is_empty() && (self.tick + t.id).is_multiple_of(CLOSE_UP_PERIOD) {
                if let Some(j) = self.structures.dense_index(t.from) {
                    let hub = self.structures.footprint[j].centre();
                    let gate = gates.entry(t.from).or_insert_with(|| self.gate(hub));
                    self.leave_cut_off(t, walk, gate);
                }
                self.close_up(t, walk);
            }
            self.move_riders(t);
            self.set_down_arrived(t, walk.is_empty());
        }
        let mut left = walkers.iter().map(|w| !w.is_empty());
        trips.retain(|t| left.next() == Some(true) || !t.riders.is_empty());
        // Nothing above orders a new trip.
        self.lattice.trips = trips;
        boarded
    }

    /// The node of a structure, if it is one of the player's.
    fn node_of(&self, owner: u8, h: StructureHandle) -> Option<u32> {
        let j = self.structures.dense_index(h)?;
        self.lattice.net.players[usize::from(owner)].find(self.structures.id[j])
    }

    /// Whether units can still board a trip's hub and reach its end.
    fn can_board(&mut self, t: &Trip) -> bool {
        let (Some(a), Some(b)) = (self.node_of(t.owner, t.from), self.node_of(t.owner, t.to))
        else {
            return false;
        };
        let net = &self.lattice.net.players[usize::from(t.owner)];
        net.nodes[a as usize].part == net.nodes[b as usize].part
    }

    /// Takes on the first of the walkers near enough to a trip's hub.
    fn board_one(
        &mut self,
        t: &mut Trip,
        walk: &mut Vec<(EntityId, crate::units::UnitHandle)>,
        busy: &mut Vec<StructureHandle>,
    ) -> bool {
        let Some(at) = self
            .node_of(t.owner, t.from)
            .map(|a| self.lattice.net.players[usize::from(t.owner)].nodes[a as usize].pos)
        else {
            return false;
        };
        let near = |h| {
            self.units.dense_index(h).is_some_and(|i| {
                (self.units.pos[i].xy() - at).length_squared() <= BOARD_M * BOARD_M
            })
        };
        let Some(k) = walk.iter().position(|w| near(w.1)) else {
            return false;
        };
        let (_, h) = walk.remove(k);
        let Some(unit) = self.units.park(h) else {
            return false;
        };
        busy.push(t.from);
        t.riders.push(Rider {
            unit,
            at: t.from,
            next: t.from,
            from: at,
            to: at,
            dist: 0.0,
        });
        self.lattice.uses[usize::from(t.owner)] += 1;
        true
    }

    /// Sends walkers that can no longer get to the hub on by foot: new
    /// structures may leave no way in that is wide enough for them.
    fn leave_cut_off(
        &mut self,
        t: &Trip,
        walk: &mut Vec<(EntityId, crate::units::UnitHandle)>,
        gate: &Gate,
    ) {
        let mut off = Vec::new();
        walk.retain(|w| match self.units.dense_index(w.1) {
            Some(i) if !self.can_reach(i, gate) => {
                off.push(i);
                false
            }
            _ => true,
        });
        self.set_out(&off, t);
    }

    /// Brings walkers that wait out of reach of the hub closer, as those
    /// before them have boarded.
    fn close_up(&mut self, t: &Trip, walk: &[(EntityId, crate::units::UnitHandle)]) {
        let rows: Vec<usize> = walk
            .iter()
            .filter_map(|w| self.units.dense_index(w.1))
            .collect();
        let Some(goal) = self.groups.get(t.id).map(|g| g.goal) else {
            return;
        };
        let u = &self.units;
        let waiting = |i: usize| u.mv[i].has(move_flags::WAITING);
        let stands_off = |i: usize| (u.pos[i].xy() - goal).length_squared() > BOARD_M * BOARD_M;
        if !rows.iter().any(|&i| waiting(i) && stands_off(i)) {
            return;
        }
        // Rings round the hub, so that everyone gets near it.
        let members: Vec<(Vec2, u64)> = rows.iter().map(|&i| (u.pos[i].xy(), u.id[i].0)).collect();
        let (_, _, radius) = self.muster(&rows);
        let spacing = 2.0 * radius + LAND_GAP_M;
        let slots = if rows.len() <= 24 {
            ring(goal, 0.0, 25.0 + radius, spacing, &members)
        } else {
            formation(goal, 0.0, spacing, &members)
        };
        self.assign(t.id, Layer::Land, &rows, &slots, goal, Order::Move);
    }

    fn move_riders(&mut self, t: &mut Trip) {
        let mut off: Vec<Rider> = Vec::new();
        let mut arrived = false;
        let mut stuck: Vec<usize> = Vec::new();
        let mut keep: Vec<Rider> = Vec::with_capacity(t.riders.len());
        for mut r in std::mem::take(&mut t.riders) {
            match self.roll(&mut r, t.owner, t.to) {
                Step::Rolling => {}
                Step::Arrived => arrived = true,
                Step::NoWay => stuck.push(keep.len()),
                Step::Off => {
                    off.push(r);
                    continue;
                }
            }
            keep.push(r);
        }
        if let Some(&k) = stuck.first() {
            let end = (k == 0 && !arrived) || self.node_of(t.owner, t.to).is_none();
            if end {
                // The first rider picks a new end; the rest find a way
                // there from the next tick on.
                if let Some(to) = self.nearest_end(t.owner, keep[k].at, t.goal()) {
                    t.to = to;
                    t.arrived = NOT_ARRIVED;
                }
            } else {
                for &k in stuck.iter().rev() {
                    off.push(keep.remove(k));
                }
            }
        }
        t.riders = keep;
        if arrived && t.arrived == NOT_ARRIVED {
            t.arrived = self.tick;
        }
        // Those that get off at one place go on together.
        off.sort_by_key(|r| (r.at, r.unit.id));
        for run in off.chunk_by(|a, b| a.pos() == b.pos()) {
            self.get_off(run, t);
        }
    }

    /// Moves a rider one tick towards node `end`.
    fn roll(&mut self, r: &mut Rider, owner: u8, end: StructureHandle) -> Step {
        let mut left = RAIL_SPEED * TICK_SECONDS;
        loop {
            if r.at != r.next {
                if self.node_of(owner, r.next).is_none() {
                    if self.node_of(owner, r.at).is_none() {
                        return Step::Off;
                    }
                    // The node ahead is gone: back to the last one.
                    let len = (r.to - r.from).length();
                    std::mem::swap(&mut r.at, &mut r.next);
                    std::mem::swap(&mut r.from, &mut r.to);
                    r.dist = (len - r.dist).max(0.0);
                }
                let len = (r.to - r.from).length();
                if r.dist + left < len {
                    r.dist += left;
                    return Step::Rolling;
                }
                left -= (len - r.dist).max(0.0);
                r.at = r.next;
                r.from = r.to;
                r.dist = 0.0;
            }
            let Some(here) = self.node_of(owner, r.at) else {
                return Step::Off;
            };
            if r.at == end {
                return Step::Arrived;
            }
            let Some(there) = self.node_of(owner, end) else {
                return Step::NoWay;
            };
            let net = &mut self.lattice.net.players[usize::from(owner)];
            let next = net.field(there).next[here as usize];
            if next == NOWHERE {
                return Step::NoWay;
            }
            let node = &net.nodes[next as usize];
            r.next = node.handle;
            r.to = node.pos;
        }
    }

    /// The node nearest to `goal` that a rider at node `at` can get to.
    fn nearest_end(&self, owner: u8, at: StructureHandle, goal: Vec2) -> Option<StructureHandle> {
        let here = self.node_of(owner, at)?;
        let nodes = &self.lattice.net.players[usize::from(owner)].nodes;
        nodes
            .iter()
            .filter(|n| n.part == nodes[here as usize].part)
            .min_by(|a, b| {
                let d = |p: Vec2| (p - goal).length_squared();
                d(a.pos).total_cmp(&d(b.pos)).then(a.id.cmp(&b.id))
            })
            .map(|n| n.handle)
    }

    /// Sets the waiting riders of a trip down once all of its units are
    /// there, or they have waited long enough. `last` says that nobody is
    /// still to board.
    fn set_down_arrived(&mut self, t: &mut Trip, last: bool) {
        if t.arrived == NOT_ARRIVED {
            return;
        }
        let there = |r: &Rider| r.at == t.to && r.next == t.to;
        let all = last && t.riders.iter().all(there);
        if !all && self.tick.saturating_sub(t.arrived) < GATHER_TICKS {
            return;
        }
        let (off, on): (Vec<Rider>, Vec<Rider>) = t.riders.iter().partition(|r| there(r));
        t.riders = on;
        t.arrived = NOT_ARRIVED;
        self.get_off(&off, t);
    }

    /// Puts riders, all at one place, down round it, and sends them on
    /// together.
    fn get_off(&mut self, riders: &[Rider], t: &Trip) {
        let Some(first) = riders.first() else {
            return;
        };
        let at = self.heightmap.clamp(first.pos());
        let heading = heading_to(at, t.goal(), 0.0);
        let radius = riders
            .iter()
            .map(|r| r.unit.unit_type.def().radius)
            .fold(0.0f32, f32::max);
        let members: Vec<(Vec2, u64)> = riders.iter().map(|r| (at, r.unit.id.0)).collect();
        let slots = formation(at, heading, 2.0 * radius + LAND_GAP_M, &members);
        let mut rows = Vec::with_capacity(riders.len());
        for (r, slot) in riders.iter().zip(slots) {
            let spot = self.drop_spot(at, slot, r.unit.unit_type.def().clearance);
            let z = self.heightmap.sample(spot);
            rows.push(self.units.len());
            self.units.unpark(&r.unit, t.owner, spot.extend(z), heading);
        }
        self.set_out(&rows, t);
    }

    /// Gives units `rows` a trip's onward plan, on foot.
    fn set_out(&mut self, rows: &[usize], t: &Trip) {
        let Some(&wp) = t.plan.first() else {
            return;
        };
        if rows.is_empty() {
            return;
        }
        let (centre, speed, _) = self.muster(rows);
        let heading = wp.facing.unwrap_or_else(|| heading_to(centre, wp.pos, 0.0));
        let id = self
            .groups
            .push(t.owner, Layer::Land, wp.pos, heading, speed, None);
        if let Some(g) = self.groups.get_mut(id) {
            g.plan = t.plan.clone();
            g.loop_start = t.loop_start;
        }
        self.form(id, rows, wp.kind.order());
    }

    /// The riders of a defeated player die where they are.
    fn kill_riders(&mut self, t: &mut Trip) {
        for r in std::mem::take(&mut t.riders) {
            let at = self.heightmap.clamp(r.pos());
            let id = EntityId(self.next_entity_id);
            self.next_entity_id += 1;
            let ut = r.unit.unit_type;
            self.add_wreck(
                id,
                at.extend(self.heightmap.sample(at)),
                heading_to(r.from, r.to, 0.0),
                WreckSource::Unit(ut),
                ut.def().mass * WRECK_MASS_FRACTION,
            );
            if let Some(pe) = self.economy.player_mut(t.owner) {
                pe.units -= 1;
            }
            self.units.free_parked(r.unit.handle);
            self.stats.died += 1;
            self.stats.lost[usize::from(t.owner)] += 1;
        }
    }
}

/// Checks loaded trips: sorted by the ID of a group that was issued, for
/// Lattice players, with a usable plan, and riders on links no longer
/// than one can be. [`Sim::check_transports`] checks the riders' slots.
pub(super) fn validate(sim: &Sim) -> Result<(), String> {
    let trips = &sim.lattice.trips;
    if trips.windows(2).any(|w| w[0].id >= w[1].id)
        || trips.last().is_some_and(|t| t.id >= sim.groups.next_id)
    {
        return Err("rail trips are not sorted by issued ID".into());
    }
    let in_map = |p: Vec2| p.is_finite() && sim.heightmap.clamp(p) == p;
    for t in trips {
        let n = t.plan.len();
        let plan = (1..=MAX_WAYPOINTS + 1).contains(&n)
            && (t.loop_start == NO_LOOP || usize::from(t.loop_start) < n)
            && t.plan
                .iter()
                .all(|w| in_map(w.pos) && w.facing.is_none_or(f32::is_finite));
        let riders = t.riders.iter().all(|r| {
            let len = (r.to - r.from).length();
            in_map(r.from)
                && in_map(r.to)
                && len <= LINK_M + 1.0
                && (0.0..=len).contains(&r.dist)
                && r.unit.unit_type.get().is_some()
                && can_ride(r.unit.unit_type)
        });
        let arrived = t.arrived == NOT_ARRIVED || t.arrived <= sim.tick;
        if sim.faction(t.owner) != Faction::Lattice || !plan || !riders || !arrived {
            return Err(format!("rail trip {} is not valid", t.id));
        }
    }
    Ok(())
}
