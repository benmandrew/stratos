//! The railway gun: a unit that keeps to its owner's track.
//!
//! The gun drives itself, outside the move groups: it has no move target,
//! no formation slot and no route. Orders reach it through
//! [`Sim::take_guns`], which keeps them as waypoints here, and
//! [`drive`] moves it after the other units. Its weapon is a
//! [`WeaponKind::Slug`](crate::unit_types::WeaponKind::Slug).

use super::net::{LINK_M, NOWHERE, PlayerNet};
use crate::codec::persist_struct;
use crate::groups::{MAX_WAYPOINTS, Waypoint, WaypointKind};
use crate::hash::StateHasher;
use crate::math::Vec2;
use crate::sim::{Sim, TICK_SECONDS};
use crate::units::{EntityId, MoveState, NO_GROUP, Order, UnitHandle};

/// Ticks a gun takes to deploy before it fires, and again to pack before
/// it moves.
pub const DEPLOY_TICKS: u16 = 50;
/// A gun further than this from track, in metres, cannot get onto it: its
/// track has been destroyed.
pub(crate) const ON_TRACK_M: f32 = 20.0;
/// A gun this near its goal, in metres, has arrived.
const ARRIVE_M: f32 = 0.5;
/// Track this near the nearest, in metres, counts as under the gun too:
/// it stands where links meet.
const MEET_M: f32 = 0.05;
/// Links a gun may pass in one tick.
const MAX_LEGS: u32 = 8;

/// A railway gun's orders and state.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Gun {
    pub id: EntityId,
    pub handle: UnitHandle,
    /// Points it is to go to, or as near as its track runs.
    pub plan: Vec<Waypoint>,
    /// 0 when packed, [`DEPLOY_TICKS`] when it can fire.
    pub deployed: u16,
}
persist_struct!(Gun {
    id,
    handle,
    plan,
    deployed
});

impl Gun {
    pub fn hash_into(&self, h: &mut StateHasher) {
        h.write_u64(self.id.0);
        h.write_u32x2(self.handle.index, self.handle.generation);
        h.write_u32x2(self.plan.len() as u32, u32::from(self.deployed));
        for w in &self.plan {
            h.write_u8(match w.kind {
                WaypointKind::Move => 0,
                _ => 1,
            });
            h.write_u32x2(w.pos.x.to_bits(), w.pos.y.to_bits());
        }
    }
}

/// A point of a network: on the link from node `a` to node `b`, or at
/// node `a` if they are the same.
#[derive(Clone, Copy, Debug)]
struct Spot {
    a: u32,
    b: u32,
    pos: Vec2,
}

/// Calls `f(spot, distance from p)` for every node, and every link at its
/// nearest point to `p`.
fn for_each_spot(net: &PlayerNet, p: Vec2, mut f: impl FnMut(Spot, f32)) {
    for (k, n) in net.nodes.iter().enumerate() {
        let a = k as u32;
        f(
            Spot {
                a,
                b: a,
                pos: n.pos,
            },
            (n.pos - p).length(),
        );
        for &(b, len) in n.links.iter().filter(|l| l.0 > a) {
            let along = net.nodes[b as usize].pos - n.pos;
            let t = ((p - n.pos).dot(along) / (len * len)).clamp(0.0, 1.0);
            let pos = n.pos + along * t;
            f(Spot { a, b, pos }, (pos - p).length());
        }
    }
}

/// The nearest point of the network to `p`, among nodes and links that
/// `keep` accepts by part, with its distance; ties go to the first.
fn nearest(net: &PlayerNet, p: Vec2, keep: impl Fn(u32) -> bool) -> Option<(Spot, f32)> {
    let mut best: Option<(Spot, f32)> = None;
    for_each_spot(net, p, |s, d| {
        if keep(net.nodes[s.a as usize].part) && best.is_none_or(|(_, b)| d < b) {
            best = Some((s, d));
        }
    });
    best
}

