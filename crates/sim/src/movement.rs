//! Phases 2 and 3 for movement: route requests, flow fields, steering and
//! moving.
//!
//! Phase 2 plans routes for land units that need one. Requests are keyed by
//! (group, class, sector, region), sorted and deduplicated, and the missing
//! routes are planned in parallel. It then works out which route step each
//! land unit is on, collects the flow fields those steps need, sorts and
//! deduplicates their keys, and computes the missing fields in parallel
//! into the cache. Phase 3 rebuilds the spatial grid and moves every unit
//! in parallel. Each unit reads the cache, the grids and the positions at
//! the start of the tick, and writes only its own row.

use std::collections::BTreeMap;
use std::sync::Arc;

use rayon::prelude::*;

use crate::combat::centre;
use crate::groups::{Group, Groups, Route};
use crate::heightmap::Heightmap;
use crate::math::{Vec2, Vec3};
use crate::nav::{FlowField, FlowKey, FlowSample, NavGrid, SNAP_RADIUS};
use crate::sim::{Sim, TICK_SECONDS};
use crate::slots::SlotTable;
use crate::spatial::SpatialGrid;
use crate::structures::Structures;
use crate::unit_types::{Layer, MAX_RADIUS, UnitTypeId};
use crate::units::{Combat, MoveState, NO_ROUTE, Order, Target, Units, move_flags};

/// Height aircraft cruise at above the terrain, in metres.
pub const CRUISE_ALTITUDE_M: f32 = 60.0;
/// Fastest climb or descent of an aircraft, in metres per second.
const CLIMB_RATE: f32 = 25.0;
/// Aircraft never fly lower than this above the terrain, in metres.
const MIN_AIR_CLEARANCE_M: f32 = 20.0;
/// Aircraft circle at this multiple of their tightest turn radius.
const CIRCLE_FACTOR: f32 = 1.3;

/// Gap between neighbouring formation slots, beyond the footprints.
pub const LAND_GAP_M: f32 = 4.0;
pub const AIR_GAP_M: f32 = 30.0;

/// Units closer than the sum of their radii plus this push apart.
const SEPARATION_MARGIN_M: f32 = 1.0;
/// Separation speed per metre of overlap, per second.
const SEPARATION_RATE: f32 = 2.0;
/// Idle units yield to pushes at this fraction of the rate.
const IDLE_SEPARATION: f32 = 0.5;
/// Idle units ignore pushes shorter than this per tick, so crowds settle.
const MIN_IDLE_STEP_M: f32 = 0.05;
/// Aircraft weigh separation against their heading by this.
const AIR_SEPARATION_WEIGHT: f32 = 0.1;

/// A unit on a route checks for a straight line to its slot once this
/// close, and then steers straight at it.
const FINAL_APPROACH_M: f32 = 150.0;
/// A land unit within this of its slot has arrived.
const ARRIVE_M: f32 = 0.25;

/// A tick counts as stuck when a unit with an order moves less than this
/// fraction of the step it wanted.
const STUCK_FRACTION: f32 = 0.25;
/// After this many stuck ticks in a row a unit replans, or arrives if it is
/// within [`STUCK_NEAR_M`] of its slot.
const STUCK_REPLAN: u16 = 20;
const STUCK_NEAR_M: f32 = 40.0;
/// After this many stuck ticks in a row a unit gives up its order.
const STUCK_GIVE_UP: u16 = 150;

/// Flow fields unused for this many ticks may be evicted once the cache
/// holds more than [`FLOW_CACHE_SOFT_CAP`].
const FLOW_CACHE_KEEP_TICKS: u32 = 300;
const FLOW_CACHE_SOFT_CAP: usize = 4_096;

/// Rows per `rayon` task in per-unit passes.
const MIN_LEN: usize = 256;

