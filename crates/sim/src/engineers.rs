//! Engineers: job queues for building, repair and reclaim (phase 2).
//!
//! Each engineer holds a queue of jobs. In phase 2 it checks the front
//! job, walks into range of it, and once in range stops and sets its
//! active work, which phase 7 carries out: build progress, repair or
//! reclaim, drawing on the owner's economy. An engineer in range of a
//! build that has no site yet queues the site's placement for phase 6.
//! Engineers given the same build find each other's site and co-build:
//! their build rates add.
//!
//! The pass is serial over the units in dense order: it is cheap, and it
//! gives move orders, which change the shared group list.

use crate::events::{Event, EventKind};
use crate::hash::StateHasher;
use crate::math::Vec2;
use crate::sim::Sim;
use crate::structure_types::StructureTypeId;
use crate::structures::{Footprint, StructureHandle};
use crate::units::{EntityId, NO_GROUP, Order, Target, UnitHandle};
use crate::wrecks::WreckHandle;

/// An engineer works on things within this distance of its centre, in
/// metres, measured to a structure's footprint, a unit's or a wreck's
/// edge.
pub const BUILD_RANGE_M: f32 = 15.0;

/// An engineer that stops short of its job this many times gives it up.
const MAX_TRIES: u8 = 3;

/// Area and patrol reclaim look for a new wreck once in this many ticks,
/// staggered by entity ID.
const RECLAIM_SCAN_PERIOD: u64 = 10;

/// A patrolling engineer reclaims wrecks within this distance of itself.
pub const PATROL_SCAN_M: f32 = 80.0;

/// A patrolling engineer turns round within this distance of an end.
const PATROL_TURN_M: f32 = 20.0;

/// One queued job.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Job {
    /// Build a structure of a type on a footprint, joining a site of the
    /// owner's that is already there.
    Build {
        stype: StructureTypeId,
        footprint: Footprint,
    },
    /// Repair a unit or structure; assist the build if the structure is
    /// unfinished.
    Repair(Target),
    /// Reclaim one wreck until it is empty.
    Reclaim(WreckHandle),
    /// Reclaim every wreck in a circle, nearest first.
    AreaReclaim {
        centre: Vec2,
        radius: f32,
        current: Option<WreckHandle>,
    },
    /// Walk between two points, reclaiming wrecks met on the way. Never
    /// finishes on its own.
    PatrolReclaim {
        a: Vec2,
        b: Vec2,
        outbound: bool,
        current: Option<WreckHandle>,
    },
}

/// What an engineer is doing this tick, once in range.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Active {
    #[default]
    None,
    Build(StructureHandle),
    Repair(Target),
    Reclaim(WreckHandle),
}

/// An engineer's jobs and current work. Empty for other unit types.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Work {
    pub jobs: Vec<Job>,
    pub active: Active,
    /// The point the engineer was last sent to, so it is not sent again
    /// every tick.
    pub goal: Option<Vec2>,
    /// Times the engineer stopped short of the front job.
    pub tries: u8,
}

impl Work {
    pub fn is_idle(&self) -> bool {
        self.jobs.is_empty()
    }

    pub(crate) fn clear(&mut self) {
        self.jobs.clear();
        self.active = Active::None;
        self.goal = None;
        self.tries = 0;
    }

    fn next(&mut self) {
        self.jobs.remove(0);
        self.active = Active::None;
        self.goal = None;
        self.tries = 0;
    }