/// Where a gun at `p` makes for on its way to `goal`: the goal itself if
/// they share a link, else the next node; and `None` if no track joins
/// them.
fn next_leg(net: &mut PlayerNet, p: Vec2, goal: Spot) -> Option<Vec2> {
    let (_, d0) = nearest(net, p, |_| true)?;
    if d0 > ON_TRACK_M {
        return None;
    }
    let mut under: Vec<Spot> = Vec::new();
    for_each_spot(net, p, |s, d| {
        if d <= d0 + MEET_M {
            under.push(s);
        }
    });
    let mut best: Option<(f32, Vec2)> = None;
    let mut offer = |cost: f32, to: Vec2| {
        if cost.is_finite() && best.is_none_or(|(c, _)| cost < c) {
            best = Some((cost, to));
        }
    };
    let ends = |s: Spot| [s.a, s.b];
    for y in ends(goal) {
        let field = net.field(y);
        let last = (net.nodes[y as usize].pos - goal.pos).length();
        for s in &under {
            for x in ends(*s) {
                let at = net.nodes[x as usize].pos;
                let first = (at - p).length();
                let to = if first > ARRIVE_M * 0.1 {
                    at
                } else if x == y {
                    goal.pos
                } else if field.next[x as usize] != NOWHERE {
                    net.nodes[field.next[x as usize] as usize].pos
                } else {
                    continue;
                };
                offer(first + field.dist[x as usize] + last, to);
            }
        }
    }
    for s in &under {
        let same = (s.a, s.b) == (goal.a, goal.b)
            || (s.a == s.b && ends(goal).contains(&s.a))
            || (goal.a == goal.b && ends(*s).contains(&goal.a));
        if same {
            offer((goal.pos - p).length(), goal.pos);
        }
    }
    best.map(|b| b.1)
}

/// The furthest the middle of a railway gun's site may be from its owner's
/// finished track, in metres.
pub const SITE_TRACK_M: f32 = 60.0;

/// Whether a railway gun's site at `pos` stands by player `player`'s own
/// finished track.
pub(crate) fn may_site(sim: &Sim, player: u8, pos: Vec2) -> bool {
    track_near(sim, player, pos, SITE_TRACK_M).is_some()
}

/// The nearest point of a player's finished track to `pos`, within
/// `reach` metres.
pub(crate) fn track_near(sim: &Sim, player: u8, pos: Vec2, reach: f32) -> Option<Vec2> {
    let net = sim.lattice.net.players.get(usize::from(player))?;
    nearest(net, pos, |_| true)
        .filter(|(_, d)| *d <= reach)
        .map(|(s, _)| s.pos)
}

/// Where a gun made at `pos` appears: the nearest track, if any is within
/// the length of a link.
pub(crate) fn berth(sim: &Sim, player: u8, pos: Vec2) -> Option<Vec2> {
    track_near(sim, player, pos, LINK_M)
}

/// Phase 6: a railway gun has appeared.
pub(crate) fn spawned(sim: &mut Sim, id: EntityId, handle: UnitHandle) {
    // IDs only grow, so the list stays sorted.
    sim.lattice.guns.push(Gun {
        id,
        handle,
        plan: Vec::new(),
        deployed: 0,
    });
}

/// Phase 6, after deaths: forgets the guns that are gone.
pub(super) fn forget_dead(sim: &mut Sim) {
    let units = &sim.units;
    let guns = &mut sim.lattice.guns;
    guns.retain(|g| units.dense_index(g.handle).is_some());
}

/// The nearest point of a gun's track to `p`, in the part of the network
/// the gun at `at` stands on.
fn reachable(net: &PlayerNet, at: Vec2, p: Vec2) -> Option<Spot> {
    let (here, d) = nearest(net, at, |_| true)?;
    if d > ON_TRACK_M {
        return None;
    }
    let part = net.nodes[here.a as usize].part;
    nearest(net, p, |c| c == part).map(|(s, _)| s)
}

/// Phase 3, after the other units: drives, packs and deploys the railway
/// guns. A gun moves only once packed, and fires only once deployed.
pub(crate) fn drive(sim: &mut Sim) {
    if sim.lattice.guns.is_empty() {
        return;
    }
    let mut guns = std::mem::take(&mut sim.lattice.guns);
    for g in &mut guns {
        let Some(i) = sim.units.dense_index(g.handle) else {
            continue;
        };
        let owner = sim.units.owner[i];
        let start = sim.units.pos[i];
        let at = start.xy();
        let step = sim.units.unit_type[i].def().max_speed * TICK_SECONDS;
        let aims = sim.units.combat[i].weapons[0].target.is_some();
        let (goal, hold) = match sim.units.order[i] {
            Order::Attack(t) => (sim.known_target(owner, t), aims),
            Order::AttackMove => (g.plan.first().map(|w| w.pos), aims),
            _ => (g.plan.first().map(|w| w.pos), false),
        };
        let attacks = matches!(sim.units.order[i], Order::Attack(_));
        let net = &mut sim.lattice.net.players[usize::from(owner)];
        let mut passed = false;
        let mut spot = goal.and_then(|p| reachable(net, at, p));
        if !attacks && !g.plan.is_empty() && spot.is_none_or(|s| (s.pos - at).length() < ARRIVE_M) {
            // There, or as near as its track runs.
            g.plan.remove(0);
            sim.units.order[i] = g.plan.first().map_or(Order::Move, |w| w.kind.order());
            spot = None;
            passed = !g.plan.is_empty();
        }
        let go = spot.filter(|s| !hold && (s.pos - at).length() >= ARRIVE_M);
        let mut next = at;
        match go {
            Some(_) if g.deployed > 0 => g.deployed -= 1,
            Some(goal) => {
                let mut left = step;
                for _ in 0..MAX_LEGS {
                    let Some(to) = next_leg(net, next, goal) else {
                        break;
                    };
                    let d = to - next;
                    let len = d.length();
                    if len > left {
                        next += d * (left / len);
                        break;
                    }
                    next = to;
                    left -= len;
                    if len == 0.0 {
                        break;
                    }
                }
            }
            None if passed => {}
            None => g.deployed = (g.deployed + 1).min(DEPLOY_TICKS),
        }
        let u = &mut sim.units;
        if g.deployed < DEPLOY_TICKS {
            // Not ready for the tick after this one either.
            let w = &mut u.combat[i].weapons[0];
            w.reload = w.reload.max(2);
        }
        let moved = next - at;
        if moved.length_squared() > 1e-8 {
            u.heading[i] = libm::atan2f(moved.y, moved.x);
            u.pos[i] = next.extend(sim.heightmap.sample(next));
        }
        u.dest[i] = next;
        u.vel[i] = (u.pos[i] - start) / TICK_SECONDS;
    }
    sim.lattice.guns = guns;
}

