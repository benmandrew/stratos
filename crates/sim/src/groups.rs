//! Move groups: the units of one move command, in one layer.
//!
//! A group holds the order's goal, the formation's facing, the speed of
//! its slowest member, and the routes its members follow. Members that
//! start in the same sector region share a route, and so share flow
//! fields. Groups are created in phase 1 and dropped in phase 6 once no
//! unit refers to them. They are kept sorted by ID.
//!
//! A group also holds what its members do next, so they keep together
//! through it: the waypoints of a move, attack-move or patrol plan, the
//! unit or structure it guards, the attacker it answers, or the
//! transport or ferry its members wait to board.

use crate::hash::StateHasher;
use crate::math::Vec2;
use crate::movement::march::March;
use crate::nav::{FlowTarget, Path};
use crate::unit_types::Layer;
use crate::units::{Order, Target, UnitHandle, write_target};

/// Most waypoints a plan holds; later ones are refused.
pub const MAX_WAYPOINTS: usize = 32;

/// "No patrol loop".
pub const NO_LOOP: u16 = u16::MAX;

/// "No member has arrived yet".
pub const NOT_ARRIVED: u32 = u32::MAX;

/// What a group does on the way to a waypoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaypointKind {
    /// Move, firing at will.
    Move,
    /// Stop to fight enemies met on the way, then go on.
    AttackMove,
    /// As attack-move, on a loop of patrol points that never ends.
    Patrol,
}

impl WaypointKind {
    /// The members' order on the way to a waypoint of this kind.
    pub fn order(self) -> Order {
        match self {
            Self::Move => Order::Move,
            Self::AttackMove | Self::Patrol => Order::AttackMove,
        }
    }

    /// The waypoint kind of a plain move or attack-move order.
    pub(crate) fn of(order: Order) -> Option<Self> {
        match order {
            Order::Move => Some(Self::Move),
            Order::AttackMove => Some(Self::AttackMove),
            _ => None,
        }
    }
}

/// One point of a group's plan.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Waypoint {
    /// Inside the map.
    pub pos: Vec2,
    pub kind: WaypointKind,
    /// The formation's facing there, in radians, if the order set one;
    /// otherwise the direction from the previous point.
    pub facing: Option<f32>,
}

/// A shot that hit a unit or structure: who fired it, and from where.
/// The shooter's position when it fired is what the victim could see of
/// it; the shooter itself is known only once the victim's owner detects
/// it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub attacker: Target,
    pub from: Vec2,
    /// The tick the shot landed.
    pub tick: u32,
}

/// Return fire under way: the hit being answered, and the tick at which
/// the members give up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reply {
    pub hit: Hit,
    pub until: u32,
}

/// What a group of land units waits for at its goal: a transport to
/// take them on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Board {
    /// The transport that loads them, under a
    /// [`Load`](crate::CommandKind::Load) order.
    Transport(UnitHandle),
    /// Any of the owner's transports ferrying from this pick-up point,
    /// or one within [`FERRY_MATCH_M`](crate::transports::FERRY_MATCH_M)
    /// of it.
    Ferry(Vec2),
    /// A hub of its owner's rail network, which the group's goal is. What
    /// they do after the ride is kept apart: see `lattice/ride.rs`.
    Rail,
}