/// Flow fields computed so far, by key, with the tick each was last used.
///
/// The cache is derived data. A field is a pure function of its key and
/// the navigation grid, so whether a field is cached, evicted or
/// recomputed never changes a result. A `BTreeMap` keeps even eviction
/// order independent of hashing.
#[derive(Clone, Debug, Default)]
pub struct FlowCache {
    map: BTreeMap<FlowKey, (Arc<FlowField>, u32)>,
}

impl FlowCache {
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Drops every field over the given sectors (sorted).
    pub fn invalidate(&mut self, sectors: &[u32]) {
        self.map
            .retain(|k, _| sectors.binary_search(&k.sector).is_err());
    }

    fn evict(&mut self, tick: u32) {
        if self.map.len() > FLOW_CACHE_SOFT_CAP {
            self.map
                .retain(|_, (_, used)| used.saturating_add(FLOW_CACHE_KEEP_TICKS) > tick);
        }
    }
}

/// Per-tick scratch for movement. Not part of the state.
#[derive(Clone, Debug, Default)]
pub struct Scratch {
    /// Each unit's flow key this tick, if it follows a flow field.
    keys: Vec<Option<FlowKey>>,
    /// The distinct keys, sorted, and their fields.
    uniq: Vec<FlowKey>,
    fields: Vec<Arc<FlowField>>,
}

/// A route request: units in one group, class, sector and region share a
/// route.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct RouteReq {
    group: u32,
    class: u8,
    sector: u32,
    region: u8,
}

impl Sim {
    /// Phase 2: plans routes for land units that asked for one.
    pub(crate) fn plan_routes(&mut self) {
        let nav = &self.nav;
        let u = &self.units;
        let mut reqs: Vec<(RouteReq, u32)> = (0..u.len())
            .into_par_iter()
            .with_min_len(MIN_LEN)
            .filter_map(|i| {
                let m = &u.mv[i];
                if !m.has(move_flags::NEED_ROUTE) || u.target[i].is_none() {
                    return None;
                }
                let class = u.unit_type[i].def().clearance;
                let cell = nav.cell_at(u.pos[i].xy());
                let req = RouteReq {
                    group: m.group,
                    class,
                    sector: nav.sector_of_cell(cell),
                    region: nav.region(cell, class),
                };
                Some((req, i as u32))
            })
            .collect();
        if reqs.is_empty() {
            return;
        }
        reqs.sort_unstable();
        // The first row of each key, the lowest, stands for the key.
        let mut uniq: Vec<(RouteReq, u32)> = reqs.clone();
        uniq.dedup_by_key(|r| r.0);

        // Reuse a group's route with the same key, or plan a new one.
        let existing: Vec<Option<u16>> = uniq
            .iter()
            .map(|(r, _)| {
                let g = self.groups.get(r.group)?;
                g.routes
                    .iter()
                    .position(|x| (x.class, x.sector, x.region) == (r.class, r.sector, r.region))
                    .map(|k| k as u16)
            })
            .collect();
        let planned: Vec<Option<Route>> = uniq
            .par_iter()
            .zip(&existing)
            .map(|(&(r, row), have)| {
                if have.is_some() {
                    return None;
                }
                let g = self.groups.get(r.group)?;
                let start = u.pos[row as usize].xy();
                Some(Route {
                    class: r.class,
                    sector: r.sector,
                    region: r.region,
                    path: nav.find_path(start, g.goal, r.class),
                })
            })
            .collect();
        let mut index = Vec::with_capacity(uniq.len());
        for ((r, _), (have, route)) in uniq.iter().zip(existing.into_iter().zip(planned)) {
            let k = match (have, route, self.groups.get_mut(r.group)) {
                (Some(k), _, _) => k,
                (None, Some(route), Some(g)) => {
                    g.routes.push(route);
                    (g.routes.len() - 1) as u16
                }
                _ => NO_ROUTE,
            };
            index.push(k);
        }

        let u = &mut self.units;
        for (req, row) in reqs {
            let i = row as usize;
            let k = uniq.partition_point(|(r, _)| *r < req);
            let route = index[k];
            let m = &mut u.mv[i];
            m.route = route;
            m.step = 0;
            m.flags = move_flags::CHECK_LINE;
            // If the route ends short of the goal, move a slot that cannot
            // be reached along with it.
            let Some(g) = self.groups.get(m.group) else {
                continue;
            };
            let Some(path) = g
                .routes
                .get(usize::from(route))
                .and_then(|r| r.path.as_ref())
            else {
                continue;
            };
            if path.goal == g.goal {
                continue;
            }
            let class = req.class;
            let here = self.nav.component(self.nav.cell_at(u.pos[i].xy()), class);
            let reachable = |p: Vec2| self.nav.component(self.nav.cell_at(p), class) == here;
            if !reachable(u.dest[i]) {
                let moved = self.heightmap.clamp(u.dest[i] + (path.goal - g.goal));
                let cell = self.nav.cell_at(moved);
                u.dest[i] = match self.nav.nearest_passable(cell, class, SNAP_RADIUS) {
                    Some(c) if reachable(self.nav.cell_centre(c)) => self.nav.cell_centre(c),
                    _ => path.goal,
                };
            }
        }
    }

