//! Orders beyond a single move: waypoint plans, guarding and return
//! fire. Each lives on a move group, so a group's members keep together
//! through it, and a new order or a stop, which takes a unit out of its
//! group, ends it.
//!
//! - **Plans.** A group holds its waypoints. Members that reach their
//!   slots wait, still in the group, until every member has arrived or
//!   [`WAYPOINT_WAIT_TICKS`] have passed since the first did; then phase
//!   2 gives the group its next waypoint, with fresh slots and routes. A
//!   patrol goes round its loop without end.
//! - **Guard.** Once in [`GUARD_PERIOD`] ticks a guard group looks for a
//!   threat: the nearest enemy unit its owner detects within
//!   [`GUARD_RADIUS_M`] of what it guards, or else whatever hit what it
//!   guards in the last [`GUARD_MEMORY_TICKS`], where the owner detects
//!   the attacker, or else where the shot came from. The guards close in
//!   on the threat as attack-move does, and go back to a ring round what
//!   they guard when none is left.
//! - **Return fire.** An idle armed unit that is hit, and survives, moves
//!   towards where the shot came from, the shooter's position when it
//!   fired, which the victim could see. It attacks the shooter once its
//!   owner detects it. It gives up on reaching that point without finding
//!   the shooter, when the attack ends, or [`RETURN_FIRE_TICKS`] after
//!   the time it needs to get there at its group's speed.
//!   Idle units hit by one attacker in one tick answer together, as one
//!   group per layer.
//!
//! Phase 2 runs these passes serially, in group order, and phase 6 notes
//! hits in sorted event order, so the results are deterministic.

use crate::events::ShotFrom;
use crate::groups::{
    Hit, MAX_WAYPOINTS, NO_LOOP, NOT_ARRIVED, Reply, Waypoint, WaypointKind, ring,
};
use crate::math::Vec2;
use crate::sim::{Sim, TICK_RATE_HZ, gap, heading_to};
use crate::structure_types::StructureKind;
use crate::unit_types::Layer;
use crate::units::{NO_GROUP, Order, Target, UnitHandle, move_flags};

/// A group moves on to its next waypoint this many ticks after its first
/// member reached the current one, whether the rest have or not.
pub const WAYPOINT_WAIT_TICKS: u32 = 50;

/// Guard groups look for threats once in this many ticks, staggered by
/// group.
pub const GUARD_PERIOD: u32 = 10;
/// Guards fight enemy units their owner detects within this distance of
/// what they guard, in metres.
pub const GUARD_RADIUS_M: f32 = 300.0;
/// Guards chase what hit what they guard no further than this from it.
pub const GUARD_LEASH_M: f32 = 2.0 * GUARD_RADIUS_M;
/// Guards answer a hit on what they guard for this many ticks.
pub const GUARD_MEMORY_TICKS: u32 = 100;
/// Guards move once the point they should be at is this far from their
/// goal, in metres.
pub const GUARD_FOLLOW_M: f32 = 40.0;

/// Units answer shots fired from no further away than this, in metres.
pub const RETURN_FIRE_MAX_M: f32 = 1_500.0;
/// Return fire gives up this many ticks after the time the units need to
/// reach where the shot came from.
pub const RETURN_FIRE_TICKS: u32 = 300;