impl Sim {
    /// Gives an order to the railway guns among `rows`, and returns the
    /// other rows. A patrol is an attack-move: a gun does not go to and
    /// fro. `queue` adds the point to those it has.
    pub(crate) fn take_guns(
        &mut self,
        rows: Vec<usize>,
        pos: Vec2,
        order: Order,
        queue: bool,
    ) -> Vec<usize> {
        if self.lattice.guns.is_empty() {
            return rows;
        }
        let (guns, rest): (Vec<usize>, Vec<usize>) = rows
            .into_iter()
            .partition(|&i| self.units.unit_type[i].def().rail_bound);
        for i in guns {
            let id = self.units.id[i];
            let Ok(k) = self.lattice.guns.binary_search_by_key(&id, |g| g.id) else {
                continue;
            };
            let plan = &mut self.lattice.guns[k].plan;
            if !queue {
                plan.clear();
            }
            let wp = match order {
                Order::Move => Some(WaypointKind::Move),
                Order::AttackMove => Some(WaypointKind::AttackMove),
                _ => None,
            };
            let first = plan.is_empty();
            if let Some(kind) = wp
                && plan.len() < MAX_WAYPOINTS
            {
                plan.push(Waypoint {
                    pos,
                    kind,
                    facing: None,
                });
            }
            if first {
                self.units.order[i] = order;
            }
        }
        rest
    }

    /// Ends the orders of the unit in row `i` if it is a railway gun.
    pub(crate) fn stop_gun(&mut self, i: usize) {
        let id = self.units.id[i];
        if let Ok(k) = self.lattice.guns.binary_search_by_key(&id, |g| g.id) {
            self.lattice.guns[k].plan.clear();
        }
    }

    /// The gun in unit row `i`.
    pub(crate) fn gun(&self, i: usize) -> Option<&Gun> {
        let guns = &self.lattice.guns;
        let k = guns
            .binary_search_by_key(&self.units.id[i], |g| g.id)
            .ok()?;
        Some(&guns[k])
    }
}

pub(super) fn validate(sim: &Sim) -> Result<(), String> {
    let u = &sim.units;
    let guns = &sim.lattice.guns;
    let sorted = guns.windows(2).all(|w| w[0].id < w[1].id);
    let in_map = |p: Vec2| p.is_finite() && sim.heightmap.clamp(p) == p;
    let valid = |g: &Gun| {
        u.dense_index(g.handle).is_some_and(|i| {
            u.id[i] == g.id
                && u.unit_type[i].def().rail_bound
                && u.target[i].is_none()
                && u.mv[i].group == NO_GROUP
                && u.mv[i] == MoveState::IDLE
                && !matches!(u.order[i], Order::Guard(_))
        }) && g.deployed <= DEPLOY_TICKS
            && g.plan.len() <= MAX_WAYPOINTS
            && g.plan
                .iter()
                .all(|w| in_map(w.pos) && w.facing.is_none() && w.kind != WaypointKind::Patrol)
    };
    let known = u.unit_type.iter().filter(|t| t.def().rail_bound).count();
    if !sorted || guns.len() != known || !guns.iter().all(valid) {
        return Err("a railway gun is not valid".into());
    }
    Ok(())
}
