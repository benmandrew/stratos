//! Marching in formation.
//!
//! A land group on an attack-move or a patrol of at least [`MIN_MARCH_M`]
//! marches as a block. Its
//! *anchor*, a point with no unit, follows the group's route, and each
//! member steers to its *station*: its formation slot, laid round the
//! anchor instead of the goal and turned to the anchor's heading. The
//! anchor's pace follows the share of members in place, so the front waits
//! for the tail, and a group that comes out of a gap forms up again.
//!
//! Once a few of the front rows fight, the block breaks ranks: the rest
//! close in along the route at their own best speed, and the anchor keeps
//! level with them, so that they form up again round it after the fight. A
//! member far from its station,
//! or with no clear line to it, follows the group's route instead. Near
//! the goal the march ends, and the members go to their slots there.

use rayon::prelude::*;

use super::{Scratch, heading_vec, slide, step_for, wrap_angle};
use crate::groups::{Group, Groups, Route, WaypointKind};
use crate::heightmap::Heightmap;
use crate::math::Vec2;
use crate::nav::{FlowField, FlowKey, FlowSample, NavGrid, SNAP_RADIUS};
use crate::sim::{Sim, TICK_SECONDS};
use crate::unit_types::{Layer, UnitType, WeaponKind};
use crate::units::{MoveState, NO_GROUP, NO_ROUTE, Order, move_flags};

/// The fewest members that march in formation.
const MIN_MEMBERS: usize = 3;
/// A group with less than this to go does not form up: it closes in at once,
/// each unit at its own best speed. A wave that formed up this near a
/// defended base did it under fire, and traded a third worse.
const MIN_MARCH_M: f32 = 1_200.0;
/// A march that ends within this distance of the goal may lay its slots
/// afresh.
const ARRIVED_M: f32 = 150.0;
/// The march ends once the anchor is this near the goal.
const END_M: f32 = 60.0;
/// A route that ends this far short of the goal is not marched.
const SHORT_M: f32 = 100.0;
/// The anchor's top speed, as a share of the group's, which leaves the
/// slowest members some speed to catch up with.
const ANCHOR_SPEED: f32 = 0.92;
/// Members catch up at up to this many times the group's speed.
const CATCH_UP: f32 = 1.6;
/// A member no further than this behind its station, or to its side, is in
/// place.
const IN_PLACE_M: f32 = 25.0;
/// A member further than this from its station does not hold the anchor
/// back.
const STRAGGLER_M: f32 = 400.0;
/// A member steers straight at its station from within this distance.
const STATION_M: f32 = 150.0;
/// The anchor's pace with every member out of place. Large armies are never
/// all in place, so a much lower pace held them on the way for most of a
/// match. The ramp up to full pace is cut off below it, so pace rises above
/// it only from 76% of members in place.
const CREEP: f32 = 0.8;
/// Full pace at this share of members in place. The ramp to it starts at
/// [`SHARE_CREEP`].
const SHARE_FULL: f32 = 0.85;
const SHARE_CREEP: f32 = 0.4;
/// Ticks between two counts of the members in place.
const COUNT_PERIOD: u32 = 5;
/// Most change of pace at each count.
const PACE_STEP: f32 = 0.1;
/// Ticks between two checks for a straight way to the goal.
const LINE_PERIOD: u32 = 10;
/// The block turns no faster than this, in radians per second, and slowly
/// enough that its ends move at no more than [`WHEEL`] of its speed.
const TURN_RATE: f32 = 0.25;
const WHEEL: f32 = 0.7;
/// A block that ends its march this far off the facing it set out with, in
/// radians, takes new slots at the goal.
const REFORM_ANGLE: f32 = 0.5;
/// Blocked ticks until the anchor replans, and until the march ends.
const ANCHOR_REPLAN: u16 = 30;
const ANCHOR_GIVE_UP: u16 = 100;
/// The shares of a station's offset to the side that a member tries, for a
/// block that passes a gap narrower than itself.
const SQUEEZE: [f32; 3] = [1.0, 0.5, 0.15];

/// A widest block, in metres, that fits between most landforms.
const MAX_WIDTH_M: f32 = 260.0;
/// Direct-fire units that reach further than this stand behind the front.
const FRONT_RANGE_M: f32 = 400.0;

/// The block breaks ranks while this share of its members, all of them
/// direct-fire units, are in a fight.
const CONTACT: f32 = 0.05;