    /// Phase 2: finds each land unit's route step and the flow field it
    /// needs, then fills the cache with the missing fields.
    pub(crate) fn prepare_flow(&mut self) {
        let nav = &self.nav;
        let groups = &self.groups;
        let u = &mut self.units;
        let (pos, target, dest, types) = (&u.pos, &u.target, &u.dest, &u.unit_type);
        let scratch = &mut self.scratch;
        u.mv.par_iter_mut()
            .enumerate()
            .with_min_len(MIN_LEN)
            .map(|(i, m)| {
                let t = types[i].def();
                if t.layer != Layer::Land || target[i].is_none() {
                    return None;
                }
                step_for(nav, groups, pos[i].xy(), dest[i], t.clearance, m)
            })
            .collect_into_vec(&mut scratch.keys);

        scratch.uniq.clear();
        scratch.uniq.extend(scratch.keys.iter().flatten());
        scratch.uniq.sort_unstable();
        scratch.uniq.dedup();
        let cache = &mut self.flow_cache;
        let missing: Vec<FlowKey> = scratch
            .uniq
            .iter()
            .filter(|k| !cache.map.contains_key(k))
            .copied()
            .collect();
        let computed: Vec<Arc<FlowField>> = missing
            .par_iter()
            .map(|&k| Arc::new(nav.flow_field(k)))
            .collect();
        let tick = self.tick;
        for (k, f) in missing.into_iter().zip(computed) {
            cache.map.insert(k, (f, tick));
        }
        scratch.fields.clear();
        for k in &scratch.uniq {
            let entry = cache.map.get_mut(k).expect("just filled");
            entry.1 = tick;
            scratch.fields.push(entry.0.clone());
        }
        cache.evict(tick);
    }

    /// Phase 2: copies positions to `prev_pos` and sorts units into the
    /// spatial grid by them.
    pub(crate) fn rebuild_spatial(&mut self) {
        let u = &mut self.units;
        u.prev_pos.copy_from_slice(&u.pos);
        self.spatial.rebuild(&u.prev_pos, &u.unit_type, &u.owner);
    }

