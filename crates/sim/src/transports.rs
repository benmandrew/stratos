//! Transports: aircraft that carry land units, and ferry routes.
//!
//! - **Carrying.** A carried unit leaves the map: its row is removed and
//!   its slot *parked*, so its handle stops resolving. Nothing can see,
//!   target, hit or order it, and it is in no grid, but it keeps its ID,
//!   handle, type and health in its transport's cargo, and still counts
//!   towards its owner's unit cap. When it is set down it gets its old
//!   handle back.
//! - **Capacity.** A transport has [`UnitType::capacity`] slots; a land
//!   unit takes [`UnitType::cargo_slots`] of them by its size.
//! - **Loading.** Units ordered to load walk, as one group, to their
//!   centre, and wait there. The transport flies there, sets down, and
//!   takes on each of them within [`BOARD_RADIUS_M`] until it is full,
//!   none is left, or none has boarded for [`LOAD_WAIT_TICKS`].
//! - **Unloading.** The transport sets down at the point and puts every
//!   passenger down round it, in formation, on cells each can stand in
//!   and reach from the point.
//! - **Ferry.** A ferrying transport waits at the pick-up point for units
//!   sent to the ferry, takes them on, and leaves once it is full or
//!   [`FERRY_WAIT_TICKS`] after the last one boarded. It sets them down
//!   at the drop-off and flies back, without end.
//! - **Loss.** A transport that dies kills its passengers. If it falls,
//!   each passenger falls from the same point with the hull's velocity,
//!   on an arc of its own, and leaves its wreck where it lands. Only the
//!   hull deals a crash blast.
//!
//! Phase 1 takes the orders. Phase 2 lists the units each set-down
//! transport takes on, through the spatial grid. Phase 6 applies them,
//! moves each transport's job on, and sets passengers down. A transport
//! given any other order drops its jobs, and keeps its cargo.

use crate::falls::{Fall, MIN_FALL_M};
use crate::groups::{Board, formation};
use crate::hash::StateHasher;
use crate::math::{Vec2, Vec3};
use crate::movement::{AIR_GAP_M, LAND_GAP_M};
use crate::nav::SNAP_RADIUS;
use crate::sim::{Sim, heading_to};
use crate::unit_types::{Layer, UnitTypeId};
use crate::units::{EntityId, NO_GROUP, Order, UnitHandle, move_flags};
use crate::wrecks::{WRECK_MASS_FRACTION, WreckSource};

/// Units board a set-down transport from this far away, in metres.
pub const BOARD_RADIUS_M: f32 = 50.0;
/// A set-down transport hovers this high above the ground, in metres.
pub const HOVER_M: f32 = 3.0;
/// A transport is down when it is within this of its landing point,
/// across, and no higher than [`HOVER_M`] plus this, in metres.
pub const DOWN_M: f32 = 1.0;
/// A loading transport takes off this many ticks after it set down or a
/// unit last boarded, even if some of its units have not come.
pub const LOAD_WAIT_TICKS: u32 = 300;
/// A ferrying transport with passengers leaves the pick-up point this
/// many ticks after the last one boarded.
pub const FERRY_WAIT_TICKS: u32 = 50;
/// Units sent to a ferry board any of their owner's transports whose
/// pick-up point is this close to theirs, in metres. New units whose
/// factory's rally point is this close to a pick-up point are sent to
/// that ferry.
pub const FERRY_MATCH_M: f32 = 50.0;
/// Most jobs one transport holds.
pub const MAX_CARRY_JOBS: usize = 16;
/// [`Transport::since`] while the transport is not down.
pub const NOT_DOWN: u32 = u32::MAX;

/// A unit carried by a transport.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Passenger {
    pub id: EntityId,
    /// Its handle, parked while it is carried.
    pub handle: UnitHandle,
    pub unit_type: UnitTypeId,
    pub health: f32,
}

/// What a transport does next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CarryJob {
    /// Set down at `at` and take on the members of group `group`.
    Load { at: Vec2, group: u32 },
    /// Set down at `at` and put every passenger down round it.
    Unload { at: Vec2 },
    /// Carry units sent to the ferry from `pickup` to `dropoff`, and fly
    /// back, without end. The transport sets down `offset` from each
    /// point, so several on one route do not stack. `outbound` is set on
    /// the way to the drop-off.
    Ferry {
        pickup: Vec2,
        dropoff: Vec2,
        offset: Vec2,
        outbound: bool,
    },
}