/// The state of a group's march.
#[derive(Clone, Debug, PartialEq)]
pub struct March {
    /// The point the members' stations lie round.
    pub anchor: Vec2,
    /// The way the block faces, in radians.
    pub heading: f32,
    /// The anchor's speed, as a share of its top speed.
    pub pace: f32,
    /// Whether the block has broken ranks for a fight.
    pub contact: bool,
    /// Half the block's width, in metres.
    pub half_width: f32,
    /// The clearance class of the widest member, which the anchor keeps.
    pub class: u8,
    /// Where the anchor is on the group's routes. Its `group` is the
    /// group's own ID.
    pub lead: MoveState,
}

impl March {
    /// Whether every field is within what [`Sim::begin_march`] and the
    /// march itself can make, for a group with this many routes.
    pub(crate) fn is_sane(&self, g: &Group, nav: &NavGrid) -> bool {
        let flags = move_flags::NEED_ROUTE | move_flags::DIRECT;
        g.layer == Layer::Land
            && (1..=crate::nav::MAX_CLEARANCE).contains(&self.class)
            && nav.passable(nav.cell_at(self.anchor), self.class)
            && self.heading.is_finite()
            && self.heading.abs() <= std::f32::consts::PI + 1e-3
            && (0.0..=1.0).contains(&self.pace)
            && self.half_width.is_finite()
            && self.half_width >= 0.0
            && self.lead.group == g.id
            && self.lead.flags & !flags == 0
            && (self.lead.route == NO_ROUTE || usize::from(self.lead.route) < g.routes.len())
    }

    /// The station of a member of group `g` whose slot at the goal is
    /// `dest`, with its offset to the side scaled by `squeeze`. It is on
    /// the map, so that a block can march along the edge.
    pub(super) fn station(&self, map: &Heightmap, g: &Group, dest: Vec2, squeeze: f32) -> Vec2 {
        let from = heading_vec(g.heading);
        let to = heading_vec(self.heading);
        let off = dest - g.goal;
        let along = off.dot(from);
        let side = off.dot(Vec2::new(-from.y, from.x)) * squeeze;
        map.clamp(self.anchor + to * along + Vec2::new(-to.y, to.x) * side)
    }
}

/// How a member of a marching group moves this tick.
#[derive(Clone, Copy, Debug)]
pub(super) struct Station {
    /// Straight to this point, or along its route if `None`.
    pub at: Option<Vec2>,
    /// Its top speed.
    pub speed: f32,
}

/// Which row of the block a unit type stands in: 0 for direct fire, then
/// anti-air, then long range, and last the unarmed.
pub(super) fn rank(t: &UnitType) -> u8 {
    let ground = |w: &&crate::unit_types::Weapon| w.targets.hits(Layer::Land);
    let front = |w: &crate::unit_types::Weapon| {
        w.range <= FRONT_RANGE_M
            && !matches!(w.kind, WeaponKind::Ballistic | WeaponKind::Homing { .. })
    };
    if t.weapons.is_empty() {
        3
    } else if t.weapons.iter().filter(ground).any(front) {
        0
    } else if t.weapons.iter().any(|w| ground(&w)) {
        2
    } else {
        1
    }
}

/// Slots of a block that marches to a fight, round `goal`: wider than it is
/// deep, with the direct-fire types in the front rows, then anti-air, then
/// artillery, and the unarmed last. Within a type of row, members keep
/// their places as in [`crate::groups::formation`].
pub(crate) fn block(
    goal: Vec2,
    heading: f32,
    spacing: f32,
    members: &[(Vec2, u64, &UnitType)],
) -> Vec<Vec2> {
    let n = members.len();
    if n == 0 {
        return Vec::new();
    }
    let widest = ((MAX_WIDTH_M / spacing) as usize + 1).max(1);
    let mut cols = 1;
    while cols * cols < 4 * n && cols < widest {
        cols += 1;
    }
    let cols = cols.min(n);
    let rows = n.div_ceil(cols);
    let fwd = heading_vec(heading);
    let left = Vec2::new(-fwd.y, fwd.x);
    let place = |i: usize, axis: Vec2| members[i].0.dot(axis);
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        rank(members[a].2)
            .cmp(&rank(members[b].2))
            .then(place(b, fwd).total_cmp(&place(a, fwd)))
            .then(members[a].1.cmp(&members[b].1))
    });
    let mut slots = vec![Vec2::ZERO; n];
    for (r, row) in order.chunks_mut(cols).enumerate() {
        row.sort_by(|&a, &b| {
            place(a, left)
                .total_cmp(&place(b, left))
                .then(members[a].1.cmp(&members[b].1))
        });
        let forward = ((rows - 1) as f32 * 0.5 - r as f32) * spacing;
        let m = row.len();
        for (c, &i) in row.iter().enumerate() {
            let side = (c as f32 - (m - 1) as f32 * 0.5) * spacing;
            slots[i] = goal + fwd * forward + left * side;
        }
    }
    slots
}