    /// Phase 3: steers and moves every unit. Each unit reads the positions
    /// at the start of the tick and writes only its own row.
    pub(crate) fn move_units(&mut self) {
        let Units {
            pos,
            prev_pos,
            heading,
            target,
            dest,
            unit_type,
            mv,
            order,
            combat,
            slots,
            ..
        } = &mut self.units;
        let ctx = MoveCtx {
            map: &self.heightmap,
            nav: &self.nav,
            grid: &self.spatial,
            groups: &self.groups,
            scratch: &self.scratch,
            prev: prev_pos,
            types: unit_type,
            dest,
            combat,
            slots,
            structures: &self.structures,
        };
        (
            pos.par_iter_mut(),
            heading.par_iter_mut(),
            target.par_iter_mut(),
            mv.par_iter_mut(),
            order.par_iter_mut(),
        )
            .into_par_iter()
            .enumerate()
            .with_min_len(MIN_LEN)
            .for_each(|(i, (pos, heading, target, mv, order))| {
                let row = Row {
                    i,
                    pos,
                    heading,
                    target,
                    mv,
                    order,
                };
                match ctx.types[i].def().layer {
                    Layer::Land => ctx.move_land(row),
                    Layer::Air => ctx.move_air(row),
                }
            });
    }
}

/// Works out a land unit's route step from where it stands and returns the
/// flow field it should follow, if any. Updates the unit's step and flags.
fn step_for(
    nav: &NavGrid,
    groups: &Groups,
    p: Vec2,
    dest: Vec2,
    class: u8,
    m: &mut MoveState,
) -> Option<FlowKey> {
    if m.has(move_flags::NEED_ROUTE) {
        return None;
    }
    if m.has(move_flags::CHECK_LINE) {
        m.flags &= !move_flags::CHECK_LINE;
        if nav.line_clear(p, dest, class) {
            m.flags |= move_flags::DIRECT;
        }
    }
    if m.has(move_flags::DIRECT) {
        return None;
    }
    let path = groups
        .get(m.group)?
        .routes
        .get(usize::from(m.route))?
        .path
        .as_ref()?;
    if (dest - p).length_squared() < FINAL_APPROACH_M * FINAL_APPROACH_M
        && nav.line_clear(p, dest, class)
    {
        m.flags |= move_flags::DIRECT;
        return None;
    }
    let sector = nav.sector_of_cell(nav.cell_at(p));
    let from = usize::from(m.step).min(path.steps.len());
    let found = (from..path.steps.len())
        .find(|&k| path.steps[k].sector == sector)
        .or_else(|| (0..from).rev().find(|&k| path.steps[k].sector == sector));
    let Some(k) = found else {
        // Off the route: plan a new one from here.
        m.flags |= move_flags::NEED_ROUTE;
        return None;
    };
    m.step = k as u16;
    Some(nav.step_key(&path.steps, k, class))
}

/// Shared, read-only inputs to the movement pass.
struct MoveCtx<'a> {
    map: &'a Heightmap,
    nav: &'a NavGrid,
    grid: &'a SpatialGrid,
    groups: &'a Groups,
    scratch: &'a Scratch,
    prev: &'a [Vec3],
    types: &'a [UnitTypeId],
    dest: &'a [Vec2],
    combat: &'a [Combat],
    slots: &'a SlotTable,
    structures: &'a Structures,
}

/// The columns of one unit that the movement pass writes.
struct Row<'a> {
    i: usize,
    pos: &'a mut Vec3,
    heading: &'a mut f32,
    target: &'a mut Option<Vec2>,
    mv: &'a mut MoveState,
    order: &'a mut Order,
}

impl Row<'_> {
    fn arrive(&mut self) {
        *self.target = None;
        *self.mv = MoveState::IDLE;
        *self.order = Order::Move;
    }

    /// Whether a land unit holds still to fight: it is engaged, under an
    /// order that stops for that.
    fn holds(&self, c: &Combat) -> bool {
        c.engaged && self.target.is_some() && *self.order != Order::Move
    }
}