impl CarryJob {
    /// Where the transport sets down for the job, before clamping to the
    /// map.
    fn spot(&self) -> Vec2 {
        match *self {
            Self::Load { at, .. } | Self::Unload { at } => at,
            Self::Ferry {
                pickup,
                dropoff,
                offset,
                outbound,
            } => offset + if outbound { dropoff } else { pickup },
        }
    }
}

/// A transport's cargo and jobs. Only transports with either have one.
#[derive(Clone, Debug, PartialEq)]
pub struct Transport {
    /// The transport unit's ID: the sort key.
    pub id: EntityId,
    pub unit: UnitHandle,
    pub owner: u8,
    /// In order of boarding.
    pub cargo: Vec<Passenger>,
    /// The current job first.
    pub jobs: Vec<CarryJob>,
    /// The move group of the flight for the current job, or
    /// [`NO_GROUP`] before it sets out. The transport has had another
    /// order once it leaves the group.
    pub group: u32,
    /// The tick it set down for the current job, or a unit last boarded;
    /// [`NOT_DOWN`] while it flies.
    pub since: u32,
}

impl Transport {
    /// Slots its cargo takes.
    pub fn used_slots(&self) -> u32 {
        self.cargo
            .iter()
            .map(|p| u32::from(p.unit_type.def().cargo_slots()))
            .sum()
    }

    /// The pick-up and drop-off points of its ferry route, if it has one.
    pub fn ferry(&self) -> Option<(Vec2, Vec2)> {
        self.jobs.iter().find_map(|j| match *j {
            CarryJob::Ferry {
                pickup, dropoff, ..
            } => Some((pickup, dropoff)),
            _ => None,
        })
    }
}

/// Every transport with cargo or jobs, sorted by ID.
#[derive(Clone, Debug, Default)]
pub struct Transports {
    pub(crate) list: Vec<Transport>,
}

impl Transports {
    pub fn as_slice(&self) -> &[Transport] {
        &self.list
    }

    /// The transport with unit ID `id`, if it has cargo or jobs.
    pub fn get(&self, id: EntityId) -> Option<&Transport> {
        let k = self.list.binary_search_by_key(&id, |t| t.id).ok()?;
        Some(&self.list[k])
    }

    /// The number of carried units.
    pub fn passengers(&self) -> usize {
        self.list.iter().map(|t| t.cargo.len()).sum()
    }

    /// The index of the entry for a transport, made if it has none.
    fn entry(&mut self, id: EntityId, unit: UnitHandle, owner: u8) -> usize {
        match self.list.binary_search_by_key(&id, |t| t.id) {
            Ok(k) => k,
            Err(k) => {
                self.list.insert(
                    k,
                    Transport {
                        id,
                        unit,
                        owner,
                        cargo: Vec::new(),
                        jobs: Vec::new(),
                        group: NO_GROUP,
                        since: NOT_DOWN,
                    },
                );
                k
            }
        }
    }

    pub(crate) fn hash_into(&self, h: &mut StateHasher) {
        h.write_u64(self.list.len() as u64);
        for t in &self.list {
            h.write_u64(t.id.0);
            h.write_u32x2(t.unit.index, t.unit.generation);
            h.write_u8(t.owner);
            h.write_u32x2(t.group, t.since);
            h.write_u64(t.cargo.len() as u64);
            for p in &t.cargo {
                h.write_u64(p.id.0);
                h.write_u32x2(p.handle.index, p.handle.generation);
                h.write_u8(p.unit_type.0);
                h.write_f32(p.health);
            }
            h.write_u64(t.jobs.len() as u64);
            for j in &t.jobs {
                match *j {
                    CarryJob::Load { at, group } => {
                        h.write_u8(0);
                        h.write_f32x2(at.x, at.y);
                        h.write_u32(group);
                    }
                    CarryJob::Unload { at } => {
                        h.write_u8(1);
                        h.write_f32x2(at.x, at.y);
                    }
                    CarryJob::Ferry {
                        pickup,
                        dropoff,
                        offset,
                        outbound,
                    } => {
                        h.write_u8(2);
                        h.write_f32x2(pickup.x, pickup.y);
                        h.write_f32x2(dropoff.x, dropoff.y);
                        h.write_f32x2(offset.x, offset.y);
                        h.write_u8(u8::from(outbound));
                    }
                }
            }
        }
    }
}

