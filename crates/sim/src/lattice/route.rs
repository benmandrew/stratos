//! Junction routes: where to put the junctions that link a new extractor
//! or hub to the network.
//!
//! An A* search over points [`GRID_CELLS`] cells apart, each a place a
//! junction could stand, joined where a link fits. It expands at most
//! [`MAX_EXPANSIONS`] points, so one order has a bounded cost; past that,
//! or with no way, the site is built without track.

use std::collections::{BTreeMap, BinaryHeap};

use super::net::{LINK_M, Obstacles, Open, is_rail, pairs, parts, track_fits};
use crate::engineers::Job;
use crate::faction::Faction;
use crate::math::Vec2;
use crate::nav::{CELL_M, NavGrid};
use crate::sim::{Sim, site_footprint};
use crate::structure_types::{StructureKind, StructureTypeId};
use crate::structures::Footprint;
use crate::units::UnitHandle;

/// The search looks at one point in this many cells each way.
pub(crate) const GRID_CELLS: u32 = 6;
/// The most points one search expands.
pub const MAX_EXPANSIONS: usize = 1_000;
/// Each junction counts as this much more track, in metres, so that a
/// route has few of them.
pub(crate) const JUNCTION_COST: f32 = 100.0;
/// The search steers by this many of the nearest targets.
pub(crate) const NEAR_TARGETS: usize = 16;

/// The points of a chain of junctions from `from` to the nearest of
/// `targets`, first the one that links to `from`: none if a link reaches
/// a target from there, and `None` if the search finds no way. `open`
/// says whether a junction may stand at a point, the centre of a cell, and
/// the track goes round the structures `around`.
pub fn plan_track(
    nav: &NavGrid,
    around: &Obstacles,
    open: impl Fn(Vec2) -> bool,
    from: Vec2,
    targets: &[Vec2],
) -> Option<Vec<Vec2>> {
    let fits = |a: Vec2, b: Vec2| track_fits(nav, a, b) && around.clear(a, b);
    let reaches = |p: Vec2| targets.iter().any(|&t| fits(p, t));
    if targets.is_empty() || reaches(from) {
        return (!targets.is_empty()).then(Vec::new);
    }
    let mut near: Vec<(f32, usize)> = targets
        .iter()
        .enumerate()
        .map(|(k, &t)| ((t - from).length_squared(), k))
        .collect();
    near.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    near.truncate(NEAR_TARGETS);
    let per_metre = 1.0 + JUNCTION_COST / LINK_M;
    let left = |p: Vec2| {
        near.iter()
            .map(|&(_, k)| (targets[k] - p).length())
            .fold(f32::INFINITY, f32::min)
            * per_metre
    };
    let (w, h) = (nav.cols() / GRID_CELLS, nav.rows() / GRID_CELLS);
    let step = GRID_CELLS as f32 * CELL_M;
    let point = |k: u32| {
        let half = (GRID_CELLS / 2) as f32 + 0.5;
        Vec2::new(
            (k % w) as f32 * step + half * CELL_M,
            (k / w) as f32 * step + half * CELL_M,
        )
    };
    // The points a link might reach from `p`.
    let around = |p: Vec2| {
        let span = |v: f32, n: u32| {
            let lo = ((v - LINK_M) / step).max(0.0) as u32;
            let hi = ((v + LINK_M) / step).max(0.0) as u32;
            lo..(hi + 1).min(n)
        };
        let xs = span(p.x, w);
        span(p.y, h).flat_map(move |y| xs.clone().map(move |x| y * w + x))
    };
    // Per point seen: its cost so far, the point before it, and whether
    // it is done.
    const START: u32 = u32::MAX;
    let mut seen: BTreeMap<u32, (f32, u32, bool)> = BTreeMap::new();
    let mut queue = BinaryHeap::new();
    let mut at = START;
    let mut cost = 0.0;
    for _ in 0..MAX_EXPANSIONS {
        let p = if at == START { from } else { point(at) };
        for k in around(p) {
            let q = point(k);
            let next = cost + (q - p).length() + JUNCTION_COST;
            if seen.get(&k).is_some_and(|s| s.2 || s.0 <= next) || !open(q) || !fits(p, q) {
                continue;
            }
            seen.insert(k, (next, at, false));
            queue.push(Open {
                cost: next + left(q),
                at: k,
            });
        }
        loop {
            at = queue.pop()?.at;
            let s = seen.get_mut(&at)?;
            if !s.2 {
                s.2 = true;
                cost = s.0;
                break;
            }
        }
        if reaches(point(at)) {
            let mut out = Vec::new();
            while at != START {
                out.push(point(at));
                at = seen[&at].1;
            }
            out.reverse();
            return Some(out);
        }
    }
    None
}

