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
//! the start of the tick, and writes only its own row. Aircraft fly in
//! [`flight`].

pub(crate) mod flight;
pub(crate) mod march;
pub(crate) mod trace;

use std::cell::RefCell;
use std::sync::{Arc, OnceLock};

use rayon::prelude::*;

use crate::groups::{Group, Groups, Route};
use crate::heightmap::Heightmap;
use crate::math::{Vec2, Vec3};
use crate::nav::{FastMap, FlowField, FlowKey, FlowSample, FlowTarget, NavGrid, Path, SNAP_RADIUS};
use crate::sim::{Sim, TICK_SECONDS};
use crate::slots::SlotTable;
use crate::spatial::{MAX_STEP_M, SpatialGrid};
use crate::structures::Structures;
use crate::unit_types::{Layer, UnitType, UnitTypeId};
use crate::units::{
    Combat, EntityId, Fight, MoveState, NO_GROUP, NO_ROUTE, Order, Target, Units, move_flags,
};

/// Gap between neighbouring formation slots, beyond the footprints.
pub const LAND_GAP_M: f32 = 4.0;
pub const AIR_GAP_M: f32 = 30.0;

/// Units closer than the sum of their radii plus this push apart.
const SEPARATION_MARGIN_M: f32 = 1.0;
/// Each land unit moves out of an overlap by this share of it per tick, so
/// two units clear most of it between them in one tick. A unit standing
/// still moves out of a moving friend's way by [`YIELD`] of their overlap,
/// and the friend by [`PUSHER`].
const SHARE: f32 = 0.4;
const YIELD: f32 = 0.5;
const PUSHER: f32 = 0.1;
/// A moving land unit closes at most this share of the gap to a
/// neighbour per tick, so two units coming head on do not overlap.
const CLOSE: f32 = 0.4;
/// A marching unit nearer than this share of its step to where it steers
/// waits for its block. Friends treat it as one that stands still.
const WAIT_SHARE: f32 = 0.25;
/// How far a moving unit drives into a still friend's footprint to push
/// it aside.
const PUSH_DEPTH_M: f32 = 1.0;
/// Idle units ignore pushes shorter than this per tick, so crowds settle.
const MIN_IDLE_STEP_M: f32 = 0.05;
/// Aircraft weigh separation against their heading by this.
const AIR_SEPARATION_WEIGHT: f32 = 0.1;

/// A unit on a route checks for a straight line to its slot once this
/// close, and then steers straight at it.
const FINAL_APPROACH_M: f32 = 150.0;
/// A land unit within this of its slot has arrived.
const ARRIVE_M: f32 = 0.25;

/// A marching unit nearer than this to its station is never stuck.
const ON_STATION_M: f32 = 10.0;

/// A tick counts as stuck when a unit with an order moves less than this
/// fraction of the step it wanted along its way.
const STUCK_FRACTION: f32 = 0.25;
/// A unit's stuck score rises by [`STUCK_UP`] each stuck tick and falls
/// by 1 each other tick, so a unit jostled to and fro in a crowd, stuck
/// every other tick, still counts as stuck.
const STUCK_UP: u16 = 2;
/// At this score a unit replans, or arrives if it is within
/// [`STUCK_NEAR_M`] of its slot: 20 stuck ticks in a row.
const STUCK_REPLAN: u16 = 20 * STUCK_UP;
const STUCK_NEAR_M: f32 = 40.0;
/// At this score a unit gives up its order: 150 stuck ticks in a row.
const STUCK_GIVE_UP: u16 = 150 * STUCK_UP;

/// Flow fields unused for this many ticks may be evicted once the cache
/// holds more than [`FLOW_CACHE_SOFT_CAP`].
const FLOW_CACHE_KEEP_TICKS: u32 = 300;
const FLOW_CACHE_SOFT_CAP: usize = 4_096;
/// The route cache starts afresh once it holds this many routes.
const ROUTE_CACHE_CAP: usize = 4_096;

/// How fast a land unit's hull turns to the way it goes, and to its target
/// in a fight, in radians per second. It moves the way it steers at once.
const HULL_TURN: f32 = 5.0;
const FIGHT_TURN: f32 = 1.2;
/// A front-line unit in a fight drives forward at this speed for
/// [`JOCKEY_TICKS`], stops for as long, drives back and stops again.
const JOCKEY_SPEED: f32 = 2.0;
const JOCKEY_TICKS: u32 = 15;
/// Larger types stand still.
const JOCKEY_RADIUS_M: f32 = 12.0;

/// Rows per `rayon` task in per-unit passes.
const MIN_LEN: usize = 256;