impl Sim {
    /// Carried units and the jobs of transports.
    pub fn transports(&self) -> &Transports {
        &self.transports
    }

    /// The row of one of the player's transports.
    fn own_transport(&self, player: u8, h: UnitHandle) -> Option<usize> {
        let t = self.units.dense_index(h)?;
        (self.units.owner[t] == player && self.units.unit_type[t].def().is_transport()).then_some(t)
    }

    /// The rows of the player's units among `units` that can board a
    /// transport, sorted and distinct.
    fn boarders(&self, player: u8, units: &[UnitHandle]) -> Vec<usize> {
        let mut rows = self.own_rows_of(player, units);
        rows.retain(|&i| self.units.unit_type[i].def().cargo_slots() > 0);
        rows
    }

    /// The free slots of transport row `t`, entry `k` if it has one.
    fn free_slots(&self, t: usize, k: Option<usize>) -> u32 {
        let cap = u32::from(self.units.unit_type[t].def().capacity);
        cap.saturating_sub(k.map_or(0, |k| self.transports.list[k].used_slots()))
    }

    /// Phase 1: land units board a transport. See
    /// [`CommandKind::Load`](crate::CommandKind::Load).
    pub(crate) fn order_load(
        &mut self,
        player: u8,
        units: &[UnitHandle],
        transport: UnitHandle,
        queue: bool,
    ) {
        let Some(t) = self.own_transport(player, transport) else {
            return;
        };
        let id = self.units.id[t];
        let k = self
            .transports
            .list
            .binary_search_by_key(&id, |e| e.id)
            .ok();
        if queue && k.is_some_and(|k| !self.can_queue(k)) {
            return;
        }
        let mut free = self.free_slots(t, k);
        let mut chosen = Vec::new();
        for i in self.boarders(player, units) {
            let s = u32::from(self.units.unit_type[i].def().cargo_slots());
            if s <= free {
                chosen.push(i);
                free -= s;
            }
        }
        if chosen.is_empty() {
            return;
        }
        for &i in &chosen {
            self.units.work[i].clear();
        }
        let (centre, _, _) = self.muster(&chosen);
        let at = self.heightmap.clamp(centre);
        let group = self.order_group(Layer::Land, &chosen, at, Order::Move, None);
        if let Some(g) = self.groups.get_mut(group) {
            g.board = Some(Board::Transport(transport));
        }
        let k = self.transports.entry(id, transport, player);
        self.push_job(k, t, CarryJob::Load { at, group }, queue);
    }

    /// Phase 1: transports set their passengers down at a point. See
    /// [`CommandKind::Unload`](crate::CommandKind::Unload).
    pub(crate) fn order_unload(
        &mut self,
        player: u8,
        transports: &[UnitHandle],
        pos: Vec2,
        queue: bool,
    ) {
        if !pos.is_finite() {
            return;
        }
        let pos = self.heightmap.clamp(pos);
        let rows = self.transport_rows(player, transports, |sim, t, k| {
            if queue {
                k.is_none_or(|k| sim.can_queue(k))
            } else {
                k.is_some_and(|k| !sim.transports.list[k].cargo.is_empty())
            }
            .then_some(t)
        });
        let spots = self.spread(&rows, pos);
        for (&t, spot) in rows.iter().zip(spots) {
            let at = self.heightmap.clamp(spot);
            let k = self
                .transports
                .entry(self.units.id[t], self.units.handle_at(t), player);
            self.push_job(k, t, CarryJob::Unload { at }, queue);
        }
    }