/// Moves a block as a whole so that it lies on the map, where its slots
/// would otherwise be pushed onto the edge one by one, on top of each other.
pub(crate) fn keep_on_map(slots: &mut [Vec2], extent: Vec2) {
    let shift = |axis: fn(&Vec2) -> f32, end: f32| {
        let lo = slots.iter().map(axis).fold(f32::INFINITY, f32::min);
        let hi = slots.iter().map(axis).fold(f32::NEG_INFINITY, f32::max);
        (end - hi).min(0.0).max(-lo)
    };
    if slots.is_empty() {
        return;
    }
    let by = Vec2::new(shift(|p| p.x, extent.x), shift(|p| p.y, extent.y));
    for p in slots {
        *p += by;
    }
}

/// The middle value, which a few far-off members do not move.
fn median(mut v: Vec<f32>) -> f32 {
    v.sort_by(f32::total_cmp);
    v[v.len() / 2]
}

/// Where a member of a marching group heads this tick, and the flow field
/// it needs if it follows the route.
#[expect(clippy::too_many_arguments, reason = "one unit's columns")]
pub(super) fn member_step(
    nav: &NavGrid,
    map: &Heightmap,
    groups: &Groups,
    g: &Group,
    march: &March,
    p: Vec2,
    dest: Vec2,
    t: &UnitType,
    m: &mut MoveState,
) -> (Option<FlowKey>, Station) {
    m.flags &= !move_flags::DIRECT;
    let catch_up = t.max_speed.min(g.speed * CATCH_UP);
    let fwd = heading_vec(march.heading);
    let mut speed = catch_up;
    if !m.has(move_flags::NEED_ROUTE) && !march.contact {
        for (k, squeeze) in SQUEEZE.into_iter().enumerate() {
            let mut to = march.station(map, g, dest, squeeze) - p;
            let along = to.dot(fwd);
            if along < 0.0 {
                // Ahead of its station: it lets the block come up.
                to -= fwd * along;
                if k == 0 {
                    speed = (g.speed * 0.5).min(t.max_speed);
                }
            }
            if to.length_squared() <= STATION_M * STATION_M
                && nav.line_clear(p, p + to, t.clearance)
            {
                let at = Some(p + to);
                return (
                    None,
                    Station {
                        at,
                        speed: catch_up,
                    },
                );
            }
        }
    }
    // The straight line to the slot at the goal is for after the march.
    let check = m.flags & move_flags::CHECK_LINE;
    m.flags &= !move_flags::CHECK_LINE;
    let key = step_for(nav, groups, p, dest, t.clearance, m);
    m.flags |= check;
    (key, Station { at: None, speed })
}

impl Sim {
    /// Starts group `id`'s march, once its members `rows` have their slots
    /// under `order`, or clears it if the group does not march.
    pub(crate) fn begin_march(&mut self, id: u32, rows: &[usize], order: Order) {
        let march = self.new_march(id, rows, order);
        if let Some(g) = self.groups.get_mut(id) {
            g.march = march;
        }
    }