/// Flow fields computed so far, by key, with the tick each was last used.
///
/// The cache is derived data. A field is a pure function of its key and
/// the navigation grid, so whether a field is cached, evicted or
/// recomputed never changes a result.
#[derive(Clone, Debug, Default)]
pub struct FlowCache {
    map: FastMap<FlowKey, (Arc<FlowField>, u32)>,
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

/// The routes planned since the navigation grid last changed. Units stuck in
/// a crowd ask for the same route again and again.
///
/// Derived data, as [`FlowCache`] is: a route is a pure function of its key,
/// the grid, and the crowds that its search asked about.
#[derive(Clone, Debug, Default)]
pub struct RouteCache {
    map: FastMap<RouteKey, KeptRoute>,
}

/// A route, and what was known of the crowds when it was planned.
#[derive(Clone, Debug, PartialEq)]
struct KeptRoute {
    path: Option<Path>,
    /// Each sector edge whose queue the search asked for, with the units it
    /// was told of. The same answers give the same route.
    asked: Vec<(u32, u32)>,
}

impl KeptRoute {
    fn plan(nav: &NavGrid, key: RouteKey, crowd: impl Fn(u32) -> u32) -> Self {
        let (class, start, x, y) = key;
        let goal = Vec2::new(f32::from_bits(x), f32::from_bits(y));
        let asked = RefCell::new(Vec::new());
        let path = nav.find_path_in_crowd(nav.cell_centre(start), goal, class, |edge| {
            let units = crowd(edge);
            asked.borrow_mut().push((edge, units));
            units
        });
        let mut asked = asked.into_inner();
        asked.sort_unstable();
        asked.dedup();
        Self { path, asked }
    }

    /// Whether planning it again among these crowds would give it again.
    fn holds(&self, crowd: impl Fn(u32) -> u32) -> bool {
        self.asked.iter().all(|&(edge, units)| crowd(edge) == units)
    }
}

/// Clearance class, start cell, and the bits of the goal's coordinates.
type RouteKey = (u8, u32, u32, u32);

impl RouteCache {
    pub fn clear(&mut self) {
        self.map.clear();
    }
}

/// Per-tick scratch for movement. Not part of the state.
#[derive(Clone, Debug, Default)]
pub struct Scratch {
    /// Each unit's flow key this tick, if it follows a flow field.
    keys: Vec<Option<FlowKey>>,
    /// Where that key stands in the two lists below. The keys of the
    /// marches' anchors, `leads`, come after the units'.
    slot: Vec<u32>,
    /// The place of each distinct key in them, and the keys and their
    /// fields, in the order the units come to them.
    places: FastMap<FlowKey, u32>,
    uniq: Vec<FlowKey>,
    fields: Vec<Arc<FlowField>>,
    /// Whether each unit moves this tick: it has a goal and is not holding
    /// to fight.
    moving: Vec<bool>,
    /// Each unit's velocity at the start of the tick, for aircraft that
    /// lead their targets.
    vel0: Vec<Vec3>,
    /// For each air group with members on the move, sorted by group ID:
    /// the centre of its slowest members, which faster aircraft escort.
    pace: Vec<(u32, Vec2)>,
    /// How each member of a marching group moves this tick, by row.
    stations: Vec<Option<march::Station>>,
    /// The flow key of each marching group's anchor that follows a flow
    /// field, sorted by group ID.
    leads: Vec<(u32, FlowKey)>,
}

/// How deeply units of one layer overlap, for checks and benchmarks. For
/// each unit, its *penetration* is the deepest overlap of its footprint
/// circle with a neighbour's, as a fraction of its own radius.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Overlap {
    /// Units in the layer.
    pub units: u32,
    /// Units that overlap a neighbour at all.
    pub overlapping: u32,
    /// Mean penetration over every unit in the layer, overlapping or not.
    pub mean: f32,
    /// Deepest penetration of any unit.
    pub max: f32,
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

/// How many units are on their way over each sector edge.
///
/// Only a search that meets a narrow gap asks, so nothing is counted before
/// the first question, and a group's own part only when that group asks.
pub(crate) struct Crowds<'a> {
    groups: &'a [Group],
    mv: &'a [MoveState],
    edges: usize,
    counts: OnceLock<Counts>,
    /// Each group's units by edge, sorted, in the order of `groups`.
    parts: Vec<OnceLock<Vec<(u32, u32)>>>,
}

struct Counts {
    /// Each group's members.
    members: Vec<u32>,
    /// Where each group's routes start in `routes`.
    first: Vec<usize>,
    /// For each route, the units on it and the earliest step any is on.
    routes: Vec<(u32, u16)>,
    /// Units by `owner * edges + edge`.
    load: Vec<u32>,
}

impl<'a> Crowds<'a> {
    fn new(groups: &'a [Group], mv: &'a [MoveState], edges: usize) -> Self {
        Self {
            groups,
            mv,
            edges,
            counts: OnceLock::new(),
            parts: vec![OnceLock::new(); groups.len()],
        }
    }