    /// Phase 1: transports ferry units from one point to another. See
    /// [`CommandKind::Ferry`](crate::CommandKind::Ferry).
    pub(crate) fn order_ferry(
        &mut self,
        player: u8,
        transports: &[UnitHandle],
        pickup: Vec2,
        dropoff: Vec2,
    ) {
        if !pickup.is_finite() || !dropoff.is_finite() {
            return;
        }
        let pickup = self.heightmap.clamp(pickup);
        let dropoff = self.heightmap.clamp(dropoff);
        let rows = self.transport_rows(player, transports, |_, t, _| Some(t));
        let spots = self.spread(&rows, pickup);
        for (&t, spot) in rows.iter().zip(spots) {
            let k = self
                .transports
                .entry(self.units.id[t], self.units.handle_at(t), player);
            let e = &mut self.transports.list[k];
            let job = CarryJob::Ferry {
                pickup,
                dropoff,
                offset: spot - pickup,
                outbound: !e.cargo.is_empty(),
            };
            e.jobs.clear();
            e.jobs.push(job);
            e.group = NO_GROUP;
            self.start_job(k, t);
        }
    }

    /// Phase 1: land units go to a transport's ferry pick-up point and
    /// wait there for it. See
    /// [`CommandKind::SendToFerry`](crate::CommandKind::SendToFerry).
    pub(crate) fn order_to_ferry(
        &mut self,
        player: u8,
        units: &[UnitHandle],
        transport: UnitHandle,
    ) {
        let Some(t) = self.own_transport(player, transport) else {
            return;
        };
        let Some((pickup, _)) = self
            .transports
            .get(self.units.id[t])
            .and_then(Transport::ferry)
        else {
            return;
        };
        let rows = self.boarders(player, units);
        if rows.is_empty() {
            return;
        }
        for &i in &rows {
            self.units.work[i].clear();
        }
        self.send_to_ferry(&rows, pickup);
    }

    /// Sends units `rows` to wait at a ferry's pick-up point.
    pub(crate) fn send_to_ferry(&mut self, rows: &[usize], pickup: Vec2) {
        let group = self.order_group(Layer::Land, rows, pickup, Order::Move, None);
        if let Some(g) = self.groups.get_mut(group) {
            g.board = Some(Board::Ferry(pickup));
        }
    }

    /// The pick-up point of the first of `owner`'s ferrying transports,
    /// by ID, whose pick-up point is within [`FERRY_MATCH_M`] of `p`.
    pub(crate) fn ferry_near(&self, owner: u8, p: Vec2) -> Option<Vec2> {
        self.transports.list.iter().find_map(|e| {
            let (pickup, _) = e.ferry()?;
            (e.owner == owner && (pickup - p).length_squared() <= FERRY_MATCH_M * FERRY_MATCH_M)
                .then_some(pickup)
        })
    }

    /// The rows of the player's transports among `handles` that `keep`
    /// accepts, sorted and distinct. `keep` gets the row and the entry,
    /// if any.
    fn transport_rows(
        &self,
        player: u8,
        handles: &[UnitHandle],
        keep: impl Fn(&Self, usize, Option<usize>) -> Option<usize>,
    ) -> Vec<usize> {
        let mut rows: Vec<usize> = handles
            .iter()
            .filter_map(|&h| self.own_transport(player, h))
            .collect();
        rows.sort_unstable();
        rows.dedup();
        rows.into_iter()
            .filter_map(|t| {
                let k = self
                    .transports
                    .list
                    .binary_search_by_key(&self.units.id[t], |e| e.id)
                    .ok();
                keep(self, t, k)
            })
            .collect()
    }

    /// Landing points for transports `rows` round `pos`, one each, spaced
    /// as an air formation.
    fn spread(&self, rows: &[usize], pos: Vec2) -> Vec<Vec2> {
        if rows.is_empty() {
            return Vec::new();
        }
        let (centre, _, radius) = self.muster(rows);
        let heading = heading_to(centre, pos, 0.0);
        let members: Vec<(Vec2, u64)> = rows
            .iter()
            .map(|&t| (self.units.pos[t].xy(), self.units.id[t].0))
            .collect();
        formation(pos, heading, 2.0 * radius + AIR_GAP_M, &members)
    }

    /// Whether entry `k` may take a queued job: it has room, and no ferry,
    /// which never ends.
    fn can_queue(&self, k: usize) -> bool {
        let e = &self.transports.list[k];
        e.jobs.len() < MAX_CARRY_JOBS && e.ferry().is_none()
    }

    /// Gives entry `k`, transport row `t`, a job: after its others if
    /// `queue`, otherwise instead of them.
    fn push_job(&mut self, k: usize, t: usize, job: CarryJob, queue: bool) {
        let e = &mut self.transports.list[k];
        if !queue {
            e.jobs.clear();
            e.group = NO_GROUP;
        }
        if e.jobs.len() >= MAX_CARRY_JOBS {
            return;
        }
        e.jobs.push(job);
        if e.jobs.len() == 1 {
            self.start_job(k, t);
        }
    }