    fn new_march(&self, id: u32, rows: &[usize], order: Order) -> Option<March> {
        let g = self.groups.get(id)?;
        let kind = g.plan.get(usize::from(g.current))?.kind;
        if g.layer != Layer::Land
            || order != Order::AttackMove
            || kind == WaypointKind::Move
            || g.keeps_still()
            || rows.len() < MIN_MEMBERS
        {
            return None;
        }
        let u = &self.units;
        let mid = Vec2::new(
            median(rows.iter().map(|&i| u.pos[i].x).collect()),
            median(rows.iter().map(|&i| u.pos[i].y).collect()),
        );
        if (g.goal - mid).length() < MIN_MARCH_M {
            return None;
        }
        let class = rows.iter().map(|&i| u.unit_type[i].def().clearance).max()?;
        let mut cell = self.nav.cell_at(mid);
        let mut anchor = mid;
        if !self.nav.passable(cell, class) {
            cell = self.nav.nearest_passable(cell, class, SNAP_RADIUS)?;
            anchor = self.nav.cell_centre(cell);
        }
        let comp = self.nav.component(cell, class);
        let near = rows.iter().filter(|&&i| {
            let c = self.nav.cell_at(u.pos[i].xy());
            self.nav
                .component(c, u.unit_type[i].def().clearance)
                .is_some()
                && (self.nav.component(c, class) == comp || !self.nav.passable(c, class))
        });
        if near.count() * 2 < rows.len() {
            return None;
        }
        let fwd = heading_vec(g.heading);
        let left = Vec2::new(-fwd.y, fwd.x);
        let half_width = rows
            .iter()
            .map(|&i| (u.dest[i] - g.goal).dot(left).abs())
            .fold(0.0, f32::max);
        Some(March {
            anchor,
            heading: libm::atan2f(fwd.y, fwd.x),
            pace: CREEP,
            contact: false,
            half_width,
            class,
            lead: MoveState {
                group: id,
                flags: move_flags::NEED_ROUTE,
                ..MoveState::IDLE
            },
        })
    }

    /// Phase 2, after the members' routes: a route for each anchor that
    /// needs one, shared with the members where it can be.
    pub(crate) fn plan_marches(&mut self) {
        let due =
            |g: &Group| (g.march.as_ref()).is_some_and(|m| m.lead.has(move_flags::NEED_ROUTE));
        if !self.groups.list.iter().any(due) {
            return;
        }
        // Which route each such anchor takes: one that its group has, or a
        // new one.
        let (crowds, nav) = (self.crowds(), &self.nav);
        let found: Vec<(usize, Result<usize, Route>)> = (self.groups.list.par_iter().enumerate())
            .filter(|(_, g)| due(g))
            .filter_map(|(i, g)| {
                let march = g.march.as_ref()?;
                let cell = nav.cell_at(march.anchor);
                let (sector, region) = (nav.sector_of_cell(cell), nav.region(cell, march.class));
                let have = (g.routes.iter())
                    .position(|r| (r.class, r.sector, r.region) == (march.class, sector, region));
                let route = have.ok_or_else(|| Route {
                    class: march.class,
                    sector,
                    region,
                    path: nav.find_path_in_crowd(
                        march.anchor,
                        g.goal,
                        march.class,
                        crowds.on_way(g),
                    ),
                });
                Some((i, route))
            })
            .collect();
        let mut ended = Vec::new();
        for (i, route) in found {
            let g = &mut self.groups.list[i];
            let k = route.unwrap_or_else(|new| {
                g.routes.push(new);
                g.routes.len() - 1
            });
            let Some(march) = &mut g.march else {
                continue;
            };
            let path = g.routes[k].path.as_ref();
            if path.is_none_or(|p| (p.goal - g.goal).length() > SHORT_M) {
                ended.push(g.id);
                continue;
            }
            march.lead = MoveState {
                group: g.id,
                route: k as u16,
                // Kept, so that an anchor that no route helps gives up.
                stuck: march.lead.stuck,
                ..MoveState::IDLE
            };
        }
        self.end_marches(&ended);
    }

    /// The flow fields the anchors need this tick, by group.
    pub(super) fn march_flow(&mut self) {
        let mut keys = std::mem::take(&mut self.scratch.leads);
        keys.clear();
        for i in 0..self.groups.list.len() {
            let g = &self.groups.list[i];
            let Some(march) = &g.march else {
                continue;
            };
            let mut lead = march.lead;
            let due = self.tick.wrapping_add(g.id).is_multiple_of(LINE_PERIOD);
            if due && !lead.has(move_flags::DIRECT) && self.wide_line(march, g.goal) {
                lead.flags |= move_flags::DIRECT;
            }
            let (at, class) = (march.anchor, march.class);
            if let Some(k) = step_for(&self.nav, &self.groups, at, g.goal, class, &mut lead) {
                keys.push((g.id, k));
            }
            if let Some(march) = &mut self.groups.list[i].march {
                march.lead = lead;
            }
        }
        self.scratch.leads = keys;
    }