    fn counts(&self) -> &Counts {
        self.counts.get_or_init(|| {
            let mut members = vec![0u32; self.groups.len()];
            let mut first = Vec::with_capacity(self.groups.len());
            let mut len = 0;
            for g in self.groups {
                first.push(len);
                len += g.routes.len();
            }
            let mut routes = vec![(0, u16::MAX); len];
            // Neighbouring rows are often of one group.
            let mut last = (NO_GROUP, None);
            for m in self.mv {
                if m.group == NO_GROUP {
                    continue;
                }
                if m.group != last.0 {
                    let k = self.groups.binary_search_by_key(&m.group, |g| g.id);
                    last = (m.group, k.ok());
                }
                let Some(k) = last.1 else {
                    continue;
                };
                members[k] += 1;
                if !m.has(move_flags::NEED_ROUTE | move_flags::WAITING)
                    && usize::from(m.route) < self.groups[k].routes.len()
                {
                    let r = &mut routes[first[k] + usize::from(m.route)];
                    *r = (r.0 + 1, r.1.min(m.step));
                }
            }
            let owners = (self.groups.iter().map(|g| usize::from(g.owner) + 1).max()).unwrap_or(0);
            let mut counts = Counts {
                members,
                first,
                routes,
                load: Vec::new(),
            };
            let mut load = vec![0; owners * self.edges];
            for (k, g) in self.groups.iter().enumerate() {
                let row = &mut load[usize::from(g.owner) * self.edges..][..self.edges];
                counts.each_crossing(k, g, |edge, units| row[edge as usize] += units);
            }
            counts.load = load;
            counts
        })
    }

    /// The units that group `g` would queue with at each edge, its own
    /// members included.
    pub(crate) fn on_way(&self, g: &Group) -> impl Fn(u32) -> u32 + '_ {
        let (owner, id) = (usize::from(g.owner), g.id);
        move |edge| {
            let c = self.counts();
            let all = c.load[owner * self.edges + edge as usize];
            let Ok(k) = self.groups.binary_search_by_key(&id, |g| g.id) else {
                return all;
            };
            let part = self.parts[k].get_or_init(|| {
                let mut part = Vec::new();
                c.each_crossing(k, &self.groups[k], |edge, units| part.push((edge, units)));
                part.sort_unstable();
                part.dedup_by(|b, a| {
                    let same = a.0 == b.0;
                    if same {
                        a.1 += b.1;
                    }
                    same
                });
                part
            });
            let own = (part.binary_search_by_key(&edge, |p| p.0)).map_or(0, |k| part[k].1);
            c.members[k] + all - own
        }
    }
}

impl Counts {
    /// Calls `f` with each edge still ahead of the units on each route of
    /// group `g`, the one at `k`, and the number of those units.
    fn each_crossing(&self, k: usize, g: &Group, mut f: impl FnMut(u32, u32)) {
        for (r, &(units, step)) in g.routes.iter().zip(&self.routes[self.first[k]..]) {
            let Some(path) = r.path.as_ref().filter(|_| units > 0) else {
                continue;
            };
            for s in path.steps.iter().skip(usize::from(step)) {
                if let FlowTarget::Span { edge, .. } = s.target {
                    f(edge, units);
                }
            }
        }
    }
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
        let crowds = self.crowds();
        let wanted: Vec<Option<(RouteKey, &Group)>> = (uniq.iter().zip(&existing))
            .map(|(&(r, row), have)| {
                if have.is_some() {
                    return None;
                }
                let g = self.groups.get(r.group)?;
                let start = nav.cell_at(u.pos[row as usize].xy());
                Some(((r.class, start, g.goal.x.to_bits(), g.goal.y.to_bits()), g))
            })
            .collect();
        let cache = &self.route_cache.map;
        let planned: Vec<Option<(RouteKey, KeptRoute)>> = wanted
            .par_iter()
            .map(|w| {
                let (key, g) = (*w)?;
                let crowd = crowds.on_way(g);
                if cache.get(&key).is_some_and(|r| r.holds(&crowd)) {
                    return None;
                }
                Some((key, KeptRoute::plan(nav, key, crowd)))
            })
            .collect();
        let routes: Vec<Option<Option<Path>>> = (wanted.iter().zip(&planned))
            .map(|(w, new)| match new {
                Some((_, r)) => Some(r.path.clone()),
                None => w.as_ref().map(|(key, _)| cache[key].path.clone()),
            })
            .collect();
        let cache = &mut self.route_cache.map;
        if cache.len() > ROUTE_CACHE_CAP {
            cache.clear();
        }
        cache.extend(planned.into_iter().flatten());
        let mut index = Vec::with_capacity(uniq.len());
        for ((r, _), (have, path)) in uniq.iter().zip(existing.into_iter().zip(routes)) {
            let route = path.map(|path| Route {
                class: r.class,
                sector: r.sector,
                region: r.region,
                path,
            });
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

    /// Each player's land units on the way over every sector edge, for
    /// routes to go round the busy gaps.
    pub(crate) fn crowds(&self) -> Crowds<'_> {
        Crowds::new(
            &self.groups.list,
            &self.units.mv,
            self.nav.edge_count() as usize,
        )
    }

