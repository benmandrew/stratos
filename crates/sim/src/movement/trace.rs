//! What holds a land unit back: a measurement for tools and tests. It
//! changes nothing, and works from the state between two ticks.

use super::{CLOSE, ON_STATION_M, PUSH_DEPTH_M, heading_vec, holds, march, step_for};
use crate::math::Vec2;
use crate::nav::FlowSample;
use crate::sim::{Sim, TICK_SECONDS};
use crate::unit_types::Layer;
use crate::units::move_flags;

/// Why a land unit with somewhere to go makes little way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    /// It is at its station in a marching block, or ahead of it, and waits
    /// for the block to come up.
    InPlace,
    /// It waits for a route.
    NoRoute,
    /// The neighbour that takes the most from its way is a friend that
    /// stands idle,
    Idle,
    /// stands to fight,
    Fighting,
    /// is at its own station or ahead of it,
    Waiting,
    /// or is on its way too;
    Moving,
    /// or it is an enemy.
    Enemy,
    /// No neighbour takes more than half of its way.
    Free,
}

impl Sim {
    /// Whether the marching unit in row `i` is at its station or ahead of
    /// it. False for a unit that does not march in a block's ranks.
    pub fn in_place(&self, i: usize) -> bool {
        let u = &self.units;
        let Some(g) = self.groups.get(u.mv[i].group) else {
            return false;
        };
        let Some(m) = g.march.as_ref().filter(|m| !m.contact) else {
            return false;
        };
        let off = m.station(&self.heightmap, g, u.dest[i], 1.0) - u.pos[i].xy();
        let fwd = heading_vec(m.heading);
        let along = off.dot(fwd);
        let side = off - fwd * along;
        let ahead = Vec2::new(along.max(0.0), side.length());
        ahead.length() < ON_STATION_M
    }

    /// What holds the land unit in row `i` back, or `None` for a unit that
    /// has nowhere to go or stands to fight. It looks at every unit, so it
    /// is for a few units at a time.
    pub fn held_by(&self, i: usize) -> Option<Hold> {
        let u = &self.units;
        let t = u.unit_type[i].def();
        if t.layer != Layer::Land
            || u.target[i].is_none()
            || holds(&u.combat[i], &u.target[i], &u.order[i])
        {
            return None;
        }
        if self.in_place(i) {
            return Some(Hold::InPlace);
        }
        let mut m = u.mv[i];
        if m.has(move_flags::NEED_ROUTE) {
            return Some(Hold::NoRoute);
        }
        let (p, dest) = (u.pos[i].xy(), u.dest[i]);
        let group = self.groups.get(m.group);
        let (key, at, speed) = match group.and_then(|g| Some((g, g.march.as_ref()?))) {
            Some((g, block)) => {
                let (key, s) = march::member_step(
                    &self.nav,
                    &self.heightmap,
                    &self.groups,
                    g,
                    block,
                    p,
                    dest,
                    t,
                    &mut m,
                );
                (key, s.at.unwrap_or(dest), s.speed)
            }
            None => (
                step_for(&self.nav, &self.groups, p, dest, t.clearance, &mut m),
                dest,
                group.map_or(t.max_speed, |g| g.speed),
            ),
        };
        let to = at - p;
        let field = key.and_then(|k| self.flow_cache.map.get(&k));
        let way = match field.map(|f| f.0.sample(p)) {
            Some(FlowSample::Dir(d)) => d,
            _ => to / to.length().max(1e-3),
        };
        let wanted = (speed * TICK_SECONDS).min(to.length());
        let mut most = (0.5 * wanted, Hold::Free);
        for j in (0..u.len()).filter(|&j| j != i) {
            let other = u.unit_type[j].def();
            let d = p - u.pos[j].xy();
            let dist = d.length();
            let gap = dist - t.radius - other.radius;
            if other.layer != Layer::Land || gap * CLOSE > wanted || dist < 1e-3 {
                continue;
            }
            let into = -way.dot(d / dist) * wanted;
            let fights = holds(&u.combat[j], &u.target[j], &u.order[j]);
            let away = match group.is_some_and(|g| g.march.is_some()) {
                true => (-u.vel[j].xy().dot(d / dist) * TICK_SECONDS).max(0.0),
                false => 0.0,
            };
            let (hold, allowed) = if u.owner[j] != u.owner[i] {
                (Hold::Enemy, gap * CLOSE)
            } else if fights {
                (Hold::Fighting, gap + PUSH_DEPTH_M)
            } else if u.target[j].is_none() {
                (Hold::Idle, gap + PUSH_DEPTH_M)
            } else if self.in_place(j) {
                (Hold::Waiting, gap + PUSH_DEPTH_M)
            } else {
                (Hold::Moving, gap * CLOSE + away)
            };
            let cut = into - allowed.max(0.0);
            if cut > most.0 {
                most = (cut, hold);
            }
        }
        Some(most.1)
    }
}