    /// Whether the way to `goal` is straight and open over most of the
    /// block's width.
    fn wide_line(&self, march: &March, goal: Vec2) -> bool {
        let d = goal - march.anchor;
        let len = d.length();
        if len < 1.0 {
            return true;
        }
        let side = Vec2::new(-d.y, d.x) * (0.7 * march.half_width / len);
        [Vec2::ZERO, side, side * -1.0].into_iter().all(|s| {
            let a = self.heightmap.clamp(march.anchor + s);
            // The goal's own ground may be narrower than the block.
            let b = self.heightmap.clamp(goal + s - d * (END_M / len).min(1.0));
            self.nav.line_clear(a, b, march.class)
        })
    }

    /// Phase 3, after the units: moves each anchor, sets its pace, and ends
    /// the marches that have reached their goal.
    pub(crate) fn move_marches(&mut self) {
        if self.groups.list.iter().all(|g| g.march.is_none()) {
            return;
        }
        if self.tick.is_multiple_of(COUNT_PERIOD) {
            self.count_marches();
        }
        let mut ended = Vec::new();
        let (nav, map, scratch) = (&self.nav, &self.heightmap, &self.scratch);
        for g in &mut self.groups.list {
            let Some(march) = &mut g.march else {
                continue;
            };
            let to_goal = g.goal - march.anchor;
            let left = to_goal.length();
            if left < END_M {
                ended.push(g.id);
                continue;
            }
            let lead = &mut march.lead;
            if lead.has(move_flags::NEED_ROUTE) {
                continue;
            }
            let dir = if lead.has(move_flags::DIRECT) {
                to_goal / left
            } else {
                match lead_field(scratch, g.id).map(|f| f.sample(march.anchor)) {
                    Some(FlowSample::Dir(d)) => d,
                    Some(FlowSample::Arrived) => {
                        ended.push(g.id);
                        continue;
                    }
                    Some(FlowSample::Unreachable) | None => {
                        lead.stuck = lead.stuck.saturating_add(1);
                        if lead.stuck >= ANCHOR_GIVE_UP {
                            ended.push(g.id);
                        }
                        lead.flags = move_flags::NEED_ROUTE;
                        continue;
                    }
                }
            };
            let step = ANCHOR_SPEED * g.speed * march.pace * TICK_SECONDS;
            let want = map.clamp(march.anchor + dir * step);
            let next = slide(nav, march.anchor, want, march.class);
            if (next - march.anchor).dot(dir) < 0.25 * step {
                lead.stuck = lead.stuck.saturating_add(1);
                if lead.stuck >= ANCHOR_GIVE_UP {
                    ended.push(g.id);
                    continue;
                }
                if lead.stuck == ANCHOR_REPLAN {
                    lead.flags = move_flags::NEED_ROUTE;
                }
            } else {
                lead.stuck = lead.stuck.saturating_sub(1);
            }
            march.anchor = next;
            let rate = (WHEEL * g.speed / march.half_width.max(1.0)).min(TURN_RATE);
            let most = rate * march.pace * TICK_SECONDS;
            let off = wrap_angle(libm::atan2f(dir.y, dir.x) - march.heading);
            march.heading = wrap_angle(march.heading + off.clamp(-most, most));
        }
        self.end_marches(&ended);
    }