    /// Phase 2: finds each land unit's route step and the flow field it
    /// needs, then fills the cache with the missing fields.
    pub(crate) fn prepare_flow(&mut self) {
        self.march_flow();
        let nav = &self.nav;
        let groups = &self.groups;
        let map = &self.heightmap;
        let u = &mut self.units;
        let (pos, target, dest, types) = (&u.pos, &u.target, &u.dest, &u.unit_type);
        let (order, combat) = (&u.order, &u.combat);
        let scratch = &mut self.scratch;
        u.mv.par_iter_mut()
            .enumerate()
            .with_min_len(MIN_LEN)
            .map(|(i, m)| {
                let t = types[i].def();
                if t.layer != Layer::Land || target[i].is_none() {
                    return (None, None);
                }
                let p = pos[i].xy();
                if let Some(g) = groups.get(m.group)
                    && let Some(march) = &g.march
                {
                    if holds(&combat[i], &target[i], &order[i]) {
                        return (None, None);
                    }
                    let (key, s) = march::member_step(nav, map, groups, g, march, p, dest[i], t, m);
                    return (key, Some(s));
                }
                (step_for(nav, groups, p, dest[i], t.clearance, m), None)
            })
            .unzip_into_vecs(&mut scratch.keys, &mut scratch.stations);

        scratch.uniq.clear();
        scratch.places.clear();
        scratch.slot.clear();
        let leads = scratch.leads.iter().map(|l| Some(l.1));
        for key in scratch.keys.iter().copied().chain(leads) {
            scratch.slot.push(key.map_or(u32::MAX, |k| {
                *scratch.places.entry(k).or_insert_with(|| {
                    scratch.uniq.push(k);
                    scratch.uniq.len() as u32 - 1
                })
            }));
        }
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

    /// How deeply the units of a layer overlap now. A measurement only: it
    /// builds a grid of its own and changes nothing.
    pub fn overlap(&self, layer: Layer) -> Overlap {
        let u = &self.units;
        let mut grid = SpatialGrid::new(self.heightmap.extent());
        grid.rebuild(&u.pos, &u.unit_type, &u.owner);
        let g = grid.layer(layer);
        let deepest: Vec<f32> = (0..g.rows.len())
            .into_par_iter()
            .with_min_len(MIN_LEN)
            .map(|a| {
                let (p, r) = (g.pos[a], g.radius[a]);
                let mut depth = 0.0f32;
                grid.for_each_near(layer, p, r + g.max_radius, |b| {
                    if b != a {
                        let gap = (p - g.pos[b]).length() - r - g.radius[b];
                        depth = depth.max(-gap);
                    }
                });
                (depth / r).min(2.0)
            })
            .collect();
        let units = deepest.len() as u32;
        Overlap {
            units,
            overlapping: deepest.iter().filter(|&&d| d > 0.0).count() as u32,
            mean: deepest.iter().sum::<f32>() / units.max(1) as f32,
            max: deepest.iter().copied().fold(0.0, f32::max),
        }
    }

    /// Phase 3: steers and moves every unit. Each unit reads the positions
    /// at the start of the tick and writes only its own row.
    pub(crate) fn move_units(&mut self) {
        let Units {
            id,
            pos,
            prev_pos,
            heading,
            vel,
            yaw_rate,
            target,
            dest,
            unit_type,
            owner,
            mv,
            order,
            combat,
            fight,
            slots,
            ..
        } = &mut self.units;
        let (stations, at) = (&self.scratch.stations, &*prev_pos);
        (&*target, &*order, &*combat)
            .into_par_iter()
            .enumerate()
            .with_min_len(MIN_LEN)
            .map(|(i, (t, o, c))| {
                t.is_some()
                    && !holds(c, t, o)
                    && !stations[i].is_some_and(|s| {
                        let near = WAIT_SHARE * s.speed * TICK_SECONDS;
                        s.at.is_some_and(|a| (a - at[i].xy()).length_squared() < near * near)
                    })
            })
            .collect_into_vec(&mut self.scratch.moving);
        self.scratch.vel0.clone_from(vel);
        air_pace(
            &mut self.scratch.pace,
            &self.groups,
            unit_type,
            target,
            mv,
            prev_pos,
        );
        let ctx = MoveCtx {
            tick: self.tick,
            ids: id,
            owner,
            map: &self.heightmap,
            nav: &self.nav,
            grid: &self.spatial,
            groups: &self.groups,
            scratch: &self.scratch,
            prev: prev_pos,
            types: unit_type,
            dest,
            combat,
            fight,
            slots,
            structures: &self.structures,
        };
        (
            pos.par_iter_mut(),
            heading.par_iter_mut(),
            vel.par_iter_mut(),
            yaw_rate.par_iter_mut(),
            target.par_iter_mut(),
            mv.par_iter_mut(),
            order.par_iter_mut(),
        )
            .into_par_iter()
            .enumerate()
            .with_min_len(MIN_LEN)
            .for_each(|(i, (pos, heading, vel, yaw_rate, target, mv, order))| {
                let row = Row {
                    i,
                    pos,
                    heading,
                    vel,
                    yaw_rate,
                    target,
                    mv,
                    order,
                };
                let t = ctx.types[i].def();
                match t.layer {
                    // A railway gun is driven after this pass.
                    Layer::Land if t.rail_bound => {}
                    Layer::Land => ctx.move_land(row),
                    Layer::Air => ctx.move_air(row),
                }
            });
    }
}

/// Fills `pace` with the centre of each air group's slowest members that
/// are still on the move, sorted by group ID, in row order within each.
fn air_pace(
    pace: &mut Vec<(u32, Vec2)>,
    groups: &Groups,
    types: &[UnitTypeId],
    target: &[Option<Vec2>],
    mv: &[MoveState],
    pos: &[Vec3],
) {
    let mut rows: Vec<(u32, u32)> = Vec::new();
    for (i, t) in types.iter().enumerate() {
        let def = t.def();
        let group = mv[i].group;
        if def.layer != Layer::Air || target[i].is_none() || group == NO_GROUP {
            continue;
        }
        if groups.get(group).is_some_and(|g| def.max_speed <= g.speed) {
            rows.push((group, i as u32));
        }
    }
    rows.sort_unstable();
    pace.clear();
    for run in rows.chunk_by(|a, b| a.0 == b.0) {
        let mut sum = Vec2::ZERO;
        for &(_, i) in run {
            sum += pos[i as usize].xy();
        }
        pace.push((run[0].0, sum / run.len() as f32));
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

/// Whether a land unit may step from `a` to `b`: `b`'s cell is open to
/// it, and a diagonal step between cells does not cut a blocked corner.
fn can_step(nav: &NavGrid, a: Vec2, b: Vec2, class: u8) -> bool {
    let (ax, ay) = nav.cell_xy(a);
    let (bx, by) = nav.cell_xy(b);
    let open = |x: u32, y: u32| nav.passable(y * nav.cols() + x, class);
    open(bx, by) && (ax == bx || ay == by || (open(bx, ay) && open(ax, by)))
}

/// The furthest of `want`, or its x-only or y-only part, that the unit
/// can step to; otherwise it stays put.
fn slide(nav: &NavGrid, from: Vec2, want: Vec2, class: u8) -> Vec2 {
    if can_step(nav, from, want, class) {
        return want;
    }
    let along_x = Vec2::new(want.x, from.y);
    let along_y = Vec2::new(from.x, want.y);
    let (first, second) = if (want.x - from.x).abs() >= (want.y - from.y).abs() {
        (along_x, along_y)
    } else {
        (along_y, along_x)
    };
    if can_step(nav, from, first, class) {
        first
    } else if can_step(nav, from, second, class) {
        second
    } else {
        from
    }
}

/// Shared, read-only inputs to the movement pass.
struct MoveCtx<'a> {
    tick: u32,
    ids: &'a [EntityId],
    owner: &'a [u8],
    map: &'a Heightmap,
    nav: &'a NavGrid,
    grid: &'a SpatialGrid,
    groups: &'a Groups,
    scratch: &'a Scratch,
    prev: &'a [Vec3],
    types: &'a [UnitTypeId],
    dest: &'a [Vec2],
    combat: &'a [Combat],
    fight: &'a [Option<Fight>],
    slots: &'a SlotTable,
    structures: &'a Structures,
}

/// The columns of one unit that the movement pass writes.
struct Row<'a> {
    i: usize,
    pos: &'a mut Vec3,
    heading: &'a mut f32,
    vel: &'a mut Vec3,
    yaw_rate: &'a mut f32,
    target: &'a mut Option<Vec2>,
    mv: &'a mut MoveState,
    order: &'a mut Order,
}

impl Row<'_> {
    /// Ends the unit's move order where it stands, or, if `wait`, keeps
    /// it in its group to wait for the next waypoint or by what it
    /// guards.
    fn arrive(&mut self, wait: bool) {
        *self.target = None;
        if wait {
            *self.mv = MoveState {
                route: NO_ROUTE,
                step: 0,
                flags: move_flags::WAITING,
                stuck: 0,
                ..*self.mv
            };
        } else {
            *self.mv = MoveState::IDLE;
            *self.order = Order::Move;
        }
    }
}