    /// Sends entry `k`, transport row `t`, to its current job, skipping
    /// jobs with nothing to do. With no job left it takes off and circles
    /// where it is.
    fn start_job(&mut self, k: usize, t: usize) {
        loop {
            let e = &self.transports.list[k];
            let Some(&job) = e.jobs.first() else {
                if e.group != NO_GROUP && self.units.mv[t].group == e.group {
                    self.units.clear_order(t);
                }
                let e = &mut self.transports.list[k];
                e.group = NO_GROUP;
                e.since = NOT_DOWN;
                return;
            };
            let idle = match job {
                CarryJob::Load { group, .. } => {
                    self.groups.get(group).is_none() || self.free_slots(t, Some(k)) == 0
                }
                CarryJob::Unload { .. } => e.cargo.is_empty(),
                CarryJob::Ferry { .. } => false,
            };
            if idle {
                self.transports.list[k].jobs.remove(0);
                continue;
            }
            let spot = self.heightmap.clamp(job.spot());
            self.fly(k, t, spot);
            return;
        }
    }

    /// Sends transport row `t`, entry `k`, to set down at `spot`.
    fn fly(&mut self, k: usize, t: usize, spot: Vec2) {
        let group = self.order_group(Layer::Air, &[t], spot, Order::Move, None);
        self.units.mv[t].flags |= move_flags::LAND;
        let e = &mut self.transports.list[k];
        e.group = group;
        e.since = NOT_DOWN;
    }

    /// Whether transport row `t` is down at `spot`.
    fn is_down(&self, t: usize, spot: Vec2) -> bool {
        let p = self.units.pos[t];
        let ground = self.heightmap.sample(p.xy());
        (p.xy() - spot).length_squared() <= DOWN_M * DOWN_M && p.z - ground <= HOVER_M + DOWN_M
    }

    /// Phase 2: lists the units each set-down transport takes on this
    /// tick: units of its owner within [`BOARD_RADIUS_M`], in its loading
    /// group or sent to its ferry, nearest ID first, while they fit.
    pub(crate) fn plan_boarding(&mut self) {
        self.boarding.clear();
        let mut out = std::mem::take(&mut self.boarding);
        let u = &self.units;
        let grid = self.spatial.layer(Layer::Land);
        let mut found: Vec<(EntityId, usize)> = Vec::new();
        for (k, e) in self.transports.list.iter().enumerate() {
            let Some(&job) = e.jobs.first() else {
                continue;
            };
            let load_group = match job {
                CarryJob::Load { group, .. } => Some(group),
                CarryJob::Ferry {
                    outbound: false, ..
                } => None,
                _ => continue,
            };
            let Some(t) = u.dense_index(e.unit) else {
                continue;
            };
            if e.group == NO_GROUP || u.mv[t].group != e.group {
                continue;
            }
            let spot = self.heightmap.clamp(job.spot());
            if !self.is_down(t, spot) {
                continue;
            }
            let mut free = self.free_slots(t, Some(k));
            if free == 0 {
                continue;
            }
            let pickup = e.ferry().map(|(p, _)| p);
            let here = u.pos[t].xy();
            found.clear();
            self.spatial
                .for_each_near(Layer::Land, here, BOARD_RADIUS_M, |x| {
                    let i = grid.rows[x] as usize;
                    let g = u.mv[i].group;
                    if u.owner[i] != e.owner
                        || g == NO_GROUP
                        || (u.pos[i].xy() - here).length_squared() > BOARD_RADIUS_M * BOARD_RADIUS_M
                    {
                        return;
                    }
                    let ok = match (load_group, pickup) {
                        (Some(lg), _) => g == lg,
                        (None, Some(pk)) => self.groups.get(g).is_some_and(|g| {
                            matches!(g.board, Some(Board::Ferry(q))
                                if (q - pk).length_squared() <= FERRY_MATCH_M * FERRY_MATCH_M)
                        }),
                        (None, None) => false,
                    };
                    if ok {
                        found.push((u.id[i], i));
                    }
                });
            found.sort_unstable();
            for &(_, i) in &found {
                let s = u32::from(u.unit_type[i].def().cargo_slots());
                if s <= free {
                    out.push((e.id, u.handle_at(i)));
                    free -= s;
                }
            }
        }
        self.boarding = out;
    }