    /// Counts each marching group's members in place, and moves its pace
    /// towards what their share allows.
    fn count_marches(&mut self) {
        #[derive(Clone, Copy, Default)]
        struct Count {
            members: u32,
            fighting: u32,
            in_place: u32,
            counted: u32,
            /// How far the members are behind their stations, summed.
            behind: f32,
        }
        let mut counts = vec![Count::default(); self.groups.list.len()];
        let u = &self.units;
        for i in 0..u.len() {
            let id = u.mv[i].group;
            if id == NO_GROUP {
                continue;
            }
            let Ok(k) = self.groups.list.binary_search_by_key(&id, |g| g.id) else {
                continue;
            };
            let g = &self.groups.list[k];
            let Some(march) = &g.march else {
                continue;
            };
            let c = &mut counts[k];
            c.members += 1;
            let fights = u.combat[i].engaged;
            // Long guns that open fire do not make the front break ranks.
            c.fighting += u32::from(fights && rank(u.unit_type[i].def()) == 0);
            let off = march.station(&self.heightmap, g, u.dest[i], 1.0) - u.pos[i].xy();
            if off.length_squared() > STRAGGLER_M * STRAGGLER_M {
                continue;
            }
            let fwd = heading_vec(march.heading);
            let along = off.dot(fwd);
            c.behind += along;
            if fights {
                continue;
            }
            c.counted += 1;
            let side = (off - fwd * along).length();
            c.in_place += u32::from(along < IN_PLACE_M && side < IN_PLACE_M);
        }
        let mut ended = Vec::new();
        for (g, c) in self.groups.list.iter_mut().zip(counts) {
            let Some(march) = &mut g.march else {
                continue;
            };
            if (c.members as usize) < MIN_MEMBERS {
                ended.push(g.id);
                continue;
            }
            let share = c.in_place as f32 / c.counted.max(1) as f32;
            let ready = ((share - SHARE_CREEP) / (SHARE_FULL - SHARE_CREEP)).clamp(CREEP, 1.0);
            // With most of its members far off, it waits for them.
            let ready = if (c.counted + c.fighting) * 3 < c.members {
                CREEP
            } else {
                ready
            };
            march.contact = c.fighting as f32 >= CONTACT * c.members as f32 && c.fighting > 0;
            let ready = match march.contact {
                false => ready,
                true => f32::from(u8::from(c.behind < 0.0)),
            };
            let off = ready - march.pace;
            march.pace = (march.pace + off.clamp(-PACE_STEP, PACE_STEP)).clamp(0.0, 1.0);
        }
        self.end_marches(&ended);
    }

    /// Ends the marches of groups `ids`, which are sorted: the members go
    /// on to their slots at the goal, which are laid afresh if the block
    /// comes in from another side than it set out for.
    fn end_marches(&mut self, ids: &[u32]) {
        if ids.is_empty() {
            return;
        }
        for (id, rows) in self.members_of(ids) {
            let Some(g) = self.groups.get_mut(id) else {
                continue;
            };
            let Some(march) = g.march.take() else {
                continue;
            };
            for &i in &rows {
                self.units.mv[i].flags |= move_flags::CHECK_LINE;
            }
            let facing = g.plan.get(usize::from(g.current)).and_then(|w| w.facing);
            let turned = wrap_angle(march.heading - g.heading).abs() > REFORM_ANGLE;
            let arrived = (g.goal - march.anchor).length() < ARRIVED_M;
            if turned && facing.is_none() && arrived && self.all_on_the_way(&rows) {
                if let Some(g) = self.groups.get_mut(id) {
                    g.heading = march.heading;
                }
                self.lay_slots(id, &rows, Order::AttackMove);
            }
        }
    }

    /// Whether none of units `rows` has reached its slot yet.
    fn all_on_the_way(&self, rows: &[usize]) -> bool {
        rows.iter().all(|&i| self.units.target[i].is_some())
    }

    /// After structures change: anchors whose route was dropped, in the
    /// groups' `remaps` from old route numbers to new, plan a new one, and
    /// ones off passable ground step back onto it.
    pub(crate) fn marches_replan(&mut self, remaps: &[Vec<u16>]) {
        let nav = &self.nav;
        for (g, map) in self.groups.list.iter_mut().zip(remaps) {
            let Some(march) = &mut g.march else {
                continue;
            };
            let lead = &mut march.lead;
            lead.flags &= !move_flags::DIRECT;
            lead.route = map
                .get(usize::from(lead.route))
                .copied()
                .unwrap_or(NO_ROUTE);
            let cell = nav.cell_at(march.anchor);
            if !nav.passable(cell, march.class) {
                lead.route = NO_ROUTE;
                match nav.nearest_passable(cell, march.class, SNAP_RADIUS) {
                    Some(c) => march.anchor = nav.cell_centre(c),
                    None => {
                        g.march = None;
                        continue;
                    }
                }
            }
            if lead.route == NO_ROUTE {
                lead.step = 0;
                lead.flags = move_flags::NEED_ROUTE;
            }
        }
    }
}

/// The flow field of group `id`'s anchor this tick.
fn lead_field(scratch: &Scratch, id: u32) -> Option<&FlowField> {
    let i = scratch.leads.binary_search_by_key(&id, |l| l.0).ok()?;
    let k = *scratch.places.get(&scratch.leads[i].1)?;
    Some(&scratch.fields[k as usize])
}