impl MoveCtx<'_> {
    fn group(&self, m: &MoveState) -> Option<&Group> {
        self.groups.get(m.group)
    }

    /// The summed push from overlapping neighbours in the same layer, in
    /// metres of overlap.
    fn separation(&self, i: usize, layer: Layer, p: Vec2, radius: f32) -> Vec2 {
        let g = self.grid.layer(layer);
        let reach = radius + MAX_RADIUS + SEPARATION_MARGIN_M;
        let mut push = Vec2::ZERO;
        self.grid.for_each_near(layer, p, reach, |e| {
            let j = g.rows[e] as usize;
            if j == i {
                return;
            }
            let d = p - g.pos[e];
            let min = radius + g.radius[e] + SEPARATION_MARGIN_M;
            let dist_sq = d.length_squared();
            if dist_sq >= min * min {
                return;
            }
            if dist_sq > 1e-6 {
                let dist = dist_sq.sqrt();
                push += d * ((min - dist) / dist);
            } else {
                // On top of each other: split along x by row order.
                let side = if i < j { 1.0 } else { -1.0 };
                push += Vec2::new(side * min * 0.5, 0.0);
            }
        });
        push
    }

    fn flow(&self, i: usize) -> Option<&FlowField> {
        let key = self.scratch.keys.get(i).copied().flatten()?;
        let k = self.scratch.uniq.binary_search(&key).ok()?;
        Some(&self.scratch.fields[k])
    }

    /// Whether a land unit may step from `a` to `b`: `b`'s cell is open to
    /// it, and a diagonal step between cells does not cut a blocked corner.
    fn can_step(&self, a: Vec2, b: Vec2, class: u8) -> bool {
        let nav = self.nav;
        let (ax, ay) = nav.cell_xy(a);
        let (bx, by) = nav.cell_xy(b);
        let open = |x: u32, y: u32| nav.passable(y * nav.cols() + x, class);
        open(bx, by) && (ax == bx || ay == by || (open(bx, ay) && open(ax, by)))
    }

    /// The furthest of `want`, or its x-only or y-only part, that the unit
    /// can step to; otherwise it stays put.
    fn slide(&self, from: Vec2, want: Vec2, class: u8) -> Vec2 {
        if self.can_step(from, want, class) {
            return want;
        }
        let along_x = Vec2::new(want.x, from.y);
        let along_y = Vec2::new(from.x, want.y);
        let (first, second) = if (want.x - from.x).abs() >= (want.y - from.y).abs() {
            (along_x, along_y)
        } else {
            (along_y, along_x)
        };
        if self.can_step(from, first, class) {
            first
        } else if self.can_step(from, second, class) {
            second
        } else {
            from
        }
    }

    /// Where an armed aircraft heads to engage, if anywhere: the position
    /// of its first weapon's target, unless it is on a plain move order.
    fn chase(&self, i: usize, row: &Row) -> Option<Vec2> {
        if row.target.is_some() && *row.order == Order::Move {
            return None;
        }
        match self.combat[i].weapons.iter().find_map(|w| w.target)? {
            Target::Unit(h) => {
                let j = self.slots.resolve(h.index, h.generation)?;
                Some(centre(self.prev[j], self.types[j].def()).xy())
            }
            Target::Structure(h) => {
                let j = self.structures.dense_index(h)?;
                Some(self.structures.footprint[j].centre())
            }
        }
    }

    fn move_land(&self, mut row: Row) {
        let i = row.i;
        let t = self.types[i].def();
        let p = self.prev[i].xy();
        let push = self.separation(i, Layer::Land, p, t.radius) * SEPARATION_RATE;
        let holding = row.holds(&self.combat[i]);

        let mut v;
        let mut exact = None;
        let mut wanted = 0.0;
        let mut dist = 0.0;
        if row.target.is_some() && !holding {
            let speed = self.group(row.mv).map_or(t.max_speed, |g| g.speed);
            let to_dest = self.dest[i] - p;
            dist = to_dest.length();
            let straight = if dist > 1e-6 {
                to_dest / dist
            } else {
                Vec2::ZERO
            };
            let m = &mut *row.mv;
            let dir = if m.has(move_flags::NEED_ROUTE) {
                // Waits a tick for phase 2 to plan.
                Vec2::ZERO
            } else if let Some(field) = self.flow(i) {
                match field.sample(p) {
                    FlowSample::Dir(d) => d,
                    FlowSample::Arrived => {
                        m.flags |= move_flags::DIRECT;
                        straight
                    }
                    FlowSample::Unreachable => {
                        m.flags |= move_flags::NEED_ROUTE;
                        Vec2::ZERO
                    }
                }
            } else {
                // Direct, or no route exists: head straight for the slot.
                straight
            };
            let step = speed * TICK_SECONDS;
            wanted = step.min(dist);
            if dir == straight && dist <= step && push == Vec2::ZERO {
                exact = Some(self.dest[i]);
            }
            v = dir * speed + push;
        } else {
            v = push * IDLE_SEPARATION;
            if (v * TICK_SECONDS).length_squared() < MIN_IDLE_STEP_M * MIN_IDLE_STEP_M {
                v = Vec2::ZERO;
            }
        }
        let max = t.max_speed;
        let speed_sq = v.length_squared();
        if speed_sq > max * max {
            v = v * (max / speed_sq.sqrt());
        }
        let want = exact.unwrap_or_else(|| self.map.clamp(p + v * TICK_SECONDS));
        let next = if want == p {
            p
        } else {
            self.slide(p, want, t.clearance)
        };

        let moved = next - p;
        let moved_len = moved.length();
        if moved_len > 1e-4 {
            *row.heading = libm::atan2f(moved.y, moved.x);
        }
        *row.pos = next.extend(self.map.sample(next));

        if row.target.is_none() || holding {
            return;
        }
        if next == self.dest[i] || (self.dest[i] - next).length_squared() < ARRIVE_M * ARRIVE_M {
            row.arrive();
            return;
        }
        let m = &mut *row.mv;
        if moved_len < STUCK_FRACTION * wanted {
            m.stuck = m.stuck.saturating_add(1);
        } else {
            m.stuck = 0;
        }
        if m.stuck >= STUCK_GIVE_UP || (m.stuck >= STUCK_REPLAN && dist < STUCK_NEAR_M) {
            row.arrive();
        } else if m.stuck == STUCK_REPLAN {
            m.flags = move_flags::NEED_ROUTE;
        }
    }

    fn move_air(&self, mut row: Row) {
        let i = row.i;
        let t = self.types[i].def();
        let prev = self.prev[i];
        let p = prev.xy();
        let dest = self.dest[i];
        let speed = match row.target {
            Some(_) => self.group(row.mv).map_or(t.max_speed, |g| g.speed),
            None => t.max_speed,
        };
        let circle = speed / t.turn_rate * CIRCLE_FACTOR;
        let chase = self.chase(i, &row);
        let dest = chase.unwrap_or(dest);
        let to_dest = dest - p;
        let dist = to_dest.length();
        if row.target.is_some() && chase.is_none() && dist <= circle {
            row.arrive();
        }
        let desired = if row.target.is_some() || chase.is_some() || dist > 2.0 * circle {
            to_dest
        } else if dist > 1e-3 {
            // Circle counter-clockwise, pulled back onto the circle.
            let out = (p - dest) / dist;
            let tangent = Vec2::new(-out.y, out.x);
            tangent + out * ((circle - dist) / circle)
        } else {
            heading_vec(*row.heading)
        };
        let push = self.separation(i, Layer::Air, p, t.radius);
        let desired = desired / desired.length().max(1e-6) + push * AIR_SEPARATION_WEIGHT;

        let want = libm::atan2f(desired.y, desired.x);
        let max_turn = t.turn_rate * TICK_SECONDS;
        let turn = wrap_angle(want - *row.heading).clamp(-max_turn, max_turn);
        let h = wrap_angle(*row.heading + turn);
        let next = self.map.clamp(p + heading_vec(h) * (speed * TICK_SECONDS));
        let ground = self.map.sample(next);
        let climb = CLIMB_RATE * TICK_SECONDS;
        let z = prev.z + (ground + CRUISE_ALTITUDE_M - prev.z).clamp(-climb, climb);
        *row.heading = h;
        *row.pos = next.extend(z.max(ground + MIN_AIR_CLEARANCE_M));
    }
}