/// Planned route shared by the group's members of one clearance class that
/// start in one sector region.
#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    pub class: u8,
    pub sector: u32,
    pub region: u8,
    /// `None` if no route exists: the members steer straight at their
    /// slots and stop where the terrain blocks them.
    pub path: Option<Path>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub id: u32,
    /// The player whose units these are.
    pub owner: u8,
    pub layer: Layer,
    /// The ordered point, clamped to the map.
    pub goal: Vec2,
    /// Formation facing, in radians: the waypoint's facing if it has one,
    /// else the direction to the goal from the members' centre, or from
    /// the last waypoint, when the group set out for it.
    pub heading: f32,
    /// The slowest member's top speed.
    pub speed: f32,
    /// For an attack order, the unit or structure attacked. The goal
    /// follows a unit.
    pub attack: Option<Target>,
    pub routes: Vec<Route>,
    /// The waypoints of a move, attack-move or patrol order, in order;
    /// empty for other orders. The goal is `plan[current]`.
    pub plan: Vec<Waypoint>,
    pub current: u16,
    /// The first point of the patrol loop, `plan[loop_start..]`, which
    /// the group goes round after the last point; [`NO_LOOP`] if none.
    pub loop_start: u16,
    /// The tick the first member reached the current waypoint, or
    /// [`NOT_ARRIVED`].
    pub arrived: u32,
    /// For a guard order, the own unit or structure guarded. The goal
    /// follows it, or the enemy the guards fight.
    pub guard: Option<Target>,
    /// For a guard order, the last hit on what is guarded.
    pub hit: Option<Hit>,
    /// For return fire, the hit the members answer.
    pub reply: Option<Reply>,
    /// For units sent to a transport or a ferry, what they wait to
    /// board. Members wait at their slots.
    pub board: Option<Board>,
    /// Whether the members gather to fuse; see [`crate::brood`].
    pub fuse: bool,
    /// The group's march in formation, while it has one.
    pub march: Option<March>,
}

impl Group {
    /// Whether the plan goes on after the current waypoint.
    pub fn has_next(&self) -> bool {
        usize::from(self.current) + 1 < self.plan.len() || self.loop_start != NO_LOOP
    }

    /// Whether members that reach their slots stay in the group and wait:
    /// for the next waypoint, or by what they guard.
    pub fn keeps_members(&self) -> bool {
        self.has_next() || self.guard.is_some() || self.board.is_some() || self.fuse
    }

    /// Whether the group guards, answers a shot, or waits to board or to
    /// fuse, none of which it does as a marching block.
    pub(crate) fn keeps_still(&self) -> bool {
        self.guard.is_some() || self.reply.is_some() || self.board.is_some() || self.fuse
    }

    /// The waypoints still to come, from the current one, and then, for a
    /// patrol, the loop's points before the current one.
    pub fn remaining(&self) -> impl Iterator<Item = &Waypoint> + '_ {
        let cur = usize::from(self.current).min(self.plan.len());
        let looped = if self.loop_start == NO_LOOP {
            &self.plan[..0]
        } else {
            &self.plan[usize::from(self.loop_start).min(cur)..cur]
        };
        self.plan[cur..].iter().chain(looped)
    }
}

/// All live groups, sorted by ID.
#[derive(Clone, Debug, Default)]
pub struct Groups {
    pub(crate) list: Vec<Group>,
    pub(crate) next_id: u32,
}

impl Groups {
    pub fn as_slice(&self) -> &[Group] {
        &self.list
    }

    pub fn get(&self, id: u32) -> Option<&Group> {
        let i = self.list.binary_search_by_key(&id, |g| g.id).ok()?;
        Some(&self.list[i])
    }

    pub(crate) fn get_mut(&mut self, id: u32) -> Option<&mut Group> {
        let i = self.list.binary_search_by_key(&id, |g| g.id).ok()?;
        Some(&mut self.list[i])
    }