    pub(crate) fn hash_into(&self, h: &mut StateHasher) {
        h.write_u32x2(self.jobs.len() as u32, u32::from(self.tries));
        let wreck = |h: &mut StateHasher, w: Option<WreckHandle>| match w {
            None => h.write_u64(u64::MAX),
            Some(w) => h.write_u32x2(w.index, w.generation),
        };
        for j in &self.jobs {
            match *j {
                Job::Build { stype, footprint } => {
                    h.write_u8(0);
                    h.write_u8(stype.0);
                    h.write_u32x2(footprint.x0, footprint.y0);
                    h.write_u32x2(footprint.w, footprint.h);
                }
                Job::Repair(t) => {
                    h.write_u8(1);
                    crate::units::write_target(h, Some(t));
                }
                Job::Reclaim(w) => {
                    h.write_u8(2);
                    wreck(h, Some(w));
                }
                Job::AreaReclaim {
                    centre,
                    radius,
                    current,
                } => {
                    h.write_u8(3);
                    h.write_f32x2(centre.x, centre.y);
                    h.write_f32(radius);
                    wreck(h, current);
                }
                Job::PatrolReclaim {
                    a,
                    b,
                    outbound,
                    current,
                } => {
                    h.write_u8(4);
                    h.write_f32x2(a.x, a.y);
                    h.write_f32x2(b.x, b.y);
                    h.write_u8(u8::from(outbound));
                    wreck(h, current);
                }
            }
        }
        match self.active {
            Active::None => h.write_u8(0),
            Active::Build(s) => {
                h.write_u8(1);
                h.write_u32x2(s.index, s.generation);
            }
            Active::Repair(t) => {
                h.write_u8(2);
                crate::units::write_target(h, Some(t));
            }
            Active::Reclaim(w) => {
                h.write_u8(3);
                wreck(h, Some(w));
            }
        }
        match self.goal {
            None => h.write_u64(u64::MAX),
            Some(g) => h.write_f32x2(g.x, g.y),
        }
    }
}

/// What the front job needs this tick.
enum Step {
    /// The job is finished or impossible: drop it and look at the next.
    Done,
    /// Walk towards a point, until in range of the job.
    Approach { at: Vec2 },
    /// In range: work on it.
    Work(Active),
    /// In range of a build with no site: place one.
    Place {
        stype: StructureTypeId,
        footprint: Footprint,
    },
    /// Wait for the next scan.
    Wait,
}

impl Sim {
    /// Phase 2: moves each engineer towards its front job and sets its
    /// active work once it is in range.
    pub(crate) fn engineer_logic(&mut self) {
        let tick = u64::from(self.tick);
        for i in 0..self.units.len() {
            let w = &self.units.work[i];
            if w.jobs.is_empty() {
                if w.active != Active::None {
                    self.units.work[i].active = Active::None;
                }
                continue;
            }
            // A few jobs may finish in one tick; the rest wait.
            for _ in 0..4 {
                let scan = (tick + self.units.id[i].0).is_multiple_of(RECLAIM_SCAN_PERIOD);
                match self.engineer_step(i, scan) {
                    Step::Done => {
                        self.units.work[i].next();
                        if self.units.work[i].jobs.is_empty() {
                            self.halt(i);
                            break;
                        }
                    }
                    Step::Approach { at } => {
                        self.units.work[i].active = Active::None;
                        self.approach(i, at);
                        break;
                    }
                    Step::Work(a) => {
                        self.halt(i);
                        let w = &mut self.units.work[i];
                        w.active = a;
                        w.tries = 0;
                        break;
                    }
                    Step::Place { stype, footprint } => {
                        self.halt(i);
                        self.units.work[i].active = Active::None;
                        let owner = self.units.owner[i];
                        let engineer = self.units.handle_at(i);
                        self.events.push(Event {
                            target: EntityId::NONE,
                            source: self.units.id[i],
                            seq: 0,
                            kind: EventKind::PlaceStructure {
                                owner,
                                stype,
                                footprint,
                                complete: false,
                                engineer: Some(engineer),
                            },
                        });
                        break;
                    }
                    Step::Wait => {
                        self.units.work[i].active = Active::None;
                        break;
                    }
                }
            }
        }
    }

    /// Stops an engineer where it stands.
    fn halt(&mut self, i: usize) {
        let u = &mut self.units;
        u.work[i].goal = None;
        if u.target[i].is_some() || u.mv[i].group != NO_GROUP {
            u.clear_order(i);
        }
    }

    /// Sends an engineer towards `at`, unless it is already on its way.
    /// An engineer that stopped without getting in range tries again, and
    /// gives the job up after [`MAX_TRIES`].
    fn approach(&mut self, i: usize, at: Vec2) {
        let at = self.heightmap.clamp(at);
        let w = &mut self.units.work[i];
        let moving = self.units.target[i].is_some();
        if w.goal == Some(at) && moving {
            return;
        }
        if w.goal == Some(at) {
            w.tries += 1;
            if w.tries >= MAX_TRIES {
                self.units.work[i].next();
                if self.units.work[i].jobs.is_empty() {
                    self.halt(i);
                }
                return;
            }
        }
        self.units.work[i].goal = Some(at);
        let layer = self.units.unit_type[i].def().layer;
        self.order_group(layer, &[i], at, Order::Move, None);
    }