/// Whether a land unit holds still to fight: it is engaged, under an order
/// that stops for that.
fn holds(c: &Combat, target: &Option<Vec2>, order: &Order) -> bool {
    c.engaged && target.is_some() && *order != Order::Move
}

impl MoveCtx<'_> {
    fn group(&self, m: &MoveState) -> Option<&Group> {
        self.groups.get(m.group)
    }

    /// Whether a unit that reaches its slot waits in its group.
    fn waits(&self, m: &MoveState) -> bool {
        self.group(m).is_some_and(Group::keeps_members)
    }

    /// The summed push from overlapping neighbours in the same layer, in
    /// metres of overlap.
    fn separation(&self, i: usize, layer: Layer, p: Vec2, radius: f32) -> Vec2 {
        let g = self.grid.layer(layer);
        let reach = radius + g.max_radius + SEPARATION_MARGIN_M;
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

    /// The step, in metres, that moves a land unit out of its neighbours'
    /// footprints, and its `drive` for the tick with the part that would
    /// run into them taken out.
    ///
    /// Each overlapping pair moves apart along the line between them, a
    /// step the two units share: equally between two moving or two still
    /// units, and mostly by the still one, which steps aside, when a unit
    /// moves into a friend that stands still. A moving unit closes only a
    /// share of the gap to each neighbour, so it slides past instead of
    /// running into it, but drives a little into a still friend to push it
    /// aside. Every unit reads only the state at the start of the tick.
    fn land_correction(&self, i: usize, p: Vec2, t: &UnitType, drive: Vec2) -> (Vec2, Vec2) {
        let g = self.grid.layer(Layer::Land);
        // Beyond this gap, closing a share of it allows the whole drive.
        let look = (drive.length() / CLOSE).max(SEPARATION_MARGIN_M);
        let reach = t.radius + g.max_radius + look;
        let near_base = t.radius + look;
        let min_base = t.radius + SEPARATION_MARGIN_M;
        let mut acc = Contact {
            i,
            me: self.scratch.moving[i],
            owner: self.owner[i],
            radius: t.radius,
            push: Vec2::ZERO,
            drive,
        };
        self.grid.for_each_near(Layer::Land, p, reach, |e| {
            // Most entries are too far to matter: reject them here, and
            // handle the few near ones out of line, which keeps this loop
            // as tight as a plain distance test.
            let d = p - g.pos[e];
            let dist_sq = d.length_squared();
            let rj = g.radius[e];
            let near = rj + near_base;
            let min = rj + min_base;
            if dist_sq < near * near && (dist_sq < min * min || d.dot(drive) < 0.0) {
                self.contact(&mut acc, e, d, dist_sq);
            }
        });
        // Never shoved further than the unit could drive.
        let shove = t.max_speed * TICK_SECONDS;
        let mut push = acc.push;
        let push_sq = push.length_squared();
        if push_sq > shove * shove {
            push = push * (shove / push_sq.sqrt());
        }
        (push, acc.drive)
    }

    /// Adds a near neighbour, grid entry `e` at offset `d` from the unit,
    /// to the unit's push and limits its drive.
    #[inline(never)]
    fn contact(&self, c: &mut Contact, e: usize, d: Vec2, dist_sq: f32) {
        let g = self.grid.layer(Layer::Land);
        let touch = c.radius + g.radius[e];
        let min = touch + SEPARATION_MARGIN_M;
        let (i, j) = (c.i, g.rows[e] as usize);
        if j == i {
            return;
        }
        let role = if c.me == self.scratch.moving[j] || c.owner != g.owner[e] {
            Role::Even
        } else if c.me {
            Role::Push
        } else {
            Role::Yield
        };
        let share = match role {
            Role::Even => SHARE,
            Role::Push => PUSHER,
            Role::Yield => YIELD,
        };
        if dist_sq <= 1e-6 {
            // On top of each other: split along x by row order.
            let side = if i < j { 1.0 } else { -1.0 };
            c.push += Vec2::new(side * share * min, 0.0);
            return;
        }
        let dist = dist_sq.sqrt();
        let n = d / dist;
        if dist < min {
            let away = if role == Role::Yield {
                // The mover heads for its station, or roughly for its slot.
                let at = self.scratch.stations[j].and_then(|s| s.at);
                let to = at.unwrap_or(self.dest[j]) - self.prev[j].xy();
                let len = to.length();
                if len > 1e-3 {
                    yield_dir(n, to / len, i < j)
                } else {
                    n
                }
            } else {
                n
            };
            c.push += away * (share * (min - dist));
        }
        // Close a share of the gap to a neighbour that may come the other
        // way, and what a friend adds to it by driving on, or all of it and
        // [`PUSH_DEPTH_M`] more to a friend that steps aside.
        let into = -c.drive.dot(n);
        let allowed = match role {
            Role::Push => dist - touch + PUSH_DEPTH_M,
            Role::Even | Role::Yield => {
                // In a marching block, a friend that drives on leaves room
                // behind it. Elsewhere friends may stop at any time.
                let marches = self.scratch.stations[i].is_some();
                let away = if marches && c.owner == g.owner[e] {
                    -self.scratch.vel0[j].xy().dot(n) * TICK_SECONDS
                } else {
                    0.0
                };
                (dist - touch) * CLOSE + away.max(0.0)
            }
        }
        .max(0.0);
        if into > allowed {
            c.drive += n * (into - allowed);
        }
    }

    /// The way from `p` to what the unit's first armed weapon with a target
    /// aims at.
    fn aim(&self, i: usize, p: Vec2) -> Option<Vec2> {
        let target = self.combat[i].weapons.iter().find_map(|w| w.target)?;
        let at = match target {
            Target::Unit(h) => self.prev[self.slots.resolve(h.index, h.generation)?].xy(),
            Target::Structure(h) => {
                self.structures.footprint[self.structures.dense_index(h)?].centre()
            }
        };
        let d = at - p;
        (d.length_squared() > 1.0).then_some(d)
    }

    /// The drive of a land unit that stands to fight: tanks and walkers
    /// with guns on the front line shift to and fro along their hull
    /// between shots, each in its own time. Guns that fire from afar, and
    /// the largest types, stand still.
    fn jockey(&self, i: usize, t: &UnitType, heading: f32) -> Vec2 {
        if march::rank(t) != 0 || t.radius > JOCKEY_RADIUS_M {
            return Vec2::ZERO;
        }
        let phase = (self.tick.wrapping_add(self.ids[i].0 as u32 * 37)) % (4 * JOCKEY_TICKS);
        let way = match phase / JOCKEY_TICKS {
            0 => 1.0,
            2 => -1.0,
            _ => return Vec2::ZERO,
        };
        let speed = JOCKEY_SPEED.min(t.max_speed * 0.5);
        heading_vec(heading) * (way * speed * TICK_SECONDS)
    }

    fn flow(&self, i: usize) -> Option<&FlowField> {
        let k = *self.scratch.slot.get(i)?;
        self.scratch.fields.get(k as usize).map(|f| &**f)
    }

    fn move_land(&self, mut row: Row) {
        let i = row.i;
        let t = self.types[i].def();
        let p = self.prev[i].xy();
        let holding = holds(&self.combat[i], row.target, row.order);

        // This tick's step, in metres.
        let mut v;
        let mut exact = None;
        let mut wanted = 0.0;
        let mut dist = 0.0;
        // Whether the unit has nearly caught up with its station, where
        // standing still is not being stuck.
        let mut on_station = false;
        let mut ahead = Vec2::ZERO;
        if row.target.is_some() && !holding {
            let station = self.scratch.stations[i];
            let speed = match station {
                Some(s) => s.speed,
                None => self.group(row.mv).map_or(t.max_speed, |g| g.speed),
            };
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
            let mut dir = dir;
            if let Some(at) = station.and_then(|s| s.at) {
                let to = at - p;
                let gap = to.length();
                dir = if gap > 1e-3 { to / gap } else { Vec2::ZERO };
                wanted = step.min(gap);
                on_station = gap < ON_STATION_M;
            }
            ahead = dir;
            let (push, drive) = self.land_correction(i, p, t, dir * wanted);
            if station.is_none()
                && dir == straight
                && dist <= step
                && push == Vec2::ZERO
                && drive == dir * wanted
            {
                exact = Some(self.dest[i]);
            }
            v = drive + push;
            // Marching units in contact answer each other's last step, and
            // would swing to and fro every other tick. The mean with the
            // unit's own last step cancels that.
            if station.is_some() && v != dir * wanted {
                v = (v + self.scratch.vel0[i].xy() * TICK_SECONDS) * 0.5;
            }
        } else {
            let drive = match holding {
                true => self.jockey(i, t, *row.heading),
                false => Vec2::ZERO,
            };
            let (push, drive) = self.land_correction(i, p, t, drive);
            v = push + drive;
            if v.length_squared() < MIN_IDLE_STEP_M * MIN_IDLE_STEP_M {
                v = Vec2::ZERO;
            }
        }
        let v_sq = v.length_squared();
        if v_sq > MAX_STEP_M * MAX_STEP_M {
            v = v * (MAX_STEP_M / v_sq.sqrt());
        }
        let want = exact.unwrap_or_else(|| self.map.clamp(p + v));
        let next = if want == p {
            p
        } else {
            slide(self.nav, p, want, t.clearance)
        };

        let moved = next - p;
        let moved_len = moved.length();
        // The hull turns towards the way it goes, and a unit that stands to
        // fight turns to its target.
        let face = if holding {
            self.aim(i, p).map(|d| (d, FIGHT_TURN))
        } else {
            (moved_len > 1e-4).then_some((moved, HULL_TURN))
        };
        if let Some((d, rate)) = face {
            let most = rate * TICK_SECONDS;
            let off = wrap_angle(libm::atan2f(d.y, d.x) - *row.heading);
            *row.heading = wrap_angle(*row.heading + off.clamp(-most, most));
        }
        let z = self.map.sample(next);
        *row.vel = (moved / TICK_SECONDS).extend((z - self.prev[i].z) / TICK_SECONDS);
        *row.pos = next.extend(z);

        if row.target.is_none() || holding {
            return;
        }
        if next == self.dest[i] || (self.dest[i] - next).length_squared() < ARRIVE_M * ARRIVE_M {
            let wait = self.waits(row.mv);
            row.arrive(wait);
            return;
        }
        let m = &mut *row.mv;
        // Progress counts only along the way: a unit jostled in a crowd
        // is stuck too.
        let before = m.stuck;
        if !on_station && moved.dot(ahead) < STUCK_FRACTION * wanted {
            m.stuck = m.stuck.saturating_add(STUCK_UP);
        } else {
            m.stuck = m.stuck.saturating_sub(1);
        }
        // A member in the ranks may be hemmed in for long, but the block
        // carries it along, or leaves it behind to follow the route.
        let in_ranks = self.scratch.stations[i].is_some_and(|s| s.at.is_some());
        if in_ranks {
            m.stuck = m.stuck.min(STUCK_GIVE_UP - 1);
        }
        if m.stuck >= STUCK_GIVE_UP || (m.stuck >= STUCK_REPLAN && dist < STUCK_NEAR_M) {
            let wait = self.waits(row.mv);
            row.arrive(wait);
        } else if before < STUCK_REPLAN && m.stuck >= STUCK_REPLAN {
            m.flags = move_flags::NEED_ROUTE;
        }
    }
}