    /// Phase 6, after the events: units listed in phase 2 board, each
    /// transport's job moves on, and passengers are set down. Boarding
    /// groups no job or ferry waits for any more are released. Returns
    /// whether any unit boarded, so references to it are dropped.
    pub(crate) fn run_transports(&mut self) -> bool {
        if self.transports.list.is_empty()
            && self.boarding.is_empty()
            && !self.groups.list.iter().any(|g| g.board.is_some())
        {
            return false;
        }
        let mut boarded = false;
        let boarding = std::mem::take(&mut self.boarding);
        for &(id, h) in &boarding {
            let Ok(k) = self.transports.list.binary_search_by_key(&id, |e| e.id) else {
                continue;
            };
            let e = &self.transports.list[k];
            let (Some(t), Some(i)) = (self.units.dense_index(e.unit), self.units.dense_index(h))
            else {
                continue;
            };
            let s = u32::from(self.units.unit_type[i].def().cargo_slots());
            if self.units.owner[i] != e.owner || s > self.free_slots(t, Some(k)) {
                continue;
            }
            if let Some(p) = self.units.park(h) {
                let e = &mut self.transports.list[k];
                e.cargo.push(p);
                e.since = self.tick;
                boarded = true;
            }
        }
        self.boarding = boarding;
        self.boarding.clear();
        for k in 0..self.transports.list.len() {
            self.step_transport(k);
        }
        self.release_boarders();
        self.transports
            .list
            .retain(|e| !e.jobs.is_empty() || !e.cargo.is_empty());
        boarded
    }

    /// Moves entry `k`'s current job on.
    fn step_transport(&mut self, k: usize) {
        let tick = self.tick;
        let e = &self.transports.list[k];
        let Some(&job) = e.jobs.first() else {
            return;
        };
        let Some(t) = self.units.dense_index(e.unit) else {
            return;
        };
        if e.group == NO_GROUP {
            self.start_job(k, t);
            return;
        }
        if self.units.mv[t].group != e.group {
            // Another order: the jobs end, the cargo stays.
            let e = &mut self.transports.list[k];
            e.jobs.clear();
            e.group = NO_GROUP;
            e.since = NOT_DOWN;
            return;
        }
        let spot = self.heightmap.clamp(job.spot());
        let down = self.is_down(t, spot);
        let e = &mut self.transports.list[k];
        if !down {
            e.since = NOT_DOWN;
        } else if e.since == NOT_DOWN {
            e.since = tick;
        }
        let since = e.since;
        match job {
            CarryJob::Load { group, .. } => {
                let done = self.groups.get(group).is_none()
                    || self.free_slots(t, Some(k)) == 0
                    || (down && tick - since >= LOAD_WAIT_TICKS);
                if done {
                    self.next_job(k, t);
                }
            }
            CarryJob::Unload { .. } => {
                if e.cargo.is_empty() {
                    self.next_job(k, t);
                } else if down {
                    self.unload(k, t, spot);
                    self.next_job(k, t);
                }
            }
            CarryJob::Ferry {
                pickup,
                dropoff,
                offset,
                outbound,
            } => {
                if !down {
                    return;
                }
                let leave = if outbound {
                    self.unload(k, t, spot);
                    true
                } else {
                    let e = &self.transports.list[k];
                    !e.cargo.is_empty()
                        && (self.free_slots(t, Some(k)) == 0 || tick - since >= FERRY_WAIT_TICKS)
                };
                if leave {
                    let job = CarryJob::Ferry {
                        pickup,
                        dropoff,
                        offset,
                        outbound: !outbound,
                    };
                    self.transports.list[k].jobs[0] = job;
                    let next = self.heightmap.clamp(job.spot());
                    self.fly(k, t, next);
                }
            }
        }
    }

    /// Ends entry `k`'s current job and starts the next.
    fn next_job(&mut self, k: usize, t: usize) {
        let e = &mut self.transports.list[k];
        if !e.jobs.is_empty() {
            e.jobs.remove(0);
        }
        self.start_job(k, t);
    }