    /// Looks at engineer `i`'s front job.
    fn engineer_step(&mut self, i: usize, scan: bool) -> Step {
        let u = &self.units;
        let p = u.pos[i].xy();
        let owner = u.owner[i];
        let radius = u.unit_type[i].def().radius;
        let range = BUILD_RANGE_M + radius;
        let job = u.work[i].jobs[0];
        match job {
            Job::Build { stype, footprint } => match self.site_at(owner, stype, footprint) {
                Some(j) if self.structures.is_complete(j) => Step::Done,
                Some(j) => {
                    if footprint.distance(p) > range {
                        Step::Approach {
                            at: footprint.centre(),
                        }
                    } else {
                        Step::Work(Active::Build(self.structures.handle_at(j)))
                    }
                }
                None if self.nav.has_structure(footprint) => Step::Done,
                None if footprint.distance(p) > range => Step::Approach {
                    at: footprint.centre(),
                },
                // Track laid since the order was given.
                None if self.on_track(owner, stype, footprint, false) => Step::Done,
                None => Step::Place { stype, footprint },
            },
            Job::Repair(t) => {
                let (at, size, done) = match t {
                    Target::Unit(h) => {
                        let Some(j) = u.dense_index(h) else {
                            return Step::Done;
                        };
                        let def = u.unit_type[j].def();
                        let full = u.health[j] >= def.health;
                        // Engineers do not repair themselves.
                        (u.pos[j].xy(), def.radius, full || j == i)
                    }
                    Target::Structure(h) => {
                        let s = &self.structures;
                        let Some(j) = s.dense_index(h) else {
                            return Step::Done;
                        };
                        let fp = s.footprint[j];
                        let full = s.is_complete(j) && s.health[j] >= s.stype[j].def().health;
                        let d = fp.distance(p);
                        if full {
                            return Step::Done;
                        }
                        if d > range {
                            return Step::Approach { at: fp.centre() };
                        }
                        let a = if s.is_complete(j) {
                            Active::Repair(t)
                        } else {
                            Active::Build(h)
                        };
                        return Step::Work(a);
                    }
                };
                if done {
                    Step::Done
                } else if (at - p).length() - size > range {
                    Step::Approach { at }
                } else {
                    Step::Work(Active::Repair(t))
                }
            }
            Job::Reclaim(w) => self.reclaim_step(i, w, range).unwrap_or(Step::Done),
            Job::AreaReclaim {
                centre,
                radius: area,
                current,
            } => {
                if let Some(w) = current
                    && let Some(s) = self.reclaim_step(i, w, range)
                {
                    return s;
                }
                if !scan && current.is_none() {
                    return Step::Wait;
                }
                let found = self.nearest_wreck(centre, area);
                self.set_current(i, found);
                match found {
                    Some(w) => self.reclaim_step(i, w, range).unwrap_or(Step::Wait),
                    None => Step::Done,
                }
            }
            Job::PatrolReclaim {
                a,
                b,
                outbound,
                current,
            } => {
                if let Some(w) = current
                    && let Some(s) = self.reclaim_step(i, w, range)
                {
                    return s;
                }
                let found = if scan || current.is_some() {
                    self.nearest_wreck(p, PATROL_SCAN_M)
                } else {
                    None
                };
                self.set_current(i, found);
                if let Some(w) = found
                    && let Some(s) = self.reclaim_step(i, w, range)
                {
                    return s;
                }
                let end = if outbound { b } else { a };
                if (end - p).length() <= PATROL_TURN_M {
                    if let Some(Job::PatrolReclaim { outbound, .. }) =
                        self.units.work[i].jobs.first_mut()
                    {
                        *outbound = !*outbound;
                    }
                    let end = if outbound { a } else { b };
                    return Step::Approach { at: end };
                }
                Step::Approach { at: end }
            }
        }
    }

    /// Sets the wreck an area or patrol reclaim works on.
    fn set_current(&mut self, i: usize, w: Option<WreckHandle>) {
        if let Some(Job::AreaReclaim { current, .. } | Job::PatrolReclaim { current, .. }) =
            self.units.work[i].jobs.first_mut()
        {
            *current = w;
        }
    }