    /// Adds a group with the next ID, which sorts after every other.
    pub(crate) fn push(
        &mut self,
        owner: u8,
        layer: Layer,
        goal: Vec2,
        heading: f32,
        speed: f32,
        attack: Option<Target>,
    ) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        self.list.push(Group {
            id,
            owner,
            layer,
            goal,
            heading,
            speed,
            attack,
            routes: Vec::new(),
            plan: Vec::new(),
            current: 0,
            loop_start: NO_LOOP,
            arrived: NOT_ARRIVED,
            guard: None,
            hit: None,
            reply: None,
            board: None,
            fuse: false,
            march: None,
        });
        id
    }

    /// Adds a copy of group `id` with the next ID, for members split off
    /// it, and returns the new ID.
    pub(crate) fn split(&mut self, id: u32) -> Option<u32> {
        let mut g = self.get(id)?.clone();
        g.id = self.next_id;
        self.next_id += 1;
        let new = g.id;
        if let Some(m) = &mut g.march {
            m.lead.group = new;
        }
        self.list.push(g);
        Some(new)
    }

    pub(crate) fn hash_into(&self, h: &mut StateHasher) {
        h.write_u32(self.next_id);
        h.write_u64(self.list.len() as u64);
        for g in &self.list {
            h.write_u32x2(g.id, g.layer as u32 | u32::from(g.owner) << 8);
            h.write_f32x2(g.goal.x, g.goal.y);
            h.write_f32x2(g.heading, g.speed);
            write_target(h, g.attack);
            h.write_u64(g.plan.len() as u64);
            for w in &g.plan {
                h.write_f32x2(w.pos.x, w.pos.y);
                h.write_u32x2(w.kind as u32, w.facing.map_or(u32::MAX, f32::to_bits));
                h.write_u8(u8::from(w.facing.is_some()));
            }
            h.write_u32x2(u32::from(g.current), u32::from(g.loop_start));
            h.write_u32(g.arrived);
            write_target(h, g.guard);
            write_hit(h, g.hit.as_ref());
            write_hit(h, g.reply.as_ref().map(|r| &r.hit));
            h.write_u32(g.reply.map_or(u32::MAX, |r| r.until));
            h.write_u8(u8::from(g.reply.is_some()));
            match g.board {
                None => h.write_u64(u64::MAX),
                Some(Board::Transport(t)) => {
                    h.write_u8(0);
                    h.write_u32x2(t.index, t.generation);
                }
                Some(Board::Ferry(p)) => {
                    h.write_u8(1);
                    h.write_f32x2(p.x, p.y);
                }
                Some(Board::Rail) => h.write_u8(2),
            }
            h.write_u8(u8::from(g.fuse));
            h.write_u8(u8::from(g.march.is_some()));
            if let Some(m) = &g.march {
                h.write_f32x2(m.anchor.x, m.anchor.y);
                h.write_f32x2(m.heading, m.pace);
                h.write_f32(m.half_width);
                h.write_u8(m.class);
                h.write_u8(u8::from(m.contact));
                h.write_u32x2(
                    u32::from(m.lead.route) | u32::from(m.lead.step) << 16,
                    u32::from(m.lead.stuck) | u32::from(m.lead.flags) << 16,
                );
            }
            h.write_u64(g.routes.len() as u64);
            for r in &g.routes {
                h.write_u8(r.class);
                h.write_u32(r.sector);
                h.write_u8(r.region);
                let Some(p) = &r.path else {
                    h.write_u8(0);
                    continue;
                };
                h.write_u8(1);
                h.write_f32(p.goal.x);
                h.write_f32(p.goal.y);
                h.write_u64(p.steps.len() as u64);
                for s in &p.steps {
                    h.write_u32(s.sector);
                    match s.target {
                        FlowTarget::Span { edge, lo, hi } => {
                            h.write_u8(0);
                            h.write_u32(edge);
                            h.write_u8(lo);
                            h.write_u8(hi);
                        }
                        FlowTarget::Cell(c) => {
                            h.write_u8(1);
                            h.write_u16(c);
                        }
                    }
                }
            }
        }
    }
}

fn write_hit(h: &mut StateHasher, hit: Option<&Hit>) {
    match hit {
        None => h.write_u64(u64::MAX),
        Some(x) => {
            write_target(h, Some(x.attacker));
            h.write_f32x2(x.from.x, x.from.y);
            h.write_u32(x.tick);
        }
    }
}

/// Slots in a ring round `centre`, for guards: `members` gives each
/// guard's position and entity ID, and the result each guard's slot, in
/// the same order. The ring's radius is at least `inner`, and wide enough
/// to space the guards `spacing` apart. Guards keep their order round the
/// centre, so paths rarely cross; the first slot faces `heading`.
pub fn ring(
    centre: Vec2,
    heading: f32,
    inner: f32,
    spacing: f32,
    members: &[(Vec2, u64)],
) -> Vec<Vec2> {
    let n = members.len();
    if n == 0 {
        return Vec::new();
    }
    let tau = std::f32::consts::TAU;
    let radius = inner.max(n as f32 * spacing / tau);
    let angle = |i: usize| {
        let d = members[i].0 - centre;
        let a = libm::atan2f(d.y, d.x) - heading;
        // Into [0, τ).
        a - tau * libm::floorf(a / tau)
    };
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        angle(a)
            .total_cmp(&angle(b))
            .then(members[a].1.cmp(&members[b].1))
    });
    let mut slots = vec![Vec2::ZERO; n];
    for (k, &i) in order.iter().enumerate() {
        let a = heading + tau * k as f32 / n as f32;
        slots[i] = centre + Vec2::new(libm::cosf(a), libm::sinf(a)) * radius;
    }
    slots
}