fn heading_vec(h: f32) -> Vec2 {
    Vec2::new(libm::cosf(h), libm::sinf(h))
}

/// Wraps an angle into `[-π, π]`. Inputs here are within `[-3π, 3π]`.
fn wrap_angle(a: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    if a > PI {
        a - TAU
    } else if a < -PI {
        a + TAU
    } else {
        a
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{Command, CommandKind};

    /// Every cached field must equal a fresh computation: a field over a
    /// sector whose cells changed must be dropped, never served stale.
    fn assert_cache_fresh(sim: &Sim) {
        for (key, (field, _)) in &sim.flow_cache.map {
            assert!(**field == sim.nav.flow_field(*key), "stale field {key:?}");
        }
    }

    #[test]
    fn structures_invalidate_cached_flow_fields() {
        // 128 × 128 cells: four sectors a side.
        let map = Arc::new(Heightmap::flat(129, 129));
        let mut sim = Sim::new(3, map);
        let mut seq = 0;
        let mut cmd = |sim: &mut Sim, tick, kind| {
            seq += 1;
            sim.insert_command(Command {
                tick,
                player: 0,
                seq,
                kind,
            })
            .unwrap();
        };
        for i in 0..6 {
            let pos = Vec2::new(60.0 + 20.0 * i as f32, 100.0);
            let unit_type = UnitTypeId::MAIN_BATTLE_TANK;
            cmd(&mut sim, 0, CommandKind::DebugSpawn { pos, unit_type });
        }
        // A wall with a gap at the top, so the route needs flow fields.
        for k in 0..4 {
            // Rows 28k to 28k + 27, so the wall covers rows 0 to 111.
            let pos = Vec2::new(640.0, 140.0 + 280.0 * k as f32);
            let size = Vec2::new(20.0, 280.0);
            cmd(&mut sim, 0, CommandKind::DebugPlaceStructure { pos, size });
        }
        sim.tick();
        let units = (0..sim.units.len())
            .map(|i| sim.units.handle_at(i))
            .collect();
        let target = Vec2::new(1100.0, 1100.0);
        cmd(&mut sim, 1, CommandKind::Move { units, target });
        for _ in 0..20 {
            sim.tick();
            assert_cache_fresh(&sim);
        }
        assert!(sim.flow_cache.len() > 0, "the route uses flow fields");

        // Drop a structure into the sector the units are crossing. Its
        // fields go at once, and the ones computed next see the structure.
        let pos = Vec2::new(250.0, 250.0);
        let size = Vec2::new(30.0, 30.0);
        let sector = sim.nav.sector_of_cell(sim.nav.cell_at(pos));
        let tick = sim.tick;
        cmd(
            &mut sim,
            tick,
            CommandKind::DebugPlaceStructure { pos, size },
        );
        let before = sim
            .flow_cache
            .map
            .keys()
            .filter(|k| k.sector == sector)
            .count();
        assert!(before > 0, "the units follow a field over the sector");
        sim.tick();
        assert!(sim.flow_cache.map.keys().all(|k| k.sector != sector));
        // The gap closes too: the goal becomes unreachable.
        let pos = Vec2::new(640.0, 1200.0);
        let size = Vec2::new(20.0, 160.0);
        let tick = sim.tick;
        cmd(
            &mut sim,
            tick,
            CommandKind::DebugPlaceStructure { pos, size },
        );
        for _ in 0..200 {
            sim.tick();
            assert_cache_fresh(&sim);
            sim.check_invariants().unwrap();
        }
        assert_eq!(sim.stats().structures_placed, 6);
        assert!(
            sim.units.pos.iter().all(|p| p.x < 640.0),
            "none got through"
        );
    }
}