impl Sim {
    /// Where junctions would go to link a structure of a type at a site
    /// to the player's network, counting unfinished and ordered track,
    /// but not the jobs of `except`. The first links to the network.
    fn junctions_for(
        &self,
        player: u8,
        stype: StructureTypeId,
        site: Footprint,
        except: &[UnitHandle],
    ) -> Vec<Footprint> {
        let def = stype.def();
        if self.faction(player) != Faction::Lattice
            || !is_rail(def)
            || def.kind == StructureKind::RailJunction
        {
            return Vec::new();
        }
        let s = &self.structures;
        let mut sites: Vec<Footprint> = vec![site];
        // What stands and what is ordered.
        let mut around: Vec<(StructureTypeId, Footprint)> = vec![(stype, site)];
        let mut nodes: Vec<(Vec2, bool)> = Vec::new();
        for j in 0..s.len() {
            around.push((s.stype[j], s.footprint[j]));
            if s.owner[j] == player && is_rail(s.stype[j].def()) {
                let hub = s.stype[j].def().kind == StructureKind::RailHub;
                nodes.push((s.footprint[j].centre(), hub));
            }
        }
        let u = &self.units;
        for i in 0..u.len() {
            if u.owner[i] != player || u.work[i].jobs.is_empty() {
                continue;
            }
            if except.contains(&u.handle_at(i)) {
                continue;
            }
            for job in &u.work[i].jobs {
                if let Job::Build { stype, footprint } = *job {
                    sites.push(footprint);
                    around.push((stype, footprint));
                    if is_rail(stype.def()) {
                        let hub = stype.def().kind == StructureKind::RailHub;
                        nodes.push((footprint.centre(), hub));
                    }
                }
            }
        }
        // Several engineers may hold the same job.
        nodes.sort_unstable_by(|a, b| {
            let key = |n: &(Vec2, bool)| (n.0.y.to_bits(), n.0.x.to_bits(), n.1);
            key(a).cmp(&key(b))
        });
        nodes.dedup();
        let around = Obstacles::new(around);
        let at: Vec<Vec2> = nodes.iter().map(|n| n.0).collect();
        let mut links = vec![Vec::new(); at.len()];
        for (a, b) in pairs(&self.nav, &at) {
            if !around.clear(at[a], at[b]) {
                continue;
            }
            links[a].push(b);
            links[b].push(a);
        }
        let part = parts(at.len(), |k| links[k].clone());
        let hubs: Vec<u32> = (0..at.len())
            .filter(|&k| nodes[k].1)
            .map(|k| part[k])
            .collect();
        let targets: Vec<Vec2> = (0..at.len())
            .filter(|&k| hubs.contains(&part[k]))
            .map(|k| at[k])
            .collect();
        let junction = |p: Vec2| {
            let t = StructureTypeId::LATTICE_JUNCTION;
            site_footprint(&self.nav, &self.heightmap, &self.map_info, t, p)
                .filter(|&f| !self.nav.has_structure(f) && !sites.iter().any(|s| s.overlaps(&f)))
        };
        let route = plan_track(
            &self.nav,
            &around,
            |p| junction(p).is_some(),
            site.centre(),
            &targets,
        );
        let mut out: Vec<Footprint> = route
            .unwrap_or_default()
            .into_iter()
            .filter_map(junction)
            .collect();
        out.reverse();
        out
    }

    /// The points of the junctions an order to build a structure of a
    /// type at `pos` would add, first the one that links to the network;
    /// none for a site that needs or allows none.
    pub fn rail_route(&self, player: u8, stype: StructureTypeId, pos: Vec2) -> Vec<Vec2> {
        self.check_site(player, stype, pos)
            .map(|fp| self.junctions_for(player, stype, fp, &[]))
            .unwrap_or_default()
            .iter()
            .map(|f| f.centre())
            .collect()
    }

    /// Phase 1: the jobs of an order to build at a site: the site alone,
    /// or for a Lattice extractor or hub away from the network, the
    /// junctions that link it as well. The builders start at the end
    /// nearer to them.
    pub(crate) fn build_jobs(
        &self,
        player: u8,
        units: &[UnitHandle],
        stype: StructureTypeId,
        footprint: Footprint,
        queue: bool,
    ) -> Vec<Job> {
        let except = if queue { &[][..] } else { units };
        let mut jobs: Vec<Job> = self
            .junctions_for(player, stype, footprint, except)
            .into_iter()
            .map(|footprint| Job::Build {
                stype: StructureTypeId::LATTICE_JUNCTION,
                footprint,
            })
            .collect();
        jobs.push(Job::Build { stype, footprint });
        if let [
            Job::Build { footprint: a, .. },
            ..,
            Job::Build { footprint: b, .. },
        ] = jobs[..]
        {
            let rows = self.own_rows_of(player, units);
            let from = self.muster(&rows).0;
            if (b.centre() - from).length_squared() < (a.centre() - from).length_squared() {
                jobs.reverse();
            }
        }
        jobs
    }
}