/// Formation slots for a group: rows across the direction of travel, the
/// front row nearest the goal side, centred on the goal. Members keep
/// their places: the ones furthest forward take the front row, and within
/// a row they keep their left-to-right order, so paths rarely cross.
///
/// `members` gives each member's position and entity ID; the result gives
/// each member's slot, in the same order.
pub fn formation(goal: Vec2, heading: f32, spacing: f32, members: &[(Vec2, u64)]) -> Vec<Vec2> {
    let n = members.len();
    if n == 0 {
        return Vec::new();
    }
    // Twice as wide as deep: the smallest `cols` with cols² ≥ 2n.
    let mut cols = 1;
    while cols * cols < 2 * n {
        cols += 1;
    }
    let cols = cols.min(n);
    let rows = n.div_ceil(cols);
    let fwd = Vec2::new(libm::cosf(heading), libm::sinf(heading));
    let left = Vec2::new(-fwd.y, fwd.x);
    let mut centre = Vec2::ZERO;
    for &(p, _) in members {
        centre += p;
    }
    let centre = centre / n as f32;

    let mut order: Vec<usize> = (0..n).collect();
    let along = |i: usize| (members[i].0 - centre).dot(fwd);
    let across = |i: usize| (members[i].0 - centre).dot(left);
    order.sort_by(|&a, &b| {
        along(b)
            .total_cmp(&along(a))
            .then(members[a].1.cmp(&members[b].1))
    });
    let mut slots = vec![Vec2::ZERO; n];
    for (r, row) in order.chunks_mut(cols).enumerate() {
        // Rightmost first: ascending along `left`.
        row.sort_by(|&a, &b| {
            across(a)
                .total_cmp(&across(b))
                .then(members[a].1.cmp(&members[b].1))
        });
        let forward = ((rows - 1) as f32 * 0.5 - r as f32) * spacing;
        let m = row.len();
        for (c, &i) in row.iter().enumerate() {
            let lateral = (c as f32 - (m - 1) as f32 * 0.5) * spacing;
            slots[i] = goal + fwd * forward + left * lateral;
        }
    }
    slots
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_member_takes_the_goal() {
        let goal = Vec2::new(50.0, 60.0);
        let s = formation(goal, 1.0, 10.0, &[(Vec2::new(0.0, 0.0), 7)]);
        assert_eq!(s, [goal]);
    }

    #[test]
    fn slots_are_distinct_and_keep_order() {
        // Nine units in a line across the direction of travel (east),
        // listed out of order.
        let members: Vec<(Vec2, u64)> = [4, 0, 8, 2, 6, 1, 3, 5, 7]
            .iter()
            .map(|&k| (Vec2::new(0.0, k as f32 * 10.0), k))
            .collect();
        let goal = Vec2::new(500.0, 40.0);
        let slots = formation(goal, 0.0, 10.0, &members);
        for (i, a) in slots.iter().enumerate() {
            for b in &slots[i + 1..] {
                assert!((*a - *b).length() >= 9.99);
            }
            assert!((*a - goal).length() < 40.0);
        }
        // Units further south never take a slot north of a unit that was
        // north of them in the same row.
        let mut by_y: Vec<_> = members.iter().zip(&slots).collect();
        by_y.sort_by(|a, b| a.0.0.y.total_cmp(&b.0.0.y));
        let front: Vec<_> = by_y.iter().filter(|(_, s)| s.x > goal.x).collect();
        assert!(front.windows(2).all(|w| w[0].1.y < w[1].1.y));
    }
}
