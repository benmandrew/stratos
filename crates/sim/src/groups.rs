//! Move groups: the units of one move command, in one layer.
//!
//! A group holds the order's goal, the formation's facing, the speed of
//! its slowest member, and the routes its members follow. Members that
//! start in the same sector region share a route, and so share flow
//! fields. Groups are created in phase 1 and dropped in phase 6 once no
//! unit refers to them. They are kept sorted by ID.

use crate::hash::StateHasher;
use crate::math::Vec2;
use crate::nav::{FlowTarget, Path};
use crate::unit_types::Layer;
use crate::units::{Target, write_target};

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
    /// Formation facing, in radians: the direction from the members'
    /// centre to the goal when the order was given.
    pub heading: f32,
    /// The slowest member's top speed.
    pub speed: f32,
    /// For an attack order, the unit or structure attacked. The goal
    /// follows a unit.
    pub attack: Option<Target>,
    pub routes: Vec<Route>,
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
        });
        id
    }

    pub(crate) fn hash_into(&self, h: &mut StateHasher) {
        h.write_u32(self.next_id);
        h.write_u64(self.list.len() as u64);
        for g in &self.list {
            h.write_u32x2(g.id, g.layer as u32 | u32::from(g.owner) << 8);
            h.write_f32x2(g.goal.x, g.goal.y);
            h.write_f32x2(g.heading, g.speed);
            write_target(h, g.attack);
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