/// One land unit's neighbour pass: who it is, and its push and drive so
/// far.
struct Contact {
    i: usize,
    me: bool,
    owner: u8,
    radius: f32,
    push: Vec2,
    drive: Vec2,
}

/// How two overlapping land units share the step apart.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    /// Both move, or both stand, or they are enemies: they share it.
    Even,
    /// This unit moves into a friend that stands: it pushes on.
    Push,
    /// This unit stands and a moving friend comes into it: it steps aside.
    Yield,
}

/// The way a unit steps out of a moving friend's way: away from the
/// friend, `n`, turned towards the side of the friend's way `f` when the
/// unit is ahead of it. A unit dead ahead steps left if `left`.
fn yield_dir(n: Vec2, f: Vec2, left: bool) -> Vec2 {
    let ahead = n.dot(f);
    if ahead <= 0.0 {
        return n;
    }
    let side = n - f * ahead;
    let len = side.length();
    let side = if len > 1e-3 {
        side / len
    } else if left {
        Vec2::new(-f.y, f.x)
    } else {
        Vec2::new(f.y, -f.x)
    };
    let dir = n + side * ahead;
    dir / dir.length()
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

    /// Every cached field and route must equal a fresh computation: one that
    /// a change to the grid could alter must be dropped, never served stale.
    fn assert_cache_fresh(sim: &Sim) {
        for (key, (field, _)) in &sim.flow_cache.map {
            assert!(**field == sim.nav.flow_field(*key), "stale field {key:?}");
        }
        for (&key, kept) in &sim.route_cache.map {
            let told = |edge| {
                let k = kept.asked.binary_search_by_key(&edge, |a| a.0);
                kept.asked[k.expect("the same questions")].1
            };
            assert_eq!(*kept, KeptRoute::plan(&sim.nav, key, told), "stale route");
        }
    }

    /// A lone group queues with nobody but itself.
    #[test]
    fn a_group_counts_itself_once_in_a_crowd() {
        let mut sim = Sim::new(3, Arc::new(Heightmap::flat(129, 129)));
        let cmd = |sim: &mut Sim, seq, kind| {
            let tick = sim.current_tick();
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
            let unit_type = UnitTypeId::LIGHT_TANK;
            cmd(&mut sim, i, CommandKind::DebugSpawn { pos, unit_type });
        }
        sim.tick();
        let units = (0..6).map(|i| sim.units.handle_at(i)).collect();
        let target = Vec2::new(1100.0, 1100.0);
        cmd(&mut sim, 0, CommandKind::Move { units, target });
        sim.tick();
        let crowds = sim.crowds();
        let load = &crowds.counts().load;
        assert!(load.contains(&6), "the group is on its way over an edge");
        let on_way = crowds.on_way(&sim.groups.list[0]);
        for (edge, &units) in load.iter().enumerate() {
            assert!(units == 0 || units == 6);
            assert_eq!(on_way(edge as u32), 6);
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
        assert!(!sim.route_cache.map.is_empty(), "the route is kept");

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