impl Sim {
    /// Phase 1: a move, attack-move or patrol waypoint for a player's
    /// units. See [`CommandKind::Waypoint`](crate::CommandKind::Waypoint).
    ///
    /// Lattice's units may start on it by rail, unless `rail` is false.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn order_waypoint(
        &mut self,
        player: u8,
        units: &[UnitHandle],
        target: Vec2,
        kind: WaypointKind,
        queue: bool,
        facing: Option<f32>,
        rail: bool,
    ) {
        if !target.is_finite() {
            return;
        }
        let wp = Waypoint {
            pos: self.heightmap.clamp(target),
            kind,
            facing: facing
                .filter(|f| f.is_finite())
                .map(|f| libm::remainderf(f, std::f32::consts::TAU)),
        };
        let rows = self.own_rows_of(player, units);
        let mut rows = self.take_guns(rows, wp.pos, kind.order(), queue);
        if !queue {
            for &i in &rows {
                self.units.work[i].clear();
            }
            self.start_plans(&rows, wp, rail);
            return;
        }
        rows.retain(|&i| self.units.work[i].jobs.is_empty());
        // Units whose group has a plan join it, or a copy of it if only
        // some of its members were ordered; the rest start a plan.
        let mut planned: Vec<(u32, usize)> = Vec::new();
        let mut fresh: Vec<usize> = Vec::new();
        for &i in &rows {
            let g = self.units.mv[i].group;
            match self.groups.get(g) {
                Some(group) if !group.plan.is_empty() => planned.push((g, i)),
                _ => fresh.push(i),
            }
        }
        if !planned.is_empty() {
            planned.sort_unstable();
            let mut ids: Vec<u32> = planned.iter().map(|p| p.0).collect();
            ids.dedup();
            let mut members = vec![0usize; ids.len()];
            for m in &self.units.mv {
                if let Ok(k) = ids.binary_search(&m.group) {
                    members[k] += 1;
                }
            }
            for (k, &id) in ids.iter().enumerate() {
                let lo = planned.partition_point(|p| p.0 < id);
                let hi = planned.partition_point(|p| p.0 <= id);
                let target = if hi - lo == members[k] {
                    id
                } else {
                    let Some(copy) = self.groups.split(id) else {
                        continue;
                    };
                    for &(_, i) in &planned[lo..hi] {
                        self.units.mv[i].group = copy;
                    }
                    self.split_trip(id, copy);
                    copy
                };
                self.append(target, wp);
            }
        }
        if !fresh.is_empty() {
            self.start_plans(&fresh, wp, rail);
        }
    }

    /// The player's units among `units`, as sorted, distinct rows.
    pub(crate) fn own_rows_of(&self, player: u8, units: &[UnitHandle]) -> Vec<usize> {
        let mut rows: Vec<usize> = units
            .iter()
            .filter_map(|&h| self.units.dense_index(h))
            .filter(|&i| self.units.owner[i] == player)
            .collect();
        rows.sort_unstable();
        rows.dedup();
        rows
    }

    /// Gives units `rows` a new plan of one waypoint, one group per
    /// layer. A patrol starts from the group's centre.
    fn start_plans(&mut self, rows: &[usize], wp: Waypoint, rail: bool) {
        for layer in [Layer::Land, Layer::Air] {
            let mut members: Vec<usize> = rows
                .iter()
                .copied()
                .filter(|&i| self.units.unit_type[i].def().layer == layer)
                .collect();
            if rail && layer == Layer::Land {
                members = self.take_rail(members, wp);
            }
            if members.is_empty() {
                continue;
            }
            let (centre, speed, _) = self.muster(&members);
            let heading = wp.facing.unwrap_or_else(|| heading_to(centre, wp.pos, 0.0));
            let owner = self.units.owner[members[0]];
            let id = self.groups.push(owner, layer, wp.pos, heading, speed, None);
            let start = self.heightmap.clamp(centre);
            if let Some(g) = self.groups.get_mut(id) {
                if wp.kind == WaypointKind::Patrol {
                    let from = Waypoint {
                        pos: start,
                        kind: WaypointKind::Patrol,
                        facing: None,
                    };
                    g.plan = vec![from, wp];
                    g.current = 1;
                    g.loop_start = 0;
                } else {
                    g.plan = vec![wp];
                }
            }
            self.form(id, &members, wp.kind.order());
        }
    }

    /// Adds a waypoint to the end of group `id`'s plan. A patrol point
    /// after other waypoints makes the last of them the loop's start;
    /// moves after a patrol are ignored.
    fn append(&mut self, id: u32, wp: Waypoint) {
        // A transport's flight to a carry job takes no waypoints.
        if self.transports.list.iter().any(|e| e.group == id) {
            return;
        }
        if self.append_to_trip(id, wp) {
            return;
        }
        let Some(g) = self.groups.get_mut(id) else {
            return;
        };
        if g.plan.len() >= MAX_WAYPOINTS {
            return;
        }
        // Units waiting to board or to fuse go on instead.
        g.board = None;
        g.fuse = false;
        // An order from the player ends return fire.
        g.reply = None;
        if g.loop_start != NO_LOOP {
            if wp.kind == WaypointKind::Patrol {
                g.plan.push(wp);
            }
            return;
        }
        if wp.kind == WaypointKind::Patrol
            && let Some(last) = g.plan.last_mut()
        {
            last.kind = WaypointKind::Patrol;
            g.loop_start = (g.plan.len() - 1) as u16;
        }
        g.plan.push(wp);
    }

    /// Phase 2: moves each group with another waypoint on to it once its
    /// members have arrived at the current one, or have waited long
    /// enough for stragglers.
    pub(crate) fn advance_plans(&mut self) {
        let due: Vec<u32> = self
            .groups
            .list
            .iter()
            .filter(|g| g.has_next())
            .map(|g| g.id)
            .collect();
        if due.is_empty() {
            return;
        }
        let mut members = vec![0u32; due.len()];
        let mut waiting = vec![0u32; due.len()];
        for m in &self.units.mv {
            if m.group == NO_GROUP {
                continue;
            }
            if let Ok(k) = due.binary_search(&m.group) {
                members[k] += 1;
                waiting[k] += u32::from(m.has(move_flags::WAITING));
            }
        }
        let tick = self.tick;
        let mut go: Vec<u32> = Vec::new();
        for (k, &id) in due.iter().enumerate() {
            let Some(g) = self.groups.get_mut(id) else {
                continue;
            };
            if waiting[k] == 0 {
                continue;
            }
            if g.arrived == NOT_ARRIVED {
                g.arrived = tick;
            }
            if waiting[k] == members[k] || tick.saturating_sub(g.arrived) >= WAYPOINT_WAIT_TICKS {
                go.push(id);
            }
        }
        if go.is_empty() {
            return;
        }
        for (id, rows) in self.members_of(&go) {
            self.advance(id, &rows);
        }
    }

    /// The rows of the members of groups `ids`, which are sorted, one
    /// list per group, in row order.
    pub(crate) fn members_of(&self, ids: &[u32]) -> Vec<(u32, Vec<usize>)> {
        let mut rows: Vec<Vec<usize>> = vec![Vec::new(); ids.len()];
        for (i, m) in self.units.mv.iter().enumerate() {
            if m.group != NO_GROUP
                && let Ok(k) = ids.binary_search(&m.group)
            {
                rows[k].push(i);
            }
        }
        ids.iter().copied().zip(rows).collect()
    }

    /// Gives group `id` its next waypoint, and its members `rows` fresh
    /// slots there.
    fn advance(&mut self, id: u32, rows: &[usize]) {
        let Some(g) = self.groups.get_mut(id) else {
            return;
        };
        let next = usize::from(g.current) + 1;
        let next = if next < g.plan.len() {
            next
        } else if g.loop_start != NO_LOOP {
            usize::from(g.loop_start)
        } else {
            return;
        };
        let wp = g.plan[next];
        g.heading = wp.facing.unwrap_or(heading_to(g.goal, wp.pos, g.heading));
        g.current = next as u16;
        g.goal = wp.pos;
        g.arrived = NOT_ARRIVED;
        g.routes.clear();
        if !rows.is_empty() {
            self.form(id, rows, wp.kind.order());
        }
    }

    /// Phase 1: a player's units guard one of its own units or
    /// structures. See [`CommandKind::Guard`](crate::CommandKind::Guard).
    pub(crate) fn order_guard(&mut self, player: u8, units: &[UnitHandle], target: Target) {
        let own = match target {
            Target::Unit(h) => self
                .units
                .dense_index(h)
                .is_some_and(|j| self.units.owner[j] == player),
            Target::Structure(h) => self.structures.dense_index(h).is_some_and(|j| {
                self.structures.owner[j] == player
                    && self.structures.stype[j].def().kind != StructureKind::Block
            }),
        };
        let Some((at, _)) = self.guarded_at(target).filter(|_| own) else {
            return;
        };
        let mut rows = self.own_rows_of(player, units);
        if let Target::Unit(h) = target {
            let me = self.units.dense_index(h);
            rows.retain(|&i| Some(i) != me);
        }
        rows.retain(|&i| !self.units.unit_type[i].def().rail_bound);
        for &i in &rows {
            self.units.work[i].clear();
        }
        for layer in [Layer::Land, Layer::Air] {
            let members: Vec<usize> = rows
                .iter()
                .copied()
                .filter(|&i| self.units.unit_type[i].def().layer == layer)
                .collect();
            if members.is_empty() {
                continue;
            }
            let (centre, speed, _) = self.muster(&members);
            let heading = heading_to(centre, at, 0.0);
            let owner = self.units.owner[members[0]];
            let id = self.groups.push(owner, layer, at, heading, speed, None);
            if let Some(g) = self.groups.get_mut(id) {
                g.guard = Some(target);
            }
            self.surround(id, &members);
        }
    }

    /// Where a guarded unit or structure is, and how far its edge reaches
    /// from there, or `None` if it is gone.
    fn guarded_at(&self, t: Target) -> Option<(Vec2, f32)> {
        match t {
            Target::Unit(h) => {
                let j = self.units.dense_index(h)?;
                Some((self.units.pos[j].xy(), self.units.unit_type[j].def().radius))
            }
            Target::Structure(h) => {
                let j = self.structures.dense_index(h)?;
                let fp = self.structures.footprint[j];
                let (lo, hi) = fp.bounds();
                Some((fp.centre(), 0.5 * (hi - lo).length()))
            }
        }
    }

    /// Sends guard group `id`'s members `rows` to a ring round its goal,
    /// clear of what it guards; aircraft circle the goal.
    fn surround(&mut self, id: u32, rows: &[usize]) {
        let Some(g) = self.groups.get(id) else {
            return;
        };
        let (layer, goal, heading, guard) = (g.layer, g.goal, g.heading, g.guard);
        let Some(target) = guard else {
            return;
        };
        let slots = match layer {
            Layer::Land => {
                let size = self.guarded_at(target).map_or(0.0, |(_, s)| s);
                let (_, _, radius) = self.muster(rows);
                let spacing = 2.0 * radius + gap(layer);
                let u = &self.units;
                let members: Vec<(Vec2, u64)> =
                    rows.iter().map(|&i| (u.pos[i].xy(), u.id[i].0)).collect();
                ring(goal, heading, size + radius + spacing, spacing, &members)
            }
            Layer::Air => vec![goal; rows.len()],
        };
        self.assign(id, layer, rows, &slots, goal, Order::Guard(target));
    }

    /// Phase 2: each guard group due this tick moves to the threat to
    /// what it guards, if there is one, or else stays by it.
    pub(crate) fn guard_groups(&mut self) {
        let tick = self.tick;
        let due: Vec<u32> = self
            .groups
            .list
            .iter()
            .filter(|g| g.guard.is_some() && (tick.wrapping_add(g.id)).is_multiple_of(GUARD_PERIOD))
            .map(|g| g.id)
            .collect();
        if due.is_empty() {
            return;
        }
        for (id, rows) in self.members_of(&due) {
            if rows.is_empty() {
                continue;
            }
            let Some(g) = self.groups.get(id) else {
                continue;
            };
            let (owner, goal) = (g.owner, g.goal);
            let Some(target) = g.guard else {
                continue;
            };
            let Some((at, _)) = self.guarded_at(target) else {
                continue;
            };
            let hit = g
                .hit
                .filter(|h| tick.saturating_sub(h.tick) <= GUARD_MEMORY_TICKS);
            let reach = |layer| {
                rows.iter().any(|&i| {
                    let weapons = self.units.unit_type[i].def().weapons;
                    weapons.iter().any(|w| w.targets.hits(layer))
                })
            };
            let reach = [reach(Layer::Land), reach(Layer::Air)];
            let threat = self.nearest_threat(owner, at, reach).or_else(|| {
                let h = hit?;
                let p = self.known_target(owner, h.attacker).unwrap_or(h.from);
                ((p - at).length() <= GUARD_LEASH_M).then_some(p)
            });
            if let Some(g) = self.groups.get_mut(id) {
                g.hit = hit;
            }
            let want = threat.unwrap_or(at);
            if (want - goal).length() <= GUARD_FOLLOW_M {
                continue;
            }
            let (centre, _, _) = self.muster(&rows);
            let Some(g) = self.groups.get_mut(id) else {
                continue;
            };
            g.goal = want;
            g.routes.clear();
            if threat.is_some() {
                g.heading = heading_to(centre, want, g.heading);
                self.form(id, &rows, Order::Guard(target));
            } else {
                self.surround(id, &rows);
            }
        }
    }

    /// The nearest enemy unit `owner` detects within [`GUARD_RADIUS_M`]
    /// of `p`, on land if `reach[0]` and in the air if `reach[1]`, as a
    /// position.
    fn nearest_threat(&self, owner: u8, p: Vec2, reach: [bool; 2]) -> Option<Vec2> {
        let mut best: Option<(f32, Vec2)> = None;
        for (layer, on) in [Layer::Land, Layer::Air].into_iter().zip(reach) {
            if !on {
                continue;
            }
            let g = self.spatial.layer(layer);
            self.spatial.for_each_near(layer, p, GUARD_RADIUS_M, |e| {
                if g.owner[e] == owner {
                    return;
                }
                let q = g.pos[e];
                let d2 = (q - p).length_squared();
                if d2 <= GUARD_RADIUS_M * GUARD_RADIUS_M
                    && best.is_none_or(|b| d2 < b.0)
                    && self.intel.flags(owner, q) != 0
                {
                    best = Some((d2, q));
                }
            });
        }
        best.map(|b| b.1)
    }

    /// Phase 2: return fire. Groups answering a hit attack the shooter
    /// once their owner detects it, and stop when their time is up.
    pub(crate) fn answer_hits(&mut self) {
        let tick = self.tick;
        let mut stop: Vec<u32> = Vec::new();
        let mut attack: Vec<(u32, Target, Vec2)> = Vec::new();
        for g in &self.groups.list {
            let Some(r) = g.reply else {
                continue;
            };
            if tick >= r.until {
                stop.push(g.id);
            } else if g.attack.is_none()
                && let Some(p) = self.known_target(g.owner, r.hit.attacker)
            {
                attack.push((g.id, r.hit.attacker, p));
            }
        }
        if stop.is_empty() && attack.is_empty() {
            return;
        }
        let ids: Vec<u32> = stop
            .iter()
            .chain(attack.iter().map(|a| &a.0))
            .copied()
            .collect();
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        for (id, rows) in self.members_of(&sorted) {
            if stop.contains(&id) {
                for &i in &rows {
                    self.units.clear_order(i);
                }
                continue;
            }
            let Some(&(_, t, p)) = attack.iter().find(|a| a.0 == id) else {
                continue;
            };
            let Some(g) = self.groups.get(id) else {
                continue;
            };
            let (layer, reply) = (g.layer, g.reply);
            if rows.is_empty() {
                continue;
            }
            let new = self.order_group(layer, &rows, p, Order::Attack(t), Some(t));
            if let Some(g) = self.groups.get_mut(new) {
                g.reply = reply;
            }
        }
    }

    /// Guard groups by what they guard, for phase 6: sorted pairs of the
    /// guarded unit or structure and the group's ID.
    pub(crate) fn guarded(&self) -> Vec<(Target, u32)> {
        let mut v: Vec<(Target, u32)> = self
            .groups
            .list
            .iter()
            .filter_map(|g| Some((g.guard?, g.id)))
            .collect();
        v.sort_unstable();
        v
    }

    /// Phase 6: records a hit on `victim` with every group guarding it.
    pub(crate) fn note_hit(&mut self, guarded: &[(Target, u32)], victim: Target, by: ShotFrom) {
        if guarded.is_empty() {
            return;
        }
        let lo = guarded.partition_point(|g| g.0 < victim);
        for &(t, id) in &guarded[lo..] {
            if t != victim {
                break;
            }
            if let Some(g) = self.groups.get_mut(id) {
                g.hit = Some(Hit {
                    attacker: by.attacker,
                    from: by.from,
                    tick: self.tick,
                });
            }
        }
    }

    /// Phase 6: whether unit `i`, just hit by `by` and still alive, should
    /// answer it: it is idle (no order, no jobs, not fighting), not a
    /// builder, so the commander stays put, armed against the shooter's
    /// layer, and the shot came from within [`RETURN_FIRE_MAX_M`].
    pub(crate) fn may_answer(&self, i: usize, by: ShotFrom) -> bool {
        let u = &self.units;
        let idle = u.mv[i].group == NO_GROUP
            && u.target[i].is_none()
            && u.order[i] == Order::Move
            && !u.combat[i].engaged
            && u.work[i].jobs.is_empty()
            && !u.unit_type[i].def().is_engineer()
            && !u.unit_type[i].def().rail_bound;
        if !idle || (by.from - u.pos[i].xy()).length() > RETURN_FIRE_MAX_M {
            return false;
        }
        let layer = match by.attacker {
            Target::Unit(h) => self
                .units
                .dense_index(h)
                .map(|j| self.units.unit_type[j].def().layer),
            Target::Structure(_) => Some(Layer::Land),
        };
        let weapons = u.unit_type[i].def().weapons;
        match layer {
            Some(l) => weapons.iter().any(|w| w.targets.hits(l)),
            None => !weapons.is_empty(),
        }
    }

    /// End of phase 6: idle units hit this tick move towards where the
    /// shot came from, one group per owner, attacker and layer. A unit
    /// answers the first hit on it in event order.
    pub(crate) fn start_replies(&mut self, mut answers: Vec<(UnitHandle, ShotFrom)>) {
        if answers.is_empty() {
            return;
        }
        // Events are sorted by target, so each victim's hits are together.
        answers.dedup_by_key(|a| a.0);
        let mut rows: Vec<(u8, Target, usize, Vec2)> = answers
            .iter()
            .filter_map(|&(h, by)| {
                let i = self.units.dense_index(h)?;
                Some((self.units.owner[i], by.attacker, i, by.from))
            })
            .collect();
        rows.sort_unstable_by_key(|r| (r.0, r.1, r.2));
        let tick = self.tick;
        let mut k = 0;
        while k < rows.len() {
            let (owner, attacker, _, from) = rows[k];
            let end = k + rows[k..]
                .iter()
                .take_while(|r| r.0 == owner && r.1 == attacker)
                .count();
            let from = self.heightmap.clamp(from);
            for layer in [Layer::Land, Layer::Air] {
                let members: Vec<usize> = rows[k..end]
                    .iter()
                    .map(|r| r.2)
                    .filter(|&i| self.units.unit_type[i].def().layer == layer)
                    .collect();
                if members.is_empty() {
                    continue;
                }
                let (centre, speed, _) = self.muster(&members);
                let travel = (from - centre).length() / speed.max(1.0);
                let travel = (travel * TICK_RATE_HZ as f32) as u32;
                let id = self.order_group(layer, &members, from, Order::AttackMove, None);
                if let Some(g) = self.groups.get_mut(id) {
                    g.march = None;
                    g.reply = Some(Reply {
                        hit: Hit {
                            attacker,
                            from,
                            tick,
                        },
                        until: tick + travel + RETURN_FIRE_TICKS,
                    });
                }
            }
            k = end;
        }
    }
}