    /// The step for reclaiming wreck `w`, or `None` if it is gone or
    /// empty.
    fn reclaim_step(&self, i: usize, w: WreckHandle, range: f32) -> Option<Step> {
        let k = self.wrecks.dense_index(w)?;
        if self.wrecks.mass[k] <= 0.0 {
            return None;
        }
        let at = self.wrecks.pos[k].xy();
        let size = self.wrecks.source[k].radius();
        let d = (at - self.units.pos[i].xy()).length() - size;
        Some(if d > range {
            Step::Approach { at }
        } else {
            Step::Work(Active::Reclaim(w))
        })
    }

    /// The owner's structure of type `stype`, or a type it upgrades into,
    /// on exactly `footprint`, if there is one.
    pub(crate) fn site_at(
        &self,
        owner: u8,
        stype: StructureTypeId,
        footprint: Footprint,
    ) -> Option<usize> {
        let s = &self.structures;
        let mut found = None;
        self.structure_grid
            .for_each_near(footprint.centre(), 1.0, |j| {
                if found.is_none()
                    && s.footprint[j] == footprint
                    && s.owner[j] == owner
                    && same_line(s.stype[j], stype)
                {
                    found = Some(j);
                }
            });
        found
    }

    /// Gives engineers among `units` a job, replacing their queues unless
    /// `queue` is set. Other units, and engineers of other players, are
    /// skipped. An engineer whose queue was empty starts at once.
    pub(crate) fn give_job(
        &mut self,
        player: u8,
        units: &[UnitHandle],
        job: Job,
        queue: bool,
        min_tier: u8,
    ) {
        let mut rows: Vec<usize> = units
            .iter()
            .filter_map(|&h| self.units.dense_index(h))
            .filter(|&i| {
                let t = self.units.unit_type[i].def();
                self.units.owner[i] == player && t.is_engineer() && t.tier >= min_tier
            })
            .collect();
        rows.sort_unstable();
        rows.dedup();
        for i in rows {
            let w = &mut self.units.work[i];
            if !queue {
                w.clear();
            }
            if w.jobs.len() < MAX_JOBS {
                w.jobs.push(job);
            }
        }
    }

    /// Drops every job to build `stype` on `footprint` from the owner's
    /// engineers, because the unit it was the site of now stands: with the
    /// site gone, an engineer still to come would start another.
    pub(crate) fn drop_build_jobs(
        &mut self,
        owner: u8,
        stype: StructureTypeId,
        footprint: Footprint,
    ) {
        let done = Job::Build { stype, footprint };
        for i in 0..self.units.len() {
            if self.units.owner[i] != owner || !self.units.work[i].jobs.contains(&done) {
                continue;
            }
            let w = &mut self.units.work[i];
            let front = w.jobs[0] == done;
            w.jobs.retain(|j| *j != done);
            if front {
                w.active = Active::None;
                w.tries = 0;
                self.halt(i);
            }
        }
    }

    /// Clears the jobs of a player's units, for a new order.
    pub(crate) fn clear_jobs(&mut self, player: u8, units: &[UnitHandle]) {
        for &h in units {
            if let Some(i) = self.units.dense_index(h)
                && self.units.owner[i] == player
            {
                self.units.work[i].clear();
            }
        }
    }

    /// Stops a player's units: clears their jobs and move orders, and so
    /// their queued waypoints, patrols, guard orders and return fire,
    /// which their groups hold. Aircraft circle round where they are.
    pub(crate) fn stop_units(&mut self, player: u8, units: &[UnitHandle]) {
        for &h in units {
            if let Some(i) = self.units.dense_index(h)
                && self.units.owner[i] == player
            {
                self.units.work[i].clear();
                self.units.clear_order(i);
                self.stop_gun(i);
            }
        }
    }
}

/// Most jobs one engineer holds.
pub const MAX_JOBS: usize = 64;

/// Whether `have` is `want` or a type `want` upgrades into.
fn same_line(have: StructureTypeId, want: StructureTypeId) -> bool {
    let mut t = Some(want);
    while let Some(x) = t {
        if x == have {
            return true;
        }
        t = x.def().upgrade_to;
    }
    false
}