    /// Sets every passenger of entry `k`, transport row `t`, down round
    /// `at`, idle, facing away from it.
    fn unload(&mut self, k: usize, t: usize, at: Vec2) {
        let cargo = std::mem::take(&mut self.transports.list[k].cargo);
        let owner = self.transports.list[k].owner;
        let heading = self.units.heading[t];
        let radius = cargo
            .iter()
            .map(|p| p.unit_type.def().radius)
            .fold(0.0f32, f32::max);
        let members: Vec<(Vec2, u64)> = cargo.iter().map(|p| (at, p.id.0)).collect();
        let slots = formation(at, heading, 2.0 * radius + LAND_GAP_M, &members);
        for (p, slot) in cargo.iter().zip(slots) {
            let spot = self.drop_spot(at, slot, p.unit_type.def().clearance);
            let z = self.heightmap.sample(spot);
            let face = heading_to(at, spot, heading);
            self.units.unpark(p, owner, spot.extend(z), face);
        }
    }

    /// Where a unit of clearance `class` set down at `at` stands, for
    /// formation slot `slot`: the slot if the unit can stand there and
    /// reach `at`, or the nearest cell to the slot that it can, or else the
    /// nearest cell to `at` it can stand in. If there is none near, the
    /// slot.
    pub(crate) fn drop_spot(&self, at: Vec2, slot: Vec2, class: u8) -> Vec2 {
        let nav = &self.nav;
        let slot = self.heightmap.clamp(slot);
        let home = nav.cell_at(at);
        let anchor = if nav.passable(home, class) {
            Some(home)
        } else {
            nav.nearest_passable(home, class, SNAP_RADIUS)
        };
        let Some(anchor) = anchor else {
            return slot;
        };
        let want = nav.component(anchor, class);
        let cell = nav.cell_at(slot);
        if nav.passable(cell, class) && nav.component(cell, class) == want {
            return slot;
        }
        match nav.nearest_passable(cell, class, 4) {
            Some(c) if nav.component(c, class) == want => nav.cell_centre(c),
            _ => nav.cell_centre(anchor),
        }
    }

    /// Releases the members of boarding groups that wait for nothing: a
    /// load no transport's jobs hold, or a ferry with no transport.
    fn release_boarders(&mut self) {
        let orphans: Vec<u32> = self
            .groups
            .list
            .iter()
            .filter(|g| match g.board {
                None => false,
                Some(Board::Transport(h)) => !self.transports.list.iter().any(|e| {
                    e.unit == h
                        && e.jobs
                            .iter()
                            .any(|j| matches!(*j, CarryJob::Load { group, .. } if group == g.id))
                }),
                Some(Board::Ferry(p)) => self.ferry_near(g.owner, p).is_none(),
                Some(Board::Rail) => self.lattice.trip(g.id).is_none(),
            })
            .map(|g| g.id)
            .collect();
        if orphans.is_empty() {
            return;
        }
        for i in 0..self.units.len() {
            if orphans.binary_search(&self.units.mv[i].group).is_ok() {
                self.units.clear_order(i);
            }
        }
        for &id in &orphans {
            if let Some(g) = self.groups.get_mut(id) {
                g.board = None;
            }
        }
    }

    /// Phase 6: the passengers of a transport that dies, with ID `id` at
    /// `pos` moving at `vel`, die with it. In the air each falls from
    /// there on an arc of its own and leaves its wreck where it lands; on
    /// the ground each leaves its wreck round where it stood.
    pub(crate) fn kill_cargo(&mut self, id: EntityId, pos: Vec3, vel: Vec3, heading: f32) {
        let Ok(k) = self.transports.list.binary_search_by_key(&id, |e| e.id) else {
            return;
        };
        let e = self.transports.list.remove(k);
        let ground = self.heightmap.sample(pos.xy());
        let falls = pos.z - ground >= MIN_FALL_M;
        let members: Vec<(Vec2, u64)> = e.cargo.iter().map(|p| (pos.xy(), p.id.0)).collect();
        let spots = formation(pos.xy(), heading, 2.0 * LAND_GAP_M, &members);
        for (p, spot) in e.cargo.iter().zip(spots) {
            if falls {
                self.falls.push(Fall::new(
                    self.seed,
                    self.tick,
                    p.id,
                    e.owner,
                    p.unit_type,
                    pos,
                    vel,
                    heading,
                    &self.heightmap,
                ));
            } else {
                let at = self.heightmap.clamp(spot);
                let wreck = EntityId(self.next_entity_id);
                self.next_entity_id += 1;
                let t = p.unit_type;
                self.add_wreck(
                    wreck,
                    at.extend(self.heightmap.sample(at)),
                    heading,
                    WreckSource::Unit(t),
                    t.def().mass * WRECK_MASS_FRACTION,
                );
            }
            if let Some(pe) = self.economy.player_mut(e.owner) {
                pe.units -= 1;
            }
            self.units.free_parked(p.handle);
            self.stats.died += 1;
            self.stats.lost[usize::from(e.owner)] += 1;
        }
    }

    /// Checks the transports against the units: sorted entries of live
    /// transports with their owners, cargo within capacity, each
    /// passenger a boardable type with health in range under a handle
    /// parked for it alone, and every parked slot carried.
    pub(crate) fn check_transports(&self) -> Result<(), String> {
        let list = &self.transports.list;
        if list.windows(2).any(|w| w[0].id >= w[1].id) {
            return Err("transports are not sorted by ID".into());
        }
        let u = &self.units;
        let mut handles: Vec<UnitHandle> = Vec::new();
        for e in list {
            let Some(t) = u.dense_index(e.unit) else {
                return Err(format!("transport {:?} is not alive", e.id));
            };
            let def = u.unit_type[t].def();
            if u.id[t] != e.id || u.owner[t] != e.owner || !def.is_transport() {
                return Err(format!(
                    "transport entry {:?} does not match its unit",
                    e.id
                ));
            }
            if e.jobs.is_empty() && e.cargo.is_empty() {
                return Err(format!("transport {:?} has nothing to do", e.id));
            }
            for p in &e.cargo {
                let ok = p
                    .unit_type
                    .get()
                    .is_some_and(|d| d.cargo_slots() > 0 && p.health > 0.0 && p.health <= d.health);
                if !ok || !u.is_parked(p.handle) || u.dense_index(p.handle).is_some() {
                    return Err(format!("transport {:?} carries {p:?}", e.id));
                }
                handles.push(p.handle);
            }
            if e.jobs.len() > MAX_CARRY_JOBS
                || e.used_slots() > u32::from(def.capacity)
                || (e.since != NOT_DOWN && e.since > self.tick)
            {
                return Err(format!("transport {:?} is not valid", e.id));
            }
            let in_map = |q: Vec2| q.is_finite() && self.heightmap.clamp(q) == q;
            for j in &e.jobs {
                let ok = match *j {
                    CarryJob::Load { at, .. } | CarryJob::Unload { at } => in_map(at),
                    CarryJob::Ferry {
                        pickup,
                        dropoff,
                        offset,
                        ..
                    } => in_map(pickup) && in_map(dropoff) && offset.is_finite(),
                };
                if !ok {
                    return Err(format!("transport {:?} has job {j:?}", e.id));
                }
            }
            if e.ferry().is_some() && e.jobs.len() != 1 {
                return Err(format!("transport {:?} queues jobs with a ferry", e.id));
            }
        }
        for (_, p) in self.lattice.riders() {
            let ok = p
                .unit_type
                .get()
                .is_some_and(|d| p.health > 0.0 && p.health <= d.health);
            if !ok || !u.is_parked(p.handle) || u.dense_index(p.handle).is_some() {
                return Err(format!("{p:?} rides by rail"));
            }
            handles.push(p.handle);
        }
        let n = handles.len();
        handles.sort_unstable();
        handles.dedup();
        if handles.len() != n || u.slots.parked() != n {
            return Err(format!(
                "{n} passengers, {} distinct, but {} parked slots",
                handles.len(),
                u.slots.parked()
            ));
        }
        let mut ids: Vec<EntityId> = u.id.clone();
        ids.extend(list.iter().flat_map(|e| e.cargo.iter().map(|p| p.id)));
        ids.extend(self.lattice.riders().map(|(_, p)| p.id));
        ids.sort_unstable();
        if ids.windows(2).any(|w| w[0] == w[1]) {
            return Err("a passenger shares an ID".into());
        }
        Ok(())
    }
}
